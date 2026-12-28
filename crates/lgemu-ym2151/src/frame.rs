//! Frame-synchronous YM2151 rendering. Before each register write, advance
//! the chip to the sample reached by the sound CPU. Both output formats
//! use the same cycle conversion and save the same two independent cursors.

use crate::Ym2151;

/// Mono samples at the chip's carrier scale.
pub type Ym2151FrameRenderer = FrameRenderer<f32>;
/// Signed 16-bit samples from the left and right YM3012 outputs.
pub type Ym2151StereoFrameRenderer = FrameRenderer<[i16; 2]>;

pub trait FrameSample: Default + Copy {
    fn render(chip: &mut Ym2151, output: &mut [Self]);
}

impl FrameSample for f32 {
    fn render(chip: &mut Ym2151, output: &mut [Self]) {
        chip.write_samples(output);
    }
}

impl FrameSample for [i16; 2] {
    fn render(chip: &mut Ym2151, output: &mut [Self]) {
        chip.write_stereo_i16(output);
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(bound(deserialize = "T: serde::Deserialize<'de>"))]
pub struct FrameRenderer<T> {
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, T, 192000>")]
    samples: Vec<T>,
    rendered: usize,
    position: usize,
}

impl<T: FrameSample> FrameRenderer<T> {
    /// Starts a frame of `sample_count` output samples at its first sample.
    pub fn begin(&mut self, sample_count: usize) {
        self.samples.clear();
        self.samples.resize(sample_count, T::default());
        self.rendered = 0;
        self.position = 0;
    }

    /// Moves the write position to the CPU's place in the frame: `elapsed`
    /// of `frame_length` CPU cycles, clamped to the frame's last sample.
    pub fn set_cpu_time(&mut self, elapsed: u64, frame_length: u64) {
        let count = self.samples.len() as u64;
        let frame_length = frame_length.max(1);
        // Keep the per-instruction path in u64. Widen before multiplying
        // only when the cycle count would overflow.
        let position = match elapsed.checked_mul(count) {
            Some(product) => u128::from(product / frame_length),
            None => u128::from(elapsed) * u128::from(count) / u128::from(frame_length),
        };
        self.position = position.min(u128::from(count)) as usize;
    }

    /// Renders `chip` up to the write position, then writes the register.
    pub fn write(&mut self, chip: &mut Ym2151, register: u8, value: u8) {
        self.render_to(chip, self.position);
        chip.write(register, value);
    }

    /// Renders the rest of the frame and returns its samples.
    pub fn finish(&mut self, chip: &mut Ym2151) -> &[T] {
        self.render_to(chip, self.samples.len());
        &self.samples
    }

    fn render_to(&mut self, chip: &mut Ym2151, position: usize) {
        let end = position.min(self.samples.len());
        if end > self.rendered {
            T::render(chip, &mut self.samples[self.rendered..end]);
            self.rendered = end;
        }
    }

    // finish() advances rendered to the end without moving the CPU position.
    fn valid_cursors(&self, sample_count: usize) -> bool {
        self.samples.len() == sample_count
            && self.rendered <= sample_count
            && self.position <= sample_count
    }
}

impl Ym2151FrameRenderer {
    /// Validate a saved mono frame before resuming playback.
    pub fn validate_state(&self, sample_count: usize) -> Result<(), String> {
        if !self.valid_cursors(sample_count) || self.samples.iter().any(|v| !v.is_finite()) {
            return Err("YM2151 frame state has invalid sample count, cursor or PCM".into());
        }
        Ok(())
    }
}

impl Ym2151StereoFrameRenderer {
    /// Inspect the stereo frame without advancing the chip.
    pub fn samples(&self) -> &[[i16; 2]] {
        &self.samples
    }

