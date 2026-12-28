//! Literal expectations measured from MAME's ymfm YM2151 (box-only reference
//! programs `opm_pitch_ref`, `opm_noise_lfo_ref` and `opm_fm_ref`).

use super::*;
use crate::voice::AMS_ENABLE;

#[test]
fn key_code_kf_dt2_and_mul_pitch_matches_ymfm() {
    // (clock, key code, KF, DT1/MUL, DT2, ymfm frequency in Hz)
    for (clock, key_code, fraction, detune_multiple, detune2, expected) in [
        (YM2151_CLOCK_HZ, 0x4A, 0, 0x01, 0, 439.935),
        (4_000_000, 0x4A, 0, 0x01, 0, 491.620),
        (YM2151_CLOCK_HZ, 0x4E, 0, 0x01, 0, 523.151),
        (YM2151_CLOCK_HZ, 0x50, 0, 0x01, 0, 554.298),
        (YM2151_CLOCK_HZ, 0x4A, 32, 0x01, 0, 452.737),
        (YM2151_CLOCK_HZ, 0x4A, 0, 0x01, 1, 622.146),
        (YM2151_CLOCK_HZ, 0x4A, 0, 0x01, 2, 690.420),
        (YM2151_CLOCK_HZ, 0x4A, 0, 0x01, 3, 761.689),
        (YM2151_CLOCK_HZ, 0x4A, 0, 0x00, 0, 219.970),
    ] {
        let mut ym = single_carrier(clock, key_code);
        ym.write(0x30, fraction << 2);
        ym.write(0x40, detune_multiple);
        ym.write(0xC0, detune2 << 6);
        let what = format!("KC {key_code:#04x} KF {fraction} MUL/DT2 {detune_multiple}/{detune2}");
        assert_close(measured_frequency(&mut ym), expected, 0.002, &what);
    }
}

#[test]
fn lfo_pm_shifts_pitch_by_the_channel_sensitivity_like_ymfm() {
    // Square LFO at rate 0 stays at its first half (PM +126) for seconds.
    for (pms, expected) in [(7, 692.979), (3, 445.693)] {
        let mut ym = single_carrier(YM2151_CLOCK_HZ, 0x4A);
        ym.write(0x1B, 0x01);
        ym.write(0x19, 0x80 | 0x7F);
        ym.write(0x38, pms << 4);
        assert_close(
            measured_frequency(&mut ym),
            expected,
            0.002,
            &format!("PMS {pms}"),
        );
    }
}

#[test]
fn lfo_am_attenuates_only_ams_enabled_operators_like_ymfm() {
    let peak = |ams_enable: u8| {
        let mut ym = single_carrier(YM2151_CLOCK_HZ, 0x4A);
        ym.write(0x1B, 0x01);
        ym.write(0x19, 0x7F);
        ym.write(0x38, 0x01);
        ym.write(0xA0, ams_enable);
        ym.write(0x08, 0x08);
        ym.generate_samples(4410);
        ym.generate_samples(4410)
            .into_iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample))
    };
    // ymfm: AMS 1, AMD 127 at the square's AM maximum leaves 526 / 8160 of
    // the unmodulated peak.
    assert_close(peak(AMS_ENABLE) / peak(0), 0.064_46, 0.02, "AM ratio");
    assert_close(peak(0), 0.08, 0.01, "unmodulated peak");
}

/// Channel 8 C2 (operator 4) at 0 dB with noise on at NFRQ 31, rendered at
/// the FM rate so each output sample is one ymfm sample.
fn noise_voice() -> Ym2151 {
    let mut ym = Ym2151::with_clock(62_500, 4_000_000);
    ym.write(0x27, 0xC7);
    ym.write(0x7F, 0x00);
    ym.write(0x9F, 0x1F);
    ym.write(0xFF, 0x0F);
    ym.write(0x0F, 0x9F);
    ym.write(0x08, 0x47);
    ym
}

#[test]
fn channel_8_operator_4_outputs_the_ymfm_noise_sequence_and_level() {
    let mut ym = noise_voice();
    let samples = ym.generate_samples(2000);
    // ymfm: samples 1936..=1999 are negative exactly where these bits are set.
    let negative = samples[1936..]
        .iter()
        .enumerate()
        .fold(0_u64, |bits, (index, sample)| {
            bits | (u64::from(*sample < 0.0) << index)
        });
    assert_eq!(negative, 0x380b_91c2_781d_6e37);
    // ymfm: +-2046 against a full sine's 8168, i.e. 0.2505 of this model's
    // 0.08 full-carrier output.
    let expected = 2046.0 / 8168.0 * 0.08;
    for sample in &samples[1000..] {
        assert!((sample.abs() - expected).abs() < 1.0e-5, "{sample}");
    }

    // With noise off the same operator is a sine again (key code 0 with
    // MUL 0 is about 10 Hz: one second covers several periods).
    ym.write(0x0F, 0x1F);
    let sine = ym.generate_samples(62_500);
    let peak = sine
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert_close(peak, 0.08, 0.01, "sine peak");
}

