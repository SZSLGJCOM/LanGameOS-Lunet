use super::*;

fn encode(ym: &Ym2151) -> Vec<u8> {
    serde_json::to_vec(ym).unwrap()
}

fn decode(bytes: &[u8]) -> Ym2151 {
    serde_json::from_slice(bytes).unwrap()
}

#[test]
fn reset_enables_both_outputs_for_every_channel() {
    let ym = Ym2151::new(44_100);
    assert!(ym.regs[0x20..0x28].iter().all(|value| *value == 0xc0));
}

fn configured_voice(key_code: u8) -> Ym2151 {
    let mut ym = Ym2151::new(44_100);
    ym.write(0x20, 0xC7);
    ym.write(0x28, key_code);
    ym.write(0x30, 0x00);
    for operator in 0..OPERATORS_PER_CHANNEL {
        let offset = operator * CHANNEL_COUNT;
        ym.write((0x40 + offset) as u8, 0x01);
        ym.write((0x60 + offset) as u8, 0x00);
        ym.write((0x80 + offset) as u8, 0x1F);
    }
    ym.write(0x08, 0x78);
    ym
}

#[test]
fn key_on_uses_channel_low_bits_and_operator_high_nibble() {
    let mut ym = Ym2151::new(44_100);
    ym.write(0x08, 0b0101_0011);

    assert_eq!(ym.key_on[3], 0b1010);
    assert!(ym.key_on[..3].iter().all(|mask| *mask == 0));
    assert!(ym.key_on[4..].iter().all(|mask| *mask == 0));
    assert_eq!(
        ym.envelope_stage[Ym2151::operator_index(3, 1)],
        ENVELOPE_ATTACK
    );
    assert_eq!(
        ym.envelope_stage[Ym2151::operator_index(3, 3)],
        ENVELOPE_ATTACK
    );
}

#[test]
fn key_code_and_fraction_change_operator_frequency() {
    let mut low = configured_voice(0x4C);
    let mut high = configured_voice(0x5C);
    high.write(0x30, 0xFC);

    low.generate_samples(64);
    high.generate_samples(64);

    assert_ne!(high.phase[0], low.phase[0]);
}

#[test]
fn real_operator_total_level_attenuates_bounded_output() {
    let mut loud = configured_voice(0x4C);
    let mut quiet = loud.clone();
    quiet.write(0x60, 0x7F);
    quiet.write(0x68, 0x7F);
    quiet.write(0x70, 0x7F);
    quiet.write(0x78, 0x7F);

    let loud_peak = loud
        .generate_samples(512)
        .into_iter()
        .map(f32::abs)
        .fold(0.0, f32::max);
    let quiet_peak = quiet
        .generate_samples(512)
        .into_iter()
        .map(f32::abs)
        .fold(0.0, f32::max);

    assert!(loud_peak > 0.001);
    assert!(quiet_peak < loud_peak);
    assert!(loud_peak <= 1.0);
}

#[test]
fn all_eight_algorithms_follow_the_opm_connection_table() {
    // 10.16 phase for the former radian fixtures 0.17, 0.41, 0.73, 1.09, and
    // Q16 levels for 0.91, 0.79, 0.67, 0.53.
    let phase: [u32; 4] = [1_815_720, 4_379_090, 7_796_916, 11_641_971];
    let level = [59_638, 51_773, 43_909, 34_734];
    let wave = |operator: usize, modulation: i32| {
        // Local copy of operator_wave, so a regression in the connection
        // table cannot hide behind a shared helper.
        let phase = phase[operator]
            .wrapping_add(((i64::from(modulation)) << 15) as u32);
        let index = ((phase >> 16) & 1023) as usize;
        let frac = (phase & 0xFFFF) as i32;
        let first = i32::from(crate::tables::SINE[index]);
        let second = i32::from(crate::tables::SINE[(index + 1) & 1023]);
        let sine = first + (((second - first) * frac) >> 16);
        ((i64::from(sine) * i64::from(level[operator])) >> 16) as i32
    };
    let op0 = wave(0, 0);
    let expected = [
        wave(3, wave(2, wave(1, op0))),
        wave(3, wave(2, op0 + wave(1, 0))),
        wave(3, op0 + wave(2, wave(1, 0))),
        wave(3, wave(1, op0) + wave(2, 0)),
        wave(1, op0) + wave(3, wave(2, 0)),
        wave(1, op0) + wave(2, op0) + wave(3, op0),
        wave(1, op0) + wave(2, 0) + wave(3, 0),
        op0 + wave(1, 0) + wave(2, 0) + wave(3, 0),
    ];

    for (algorithm, expected) in expected.into_iter().enumerate() {
        let (actual, feedback_sample) =
            Ym2151::algorithm_output(phase, level, algorithm as u8, 0, [0; 2], None);
        assert_eq!(actual, expected.clamp(-4 * 8168, 4 * 8168));
        assert_eq!(feedback_sample, op0);
    }
}

