//! Research-only CPS-3 stereo synthesis.
//!
//! Independently written from behavior review of the fixed local BSD-3-Clause
//! files `cps3_a.h` / `cps3_a.cpp` (copyright Philip Bennett). This module does
//! not copy that mixer implementation or its types. It only reproduces the
//! observed voice-register roles, key gating, and signed 8-bit sample fetch so
//! a no-CD research session can publish stereo PCM without claiming product
//! audio qualification.

use crate::sound::{CPS3_SOUND_VOICE_COUNT, Cps3SoundState, Cps3SoundVoiceState};

/// External custom-sound clock used by the research mixer (`42_954_545 / 3`).
pub const CPS3_RESEARCH_AUDIO_OUTPUT_CLOCK_HZ: u32 = 42_954_545 / 3;
/// Output sample divisor reviewed for the custom sound device.
pub const CPS3_RESEARCH_AUDIO_CLOCK_DIVISOR: u32 = 384;
/// Integer research output rate (`clock / 384`).
pub const CPS3_RESEARCH_AUDIO_SAMPLE_RATE: u32 =
    CPS3_RESEARCH_AUDIO_OUTPUT_CLOCK_HZ / CPS3_RESEARCH_AUDIO_CLOCK_DIVISOR;
/// MAME `capcom/cps3.cpp` screen: `set_raw(XTAL(42'954'545) / 5, 546, 0, 384, 264, 0, 224)`.
/// One frame is `546 * 264` ticks of the 8_590_909 Hz pixel clock, so the frame rate is
/// exactly `CPS3_REFERENCE_FRAME_RATE_NUMERATOR / CPS3_REFERENCE_FRAME_RATE_DENOMINATOR` Hz.
pub const CPS3_REFERENCE_FRAME_RATE_NUMERATOR: u32 = 42_954_545 / 5;
/// Pixel-clock ticks in one CPS-3 frame (`546 * 264`).
pub const CPS3_REFERENCE_FRAME_RATE_DENOMINATOR: u32 = crate::CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME;
/// Largest stereo frame count one video frame publishes:
/// `ceil(37_286 * 144_144 / 8_590_909)`. Frames carry the fractional remainder,
/// so publication alternates between this value and one less.
pub const CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME: usize =
    ((CPS3_RESEARCH_AUDIO_SAMPLE_RATE as u64 * CPS3_REFERENCE_FRAME_RATE_DENOMINATOR as u64)
        .div_ceil(CPS3_REFERENCE_FRAME_RATE_NUMERATOR as u64)) as usize;
/// Guest address bias removed before indexing the flat graphics-source window.
pub const CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS: u32 = 0x0040_0000;

/// Rational PCM clock at the MAME frame rate (8_590_909 / 144_144 Hz).
///
/// `remainder` is the numerator carried between frames, in units of
/// `1 / CPS3_REFERENCE_FRAME_RATE_NUMERATOR` sample; it never exceeds that numerator.
#[derive(
    Clone, Copy, Debug, Default, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3AudioFrameClock {
    remainder: u32,
}

impl Cps3AudioFrameClock {
    pub(crate) fn validate_state(&self) -> Result<(), crate::Cps3StateError> {
        crate::state::require(
            self.remainder < CPS3_REFERENCE_FRAME_RATE_NUMERATOR,
            "PCM frame clock remainder",
        )
    }
    pub(crate) fn next_frames(&mut self) -> usize {
        let numerator = u64::from(CPS3_REFERENCE_FRAME_RATE_NUMERATOR);
        let ticks = u64::from(self.remainder)
            + u64::from(CPS3_RESEARCH_AUDIO_SAMPLE_RATE)
                * u64::from(CPS3_REFERENCE_FRAME_RATE_DENOMINATOR);
        // The remainder is below `numerator` (8_590_909), which fits in u32.
        self.remainder = (ticks % numerator) as u32;
        (ticks / numerator) as usize
    }
}

#[cfg(test)]
mod frame_clock_tests;

/// One research voice's mutable playback cursor.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    PartialEq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3ResearchAudioVoiceCursor {
    pub position: u32,
    pub fraction: u32,
}

