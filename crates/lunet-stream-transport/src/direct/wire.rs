//! Lunet direct-QUIC wire format. Both protocol versions share the media framing below.
//!
//! * Control: the receiver opens one bidirectional stream first. Each message is
//!   `u32 LE length | u8 kind | body`, `length` covering kind and body.
//! * Media, FEC datagrams (host -> receiver, when the host enables FEC and the frame fits
//!   [`MAX_FEC_FRAME_BYTES`] and the path's datagram size): tag `0x46`, Reed-Solomon shards
//!   of the frame; layout, limits and recovery rules are documented in `media_fec.rs`. Lost
//!   datagrams are not retransmitted; up to the block's parity count per block are rebuilt.
//! * Media, streams (every other frame): the host opens one unidirectional stream per frame:
//!   `"LNM1" | u8 channel | u8 key_frame (0 none, 1 false, 2 true) | u64 session | u64 sequence |
//!   u32 frame_id | payload…`, all integers little-endian. QUIC retransmits lost packets; the host
//!   resets a frame stream that misses its deadline and the receiver skips it.
//! * The receiver delivers each channel in sequence order across both media forms; a frame
//!   behind that frontier is reported as a loss, not delivered. A host that falls back to a
//!   stream waits for its acknowledgement before newer FEC frames of that channel, and the
//!   receiver holds completed FEC frames while a stream is in flight. Ordering between video
//!   and audio is not preserved.
//! * Input datagrams: `0x49 | u64 session | u64 sequence | payload…` in QUIC datagrams.
//! * Clipboard: one receiver-opened bidirectional stream per request:
//!   `u8 op (1 read, 2 write) | utf8 text`; reply `u8 status (0 ok, 1 rejected) | utf8 text`.
//!
//! Version 2 (ALPN `lunet-direct/2`, negotiated in the TLS handshake; see
//! `docs/capabilities.md`) adds capability-gated control kinds 7-11 and optional short
//! Opus frames to version 1. Each side's first control
//! message is `Capabilities` (`u16 version | u64 capability bits | ignored trailing bytes`);
//! a message of a capability is only sent when both sides announced its bit. Version 1
//! sessions keep the exact version 1 decoder below ([`decode_control`]), which rejects every
//! kind it does not know; version 2 sessions use [`decode_control_v2`].
use serde::{Deserialize, Deserializer, Serialize, de::IntoDeserializer};
use zeroize::Zeroizing;

use crate::{
    InputDatagram, MediaFrameDatagram, MediaKeyFrameRequest, SofaInputPermissionSnapshot,
    SofaLinkMediaRouteClass, SofaLinkMediaSubscription, SofaLinkVideoDecodeFormatCapability,
    TelemetryDatagram, TransportError, decode_input_permissions, decode_media_key_frame_request,
    encode_input_permissions, encode_media_key_frame_request,
};
use lunet_stream_protocol::{SofaChannel, SofaReceiverVideoCapabilities, SofaVideoCodec};

pub use super::media_fec::{
    FEC_DATAGRAM_TAG, FEC_HEADER_BYTES, FEC_WIRE_VERSION, MAX_FEC_DATA_SHARDS, MAX_FEC_FRAME_BYTES,
    MAX_FEC_PARITY_SHARDS, MAX_FEC_SHARD_BYTES, MIN_FEC_SHARD_BYTES,
};

pub const MAX_CONTROL_MESSAGE_BYTES: usize = 1 << 20;
pub const MAX_MEDIA_FRAME_BYTES: usize = 32 << 20;
pub const MAX_CLIPBOARD_BYTES: usize = 1 << 20;

const MEDIA_MAGIC: &[u8; 4] = b"LNM1";
pub const MEDIA_HEADER_BYTES: usize = 4 + 1 + 1 + 8 + 8 + 4;
const INPUT_DATAGRAM_TAG: u8 = 0x49;
const INPUT_DATAGRAM_HEADER_BYTES: usize = 1 + 8 + 8;

const KIND_SUBSCRIBE: u8 = 1;
const KIND_SUBSCRIBE_RESULT: u8 = 2;
const KIND_INPUT_PERMISSIONS: u8 = 3;
const KIND_RELIABLE_INPUT: u8 = 4;
const KIND_KEY_FRAME_REQUEST: u8 = 5;
const KIND_CAPABILITIES: u8 = 6;
const KIND_FEC_RECEIVE_REPORT: u8 = 7;
const KIND_HOST_LIVE_STATS: u8 = 8;
const KIND_HOST_WARNINGS: u8 = 9;
const KIND_PLAYBACK_RECEIVE_REPORT: u8 = 10;
const KIND_GAMEPAD_RUMBLE: u8 = 11;

/// The session protocol versions. Version 1 is the original wire; 2 adds negotiation.
pub const DIRECT_PROTOCOL_V1: u16 = 1;
pub const DIRECT_PROTOCOL_V2: u16 = 2;
const CAPABILITIES_BODY_BYTES: usize = 2 + 8;
const FEC_RECEIVE_REPORT_FIELDS: usize = 6;
const HOST_LIVE_STATS_FIELDS: usize = 5;
const PLAYBACK_RECEIVE_REPORT_FIELDS: usize = 18;
const GAMEPAD_RUMBLE_BODY_BYTES: usize = 3;
/// Receiver observations older than this cannot describe current playback pressure.
pub const PLAYBACK_REPORT_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(3);
/// Upper bounds of one `HostWarnings` message: codes are short kebab-case identifiers.
pub const MAX_HOST_WARNINGS: usize = 32;
pub const MAX_HOST_WARNING_CODE_BYTES: usize = 64;

/// Optional protocol features, one bit each. Unknown bits from a newer peer are kept when
/// decoding and fall out of [`DirectCapabilities::intersection`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct DirectCapabilities(u64);