#[test]
fn feedback_uses_two_sample_history_and_rejects_invalid_saved_history() {
    let phase = [3_311_019, 0, 0, 0];
    let level = [65_536, 0, 0, 0];
    let (_, first) = Ym2151::algorithm_output(phase, level, 7, 7, [0; 2], None);
    let (_, second) = Ym2151::algorithm_output(phase, level, 7, 7, [0, first], None);
    assert_ne!(first, second);

    let mut ym = configured_voice(0x4C);
    ym.write(0x20, 0xFF);
    ym.generate_samples(32);
    assert!(ym.feedback_history[0].iter().any(|sample| *sample != 0));
    let encoded = encode(&ym);
    let decoded = decode(&encoded);
    ym.validate_state(&decoded).unwrap();
    assert_eq!(decoded.feedback_history, ym.feedback_history);

    let mut invalid = decoded;
    invalid.feedback_history[0][0] = 20_000;
    assert!(
        ym.validate_state(&invalid)
            .unwrap_err()
            .contains("feedback sample")
    );
}

#[test]
fn timer_a_sets_status_and_irq_until_control_clears_it() {
    let mut ym = Ym2151::new(44_100);
    ym.write(0x10, 0xFF);
    ym.write(0x11, 0x03);
    ym.write(0x14, TIMER_A_LOAD | TIMER_A_ENABLE);

    ym.advance_cycles(63);
    assert_eq!(ym.read_status(), 0);
    ym.advance_cycles(1);
    assert_eq!(ym.read_status(), TIMER_A_STATUS);
    assert!(ym.irq_active());
    assert_eq!(ym.irq_assertion_count(), 1);

    ym.write(0x14, TIMER_A_LOAD | TIMER_A_ENABLE | TIMER_A_CLEAR);
    assert_eq!(ym.read_status(), 0);
    assert!(!ym.irq_active());
}

#[test]
fn timer_b_period_and_irq_enable_follow_real_control_bits() {
    let mut ym = Ym2151::new(44_100);
    ym.write(0x12, 0xFF);
    ym.write(0x14, TIMER_B_LOAD);
    ym.advance_cycles(1024);
    assert_eq!(ym.read_status(), 0);

    ym.write(0x14, TIMER_B_LOAD | TIMER_B_ENABLE);
    ym.advance_cycles(1024);
    assert_eq!(ym.read_status(), TIMER_B_STATUS);
    assert_eq!(ym.irq_assertion_count(), 1);
}

#[test]
fn validation_rejects_noncanonical_timer_and_operator_state() {
    let ym = Ym2151::new(44_100);

    let mut invalid_timer = ym.clone();
    invalid_timer.timer_a_running = true;
    invalid_timer.timer_a_remaining = 1;
    assert!(
        ym.validate_state(&invalid_timer)
            .unwrap_err()
            .contains("timer A")
    );

    let mut invalid_stage = ym.clone();
    invalid_stage.envelope_stage[0] = ENVELOPE_ATTACK;
    assert!(
        ym.validate_state(&invalid_stage)
            .unwrap_err()
            .contains("keyed-on envelope stage")
    );
}

