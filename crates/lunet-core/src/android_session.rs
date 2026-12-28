use crate::play_session::StreamLaunch;
use crate::playback_feedback::{
    stream_connect_retry::{self, AttemptPermit, FirstConnectStop},
    stream_failure::{self, StreamFailure},
    stream_receive_stats::{self, LocalPlaybackReading, ReceiveMeter},
};
use crate::{
    LunetDecoderProbeOutcome, LunetNearbyGrant, LunetNearbyReceiver, LunetPlaybackCapabilities,
    LunetVideoIngress,
};
use jni::{
    EnvUnowned, JValue,
    objects::{JClass, JLongArray, JObject},
    sys::{jboolean, jlong, jlongArray, jobject, jstring},
};
use lunet_stream_protocol::SofaChannel;
use lunet_stream_transport::{
    HostDiscoveryPhase, HostStatusReply, MediaFrameDatagram, MediaFrameLoss, MediaFrameSink,
    MediaKeyFrameRequest, SofaLinkClientIdentity, SofaLinkIdentitySecret, StreamClientSession,
    TransportError, probe_host_status,
};
use std::{
    net::IpAddr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{runtime::Runtime, sync::watch, task::JoinHandle};

#[path = "android_audio.rs"]
mod audio;
#[path = "android_feedback.rs"]
mod feedback;
#[path = "android_input.rs"]
mod input;
static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static SESSION: Mutex<Option<AndroidSession>> = Mutex::new(None);
/// Failure of the most recent session as `(handle, failure)`. It outlives the session slot,
/// because the player stops the session before the UI asks why it ended.
static LAST_FAILURE: Mutex<Option<(u64, StreamFailure)>> = Mutex::new(None);

fn record_failure(handle: u64, failure: Option<StreamFailure>) {
    if let Some(failure) = failure
        && let Ok(mut last) = LAST_FAILURE.lock()
    {
        *last = Some((handle, failure));
    }
}

fn last_failure() -> Option<(u64, StreamFailure)> {
    LAST_FAILURE.lock().ok().and_then(|last| *last)
}

struct AndroidMediaSink {
    feedback: feedback::AndroidPlaybackFeedback,
    video: Arc<LunetVideoIngress>,
    audio: Option<crate::LunetAudioIngress>,
    audio_decoded_frames: AtomicU64,
    audio_played_frames: AtomicU64,
    audio_non_silent_samples: AtomicU64,
    /// Receiver-side HUD measurements; video arrivals and losses at this sink.
    receive: Mutex<ReceiveMeter>,
    started: Instant,
}
impl AndroidMediaSink {
    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}
impl MediaFrameSink for AndroidMediaSink {
    fn accept_media_frame(&self, frame: MediaFrameDatagram) -> Result<(), TransportError> {
        if frame.channel != SofaChannel::Audio
            && let Ok(mut receive) = self.receive.lock()
        {
            receive.record_video_frame(self.elapsed_ms(), frame.payload.len());
        }
        if frame.channel == SofaChannel::Audio {
            if let Some(audio) = &self.audio {
                audio.accept(frame)
            } else {
                Ok(())
            }
        } else {
            self.video.accept_media_frame(frame)
        }
    }
    fn accept_media_frame_loss(&self, loss: MediaFrameLoss) -> Result<(), TransportError> {
        if let Ok(mut receive) = self.receive.lock() {
            receive.record_loss(self.elapsed_ms(), &loss);
        }
        self.video.accept_media_frame_loss(loss)
    }
    fn take_media_key_frame_request(&self) -> Option<MediaKeyFrameRequest> {
        self.video.take_media_key_frame_request()
    }
}

struct AndroidSession {
    id: u64,
    rendered_outcome: LunetDecoderProbeOutcome,
    sink: Arc<AndroidMediaSink>,
    status: Arc<Mutex<String>>,
    cancel: watch::Sender<bool>,
    task: JoinHandle<()>,
    input: Arc<Mutex<input::AndroidInputOwner>>,
    /// The connected transport session while it runs, for the HUD's link figures.
    link: LinkSlot,
}
type LinkSlot = Arc<Mutex<Option<Arc<dyn StreamClientSession>>>>;

/// How long a timed-out connect waits for the host's LAN status answer.
const HOST_STATUS_TIMEOUT: Duration = Duration::from_millis(800);

/// A connect that timed out: asks the host (its discovery port) whether its startup failed.
/// Only a failed reply from that address, whose fingerprint (when given) is the pinned one,
/// turns the timeout into the host's code; everything else stays a timeout.
async fn refine_timeout(host: IpAddr, pinned_fingerprint: &str) -> StreamFailure {
    match probe_host_status(host, HOST_STATUS_TIMEOUT).await {
        Some(HostStatusReply {
            phase: HostDiscoveryPhase::Failed,
            error_code: Some(code),
            host_fingerprint,
            ..
        }) if host_fingerprint
            .as_deref()
            .is_none_or(|fingerprint| same_fingerprint(fingerprint, pinned_fingerprint)) =>
        {
            stream_failure::host_startup(&code)
        }
        _ => StreamFailure::Timeout,
    }
}

fn same_fingerprint(a: &str, b: &str) -> bool {
    let bare = |text: &str| {
        text.trim()
            .strip_prefix("sha256:")
            .unwrap_or(text.trim())
            .to_ascii_lowercase()
    };
    bare(a) == bare(b)
}
impl Drop for AndroidSession {
    fn drop(&mut self) {
        self.sink.feedback.close();
        self.input
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .close();
        let _ = self.cancel.send(true);
        let _ = self.sink.video.close();
        if let Some(audio) = &self.sink.audio {
            let _ = audio.close();
        }
        self.task.abort();
    }
}

pub(crate) fn runtime() -> Result<&'static Runtime, String> {
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("lunet-link")
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let _ = RUNTIME.set(runtime);
    RUNTIME
        .get()
        .ok_or_else(|| "Lunet runtime initialization failed".to_owned())
}