impl DirectCapabilities {
    pub const NONE: Self = Self(0);
    /// The receiver sends cumulative [`FecReceiveReport`]s about once a second.
    pub const FEC_RECEIVE_REPORT: Self = Self(1 << 0);
    /// The host sends [`HostLiveStats`] about once a second.
    pub const HOST_LIVE_STATS: Self = Self(1 << 1);
    /// The host sends its current [`HostWarnings`] after the subscription is accepted and
    /// whenever the set changes.
    pub const HOST_WARNINGS: Self = Self(1 << 2);
    /// The receiver reports measured decoder and presentation observations.
    pub const PLAYBACK_RECEIVE_REPORT: Self = Self(1 << 3);
    /// The host forwards XInput vibration/rumble notifications to the receiver.
    pub const GAMEPAD_RUMBLE: Self = Self(1 << 4);
    /// Both peers support 2.5, 5 and 10 ms Opus frames in the existing audio envelope.
    /// Without this bit the host still sends 20 ms packets.
    pub const OPUS_SHORT_FRAMES: Self = Self(1 << 5);
    /// Everything this build implements.
    pub const SUPPORTED: Self = Self(
        Self::FEC_RECEIVE_REPORT.0
            | Self::HOST_LIVE_STATS.0
            | Self::HOST_WARNINGS.0
            | Self::PLAYBACK_RECEIVE_REPORT.0
            | Self::GAMEPAD_RUMBLE.0
            | Self::OPUS_SHORT_FRAMES.0,
    );

    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// First control message of each side on a version 2 session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectHello {
    pub protocol_version: u16,
    pub capabilities: DirectCapabilities,
}

/// What both sides agreed on for one session. Version 1 sessions never have capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectNegotiation {
    pub protocol_version: u16,
    #[serde(serialize_with = "serialize_capabilities")]
    pub capabilities: DirectCapabilities,
}

fn serialize_capabilities<S: serde::Serializer>(
    capabilities: &DirectCapabilities,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_u64(capabilities.bits())
}

impl DirectNegotiation {
    pub const V1: Self = Self {
        protocol_version: DIRECT_PROTOCOL_V1,
        capabilities: DirectCapabilities::NONE,
    };

    pub const fn allows(self, capability: DirectCapabilities) -> bool {
        self.protocol_version >= DIRECT_PROTOCOL_V2 && self.capabilities.contains(capability)
    }
}

/// Receiver FEC counters since the session started (receiver -> host, capability
/// [`DirectCapabilities::FEC_RECEIVE_REPORT`]). Cumulative, so a lost or late report only
/// delays the numbers. Wire: these fields as `u64` LE in this order; trailing bytes are
/// ignored so later builds can append fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FecReceiveReport {
    /// FEC frames complete without parity.
    pub frames_intact: u64,
    /// FEC frames completed using parity to rebuild missing data shards.
    pub frames_recovered: u64,
    /// Data shards rebuilt from parity.
    pub recovered_shards: u64,
    /// FEC frames given up as incomplete.
    pub frames_unrecoverable: u64,
    /// Data shards still missing, beyond what parity could rebuild, in given-up frames.
    pub unrecoverable_shards: u64,
    /// Complete frames reported as losses because a newer frame was already delivered.
    pub late_frames: u64,
}

/// Measured receiver playback, never inferred from network delivery. Counters are cumulative
/// for the connection; `sequence` increases across video configurations. A changed video
/// session starts a new comparison baseline. Missing cadence/output dimensions are unknown,
/// not zero FPS or the requested output size. No sender policy is part of this contract.
///
/// Wire: eighteen `u64` LE fields in declaration order (size uses width then height;
/// timing uses samples, p95, p99, maximum and freezes). Optional cadence uses `u64::MAX`;
/// an unknown size uses `(0, 0)` and unknown timing uses five zeroes. Trailing fields are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackReceiveReport {
    pub video_session_id: u64,
    pub sequence: u64,
    pub submitted_frames: u64,
    pub decoded_frames: u64,
    pub presented_frames: u64,
    pub queue_pressure_dropped_frames: u64,
    pub presentation_dropped_frames: u64,
    pub decode_faults: u64,
    pub decode_fps_x100: Option<u32>,
    pub present_fps_x100: Option<u32>,
    pub target_fps: u16,
    pub decoded_visible_size: Option<(u32, u32)>,
    pub present_timing: Option<PlaybackPresentTiming>,
}

/// One measured presentation-cadence window, shared with `present_fps_x100`.
/// Samples count intervals between successful presentations; freezes count intervals longer
/// than eight negotiated frame periods. Missing callbacks alone do not prove a freeze.
/// These are elapsed presentation intervals, not renderer/GPU execution durations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackPresentTiming {
    pub samples: u16,
    pub gap_p95_micros: u64,
    pub gap_p99_micros: u64,
    pub gap_max_micros: u64,
    pub freeze_events: u64,
}

impl PlaybackReceiveReport {
    /// Validate observations at the wire boundary, without manufacturing missing evidence.
    pub fn validate(&self) -> Result<(), TransportError> {
        if self.video_session_id == 0
            || self.sequence == 0
            || !(1..=360).contains(&self.target_fps)
            || self.decoded_frames > self.submitted_frames
            || self.presented_frames > self.decoded_frames
            || self.presentation_dropped_frames > self.decoded_frames - self.presented_frames
            || self
                .decoded_visible_size
                .is_some_and(|(width, height)| width == 0 || height == 0)
            || self.present_timing.is_some_and(|timing| {
                self.present_fps_x100.is_none()
                    || self.presented_frames == 0
                    || !(1..=120).contains(&timing.samples)
                    || timing.gap_p95_micros > timing.gap_p99_micros
                    || timing.gap_p99_micros > timing.gap_max_micros
                    || timing.freeze_events > u64::from(timing.samples)
            })
        {
            return Err(TransportError::Protocol);
        }
        Ok(())
    }

    /// A reliable ordered report may not repeat its sequence or roll back observations for
    /// the same video session. Callers must separately bind the report to active media.
    pub fn validate_after(&self, previous: Option<&Self>) -> Result<(), TransportError> {
        self.validate()?;
        let Some(previous) = previous else {
            return Ok(());
        };
        if self.sequence <= previous.sequence {
            return Err(TransportError::Protocol);
        }
        if self.video_session_id == previous.video_session_id
            && self
                .counters()
                .into_iter()
                .zip(previous.counters())
                .any(|(now, old)| now < old)
        {
            return Err(TransportError::Protocol);
        }
        Ok(())
    }

    fn counters(&self) -> [u64; 6] {
        [
            self.submitted_frames,
            self.decoded_frames,
            self.presented_frames,
            self.queue_pressure_dropped_frames,
            self.presentation_dropped_frames,
            self.decode_faults,
        ]
    }