#[test]
fn clone_and_serde_preserve_timer_key_and_audio_progress() {
    let mut ym = configured_voice(0x4C);
    ym.write(0x10, 0xFF);
    ym.write(0x11, 0x03);
    ym.write(0x14, TIMER_A_LOAD | TIMER_A_ENABLE);
    ym.advance_cycles(17);
    ym.generate_samples(32);

    let encoded = encode(&ym);
    let decoded = decode(&encoded);

    ym.validate_state(&decoded).unwrap();
    assert_eq!(encode(&ym.clone()), encoded);
    assert_eq!(encode(&decoded), encoded);
}

#[test]
fn silent_and_zero_length_rendering_are_stable() {
    let mut ym = Ym2151::new(44_100);
    assert!(ym.generate_samples(0).is_empty());
    assert!(
        ym.generate_samples(32)
            .iter()
            .all(|sample| sample.to_bits() == 0)
    );
}

#[test]
fn register_readback_returns_last_written_value() {
    let mut ym = Ym2151::new(44_100);
    ym.write(0x28, 0x4c);
    assert_eq!(ym.register(0x28), 0x4c);
    assert_eq!(ym.register(0x20), 0xc0);
}

#[test]
fn chip_clock_scales_pitch_and_is_part_of_validated_state() {
    let standard = measured_frequency(&mut single_carrier(YM2151_CLOCK_HZ, 0x4C));
    let system16 = measured_frequency(&mut single_carrier(4_000_000, 0x4C));
    let expected = 4_000_000.0 / YM2151_CLOCK_HZ as f32;
    assert!((system16 / standard - expected).abs() < 1.0e-3);

    let error = Ym2151::new(44_100).validate_state(&Ym2151::with_clock(44_100, 4_000_000));
    assert!(error.unwrap_err().contains("chip clock"));
    let error = Ym2151::new(44_100).validate_state(&Ym2151::new(48_000));
    assert!(error.unwrap_err().contains("sample rate"));
}

#[test]
fn validation_rejects_out_of_range_operator_phase() {
    let ym = Ym2151::new(44_100);
    let mut invalid = ym.clone();
    invalid.phase[0] = crate::tables::PHASE_PERIOD;
    assert!(
        ym.validate_state(&invalid)
            .unwrap_err()
            .contains("operator 0")
    );
}

// Expected values in the tests below were measured on the real ymfm YM2151
// (aaronsgiles/ymfm, driven with the same register writes; box-only
// reference programs are kept with the delivery evidence).

/// Channel 0 operator M1 alone: algorithm 7, both outputs, 0 dB, fastest
/// attack, no decay, keyed on.
fn single_carrier(clock_hz: u32, key_code: u8) -> Ym2151 {
    let mut ym = Ym2151::with_clock(44_100, clock_hz);
    ym.write(0x20, 0xC7);
    ym.write(0x28, key_code);
    ym.write(0x40, 0x01);
    ym.write(0x60, 0x00);
    ym.write(0x80, 0x1F);
    ym.write(0xE0, 0x0F);
    ym
}

/// Rising zero crossings over one second after 0.1 s of settling, with
/// linear interpolation between samples.
fn measured_frequency(ym: &mut Ym2151) -> f32 {
    ym.write(0x08, 0x08);
    ym.generate_samples(4410);
    let samples = ym.generate_samples(44_100);
    let crossings: Vec<f32> = samples
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0] < 0.0 && pair[1] >= 0.0)
        .map(|(index, pair)| index as f32 + pair[0] / (pair[0] - pair[1]))
        .collect();
    let span = crossings.last().unwrap() - crossings.first().unwrap();
    (crossings.len() - 1) as f32 * 44_100.0 / span
}

fn assert_close(actual: f32, expected: f32, tolerance: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= expected * tolerance,
        "{what}: {actual}, expected {expected}"
    );
}

mod ymfm_reference;
mod stereo_tests;
