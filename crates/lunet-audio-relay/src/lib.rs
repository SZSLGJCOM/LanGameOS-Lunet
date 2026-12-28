//! Guest PCM relay into the shared audio ring.
//!
//! The guest side converts interleaved `f32` PCM at the guest rate into interleaved
//! little-endian `i16` at the device (AAudio) rate and queues whole frames only, so the app side
//! can always pull frame-aligned data. Conversion and resampling reuse `lunet_pc_runtime::audio`.

pub mod mixer;

use std::io;

use lunet_ipc_ring::{Consumer, Producer};
use lunet_pc_runtime::audio::{LinearResampler, f32_to_i16};

/// Largest channel count the relay carries (7.1).
pub const MAX_CHANNELS: u16 = 8;
const SAMPLE_BYTES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl PcmFormat {
    pub(crate) fn validate(self) -> Result<Self, AudioError> {
        if self.sample_rate == 0 {
            return Err(AudioError::ZeroRate);
        }
        if self.channels == 0 || self.channels > MAX_CHANNELS {
            return Err(AudioError::UnsupportedChannels(self.channels));
        }
        Ok(self)
    }

    pub fn frame_bytes(self) -> usize {
        usize::from(self.channels) * SAMPLE_BYTES
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioError {
    ZeroRate,
    UnsupportedChannels(u16),
    /// Input length is not a whole number of frames.
    PartialFrame { samples: usize, channels: u16 },
}

/// Guest-side writer.
pub struct GuestRelay {
    device: PcmFormat,
    resampler: LinearResampler,
    resampled: Vec<f32>,
    bytes: Vec<u8>,
    dropped_frames: u64,
}

impl GuestRelay {
    pub fn new(guest: PcmFormat, device_rate: u32) -> Result<Self, AudioError> {
        let guest = guest.validate()?;
        let device = PcmFormat {
            sample_rate: device_rate,
            channels: guest.channels,
        }
        .validate()?;
        Ok(Self {
            device,
            resampler: LinearResampler::new(
                guest.sample_rate,
                device.sample_rate,
                usize::from(guest.channels),
            ),
            resampled: Vec::new(),
            bytes: Vec::new(),
            dropped_frames: 0,
        })
    }

    pub fn device_format(&self) -> PcmFormat {
        self.device
    }

    /// Matching rates allow bit-exact `S16_LE` passthrough.
    pub fn is_passthrough(&self) -> bool {
        self.resampler.is_identity()
    }

    /// Resample interleaved guest `f32` samples and encode them into device-rate `S16_LE` bytes.
    pub fn convert(&mut self, interleaved: &[f32]) -> Result<&[u8], AudioError> {
        let channels = usize::from(self.device.channels);
        if !interleaved.len().is_multiple_of(channels) {
            return Err(AudioError::PartialFrame {
                samples: interleaved.len(),
                channels: self.device.channels,
            });
        }
        self.resampled.clear();
        self.resampler.process(interleaved, &mut self.resampled);
        self.bytes.clear();
        self.bytes.extend(
            self.resampled
                .iter()
                .flat_map(|&s| f32_to_i16(s).to_le_bytes()),
        );
        Ok(&self.bytes)
    }

    /// Queue interleaved guest samples; returns the number of device frames queued. Frames that
    /// do not fit are dropped (a late consumer must not stall the guest) and counted.
    pub fn push(&mut self, producer: &Producer, interleaved: &[f32]) -> Result<usize, AudioError> {
        self.convert(interleaved)?;
        let frame_bytes = self.device.frame_bytes();
        let produced = self.bytes.len() / frame_bytes;
        let fits = (producer.free() / frame_bytes).min(produced);
        let written = producer.write(&self.bytes[..fits * frame_bytes]) / frame_bytes;
        self.dropped_frames += (produced - written) as u64;
        Ok(written)
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }
}

/// Block on ring space so that the guest's audio clock follows device playback.
pub fn export_s16le(
    input: &mut impl io::Read,
    producer: &Producer,
    relay: &mut GuestRelay,
    mut wait: impl FnMut(),
) -> io::Result<u64> {
    let frame_bytes = relay.device_format().frame_bytes();
    let chunk_bytes = producer.capacity() / frame_bytes * frame_bytes;
    if chunk_bytes == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ring cannot fit a PCM frame",
        ));
    }
    relay_s16le(input, relay, |bytes| {
        for chunk in bytes.chunks(chunk_bytes) {
            while !producer.write_all(chunk) {
                wait();
            }
        }
        Ok(())
    })
}

