//! `lunet-host e2e-client`: a loopback receiver built only on the phone-side backend
//! (`DirectQuicStreamConnector`, the same code Lunet uses). It pairs, negotiates, subscribes,
//! receives pre-decode frames, checks their structure, requests a key frame, optionally exercises
//! clipboard round-trip, and sends harmless (zero-delta) pointer input back to the host. Lunet-owned.

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use lunet_stream_protocol::{
    AppliedGuestInputEvent, GuestInputEvent, InputDestination, PairingOperation,
    PairingResponseStatus, SofaChannel, SofaHostFramePath, SofaReceiverVideoCapabilities,
    SofaVideoCodec, SofaVideoMode, decode_opus_audio_payload, decode_video_frame,
    nearby_session::{
        NearbyActiveSession, NearbyPairingConfirmation, NearbyPairingRequest,
        NearbyPairingResponse, NearbyPairingStatus, NearbyPlaybackRequest,
    },
};
use lunet_stream_transport::{
    DirectQuicClientSession, DirectQuicStreamConnector, InputDatagram, MediaFecReceiveStats,
    MediaFrameDatagram, MediaFrameSink, MediaKeyFrameRequest, PairingRequest,
    SofaLinkClientIdentity, SofaLinkMediaRouteClass, SofaLinkMediaSubscription,
    StreamClientSession, StreamConnectRequest, StreamConnector, TransportError,
    direct_wire::DirectNegotiation, pairing_confirmation_code,
};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::bitstream::{has_parameter_sets, payload_has_key_frame, unit_types};

pub struct ClientOptions {
    pub addr: SocketAddr,
    pub host_fingerprint: String,
    pub video_frames: u64,
    pub audio_packets: u64,
    pub timeout: Duration,
    pub out: Option<PathBuf>,
    pub preferred_codec: Option<SofaVideoCodec>,
    pub test_clipboard: bool,
    pub require_d3d11: bool,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientReport {
    pub confirmation_code_matches: bool,
    pub pairing_confirms: u32,
    pub host_mode: Option<String>,
    pub negotiated_codec: Option<String>,
    pub activity_id: String,
    pub audio_enabled: bool,
    pub input_generation: u64,
    pub video_frames: u64,
    pub video_key_frames: u64,
    pub video_bytes: u64,
    pub first_frame_ms: Option<u64>,
    pub first_frame_is_key_with_sps_pps: bool,
    pub video_size: Option<(u32, u32)>,
    pub host_frame_path: Option<String>,
    pub d3d11_frames: u64,
    pub nal_types_seen: Vec<u8>,
    pub sequence_monotonic: bool,
    pub session_ids_match: bool,
    pub key_frame_requested_at: Option<u64>,
    pub key_frame_after_request: bool,
    pub audio_packets: u64,
    pub audio_decoded_samples: u64,
    pub audio_frame_duration_us: Option<u64>,
    pub audio_decode_checked: bool,
    pub audio_sequence_contiguous: bool,
    pub inputs_sent_reliable: u64,
    pub inputs_sent_datagram: u64,
    pub clipboard_tested: bool,
    pub clipboard_roundtrip_ok: Option<bool>,
    pub fps_observed: f64,
    pub media_fec: Option<MediaFecReceiveStats>,
    pub protocol: Option<DirectNegotiation>,
    pub errors: Vec<String>,
    pub passed: bool,
}

struct ChannelSink {
    frames: mpsc::UnboundedSender<MediaFrameDatagram>,
    key_frame_request: Mutex<Option<MediaKeyFrameRequest>>,
}

impl MediaFrameSink for ChannelSink {
    fn accept_media_frame(&self, frame: MediaFrameDatagram) -> Result<(), TransportError> {
        self.frames
            .send(frame)
            .map_err(|_| TransportError::Media("e2e receiver stopped".to_owned()))
    }