    fn fields(&self) -> [u64; PLAYBACK_RECEIVE_REPORT_FIELDS] {
        let (width, height) = self.decoded_visible_size.unwrap_or((0, 0));
        let timing = self.present_timing.map_or([0; 5], |timing| {
            [
                u64::from(timing.samples),
                timing.gap_p95_micros,
                timing.gap_p99_micros,
                timing.gap_max_micros,
                timing.freeze_events,
            ]
        });
        [
            self.video_session_id,
            self.sequence,
            self.submitted_frames,
            self.decoded_frames,
            self.presented_frames,
            self.queue_pressure_dropped_frames,
            self.presentation_dropped_frames,
            self.decode_faults,
            self.decode_fps_x100.map_or(u64::MAX, u64::from),
            self.present_fps_x100.map_or(u64::MAX, u64::from),
            u64::from(self.target_fps),
            u64::from(width),
            u64::from(height),
            timing[0],
            timing[1],
            timing[2],
            timing[3],
            timing[4],
        ]
    }
}

/// Host-side sliding-window media rates (host -> receiver, capability
/// [`DirectCapabilities::HOST_LIVE_STATS`]), the same numbers as the host's
/// `measured*` session stats. Wire: these fields as `u64` LE in this order; trailing bytes
/// are ignored so later builds can append fields. `u64::MAX` means "not measured yet".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLiveStats {
    /// Length of the window the rates cover, in milliseconds.
    pub window_ms: Option<u64>,
    /// Encoded video frames per second over the window, times 100.
    pub encode_fps_x100: Option<u64>,
    /// Encoded video bitrate over the window, kbit/s.
    pub bitrate_kbps: Option<u64>,
    /// Video frames the host dropped since the session started (send queue full, abandoned
    /// sends, discarded before a key frame).
    pub dropped_frames_total: Option<u64>,
    /// Capture ticks skipped before encoding. Reusing a desktop image still counts as encoding.
    pub skipped_frames_total: Option<u64>,
}

impl HostLiveStats {
    const UNKNOWN: u64 = u64::MAX;

    fn fields(&self) -> [Option<u64>; HOST_LIVE_STATS_FIELDS] {
        [
            self.window_ms,
            self.encode_fps_x100,
            self.bitrate_kbps,
            self.dropped_frames_total,
            self.skipped_frames_total,
        ]
    }
}

/// The host's current warning codes (host -> receiver, capability
/// [`DirectCapabilities::HOST_WARNINGS`]): `HostErrorCode` kebab-case identifiers such as
/// `gamepad-driver-missing`, `gamepad-unavailable` or `encoder-fallback`. Each message
/// replaces the previous set. Wire: `u16 LE count | count × (u8 length | utf8 code)`;
/// trailing bytes are ignored so later builds can append fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct HostWarnings(pub Vec<String>);

/// XInput motor rumble command (host -> receiver, capability
/// [`DirectCapabilities::GAMEPAD_RUMBLE`]). Wire: `u8 slot | u8 large_motor | u8 small_motor`;
/// trailing bytes are ignored so later builds can append fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GamepadRumble {
    pub slot: u8,
    pub large_motor: u8,
    pub small_motor: u8,
}

pub const CLIPBOARD_READ: u8 = 1;
pub const CLIPBOARD_WRITE: u8 = 2;
pub const CLIPBOARD_OK: u8 = 0;
pub const CLIPBOARD_REJECTED: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    Subscribe(SofaLinkMediaSubscription),
    SubscribeResult(Result<(), String>),
    InputPermissions(SofaInputPermissionSnapshot),
    ReliableInput(InputDatagram),
    KeyFrameRequest(MediaKeyFrameRequest),
    /// Version 2 only, first message of each side.
    Capabilities(DirectHello),
    /// Version 2 only, receiver -> host, when [`DirectCapabilities::FEC_RECEIVE_REPORT`] is
    /// agreed.
    FecReceiveReport(FecReceiveReport),
    /// Version 2 only, host -> receiver, when [`DirectCapabilities::HOST_LIVE_STATS`] is
    /// agreed.
    HostLiveStats(HostLiveStats),
    /// Version 2 only, host -> receiver, when [`DirectCapabilities::HOST_WARNINGS`] is agreed.
    HostWarnings(HostWarnings),
    /// Version 2 only, receiver -> host, when `PLAYBACK_RECEIVE_REPORT` is agreed.
    PlaybackReceiveReport(PlaybackReceiveReport),
    /// Version 2 only, host -> receiver, when [`DirectCapabilities::GAMEPAD_RUMBLE`] is agreed.
    GamepadRumble(GamepadRumble),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireSubscription {
    #[serde(deserialize_with = "decode_codec_labels")]
    video_codecs: Vec<SofaVideoCodec>,
    route_class: String,
    subscriber_id: Option<String>,
    authorization_token: Option<String>,
    decode_formats: Option<String>,
    download_limit_bps: Option<u64>,
    video_capabilities: Option<SofaReceiverVideoCapabilities>,
    prefer_quality: bool,
}

// Subscriptions only allow strings. Serde's enum decoder also accepts {"h264":null}.
fn decode_codec_labels<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SofaVideoCodec>, D::Error> {
    Vec::<String>::deserialize(deserializer)?
        .into_iter()
        .map(|label| SofaVideoCodec::deserialize(label.into_deserializer()))
        .collect()
}

fn route_from_label(label: &str) -> Result<SofaLinkMediaRouteClass, TransportError> {
    [
        SofaLinkMediaRouteClass::Standard,
        SofaLinkMediaRouteClass::LocalLan,
    ]
    .into_iter()
    .find(|route| route.label() == label)
    .ok_or(TransportError::Protocol)
}

fn encode_subscription(
    subscription: &SofaLinkMediaSubscription,
) -> Result<Zeroizing<Vec<u8>>, TransportError> {
    let wire = WireSubscription {
        video_codecs: subscription.video_codecs.clone(),
        route_class: subscription.route_class.label().to_owned(),
        subscriber_id: subscription
            .subscriber_id
            .as_ref()
            .map(|id| id.as_str().to_owned()),
        authorization_token: subscription
            .authorization_token
            .as_ref()
            .map(|token| token.as_str().to_owned()),
        decode_formats: subscription.decode_formats.map(|formats| formats.label()),
        download_limit_bps: subscription.download_limit_bps,
        video_capabilities: subscription.video_capabilities.clone(),
        prefer_quality: subscription.prefer_quality,
    };
    let encoded = serde_json::to_vec(&wire).map_err(|_| TransportError::Protocol);
    if let Some(token) = wire.authorization_token {
        drop(Zeroizing::new(token));
    }
    encoded.map(Zeroizing::new)
}

