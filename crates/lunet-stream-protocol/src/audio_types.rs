use std::fmt;

use crate::OpusAudioEnvelopeError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AudioChannels {
    Mono = 1,
    Stereo = 2,
    Surround51 = 6,
    Surround71 = 8,
}

impl AudioChannels {
    pub const fn count(self) -> usize {
        self as usize
    }

    pub const fn is_surround(self) -> bool {
        matches!(self, Self::Surround51 | Self::Surround71)
    }
}

impl TryFrom<u16> for AudioChannels {
    type Error = UnsupportedAudioChannels;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Mono),
            2 => Ok(Self::Stereo),
            6 => Ok(Self::Surround51),
            8 => Ok(Self::Surround71),
            _ => Err(UnsupportedAudioChannels(value)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedAudioChannels(pub u16);

impl fmt::Display for UnsupportedAudioChannels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "audio channel count {} is unsupported", self.0)
    }
}

impl std::error::Error for UnsupportedAudioChannels {}

pub const STREAM_AUDIO_SAMPLE_RATE_HZ: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AudioMediaTimestamp {
    pub media_time_us: u64,
    pub sample_index: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpusFrameDuration {
    Millis2_5,
    Millis5,
    Millis10,
    Millis20,
}

impl OpusFrameDuration {
    pub const fn samples_per_channel(self) -> u16 {
        match self {
            Self::Millis2_5 => 120,
            Self::Millis5 => 240,
            Self::Millis10 => 480,
            Self::Millis20 => 960,
        }
    }

    pub const fn duration_us(self) -> u64 {
        match self {
            Self::Millis2_5 => 2_500,
            Self::Millis5 => 5_000,
            Self::Millis10 => 10_000,
            Self::Millis20 => 20_000,
        }
    }

    pub fn from_samples_per_channel(samples: u16) -> Result<Self, OpusAudioEnvelopeError> {
        match samples {
            120 => Ok(Self::Millis2_5),
            240 => Ok(Self::Millis5),
            480 => Ok(Self::Millis10),
            960 => Ok(Self::Millis20),
            _ => Err(OpusAudioEnvelopeError::InvalidFrameSamples(samples)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpusPacketTiming {
    pub sequence: u64,
    pub timestamp: AudioMediaTimestamp,
    pub channels: AudioChannels,
    pub frame_duration: OpusFrameDuration,
}

impl OpusPacketTiming {
    pub fn is_followed_by(self, following: Self) -> bool {
        self.sequence.checked_add(1) == Some(following.sequence)
            && self
                .timestamp
                .media_time_us
                .checked_add(self.frame_duration.duration_us())
                == Some(following.timestamp.media_time_us)
            && self
                .timestamp
                .sample_index
                .checked_add(u64::from(self.frame_duration.samples_per_channel()))
                == Some(following.timestamp.sample_index)
            && self.channels == following.channels
            && self.frame_duration == following.frame_duration
    }

    pub fn next(self) -> Self {
        let frame_samples = u64::from(self.frame_duration.samples_per_channel());
        Self {
            sequence: self.sequence.saturating_add(1),
            timestamp: AudioMediaTimestamp {
                media_time_us: self
                    .timestamp
                    .media_time_us
                    .saturating_add(self.frame_duration.duration_us()),
                sample_index: self.timestamp.sample_index.saturating_add(frame_samples),
            },
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedOpusPacket {
    pub timing: OpusPacketTiming,
    pub payload: Vec<u8>,
}
