//! LGSA audio framing shared by native and platform-provided Opus decoders.
//! The payload is a raw Opus packet, not an Ogg page or an Opus identification header.
use std::fmt;

use crate::{
    AudioChannels, AudioMediaTimestamp, EncodedOpusPacket, OpusFrameDuration, OpusPacketTiming,
    STREAM_AUDIO_SAMPLE_RATE_HZ,
};

const OPUS_AUDIO_MAGIC: &[u8; 4] = b"LGSA";
const OPUS_AUDIO_VERSION: u8 = 1;
const OPUS_AUDIO_CODEC: u8 = 1;
pub const OPUS_AUDIO_HEADER_LEN: usize = 40;
/// Sized for stereo and Vorbis-family multistream surround packets.
pub const OPUS_AUDIO_MAX_PACKET_BYTES: usize = 4_000;
pub const OPUS_AUDIO_ENVELOPE: &str = "LGSA/opus";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpusAudioEnvelopeError {
    InvalidFrameSamples(u16),
    TruncatedPacket,
    InvalidMagic,
    UnsupportedVersion(u8),
    UnsupportedCodec(u8),
    UnsupportedChannels(u8),
    UnsupportedSampleRate(u16),
    InvalidHeaderLength(u16),
    InvalidPayloadLength { expected: usize, actual: usize },
    OversizedPayload(usize),
}

impl fmt::Display for OpusAudioEnvelopeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFrameSamples(samples) => write!(
                formatter,
                "Opus frame size {samples} samples is unsupported"
            ),
            Self::TruncatedPacket => formatter.write_str("Opus audio packet is truncated"),
            Self::InvalidMagic => formatter.write_str("Opus audio packet magic is invalid"),
            Self::UnsupportedVersion(version) => write!(
                formatter,
                "Opus audio packet version {version} is unsupported"
            ),
            Self::UnsupportedCodec(codec) => {
                write!(formatter, "audio packet codec {codec} is unsupported")
            }
            Self::UnsupportedChannels(channels) => write!(
                formatter,
                "audio packet channel count {channels} is unsupported"
            ),
            Self::UnsupportedSampleRate(rate) => write!(
                formatter,
                "audio packet sample rate {rate} Hz is unsupported"
            ),
            Self::InvalidHeaderLength(length) => {
                write!(formatter, "Opus audio header length {length} is invalid")
            }
            Self::InvalidPayloadLength { expected, actual } => write!(
                formatter,
                "Opus packet payload length is {actual}, expected {expected}"
            ),
            Self::OversizedPayload(bytes) => write!(
                formatter,
                "Opus packet payload has {bytes} bytes and exceeds the limit"
            ),
        }
    }
}

impl std::error::Error for OpusAudioEnvelopeError {}

pub fn encode_opus_audio_payload(
    packet: &EncodedOpusPacket,
) -> Result<Vec<u8>, OpusAudioEnvelopeError> {
    if packet.payload.len() > OPUS_AUDIO_MAX_PACKET_BYTES {
        return Err(OpusAudioEnvelopeError::OversizedPayload(
            packet.payload.len(),
        ));
    }
    let mut encoded = Vec::with_capacity(OPUS_AUDIO_HEADER_LEN + packet.payload.len());
    encoded.extend_from_slice(OPUS_AUDIO_MAGIC);
    encoded.push(OPUS_AUDIO_VERSION);
    encoded.push(OPUS_AUDIO_CODEC);
    encoded.push(packet.timing.channels as u8);
    encoded.push(OPUS_AUDIO_HEADER_LEN as u8);
    encoded.extend_from_slice(&packet.timing.sequence.to_le_bytes());
    encoded.extend_from_slice(&packet.timing.timestamp.media_time_us.to_le_bytes());
    encoded.extend_from_slice(&packet.timing.timestamp.sample_index.to_le_bytes());
    encoded.extend_from_slice(
        &packet
            .timing
            .frame_duration
            .samples_per_channel()
            .to_le_bytes(),
    );
    encoded.extend_from_slice(&(STREAM_AUDIO_SAMPLE_RATE_HZ as u16).to_le_bytes());
    encoded.extend_from_slice(&(packet.payload.len() as u32).to_le_bytes());
    encoded.extend_from_slice(&packet.payload);
    Ok(encoded)
}

pub fn decode_opus_audio_payload(
    payload: &[u8],
) -> Result<EncodedOpusPacket, OpusAudioEnvelopeError> {
    if payload.len() < OPUS_AUDIO_HEADER_LEN {
        return Err(OpusAudioEnvelopeError::TruncatedPacket);
    }
    if &payload[0..4] != OPUS_AUDIO_MAGIC {
        return Err(OpusAudioEnvelopeError::InvalidMagic);
    }
    if payload[4] != OPUS_AUDIO_VERSION {
        return Err(OpusAudioEnvelopeError::UnsupportedVersion(payload[4]));
    }
    if payload[5] != OPUS_AUDIO_CODEC {
        return Err(OpusAudioEnvelopeError::UnsupportedCodec(payload[5]));
    }
    let channels = match payload[6] {
        1 => AudioChannels::Mono,
        2 => AudioChannels::Stereo,
        6 => AudioChannels::Surround51,
        8 => AudioChannels::Surround71,
        channels => return Err(OpusAudioEnvelopeError::UnsupportedChannels(channels)),
    };
    let header_len = u16::from(payload[7]);
    if usize::from(header_len) != OPUS_AUDIO_HEADER_LEN {
        return Err(OpusAudioEnvelopeError::InvalidHeaderLength(header_len));
    }
    let sequence = read_u64(payload, 8);
    let media_time_us = read_u64(payload, 16);
    let sample_index = read_u64(payload, 24);
    let frame_samples = u16::from_le_bytes([payload[32], payload[33]]);
    let frame_duration = OpusFrameDuration::from_samples_per_channel(frame_samples)?;
    let sample_rate_hz = u16::from_le_bytes([payload[34], payload[35]]);
    if u32::from(sample_rate_hz) != STREAM_AUDIO_SAMPLE_RATE_HZ {
        return Err(OpusAudioEnvelopeError::UnsupportedSampleRate(
            sample_rate_hz,
        ));
    }
    let payload_len =
        u32::from_le_bytes([payload[36], payload[37], payload[38], payload[39]]) as usize;
    if payload_len > OPUS_AUDIO_MAX_PACKET_BYTES {
        return Err(OpusAudioEnvelopeError::OversizedPayload(payload_len));
    }
    let actual_payload_len = payload.len().saturating_sub(OPUS_AUDIO_HEADER_LEN);
    if payload_len != actual_payload_len {
        return Err(OpusAudioEnvelopeError::InvalidPayloadLength {
            expected: payload_len,
            actual: actual_payload_len,
        });
    }
    Ok(EncodedOpusPacket {
        timing: OpusPacketTiming {
            sequence,
            timestamp: AudioMediaTimestamp {
                media_time_us,
                sample_index,
            },
            channels,
            frame_duration,
        },
        payload: payload[OPUS_AUDIO_HEADER_LEN..].to_vec(),
    })
}

fn read_u64(payload: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        payload[offset],
        payload[offset + 1],
        payload[offset + 2],
        payload[offset + 3],
        payload[offset + 4],
        payload[offset + 5],
        payload[offset + 6],
        payload[offset + 7],
    ])
}

#[cfg(test)]
#[path = "audio_envelope/tests.rs"]
mod tests;