fn decode_subscription(body: &[u8]) -> Result<SofaLinkMediaSubscription, TransportError> {
    let wire: WireSubscription =
        serde_json::from_slice(body).map_err(|_| TransportError::Protocol)?;
    let token = wire.authorization_token.map(Zeroizing::new);
    if wire.video_codecs.is_empty() || wire.video_codecs.len() > 4 {
        return Err(TransportError::Protocol);
    }
    let mut subscription = SofaLinkMediaSubscription::with_route_class(
        wire.video_codecs,
        route_from_label(&wire.route_class)?,
    );
    if let Some(subscriber_id) = wire.subscriber_id {
        subscription = subscription.with_subscriber_id(subscriber_id)?;
    }
    if let Some(token) = token {
        subscription = subscription.with_authorization_token(token.as_str())?;
    }
    if let Some(formats) = wire.decode_formats {
        subscription = subscription
            .with_decode_formats(SofaLinkVideoDecodeFormatCapability::from_label(&formats)?);
    }
    subscription = subscription.with_download_limit_bps(wire.download_limit_bps);
    if let Some(capabilities) = wire.video_capabilities {
        subscription = subscription.with_video_capabilities(capabilities, wire.prefer_quality)?;
    } else if wire.prefer_quality {
        return Err(TransportError::Protocol);
    }
    Ok(subscription)
}

fn put_input(output: &mut Vec<u8>, datagram: &InputDatagram) {
    output.extend_from_slice(&datagram.session_id.to_le_bytes());
    output.extend_from_slice(&datagram.sequence.to_le_bytes());
    output.extend_from_slice(&datagram.payload);
}

fn take_input(bytes: &[u8]) -> Result<InputDatagram, TransportError> {
    if bytes.len() < 16 {
        return Err(TransportError::MalformedDatagram);
    }
    Ok(InputDatagram {
        session_id: u64::from_le_bytes(bytes[0..8].try_into().expect("8 bytes")),
        sequence: u64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes")),
        payload: bytes[16..].to_vec(),
    })
}

pub fn encode_control(message: &ControlMessage) -> Result<Vec<u8>, TransportError> {
    let mut body = Zeroizing::new(Vec::new());
    let kind = match message {
        ControlMessage::Subscribe(subscription) => {
            body.extend_from_slice(&encode_subscription(subscription)?);
            KIND_SUBSCRIBE
        }
        ControlMessage::SubscribeResult(result) => {
            match result {
                Ok(()) => body.push(0),
                Err(reason) => {
                    body.push(1);
                    body.extend_from_slice(reason.as_bytes());
                }
            }
            KIND_SUBSCRIBE_RESULT
        }
        ControlMessage::InputPermissions(snapshot) => {
            body.extend_from_slice(&encode_input_permissions(*snapshot)?.payload);
            KIND_INPUT_PERMISSIONS
        }
        ControlMessage::ReliableInput(datagram) => {
            put_input(&mut body, datagram);
            KIND_RELIABLE_INPUT
        }
        ControlMessage::KeyFrameRequest(request) => {
            body.extend_from_slice(&encode_media_key_frame_request(*request)?);
            KIND_KEY_FRAME_REQUEST
        }
        ControlMessage::Capabilities(hello) => {
            if hello.protocol_version < DIRECT_PROTOCOL_V2 {
                return Err(TransportError::Protocol);
            }
            body.extend_from_slice(&hello.protocol_version.to_le_bytes());
            body.extend_from_slice(&hello.capabilities.bits().to_le_bytes());
            KIND_CAPABILITIES
        }
        ControlMessage::FecReceiveReport(report) => {
            for value in [
                report.frames_intact,
                report.frames_recovered,
                report.recovered_shards,
                report.frames_unrecoverable,
                report.unrecoverable_shards,
                report.late_frames,
            ] {
                body.extend_from_slice(&value.to_le_bytes());
            }
            KIND_FEC_RECEIVE_REPORT
        }
        ControlMessage::HostLiveStats(stats) => {
            for value in stats.fields() {
                body.extend_from_slice(&value.unwrap_or(HostLiveStats::UNKNOWN).to_le_bytes());
            }
            KIND_HOST_LIVE_STATS
        }
        ControlMessage::HostWarnings(HostWarnings(codes)) => {
            if codes.len() > MAX_HOST_WARNINGS {
                return Err(TransportError::Protocol);
            }
            body.extend_from_slice(&(codes.len() as u16).to_le_bytes());
            for code in codes {
                if code.is_empty() || code.len() > MAX_HOST_WARNING_CODE_BYTES {
                    return Err(TransportError::Protocol);
                }
                body.push(code.len() as u8);
                body.extend_from_slice(code.as_bytes());
            }
            KIND_HOST_WARNINGS
        }
        ControlMessage::PlaybackReceiveReport(report) => {
            report.validate()?;
            for value in report.fields() {
                body.extend_from_slice(&value.to_le_bytes());
            }
            KIND_PLAYBACK_RECEIVE_REPORT
        }
        ControlMessage::GamepadRumble(rumble) => {
            body.push(rumble.slot);
            body.push(rumble.large_motor);
            body.push(rumble.small_motor);
            KIND_GAMEPAD_RUMBLE
        }
    };
    let length = body.len() + 1;
    if length > MAX_CONTROL_MESSAGE_BYTES {
        return Err(TransportError::Protocol);
    }
    let mut encoded = Vec::with_capacity(4 + length);
    encoded.extend_from_slice(&(length as u32).to_le_bytes());
    encoded.push(kind);
    encoded.extend_from_slice(&body);
    Ok(encoded)
}