enum FirstConnectResult {
    Connected(LunetNearbyReceiver),
    Failed {
        error: TransportError,
        failure: StreamFailure,
        cleanup_complete: bool,
        cancelled: bool,
        cleanup_only: bool,
    },
}

/// First successful Nearby connect, with a bounded retry of Timeout/NetworkLost.
/// Intermediate failures do not write [`LAST_FAILURE`]. Cancel and incomplete
/// local cleanup never start another attempt. This is not mid-session reconnect.
async fn first_connect_receiver(
    grant: LunetNearbyGrant,
    capabilities: &LunetPlaybackCapabilities,
    sink: Arc<dyn MediaFrameSink>,
    mut cancelled: tokio::sync::watch::Receiver<bool>,
    status: &std::sync::Arc<Mutex<String>>,
    host_ip: std::net::IpAddr,
    pinned_fingerprint: &str,
) -> FirstConnectResult {
    let start = Instant::now();
    let (mut budget, overall) = match stream_connect_retry::start_budget(start) {
        Ok(value) => value,
        Err(stop) => {
            return FirstConnectResult::Failed {
                error: TransportError::Media(format!("初连预算无效：{stop:?}")),
                failure: StreamFailure::Unknown,
                cleanup_complete: true,
                cancelled: *cancelled.borrow(),
                cleanup_only: true,
            };
        }
    };
    loop {
        let now = Instant::now();
        let cancelled_now = *cancelled.borrow();
        match stream_connect_retry::permit_attempt(&mut budget, now, cancelled_now, overall) {
            AttemptPermit::Wait { ready_at } => {
                tokio::select! {
                    biased;
                    _ = cancelled.changed() => continue,
                    _ = tokio::time::sleep(ready_at.saturating_duration_since(Instant::now())) => continue,
                }
            }
            AttemptPermit::Stop(stop) => {
                return first_connect_stop(stop, *cancelled.borrow());
            }
            AttemptPermit::Proceed {
                connect_deadline,
                cleanup_deadline,
            } => {
                if let Ok(mut line) = status.lock() {
                    *line = "正在连接已授权的 Nearby 主机".to_owned();
                }
                match LunetNearbyReceiver::connect_direct(
                    grant.clone(),
                    capabilities,
                    sink.clone(),
                    cancelled.clone(),
                    connect_deadline,
                    cleanup_deadline,
                )
                .await
                {
                    Ok(receiver) => return FirstConnectResult::Connected(receiver),
                    Err(failure) => {
                        let cancelled_now = *cancelled.borrow();
                        if !failure.cleanup_complete || cancelled_now {
                            let mut classified =
                                stream_failure::classify_connect_error(&failure.error);
                            if classified == StreamFailure::Timeout {
                                classified = refine_timeout(host_ip, pinned_fingerprint).await;
                            }
                            let _ = stream_connect_retry::after_attempt(
                                &mut budget,
                                classified,
                                failure.cleanup_complete,
                                Instant::now(),
                                cancelled_now,
                                overall,
                            );
                            return FirstConnectResult::Failed {
                                error: failure.error,
                                failure: classified,
                                cleanup_complete: failure.cleanup_complete,
                                cancelled: cancelled_now,
                                cleanup_only: !failure.cleanup_complete,
                            };
                        }
                        let mut classified = stream_failure::classify_connect_error(&failure.error);
                        if classified == StreamFailure::Timeout {
                            classified = refine_timeout(host_ip, pinned_fingerprint).await;
                        }
                        match stream_connect_retry::after_attempt(
                            &mut budget,
                            classified,
                            true,
                            Instant::now(),
                            false,
                            overall,
                        ) {
                            AttemptPermit::Wait { ready_at } => {
                                tokio::select! {
                                    biased;
                                    _ = cancelled.changed() => {}
                                    _ = tokio::time::sleep(
                                        ready_at.saturating_duration_since(Instant::now()),
                                    ) => {}
                                }
                            }
                            AttemptPermit::Proceed { .. } => {
                                // after_attempt converts Ready into Wait so the
                                // next loop iteration is the only Proceed path.
                                continue;
                            }
                            AttemptPermit::Stop(stop) => {
                                return FirstConnectResult::Failed {
                                    error: failure.error,
                                    failure: classified,
                                    cleanup_complete: true,
                                    cancelled: false,
                                    cleanup_only: matches!(
                                        stop,
                                        FirstConnectStop::CleanupIncomplete
                                    ),
                                };
                            }
                        }
                    }
                }
            }
        }
    }
}

