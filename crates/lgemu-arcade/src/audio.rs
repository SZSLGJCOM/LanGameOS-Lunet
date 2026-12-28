//! Deterministic, guest-programmable audio for the LanGame Arcade M68K v1 board.

use serde::{Deserialize, Serialize};

pub const AUDIO_SAMPLE_RATE: u32 = 44_100;
pub const AUDIO_CHANNELS: usize = 2;
pub const AUDIO_FRAMES_PER_VIDEO_FRAME: usize = AUDIO_SAMPLE_RATE as usize / 60;
pub const AUDIO_VOICE_COUNT: usize = 2;
pub const AUDIO_VOICE_REGISTER_BYTES: usize = 8;
pub const AUDIO_REGISTER_BYTES: usize = AUDIO_VOICE_COUNT * AUDIO_VOICE_REGISTER_BYTES;

const FREQUENCY_REGISTER: usize = 0;
const CONTROL_REGISTER: usize = 1;
const PAN_REGISTER: usize = 2;
const CONTROL_ENABLED: u16 = 1 << 8;

/// Two square-wave voices driven by the board's MMIO register window.
///
/// Frequency is a 16-bit phase increment. `CONTROL` bit 8 enables a voice and
/// bits 0..=7 select its volume. `PAN` uses low/high bytes for left/right gain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArcadeAudioDevice {
    registers: [u16; AUDIO_REGISTER_BYTES / 2],
    phases: [u32; AUDIO_VOICE_COUNT],
}

impl ArcadeAudioDevice {
    pub fn new() -> Self {
        Self {
            registers: [0; AUDIO_REGISTER_BYTES / 2],
            phases: [0; AUDIO_VOICE_COUNT],
        }
    }

    pub fn read8(&self, offset: usize) -> u8 {
        let register = offset / 2;
        let shift = (offset & 1) * 8;
        ((self.registers[register] >> shift) & 0xff) as u8
    }

    pub fn write8(&mut self, offset: usize, value: u8) {
        let register = offset / 2;
        let shift = (offset & 1) * 8;
        let mask = !(0xff_u16 << shift);
        self.registers[register] = (self.registers[register] & mask) | (u16::from(value) << shift);
    }

    pub fn read16(&self, offset: usize) -> u16 {
        self.registers[offset / 2]
    }

    pub fn write16(&mut self, offset: usize, value: u16) {
        self.registers[offset / 2] = value;
    }

    pub fn render_interleaved(&mut self, output: &mut Vec<f32>, frames: usize) {
        output.clear();
        output.reserve(frames.saturating_mul(AUDIO_CHANNELS));
        for _ in 0..frames {
            let mut left = 0_i32;
            let mut right = 0_i32;
            for voice in 0..AUDIO_VOICE_COUNT {
                let base = voice * (AUDIO_VOICE_REGISTER_BYTES / 2);
                let frequency = self.registers[base + FREQUENCY_REGISTER];
                let control = self.registers[base + CONTROL_REGISTER];
                let pan = self.registers[base + PAN_REGISTER];
                self.phases[voice] = self.phases[voice].wrapping_add(u32::from(frequency) << 16);
                if control & CONTROL_ENABLED == 0 {
                    continue;
                }
                let volume = i32::from(control & 0xff);
                let waveform = if self.phases[voice] & 0x8000_0000 == 0 {
                    volume
                } else {
                    -volume
                };
                left += waveform * i32::from((pan & 0xff) as u8);
                right += waveform * i32::from((pan >> 8) as u8);
            }
            output.push(normalize_mix(left));
            output.push(normalize_mix(right));
        }
    }
}

impl Default for ArcadeAudioDevice {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_mix(value: i32) -> f32 {
    const MAX_MIX: i32 = AUDIO_VOICE_COUNT as i32 * 255 * 255;
    let bounded = value.clamp(-MAX_MIX, MAX_MIX);
    bounded as f32 / MAX_MIX as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_voice_produces_bounded_stereo_samples() {
        let mut device = ArcadeAudioDevice::new();
        device.write16(0, 0x0100);
        device.write16(2, CONTROL_ENABLED | 0x80);
        device.write16(4, 0xffff);
        let mut output = Vec::new();
        device.render_interleaved(&mut output, 32);
        assert_eq!(output.len(), 64);
        assert!(output.iter().any(|sample| *sample != 0.0));
        assert!(output.iter().all(|sample| (-1.0..=1.0).contains(sample)));
    }

    #[test]
    fn byte_register_access_preserves_the_other_byte() {
        let mut device = ArcadeAudioDevice::new();
        device.write16(0, 0x1234);
        device.write8(1, 0xab);
        assert_eq!(device.read16(0), 0xab34);
        assert_eq!(device.read8(0), 0x34);
    }
}