/// Owns sixteen research playback cursors. Register/key state stays on [`crate::Cps3Sound`].
#[derive(
    Clone, Debug, Default, Eq, PartialEq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3ResearchAudioMixer {
    cursors: [Cps3ResearchAudioVoiceCursor; CPS3_SOUND_VOICE_COUNT],
    last_key: u16,
}

impl Cps3ResearchAudioMixer {
    pub(crate) fn validate_state(&self) -> Result<(), crate::Cps3StateError> {
        // A sample first consumes the previous carry, then adds a 16-bit pitch increment.
        crate::state::require(
            self.cursors.iter().all(|cursor| cursor.fraction <= 0x10ffe),
            "PCM cursor fraction",
        )
    }
    pub const fn new() -> Self {
        Self {
            cursors: [Cps3ResearchAudioVoiceCursor {
                position: 0,
                fraction: 0,
            }; CPS3_SOUND_VOICE_COUNT],
            last_key: 0,
        }
    }

    /// Resets a voice cursor when the live key bit rises (off to on).
    pub fn note_key_rising_edge(&mut self, previous_key: u16, next_key: u16) {
        let rising = next_key & !previous_key;
        for index in 0..CPS3_SOUND_VOICE_COUNT {
            if rising & (1 << index) != 0 {
                self.cursors[index] = Cps3ResearchAudioVoiceCursor::default();
            }
        }
    }

    /// Synches cursors from the register-visible sound checkpoint after construction/reset.
    pub fn sync_cursors_from_sound_state(&mut self, state: Cps3SoundState) {
        for index in 0..CPS3_SOUND_VOICE_COUNT {
            if let Some(voice) = state.voice(index) {
                self.cursors[index] = Cps3ResearchAudioVoiceCursor {
                    position: voice.position(),
                    fraction: voice.fraction(),
                };
            }
        }
    }

    /// The playback cursors after the last render, for storing back into the device.
    pub fn voice_cursors(&self) -> [(u32, u32); CPS3_SOUND_VOICE_COUNT] {
        self.cursors
            .map(|cursor| (cursor.position, cursor.fraction))
    }

    /// Renders interleaved little-endian stereo PCM into `output` (`L,R` pairs).
    ///
    /// Playback starts from the device's per-voice cursors (`sound`), which the key-on write
    /// resets at write time as MAME's `cps3_sound_device::sound_w` does; the caller stores
    /// [`Self::voice_cursors`] back into the device afterwards. Starting from the mixer's own
    /// copy instead would miss a key off/on retrigger inside one host frame and resume the
    /// previous note's position against the new sample's addresses.
    ///
    /// `read_sample` receives a flat graphics-source byte offset after the
    /// `0x0040_0000` bias removal. Missing samples contribute silence for that
    /// voice only; the mixer never fabricates media.
    pub fn render_stereo_i16(
        &mut self,
        sound: Cps3SoundState,
        sample_frames: usize,
        read_sample: &mut dyn FnMut(u32) -> Option<i8>,
        output: &mut [i16],
    ) -> Result<(), Cps3ResearchAudioError> {
        let required = sample_frames
            .checked_mul(2)
            .ok_or(Cps3ResearchAudioError::OutputLengthOverflow)?;
        if output.len() < required {
            return Err(Cps3ResearchAudioError::OutputBufferTooSmall {
                required,
                actual: output.len(),
            });
        }
        // Oracle: MAME cps3_sound_device::sound_stream_update adds every keyed voice's
        // `sample * vol` into the stream (`add_int(.., 32768 << 8)`) and only the final output is
        // clipped. Accumulate unclamped in i32 (16 voices * 128 * 32768 fits), then scale and clamp
        // once, so the result is independent of voice order.
        let mut accumulator = vec![0_i32; required];

        let key = sound.key();
        self.sync_cursors_from_sound_state(sound);
        self.last_key = key;
        for voice_index in 0..CPS3_SOUND_VOICE_COUNT {
            if key & (1 << voice_index) == 0 {
                continue;
            }
            let Some(voice) = sound.voice(voice_index) else {
                continue;
            };
            self.render_voice(
                voice_index,
                voice,
                sample_frames,
                read_sample,
                &mut accumulator,
            );
        }
        for (out, sum) in output[..required].iter_mut().zip(&accumulator) {
            *out = mix_to_i16(*sum);
        }
        Ok(())
    }