    fn take_media_key_frame_request(&self) -> Option<MediaKeyFrameRequest> {
        self.key_frame_request.lock().ok()?.take()
    }
}

async fn pairing(
    connector: &DirectQuicStreamConnector,
    options: &ClientOptions,
    identity: Option<&SofaLinkClientIdentity>,
    operation: PairingOperation,
    payload: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let response = connector
        .pairing_request(PairingRequest {
            server_addr: options.addr,
            expected_server_fingerprint: options.host_fingerprint.clone(),
            client_identity: identity.cloned(),
            operation,
            payload,
        })
        .await
        .map_err(|error| format!("{operation:?}: {error}"))?;
    if response.status != PairingResponseStatus::Ok {
        return Err(format!(
            "{operation:?} rejected: {}",
            String::from_utf8_lossy(&response.payload)
        ));
    }
    Ok(response.payload)
}

fn json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    serde_json::from_slice(bytes).map_err(|error| error.to_string())
}

// CurrentVideoMode advertises a ceiling. The loopback probe has no user quality choice,
// so keep its old default workload and advertise the exact combinations it will accept.
fn probe_playback(
    host: SofaVideoMode,
    preferred_codec: Option<SofaVideoCodec>,
) -> NearbyPlaybackRequest {
    let (width, height) = crate::convert::fit_even((host.width, host.height), (2560, 1440));
    let fps = host.fps.min(60);
    let codecs = match preferred_codec {
        Some(c) => vec![c],
        None => vec![
            SofaVideoCodec::Av1,
            SofaVideoCodec::H265,
            SofaVideoCodec::H264,
        ],
    };
    let modes = codecs
        .iter()
        .map(|&codec| SofaVideoMode {
            width,
            height,
            fps,
            codec,
            ..host
        })
        .collect();
    NearbyPlaybackRequest {
        steam_app_id: None,
        max_width: width,
        max_height: height,
        max_fps: fps,
        max_bitrate_bps: 40_000_000,
        codecs,
        video_capabilities: SofaReceiverVideoCapabilities {
            modes,
            hdr_display: false,
        },
        prefer_quality: false,
    }
}

pub async fn run(options: ClientOptions) -> ClientReport {
    let mut report = ClientReport::default();
    if let Err(error) = run_inner(&options, &mut report).await {
        report.errors.push(error);
    }
    if options.require_d3d11
        && (report.video_frames == 0 || report.d3d11_frames != report.video_frames)
    {
        report.errors.push(format!(
            "D3D11 colour conversion required on every frame, observed {}/{}",
            report.d3d11_frames, report.video_frames
        ));
    }
    report.passed = report.errors.is_empty()
        && report.confirmation_code_matches
        && report.video_frames >= options.video_frames
        && report.first_frame_is_key_with_sps_pps
        && report.sequence_monotonic
        && report.session_ids_match
        && report.key_frame_after_request
        && report.inputs_sent_reliable > 0
        && report.inputs_sent_datagram > 0
        && (!options.test_clipboard || report.clipboard_roundtrip_ok == Some(true))
        && (!report.audio_enabled
            || (report.audio_packets >= options.audio_packets && report.audio_sequence_contiguous));
    if let Some(path) = &options.out
        && let Ok(bytes) = serde_json::to_vec_pretty(&report)
    {
        let _ = std::fs::write(path, bytes);
    }
    report
}

