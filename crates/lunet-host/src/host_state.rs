//! Host-side pairing, activity and subscription policy for the Lunet direct QUIC server.
//! Lunet-owned; it implements the request/response types from `lunet-stream-protocol`
//! `nearby_session` and the `lunet-stream-transport` host traits.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex, MutexGuard, OnceLock, Weak, mpsc},
    time::{Duration, Instant},
};

use crate::{
    convert::fit_even,
    device_activity::{self, DeviceActivity, DeviceActivityMap},
    settings::{STREAM_SIZE_LIMIT, stream_fps},
};

use async_trait::async_trait;
use lunet_stream_protocol::{
    PairingOperation, SofaMediaProfile, SofaVideoCodec, SofaVideoMode,
    nearby_session::{
        NearbyActiveSession, NearbyPairingConfirmation, NearbyPairingRequest,
        NearbyPairingResponse, NearbyPairingStatus, NearbyPlaybackRequest,
    },
};
use lunet_stream_transport::{
    DirectHostSession, DirectSubscriptionAuthorizer, PairingPeerContext, PairingRequestHandler,
    PairingRequestResult, SofaLinkMediaSubscription, TrustedClientCertificateAllowlist,
    pairing_confirmation_code,
};
use serde::{Deserialize, Serialize};

const MAX_PENDING_PAIRINGS: usize = 16;
// Match NearbyHostPicker's confirmation window. Polls and decisions never extend it.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(120);
const TRUSTED_CLIENTS_FILE: &str = "trusted-clients.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostVideoMode {
    pub desktop: (u32, u32),
    pub width: u32,
    pub height: u32,
    pub fps: u16,
    pub bitrate_bps: u32,
}

impl HostVideoMode {
    pub fn for_desktop(
        desktop: (u32, u32),
        max_size: (u32, u32),
        fps: u32,
        bitrate_bps: u32,
    ) -> Self {
        let (width, height) = fit_even(
            desktop,
            (
                max_size.0.min(STREAM_SIZE_LIMIT.0),
                max_size.1.min(STREAM_SIZE_LIMIT.1),
            ),
        );
        Self {
            desktop,
            width,
            height,
            fps: stream_fps(fps) as u16,
            bitrate_bps,
        }
    }

    pub fn video_mode(self) -> SofaVideoMode {
        SofaVideoMode {
            width: self.width,
            height: self.height,
            fps: self.fps,
            codec: SofaVideoCodec::H264,
            media_profile: SofaMediaProfile::sdr8_bt709_limited_420(),
        }
    }

    /// Compare against this receiver's request. A lower user-selected mode is a success
    /// even when the desktop, encoder and host settings would permit more.
    fn adjustment_reason(
        self,
        request: &NearbyPlaybackRequest,
        actual: SofaVideoMode,
    ) -> Option<String> {
        let mut reasons = Vec::new();
        let requested = (request.max_width, request.max_height);
        let (width, height) = fit_even((self.width, self.height), requested);
        if self.width < request.max_width && self.height < request.max_height {
            let source = if self.desktop == (self.width, self.height) {
                "主机采集桌面"
            } else {
                "主机分辨率上限"
            };
            reasons.push(format!("{source} {}×{}", self.width, self.height));
        } else if (width, height) != requested {
            reasons.push(format!("按桌面比例适配为 {width}×{height}"));
        }
        if request.max_fps > self.fps {
            reasons.push(format!("主机帧率上限 {} FPS", self.fps));
        }
        let fps = self.fps.min(request.max_fps);
        if (actual.width, actual.height, actual.fps) != (width, height, fps) {
            let offered = request.video_capabilities.modes.iter().any(|candidate| {
                (candidate.width, candidate.height, candidate.fps) == (width, height, fps)
                    && request.codecs.contains(&candidate.codec)
            });
            let cause = if offered {
                "主机编码器或编码设置未采用"
            } else {
                "接收端未提供解码档位"
            };
            reasons.push(format!("{cause} {width}×{height} / {fps} FPS"));
        }
        if request.max_bitrate_bps > self.bitrate_bps {
            reasons.push(format!("主机码率上限 {} kbps", self.bitrate_bps / 1000));
        }
        (!reasons.is_empty()).then(|| reasons.join("，"))
    }

    // This host creates a dedicated encoder after the subscription. Select an actual
    // receiver-probed combination, without relaxing the shared-stream protocol validator.
    pub fn ranked_modes(
        self,
        request: &NearbyPlaybackRequest,
        preference: CodecPreference,
        hdr: bool,
    ) -> Vec<SofaVideoMode> {
        let mut ranked: Vec<_> = request
            .video_capabilities
            .modes
            .iter()
            .copied()
            .filter_map(|mode| {
                if mode.width > self.width.min(request.max_width)
                    || mode.height > self.height.min(request.max_height)
                    || mode.fps > self.fps.min(request.max_fps)
                    || !request.codecs.contains(&mode.codec)
                {
                    return None;
                }
                // Scaling to an unrelated aspect ratio stretches both the desktop and pointer.
                // Allow the even-pixel rounding used by the capture size limiter.
                let w = u64::from(mode.width) * u64::from(self.height);
                let h = u64::from(mode.height) * u64::from(self.width);
                if w.abs_diff(h) > 2 * u64::from(self.width.max(self.height)) {
                    return None;
                }
                if preference
                    .fixed_codec()
                    .is_some_and(|codec| codec != mode.codec)
                {
                    return None;
                }
                let is_hdr = mode.media_profile.is_hdr();
                if mode.media_profile != SofaMediaProfile::sdr8_bt709_limited_420()
                    && !(hdr
                        && mode.media_profile
                            == SofaMediaProfile::hdr10_main10_bt2020_pq_full_420())
                {
                    return None;
                }
                let rank = match mode.codec {
                    SofaVideoCodec::Av1 => 3,
                    SofaVideoCodec::H265 => 2,
                    SofaVideoCodec::H264 => 1,
                    SofaVideoCodec::Pyrowave => return None,
                };
                let pixels = u64::from(mode.width) * u64::from(mode.height);
                let fps = u64::from(mode.fps);
                let quality = if request.prefer_quality {
                    (pixels, fps)
                } else {
                    (fps, pixels)
                };
                Some(((quality, is_hdr, rank), mode))
            })
            .collect();
        ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        ranked.dedup();
        ranked.into_iter().map(|(_, mode)| mode).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecPreference {
    Auto,
    H264,
    H265,
    Av1,
}

impl CodecPreference {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "h264" | "avc" => Ok(Self::H264),
            "h265" | "hevc" => Ok(Self::H265),
            "av1" | "av01" => Ok(Self::Av1),
            other => Err(format!("unknown codec {other:?} (auto|h264|h265|av1)")),
        }
    }

    pub fn fixed_codec(self) -> Option<SofaVideoCodec> {
        match self {
            Self::Auto => None,
            Self::H264 => Some(SofaVideoCodec::H264),
            Self::H265 => Some(SofaVideoCodec::H265),
            Self::Av1 => Some(SofaVideoCodec::Av1),
        }
    }
}

/// The path that emitted a usable key frame at the negotiated size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncoderPath {
    HardwareD3d11,
    HardwareMemory,
    Software,
}

pub struct VideoSelection {
    pub mode: SofaVideoMode,
    pub path: EncoderPath,
    /// A changed next-session policy must not leak into a running encoder.
    pub new_subscription: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub activity_id: String,
    pub client_device_id: String,
    pub video_session_id: u64,
    pub audio_session_id: u64,
    pub bitrate_bps: u32,
    pub video_mode: SofaVideoMode,
    pub encoder_path: EncoderPath,
    /// Never expand a running decoder's admitted formats on a later control request.
    initial_modes: Vec<SofaVideoMode>,
    initial_limit: u32,
}

pub struct VideoChange {
    pub path: EncoderPath,
    pub mode: SofaVideoMode,
    pub aggregate_bps: u32,
    pub deadline: Instant,
    pub reply: mpsc::SyncSender<Result<(), String>>,
}

pub struct LiveVideo {
    session_id: u64,
    settings: crate::settings::SessionSettings,
    download_limit: Option<u64>,
    changes: mpsc::SyncSender<VideoChange>,
}

impl LiveVideo {
    fn permits(&self, activity: &Activity, mode: SofaVideoMode, bitrate: u32) -> bool {
        self.session_id == activity.video_session_id
            && activity.initial_modes.contains(&mode)
            && (!self.settings.match_client_mode
                || (mode.width, mode.height, mode.fps)
                    == (
                        activity.video_mode.width,
                        activity.video_mode.height,
                        activity.video_mode.fps,
                    ))
            && bitrate <= activity.initial_limit
            && self
                .download_limit
                .is_none_or(|limit| limit == 0 || u64::from(bitrate) <= limit)
    }

    fn apply(
        &self,
        mode: SofaVideoMode,
        path: EncoderPath,
        aggregate_bps: u32,
    ) -> Result<(), String> {
        let (reply, result) = mpsc::sync_channel(1);
        let timeout = Duration::from_secs(4);
        self.changes
            .try_send(VideoChange {
                path,
                mode,
                aggregate_bps,
                deadline: Instant::now() + timeout,
                reply,
            })
            .map_err(|_| "主机视频会话已结束或正在切换档位")?;
        result
            .recv_timeout(timeout)
            .map_err(|_| "等待主机切换视频档位超时")?
    }
}

type VideoSelector = dyn Fn(
        HostVideoMode,
        &NearbyPlaybackRequest,
        Option<(&Activity, &crate::settings::SessionSettings)>,
    ) -> Result<VideoSelection, String>
    + Send
    + Sync;

/// The operator's answer to one pairing request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Waiting,
    Approved,
    /// Kept until the receiver's next confirmation poll so it learns the answer.
    Rejected,
}

#[derive(Debug)]
struct PendingPairing {
    expires_at: Instant,
    client_fingerprint: String,
    client_device_id: String,
    client_name: String,
    code: String,
    decision: Decision,
}

/// A pairing request the operator can still see, for the tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPairingView {
    pub request_id: String,
    pub client_name: String,
    /// The full confirmation code, also shown on the receiver.
    pub code: String,
    /// Approved on the host; the receiver has not completed pairing yet.
    pub approved: bool,
}

/// A pending request as the host window shows it; `client_fingerprint` is display-only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPendingPairing {
    pub request_id: String,
    pub client_name: String,
    pub code: String,
    pub approved: bool,
    pub client_fingerprint: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TrustedClientsFile {
    version: u32,
    clients: Vec<TrustedClient>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustedClient {
    /// Public certificate digest (`sha256:<hex>`); no key material is stored.
    fingerprint: String,
    name: String,
    /// Earlier host builds did not bind the subscriber identity. Those entries remain
    /// visible/revocable, but must pair again before they can authorize subscriptions.
    #[serde(default)]
    device_id: Option<String>,
}

/// A trusted receiver as `clients` reports it: the trust entry plus when it last connected
/// (from `device-activity.json`, never from the trust file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientView {
    fingerprint: String,
    name: String,
    device_id: Option<String>,
    last_connected_unix_ms: Option<u64>,
}