pub fn decode_control(kind: u8, body: &[u8]) -> Result<ControlMessage, TransportError> {
    match kind {
        KIND_SUBSCRIBE => decode_subscription(body).map(ControlMessage::Subscribe),
        KIND_SUBSCRIBE_RESULT => match body.split_first() {
            Some((0, [])) => Ok(ControlMessage::SubscribeResult(Ok(()))),
            Some((1, reason)) => Ok(ControlMessage::SubscribeResult(Err(
                String::from_utf8_lossy(reason).chars().take(512).collect(),
            ))),
            _ => Err(TransportError::Protocol),
        },
        KIND_INPUT_PERMISSIONS => {
            let generation = body
                .get(8..16)
                .and_then(|bytes| bytes.try_into().ok())
                .map(u64::from_le_bytes)
                .ok_or(TransportError::Protocol)?;
            decode_input_permissions(&TelemetryDatagram {
                session_id: 1,
                sequence: generation,
                payload: body.to_vec(),
            })?
            .map(ControlMessage::InputPermissions)
            .ok_or(TransportError::Protocol)
        }
        KIND_RELIABLE_INPUT => take_input(body).map(ControlMessage::ReliableInput),
        KIND_KEY_FRAME_REQUEST => decode_media_key_frame_request(body)?
            .map(ControlMessage::KeyFrameRequest)
            .ok_or(TransportError::Protocol),
        _ => Err(TransportError::Protocol),
    }
}

fn u64_at(body: &[u8], index: usize) -> u64 {
    u64::from_le_bytes(body[index * 8..index * 8 + 8].try_into().expect("8 bytes"))
}

/// Version 2 decoder: every version 1 kind exactly as [`decode_control`], plus
/// `Capabilities` and `FecReceiveReport`. Unknown kinds are still a protocol error: a new
/// kind is only sent after its capability was agreed, so it never reaches an older peer.
pub fn decode_control_v2(kind: u8, body: &[u8]) -> Result<ControlMessage, TransportError> {
    match kind {
        KIND_CAPABILITIES => {
            if body.len() < CAPABILITIES_BODY_BYTES {
                return Err(TransportError::Protocol);
            }
            let protocol_version = u16::from_le_bytes([body[0], body[1]]);
            if protocol_version < DIRECT_PROTOCOL_V2 {
                return Err(TransportError::Protocol);
            }
            Ok(ControlMessage::Capabilities(DirectHello {
                protocol_version,
                capabilities: DirectCapabilities::from_bits(u64::from_le_bytes(
                    body[2..10].try_into().expect("8 bytes"),
                )),
            }))
        }
        KIND_FEC_RECEIVE_REPORT => {
            if body.len() < FEC_RECEIVE_REPORT_FIELDS * 8 {
                return Err(TransportError::Protocol);
            }
            Ok(ControlMessage::FecReceiveReport(FecReceiveReport {
                frames_intact: u64_at(body, 0),
                frames_recovered: u64_at(body, 1),
                recovered_shards: u64_at(body, 2),
                frames_unrecoverable: u64_at(body, 3),
                unrecoverable_shards: u64_at(body, 4),
                late_frames: u64_at(body, 5),
            }))
        }
        KIND_HOST_LIVE_STATS => {
            if body.len() < HOST_LIVE_STATS_FIELDS * 8 {
                return Err(TransportError::Protocol);
            }
            let field = |index| Some(u64_at(body, index)).filter(|&v| v != HostLiveStats::UNKNOWN);
            Ok(ControlMessage::HostLiveStats(HostLiveStats {
                window_ms: field(0),
                encode_fps_x100: field(1),
                bitrate_kbps: field(2),
                dropped_frames_total: field(3),
                skipped_frames_total: field(4),
            }))
        }
        KIND_HOST_WARNINGS => decode_host_warnings(body).map(ControlMessage::HostWarnings),
        KIND_PLAYBACK_RECEIVE_REPORT => {
            if body.len() < PLAYBACK_RECEIVE_REPORT_FIELDS * 8 {
                return Err(TransportError::Protocol);
            }
            let cadence = |index| match u64_at(body, index) {
                u64::MAX => Ok(None),
                value => u32::try_from(value)
                    .map(Some)
                    .map_err(|_| TransportError::Protocol),
            };
            let dimensions = (u64_at(body, 11), u64_at(body, 12));
            let decoded_visible_size = if dimensions == (0, 0) {
                None
            } else {
                Some((
                    u32::try_from(dimensions.0).map_err(|_| TransportError::Protocol)?,
                    u32::try_from(dimensions.1).map_err(|_| TransportError::Protocol)?,
                ))
            };
            let present_timing = if u64_at(body, 13) == 0 {
                if (14..18).any(|index| u64_at(body, index) != 0) {
                    return Err(TransportError::Protocol);
                }
                None
            } else {
                Some(PlaybackPresentTiming {
                    samples: u16::try_from(u64_at(body, 13))
                        .map_err(|_| TransportError::Protocol)?,
                    gap_p95_micros: u64_at(body, 14),
                    gap_p99_micros: u64_at(body, 15),
                    gap_max_micros: u64_at(body, 16),
                    freeze_events: u64_at(body, 17),
                })
            };
            let report = PlaybackReceiveReport {
                video_session_id: u64_at(body, 0),
                sequence: u64_at(body, 1),
                submitted_frames: u64_at(body, 2),
                decoded_frames: u64_at(body, 3),
                presented_frames: u64_at(body, 4),
                queue_pressure_dropped_frames: u64_at(body, 5),
                presentation_dropped_frames: u64_at(body, 6),
                decode_faults: u64_at(body, 7),
                decode_fps_x100: cadence(8)?,
                present_fps_x100: cadence(9)?,
                target_fps: u16::try_from(u64_at(body, 10))
                    .map_err(|_| TransportError::Protocol)?,
                decoded_visible_size,
                present_timing,
            };
            report.validate()?;
            Ok(ControlMessage::PlaybackReceiveReport(report))
        }
        KIND_GAMEPAD_RUMBLE => {
            if body.len() < GAMEPAD_RUMBLE_BODY_BYTES {
                return Err(TransportError::Protocol);
            }
            Ok(ControlMessage::GamepadRumble(GamepadRumble {
                slot: body[0],
                large_motor: body[1],
                small_motor: body[2],
            }))
        }
        _ => decode_control(kind, body),
    }
}

fn decode_host_warnings(body: &[u8]) -> Result<HostWarnings, TransportError> {
    let count = body
        .get(0..2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]) as usize)
        .ok_or(TransportError::Protocol)?;
    if count > MAX_HOST_WARNINGS {
        return Err(TransportError::Protocol);
    }
    let mut rest = &body[2..];
    let mut codes = Vec::with_capacity(count);
    for _ in 0..count {
        let (&length, tail) = rest.split_first().ok_or(TransportError::Protocol)?;
        let length = length as usize;
        if length == 0 || length > MAX_HOST_WARNING_CODE_BYTES || tail.len() < length {
            return Err(TransportError::Protocol);
        }
        let code = std::str::from_utf8(&tail[..length]).map_err(|_| TransportError::Protocol)?;
        codes.push(code.to_owned());
        rest = &tail[length..];
    }
    // Anything after the list is a field appended by a later build.
    Ok(HostWarnings(codes))
}