async fn run_inner(options: &ClientOptions, report: &mut ClientReport) -> Result<(), String> {
    let connector = DirectQuicStreamConnector;
    let identity = SofaLinkClientIdentity::generate().map_err(|error| error.to_string())?;
    let client_fingerprint = identity.certificate_fingerprint().to_owned();
    let wire_fingerprint = client_fingerprint
        .strip_prefix("sha256:")
        .unwrap_or(&client_fingerprint)
        .to_owned();
    let client_device_id = uuid::Uuid::new_v5(
        &uuid::Uuid::from_u128(0x985d9b4f_0cc8_57da_85fd_14bf29bf2068),
        wire_fingerprint.as_bytes(),
    )
    .to_string();

    let exchange = serde_json::to_vec(&NearbyPairingRequest {
        client_device_id: client_device_id.clone(),
        client_fingerprint: wire_fingerprint,
        client_name: "Lunet loopback receiver".to_owned(),
    })
    .map_err(|error| error.to_string())?;
    let response: NearbyPairingResponse = json(
        &pairing(
            &connector,
            options,
            None,
            PairingOperation::Exchange,
            exchange,
        )
        .await?,
    )?;
    report.confirmation_code_matches = response.confirmation_code
        == pairing_confirmation_code(&options.host_fingerprint, &client_fingerprint);
    if !report.confirmation_code_matches {
        return Err("host confirmation code does not match the receiver certificate".to_owned());
    }
    eprintln!(
        "lunet-host e2e-client: confirmation code {}; compare the full code with the host before approving",
        response.confirmation_code
    );
    let confirm = serde_json::to_vec(&NearbyPairingConfirmation {
        request_id: response.request_id,
    })
    .map_err(|error| error.to_string())?;
    let deadline = Instant::now() + options.timeout;
    loop {
        report.pairing_confirms += 1;
        let status: NearbyPairingResponse = json(
            &pairing(
                &connector,
                options,
                None,
                PairingOperation::Confirm,
                confirm.clone(),
            )
            .await?,
        )?;
        match status.status {
            NearbyPairingStatus::Approved => break,
            NearbyPairingStatus::Rejected => return Err("pairing rejected by host".to_owned()),
            NearbyPairingStatus::Pending if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            NearbyPairingStatus::Pending => return Err("pairing approval timed out".to_owned()),
        }
    }

    let mode: SofaVideoMode = json(
        &pairing(
            &connector,
            options,
            Some(&identity),
            PairingOperation::CurrentVideoMode,
            Vec::new(),
        )
        .await?,
    )?;
    report.host_mode = Some(format!(
        "{}x{}@{} {}",
        mode.width,
        mode.height,
        mode.fps,
        mode.codec.label()
    ));

    let playback = serde_json::to_vec(&probe_playback(mode, options.preferred_codec))
        .map_err(|error| error.to_string())?;
    let active: NearbyActiveSession = json(
        &pairing(
            &connector,
            options,
            Some(&identity),
            PairingOperation::ActiveSession,
            playback,
        )
        .await?,
    )?;
    let negotiated_codec = active.codec;
    if negotiated_codec == SofaVideoCodec::Pyrowave {
        return Err("pyrowave codec is unsupported".to_owned());
    }
    report.negotiated_codec = Some(negotiated_codec.label().to_owned());
    report.activity_id = active.activity_id.clone();
    report.audio_enabled = active.audio_enabled;
    let video_session: u64 = active
        .video_session_id
        .parse()
        .map_err(|_| "video session id")?;
    let audio_session: u64 = active
        .audio_session_id
        .parse()
        .map_err(|_| "audio session id")?;

    let session = DirectQuicClientSession::connect(StreamConnectRequest {
        server_addr: options.addr,
        host_certificate_fingerprint: options.host_fingerprint.clone(),
        client_identity: identity.clone(),
    })
    .await
    .map_err(|error| format!("connect: {error}"))?;
    let subscription = SofaLinkMediaSubscription::with_route_class(
        [negotiated_codec],
        SofaLinkMediaRouteClass::LocalLan,
    )
    .with_subscriber_id(&client_device_id)
    .map_err(|error| error.to_string())?;
    session
        .subscribe_media_downstream(subscription, Duration::from_secs(10))
        .await
        .map_err(|error| format!("subscribe: {error}"))?;
    let permissions = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let snapshot = session.input_permissions();
            if snapshot.generation != 0 {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .map_err(|_| "input permissions were not granted")?;
    report.input_generation = permissions.generation;

    if options.test_clipboard {
        report.clipboard_tested = true;
        let marker = format!("lunet-e2e-clipboard-{}", uuid::Uuid::new_v4());
        session
            .write_clipboard_text(marker.clone(), Default::default())
            .await
            .map_err(|error| format!("clipboard write: {error}"))?;
        let read_back = session
            .read_clipboard_text(Default::default())
            .await
            .map_err(|error| format!("clipboard read: {error}"))?;
        report.clipboard_roundtrip_ok = Some(read_back == marker);
        if read_back != marker {
            report.errors.push(format!(
                "clipboard mismatch: expected {marker:?}, got {read_back:?}"
            ));
        }
    }

    let (frames_tx, mut frames) = mpsc::unbounded_channel();
    let sink = Arc::new(ChannelSink {
        frames: frames_tx,
        key_frame_request: Mutex::new(None),
    });
    let media_loop = session.spawn_media_frame_loop(sink.clone());
    let started = Instant::now();
    let mut first_video_at = None;
    let mut last_video_sequence = 0u64;
    let mut last_audio_timing: Option<lunet_stream_protocol::OpusPacketTiming> = None;
    report.sequence_monotonic = true;
    report.session_ids_match = true;
    report.audio_sequence_contiguous = true;
    let mut nal_types = std::collections::BTreeSet::new();
    let mut input_sequence = 0u64;
    #[cfg(windows)]
    let mut opus = report
        .audio_enabled
        .then(|| crate::win::opus::NativeOpusDecoder::new(2))
        .transpose()
        .map_err(|error| format!("create Opus decoder: {error}"))?;
    #[cfg(windows)]
    let mut pcm = Vec::new();
    let receive_deadline = Instant::now() + options.timeout;
    while report.video_frames < options.video_frames
        || !report.key_frame_after_request
        || (report.audio_enabled && report.audio_packets < options.audio_packets)
    {
        let remaining = receive_deadline.saturating_duration_since(Instant::now());
        let Ok(Some(frame)) = tokio::time::timeout(remaining, frames.recv()).await else {
            return Err(format!(
                "timed out after {} video frames, {} audio packets",
                report.video_frames, report.audio_packets
            ));
        };
        match frame.channel {
            SofaChannel::Video => {
                let video = decode_video_frame(&frame.payload)?;
                if (video.width, video.height, video.codec, video.media_profile)
                    != (
                        active.width,
                        active.height,
                        active.codec,
                        active.media_profile,
                    )
                {
                    return Err("video frame does not match the negotiated mode".to_owned());
                }
                if matches!(
                    video.host_frame_path,
                    SofaHostFramePath::GpuColorConversion
                        | SofaHostFramePath::GpuColorConversionWithCache
                ) {
                    report.d3d11_frames += 1;
                }
                report.session_ids_match &= frame.session_id == video_session;
                report.sequence_monotonic &= frame.sequence > last_video_sequence;
                last_video_sequence = frame.sequence;
                if report.video_frames == 0 {
                    first_video_at = Some(Instant::now());
                    report.first_frame_ms = Some(started.elapsed().as_millis() as u64);
                    report.first_frame_is_key_with_sps_pps = video.key_frame
                        && has_parameter_sets(video.codec, &video.decoder_config);
                    report.video_size = Some((video.width, video.height));
                    report.host_frame_path = Some(format!("{:?}", video.host_frame_path));
                }
                for tag in unit_types(video.codec, &video.payload) {
                    nal_types.insert(tag);
                }
                let idr = payload_has_key_frame(video.codec, &video.payload);
                if video.key_frame != idr {
                    report.errors.push(format!(
                        "frame {} key flag {} but IDR {}",
                        frame.sequence, video.key_frame, idr
                    ));
                }
                if video.key_frame {
                    report.video_key_frames += 1;
                    if report.key_frame_requested_at.is_some()
                        && has_parameter_sets(video.codec, &video.decoder_config)
                    {
                        report.key_frame_after_request = true;
                    }
                }
                report.video_frames += 1;
                report.video_bytes += frame.payload.len() as u64;
                if report.video_frames == 2 {
                    let payload = serde_json::to_vec(&AppliedGuestInputEvent {
                        destination: InputDestination::Host,
                        event: GuestInputEvent::mouse_move(0, 0),
                    })
                    .map_err(|error| error.to_string())?;
                    for reliable in [true, false] {
                        input_sequence += 1;
                        let datagram = InputDatagram {
                            session_id: permissions.generation,
                            sequence: input_sequence,
                            payload: payload.clone(),
                        };
                        let sent = if reliable {
                            session.send_reliable_input(datagram)
                        } else {
                            session.send_input_datagram(datagram)
                        };
                        match (sent, reliable) {
                            (Ok(()), true) => report.inputs_sent_reliable += 1,
                            (Ok(()), false) => report.inputs_sent_datagram += 1,
                            (Err(error), _) => report.errors.push(format!("input: {error}")),
                        }
                    }
                }
                if report.video_frames == options.video_frames / 2
                    && report.key_frame_requested_at.is_none()
                {
                    if let Ok(mut request) = sink.key_frame_request.lock() {
                        *request = Some(MediaKeyFrameRequest {
                            video_session_id: video_session,
                            reference_frame_id: None,
                        });
                    }
                    report.key_frame_requested_at = Some(report.video_frames);
                }
            }
            SofaChannel::Audio => {
                let packet = decode_opus_audio_payload(&frame.payload)
                    .map_err(|error| format!("audio envelope: {error:?}"))?;
                report.session_ids_match &= frame.session_id == audio_session;
                if frame.sequence != packet.timing.sequence
                    || last_audio_timing.is_some_and(|last| !last.is_followed_by(packet.timing))
                {
                    report.audio_sequence_contiguous = false;
                }
                last_audio_timing = Some(packet.timing);
                report.audio_frame_duration_us = Some(packet.timing.frame_duration.duration_us());
                report.audio_packets += 1;
                #[cfg(windows)]
                if let Some(decoder) = opus.as_mut() {
                    match decoder.decode_float(&packet.payload, &mut pcm) {
                        Ok(samples) => {
                            if samples
                                != usize::from(packet.timing.frame_duration.samples_per_channel())
                            {
                                return Err(
                                    "Opus decoded sample count differs from frame metadata"
                                        .to_owned(),
                                );
                            }
                            report.audio_decoded_samples += samples as u64;
                            report.audio_decode_checked = true;
                        }
                        Err(error) => report.errors.push(format!("opus decode: {error}")),
                    }
                }
            }
            other => report.errors.push(format!("unexpected channel {other:?}")),
        }
    }
    if let Some(first) = first_video_at {
        let elapsed = first.elapsed().as_secs_f64();
        if elapsed > 0.0 {
            report.fps_observed = (report.video_frames.saturating_sub(1)) as f64 / elapsed;
        }
    }
    report.nal_types_seen = nal_types.into_iter().collect();
    tokio::time::sleep(Duration::from_millis(300)).await;
    report.media_fec = Some(session.media_fec_receive_stats());
    report.protocol = session.negotiation();
    session.close(b"e2e-complete");
    media_loop.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_state::{CodecPreference, HostVideoMode};

    #[test]
    fn loopback_probe_does_not_request_the_new_host_ceiling() {
        for (display, fps, expected) in [
            ((3840, 2160), 240, (2560, 1440, 60)),
            ((3440, 1440), 120, (2560, 1070, 60)),
            ((1280, 720), 30, (1280, 720, 30)),
        ] {
            let host = HostVideoMode::for_desktop(display, (3840, 2160), fps, 150_000_000);
            let request = probe_playback(host.video_mode(), Some(SofaVideoCodec::H264));
            request.validate().unwrap();
            assert_eq!(request.max_bitrate_bps, 40_000_000);
            let ranked = host.ranked_modes(&request, CodecPreference::Auto, false);
            assert_eq!(ranked.len(), 1);
            let mode = ranked[0];
            assert_eq!((mode.width, mode.height, mode.fps), expected);
            assert_eq!(mode.codec, SofaVideoCodec::H264);
        }
    }
}