    fn render_voice(
        &mut self,
        voice_index: usize,
        voice: Cps3SoundVoiceState,
        sample_frames: usize,
        read_sample: &mut dyn FnMut(u32) -> Option<i8>,
        accumulator: &mut [i32],
    ) {
        let regs = voice.registers();
        let start = swap_u32_halves(regs[1]).wrapping_sub(CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS);
        let end = swap_u32_halves(regs[5]).wrapping_sub(CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS);
        let loop_point = ((regs[3] & 0xffff) | (regs[4] << 16))
            .wrapping_sub(CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS);
        let loop_enable = regs[2] & 1 != 0;
        let step = (regs[3] >> 16) & 0xffff;
        let vol_l = regs[7] as i16;
        let vol_r = ((regs[7] >> 16) & 0xffff) as i16;

        let cursor = &mut self.cursors[voice_index];
        let mut pos = cursor.position;
        let mut frac = cursor.fraction;

        for frame in 0..sample_frames {
            pos = pos.wrapping_add(frac >> 12);
            frac &= 0x0fff;

            let absolute = start.wrapping_add(pos);
            if absolute >= end {
                if loop_enable {
                    pos = pos.wrapping_add(loop_point).wrapping_sub(end);
                } else {
                    break;
                }
            }

            let fetch = start.wrapping_add(pos) ^ 0x3;
            let sample = i32::from(read_sample(fetch).unwrap_or(0));
            frac = frac.wrapping_add(step);

            let out_index = frame * 2;
            accumulator[out_index] += sample * i32::from(vol_l);
            accumulator[out_index + 1] += sample * i32::from(vol_r);
        }

        cursor.position = pos;
        cursor.fraction = frac;
    }
}

fn swap_u32_halves(value: u32) -> u32 {
    value.rotate_left(16)
}

/// Scales one channel's summed `sample * vol` (units of 1/256 output LSB, MAME's `32768 << 8`
/// full scale) to i16. Division truncates toward zero, matching MAME's float-to-s16 output
/// conversion of the exact quotient for both signs, then clips once.
fn mix_to_i16(sum: i32) -> i16 {
    (sum / 256).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Cps3ResearchAudioError {
    OutputBufferTooSmall { required: usize, actual: usize },
    OutputLengthOverflow,
}

impl std::fmt::Display for Cps3ResearchAudioError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutputBufferTooSmall { required, actual } => write!(
                formatter,
                "CPS-3 research audio output needs {required} i16 slots but only {actual} were provided"
            ),
            Self::OutputLengthOverflow => {
                formatter.write_str("CPS-3 research audio output length overflowed usize")
            }
        }
    }
}