    /// Validate a saved stereo frame before resuming playback.
    pub fn validate_state(&self, sample_count: usize) -> Result<(), String> {
        if !self.valid_cursors(sample_count) {
            return Err("YM2151 frame state has invalid sample count or cursor".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Channel 0 M1 alone at 0 dB, fastest attack, not yet keyed on.
    fn carrier() -> Ym2151 {
        let mut chip = Ym2151::with_clock(44_100, 3_579_545);
        chip.write(0x20, 0xC7);
        chip.write(0x28, 0x4A);
        chip.write(0x40, 0x01);
        chip.write(0x80, 0x1F);
        chip
    }

    #[test]
    fn a_write_changes_only_the_samples_after_the_cpu_position() {
        let mut chip = carrier();
        let mut frame = Ym2151FrameRenderer::default();
        frame.begin(735);
        // 29_830 of 59_659 CPU cycles: sample 29_830 * 735 / 59_659 = 367.
        frame.set_cpu_time(29_830, 59_659);
        frame.write(&mut chip, 0x08, 0x08);
        let samples = frame.finish(&mut chip);
        assert_eq!(samples.len(), 735);
        assert!(samples[..367].iter().all(|sample| *sample == 0.0));
        assert!(samples[367..].iter().any(|sample| *sample != 0.0));

        // Identical to rendering 367 samples, keying on, then the rest.
        let mut reference = carrier();
        let mut expected = vec![0.0; 735];
        reference.write_samples(&mut expected[..367]);
        reference.write(0x08, 0x08);
        reference.write_samples(&mut expected[367..]);
        assert_eq!(samples, &expected[..]);
    }

    #[test]
    fn cpu_time_past_the_frame_clamps_to_its_end_and_frames_restart() {
        let mut chip = carrier();
        let mut frame = Ym2151FrameRenderer::default();
        frame.begin(10);
        frame.set_cpu_time(5_000, 1_000);
        frame.write(&mut chip, 0x08, 0x08);
        assert!(frame.finish(&mut chip).iter().all(|sample| *sample == 0.0));

        frame.begin(10);
        assert_eq!(frame.finish(&mut chip).len(), 10);
        assert!(frame.samples.iter().any(|sample| *sample != 0.0));
        frame.begin(0);
        frame.set_cpu_time(3, 0);
        assert!(frame.finish(&mut chip).is_empty());
    }

    #[test]
    fn stereo_register_write_lands_at_the_same_cpu_sample_after_cycle_overflow() {
        let mut chip = carrier();
        let mut frame = Ym2151StereoFrameRenderer::default();
        frame.begin(735);
        frame.set_cpu_time(u64::MAX / 2, u64::MAX);
        frame.write(&mut chip, 0x08, 0x08);

        let mut reference = carrier();
        let mut expected = [[0; 2]; 735];
        reference.write_stereo_i16(&mut expected[..367]);
        reference.write(0x08, 0x08);
        reference.write_stereo_i16(&mut expected[367..]);
        assert_eq!(frame.finish(&mut chip), expected);
        assert!(
            frame.samples()[367..]
                .iter()
                .any(|&sample| sample != [0; 2])
        );
        frame.validate_state(735).unwrap();
    }

    #[test]
    fn system16_stereo_state_keeps_the_pcm_and_cursor_layout() {
        use langameos_codec::serde_bridge::{decode_exact_bounded, encode_bounded};

        // System 16 stores the stereo sample vector, rendered count and CPU
        // position in this order. The last sample has yet to be rendered.
        let saved = [
            2_u64.to_le_bytes(),
            [123, 0, 56, 254, 0, 0, 0, 0], // [123, -456], [0, 0]
            1_u64.to_le_bytes(),
            2_u64.to_le_bytes(),
        ]
        .concat();
        let mut frame: Ym2151StereoFrameRenderer =
            decode_exact_bounded::<128, _>(&saved, 128).unwrap();
        frame.validate_state(2).unwrap();
        assert_eq!(frame.samples(), &[[123, -456], [0, 0]]);
        assert_eq!((frame.rendered, frame.position), (1, 2));
        assert_eq!(encode_bounded::<128, _>(&frame, 128).unwrap(), saved);
        assert_eq!(frame.finish(&mut carrier())[0], [123, -456]);
        assert!(frame.validate_state(1).is_err());
        frame.position = 3;
        assert!(frame.validate_state(2).is_err());
        frame.position = 0;
        frame.rendered = 3;
        assert!(frame.validate_state(2).is_err());
    }

    #[test]
    fn partial_frame_restore_preserves_pending_pcm_and_write_cursors() {
        let mut chip = Ym2151::with_clock(44_100, 4_000_000);
        let mut original = Ym2151FrameRenderer::default();
        original.begin(735);
        original.set_cpu_time(32, 100);
        original.write(&mut chip, 0x28, 0x4a);
        let mut restored: Ym2151FrameRenderer =
            serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
        restored.validate_state(735).unwrap();
        let mut other_chip = chip.clone();
        original.set_cpu_time(77, 100);
        restored.set_cpu_time(77, 100);
        original.write(&mut chip, 0x08, 0x08);
        restored.write(&mut other_chip, 0x08, 0x08);
        assert_eq!(original.finish(&mut chip), restored.finish(&mut other_chip));
        restored.validate_state(735).unwrap();
        restored.position = 736;
        assert!(restored.validate_state(735).is_err());
        restored.position = 0;
        restored.samples[0] = f32::NAN;
        assert!(restored.validate_state(735).is_err());
    }
}