/// Budget of one `clients page` reply, well inside [`crate::control::MAX_RESPONSE_BYTES`].
pub const CLIENT_PAGE_BYTES: usize = 48 * 1024;
/// `{"clients":[…],"offset":…,"next":…,"total":…}` around the entries.
const CLIENT_PAGE_ENVELOPE_BYTES: usize = 128;

/// One page of `clients`: the trust list is unbounded, so the control channel, whose replies
/// are capped, reads it in pages. `next` is the offset of the following page.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientPage<Entries> {
    pub clients: Entries,
    pub offset: usize,
    pub next: Option<usize>,
    pub total: usize,
}

pub type ClientPageReply = ClientPage<Vec<ClientView>>;

/// The entries from `offset` that fit `max_bytes` as compact JSON, at least one.
pub fn client_page(
    views: &[ClientView],
    offset: usize,
    max_bytes: usize,
) -> Result<String, String> {
    if offset > views.len() {
        return Err(format!(
            "offset {offset} is past the {} trusted receivers",
            views.len()
        ));
    }
    let budget = max_bytes.saturating_sub(CLIENT_PAGE_ENVELOPE_BYTES);
    let (mut used, mut end) = (0, offset);
    let mut entry = Vec::new();
    for view in &views[offset..] {
        entry.clear();
        serde_json::to_writer(&mut entry, view).map_err(|error| error.to_string())?;
        let bytes = entry.len() + 1;
        if used + bytes > budget {
            break;
        }
        used += bytes;
        end += 1;
    }
    if end == offset && offset < views.len() {
        return Err(format!("trusted receiver {offset} alone exceeds one page"));
    }
    let page = ClientPage {
        clients: &views[offset..end],
        offset,
        next: (end < views.len()).then_some(end),
        total: views.len(),
    };
    serde_json::to_string(&page).map_err(|error| error.to_string())
}

fn client_views(clients: Vec<TrustedClient>, activity: &DeviceActivityMap) -> Vec<ClientView> {
    clients
        .into_iter()
        .map(|client| ClientView {
            last_connected_unix_ms: activity
                .get(&client.fingerprint)
                .and_then(|activity| activity.last_connected_unix_ms),
            fingerprint: client.fingerprint,
            name: client.name,
            device_id: client.device_id,
        })
        .collect()
}

/// Read by the settings window; the CLI prints the serialized form instead.
#[cfg(windows)]
impl TrustedClient {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
}

pub struct HostState {
    steam_launch: Mutex<Option<std::time::Instant>>,
    host_fingerprint: String,
    mode: HostVideoMode,
    audio_enabled: bool,
    gamepad_available: AtomicBool,
    auto_approve: bool,
    allowlist: Arc<TrustedClientCertificateAllowlist>,
    state_dir: Option<PathBuf>,
    trusted: Mutex<Vec<TrustedClient>>,
    pending: Mutex<HashMap<String, PendingPairing>>,
    activities: Mutex<HashMap<String, Activity>>,
    sessions: Mutex<HashMap<String, Weak<DirectHostSession>>>,
    stopping_for_update: AtomicBool,
    /// The video thread's force-IDR flag per live session, for operator key-frame requests.
    key_frame_triggers: Mutex<HashMap<String, Weak<AtomicBool>>>,
    device_activity: Mutex<DeviceActivityMap>,
    selector: OnceLock<Box<VideoSelector>>,
    live_video: Mutex<Weak<LiveVideo>>,
    negotiation: Mutex<()>,
}

fn transport_fingerprint(wire: &str) -> Option<String> {
    let value = wire.trim().to_ascii_lowercase();
    let digest = value.strip_prefix("sha256:").unwrap_or(&value);
    (digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| format!("sha256:{digest}"))
}