#[test]
fn noise_replaces_operator_4_in_every_algorithm() {
    let phase = [3_204_212, 6_408_424, 9_612_637, 12_816_849];
    for algorithm in 0..8 {
        let (output, _) =
            Ym2151::algorithm_output(phase, [0; 4], algorithm, 0, [0; 2], Some(4084));
        assert_eq!(output, 4084, "algorithm {algorithm}");
    }
}

#[test]
fn lfo_depth_register_splits_am_and_pm_like_ymfm() {
    let mut ym = Ym2151::new(44_100);
    ym.write(0x19, 0x40);
    ym.write(0x19, 0x85);
    ym.write(0x1A, 0x11);
    assert_eq!((ym.register(0x19), ym.register(0x1A)), (0x40, 0x85));
}

#[test]
fn noise_and_lfo_progress_survive_serde_and_invalid_phase_is_rejected() {
    let mut ym = noise_voice();
    ym.write(0x18, 0xC8);
    ym.generate_samples(333);
    let decoded = decode(&encode(&ym));
    ym.validate_state(&decoded).unwrap();
    assert_eq!(decoded.noise_lfo, ym.noise_lfo);
    assert_eq!(decoded.fm_clock_phase, ym.fm_clock_phase);
    assert_eq!(decoded.fm_stereo, ym.fm_stereo);

    let mut invalid = decoded.clone();
    invalid.fm_clock_phase = 64 * 62_500;
    assert!(
        ym.validate_state(&invalid)
            .unwrap_err()
            .contains("FM sample phase")
    );
    let mut invalid = decoded;
    invalid.fm_stereo = [i16::MIN, 0];
    assert!(
        ym.validate_state(&invalid)
            .unwrap_err()
            .contains("FM sample")
    );
}

/// Channel 0..`channels` at 4 MHz with key code 0x4A (ymfm 491.62 Hz), all
/// multiples 1, fastest attack, no decay, per-operator total levels in ymfm
/// order O1..O4 (M1, C1, M2, C2), rendered at the FM rate.
fn fm_patch(connection: u8, total_levels: [u8; 4], channels: usize) -> Ym2151 {
    let mut ym = Ym2151::with_clock(62_500, 4_000_000);
    for channel in 0..channels {
        ym.write((0x20 + channel) as u8, connection);
        ym.write((0x28 + channel) as u8, 0x4A);
        for (operator, total_level) in total_levels.into_iter().enumerate() {
            let offset = channel + OPERATOR_REGISTER_OFFSETS[operator];
            ym.write((0x40 + offset) as u8, 0x01);
            ym.write((0x60 + offset) as u8, total_level);
            ym.write((0x80 + offset) as u8, 0x1F);
            ym.write((0xE0 + offset) as u8, 0x0F);
        }
    }
    for channel in 0..channels {
        ym.write(0x08, 0x78 | channel as u8);
    }
    ym
}

/// Hann-windowed DFT magnitude, the maximum within +-1% of `frequency` (the
/// measurement `opm_fm_ref` applies to ymfm's output).
fn harmonic(samples: &[f32], frequency: f64) -> f64 {
    let n = samples.len() as f64;
    (-20..=20)
        .map(|step| {
            let omega =
                std::f64::consts::TAU * frequency * (1.0 + f64::from(step) * 0.0005) / 62_500.0;
            let (re, im) = samples
                .iter()
                .enumerate()
                .fold((0.0, 0.0), |(re, im), (i, x)| {
                    let i = i as f64;
                    let window = 0.5 - 0.5 * (std::f64::consts::TAU * i / (n - 1.0)).cos();
                    let x = f64::from(*x) * window;
                    (re + x * (omega * i).cos(), im - x * (omega * i).sin())
                });
            re.hypot(im)
        })
        .fold(0.0, f64::max)
}

/// (h2 / h1, h3 / h1, peak) over 0.5 s after 0.1 s of settling.
fn spectrum(mut ym: Ym2151) -> (f64, f64, f32) {
    ym.generate_samples(6_250);
    let samples = ym.generate_samples(31_250);
    let h1 = harmonic(&samples, 491.62);
    let peak = samples.iter().fold(0.0_f32, |peak, x| peak.max(x.abs()));
    (
        harmonic(&samples, 2.0 * 491.62) / h1,
        harmonic(&samples, 3.0 * 491.62) / h1,
        peak,
    )
}

