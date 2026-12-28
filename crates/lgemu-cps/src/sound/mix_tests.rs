//! The CPS-1 speaker: YM2151 and MSM6295 at MAME `cps1.cpp`'s route gains,
//! in the chips' MAME stream units.

use super::tests::sample_rom;
use super::ym_tests::configure_carrier;
use super::*;
use lgemu_ym2151::Ym2151;

/// One CPS-1 frame: 3.579545 MHz * 262 / 15625 Z80 cycles, which chip time
/// turns into 739 or 740 OKI output samples.
const FRAME_SAMPLES: usize = 739;
const FRAME_Z80_CYCLES: u32 = 60_022;
/// ymfm `attenuation_to_volume(0)`: a full-level carrier's peak per side.
const YMFM_CARRIER_PEAK: f32 = 8168.0 / 32768.0;
/// A voice held at the ADPCM ceiling of 2047 by a run of `7` nibbles.
const OKI_CEILING: f32 = 2047.0 / 2048.0;

/// Starts `voices` (a voice mask) of the ramp-to-ceiling sample at 0 dB.
fn sound_with_oki_voices(voices: u8) -> CpsSound {
    let rom = sample_rom(&[0x77; 0x2000]);
    let mut sound = CpsSound::from_roms(Arc::from(vec![0; 0x18_000]), rom, 44_100);
    if voices != 0 {
        sound.memory.write_byte(0xF002, 0x80);
        sound.memory.write_byte(0xF002, voices << 4);
    }
    sound
}

fn run_frame(sound: &mut CpsSound) -> Vec<f32> {
    sound.begin_frame(FRAME_SAMPLES, u64::from(FRAME_Z80_CYCLES));
    sound.step_cycles(FRAME_Z80_CYCLES);
    let mut samples = Vec::new();
    let _ = sound.write_samples(&mut samples);
    samples
}

fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= expected * 0.01,
        "{actual} vs {expected}"
    );
}

#[test]
fn a_centred_carrier_and_an_oki_voice_sit_at_mame_route_levels() {
    let mut ym_only = sound_with_oki_voices(0);
    configure_carrier(&mut ym_only.memory.ym);
    ym_only.memory.ym.write(0x08, 0x08);
    let ym_peak = peak(&run_frame(&mut ym_only)[100..]);
    // Routes 0 and 1 at 0.35: 0.35 * (L + R).
    assert_close(ym_peak, 0.35 * 2.0 * YMFM_CARRIER_PEAK);

    let mut oki_only = sound_with_oki_voices(0b0001);
    let oki = run_frame(&mut oki_only);
    let oki_level = 0.30 * OKI_CEILING;
    assert!(
        oki[100..]
            .iter()
            .all(|sample| (sample - oki_level).abs() < 1e-6)
    );

    // MAME's gains put one full-scale OKI voice 1.72x (4.7 dB) above one
    // full-level YM2151 carrier.
    assert_close(oki_level / ym_peak, 1.7196);
}

#[test]
fn oki_voices_add_unclamped_before_the_route() {
    let mut two_voices = sound_with_oki_voices(0b0011);
    let samples = run_frame(&mut two_voices);
    let level = 2.0 * 0.30 * OKI_CEILING;
    assert!(
        samples[100..]
            .iter()
            .all(|sample| (sample - level).abs() < 1e-6)
    );
}

#[test]
fn a_ym2151_at_its_dac_limit_with_a_full_scale_oki_voice_stays_below_full_scale() {
    let mut sound = sound_with_oki_voices(0b0001);
    let ym: &mut Ym2151 = &mut sound.memory.ym;
    for channel in 0..8 {
        ym.write(0x20 + channel, 0xC7);
        ym.write(0x28 + channel, 0x4A);
        for operator in [0, 8, 16, 24] {
            ym.write(0x40 + operator + channel, 0x01);
            ym.write(0x60 + operator + channel, 0x00);
            ym.write(0x80 + operator + channel, 0x1F);
        }
        ym.write(0x08, 0x78 | channel);
    }
    let samples = run_frame(&mut sound);

    // 32 carriers clamp at the DAC's 32767 on each side: 0.35 * 2 * 32767 /
    // 32768 on the speaker, plus 0.30 of the OKI ceiling. MAME's sum stays
    // just inside full scale, so the output clamp never engages.
    let expected = 0.35 * 2.0 * 32767.0 / 32768.0 + 0.30 * OKI_CEILING;
    let loudest = peak(&samples[100..]);
    assert!(loudest < 1.0, "{loudest}");
    assert!((loudest - expected).abs() < 1e-3, "{loudest} vs {expected}");
}