/// Reads one control message. `Ok(None)` means the peer finished the stream cleanly.
pub async fn read_control(
    stream: &mut quinn::RecvStream,
) -> Result<Option<ControlMessage>, TransportError> {
    read_control_as(stream, DIRECT_PROTOCOL_V1).await
}

/// [`read_control`] with the decoder of the negotiated protocol version.
pub async fn read_control_as(
    stream: &mut quinn::RecvStream,
    protocol_version: u16,
) -> Result<Option<ControlMessage>, TransportError> {
    let mut length = [0u8; 4];
    match stream.read_exact(&mut length).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(error) => return Err(TransportError::Quic(error.to_string())),
    }
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > MAX_CONTROL_MESSAGE_BYTES {
        return Err(TransportError::Protocol);
    }
    let mut message = Zeroizing::new(vec![0u8; length]);
    stream
        .read_exact(&mut message)
        .await
        .map_err(|error| TransportError::Quic(error.to_string()))?;
    if protocol_version >= DIRECT_PROTOCOL_V2 {
        decode_control_v2(message[0], &message[1..]).map(Some)
    } else {
        decode_control(message[0], &message[1..]).map(Some)
    }
}

pub fn encode_media_header(
    frame: &MediaFrameDatagram,
) -> Result<[u8; MEDIA_HEADER_BYTES], TransportError> {
    encode_media_header_fields(
        frame.channel,
        frame.key_frame,
        frame.session_id,
        frame.sequence,
        frame.frame_id,
        frame.payload.len(),
    )
}

/// Encode borrowed frame metadata without copying the media payload between product adapters.
pub fn encode_media_header_fields(
    channel: SofaChannel,
    key_frame: Option<bool>,
    session_id: u64,
    sequence: u64,
    frame_id: u32,
    payload_bytes: usize,
) -> Result<[u8; MEDIA_HEADER_BYTES], TransportError> {
    if !matches!(channel, SofaChannel::Video | SofaChannel::Audio)
        || payload_bytes > MAX_MEDIA_FRAME_BYTES - MEDIA_HEADER_BYTES
    {
        return Err(TransportError::Media(
            "only bounded video and audio frames use media streams".to_owned(),
        ));
    }
    let mut header = [0u8; MEDIA_HEADER_BYTES];
    header[..4].copy_from_slice(MEDIA_MAGIC);
    header[4] = channel.into();
    header[5] = match key_frame {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    header[6..14].copy_from_slice(&session_id.to_le_bytes());
    header[14..22].copy_from_slice(&sequence.to_le_bytes());
    header[22..26].copy_from_slice(&frame_id.to_le_bytes());
    Ok(header)
}

pub fn decode_media_frame(bytes: &[u8]) -> Result<MediaFrameDatagram, TransportError> {
    let (header, payload) = bytes
        .split_first_chunk()
        .ok_or(TransportError::MalformedDatagram)?;
    let mut frame = decode_media_header(header)?;
    frame.payload = payload.to_vec();
    Ok(frame)
}

pub(super) fn decode_media_header(
    bytes: &[u8; MEDIA_HEADER_BYTES],
) -> Result<MediaFrameDatagram, TransportError> {
    if &bytes[..4] != MEDIA_MAGIC {
        return Err(TransportError::MalformedDatagram);
    }
    let channel = SofaChannel::try_from(bytes[4])?;
    if !matches!(channel, SofaChannel::Video | SofaChannel::Audio) {
        return Err(TransportError::Protocol);
    }
    let key_frame = match bytes[5] {
        0 => None,
        1 => Some(false),
        2 => Some(true),
        _ => return Err(TransportError::Protocol),
    };
    Ok(MediaFrameDatagram {
        channel,
        key_frame,
        session_id: u64::from_le_bytes(bytes[6..14].try_into().expect("8 bytes")),
        sequence: u64::from_le_bytes(bytes[14..22].try_into().expect("8 bytes")),
        frame_id: u32::from_le_bytes(bytes[22..26].try_into().expect("4 bytes")),
        payload: Vec::new(),
    })
}

pub fn encode_input_datagram(datagram: &InputDatagram) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(INPUT_DATAGRAM_HEADER_BYTES + datagram.payload.len());
    encoded.push(INPUT_DATAGRAM_TAG);
    put_input(&mut encoded, datagram);
    encoded
}

pub fn decode_input_datagram(bytes: &[u8]) -> Result<InputDatagram, TransportError> {
    match bytes.split_first() {
        Some((&INPUT_DATAGRAM_TAG, rest)) => take_input(rest),
        _ => Err(TransportError::MalformedDatagram),
    }
}