/// The complete 32-hex-digit confirmation code, or `None` for anything shorter or malformed.
fn full_confirmation_code(code: &str) -> Option<String> {
    let code = code
        .split_whitespace()
        .collect::<String>()
        .to_ascii_lowercase();
    (code.len() == 32 && code.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(code)
}

fn random_nonzero_u64() -> u64 {
    loop {
        // Keep all 53 JSON-exact integer bits without retrying thousands of UUIDs.
        let value = uuid::Uuid::new_v4().as_u64_pair().1 & ((1 << 53) - 1);
        if value != 0 {
            return value;
        }
    }
}

impl HostState {
    pub fn new(
        host_fingerprint: String,
        mode: HostVideoMode,
        audio_enabled: bool,
        auto_approve: bool,
        state_dir: Option<PathBuf>,
    ) -> Result<Arc<Self>, String> {
        let trusted = match &state_dir {
            Some(dir) => load_trusted(&dir.join(TRUSTED_CLIENTS_FILE))?,
            None => Vec::new(),
        };
        let allowlist = Arc::new(TrustedClientCertificateAllowlist::new(
            trusted.iter().map(|client| client.fingerprint.clone()),
        ));
        // Bookkeeping only: an unreadable activity file must not keep the host from starting.
        let activity = match &state_dir {
            Some(dir) => device_activity::load(dir).unwrap_or_else(|error| {
                eprintln!("lunet-host: device activity is unavailable: {error}");
                DeviceActivityMap::new()
            }),
            None => DeviceActivityMap::new(),
        };
        Ok(Arc::new(Self {
            steam_launch: Mutex::new(None),
            host_fingerprint,
            mode,
            audio_enabled,
            gamepad_available: AtomicBool::new(false),
            auto_approve,
            allowlist,
            state_dir,
            trusted: Mutex::new(trusted),
            pending: Mutex::new(HashMap::new()),
            activities: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            stopping_for_update: AtomicBool::new(false),
            key_frame_triggers: Mutex::new(HashMap::new()),
            device_activity: Mutex::new(activity),
            selector: OnceLock::new(),
            live_video: Mutex::new(Weak::new()),
            negotiation: Mutex::new(()),
        }))
    }

    pub fn set_video_selector(&self, selector: Box<VideoSelector>) {
        assert!(
            self.selector.set(selector).is_ok(),
            "video selector already installed"
        );
    }

    /// The host serves one receiver. Only its running video worker owns the strong handle.
    pub fn attach_video(
        &self,
        session_id: u64,
        settings: crate::settings::SessionSettings,
        download_limit: Option<u64>,
    ) -> (Arc<LiveVideo>, mpsc::Receiver<VideoChange>) {
        let (changes, receiver) = mpsc::sync_channel(1);
        let live = Arc::new(LiveVideo {
            session_id,
            settings,
            download_limit,
            changes,
        });
        *self.live_video.lock().expect("live video lock") = Arc::downgrade(&live);
        (live, receiver)
    }

    pub fn allowlist(&self) -> Arc<TrustedClientCertificateAllowlist> {
        self.allowlist.clone()
    }

    pub fn set_gamepad_available(&self, available: bool) {
        self.gamepad_available.store(available, Ordering::Release);
    }

    pub fn trusted_count(&self) -> usize {
        self.trusted.lock().map_or(0, |trusted| trusted.len())
    }

    pub fn clients(&self) -> Result<Vec<TrustedClient>, String> {
        self.trusted
            .lock()
            .map(|clients| clients.clone())
            .map_err(|_| "Host trust state is unavailable".to_owned())
    }

    /// Reserve an idle host for shutdown. Hold both admission locks (in revoke order)
    /// so a new pairing or session cannot slip between the idle check and shutdown.
    pub fn stop_for_update_if_idle(&self) -> Result<(), String> {
        let pending = self.live_pairings()?;
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| "Host session state is unavailable")?;
        if pending
            .values()
            .any(|entry| entry.decision != Decision::Rejected)
            || sessions.values().any(|session| session.strong_count() > 0)
        {
            return Err("有连接或配对请求，请在结束后重试更新".to_owned());
        }
        self.stopping_for_update.store(true, Ordering::Release);
        Ok(())
    }

    /// Registration and revocation serialize on trusted state, including connections whose
    /// handshake completed before the user revoked the certificate.
    pub fn register_session(&self, session: &Arc<DirectHostSession>) -> Result<(), String> {
        let _trust = self
            .trusted
            .lock()
            .map_err(|_| "Host trust state is unavailable")?;
        if !self.allowlist.contains(session.peer_fingerprint()) {
            return Err("Receiver trust was revoked".to_owned());
        }
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| "Host session state is unavailable")?;
        if self.stopping_for_update.load(Ordering::Acquire) {
            return Err("Host is stopping for an update".to_owned());
        }
        sessions.retain(|_, session| session.strong_count() > 0);
        sessions.insert(
            session.peer_fingerprint().to_owned(),
            Arc::downgrade(session),
        );
        drop(sessions);
        if let Some(fingerprint) = transport_fingerprint(session.peer_fingerprint()) {
            self.record_connected(&fingerprint, device_activity::now_unix_ms());
        }
        Ok(())
    }

    /// The name a trusted receiver paired with, for session statistics; `None` when the
    /// fingerprint has no trust entry.
    pub fn client_name(&self, fingerprint: &str) -> Option<String> {
        let fingerprint = transport_fingerprint(fingerprint)?;
        self.trusted.lock().ok().and_then(|trusted| {
            trusted
                .iter()
                .find(|client| client.fingerprint == fingerprint)
                .map(|client| client.name.clone())
        })
    }

    /// Trusted receivers with their last connection time.
    pub fn client_views(&self) -> Result<Vec<ClientView>, String> {
        let clients = self.clients()?;
        let activity = self
            .device_activity
            .lock()
            .map_err(|_| "Host device activity is unavailable")?;
        Ok(client_views(clients, &activity))
    }

    #[cfg(test)]
    fn last_connected(&self, fingerprint: &str) -> Option<u64> {
        let fingerprint = transport_fingerprint(fingerprint)?;
        self.device_activity
            .lock()
            .ok()?
            .get(&fingerprint)
            .and_then(|activity| activity.last_connected_unix_ms)
    }

    fn record_connected(&self, fingerprint: &str, unix_ms: u64) {
        let Ok(mut activity) = self.device_activity.lock() else {
            return;
        };
        activity.insert(
            fingerprint.to_owned(),
            DeviceActivity {
                last_connected_unix_ms: Some(unix_ms),
            },
        );
        if let Some(directory) = &self.state_dir
            && let Err(error) = device_activity::save(directory, &activity)
        {
            eprintln!("lunet-host: last connection time was not saved: {error}");
        }
    }

    /// Closes this receiver's live session and forgets its activity, keeping its trust: the
    /// receiver can start a new session (active-session request, then subscribe) at once.
    /// Never reads or writes the trusted-clients file.
    pub fn disconnect(&self, fingerprint: &str) -> Result<bool, String> {
        let fingerprint = transport_fingerprint(fingerprint)
            .ok_or("A complete certificate fingerprint is required")?;
        self.activities
            .lock()
            .map_err(|_| "Host activity state is unavailable")?
            .remove(&fingerprint);
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| "Host session state is unavailable")?;
        let keys: Vec<String> = sessions
            .keys()
            .filter(|key| transport_fingerprint(key).as_ref() == Some(&fingerprint))
            .cloned()
            .collect();
        let mut closed = false;
        for key in keys {
            if let Some(session) = sessions.remove(&key).and_then(|session| session.upgrade()) {
                session.close(b"host-disconnected");
                closed = true;
            }
        }
        Ok(closed)
    }

    /// Ends every live session; the receivers stay trusted. Returns how many were closed.
    pub fn disconnect_current(&self) -> usize {
        let keys: Vec<String> = match self.sessions.lock() {
            Ok(sessions) => sessions
                .iter()
                .filter(|(_, session)| session.strong_count() > 0)
                .map(|(fingerprint, _)| fingerprint.clone())
                .collect(),
            Err(_) => return 0,
        };
        keys.into_iter()
            .filter(|fingerprint| self.disconnect(fingerprint).ok() == Some(true))
            .count()
    }

    /// Lets the operator force an IDR on a live session; `trigger` is that session's
    /// video-thread key-frame flag and is held weakly.
    pub fn attach_key_frame_trigger(&self, fingerprint: &str, trigger: &Arc<AtomicBool>) {
        let Some(fingerprint) = transport_fingerprint(fingerprint) else {
            return;
        };
        if let Ok(mut triggers) = self.key_frame_triggers.lock() {
            triggers.retain(|_, trigger| trigger.strong_count() > 0);
            triggers.insert(fingerprint, Arc::downgrade(trigger));
        }
    }

    /// Requests a key frame from this receiver's session, or from every live session with
    /// `None`; returns how many sessions were asked.
    pub fn request_key_frame(&self, fingerprint: Option<&str>) -> Result<usize, String> {
        let wanted = match fingerprint {
            Some(fingerprint) => Some(
                transport_fingerprint(fingerprint)
                    .ok_or("A complete certificate fingerprint is required")?,
            ),
            None => None,
        };
        let mut triggers = self
            .key_frame_triggers
            .lock()
            .map_err(|_| "Host session state is unavailable")?;
        triggers.retain(|_, trigger| trigger.strong_count() > 0);
        let mut requested = 0;
        for (key, trigger) in triggers.iter() {
            if wanted.as_ref().is_some_and(|wanted| wanted != key) {
                continue;
            }
            if let Some(trigger) = trigger.upgrade() {
                trigger.store(true, Ordering::Relaxed);
                requested += 1;
            }
        }
        Ok(requested)
    }

    /// Check expiry under the same lock as admission, operator decisions and confirmation.
    /// A receiver may leave without polling again, even after approval or rejection.
    fn live_pairings(
        &self,
    ) -> Result<MutexGuard<'_, HashMap<String, PendingPairing>>, &'static str> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "Host pairing state is unavailable")?;
        let now = Instant::now();
        pending.retain(|_, entry| now < entry.expires_at);
        Ok(pending)
    }

    pub fn revoke(&self, fingerprint: &str) -> Result<bool, String> {
        let fingerprint = transport_fingerprint(fingerprint)
            .ok_or("A complete certificate fingerprint is required")?;
        let mut pending = self.live_pairings()?;
        let mut trusted = self
            .trusted
            .lock()
            .map_err(|_| "Host trust state is unavailable")?;
        let retained: Vec<_> = trusted
            .iter()
            .filter(|client| client.fingerprint != fingerprint)
            .cloned()
            .collect();
        let removed = trusted.len() != retained.len();
        if let Some(directory) = &self.state_dir {
            save_trusted(directory, &retained)?;
        }
        *trusted = retained;
        self.allowlist
            .replace(trusted.iter().map(|client| client.fingerprint.clone()));
        pending.retain(|_, entry| entry.client_fingerprint != fingerprint);
        self.activities
            .lock()
            .map_err(|_| "Host activity state is unavailable")?
            .remove(&fingerprint);
        if let Some(session) = self
            .sessions
            .lock()
            .map_err(|_| "Host session state is unavailable")?
            .remove(&fingerprint)
            .and_then(|session| session.upgrade())
        {
            session.close(b"receiver-trust-revoked");
        }
        if let Ok(mut activity) = self.device_activity.lock() {
            forget_device_activity(&mut activity, self.state_dir.as_deref(), &fingerprint);
        }
        Ok(removed)
    }

    /// Approves the complete confirmation code displayed on both devices.
    pub fn approve(&self, code: &str) -> usize {
        self.decide(code, Decision::Approved)
    }

    /// Rejects the waiting requests with this complete confirmation code; the receiver is told
    /// on its next confirmation poll. Requests already approved are not withdrawn.
    pub fn reject(&self, code: &str) -> usize {
        self.decide(code, Decision::Rejected)
    }

    /// Approves the waiting request with this id (the window only ever sends the id, never the
    /// confirmation code). Returns 0 if the id is unknown or the request is no longer waiting.
    pub fn approve_request(&self, request_id: &str) -> usize {
        self.decide_request(request_id, Decision::Approved)
    }

    /// Rejects the waiting request with this id. Same rule as [`Self::approve_request`].
    pub fn reject_request(&self, request_id: &str) -> usize {
        self.decide_request(request_id, Decision::Rejected)
    }

    fn decide_request(&self, request_id: &str, decision: Decision) -> usize {
        let Ok(id) = uuid::Uuid::try_parse(request_id) else {
            return 0;
        };
        let request_id = id.hyphenated().to_string();
        let Ok(mut pending) = self.live_pairings() else {
            return 0;
        };
        match pending.get_mut(&request_id) {
            Some(entry) if entry.decision == Decision::Waiting => {
                entry.decision = decision;
                1
            }
            _ => 0,
        }
    }

    /// Pending requests for the host window, including the fingerprint (display only).
    pub fn ui_pending_pairings(&self) -> Vec<UiPendingPairing> {
        let Ok(pending) = self.live_pairings() else {
            return Vec::new();
        };
        let mut views: Vec<UiPendingPairing> = pending
            .iter()
            .filter(|(_, entry)| entry.decision != Decision::Rejected)
            .map(|(request_id, entry)| UiPendingPairing {
                request_id: request_id.clone(),
                client_name: entry.client_name.clone(),
                code: entry.code.clone(),
                approved: entry.decision == Decision::Approved,
                client_fingerprint: entry.client_fingerprint.clone(),
            })
            .collect();
        views.sort_by(|a, b| (&a.client_name, &a.request_id).cmp(&(&b.client_name, &b.request_id)));
        views
    }

    fn decide(&self, code: &str, decision: Decision) -> usize {
        let Some(code) = full_confirmation_code(code) else {
            return 0;
        };
        let Ok(mut pending) = self.live_pairings() else {
            return 0;
        };
        let mut decided = 0;
        for entry in pending.values_mut() {
            if entry.code == code && entry.decision == Decision::Waiting {
                entry.decision = decision;
                decided += 1;
            }
        }
        decided
    }

    /// Requests that are waiting or approved but not yet confirmed by the receiver.
    pub fn pending_pairings(&self) -> Vec<PendingPairingView> {
        let Ok(pending) = self.live_pairings() else {
            return Vec::new();
        };
        let mut views: Vec<PendingPairingView> = pending
            .iter()
            .filter(|(_, entry)| entry.decision != Decision::Rejected)
            .map(|(request_id, entry)| PendingPairingView {
                request_id: request_id.clone(),
                client_name: entry.client_name.clone(),
                code: entry.code.clone(),
                approved: entry.decision == Decision::Approved,
            })
            .collect();
        views.sort_by(|a, b| (&a.client_name, &a.request_id).cmp(&(&b.client_name, &b.request_id)));
        views
    }

    /// Names of trusted receivers with a live session.
    pub fn active_receivers(&self) -> Vec<String> {
        let live: Vec<String> = match self.sessions.lock() {
            Ok(sessions) => sessions
                .iter()
                .filter(|(_, session)| session.strong_count() > 0)
                .map(|(fingerprint, _)| fingerprint.clone())
                .collect(),
            Err(_) => return Vec::new(),
        };
        let Ok(trusted) = self.trusted.lock() else {
            return Vec::new();
        };
        live.iter()
            .map(|fingerprint| {
                let fingerprint = transport_fingerprint(fingerprint);
                trusted
                    .iter()
                    .find(|client| Some(&client.fingerprint) == fingerprint.as_ref())
                    .map_or_else(|| "未命名设备".to_owned(), |client| client.name.clone())
            })
            .collect()
    }

    pub fn activity_for(&self, fingerprint: &str) -> Option<Activity> {
        if !self.allowlist.contains(fingerprint) {
            return None;
        }
        self.activities
            .lock()
            .ok()?
            .get(&fingerprint.trim().to_ascii_lowercase())
            .cloned()
    }

    fn exchange(&self, payload: &[u8]) -> PairingRequestResult {
        let Ok(request) = serde_json::from_slice::<NearbyPairingRequest>(payload) else {
            return PairingRequestResult::rejected(b"invalid pairing request".to_vec());
        };
        let Some(client_fingerprint) = transport_fingerprint(&request.client_fingerprint) else {
            return PairingRequestResult::rejected(b"invalid client fingerprint".to_vec());
        };
        if lunet_stream_transport::SofaLinkMediaSubscriberId::new(&request.client_device_id)
            .is_err()
        {
            return PairingRequestResult::rejected(b"invalid client device identity".to_vec());
        }
        let code = pairing_confirmation_code(&self.host_fingerprint, &client_fingerprint);
        let request_id = uuid::Uuid::new_v4().to_string();
        let name: String = request.client_name.chars().take(64).collect();
        {
            let Ok(mut pending) = self.live_pairings() else {
                return PairingRequestResult::rejected(b"host state unavailable".to_vec());
            };
            if self.stopping_for_update.load(Ordering::Acquire) {
                return PairingRequestResult::rejected(b"host is updating".to_vec());
            }
            if pending.len() >= MAX_PENDING_PAIRINGS {
                return PairingRequestResult::rejected(b"too many pending pairings".to_vec());
            }
            pending.insert(
                request_id.clone(),
                PendingPairing {
                    expires_at: Instant::now() + PAIRING_TIMEOUT,
                    client_fingerprint: client_fingerprint.clone(),
                    client_device_id: request.client_device_id,
                    client_name: name.clone(),
                    code: code.clone(),
                    decision: if self.auto_approve {
                        Decision::Approved
                    } else {
                        Decision::Waiting
                    },
                },
            );
        }
        eprintln!(
            "lunet-host: pairing request from {name:?} ({client_fingerprint}); confirmation code {}{}",
            code,
            if self.auto_approve {
                " (auto-approved)"
            } else {
                " - compare the full code on the receiver, then type approve CODE (or reject CODE)"
            }
        );
        json_ok(&NearbyPairingResponse {
            request_id,
            confirmation_code: code,
            status: NearbyPairingStatus::Pending,
        })
    }

    fn confirm(&self, payload: &[u8]) -> PairingRequestResult {
        let Ok(request) = serde_json::from_slice::<NearbyPairingConfirmation>(payload) else {
            return PairingRequestResult::rejected(b"invalid confirmation".to_vec());
        };
        // Keep the pending lock through trust persistence. Otherwise a concurrent revoke
        // could finish after this request was removed but before it became trusted again.
        let Ok(mut pending) = self.live_pairings() else {
            return PairingRequestResult::rejected(b"host state unavailable".to_vec());
        };
        let entry = match pending.get(&request.request_id) {
            None => {
                return PairingRequestResult::rejected(
                    b"unknown or expired pairing request; start pairing again".to_vec(),
                );
            }
            Some(entry) if entry.decision == Decision::Waiting => {
                return json_ok(&NearbyPairingResponse {
                    request_id: request.request_id,
                    confirmation_code: entry.code.clone(),
                    status: NearbyPairingStatus::Pending,
                });
            }
            Some(_) => pending.remove(&request.request_id).expect("present"),
        };
        if entry.decision == Decision::Rejected {
            eprintln!(
                "lunet-host: pairing request from {:?} was rejected on the host",
                entry.client_name
            );
            return json_ok(&NearbyPairingResponse {
                request_id: request.request_id,
                confirmation_code: entry.code,
                status: NearbyPairingStatus::Rejected,
            });
        }
        if let Err(error) = self.persist_trusted(
            &entry.client_fingerprint,
            &entry.client_name,
            &entry.client_device_id,
        ) {
            eprintln!("lunet-host: pairing was not saved: {error}");
            return PairingRequestResult::rejected(
                b"host could not save pairing; start pairing again".to_vec(),
            );
        }
        json_ok(&NearbyPairingResponse {
            request_id: request.request_id,
            confirmation_code: entry.code,
            status: NearbyPairingStatus::Approved,
        })
    }

    fn persist_trusted(
        &self,
        fingerprint: &str,
        name: &str,
        device_id: &str,
    ) -> Result<(), String> {
        let mut trusted = self.trusted.lock().map_err(|_| "poisoned".to_owned())?;
        let mut changed = trusted.clone();
        changed.retain(|client| client.fingerprint != fingerprint);
        changed.push(TrustedClient {
            fingerprint: fingerprint.to_owned(),
            name: name.to_owned(),
            device_id: Some(device_id.to_owned()),
        });
        if let Some(directory) = &self.state_dir {
            save_trusted(directory, &changed)?;
        }
        *trusted = changed;
        self.allowlist.insert(fingerprint.to_owned());
        Ok(())
    }

    fn launch_steam(&self, fingerprint: &str, id: std::num::NonZeroU32) -> Result<(), String> {
        let mut last = self.steam_launch.lock().map_err(|_| "启动服务不可用")?;
        if last.is_some_and(|time| time.elapsed().as_secs() < 10) {
            return Err("主机刚发起过一次游戏启动，请稍后再试".into());
        }
        let dir = self.state_dir.as_deref().ok_or("主机尚未配置 Steam 游戏")?;
        let exe = crate::steam_launch::resolve(dir, id)?;
        if !self.allowlist.contains(fingerprint) {
            return Err("设备配对已撤销".into());
        }
        crate::steam_launch::start(&exe, id)?;
        *last = Some(std::time::Instant::now());
        Ok(())
    }

    fn active_session(&self, fingerprint: &str, payload: &[u8]) -> PairingRequestResult {
        if !self.allowlist.contains(fingerprint) {
            return PairingRequestResult::rejected(b"receiver trust was revoked".to_vec());
        }
        let Ok(request) = serde_json::from_slice::<NearbyPlaybackRequest>(payload) else {
            return PairingRequestResult::rejected(b"invalid playback request".to_vec());
        };
        let device_id = self.trusted.lock().ok().and_then(|trusted| {
            trusted
                .iter()
                .find(|client| client.fingerprint == fingerprint)
                .and_then(|client| client.device_id.clone())
        });
        let Some(client_device_id) = device_id else {
            return PairingRequestResult::rejected(
                b"pair again to bind the receiver device identity".to_vec(),
            );
        };
        if let Err(reason) = request.validate() {
            return PairingRequestResult::rejected(reason.into_bytes());
        }
        // Serialize the bounded encoder probe and commit. Never hold trust/activity
        // locks while the driver runs or the video worker prepares its replacement.
        let Ok(_negotiation) = self.negotiation.try_lock() else {
            return PairingRequestResult::rejected(
                "主机正在协商画质，请稍后重试".as_bytes().to_vec(),
            );
        };
        let previous = self.activity_for(fingerprint);
        let live = self.live_video.lock().ok().and_then(|weak| weak.upgrade());
        let current = previous.as_ref().filter(|old| {
            request.steam_app_id.is_none()
                && old.client_device_id == client_device_id
                && live
                    .as_ref()
                    .is_some_and(|control| control.session_id == old.video_session_id)
        });
        let bitrate_bps = self.mode.bitrate_bps.min(request.max_bitrate_bps);
        let selection = match self.selector.get() {
            Some(select) => select(
                self.mode,
                &request,
                current.zip(live.as_ref().map(|live| &live.settings)),
            ),
            None => self
                .mode
                .ranked_modes(&request, CodecPreference::H264, false)
                .into_iter()
                .next()
                .map(|mode| VideoSelection {
                    mode,
                    path: EncoderPath::Software,
                    new_subscription: false,
                })
                .ok_or_else(|| "无可用的 H.264 视频档位".to_owned()),
        };
        let VideoSelection {
            mode: video_mode,
            path: encoder_path,
            new_subscription,
        } = match selection {
            Ok(mode) => mode,
            Err(error) => return PairingRequestResult::rejected(error.into_bytes()),
        };
        let update = live.as_ref().filter(|control| {
            !new_subscription
                && current.is_some_and(|old| control.permits(old, video_mode, bitrate_bps))
        });
        let activity = if let (Some(old), Some(_)) = (current, update) {
            Activity {
                video_mode,
                encoder_path,
                bitrate_bps,
                ..old.clone()
            }
        } else {
            Activity {
                activity_id: format!("lunet-host-{}", uuid::Uuid::new_v4()),
                client_device_id,
                video_session_id: random_nonzero_u64(),
                audio_session_id: random_nonzero_u64(),
                bitrate_bps,
                video_mode,
                encoder_path,
                initial_modes: request
                    .video_capabilities
                    .modes
                    .iter()
                    .copied()
                    .filter(|mode| {
                        mode.width <= request.max_width
                            && mode.height <= request.max_height
                            && mode.fps <= request.max_fps
                            && request.codecs.contains(&mode.codec)
                    })
                    .collect(),
                initial_limit: request.max_bitrate_bps,
            }
        };
        let offer = NearbyActiveSession {
            activity_id: activity.activity_id.clone(),
            video_session_id: activity.video_session_id.to_string(),
            audio_session_id: activity.audio_session_id.to_string(),
            codec: video_mode.codec,
            media_profile: video_mode.media_profile,
            width: video_mode.width,
            height: video_mode.height,
            fps: video_mode.fps,
            bitrate_bps: activity.bitrate_bps,
            audio_enabled: self.audio_enabled,
            allow_gamepad_input: self.gamepad_available.load(Ordering::Acquire),
            allow_keyboard_mouse_input: true,
            adjustment_reason: None,
        };
        let mut accepted = match offer.negotiate(&request) {
            Ok(accepted) => accepted,
            Err(reason) => return PairingRequestResult::rejected(reason.into_bytes()),
        };
        accepted.adjustment_reason = self.mode.adjustment_reason(&request, video_mode);
        if !self.allowlist.contains(fingerprint) {
            return PairingRequestResult::rejected(b"receiver trust was revoked".to_vec());
        }
        if let Some(control) = update
            && let Err(reason) = control.apply(video_mode, encoder_path, bitrate_bps)
        {
            return PairingRequestResult::rejected(reason.into_bytes());
        }
        if let Some(id) = request.steam_app_id
            && let Err(reason) = self.launch_steam(fingerprint, id)
        {
            return PairingRequestResult::rejected(reason.into_bytes());
        }
        let Ok(mut activities) = self.activities.lock() else {
            return PairingRequestResult::rejected(b"host activity state unavailable".to_vec());
        };
        let key = fingerprint.trim().to_ascii_lowercase();
        if !self.allowlist.contains(fingerprint)
            || (previous.is_some() && activities.get(&key) != previous.as_ref())
        {
            return PairingRequestResult::rejected(
                b"receiver disconnected during negotiation".to_vec(),
            );
        }
        activities.insert(key, activity);
        json_ok(&accepted)
    }
}

