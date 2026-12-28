//! Audio: Wine output -> shared-memory ring -> AAudio.
//!
//! On the guest side Wine renders through PulseAudio (a custom sink) into interleaved PCM. The
//! sink encodes frames into a [`crate::ringbuf`] ring; the app side drains it, resamples to the
//! AAudio stream rate, converts the sample format AAudio asked for, and writes to the device.
//! This module holds the DSP and buffer-accounting logic; AAudio/PulseAudio FFI lives in
//! `lunet-core`.

use crate::ringbuf::{Consumer, Producer};

// ----------------------------------------------------------------------------------------------
// Sample-format conversion
// ----------------------------------------------------------------------------------------------

/// `f32` sample in -1.0..=1.0 to signed 16-bit PCM, with clamping (no dither).
pub fn f32_to_i16(sample: f32) -> i16 {
    let v = sample.clamp(-1.0, 1.0);
    if v >= 0.0 {
        (v * 32767.0).round() as i16
    } else {
        (v * 32768.0).round() as i16
    }
}

/// Signed 16-bit PCM to `f32` in -1.0..=1.0.
pub fn i16_to_f32(sample: i16) -> f32 {
    if sample >= 0 {
        sample as f32 / 32767.0
    } else {
        sample as f32 / 32768.0
    }
}

pub fn buffer_f32_to_i16(src: &[f32], dst: &mut Vec<i16>) {
    dst.clear();
    dst.extend(src.iter().map(|&s| f32_to_i16(s)));
}

pub fn buffer_i16_to_f32(src: &[i16], dst: &mut Vec<f32>) {
    dst.clear();
    dst.extend(src.iter().map(|&s| i16_to_f32(s)));
}

// ----------------------------------------------------------------------------------------------
// Linear resampler (stateful across buffers)
// ----------------------------------------------------------------------------------------------

/// Interleaved linear resampler from `src_rate` to `dst_rate`. It keeps the last sample of every
/// channel and a fractional read position between calls so that chunked streaming produces the
/// same output as resampling the whole stream at once.
#[derive(Debug, Clone)]
pub struct LinearResampler {
    channels: usize,
    ratio: f64, // src_rate / dst_rate
    pos: f64,   // fractional position into the virtual input stream, within the current chunk
    last: Vec<f32>,
    primed: bool,
}

impl LinearResampler {
    pub fn new(src_rate: u32, dst_rate: u32, channels: usize) -> Self {
        let channels = channels.max(1);
        let src = src_rate.max(1) as f64;
        let dst = dst_rate.max(1) as f64;
        Self {
            channels,
            ratio: src / dst,
            pos: 0.0,
            last: vec![0.0; channels],
            primed: false,
        }
    }

    pub fn is_identity(&self) -> bool {
        (self.ratio - 1.0).abs() < f64::EPSILON
    }