/// Both transports consume complete device-rate frames. A short read can end mid-sample.
fn relay_s16le(
    input: &mut impl io::Read,
    relay: &mut GuestRelay,
    mut write_frames: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<u64> {
    let frame_bytes = relay.device_format().frame_bytes();
    let passthrough = relay.is_passthrough();
    // One 1024-frame read spans about 21 ms at 48 kHz, below the 35 ms mixer watermark.
    let mut raw = vec![0u8; frame_bytes * 1024];
    let mut filled = 0usize;
    let mut samples = Vec::new();
    let mut exported = 0u64;
    loop {
        let n = match input.read(&mut raw[filled..]) {
            Ok(0) => return Ok(exported),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        filled += n;
        let whole = filled / frame_bytes * frame_bytes;
        if whole == 0 {
            continue;
        }
        let bytes = if passthrough {
            &raw[..whole]
        } else {
            samples.clear();
            samples.extend(
                raw[..whole]
                    .as_chunks::<SAMPLE_BYTES>()
                    .0
                    .iter()
                    .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0),
            );
            relay
                .convert(&samples)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{e:?}")))?
        };
        if !bytes.is_empty() {
            write_frames(bytes)?;
            exported += (bytes.len() / frame_bytes) as u64;
        }
        raw.copy_within(whole..filled, 0);
        filled -= whole;
    }
}

/// App-side reader feeding the AAudio callback.
pub struct DevicePump {
    format: PcmFormat,
    underrun_frames: u64,
}

impl DevicePump {
    pub fn new(format: PcmFormat) -> Result<Self, AudioError> {
        Ok(Self {
            format: format.validate()?,
            underrun_frames: 0,
        })
    }

    /// Fill `out` (interleaved little-endian i16) with whole frames; missing frames are silence.
    /// Returns the number of real frames delivered.
    pub fn fill(&mut self, consumer: &Consumer, out: &mut [u8]) -> usize {
        let frame_bytes = self.format.frame_bytes();
        let wanted = out.len() / frame_bytes;
        let ready = (consumer.available() / frame_bytes).min(wanted);
        let read = consumer.read(&mut out[..ready * frame_bytes]) / frame_bytes;
        out[read * frame_bytes..].fill(0);
        self.underrun_frames += (wanted - read) as u64;
        read
    }

    pub fn underrun_frames(&self) -> u64 {
        self.underrun_frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_ipc_ring::RingRegion;

    const STEREO_48K: PcmFormat = PcmFormat {
        sample_rate: 48_000,
        channels: 2,
    };

    #[test]
    fn formats_are_validated() {
        assert_eq!(
            GuestRelay::new(PcmFormat { sample_rate: 0, channels: 2 }, 48_000).err(),
            Some(AudioError::ZeroRate)
        );
        assert_eq!(
            GuestRelay::new(PcmFormat { sample_rate: 48_000, channels: 9 }, 48_000).err(),
            Some(AudioError::UnsupportedChannels(9))
        );
        assert_eq!(
            GuestRelay::new(STEREO_48K, 0).err(),
            Some(AudioError::ZeroRate)
        );
    }

    #[test]
    fn partial_frames_are_rejected() {
        let (p, _c) = RingRegion::anonymous(256).expect("ring").split();
        let mut relay = GuestRelay::new(STEREO_48K, 48_000).expect("relay");
        assert_eq!(
            relay.push(&p, &[0.0; 3]),
            Err(AudioError::PartialFrame { samples: 3, channels: 2 })
        );
    }

    #[test]
    fn identity_rate_relays_samples_bit_exact() {
        let (p, c) = RingRegion::anonymous(256).expect("ring").split();
        let mut relay = GuestRelay::new(STEREO_48K, 48_000).expect("relay");
        assert_eq!(relay.push(&p, &[1.0, -1.0, 0.0, 0.5]), Ok(2));
        let mut pump = DevicePump::new(STEREO_48K).expect("pump");
        let mut out = [0xAAu8; 12];
        assert_eq!(pump.fill(&c, &mut out), 2);
        let samples: Vec<i16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        assert_eq!(samples, vec![32767, -32768, 0, 16384, 0, 0]);
        assert_eq!(pump.underrun_frames(), 1);
    }

    #[test]
    fn overflow_drops_whole_frames_only() {
        let (p, c) = RingRegion::anonymous(16).expect("ring").split();
        let mut relay = GuestRelay::new(STEREO_48K, 48_000).expect("relay");
        assert_eq!(relay.push(&p, &[0.25; 12]), Ok(4));
        assert_eq!(relay.dropped_frames(), 2);
        assert_eq!(c.available() % STEREO_48K.frame_bytes(), 0);
    }

    #[test]
    fn upsampling_produces_more_device_frames() {
        let (p, _c) = RingRegion::anonymous(1024).expect("ring").split();
        let mut relay = GuestRelay::new(
            PcmFormat { sample_rate: 24_000, channels: 1 },
            48_000,
        )
        .expect("relay");
        let queued = relay.push(&p, &[0.0; 100]).expect("push");
        assert!((195..=200).contains(&queued), "queued {queued}");
    }

    #[test]
    fn exporter_relays_s16_pipe_into_ring() {
        let region = lunet_ipc_ring::RingRegion::anonymous(1 << 12).expect("ring");
        let (producer, consumer) = region.split();
        let format = PcmFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let mut relay = GuestRelay::new(format, 48_000).expect("relay");
        let pcm: Vec<u8> = [1000i16, -1000, 2000, -2000, 3000]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let exported = export_s16le(&mut pcm.as_slice(), &producer, &mut relay, || {
            panic!("ring has room")
        })
        .expect("export");
        // Two whole frames; the trailing half frame is not a frame.
        assert_eq!(exported, 2);
        assert_eq!(consumer.available(), 2 * format.frame_bytes());
        let mut out = vec![0u8; 2 * format.frame_bytes()];
        assert_eq!(consumer.read(&mut out), out.len());
        let got: Vec<i16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        assert_eq!(got, vec![1000, -1000, 2000, -2000]);
    }

    #[test]
    fn resampled_export_waits_for_all_frames_across_ring_wraps() {
        let (producer, consumer) = RingRegion::anonymous(4).unwrap().split();
        let format = PcmFormat {
            sample_rate: 24_000,
            channels: 1,
        };
        let mut relay = GuestRelay::new(format, 48_000).unwrap();
        let pcm: Vec<_> = [0i16, 1000, 2000, 3000]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let mut received = Vec::new();
        let mut drain = || {
            let mut block = [0; 4];
            assert!(consumer.read_exact(&mut block));
            received.extend(
                block
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&b| i16::from_le_bytes(b)),
            );
        };
        let frames = export_s16le(&mut pcm.as_slice(), &producer, &mut relay, &mut drain).unwrap();
        drain();
        assert_eq!(frames, 8);
        assert_eq!(relay.dropped_frames(), 0);
        assert_eq!(received, [0, 500, 1000, 1500, 2000, 2500, 3000, 3000]);
    }

    #[test]
    fn ring_smaller_than_one_frame_cannot_become_writable() {
        let (producer, _) = RingRegion::anonymous(2).unwrap().split();
        let mut relay = GuestRelay::new(STEREO_48K, 48_000).unwrap();
        let error = export_s16le(&mut &[0u8; 4][..], &producer, &mut relay, || {
            panic!("waiting cannot create space for a stereo frame")
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn passthrough_detection_and_bit_exact_extremes() {
        let same = GuestRelay::new(STEREO_48K, 48_000).expect("same");
        assert!(same.is_passthrough());
        let diff = GuestRelay::new(
            PcmFormat {
                sample_rate: 44_100,
                channels: 2,
            },
            48_000,
        )
        .expect("diff");
        assert!(!diff.is_passthrough());

        let (producer, consumer) = RingRegion::anonymous(1 << 10).expect("ring").split();
        let mut relay = same;
        let expected = [i16::MIN, i16::MAX, -1, 1, 0, -12345];
        let raw: Vec<u8> = expected.iter().flat_map(|s| s.to_le_bytes()).collect();
        let exported = export_s16le(&mut raw.as_slice(), &producer, &mut relay, || {
            panic!("full")
        })
        .expect("export");
        assert_eq!(exported, 3);
        let mut out = vec![0u8; raw.len()];
        assert_eq!(consumer.read(&mut out), raw.len());
        assert_eq!(out, raw);
    }
}