fn load_trusted(path: &Path) -> Result<Vec<TrustedClient>, String> {
    crate::state_store::reject_link(path)?;
    match std::fs::read(path) {
        Ok(bytes) => {
            let file: TrustedClientsFile = serde_json::from_slice(&bytes)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if file.version != 1 {
                return Err(format!("{}: unsupported version", path.display()));
            }
            file.clients
                .into_iter()
                .map(|client| {
                    transport_fingerprint(&client.fingerprint)
                        .map(|fingerprint| TrustedClient {
                            fingerprint,
                            name: client.name,
                            device_id: client.device_id,
                        })
                        .ok_or_else(|| "Invalid fingerprint in trusted client state".to_owned())
                })
                .collect()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn save_trusted(directory: &Path, clients: &[TrustedClient]) -> Result<(), String> {
    let file = TrustedClientsFile {
        version: 1,
        clients: clients.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|error| error.to_string())?;
    crate::state_store::write_atomic(&directory.join(TRUSTED_CLIENTS_FILE), &bytes)
}

pub fn clients_in(directory: &Path) -> Result<Vec<TrustedClient>, String> {
    load_trusted(&directory.join(TRUSTED_CLIENTS_FILE))
}

/// Trusted receivers on disk right now, for `lunet-host status`; a running host persists every
/// approval and revocation before it answers, so this follows them without asking the host.
pub fn trusted_count_in(directory: &Path) -> Result<usize, String> {
    clients_in(directory).map(|clients| clients.len())
}

/// `clients` without a running host: trust entries plus recorded last connection times.
pub fn client_views_in(directory: &Path) -> Result<Vec<ClientView>, String> {
    let activity = device_activity::load(directory).unwrap_or_default();
    Ok(client_views(clients_in(directory)?, &activity))
}

/// Offline management requires the directory lifetime lock. A running host handles the same
/// command in its console so live connections are revoked as part of the same operation.
pub fn revoke_in(directory: &Path, fingerprint: &str) -> Result<bool, String> {
    let fingerprint = transport_fingerprint(fingerprint)
        .ok_or("A complete certificate fingerprint is required")?;
    let mut clients = clients_in(directory)?;
    let before = clients.len();
    clients.retain(|client| client.fingerprint != fingerprint);
    save_trusted(directory, &clients)?;
    match device_activity::load(directory) {
        Ok(mut activity) => forget_device_activity(&mut activity, Some(directory), &fingerprint),
        Err(error) => eprintln!("lunet-host: device activity was not updated: {error}"),
    }
    Ok(clients.len() != before)
}

/// Revocation has already succeeded. A failed activity write must not undo it.
fn forget_device_activity(
    activity: &mut DeviceActivityMap,
    directory: Option<&Path>,
    fingerprint: &str,
) {
    if activity.remove(fingerprint).is_some()
        && let Some(directory) = directory
        && let Err(error) = device_activity::save(directory, activity)
    {
        eprintln!("lunet-host: revoked device activity was not removed: {error}");
    }
}

fn json_ok(value: &impl Serialize) -> PairingRequestResult {
    match serde_json::to_vec(value) {
        Ok(bytes) => PairingRequestResult::ok(bytes),
        Err(_) => PairingRequestResult::rejected(b"response encoding failed".to_vec()),
    }
}

pub struct HostPairing(pub Arc<HostState>);

#[async_trait]
impl PairingRequestHandler for HostPairing {
    async fn handle_pairing_request(
        &self,
        context: PairingPeerContext,
        operation: PairingOperation,
        payload: Vec<u8>,
    ) -> PairingRequestResult {
        match (operation, context.certificate_fingerprint.as_deref()) {
            (PairingOperation::Exchange, _) => self.0.exchange(&payload),
            (PairingOperation::Confirm, _) => self.0.confirm(&payload),
            (PairingOperation::ActiveSession, Some(fingerprint)) => {
                let state = self.0.clone();
                let fingerprint = fingerprint.to_owned();
                tokio::task::spawn_blocking(move || state.active_session(&fingerprint, &payload))
                    .await
                    .unwrap_or_else(|_| {
                        PairingRequestResult::rejected(b"video negotiation failed".to_vec())
                    })
            }
            (PairingOperation::CurrentVideoMode, Some(fingerprint))
                if self.0.allowlist.contains(fingerprint) =>
            {
                json_ok(&self.0.mode.video_mode())
            }
            (_, Some(_)) => PairingRequestResult::rejected(b"receiver trust was revoked".to_vec()),
            (_, None) => PairingRequestResult::rejected(b"paired identity required".to_vec()),
        }
    }
}

pub struct HostAuthorizer(pub Arc<HostState>);

impl DirectSubscriptionAuthorizer for HostAuthorizer {
    fn authorize(
        &self,
        peer_fingerprint: &str,
        subscription: &SofaLinkMediaSubscription,
    ) -> Result<(), String> {
        let activity = self
            .0
            .activity_for(peer_fingerprint)
            .ok_or_else(|| "no active session was negotiated for this identity".to_owned())?;
        if subscription.subscriber_id.as_ref().map(|id| id.as_str())
            != Some(activity.client_device_id.as_str())
        {
            return Err("subscription does not match the paired device identity".to_owned());
        }
        if activity.video_mode.codec == SofaVideoCodec::Pyrowave {
            return Err("pyrowave codec is unsupported".to_owned());
        }
        if subscription.video_codecs.first() != Some(&activity.video_mode.codec) {
            return Err(format!(
                "subscription codec does not match negotiated {}",
                activity.video_mode.codec.label()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_stream_protocol::SofaReceiverVideoCapabilities;
    use lunet_stream_transport::SofaLinkCloseOutcome;
    use std::net::{Ipv4Addr, SocketAddr};

    const MODE: HostVideoMode = HostVideoMode {
        desktop: (1280, 720),
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_bps: 8_000_000,
    };

    fn context(fingerprint: Option<&str>) -> PairingPeerContext {
        PairingPeerContext {
            address: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 1),
            certificate_fingerprint: fingerprint.map(str::to_owned),
        }
    }

    fn playback(width: u32) -> Vec<u8> {
        serde_json::to_vec(&NearbyPlaybackRequest {
            steam_app_id: None,
            max_width: width,
            max_height: 1080,
            max_fps: 60,
            max_bitrate_bps: 20_000_000,
            codecs: vec![SofaVideoCodec::H264],
            video_capabilities: SofaReceiverVideoCapabilities {
                modes: vec![MODE.video_mode()],
                hdr_display: false,
            },
            prefer_quality: false,
        })
        .unwrap()
    }

    #[test]
    fn desktop_frame_rate_limits_always_advertise_a_valid_mode() {
        for (fps, expected) in [(1, 15), (15, 15), (120, 120), (360, 240)] {
            let host = HostVideoMode::for_desktop((1920, 1080), (1920, 1080), fps, 8_000_000);
            let mode = host.video_mode().validate().unwrap();
            assert_eq!(mode.fps, expected);
        }
    }

    #[test]
    fn receiver_requests_choose_independent_modes_without_changing_the_host_limits() {
        let host = HostVideoMode::for_desktop((3840, 2160), (3840, 2160), 240, 150_000_000);
        let state = HostState::new("host".into(), host, true, false, None).unwrap();
        let first = format!("sha256:{}", "1".repeat(64));
        let second = format!("sha256:{}", "2".repeat(64));
        state.persist_trusted(&first, "Phone", "phone").unwrap();
        state.persist_trusted(&second, "Tablet", "tablet").unwrap();
        let mut request: NearbyPlaybackRequest = serde_json::from_slice(&playback(1280)).unwrap();
        for (client, width, height, fps, bitrate) in [
            (&first, 1920, 1080, 60, 24_000_000),
            (&second, 1280, 720, 60, 12_000_000),
            (&first, 3840, 2160, 60, 80_000_000),
            (&first, 1920, 1080, 120, 40_000_000),
        ] {
            let target = SofaVideoMode {
                width,
                height,
                fps,
                ..MODE.video_mode()
            };
            request.max_width = width;
            request.max_height = height;
            request.max_fps = fps;
            request.max_bitrate_bps = bitrate;
            request.video_capabilities.modes = vec![MODE.video_mode(), target];
            let reply = state.active_session(client, &serde_json::to_vec(&request).unwrap());
            let accepted: NearbyActiveSession = serde_json::from_slice(&reply.payload).unwrap();
            assert_eq!(accepted.video_mode(), target);
            assert_eq!(accepted.bitrate_bps, bitrate);
            assert_eq!(accepted.adjustment_reason, None);
        }
        assert_eq!(
            state.activity_for(&second).unwrap().video_mode,
            MODE.video_mode()
        );
        assert_eq!(state.mode, host);
    }

    #[test]
    fn adjustment_identifies_desktop_limits_host_policy_and_missing_combinations() {
        let client = format!("sha256:{}", "1".repeat(64));
        let mut request: NearbyPlaybackRequest = serde_json::from_slice(&playback(2560)).unwrap();
        request.max_height = 1440;
        request.max_fps = 120;
        let hd = SofaVideoMode {
            width: 1920,
            height: 1080,
            ..MODE.video_mode()
        };
        request.video_capabilities.modes = vec![hd, MODE.video_mode()];
        let negotiate = |host: HostVideoMode, request: &NearbyPlaybackRequest| {
            let state = HostState::new("host".into(), host, true, false, None).unwrap();
            state.persist_trusted(&client, "Phone", "phone").unwrap();
            let reply = state.active_session(&client, &serde_json::to_vec(request).unwrap());
            let accepted: NearbyActiveSession = serde_json::from_slice(&reply.payload).unwrap();
            assert_eq!(accepted.video_mode(), hd);
            accepted.adjustment_reason.unwrap()
        };
        let desktop = HostVideoMode::for_desktop((1920, 1080), (3840, 2160), 60, 12_000_000);
        let reason = negotiate(desktop, &request);
        assert!(reason.contains("主机采集桌面 1920×1080"));
        assert!(reason.contains("主机帧率上限 60 FPS"));
        assert!(reason.contains("主机码率上限 12000 kbps"));
        assert!(!reason.contains("解码"));
        let capped = HostVideoMode::for_desktop((3840, 2160), (1920, 1080), 60, 40_000_000);
        assert_eq!(
            negotiate(capped, &request),
            "主机分辨率上限 1920×1080，主机帧率上限 60 FPS"
        );

        let host = HostVideoMode::for_desktop((7680, 4320), (7680, 4320), 240, 150_000_000);
        assert_eq!((host.width, host.height), (3840, 2160));
        host.video_mode().validate().unwrap();
        assert!(negotiate(host, &request).contains("接收端未提供解码档位 2560×1440 / 120 FPS"));
        request.codecs.push(SofaVideoCodec::H265);
        request.video_capabilities.modes.push(SofaVideoMode {
            width: 2560,
            height: 1440,
            fps: 120,
            codec: SofaVideoCodec::H265,
            ..hd
        });
        // The state without a Windows encoder selector accepts H.264 only.
        assert!(negotiate(host, &request).contains("主机编码器或编码设置"));
    }

    #[test]
    fn active_mode_changes_wait_for_worker_and_never_expand_an_existing_grant() {
        let client = format!("sha256:{}", "e".repeat(64));
        let state = HostState::new("host".into(), MODE, true, false, None).unwrap();
        state.persist_trusted(&client, "Phone", "phone").unwrap();
        let mut request: NearbyPlaybackRequest = serde_json::from_slice(&playback(1280)).unwrap();
        let low = SofaVideoMode {
            width: 640,
            height: 360,
            fps: 30,
            ..MODE.video_mode()
        };
        request.video_capabilities.modes.push(low);
        let ask = |request: &NearbyPlaybackRequest| {
            state.active_session(&client, &serde_json::to_vec(request).unwrap())
        };
        let first: NearbyActiveSession = serde_json::from_slice(&ask(&request).payload).unwrap();
        let id = first.video_session_id.parse().unwrap();
        let settings = crate::settings::SessionSettings {
            encoder: "auto".into(),
            encoder_quality: "balanced".into(),
            codec: "auto".into(),
            hdr: false,
            render_silence: false,
            clipboard: false,
            match_client_mode: false,
        };
        let (_owner, changes) = state.attach_video(id, settings.clone(), Some(8_000_000));
        let worker = std::thread::spawn(move || {
            let change = changes.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!((change.mode, change.aggregate_bps), (low, 4_000_000));
            change.reply.send(Ok(())).unwrap();
            let failed = changes.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(failed.mode, MODE.video_mode());
            failed.reply.send(Err("encoder busy".to_owned())).unwrap();
            let retry = changes.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(retry.mode, MODE.video_mode());
            retry.reply.send(Ok(())).unwrap();
        });
        request.max_width = 640;
        request.max_bitrate_bps = 4_000_000;
        let applied: NearbyActiveSession = serde_json::from_slice(&ask(&request).payload).unwrap();
        assert_eq!(applied.video_mode(), low);
        assert_eq!(applied.activity_id, first.activity_id);
        assert_eq!(applied.audio_session_id, first.audio_session_id);
        assert_eq!(applied.video_session_id, first.video_session_id);
        request.max_width = 1280;
        request.max_bitrate_bps = 8_000_000;
        let rejected = ask(&request);
        assert_eq!(
            rejected.status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );
        assert_eq!(rejected.payload, b"encoder busy");
        assert_eq!(state.activity_for(&client).unwrap().video_mode, low);
        let restored: NearbyActiveSession = serde_json::from_slice(&ask(&request).payload).unwrap();
        assert_eq!(restored.video_mode(), first.video_mode());
        assert_eq!(restored.video_session_id, first.video_session_id);
        worker.join().unwrap();

        // A different cadence outside the original inventory needs a new decoder subscription.
        request.video_capabilities.modes = vec![SofaVideoMode {
            fps: 30,
            ..MODE.video_mode()
        }];
        let other: NearbyActiveSession = serde_json::from_slice(&ask(&request).payload).unwrap();
        assert_ne!(other.video_session_id, first.video_session_id);
        let (_owner, changes) = state.attach_video(
            other.video_session_id.parse().unwrap(),
            settings.clone(),
            Some(5_000_000),
        );
        let raised: NearbyActiveSession = serde_json::from_slice(&ask(&request).payload).unwrap();
        assert_ne!(raised.video_session_id, other.video_session_id);
        assert!(matches!(changes.try_recv(), Err(mpsc::TryRecvError::Empty)));

        // An operator's pending next-session policy cannot be applied in-place,
        // even if the mode and budget would fit the old subscription.
        let (_owner, changes) =
            state.attach_video(raised.video_session_id.parse().unwrap(), settings, None);
        state.set_video_selector(Box::new(|_, _, running| {
            let (active, _) = running.unwrap();
            Ok(VideoSelection {
                mode: active.video_mode,
                path: active.encoder_path,
                new_subscription: true,
            })
        }));
        let next: NearbyActiveSession = serde_json::from_slice(&ask(&request).payload).unwrap();
        assert_ne!(next.video_session_id, raised.video_session_id);
        assert!(matches!(changes.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[tokio::test]
    async fn pairing_requires_approval_then_trusts_and_persists_the_client() {
        let dir = std::env::temp_dir().join(format!("lunet-host-test-{}", uuid::Uuid::new_v4()));
        let host_fp = format!("sha256:{}", "a".repeat(64));
        let client_hex = "b".repeat(64);
        let client_fp = format!("sha256:{client_hex}");
        let state = HostState::new(host_fp.clone(), MODE, true, false, Some(dir.clone())).unwrap();
        let handler = HostPairing(state.clone());
        let exchange = serde_json::to_vec(&NearbyPairingRequest {
            client_device_id: "phone".into(),
            client_fingerprint: client_hex.clone(),
            client_name: "Phone".into(),
        })
        .unwrap();
        let response = handler
            .handle_pairing_request(context(None), PairingOperation::Exchange, exchange)
            .await;
        let response: NearbyPairingResponse = serde_json::from_slice(&response.payload).unwrap();
        assert_eq!(response.status, NearbyPairingStatus::Pending);
        assert_eq!(
            response.confirmation_code,
            pairing_confirmation_code(&host_fp, &client_fp)
        );

        let confirm = serde_json::to_vec(&NearbyPairingConfirmation {
            request_id: response.request_id.clone(),
        })
        .unwrap();
        let pending = handler
            .handle_pairing_request(context(None), PairingOperation::Confirm, confirm.clone())
            .await;
        let pending: NearbyPairingResponse = serde_json::from_slice(&pending.payload).unwrap();
        assert_eq!(pending.status, NearbyPairingStatus::Pending);
        assert!(!state.allowlist().contains(&client_fp));

        assert_eq!(state.approve("abc"), 0, "short prefixes never approve");
        assert_eq!(state.approve(&response.confirmation_code[..8]), 0);
        assert_eq!(state.approve(&response.confirmation_code), 1);
        let approved = handler
            .handle_pairing_request(context(None), PairingOperation::Confirm, confirm.clone())
            .await;
        let approved: NearbyPairingResponse = serde_json::from_slice(&approved.payload).unwrap();
        assert_eq!(approved.status, NearbyPairingStatus::Approved);
        assert!(state.allowlist().contains(&client_fp));
        let replay = handler
            .handle_pairing_request(context(None), PairingOperation::Confirm, confirm)
            .await;
        assert_eq!(
            replay.status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );

        let reloaded = HostState::new(host_fp, MODE, true, false, Some(dir.clone())).unwrap();
        assert!(reloaded.allowlist().contains(&client_fp));
        assert_eq!(reloaded.trusted_count(), 1);

        // Session statistics name the receiver from its trust entry (any fingerprint spelling).
        assert_eq!(state.client_name(&client_fp).as_deref(), Some("Phone"));
        assert_eq!(
            state
                .client_name(&client_hex.to_ascii_uppercase())
                .as_deref(),
            Some("Phone")
        );
        assert_eq!(
            state.client_name(&format!("sha256:{}", "c".repeat(64))),
            None
        );
        assert_eq!(state.client_name("sha256:bb"), None);
        // `status` counts the trust file, which follows approve (above) and revoke live.
        assert_eq!(trusted_count_in(&dir), Ok(1));
        assert!(state.revoke(&client_fp).unwrap());
        assert_eq!(trusted_count_in(&dir), Ok(0));
        assert_eq!(state.client_name(&client_fp), None, "revoked: no name");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn host_rejection_needs_the_full_code_and_reaches_the_receiver() {
        let host_fp = format!("sha256:{}", "a".repeat(64));
        let state = HostState::new(host_fp.clone(), MODE, true, false, None).unwrap();
        let handler = HostPairing(state.clone());
        let mut requests = Vec::new();
        for (hex, name) in [("d", "Phone D"), ("e", "Phone E")] {
            let exchange = serde_json::to_vec(&NearbyPairingRequest {
                client_device_id: format!("phone-{hex}"),
                client_fingerprint: hex.repeat(64),
                client_name: name.into(),
            })
            .unwrap();
            let response = handler
                .handle_pairing_request(context(None), PairingOperation::Exchange, exchange)
                .await;
            let response: NearbyPairingResponse =
                serde_json::from_slice(&response.payload).unwrap();
            requests.push(response);
        }
        let (rejected, approved) = (&requests[0], &requests[1]);
        let views = state.pending_pairings();
        assert_eq!(
            views
                .iter()
                .map(|view| (view.client_name.as_str(), view.approved))
                .collect::<Vec<_>>(),
            [("Phone D", false), ("Phone E", false)]
        );
        assert_eq!(views[0].code, rejected.confirmation_code);

        assert_eq!(state.reject(&rejected.confirmation_code[..31]), 0);
        assert_eq!(state.reject(&rejected.confirmation_code), 1);
        assert_eq!(
            state.reject(&rejected.confirmation_code),
            0,
            "already decided"
        );
        assert_eq!(
            state.approve(&rejected.confirmation_code),
            0,
            "rejection is final"
        );
        assert_eq!(state.approve(&approved.confirmation_code), 1);
        assert_eq!(
            state.reject(&approved.confirmation_code),
            0,
            "approval is not withdrawn"
        );
        let views = state.pending_pairings();
        assert_eq!(views.len(), 1);
        assert!(views[0].approved);

        let confirm = |request_id: &str| {
            serde_json::to_vec(&NearbyPairingConfirmation {
                request_id: request_id.to_owned(),
            })
            .unwrap()
        };
        let answer = handler
            .handle_pairing_request(
                context(None),
                PairingOperation::Confirm,
                confirm(&rejected.request_id),
            )
            .await;
        let answer: NearbyPairingResponse = serde_json::from_slice(&answer.payload).unwrap();
        assert_eq!(answer.status, NearbyPairingStatus::Rejected);
        assert!(
            !state
                .allowlist()
                .contains(&format!("sha256:{}", "d".repeat(64)))
        );
        let replay = handler
            .handle_pairing_request(
                context(None),
                PairingOperation::Confirm,
                confirm(&rejected.request_id),
            )
            .await;
        assert_eq!(
            replay.status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );
        let answer = handler
            .handle_pairing_request(
                context(None),
                PairingOperation::Confirm,
                confirm(&approved.request_id),
            )
            .await;
        let answer: NearbyPairingResponse = serde_json::from_slice(&answer.payload).unwrap();
        assert_eq!(answer.status, NearbyPairingStatus::Approved);
        assert!(state.pending_pairings().is_empty());
        assert!(state.active_receivers().is_empty());
    }

    fn pairing_exchange() -> Vec<u8> {
        serde_json::to_vec(&NearbyPairingRequest {
            client_device_id: "phone-ui".into(),
            client_fingerprint: "d".repeat(64),
            client_name: "Pixel".into(),
        })
        .unwrap()
    }

    #[test]
    fn update_waits_for_pairing_then_blocks_new_admissions() {
        let state = HostState::new("host".to_owned(), MODE, true, false, None).unwrap();
        let request: NearbyPairingResponse =
            serde_json::from_slice(&state.exchange(&pairing_exchange()).payload).unwrap();
        assert!(state.stop_for_update_if_idle().is_err());
        assert_eq!(state.reject_request(&request.request_id), 1);
        state.stop_for_update_if_idle().unwrap();
        assert_eq!(
            state.exchange(&pairing_exchange()).status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );
    }

    fn expire_pairing(state: &HostState, id: &str) {
        let mut pending = state.pending.lock().unwrap();
        pending.get_mut(id).unwrap().expires_at -= Duration::from_secs(120);
    }

    #[test]
    fn expired_requests_cannot_be_shown_decided_or_confirmed() {
        let host_fp = format!("sha256:{}", "a".repeat(64));
        let state = HostState::new(host_fp, MODE, true, false, None).unwrap();
        let expired = || {
            let response: NearbyPairingResponse =
                serde_json::from_slice(&state.exchange(&pairing_exchange()).payload).unwrap();
            expire_pairing(&state, &response.request_id);
            response
        };
        // Give each path a newly expired request, without relying on a prior UI refresh.
        expired();
        assert!(state.ui_pending_pairings().is_empty());
        expired();
        assert!(state.pending_pairings().is_empty());
        assert_eq!(state.approve_request(&expired().request_id), 0);
        assert_eq!(state.approve(&expired().confirmation_code), 0);

        let response: NearbyPairingResponse =
            serde_json::from_slice(&state.exchange(&pairing_exchange()).payload).unwrap();
        assert_eq!(state.approve_request(&response.request_id), 1);
        expire_pairing(&state, &response.request_id);
        let confirm = serde_json::to_vec(&NearbyPairingConfirmation {
            request_id: response.request_id,
        })
        .unwrap();
        assert_eq!(
            state.confirm(&confirm).status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );
        assert_eq!(state.trusted_count(), 0);
        assert!(
            !state
                .allowlist()
                .contains(&format!("sha256:{}", "d".repeat(64)))
        );
    }

    #[test]
    fn expired_pairing_frees_a_slot_without_discarding_live_requests() {
        let host_fp = format!("sha256:{}", "a".repeat(64));
        let state = HostState::new(host_fp, MODE, true, false, None).unwrap();
        let payload = pairing_exchange();
        let requests: Vec<NearbyPairingResponse> = (0..MAX_PENDING_PAIRINGS)
            .map(|_| serde_json::from_slice(&state.exchange(&payload).payload).unwrap())
            .collect();
        let abandoned = &requests[0].request_id;
        assert_eq!(state.reject_request(abandoned), 1);
        assert_eq!(
            state.exchange(&payload).status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );
        expire_pairing(&state, abandoned);
        assert_eq!(
            state.exchange(&payload).status,
            lunet_stream_protocol::PairingResponseStatus::Ok
        );
        assert_eq!(state.pending_pairings().len(), MAX_PENDING_PAIRINGS);
        assert_eq!(state.approve_request(&requests[1].request_id), 1);
    }

    #[tokio::test]
    async fn window_decides_a_waiting_request_by_id_only() {
        let host_fp = format!("sha256:{}", "a".repeat(64));
        let state = HostState::new(host_fp, MODE, true, false, None).unwrap();
        let handler = HostPairing(state.clone());
        let exchange = pairing_exchange();
        let response = handler
            .handle_pairing_request(context(None), PairingOperation::Exchange, exchange)
            .await;
        let response: NearbyPairingResponse = serde_json::from_slice(&response.payload).unwrap();
        let pending = state.ui_pending_pairings();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].request_id, response.request_id);
        assert_eq!(
            pending[0].client_fingerprint,
            format!("sha256:{}", "d".repeat(64))
        );
        assert_eq!(state.approve_request("not-a-uuid"), 0);
        assert_eq!(
            state.approve_request(&"0".repeat(32)),
            0,
            "a confirmation code is not an id"
        );
        assert_eq!(state.reject_request(&response.request_id), 1);
        assert_eq!(
            state.approve_request(&response.request_id),
            0,
            "already decided"
        );
        assert!(
            state.pending_pairings().is_empty(),
            "rejected requests are hidden"
        );
    }

    #[tokio::test]
    async fn dedicated_encoder_uses_a_probed_mode_and_honours_the_receiver_priority() {
        let client = format!("sha256:{}", "f".repeat(64));
        let host = HostVideoMode {
            desktop: (1920, 1080),
            width: 1920,
            height: 1080,
            ..MODE
        };
        let state = HostState::new(
            format!("sha256:{}", "a".repeat(64)),
            host,
            true,
            false,
            None,
        )
        .unwrap();
        state.persist_trusted(&client, "Phone", "phone").unwrap();
        let mut request: NearbyPlaybackRequest = serde_json::from_slice(&playback(1920)).unwrap();
        let quality = SofaVideoMode {
            fps: 30,
            ..host.video_mode()
        };
        let smooth = MODE.video_mode();
        let stretched = SofaVideoMode {
            width: 1600,
            ..host.video_mode()
        };
        request.video_capabilities.modes = vec![quality, smooth, stretched];
        for (prefer_quality, max_height, expected) in [
            (false, 1080, smooth),
            (true, 1080, quality),
            (true, 720, smooth),
        ] {
            request.prefer_quality = prefer_quality;
            request.max_height = max_height;
            let reply = state.active_session(&client, &serde_json::to_vec(&request).unwrap());
            let active: NearbyActiveSession = serde_json::from_slice(&reply.payload).unwrap();
            assert_eq!(active.video_mode(), expected);
            assert!(active.adjustment_reason.is_some());
            assert_eq!(state.activity_for(&client).unwrap().video_mode, expected);
        }
        request.video_capabilities.modes = vec![stretched];
        request.max_height = 1080;
        let reply = state.active_session(&client, &serde_json::to_vec(&request).unwrap());
        assert_eq!(
            reply.status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );
        assert_eq!(state.activity_for(&client).unwrap().video_mode, smooth);
    }

    #[tokio::test]
    async fn active_session_negotiates_and_gates_the_subscription() {
        let client_fp = format!("sha256:{}", "c".repeat(64));
        let state = HostState::new(
            format!("sha256:{}", "a".repeat(64)),
            MODE,
            false,
            true,
            None,
        )
        .unwrap();
        let handler = HostPairing(state.clone());
        let anonymous = handler
            .handle_pairing_request(
                context(None),
                PairingOperation::ActiveSession,
                playback(1920),
            )
            .await;
        assert_eq!(
            anonymous.status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );
        state
            .persist_trusted(&client_fp, "Phone", "phone-device")
            .unwrap();
        let too_small = handler
            .handle_pairing_request(
                context(Some(&client_fp)),
                PairingOperation::ActiveSession,
                playback(640),
            )
            .await;
        assert_eq!(
            too_small.status,
            lunet_stream_protocol::PairingResponseStatus::Rejected
        );

        let mut capped: NearbyPlaybackRequest = serde_json::from_slice(&playback(1920)).unwrap();
        capped.max_bitrate_bps = 3_000_000;
        let accepted = handler
            .handle_pairing_request(
                context(Some(&client_fp)),
                PairingOperation::ActiveSession,
                serde_json::to_vec(&capped).unwrap(),
            )
            .await;
        let session: NearbyActiveSession = serde_json::from_slice(&accepted.payload).unwrap();
        assert_eq!(
            (session.width, session.height, session.fps),
            (1280, 720, 60)
        );
        assert!(!session.audio_enabled && !session.allow_gamepad_input);
        let activity = state.activity_for(&client_fp).unwrap();
        assert_eq!(session.bitrate_bps, 3_000_000);
        assert_eq!(activity.bitrate_bps, 3_000_000);
        assert_eq!(activity.client_device_id, "phone-device");
        assert_eq!(
            session.video_session_id,
            activity.video_session_id.to_string()
        );

        let mode = handler
            .handle_pairing_request(
                context(Some(&client_fp)),
                PairingOperation::CurrentVideoMode,
                Vec::new(),
            )
            .await;
        let mode: SofaVideoMode = serde_json::from_slice(&mode.payload).unwrap();
        assert_eq!(mode, MODE.video_mode());

        let authorizer = HostAuthorizer(state);
        let matching = SofaLinkMediaSubscription::new([SofaVideoCodec::H264])
            .with_subscriber_id("phone-device")
            .unwrap();
        assert!(authorizer.authorize(&client_fp, &matching).is_ok());
        let other = format!("sha256:{}", "d".repeat(64));
        assert!(authorizer.authorize(&other, &matching).is_err());
        let activity_as_identity = SofaLinkMediaSubscription::new([SofaVideoCodec::H264])
            .with_subscriber_id(&session.activity_id)
            .unwrap();
        assert!(
            authorizer
                .authorize(&client_fp, &activity_as_identity)
                .is_err()
        );
        let wrong_id = SofaLinkMediaSubscription::new([SofaVideoCodec::H264])
            .with_subscriber_id("other")
            .unwrap();
        assert!(authorizer.authorize(&client_fp, &wrong_id).is_err());
        let h265 = SofaLinkMediaSubscription::new([SofaVideoCodec::H265])
            .with_subscriber_id("phone-device")
            .unwrap();
        assert!(authorizer.authorize(&client_fp, &h265).is_err());
    }

    // Keep QUIC running while these two loopback tests persist device state synchronously.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn revocation_disconnects_live_tls_and_rejects_reconnect_and_old_activity() {
        use lunet_stream_transport::{
            DirectHostConfig, DirectHostListener, DirectQuicStreamConnector,
            SofaLinkClientIdentity, SofaLinkHostIdentity, StreamConnectRequest, StreamConnector,
        };
        use std::time::Duration;
        let directory = std::env::temp_dir().join(format!("lunet-revoke-{}", uuid::Uuid::new_v4()));
        let identity = SofaLinkHostIdentity::generate().unwrap();
        let host_fp = identity.certificate_fingerprint().to_owned();
        let client = SofaLinkClientIdentity::generate().unwrap();
        let client_fp = client.certificate_fingerprint().to_owned();
        let state =
            HostState::new(host_fp.clone(), MODE, true, false, Some(directory.clone())).unwrap();
        state
            .persist_trusted(&client_fp, "Phone", "phone-device")
            .unwrap();
        state.active_session(&client_fp, &playback(1920));
        let activity = state.activity_for(&client_fp).unwrap();
        let listener = DirectHostListener::bind(DirectHostConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity,
            client_allowlist: state.allowlist(),
            pairing_handler: Some(Arc::new(HostPairing(state.clone()))),
            subscription_authorizer: Arc::new(HostAuthorizer(state.clone())),
            media_fec: None,
            protocol: Default::default(),
        })
        .unwrap();
        let connect = || StreamConnectRequest {
            server_addr: listener.local_addr(),
            host_certificate_fingerprint: host_fp.clone(),
            client_identity: client.clone(),
        };
        let receiver = DirectQuicStreamConnector.connect(connect()).await.unwrap();
        let subscription = SofaLinkMediaSubscription::new([SofaVideoCodec::H264])
            .with_subscriber_id(&activity.client_device_id)
            .unwrap();
        receiver
            .subscribe_media_downstream(subscription.clone(), Duration::from_secs(3))
            .await
            .unwrap();
        let host = Arc::new(
            tokio::time::timeout(Duration::from_secs(3), listener.accept())
                .await
                .unwrap()
                .unwrap(),
        );
        state.register_session(&host).unwrap();
        assert!(state.stop_for_update_if_idle().is_err());
        assert!(state.revoke(&client_fp).unwrap());
        let closed = tokio::time::timeout(Duration::from_secs(3), receiver.wait_closed_outcome())
            .await
            .unwrap();
        assert_eq!(
            closed,
            SofaLinkCloseOutcome::PeerApplicationClosed {
                error_code: 0,
                reason: b"receiver-trust-revoked".to_vec(),
            }
        );
        assert!(!state.allowlist.contains(&client_fp));
        assert!(state.activity_for(&client_fp).is_none());
        assert!(state.register_session(&host).is_err());
        assert!(
            HostAuthorizer(state.clone())
                .authorize(&client_fp, &subscription)
                .is_err()
        );
        assert!(clients_in(&directory).unwrap().is_empty());
        if let Ok(reconnected) = DirectQuicStreamConnector.connect(connect()).await {
            assert!(
                reconnected
                    .subscribe_media_downstream(subscription, Duration::from_secs(3))
                    .await
                    .is_err()
            );
        }
        listener.close(b"test-complete");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn disconnect_closes_the_session_but_keeps_trust_and_records_last_connection() {
        use lunet_stream_transport::{
            DirectHostConfig, DirectHostListener, DirectQuicStreamConnector,
            SofaLinkClientIdentity, SofaLinkHostIdentity, StreamConnectRequest, StreamConnector,
        };
        use std::time::Duration;
        let directory =
            std::env::temp_dir().join(format!("lunet-disconnect-{}", uuid::Uuid::new_v4()));
        let identity = SofaLinkHostIdentity::generate().unwrap();
        let host_fp = identity.certificate_fingerprint().to_owned();
        let client = SofaLinkClientIdentity::generate().unwrap();
        let client_fp = client.certificate_fingerprint().to_owned();
        let state =
            HostState::new(host_fp.clone(), MODE, true, false, Some(directory.clone())).unwrap();
        state
            .persist_trusted(&client_fp, "Phone", "phone-device")
            .unwrap();
        let trust_file = directory.join(TRUSTED_CLIENTS_FILE);
        let trust_before = std::fs::read(&trust_file).unwrap();
        let modified_before = std::fs::metadata(&trust_file).unwrap().modified().unwrap();
        state.active_session(&client_fp, &playback(1920));
        let activity = state.activity_for(&client_fp).unwrap();
        let listener = DirectHostListener::bind(DirectHostConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity,
            client_allowlist: state.allowlist(),
            pairing_handler: Some(Arc::new(HostPairing(state.clone()))),
            subscription_authorizer: Arc::new(HostAuthorizer(state.clone())),
            media_fec: None,
            protocol: Default::default(),
        })
        .unwrap();
        let receiver = DirectQuicStreamConnector
            .connect(StreamConnectRequest {
                server_addr: listener.local_addr(),
                host_certificate_fingerprint: host_fp.clone(),
                client_identity: client.clone(),
            })
            .await
            .unwrap();
        let subscription = SofaLinkMediaSubscription::new([SofaVideoCodec::H264])
            .with_subscriber_id(&activity.client_device_id)
            .unwrap();
        receiver
            .subscribe_media_downstream(subscription, Duration::from_secs(3))
            .await
            .unwrap();
        let host = Arc::new(
            tokio::time::timeout(Duration::from_secs(3), listener.accept())
                .await
                .unwrap()
                .unwrap(),
        );
        assert_eq!(state.last_connected(&client_fp), None);
        let before = device_activity::now_unix_ms();
        state.register_session(&host).unwrap();
        let connected = state.last_connected(&client_fp).unwrap();
        assert!(connected >= before);
        let stored_fp = transport_fingerprint(&client_fp).unwrap();
        assert_eq!(
            device_activity::load(&directory).unwrap()[&stored_fp].last_connected_unix_ms,
            Some(connected),
            "persisted in the state store"
        );
        let views = client_views_in(&directory).unwrap();
        assert_eq!(views.len(), 1);
        let json = serde_json::to_value(&views[0]).unwrap();
        assert_eq!(json["fingerprint"], stored_fp.as_str());
        assert_eq!(json["lastConnectedUnixMs"], connected);

        assert!(
            state.disconnect(&client_fp[..20]).is_err(),
            "full fingerprint"
        );
        assert!(state.disconnect(&client_fp.to_ascii_uppercase()).unwrap());
        let closed = tokio::time::timeout(Duration::from_secs(3), receiver.wait_closed_outcome())
            .await
            .unwrap();
        assert_eq!(
            closed,
            SofaLinkCloseOutcome::PeerApplicationClosed {
                error_code: 0,
                reason: b"host-disconnected".to_vec(),
            }
        );
        assert!(!state.disconnect(&client_fp).unwrap(), "nothing live");
        // Trust is untouched: same file, still allowlisted, reconnect registers again.
        assert_eq!(std::fs::read(&trust_file).unwrap(), trust_before);
        assert_eq!(
            std::fs::metadata(&trust_file).unwrap().modified().unwrap(),
            modified_before
        );
        assert!(state.allowlist.contains(&client_fp));
        assert_eq!(state.trusted_count(), 1);
        assert!(
            state.activity_for(&client_fp).is_none(),
            "old activity ends"
        );
        assert!(state.register_session(&host).is_ok());
        listener.close(b"test-complete");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn key_frame_requests_reach_live_session_triggers_only() {
        let state = HostState::new("host".to_owned(), MODE, true, false, None).unwrap();
        let phone = format!("sha256:{}", "c".repeat(64));
        let tablet = format!("sha256:{}", "d".repeat(64));
        assert_eq!(state.request_key_frame(None), Ok(0));
        let phone_key = Arc::new(AtomicBool::new(false));
        let tablet_key = Arc::new(AtomicBool::new(false));
        state.attach_key_frame_trigger(&phone, &phone_key);
        state.attach_key_frame_trigger(&tablet, &tablet_key);
        assert!(state.request_key_frame(Some("sha256:cc")).is_err());
        assert_eq!(
            state.request_key_frame(Some(&phone.to_ascii_uppercase())),
            Ok(1)
        );
        assert!(phone_key.swap(false, Ordering::Relaxed));
        assert!(!tablet_key.load(Ordering::Relaxed));
        assert_eq!(state.request_key_frame(None), Ok(2));
        assert!(phone_key.load(Ordering::Relaxed) && tablet_key.load(Ordering::Relaxed));
        drop(tablet_key);
        assert_eq!(
            state.request_key_frame(Some(&tablet)),
            Ok(0),
            "session ended"
        );
        assert_eq!(state.request_key_frame(None), Ok(1));
    }

    #[test]
    fn client_pages_fit_their_budget_and_cover_every_entry_once() {
        let views = client_views(
            (0..50)
                .map(|index| TrustedClient {
                    fingerprint: format!("sha256:{index:064x}"),
                    name: format!("Phone {index}"),
                    device_id: Some(format!("phone-{index}")),
                })
                .collect(),
            &DeviceActivityMap::new(),
        );
        let (mut offset, mut seen) = (0, Vec::new());
        loop {
            let page = client_page(&views, offset, 1_024).unwrap();
            assert!(page.len() <= 1_024, "{}", page.len());
            let page: ClientPageReply = serde_json::from_str(&page).unwrap();
            assert_eq!(page.total, 50);
            assert_eq!(page.offset, offset);
            seen.extend(page.clients);
            match page.next {
                Some(next) => offset = next,
                None => break,
            }
        }
        assert_eq!(seen, views);
        // Empty list and the end offset: one empty last page; beyond it: an error.
        let empty: ClientPageReply =
            serde_json::from_str(&client_page(&[], 0, 1_024).unwrap()).unwrap();
        assert!(empty.clients.is_empty() && empty.next.is_none());
        assert!(client_page(&views, 50, 1_024).is_ok());
        assert!(client_page(&views, 51, 1_024).is_err());
        // An entry that alone exceeds the page is an error, never an endless empty page.
        assert!(client_page(&views, 0, 200).is_err());
    }

    #[test]
    fn revoke_removes_the_device_activity_entry_online_and_offline() {
        let directory =
            std::env::temp_dir().join(format!("lunet-activity-revoke-{}", uuid::Uuid::new_v4()));
        crate::state_store::private_directory(&directory).unwrap();
        let phone = format!("sha256:{}", "a".repeat(64));
        let tablet = format!("sha256:{}", "b".repeat(64));
        let state = HostState::new(
            "host".to_owned(),
            MODE,
            true,
            false,
            Some(directory.clone()),
        )
        .unwrap();
        state.persist_trusted(&phone, "Phone", "phone").unwrap();
        state.persist_trusted(&tablet, "Tablet", "tablet").unwrap();
        state.record_connected(&phone, 1_000);
        state.record_connected(&tablet, 2_000);

        // Running host: the console revoke.
        assert!(state.revoke(&phone.to_ascii_uppercase()).unwrap());
        assert_eq!(state.last_connected(&phone), None);
        let stored = device_activity::load(&directory).unwrap();
        assert!(!stored.contains_key(&phone), "removed from the file");
        assert_eq!(
            stored[&tablet].last_connected_unix_ms,
            Some(2_000),
            "others kept"
        );
        // Revoking an unknown device still clears a stale activity entry.
        let stale = format!("sha256:{}", "c".repeat(64));
        state.record_connected(&stale, 3_000);
        assert!(!state.revoke(&stale).unwrap());
        assert!(
            !device_activity::load(&directory)
                .unwrap()
                .contains_key(&stale)
        );
        drop(state);

        // No running host: `lunet-host revoke` on the state directory.
        assert!(revoke_in(&directory, &tablet).unwrap());
        assert!(device_activity::load(&directory).unwrap().is_empty());
        assert!(client_views_in(&directory).unwrap().is_empty());
        // An unreadable activity file never fails the revocation.
        std::fs::write(
            directory.join(device_activity::DEVICE_ACTIVITY_FILE),
            b"not json",
        )
        .unwrap();
        assert!(!revoke_in(&directory, &tablet).unwrap());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unreadable_device_activity_never_blocks_startup_or_trust() {
        let directory =
            std::env::temp_dir().join(format!("lunet-activity-bad-{}", uuid::Uuid::new_v4()));
        crate::state_store::private_directory(&directory).unwrap();
        std::fs::write(
            directory.join(device_activity::DEVICE_ACTIVITY_FILE),
            b"not json",
        )
        .unwrap();
        let state = HostState::new(
            "host".to_owned(),
            MODE,
            true,
            false,
            Some(directory.clone()),
        )
        .unwrap();
        let fingerprint = format!("sha256:{}", "e".repeat(64));
        state
            .persist_trusted(&fingerprint, "Phone", "phone-device")
            .unwrap();
        assert_eq!(state.client_views().unwrap().len(), 1);
        assert_eq!(state.last_connected(&fingerprint), None);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_trust_persistence_never_authorizes_a_client() {
        let directory =
            std::env::temp_dir().join(format!("lunet-trust-error-{}", uuid::Uuid::new_v4()));
        let state = HostState::new(
            "host".to_owned(),
            MODE,
            true,
            false,
            Some(directory.clone()),
        )
        .unwrap();
        std::fs::create_dir_all(directory.join(TRUSTED_CLIENTS_FILE)).unwrap();
        let fingerprint = format!("sha256:{}", "b".repeat(64));
        assert!(
            state
                .persist_trusted(&fingerprint, "Phone", "phone-device")
                .is_err()
        );
        assert!(!state.allowlist.contains(&fingerprint));
        assert!(state.clients().unwrap().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn negotiates_hdr10_hevc_and_av1_and_authorizes_matching_subscription() {
        use lunet_stream_protocol::{
            SofaMediaProfile, SofaReceiverVideoCapabilities, SofaVideoCodec,
        };
        let host_fp = format!("sha256:{}", "a".repeat(64));
        let client_fp = format!("sha256:{}", "c".repeat(64));
        let state = HostState::new(host_fp, MODE, true, false, None).unwrap();
        state
            .persist_trusted(&client_fp, "HDR Phone", "hdr-phone")
            .unwrap();
        let hdr = SofaMediaProfile::hdr10_main10_bt2020_pq_full_420();
        let sdr = SofaMediaProfile::sdr8_bt709_limited_420();
        state.set_video_selector(Box::new(move |host, request, _| {
            host.ranked_modes(request, CodecPreference::Auto, true)
                .into_iter()
                .find(|mode| {
                    [
                        (SofaVideoCodec::Av1, hdr),
                        (SofaVideoCodec::H265, hdr),
                        (SofaVideoCodec::H264, sdr),
                    ]
                    .contains(&(mode.codec, mode.media_profile))
                })
                .map(|mode| VideoSelection {
                    mode,
                    path: EncoderPath::HardwareD3d11,
                    new_subscription: false,
                })
                .ok_or_else(|| "no matching mode".into())
        }));

        let handler = HostPairing(state.clone());
        let mut req_payload: NearbyPlaybackRequest =
            serde_json::from_slice(&playback(1920)).unwrap();
        req_payload.codecs = vec![
            SofaVideoCodec::Av1,
            SofaVideoCodec::H265,
            SofaVideoCodec::H264,
        ];
        req_payload.video_capabilities = SofaReceiverVideoCapabilities {
            modes: vec![
                lunet_stream_protocol::SofaVideoMode {
                    width: 1280,
                    height: 720,
                    fps: 60,
                    codec: SofaVideoCodec::Av1,
                    media_profile: hdr,
                },
                lunet_stream_protocol::SofaVideoMode {
                    width: 1280,
                    height: 720,
                    fps: 60,
                    codec: SofaVideoCodec::H265,
                    media_profile: hdr,
                },
                MODE.video_mode(),
            ],
            hdr_display: true,
        };
        let req = serde_json::to_vec(&req_payload).unwrap();
        let reply = handler
            .handle_pairing_request(
                context(Some(&client_fp)),
                PairingOperation::ActiveSession,
                req,
            )
            .await;
        assert_eq!(
            reply.status,
            lunet_stream_protocol::PairingResponseStatus::Ok
        );
        let session: NearbyActiveSession = serde_json::from_slice(&reply.payload).unwrap();
        assert_eq!(session.codec, SofaVideoCodec::Av1);
        assert_eq!(session.media_profile, hdr);

        let authorizer = HostAuthorizer(state.clone());
        let ok_sub = SofaLinkMediaSubscription::new([SofaVideoCodec::Av1])
            .with_subscriber_id("hdr-phone")
            .unwrap();
        assert!(authorizer.authorize(&client_fp, &ok_sub).is_ok());

        let wrong_sub = SofaLinkMediaSubscription::new([SofaVideoCodec::H264])
            .with_subscriber_id("hdr-phone")
            .unwrap();
        assert!(authorizer.authorize(&client_fp, &wrong_sub).is_err());
    }
}
