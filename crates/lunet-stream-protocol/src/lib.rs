#![forbid(unsafe_code)]

pub mod audio_envelope;
mod audio_types;
mod encoder_structure;
mod input;
mod media_profile;
pub mod nearby_session;
mod pairing;
mod video_codec;
mod video_configuration;
pub mod video_envelope;

pub use audio_envelope::{
    OPUS_AUDIO_ENVELOPE, OPUS_AUDIO_HEADER_LEN, OPUS_AUDIO_MAX_PACKET_BYTES,
    OpusAudioEnvelopeError, decode_opus_audio_payload, encode_opus_audio_payload,
};
pub use audio_types::{
    AudioChannels, AudioMediaTimestamp, EncodedOpusPacket, OpusFrameDuration, OpusPacketTiming,
    STREAM_AUDIO_SAMPLE_RATE_HZ, UnsupportedAudioChannels,
};

pub use input::{
    AppliedGuestInputEvent, GamepadAxis, GamepadButton, GamepadButtonState, GamepadMotionSensor,
    GamepadTouchState, GuestGamepadInputEnvelope, GuestGamepadInputEvent, GuestInputEvent,
    GuestKeyboardInputEvent, GuestMouseInputEnvelope, GuestMouseInputEvent, GuestTextInputEvent,
    InputDestination, KeyCode, KeyModifiers, KeyboardKeyState, KeyboardPhysicalKey,
    MAX_GUEST_TEXT_BYTES, MouseButton, MouseButtonState,
};

pub use encoder_structure::{
    MAX_SOFA_SLICES_PER_FRAME, SOFA_ENCODER_STRUCTURE_VERSION, SofaEncoderStructureRequest,
    merge_encoder_structure_requests,
};
pub use media_profile::{
    SOFA_INPUT_CAPABILITIES_VERSION, SOFA_MEDIA_PROFILE_VERSION, SofaInputCapabilities,
    SofaMediaProfile, SofaMediaProfileKind,
};
pub use video_codec::SofaVideoCodec;
pub use video_configuration::{
    MAX_RECEIVER_VIDEO_MODES, SofaReceiverVideoCapabilities, SofaVideoMode,
    SofaVideoRecoveryReason, recovery_video_mode, select_shared_video_mode,
};
pub use video_envelope::{
    SofaHdrStaticMetadata, SofaHostFramePath, SofaVideoAccessUnitRef, SofaVideoFrame,
    SofaVideoScreenRegion, borrow_video_frame, borrow_video_frame_access_unit, decode_video_frame,
    encode_video_frame, encode_video_frame_with_layout, video_frame_screen_regions,
};

pub use pairing::{
    PAIRING_MAX_PAYLOAD_BYTES, PairingFrame, PairingFrameError, PairingOperation,
    PairingResponseStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SofaChannel {
    Video = 1,
    Audio = 2,
    Input = 3,
    Telemetry = 4,
}

impl TryFrom<u8> for SofaChannel {
    type Error = SofaProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Video),
            2 => Ok(Self::Audio),
            3 => Ok(Self::Input),
            4 => Ok(Self::Telemetry),
            unknown => Err(SofaProtocolError::UnknownChannel(unknown)),
        }
    }
}

impl From<SofaChannel> for u8 {
    fn from(channel: SofaChannel) -> Self {
        channel as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SofaProtocolError {
    HeaderTooShort { expected: usize, actual: usize },
    UnknownChannel(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SofaDatagramHeader {
    pub version: u8,
    pub channel: SofaChannel,
    pub flags: u16,
    pub session_id: u64,
    pub sequence: u64,
    pub send_time_us: u64,
    pub frame_id: u32,
    pub fragment_index: u16,
    pub fragment_count: u16,
}

impl SofaDatagramHeader {
    pub const ENCODED_LEN: usize = 36;

    pub fn encode(&self) -> [u8; Self::ENCODED_LEN] {
        let mut bytes = [0; Self::ENCODED_LEN];
        bytes[0] = self.version;
        bytes[1] = self.channel.into();
        bytes[2..4].copy_from_slice(&self.flags.to_be_bytes());
        bytes[4..12].copy_from_slice(&self.session_id.to_be_bytes());
        bytes[12..20].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[20..28].copy_from_slice(&self.send_time_us.to_be_bytes());
        bytes[28..32].copy_from_slice(&self.frame_id.to_be_bytes());
        bytes[32..34].copy_from_slice(&self.fragment_index.to_be_bytes());
        bytes[34..36].copy_from_slice(&self.fragment_count.to_be_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, SofaProtocolError> {
        if bytes.len() < Self::ENCODED_LEN {
            return Err(SofaProtocolError::HeaderTooShort {
                expected: Self::ENCODED_LEN,
                actual: bytes.len(),
            });
        }

        Ok(Self {
            version: bytes[0],
            channel: SofaChannel::try_from(bytes[1])?,
            flags: u16::from_be_bytes([bytes[2], bytes[3]]),
            session_id: u64::from_be_bytes(bytes[4..12].try_into().expect("fixed slice")),
            sequence: u64::from_be_bytes(bytes[12..20].try_into().expect("fixed slice")),
            send_time_us: u64::from_be_bytes(bytes[20..28].try_into().expect("fixed slice")),
            frame_id: u32::from_be_bytes(bytes[28..32].try_into().expect("fixed slice")),
            fragment_index: u16::from_be_bytes(bytes[32..34].try_into().expect("fixed slice")),
            fragment_count: u16::from_be_bytes(bytes[34..36].try_into().expect("fixed slice")),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteKind {
    LanIpv6,
    LanIpv4,
    WanIpv6,
    WanIpv4,
}

impl RouteKind {
    const fn priority(self) -> u8 {
        match self {
            Self::LanIpv4 => 0,
            Self::LanIpv6 => 1,
            Self::WanIpv6 => 2,
            Self::WanIpv4 => 3,
        }
    }

    pub const fn priority_value(self) -> u8 {
        self.priority()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteCandidate {
    pub kind: RouteKind,
    pub latency_ms: u32,
    pub available: bool,
}

impl RouteCandidate {
    pub const fn new(kind: RouteKind, latency_ms: u32, available: bool) -> Self {
        Self {
            kind,
            latency_ms,
            available,
        }
    }
}