impl std::error::Error for Cps3ResearchAudioError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::{CPS3_SOUND_BASE_ADDRESS, CPS3_SOUND_KEY_ADDRESS, Cps3Sound};
    use lgemu_sh2::Sh2Endianness;

    fn be_bytes(value: u32) -> [u8; 4] {
        value.to_be_bytes()
    }

    fn program_voice0(
        sound: &mut Cps3Sound,
        start: u32,
        end: u32,
        step: u16,
        vol_l: i16,
        vol_r: i16,
    ) {
        let start_biased = start.wrapping_add(CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS);
        let end_biased = end.wrapping_add(CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS);
        let start_reg = start_biased.rotate_left(16);
        let end_reg = end_biased.rotate_left(16);
        assert!(sound.write_u32(CPS3_SOUND_BASE_ADDRESS + 4, be_bytes(start_reg)));
        assert!(sound.write_u32(CPS3_SOUND_BASE_ADDRESS + 8, be_bytes(0)));
        assert!(sound.write_u32(
            CPS3_SOUND_BASE_ADDRESS + 12,
            be_bytes((u32::from(step) << 16) | (start & 0xffff)),
        ));
        assert!(sound.write_u32(CPS3_SOUND_BASE_ADDRESS + 16, be_bytes(start >> 16)));
        assert!(sound.write_u32(CPS3_SOUND_BASE_ADDRESS + 20, be_bytes(end_reg)));
        assert!(sound.write_u32(CPS3_SOUND_BASE_ADDRESS + 24, be_bytes(end_reg)));
        assert!(sound.write_u32(
            CPS3_SOUND_BASE_ADDRESS + 28,
            be_bytes(((vol_r as u16 as u32) << 16) | (vol_l as u16 as u32)),
        ));
        let _ = Sh2Endianness::Big;
    }

    #[test]
    fn sample_rate_matches_reviewed_clock_divisor() {
        assert_eq!(CPS3_RESEARCH_AUDIO_SAMPLE_RATE, 37_286);
        const {
            assert!(CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME >= 600);
            assert!(CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME <= 640);
        }
    }

    #[test]
    fn silent_when_no_keys_are_set() {
        let mut mixer = Cps3ResearchAudioMixer::new();
        let mut output = vec![1_i16; CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME * 2];
        mixer
            .render_stereo_i16(
                Cps3SoundState::default(),
                CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME,
                &mut |_| Some(0x40),
                &mut output,
            )
            .unwrap();
        assert!(output.iter().all(|sample| *sample == 0));
    }

    #[test]
    fn keyed_voice_consumes_caller_samples_into_stereo() {
        let mut sound = Cps3Sound::default();
        program_voice0(&mut sound, 0, 8, 0x1000, 0x0100, 0x0100);
        assert!(sound.write_u32(CPS3_SOUND_KEY_ADDRESS, be_bytes(0x0001_0000)));

        let samples = [10_i8, 20, 30, 40, 50, 60, 70, 80];
        let mut mixer = Cps3ResearchAudioMixer::new();
        let mut output = vec![0_i16; 8];
        mixer
            .render_stereo_i16(
                sound.state(),
                4,
                &mut |offset| samples.get(offset as usize).copied(),
                &mut output,
            )
            .unwrap();
        assert!(output.iter().any(|sample| *sample != 0));
    }
    fn program_voice(
        sound: &mut Cps3Sound,
        voice: u32,
        start: u32,
        end: u32,
        step: u16,
        vol_l: i16,
        vol_r: i16,
    ) {
        let base = CPS3_SOUND_BASE_ADDRESS + voice * 32;
        let start_biased = start.wrapping_add(CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS);
        let end_biased = end.wrapping_add(CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS);
        let start_reg = start_biased.rotate_left(16);
        let end_reg = end_biased.rotate_left(16);
        assert!(sound.write_u32(base + 4, be_bytes(start_reg)));
        assert!(sound.write_u32(base + 8, be_bytes(0)));
        assert!(sound.write_u32(
            base + 12,
            be_bytes((u32::from(step) << 16) | (start & 0xffff))
        ));
        assert!(sound.write_u32(base + 16, be_bytes(start >> 16)));
        assert!(sound.write_u32(base + 20, be_bytes(end_reg)));
        assert!(sound.write_u32(base + 24, be_bytes(end_reg)));
        assert!(sound.write_u32(
            base + 28,
            be_bytes(((vol_r as u16 as u32) << 16) | (vol_l as u16 as u32)),
        ));
    }

    /// Renders `frames` stereo frames from voices given as (start, vol_l, vol_r) over `samples`.
    fn render(voices: &[(u32, i16, i16)], samples: &[i8], frames: usize) -> Vec<i16> {
        let mut sound = Cps3Sound::default();
        let mut key = 0_u32;
        for (index, (start, vol_l, vol_r)) in voices.iter().enumerate() {
            program_voice(
                &mut sound,
                index as u32,
                *start,
                *start + 64,
                0x1000,
                *vol_l,
                *vol_r,
            );
            key |= 1 << index;
        }
        assert!(sound.write_u32(CPS3_SOUND_KEY_ADDRESS, be_bytes(key << 16)));
        let mut mixer = Cps3ResearchAudioMixer::new();
        let mut output = vec![0_i16; frames * 2];
        mixer
            .render_stereo_i16(
                sound.state(),
                frames,
                &mut |o| samples.get(o as usize).copied(),
                &mut output,
            )
            .unwrap();
        output
    }

    /// Byte layout: fetches use `addr ^ 3`, so fill whole dwords with one value.
    fn flat(value: i8, len: usize) -> Vec<i8> {
        vec![value; len]
    }

    #[test]
    fn opposing_voices_cancel_instead_of_clipping_per_voice() {
        // Three +127 voices overshoot +32767 before a -128 voice pulls the sum back in range.
        // MAME sums first and clips last; per-voice saturation would pin at 32767 and then
        // subtract, giving 16383 instead of 32383.
        let mut samples = flat(127, 64);
        samples.extend(flat(-128, 64));
        let v = 0x7fff;
        let out = render(&[(0, v, v), (0, v, v), (0, v, v), (64, v, v)], &samples, 4);
        let expected = ((127 * 32767 * 3 - 128 * 32767) / 256) as i16;
        assert_eq!(expected, 32383);
        assert_eq!(out[2], expected);
        assert_eq!(out[3], expected);
    }

    #[test]
    fn mixing_is_independent_of_voice_order() {
        let mut samples = flat(127, 64);
        samples.extend(flat(-100, 64));
        samples.extend(flat(90, 64));
        let a = render(
            &[
                (0, 0x7fff, 0x4000),
                (64, 0x6000, -0x7fff),
                (128, 0x7fff, 0x7fff),
            ],
            &samples,
            8,
        );
        let b = render(
            &[
                (128, 0x7fff, 0x7fff),
                (0, 0x7fff, 0x4000),
                (64, 0x6000, -0x7fff),
            ],
            &samples,
            8,
        );
        assert_eq!(a, b);
    }

    #[test]
    fn output_clips_once_at_i16_range() {
        let samples = flat(127, 64);
        let out = render(
            &[
                (0, 0x7fff, -0x8000),
                (0, 0x7fff, -0x8000),
                (0, 0x7fff, -0x8000),
            ],
            &samples,
            4,
        );
        assert_eq!(out[2], i16::MAX);
        assert_eq!(out[3], i16::MIN);
    }

    #[test]
    fn key_off_on_within_one_frame_restarts_the_new_sample_from_the_device_cursor() {
        // Region A (value 10) plays for six output frames; the device then sees key off and key
        // on again before the next render (one host frame), now pointing at an 8-byte region B.
        let mut samples = flat(10, 64);
        samples.extend(flat(100, 8));
        let mut sound = Cps3Sound::default();
        program_voice(&mut sound, 0, 0, 64, 0x1000, 0x0100, 0x0100);
        assert!(sound.write_u32(CPS3_SOUND_KEY_ADDRESS, be_bytes(0x0001_0000)));
        let mut mixer = Cps3ResearchAudioMixer::new();
        let mut output = vec![0_i16; 12];
        let mut read = |offset: u32| samples.get(offset as usize).copied();
        mixer
            .render_stereo_i16(sound.state(), 6, &mut read, &mut output)
            .unwrap();
        sound.store_voice_cursors(mixer.voice_cursors());
        assert_eq!(
            sound.state().voice(0).map(|voice| voice.position()),
            Some(5)
        );

        assert!(sound.write_u32(CPS3_SOUND_KEY_ADDRESS, be_bytes(0)));
        program_voice(&mut sound, 0, 64, 72, 0x1000, 0x0100, 0x0100);
        assert!(sound.write_u32(CPS3_SOUND_KEY_ADDRESS, be_bytes(0x0001_0000)));
        let mut output = vec![0_i16; 12];
        mixer
            .render_stereo_i16(sound.state(), 6, &mut read, &mut output)
            .unwrap();
        // All six frames play region B from its start; resuming at position 5 would run past
        // the 8-byte end after three samples and fall silent.
        assert!(output.iter().all(|sample| *sample == 100), "{output:?}");
    }

    #[test]
    fn negative_samples_truncate_toward_zero_like_the_exact_quotient() {
        // -1 * 0x00ff = -255 -> -0.996 LSB: MAME's float path yields 0, arithmetic shift gave -1.
        let samples = flat(-1, 64);
        let out = render(&[(0, 0x00ff, 0x0101)], &samples, 4);
        assert_eq!(out[2], 0);
        assert_eq!(out[3], -1); // -257 / 256 = -1.004 -> -1
        assert_eq!(mix_to_i16(-511), -1);
        assert_eq!(mix_to_i16(511), 1);
    }
}