fn first_connect_stop(stop: FirstConnectStop, cancelled: bool) -> FirstConnectResult {
    let (error, failure, cleanup_only) = match stop {
        FirstConnectStop::CleanupIncomplete => (
            TransportError::Media("本地连接清理未在期限内完成".to_owned()),
            StreamFailure::Unknown,
            true,
        ),
        FirstConnectStop::Budget(stop) => (
            TransportError::Media(format!("初连终止：{stop:?}")),
            StreamFailure::Unknown,
            false,
        ),
    };
    FirstConnectResult::Failed {
        error,
        failure,
        cleanup_complete: !cleanup_only,
        cancelled,
        cleanup_only,
    }
}

/// Starts the `PcStream` backend of [`crate::play_session`]. The Surface stays with the Kotlin
/// MediaCodec decoder, so this receiver only feeds it compressed frames.
pub(crate) fn start(
    launch: StreamLaunch,
    certificate: Vec<u8>,
    key: Vec<u8>,
) -> Result<u64, String> {
    let StreamLaunch {
        server_addr,
        host_certificate_fingerprint,
        subscriber_id,
        video_session,
        audio_session,
        download_limit_bps,
        capabilities,
        input_capabilities,
        rendered_outcome,
    } = launch;
    let (host_ip, pinned_fingerprint) = (server_addr.ip(), host_certificate_fingerprint.clone());
    let grant = LunetNearbyGrant {
        server_addr,
        host_certificate_fingerprint,
        subscriber_id,
        client_identity: SofaLinkClientIdentity::from_secret(
            SofaLinkIdentitySecret::from_der(certificate, key).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?,
        download_limit_bps,
    };
    let sink = Arc::new(AndroidMediaSink {
        feedback: feedback::AndroidPlaybackFeedback::new(),
        video: Arc::new(LunetVideoIngress::new(video_session, capabilities.clone())),
        audio: audio_session.map(crate::LunetAudioIngress::new),
        audio_decoded_frames: AtomicU64::new(0),
        audio_played_frames: AtomicU64::new(0),
        audio_non_silent_samples: AtomicU64::new(0),
        receive: Mutex::new(ReceiveMeter::default()),
        started: Instant::now(),
    });
    let status = Arc::new(Mutex::new("正在连接已授权的 Nearby 主机".to_owned()));
    let (cancel, mut cancelled) = watch::channel(false);
    let task_sink = sink.clone();
    let task_status = status.clone();
    let input = Arc::new(Mutex::new(input::AndroidInputOwner::new(
        input_capabilities,
    )));
    let task_input = input.clone();
    let link: LinkSlot = Arc::default();
    let task_link = link.clone();
    let mut slot = SESSION
        .lock()
        .map_err(|_| "Lunet session lock poisoned".to_owned())?;
    if slot.is_some() {
        return Err("Stop the current Lunet session before starting another".to_owned());
    }
    let runtime = runtime()?;
    // Allocated before the task starts so the task can label its failure with this handle.
    let id = crate::play_session::next_handle();
    if let Ok(mut last) = LAST_FAILURE.lock() {
        *last = None;
    }
    let task = runtime.spawn(async move {
        let result = first_connect_receiver(
            grant,
            &capabilities,
            task_sink.clone() as Arc<dyn MediaFrameSink>,
            cancelled.clone(),
            &task_status,
            host_ip,
            &pinned_fingerprint,
        )
        .await;
        match result {
            FirstConnectResult::Connected(receiver) => {
                let attached = task_input
                    .lock()
                    .map_err(|_| {
                        TransportError::Input("Lunet input owner lock poisoned".to_owned())
                    })
                    .and_then(|mut owner| {
                        owner.attach(receiver.transport().clone(), video_session)
                    });
                if let Err(error) = attached {
                    record_failure(id, Some(StreamFailure::InputFailed));
                    let _ = receiver.close().await;
                    if let Ok(mut status) = task_status.lock() {
                        *status = format!("输入会话失败：{error}");
                    }
                    return;
                }
                if let Ok(mut status) = task_status.lock() {
                    *status = "视频已连接".to_owned();
                }
                if let Ok(mut link) = task_link.lock() {
                    *link = Some(receiver.transport().clone());
                }
                let mut feedback_tick = tokio::time::interval(Duration::from_millis(500));
                feedback_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let stop_reason = loop {
                    tokio::select! {
                        biased;
                        _ = cancelled.changed() => break "会话已停止".to_owned(),
                        outcome = receiver.transport().wait_closed_outcome() => {
                            record_failure(id, stream_failure::classify_close(&outcome));
                            break format!("会话已停止：{outcome}");
                        },
                        _ = feedback_tick.tick() => {
                            task_sink.feedback.publish(&task_sink.video, receiver.transport().as_ref());
                        },
                    }
                };
                // Publish the transport cause before retiring feedback: an output
                // callback may race the UI's next status poll during shutdown.
                if let Ok(mut status) = task_status.lock() {
                    *status = stop_reason.clone();
                }
                if let Ok(mut link) = task_link.lock() {
                    *link = None;
                }
                task_sink.feedback.close_with_reason(stop_reason.clone());
                task_input
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .close();
                if let Err(error) = receiver.close().await
                    && let Ok(mut status) = task_status.lock()
                {
                    *status = format!("{stop_reason}；清理失败：{error}");
                }
            }
            FirstConnectResult::Failed {
                error,
                failure,
                cleanup_complete,
                cancelled,
                cleanup_only,
            } => {
                if cancelled {
                    if let Ok(mut status) = task_status.lock() {
                        *status = "会话已停止".to_owned();
                    }
                } else if cleanup_only {
                    if let Ok(mut status) = task_status.lock() {
                        *status = format!("Nearby 连接失败：本地连接清理未在期限内完成（{error}）");
                    }
                } else {
                    record_failure(id, Some(failure));
                    if let Ok(mut status) = task_status.lock() {
                        *status = format!("Nearby 连接失败：{error}");
                    }
                }
                let _ = (cleanup_complete, cancelled);
            }
        }
    });
    *slot = Some(AndroidSession {
        id,
        rendered_outcome,
        sink,
        status,
        cancel,
        task,
        input,
        link,
    });
    Ok(id)
}

pub(crate) fn owns(handle: u64) -> bool {
    SESSION
        .lock()
        .is_ok_and(|slot| slot.as_ref().is_some_and(|s| s.id == handle))
}

/// Live stream status for the admitted session handle; `None` for other backends.
pub(crate) fn status(handle: u64) -> Option<String> {
    SESSION.lock().ok().and_then(|slot| {
        slot.as_ref()
            .filter(|s| s.id == handle)
            .and_then(|session| session.status.lock().ok().map(|status| status.clone()))
    })
}

/// Drop the streaming session slot at once so a later start can reuse it.
pub(crate) fn stop(handle: u64) -> bool {
    let Ok(mut slot) = SESSION.lock() else {
        return false;
    };
    if !slot.as_ref().is_some_and(|s| s.id == handle) {
        return false;
    }
    *slot = None;
    true
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_pollVideoFrame(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jobject {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<Option<JObject<'_>>, String> {
            let slot = SESSION.lock().map_err(|_| "Lunet session lock poisoned")?;
            let session = slot
                .as_ref()
                .filter(|s| s.id == handle as u64)
                .ok_or("Lunet session is closed")?;
            let Some(frame) = session
                .sink
                .video
                .take_decoder_frame()
                .map_err(|e| e.to_string())?
            else {
                return Ok(None);
            };
            // The frame is owned. JVM allocation must not block audio or input.
            drop(slot);
            let payload = env
                .byte_array_from_slice(&frame.payload)
                .map_err(|e| e.to_string())?;
            let config = env
                .byte_array_from_slice(&frame.decoder_config)
                .map_err(|e| e.to_string())?;
            let mime = env
                .new_string(crate::android_video_mime_type(frame.codec))
                .map_err(|error| error.to_string())?;
            let profile = env
                .new_string(match frame.media_profile.kind {
                    lunet_stream_protocol::SofaMediaProfileKind::Sdr8Bt709Limited420 => {
                        "sdr8_bt709_limited_420"
                    }
                    lunet_stream_protocol::SofaMediaProfileKind::Sdr8Bt709Full420 => {
                        "sdr8_bt709_full_420"
                    }
                    lunet_stream_protocol::SofaMediaProfileKind::Sdr8Bt709Limited444 => {
                        "sdr8_bt709_limited_444"
                    }
                    lunet_stream_protocol::SofaMediaProfileKind::Sdr8Bt709Full444 => {
                        "sdr8_bt709_full_444"
                    }
                    lunet_stream_protocol::SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420 => {
                        "hdr10_main10_bt2020_pq_full_420"
                    }
                    lunet_stream_protocol::SofaMediaProfileKind::Hdr10Main44410Bt2020PqFull444 => {
                        "hdr10_main44410_bt2020_pq_full_444"
                    }
                })
                .map_err(|error| error.to_string())?;
            env.new_object(
                jni::jni_str!("com/langame/lunet/CompressedFrame"),
                jni::jni_sig!("([B[BJZJLjava/lang/String;IIJLjava/lang/String;Z)V"),
                &[
                    JValue::Object(payload.as_ref()),
                    JValue::Object(config.as_ref()),
                    JValue::Long(frame.timestamp_us as jlong),
                    JValue::Bool(frame.key_frame),
                    JValue::Long(frame.configuration_generation as jlong),
                    JValue::Object(mime.as_ref()),
                    JValue::Int(frame.width as i32),
                    JValue::Int(frame.height as i32),
                    JValue::Long(frame.duration_us as jlong),
                    JValue::Object(profile.as_ref()),
                    JValue::Bool(frame.source_discontinuity),
                ],
            )
            .map(Some)
            .map_err(|e| e.to_string())
        })();
        match result {
            Ok(Some(frame)) => frame.into_raw(),
            Ok(None) => std::ptr::null_mut(),
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                std::ptr::null_mut()
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_pollGamepadRumble(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jni::sys::jint {
    crate::android_jni::native_entry(unowned_env, |_env| {
        let Ok(slot) = SESSION.lock() else {
            return -1;
        };
        let Some(session) = slot.as_ref().filter(|s| s.id == handle as u64) else {
            return -1;
        };
        let Ok(link) = session.link.lock() else {
            return -1;
        };
        let Some(rumble) = link
            .as_ref()
            .and_then(|transport| transport.take_gamepad_rumble())
        else {
            return -1;
        };
        ((i32::from(rumble.slot) & 0xff) << 16)
            | ((i32::from(rumble.large_motor) & 0xff) << 8)
            | (i32::from(rumble.small_motor) & 0xff)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_surfaceFrameRendered(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
    generation: jlong,
    presentation_time_us: jlong,
    render_time_nanos: jlong,
) -> jboolean {
    crate::android_jni::native_entry(unowned_env, |_env| {
        if let Ok(slot) = SESSION.lock()
            && let Some(session) = slot.as_ref().filter(|s| s.id == handle as u64)
        {
            let rendered = u64::try_from(render_time_nanos).ok().is_some_and(|nanos| {
                session
                    .sink
                    .feedback
                    .observe(&session.sink.video, generation as u64, |observer| {
                        observer.record_rendered(presentation_time_us, nanos)
                    })
                    .ok()
                    .flatten()
                    .unwrap_or(false)
            });
            if rendered {
                return session
                    .sink
                    .video
                    .record_surface_configuration(session.rendered_outcome, generation as u64)
                    .unwrap_or(false);
            }
        }
        false
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_nearbySnapshot(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
) -> jlongArray {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| -> Result<jlongArray, String> {
            let slot = SESSION.lock().map_err(|_| "Lunet session lock poisoned")?;
            let values = if let Some(session) = slot.as_ref() {
                let stats = session
                    .sink
                    .video
                    .stats()
                    .map_err(|error| error.to_string())?;
                let kind = match stats.admission {
                    Some(crate::LunetPlaybackAdmission::HardwareSurfaceReady) => 1,
                    Some(crate::LunetPlaybackAdmission::SoftwareSurfaceReady) => 2,
                    Some(crate::LunetPlaybackAdmission::EmulatorSurfaceReady) => 3,
                    _ => 0,
                };
                [
                    1,
                    stats.surface_rendered_frames as jlong,
                    kind,
                    session.sink.audio_decoded_frames.load(Ordering::Relaxed) as jlong,
                    session.sink.audio_played_frames.load(Ordering::Relaxed) as jlong,
                    session
                        .sink
                        .audio_non_silent_samples
                        .load(Ordering::Relaxed) as jlong,
                ]
            } else {
                [0; 6]
            };
            let array = JLongArray::new(env, 6).map_err(|error| error.to_string())?;
            array
                .set_region(env, 0, &values)
                .map_err(|error| error.to_string())?;
            Ok(array.into_raw())
        })();
        match result {
            Ok(array) => array,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                std::ptr::null_mut()
            }
        }
    })
}

/// Receiver-side HUD reading for the admitted session handle as a `key=value` line
/// (`stream_receive_stats::hud_line`); empty for another handle or backend.
fn hud_snapshot(handle: u64) -> Result<String, String> {
    let slot = SESSION.lock().map_err(|_| "Lunet session lock poisoned")?;
    let Some(session) = slot.as_ref().filter(|session| session.id == handle) else {
        return Ok(String::new());
    };
    let sink = &session.sink;
    let receive = sink
        .receive
        .lock()
        .map_err(|_| "Lunet receive meter lock poisoned")?
        .snapshot(sink.elapsed_ms());
    let stats = sink.video.stats().map_err(|error| error.to_string())?;
    let (decoded_fps_x100, presented_fps_x100) = sink.feedback.hud_cadence(&sink.video);
    let local = LocalPlaybackReading {
        mode: sink
            .video
            .current_mode()
            .map_err(|error| error.to_string())?,
        ingress_dropped_frames: stats.dropped_frames,
        queue_pressure_dropped_frames: stats.queue_pressure_dropped_frames,
        keyframe_wait_dropped_frames: stats.keyframe_wait_dropped_frames,
        transport_loss_dropped_frames: stats.transport_loss_dropped_frames,
        decoder_reset_dropped_frames: stats.decoder_reset_dropped_frames,
        decoded_fps_x100,
        presented_fps_x100,
    };
    let failure = last_failure()
        .filter(|&(failed, _)| failed == handle)
        .map(|(_, failure)| failure.code());
    let link = session
        .link
        .lock()
        .ok()
        .and_then(|link| link.as_ref().and_then(|transport| transport.link_stats()));
    Ok(stream_receive_stats::hud_line(
        &receive,
        &local,
        link.as_ref(),
        failure,
    ))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_StreamHudNative_snapshot(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        // A HUD read never throws into the render loop; a failed read shows the empty state.
        env.new_string(hud_snapshot(handle as u64).unwrap_or_default())
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    })
}

/// Failure code of the most recent session, even after it was stopped; empty when that
/// session has not failed (or this phone closed it).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_StreamHudNative_lastFailure(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
) -> jstring {
    crate::android_jni::native_entry(unowned_env, |env| {
        let code = last_failure().map_or("", |(_, failure)| failure.code());
        env.new_string(code.to_owned())
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    })
}