#[cfg(test)]
#[path = "wire_playback_tests.rs"]
mod playback_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_codec_labels_are_exact_lowercase_strings() {
        let labels = ["av1", "h265", "h264", "pyrowave"];
        let message = serde_json::json!({
            "videoCodecs": labels,
            "routeClass": "standard",
            "preferQuality": false
        });
        let subscription = decode_subscription(&serde_json::to_vec(&message).unwrap()).unwrap();
        assert_eq!(
            subscription.video_codecs,
            [
                SofaVideoCodec::Av1,
                SofaVideoCodec::H265,
                SofaVideoCodec::H264,
                SofaVideoCodec::Pyrowave
            ]
        );
        let encoded = encode_subscription(&subscription).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(json["videoCodecs"], serde_json::json!(labels));
        for invalid in [
            r#""H264""#,
            r#""hevc""#,
            r#""av2""#,
            r#"{"h264":null}"#,
            "1",
            "null",
        ] {
            let body = format!(
                r#"{{"videoCodecs":[{invalid}],"routeClass":"standard","preferQuality":false}}"#
            );
            assert_eq!(
                decode_subscription(body.as_bytes()),
                Err(TransportError::Protocol)
            );
        }
    }

    #[test]
    fn control_messages_round_trip_and_reject_unknown_kinds() {
        let subscription = SofaLinkMediaSubscription::with_route_class(
            [SofaVideoCodec::H265, SofaVideoCodec::H264],
            SofaLinkMediaRouteClass::LocalLan,
        )
        .with_subscriber_id("activity-1")
        .unwrap()
        .with_authorization_token("secret-token")
        .unwrap()
        .with_decode_formats(SofaLinkVideoDecodeFormatCapability::from_label("tenBit").unwrap())
        .with_download_limit_bps(Some(20_000_000));
        let messages = [
            ControlMessage::Subscribe(subscription),
            ControlMessage::SubscribeResult(Ok(())),
            ControlMessage::SubscribeResult(Err("denied".to_owned())),
            ControlMessage::InputPermissions(SofaInputPermissionSnapshot {
                generation: 3,
                allow_gamepad: true,
                allow_keyboard_mouse: true,
                allow_keyboard: true,
                allow_mouse: false,
                allow_clipboard: true,
            }),
            ControlMessage::ReliableInput(InputDatagram {
                session_id: 7,
                sequence: 9,
                payload: b"key".to_vec(),
            }),
            ControlMessage::KeyFrameRequest(MediaKeyFrameRequest {
                video_session_id: 5,
                reference_frame_id: Some(4),
            }),
        ];
        for message in messages {
            let encoded = encode_control(&message).unwrap();
            let length = u32::from_le_bytes(encoded[..4].try_into().unwrap()) as usize;
            assert_eq!(length, encoded.len() - 4);
            assert_eq!(decode_control(encoded[4], &encoded[5..]).unwrap(), message);
        }
        assert_eq!(
            decode_control(99, b"").unwrap_err(),
            TransportError::Protocol
        );
        assert_eq!(
            decode_control(KIND_SUBSCRIBE_RESULT, &[0, 1]).unwrap_err(),
            TransportError::Protocol
        );
        assert!(
            encode_control(&ControlMessage::InputPermissions(
                SofaInputPermissionSnapshot::PENDING
            ))
            .is_err()
        );
    }

    #[test]
    fn version_2_messages_round_trip_and_tolerate_appended_fields() {
        let hello = ControlMessage::Capabilities(DirectHello {
            protocol_version: DIRECT_PROTOCOL_V2,
            capabilities: DirectCapabilities::from_bits(1 | 1 << 40),
        });
        let report = ControlMessage::FecReceiveReport(FecReceiveReport {
            frames_intact: 1,
            frames_recovered: 2,
            recovered_shards: 3,
            frames_unrecoverable: 4,
            unrecoverable_shards: 5,
            late_frames: 6,
        });
        for message in [hello.clone(), report.clone()] {
            let encoded = encode_control(&message).unwrap();
            assert_eq!(
                decode_control_v2(encoded[4], &encoded[5..]).unwrap(),
                message
            );
            // The version 1 decoder keeps rejecting what it never knew.
            assert_eq!(
                decode_control(encoded[4], &encoded[5..]).unwrap_err(),
                TransportError::Protocol
            );
            let mut extended = encoded[5..].to_vec();
            extended.extend_from_slice(&[9; 16]);
            assert_eq!(decode_control_v2(encoded[4], &extended).unwrap(), message);
            assert!(decode_control_v2(encoded[4], &encoded[5..encoded.len() - 1]).is_err());
        }
        assert!(
            encode_control(&ControlMessage::Capabilities(DirectHello {
                protocol_version: DIRECT_PROTOCOL_V1,
                capabilities: DirectCapabilities::NONE,
            }))
            .is_err()
        );
        assert!(decode_control_v2(KIND_CAPABILITIES, &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert_eq!(
            decode_control_v2(99, b"").unwrap_err(),
            TransportError::Protocol
        );
        let peer = DirectCapabilities::from_bits(1 | 1 << 40);
        let agreed = DirectCapabilities::SUPPORTED.intersection(peer);
        assert_eq!(
            agreed,
            DirectCapabilities::FEC_RECEIVE_REPORT,
            "unknown bits drop"
        );
        assert!(
            !DirectNegotiation::V1.allows(DirectCapabilities::FEC_RECEIVE_REPORT),
            "version 1 never allows a capability"
        );
    }

    #[test]
    fn host_live_stats_and_warnings_round_trip_and_tolerate_appended_fields() {
        let stats = ControlMessage::HostLiveStats(HostLiveStats {
            window_ms: Some(5_000),
            encode_fps_x100: Some(5_990),
            bitrate_kbps: Some(9_600),
            dropped_frames_total: Some(3),
            skipped_frames_total: None,
        });
        let warnings = ControlMessage::HostWarnings(HostWarnings(vec![
            "gamepad-driver-missing".to_owned(),
            "encoder-fallback".to_owned(),
        ]));
        let empty = ControlMessage::HostWarnings(HostWarnings::default());
        for message in [stats.clone(), warnings.clone(), empty] {
            let encoded = encode_control(&message).unwrap();
            assert_eq!(
                decode_control_v2(encoded[4], &encoded[5..]).unwrap(),
                message
            );
            assert_eq!(
                decode_control(encoded[4], &encoded[5..]).unwrap_err(),
                TransportError::Protocol,
                "a version 1 peer never learns kinds 8 and 9"
            );
            let mut extended = encoded[5..].to_vec();
            extended.extend_from_slice(&[7; 24]);
            assert_eq!(decode_control_v2(encoded[4], &extended).unwrap(), message);
        }
        let encoded = encode_control(&stats).unwrap();
        assert_eq!(encoded[4], KIND_HOST_LIVE_STATS);
        assert_eq!(encoded.len(), 4 + 1 + 5 * 8);
        assert!(decode_control_v2(KIND_HOST_LIVE_STATS, &encoded[5..encoded.len() - 1]).is_err());
        let encoded = encode_control(&warnings).unwrap();
        assert_eq!(encoded[4], KIND_HOST_WARNINGS);
        assert!(decode_control_v2(KIND_HOST_WARNINGS, &encoded[5..encoded.len() - 1]).is_err());
        assert!(
            decode_control_v2(KIND_HOST_WARNINGS, &[1, 0, 0]).is_err(),
            "empty code"
        );
        assert!(
            decode_control_v2(KIND_HOST_WARNINGS, &[0xff, 0xff]).is_err(),
            "too many"
        );
        assert!(
            encode_control(&ControlMessage::HostWarnings(HostWarnings(vec![
                "x".repeat(65)
            ])))
            .is_err()
        );
        let legacy_v2 = DirectCapabilities::from_bits(0b1_1111);
        assert_eq!(
            DirectCapabilities::SUPPORTED.intersection(legacy_v2).bits(),
            0b1_1111,
            "bits 0-4: FEC report, host live stats, host warnings, playback report, gamepad rumble"
        );
        assert_eq!(DirectCapabilities::OPUS_SHORT_FRAMES.bits(), 1 << 5);
        assert!(!legacy_v2.contains(DirectCapabilities::OPUS_SHORT_FRAMES));
        assert_eq!(DirectCapabilities::SUPPORTED.bits(), 0b11_1111);
    }

    #[test]
    fn v2_fixed_body_truncation_never_decodes_partial_metrics() {
        let messages = [
            ControlMessage::Capabilities(DirectHello {
                protocol_version: DIRECT_PROTOCOL_V2,
                capabilities: DirectCapabilities::SUPPORTED,
            }),
            ControlMessage::FecReceiveReport(FecReceiveReport {
                frames_intact: 1,
                frames_recovered: 2,
                recovered_shards: 3,
                frames_unrecoverable: 4,
                unrecoverable_shards: 5,
                late_frames: 6,
            }),
            ControlMessage::HostLiveStats(HostLiveStats {
                window_ms: Some(5_000),
                encode_fps_x100: None,
                bitrate_kbps: Some(0),
                dropped_frames_total: Some(0),
                skipped_frames_total: None,
            }),
        ];
        for message in messages {
            let encoded = encode_control(&message).unwrap();
            let kind = encoded[4];
            let body = &encoded[5..];
            for end in 0..body.len() {
                assert_eq!(
                    decode_control_v2(kind, &body[..end]),
                    Err(TransportError::Protocol),
                    "kind {kind}, truncated body length {end}"
                );
            }
            assert_eq!(decode_control_v2(kind, body).unwrap(), message);
        }
    }

    #[test]
    fn host_warning_lists_reject_malformed_lengths_and_utf8() {
        let mut too_long = vec![1, 0, (MAX_HOST_WARNING_CODE_BYTES + 1) as u8];
        too_long.extend(vec![b'x'; MAX_HOST_WARNING_CODE_BYTES + 1]);
        for body in [
            vec![1, 0, 1, 0xff],
            vec![1, 0, 2, 0xc3, 0x28],
            vec![2, 0, 1, b'x'],
            vec![1, 0, 3, b'a', b'b'],
            too_long,
        ] {
            assert_eq!(
                decode_control_v2(KIND_HOST_WARNINGS, &body),
                Err(TransportError::Protocol),
                "malformed warning list {body:?}"
            );
        }
        let maximum =
            ControlMessage::HostWarnings(HostWarnings(vec![
                "x".repeat(MAX_HOST_WARNING_CODE_BYTES);
                MAX_HOST_WARNINGS
            ]));
        let encoded = encode_control(&maximum).unwrap();
        assert_eq!(
            decode_control_v2(encoded[4], &encoded[5..]).unwrap(),
            maximum,
            "maximum-size future warning codes remain forward compatible"
        );
    }

    #[test]
    fn host_live_stats_keep_unknown_distinct_from_zero() {
        for value in [None, Some(0), Some(1_234)] {
            let message = ControlMessage::HostLiveStats(HostLiveStats {
                window_ms: value,
                encode_fps_x100: value,
                bitrate_kbps: value,
                dropped_frames_total: value,
                skipped_frames_total: value,
            });
            let encoded = encode_control(&message).unwrap();
            assert_eq!(
                decode_control_v2(encoded[4], &encoded[5..]).unwrap(),
                message,
                "missing metrics must not become measured zero"
            );
        }
    }

    #[test]
    fn media_and_input_framing_are_exact() {
        let frame = MediaFrameDatagram {
            channel: SofaChannel::Video,
            key_frame: Some(true),
            session_id: 11,
            sequence: 12,
            frame_id: 13,
            payload: vec![1, 2, 3],
        };
        let mut encoded = encode_media_header(&frame).unwrap().to_vec();
        encoded.extend_from_slice(&frame.payload);
        assert_eq!(decode_media_frame(&encoded).unwrap(), frame);
        encoded[5] = 3;
        assert_eq!(
            decode_media_frame(&encoded).unwrap_err(),
            TransportError::Protocol
        );
        encoded[0] = b'X';
        assert_eq!(
            decode_media_frame(&encoded).unwrap_err(),
            TransportError::MalformedDatagram
        );
        let input = MediaFrameDatagram {
            channel: SofaChannel::Input,
            ..frame
        };
        assert!(encode_media_header(&input).is_err());

        let datagram = InputDatagram {
            session_id: 1,
            sequence: 2,
            payload: vec![9; 5],
        };
        assert_eq!(
            decode_input_datagram(&encode_input_datagram(&datagram)).unwrap(),
            datagram
        );
        assert_eq!(
            decode_input_datagram(&[0x49, 0, 0]).unwrap_err(),
            TransportError::MalformedDatagram
        );
        assert_eq!(
            decode_input_datagram(b"").unwrap_err(),
            TransportError::MalformedDatagram
        );
    }

    #[test]
    fn gamepad_rumble_round_trips_in_v2_and_is_rejected_in_v1() {
        let msg = ControlMessage::GamepadRumble(GamepadRumble {
            slot: 2,
            large_motor: 180,
            small_motor: 95,
        });
        let encoded = encode_control(&msg).unwrap();
        assert_eq!(encoded[4], KIND_GAMEPAD_RUMBLE);
        assert_eq!(decode_control_v2(encoded[4], &encoded[5..]).unwrap(), msg);

        // Trailing bytes are ignored for forward compatibility; short bodies are rejected.
        let mut extended = encoded[5..].to_vec();
        extended.extend_from_slice(&[1, 2]);
        assert_eq!(
            decode_control_v2(KIND_GAMEPAD_RUMBLE, &extended).unwrap(),
            msg
        );
        assert_eq!(
            decode_control_v2(KIND_GAMEPAD_RUMBLE, &[0, 1]),
            Err(TransportError::Protocol)
        );
        assert_eq!(
            decode_control(KIND_GAMEPAD_RUMBLE, &encoded[5..]),
            Err(TransportError::Protocol)
        );
    }
}
