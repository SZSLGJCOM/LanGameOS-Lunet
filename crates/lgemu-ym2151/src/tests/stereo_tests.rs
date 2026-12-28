//! ROM-free discriminant tests for the integer stereo YM2151 core.
//! An older float / mono-collapsed implementation cannot satisfy these
//! assertions: operator phase stays in `[0, τ)` (never a 10.16 accumulator),
//! envelopes settle at `1.0` rather than Q16 `65536`, and `write_samples`
//! averages L and R so a left-only voice is indistinguishable from a
//! right-only voice.

use super::configured_voice;
use crate::tables::PHASE_PERIOD;
use crate::{OPERATOR_REGISTER_OFFSETS, Ym2151};
use crate::voice::GAIN_ONE;

fn stereo_carrier(pan: u8) -> Ym2151 {
    let mut ym = configured_voice(0x4C);
    // Keep algorithm 7, feedback 0; replace only the RL bits.
    ym.write(0x20, (pan & 0xC0) | 0x07);
    ym
}

fn generate_stereo(ym: &mut Ym2151, count: usize) -> Vec<[i16; 2]> {
    ym.generate_stereo_i16(count)
}

#[test]
fn integer_stereo_is_bit_identical_across_independent_chips() {
    let mut first = stereo_carrier(0xC0);
    let mut second = stereo_carrier(0xC0);
    first.write(0x08, 0x78);
    second.write(0x08, 0x78);
    let a = generate_stereo(&mut first, 2048);
    let b = generate_stereo(&mut second, 2048);
    assert_eq!(a, b);
    assert!(
        a.iter().any(|[left, right]| *left != 0 || *right != 0),
        "FM output must be non-silent"
    );
}

#[test]
fn voice_state_uses_fixed_point_phase_and_q16_envelope() {
    let mut ym = stereo_carrier(0xC0);
    ym.write(0x08, 0x78);
    ym.generate_samples(512);
    assert!(
        ym.phase[0] > 10_000,
        "10.16 phase must outgrow a radian wrap; old float phase stayed in [0, τ): {}",
        ym.phase[0]
    );
    assert!(ym.phase[0] < PHASE_PERIOD);
    assert_eq!(
        ym.envelope[0], GAIN_ONE,
        "settled attack must be Q16 65536; old float envelope settled at 1.0"
    );
}

#[test]
fn rl_bits_isolate_left_only_right_only_both_and_mute_images() {
    let render = |pan: u8| {
        let mut ym = stereo_carrier(pan);
        ym.write(0x08, 0x78);
        ym.generate_samples(256);
        generate_stereo(&mut ym, 1024)
    };

    let left_only = render(0x40);
    let right_only = render(0x80);
    let both = render(0xC0);
    let mute = render(0x00);

    assert!(
        left_only.iter().any(|[left, _]| *left != 0),
        "left-only image must have a non-zero left channel"
    );
    assert!(left_only.iter().all(|[_, right]| *right == 0));
    assert!(
        right_only.iter().any(|[_, right]| *right != 0),
        "right-only image must have a non-zero right channel"
    );
    assert!(right_only.iter().all(|[left, _]| *left == 0));
    assert!(both.iter().any(|[left, _]| *left != 0) && both.iter().any(|[_, right]| *right != 0));
    assert!(mute.iter().all(|[left, right]| *left == 0 && *right == 0));

    // The historical mono path averages L and R, so left-only and right-only
    // collapse to the same stream. That is why the old implementation cannot
    // distinguish a pan bit; the integer stereo buffers above must differ.
    let mono = |pan: u8| {
        let mut ym = stereo_carrier(pan);
        ym.write(0x08, 0x78);
        ym.generate_samples(256);
        ym.generate_samples(1024)
    };
    assert_eq!(mono(0x40), mono(0x80));
    assert_ne!(left_only, right_only);
}

#[test]
fn channel_mix_clamps_to_the_dac_without_overflow() {
    let patch = |channels: usize| {
        let mut ym = Ym2151::new(44_100);
        for channel in 0..channels {
            ym.write((0x20 + channel) as u8, 0xC7);
            ym.write((0x28 + channel) as u8, 0x4C);
            for register in OPERATOR_REGISTER_OFFSETS {
                let offset = channel + register;
                ym.write((0x40 + offset) as u8, 0x01);
                ym.write((0x60 + offset) as u8, 0x00);
                ym.write((0x80 + offset) as u8, 0x1F);
                ym.write((0xE0 + offset) as u8, 0x0F);
            }
            ym.write(0x08, 0x78 | channel as u8);
        }
        ym.generate_samples(256);
        generate_stereo(&mut ym, 1024)
    };

    let one = patch(1);
    let eight = patch(8);
    // Widen first so a wrapped i16::MIN is visible even with overflow checks off.
    let peak = |samples: &[[i16; 2]]| {
        samples.iter().flatten().map(|&value| i32::from(value).abs()).max().unwrap()
    };
    let one_peak = peak(&one);
    assert!(one_peak > 0 && one_peak <= i32::from(i16::MAX));
    // Eight in-phase voices should saturate at the YM3012 limit.
    assert_eq!(peak(&eight), 32_767);
}

#[test]
fn fm_modulation_output_is_nonzero_and_reproducible() {
    let patch = || {
        let mut ym = Ym2151::new(44_100);
        // Both outputs, algorithm 4 (O1 -> O2 plus a parallel carrier pair
        // silenced by TL), moderate modulator level.
        ym.write(0x20, 0xC4);
        ym.write(0x28, 0x4C);
        ym.write(0x40, 0x01);
        ym.write(0x50, 0x01);
        ym.write(0x60, 0x18);
        ym.write(0x70, 0x00);
        ym.write(0x80, 0x1F);
        ym.write(0x90, 0x1F);
        ym.write(0xE0, 0x0F);
        ym.write(0xF0, 0x0F);
        ym.write(0x08, 0x78);
        ym
    };

    let mut first = patch();
    let mut second = patch();
    first.generate_samples(256);
    second.generate_samples(256);
    let a = generate_stereo(&mut first, 2048);
    let b = generate_stereo(&mut second, 2048);
    assert_eq!(a, b);
    assert!(a.iter().any(|[left, right]| *left != 0 || *right != 0));

    let mut sine = stereo_carrier(0xC0);
    sine.write(0x08, 0x78);
    sine.generate_samples(256);
    let sine_samples = generate_stereo(&mut sine, 2048);
    assert_ne!(
        a, sine_samples,
        "a modulated algorithm-4 voice must not match a raw sine"
    );
}

#[test]
fn write_samples_mono_is_the_mean_of_the_integer_stereo_pair() {
    let mut mono_chip = stereo_carrier(0xC0);
    let mut stereo_chip = stereo_carrier(0xC0);
    mono_chip.write(0x08, 0x78);
    stereo_chip.write(0x08, 0x78);
    let mono = mono_chip.generate_samples(512);
    let stereo = generate_stereo(&mut stereo_chip, 512);
    for (index, (mono_sample, [left, right])) in mono.iter().zip(stereo.iter()).enumerate() {
        let expected = crate::voice::stereo_to_mono_f32([*left, *right]);
        assert_eq!(
            mono_sample.to_bits(),
            expected.to_bits(),
            "sample {index}: {mono_sample} vs {expected}"
        );
    }
}