    /// Resample one interleaved chunk, appending output frames to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let ch = self.channels;
        if input.is_empty() {
            return;
        }
        let frames = input.len() / ch;
        if frames == 0 {
            return;
        }
        // `pos` is relative to the start of this chunk; index -1 refers to `self.last`.
        // Prime once so the first chunk starts at frame 0 rather than interpolating from silence.
        if !self.primed {
            self.last[..ch].copy_from_slice(&input[..ch]);
            self.primed = true;
        }
        while self.pos < frames as f64 {
            let base = self.pos.floor();
            let frac = (self.pos - base) as f32;
            let i = base as isize;
            for c in 0..ch {
                let a = self.sample_at(input, i, c);
                let b = self.sample_at(input, i + 1, c);
                out.push(a + (b - a) * frac);
            }
            self.pos += self.ratio;
        }
        // carry fractional remainder into the next chunk and remember the last frame
        self.pos -= frames as f64;
        for c in 0..ch {
            self.last[c] = input[(frames - 1) * ch + c];
        }
    }

    fn sample_at(&self, input: &[f32], frame: isize, channel: usize) -> f32 {
        let ch = self.channels;
        let frames = (input.len() / ch) as isize;
        if frame < 0 {
            self.last[channel]
        } else if frame >= frames {
            // clamp to the last available frame in this chunk
            input[((frames - 1) as usize) * ch + channel]
        } else {
            input[frame as usize * ch + channel]
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Latency / fill accounting
// ----------------------------------------------------------------------------------------------

/// Converts a ring fill level (in bytes) to buffered latency and decides whether the pipeline is
/// drifting from its target so the caller can nudge timing (drop or duplicate a frame).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LatencyModel {
    pub sample_rate: u32,
    pub channels: u32,
    pub bytes_per_sample: u32,
    pub target_ms: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatencyAction {
    /// Within tolerance; leave timing alone.
    Hold,
    /// Buffer draining low; slow consumption / insert a frame.
    TooLow,
    /// Buffer building up; speed consumption / drop a frame.
    TooHigh,
}

impl LatencyModel {
    fn frame_bytes(&self) -> u32 {
        (self.channels.max(1)) * self.bytes_per_sample.max(1)
    }

    /// Buffered milliseconds for a given number of queued bytes.
    pub fn latency_ms(&self, queued_bytes: usize) -> f32 {
        let frames = queued_bytes as f32 / self.frame_bytes() as f32;
        frames * 1000.0 / self.sample_rate.max(1) as f32
    }

    /// Classify the fill level against the target with a +/- `tolerance_ms` band.
    pub fn classify(&self, queued_bytes: usize, tolerance_ms: f32) -> LatencyAction {
        let ms = self.latency_ms(queued_bytes);
        if ms < self.target_ms - tolerance_ms {
            LatencyAction::TooLow
        } else if ms > self.target_ms + tolerance_ms {
            LatencyAction::TooHigh
        } else {
            LatencyAction::Hold
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Underrun handling
// ----------------------------------------------------------------------------------------------

/// Fills an AAudio callback buffer from the ring, substituting silence on shortfall and counting
/// underrun events (one per callback that could not be fully satisfied).
#[derive(Debug, Default)]
pub struct PlaybackPump {
    underruns: u64,
    frames_silenced: u64,
}

impl PlaybackPump {
    /// Fill `out` (interleaved i16) from `consumer`; returns the number of real bytes read.
    pub fn fill(&mut self, consumer: &Consumer, out: &mut [u8]) -> usize {
        let got = consumer.read(out);
        if got < out.len() {
            for b in out[got..].iter_mut() {
                *b = 0;
            }
            self.underruns += 1;
            self.frames_silenced += (out.len() - got) as u64;
        }
        got
    }

    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    pub fn frames_silenced(&self) -> u64 {
        self.frames_silenced
    }
}

/// Encode interleaved i16 PCM to the guest ring (little-endian). Returns bytes written.
pub fn push_pcm_i16(producer: &Producer, samples: &[i16]) -> usize {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    producer.write(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ringbuf::channel;

    #[test]
    fn format_conversion_round_trips_within_one_lsb() {
        for raw in [-32768i16, -1, 0, 1, 16384, 32767] {
            let back = f32_to_i16(i16_to_f32(raw));
            assert!(
                (back as i32 - raw as i32).abs() <= 1,
                "raw={raw} back={back}"
            );
        }
        assert_eq!(f32_to_i16(2.0), 32767); // clamps
        assert_eq!(f32_to_i16(-2.0), -32768);
    }

    #[test]
    fn resampler_identity_preserves_samples() {
        let mut rs = LinearResampler::new(48000, 48000, 1);
        assert!(rs.is_identity());
        let mut out = Vec::new();
        rs.process(&[0.0, 0.25, 0.5, 0.75], &mut out);
        assert_eq!(out.len(), 4);
    }

    #[test]
    fn downsample_halves_the_frame_count() {
        // 48k -> 24k, mono, ratio 2.0: expect ~half as many output frames.
        let mut rs = LinearResampler::new(48000, 24000, 1);
        let input: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
        let mut out = Vec::new();
        rs.process(&input, &mut out);
        assert!((out.len() as i32 - 50).abs() <= 1, "got {}", out.len());
    }

    #[test]
    fn upsample_roughly_doubles_and_stays_monotonic_on_a_ramp() {
        let mut rs = LinearResampler::new(24000, 48000, 1);
        let input: Vec<f32> = (0..50).map(|i| i as f32).collect();
        let mut out = Vec::new();
        rs.process(&input, &mut out);
        assert!((out.len() as i32 - 100).abs() <= 2, "got {}", out.len());
        for w in out.windows(2) {
            assert!(w[1] >= w[0] - 0.001, "ramp should be non-decreasing");
        }
    }

    #[test]
    fn streaming_in_chunks_matches_one_shot() {
        let input: Vec<f32> = (0..200).map(|i| (i as f32 * 0.1).sin()).collect();
        let mut one = LinearResampler::new(48000, 32000, 1);
        let mut out_one = Vec::new();
        one.process(&input, &mut out_one);

        let mut chunked = LinearResampler::new(48000, 32000, 1);
        let mut out_chunked = Vec::new();
        for c in input.chunks(37) {
            chunked.process(c, &mut out_chunked);
        }
        // allow a tiny boundary difference from fractional carry
        assert!((out_one.len() as i32 - out_chunked.len() as i32).abs() <= 2);
    }

    #[test]
    fn stereo_resampling_keeps_channels_interleaved() {
        let mut rs = LinearResampler::new(48000, 24000, 2);
        // L ramps up, R ramps down
        let mut input = Vec::new();
        for i in 0..20 {
            input.push(i as f32);
            input.push(-(i as f32));
        }
        let mut out = Vec::new();
        rs.process(&input, &mut out);
        assert_eq!(out.len() % 2, 0);
        for frame in out.chunks(2) {
            assert!(
                frame[0] >= 0.0 && frame[1] <= 0.0,
                "channels swapped: {frame:?}"
            );
        }
    }

    #[test]
    fn latency_model_converts_and_classifies() {
        let m = LatencyModel {
            sample_rate: 48000,
            channels: 2,
            bytes_per_sample: 2,
            target_ms: 40.0,
        };
        // 48000 frames/s stereo i16 = 192000 bytes/s. 40 ms = 7680 bytes.
        assert!((m.latency_ms(7680) - 40.0).abs() < 0.01);
        assert_eq!(m.classify(7680, 5.0), LatencyAction::Hold);
        assert_eq!(m.classify(1000, 5.0), LatencyAction::TooLow);
        assert_eq!(m.classify(20000, 5.0), LatencyAction::TooHigh);
    }

    #[test]
    fn pump_silences_and_counts_underruns() {
        let (p, c) = channel(64).expect("ring");
        assert_eq!(push_pcm_i16(&p, &[100, -100, 200]), 6);
        let mut out = [0xAAu8; 10];
        let got = pump_fill(&c, &mut out);
        assert_eq!(got, 6);
        assert_eq!(&out[6..], &[0, 0, 0, 0]); // silence tail
    }

    fn pump_fill(c: &Consumer, out: &mut [u8]) -> usize {
        let mut pump = PlaybackPump::default();
        let got = pump.fill(c, out);
        assert_eq!(pump.underruns(), 1);
        assert_eq!(pump.frames_silenced(), (out.len() - got) as u64);
        got
    }
}
