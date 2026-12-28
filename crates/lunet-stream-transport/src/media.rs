//! Subscription, media sink and close notifications for a receiver session.

use std::{fmt, time::Duration};

use zeroize::Zeroizing;

use crate::{MediaFrameLoss, MediaKeyFrameRequest, TransportError};
use lunet_stream_protocol::{SofaChannel, SofaVideoCodec};

const SOFALINK_MEDIA_SUBSCRIBER_ID_MAX_BYTES: usize = 128;
const SOFALINK_MEDIA_AUTHORIZATION_TOKEN_MAX_BYTES: usize = 128;

/// Exact nominal cadence used by transport pacing and bounded receive queues.
///
/// The transport wire remains unchanged: this value is local scheduling metadata supplied by the
/// media owner. Keeping the ratio exact avoids silently turning NTSC rates such as 60000/1001 into
/// either 59 or 60 FPS while preserving the existing integer-FPS API as a compatibility boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MediaFrameCadence {
    numerator: u32,
    denominator: u32,
}

impl MediaFrameCadence {
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, TransportError> {
        if numerator == 0 || denominator == 0 {
            return Err(TransportError::Protocol);
        }
        let divisor = greatest_common_divisor(numerator, denominator);
        Ok(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }

    pub fn from_frames_per_second(frames_per_second: u16) -> Result<Self, TransportError> {
        Self::new(u32::from(frames_per_second), 1)
    }

    pub const fn numerator(self) -> u32 {
        self.numerator
    }

    pub const fn denominator(self) -> u32 {
        self.denominator
    }

    /// Returns the floor of one nominal frame period at nanosecond precision.
    pub fn frame_period(self) -> Duration {
        let nanoseconds =
            (1_000_000_000u128 * u128::from(self.denominator)) / u128::from(self.numerator);
        Duration::from_nanos(nanoseconds.clamp(1, u128::from(u64::MAX)) as u64)
    }
}

fn greatest_common_divisor(mut left: u32, mut right: u32) -> u32 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left.max(1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFrameDatagram {
    pub channel: SofaChannel,
    pub key_frame: Option<bool>,
    pub session_id: u64,
    pub sequence: u64,
    pub frame_id: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SofaLinkVideoDecodeFormatCapability {
    pub ten_bit: bool,
    pub hdr: bool,
    pub yuv444: bool,
}

impl SofaLinkVideoDecodeFormatCapability {
    pub const fn none() -> Self {
        Self {
            ten_bit: false,
            hdr: false,
            yuv444: false,
        }
    }

    pub fn label(self) -> String {
        let mut parts = Vec::new();
        if self.ten_bit {
            parts.push("tenBit");
        }
        if self.hdr {
            parts.push("hdr");
        }
        if self.yuv444 {
            parts.push("yuv444");
        }
        if parts.is_empty() {
            "none".to_string()
        } else {
            parts.join("+")
        }
    }

    pub fn from_label(value: &str) -> Result<Self, TransportError> {
        if value == "none" {
            return Ok(Self::none());
        }
        let mut capability = Self::none();
        for part in value.split('+').filter(|part| !part.is_empty()) {
            match part {
                "tenBit" => capability.ten_bit = true,
                "hdr" => {
                    capability.hdr = true;
                    capability.ten_bit = true;
                }
                "yuv444" => capability.yuv444 = true,
                _ => return Err(TransportError::Protocol),
            }
        }
        Ok(capability)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SofaLinkMediaSubscription {
    pub video_codecs: Vec<SofaVideoCodec>,
    pub route_class: SofaLinkMediaRouteClass,
    pub subscriber_id: Option<SofaLinkMediaSubscriberId>,
    pub authorization_token: Option<SofaLinkMediaAuthorizationToken>,
    /// Guest-advertised decode ceiling. Absent means host keeps probe-driven selection.
    pub decode_formats: Option<SofaLinkVideoDecodeFormatCapability>,
    /// Guest receive ceiling in bits per second. Absent means unrestricted.
    pub download_limit_bps: Option<u64>,
    /// Receiver-proven combinations; sent on the bounded reliable control stream.
    pub video_capabilities: Option<lunet_stream_protocol::SofaReceiverVideoCapabilities>,
    pub prefer_quality: bool,
}

impl SofaLinkMediaSubscription {
    pub fn new(video_codecs: impl IntoIterator<Item = SofaVideoCodec>) -> Self {
        Self::with_route_class(video_codecs, SofaLinkMediaRouteClass::Standard)
    }

    pub fn with_route_class(
        video_codecs: impl IntoIterator<Item = SofaVideoCodec>,
        route_class: SofaLinkMediaRouteClass,
    ) -> Self {
        let mut deduped = Vec::new();
        for codec in video_codecs {
            if !deduped.contains(&codec) {
                deduped.push(codec);
            }
        }
        if deduped.is_empty() {
            deduped.push(SofaVideoCodec::H264);
        }
        Self {
            video_codecs: deduped,
            route_class,
            subscriber_id: None,
            authorization_token: None,
            decode_formats: None,
            download_limit_bps: None,
            video_capabilities: None,
            prefer_quality: false,
        }
    }

    pub fn with_subscriber_id(
        mut self,
        subscriber_id: impl AsRef<str>,
    ) -> Result<Self, TransportError> {
        self.subscriber_id = Some(SofaLinkMediaSubscriberId::new(subscriber_id)?);
        Ok(self)
    }

    pub fn with_decode_formats(
        mut self,
        decode_formats: SofaLinkVideoDecodeFormatCapability,
    ) -> Self {
        self.decode_formats = Some(decode_formats);
        self
    }

    pub fn with_download_limit_bps(mut self, download_limit_bps: Option<u64>) -> Self {
        self.download_limit_bps = download_limit_bps.filter(|value| *value > 0);
        self
    }

    pub fn with_video_capabilities(
        mut self,
        capabilities: lunet_stream_protocol::SofaReceiverVideoCapabilities,
        prefer_quality: bool,
    ) -> Result<Self, TransportError> {
        capabilities.validate().map_err(TransportError::Media)?;
        self.video_capabilities = Some(capabilities);
        self.prefer_quality = prefer_quality;
        Ok(self)
    }

    pub fn with_authorization_token(
        mut self,
        authorization_token: impl AsRef<str>,
    ) -> Result<Self, TransportError> {
        self.authorization_token = Some(SofaLinkMediaAuthorizationToken::new(authorization_token)?);
        Ok(self)
    }
}

/// Bearer authorization material. Copies are independently zeroed on drop and
/// debug output never reveals the token value.
pub struct SofaLinkMediaAuthorizationToken(Zeroizing<String>);

impl SofaLinkMediaAuthorizationToken {
    pub fn new(value: impl AsRef<str>) -> Result<Self, TransportError> {
        let value = value.as_ref().trim();
        if value.is_empty()
            || value.len() > SOFALINK_MEDIA_AUTHORIZATION_TOKEN_MAX_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(TransportError::Protocol);
        }
        Ok(Self(Zeroizing::new(value.to_owned())))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Clone for SofaLinkMediaAuthorizationToken {
    fn clone(&self) -> Self {
        Self(Zeroizing::new(self.as_str().to_owned()))
    }
}

impl fmt::Debug for SofaLinkMediaAuthorizationToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SofaLinkMediaAuthorizationToken([REDACTED])")
    }
}

impl PartialEq for SofaLinkMediaAuthorizationToken {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for SofaLinkMediaAuthorizationToken {}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SofaLinkMediaSubscriberId(String);

impl SofaLinkMediaSubscriberId {
    pub fn new(value: impl AsRef<str>) -> Result<Self, TransportError> {
        let value = value.as_ref().trim();
        if value.is_empty()
            || value.len() > SOFALINK_MEDIA_SUBSCRIBER_ID_MAX_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(TransportError::Protocol);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Direct-path route classes only; LINK/relay route classes were not copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SofaLinkMediaRouteClass {
    Standard,
    LocalLan,
}

impl SofaLinkMediaRouteClass {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::LocalLan => "localLan",
        }
    }
}

pub trait MediaFrameSink: Send + Sync {
    fn accept_media_frame(&self, frame: MediaFrameDatagram) -> Result<(), TransportError>;

    fn accept_media_frame_loss(&self, _loss: MediaFrameLoss) -> Result<(), TransportError> {
        Ok(())
    }

    /// Takes one coalesced decoder-recovery request produced by this sink. Implementations must
    /// keep this path bounded and return `None` after cancellation or receiver disconnect.
    fn take_media_key_frame_request(&self) -> Option<MediaKeyFrameRequest> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SofaLinkCloseOutcome {
    DirectPathRecoveryRequested,
    PeerApplicationClosed { error_code: u64, reason: Vec<u8> },
    LocallyClosed,
    Reset,
    TimedOut,
    TransportFailure(String),
}

impl fmt::Display for SofaLinkCloseOutcome {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DirectPathRecoveryRequested => output.write_str("direct path recovery requested"),
            Self::PeerApplicationClosed { error_code, reason } => write!(
                output,
                "peer application closed ({error_code}): {}",
                String::from_utf8_lossy(reason),
            ),
            Self::LocallyClosed => output.write_str("locally closed"),
            Self::Reset => output.write_str("connection reset"),
            Self::TimedOut => output.write_str("connection timed out"),
            Self::TransportFailure(reason) => write!(output, "transport failed: {reason}"),
        }
    }
}