#[test]
fn modulation_feedback_and_dac_clamp_match_ymfm() {
    // ymfm (opm_fm_ref): h2/h1 and h3/h1 of CON 4 (O1 -> O2) by modulator
    // total level, and of CON 7 operator 1 by feedback level (FB 6-7 are
    // chaotic, and TL 0x20 / 0x08 sit on a fundamental null).
    for (connection, total_levels, h2, h3) in [
        (0xE4, [0x30, 0x00, 0x7F, 0x7F], 0.2021, 0.0223),
        (0xE4, [0x28, 0x00, 0x7F, 0x7F], 0.4616, 0.1016),
        (0xE4, [0x18, 0x00, 0x7F, 0x7F], 0.5633, 0.3873),
        (0xE4, [0x10, 0x00, 0x7F, 0x7F], 0.9486, 2.1898),
        (0xC7 | 1 << 3, [0x00, 0x7F, 0x7F, 0x7F], 0.0970, 0.0142),
        (0xC7 | 2 << 3, [0x00, 0x7F, 0x7F, 0x7F], 0.1888, 0.0532),
        (0xC7 | 3 << 3, [0x00, 0x7F, 0x7F, 0x7F], 0.3350, 0.1636),
        (0xC7 | 4 << 3, [0x00, 0x7F, 0x7F, 0x7F], 0.4394, 0.2683),
        (0xC7 | 5 << 3, [0x00, 0x7F, 0x7F, 0x7F], 0.6008, 0.3160),
    ] {
        let (ratio2, ratio3, _) = spectrum(fm_patch(connection, total_levels, 1));
        let what = format!("CON/FB {connection:#04x} TL {total_levels:02x?}");
        assert!(
            (ratio2 - h2).abs() <= 0.05 * h2,
            "{what}: h2/h1 {ratio2}, ymfm {h2}"
        );
        assert!(
            (ratio3 - h3).abs() <= 0.05 * h3,
            "{what}: h3/h1 {ratio3}, ymfm {h3}"
        );
    }
    // ymfm: six in-phase full carriers clip at the 16-bit DAC (peak 32768
    // against one carrier's 8176): 4.0 carriers of this model's 0.08.
    let (_, _, one) = spectrum(fm_patch(0xC7, [0x00, 0x7F, 0x7F, 0x7F], 1));
    let (_, _, six) = spectrum(fm_patch(0xC7, [0x00, 0x7F, 0x7F, 0x7F], 6));
    assert_close(one, 0.08, 0.01, "one carrier peak");
    assert_close(six, 32_768.0 / 8176.0 * 0.08, 0.01, "six carrier peak");
}

#[test]
fn voices_run_at_the_fm_rate_and_output_samples_average_them() {
    let patch = |sample_rate| {
        let mut ym = Ym2151::with_clock(sample_rate, 4_000_000);
        ym.write(0x20, 0xFF);
        ym.write(0x28, 0x6A);
        ym.write(0x40, 0x01);
        ym.write(0x80, 0x1F);
        ym.write(0x08, 0x08);
        ym
    };
    // A 31.25 kHz integer DAC sample covers two native 62.5 kHz ticks.
    // Half a DAC step cannot be represented, even for a centred voice.
    let native = patch(62_500).generate_stereo_i16(2_000);
    let stereo = patch(31_250).generate_stereo_i16(1_000);
    let output = patch(31_250).generate_samples(1_000);
    for (index, pair) in native.as_chunks::<2>().0.iter().enumerate() {
        let mean = pair[0][0].midpoint(pair[1][0]);
        assert_eq!(stereo[index], [mean, mean], "DAC sample {index}");
        let expected = f32::from(mean) * (0.08 / 8168.0);
        assert_eq!(output[index].to_bits(), expected.to_bits(), "mono sample {index}");
    }
    // 125 kHz output: the first FM sample completes in output sample 1 and
    // each FM sample is then held for two output samples.
    let fm = patch(62_500).generate_samples(2_000);
    let held = patch(125_000).generate_samples(4_001);
    assert_eq!(held[0], 0.0);
    for (index, pair) in held[1..].chunks(2).enumerate() {
        assert_eq!(pair[0].to_bits(), fm[index].to_bits());
        assert_eq!(pair[1].to_bits(), fm[index].to_bits());
    }
}
