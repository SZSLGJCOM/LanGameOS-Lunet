use super::*;

#[test]
fn persisted_fm_ssg_and_adpcm_continue_across_clock_partitions() {
    const MAX: usize = 128 * 1024;
    let mut source = Ym2610::default();
    for slot in [0, 4, 8, 12] {
        write(&mut source, 0x31 + slot, 1);
        write(&mut source, 0x51 + slot, 31);
        write(&mut source, 0x81 + slot, 15);
    }
    for (reg, value) in [
        (0xa5, 0x24),
        (0xa1, 0x10),
        (0xb1, 7),
        (0xb5, 0x80),
        (0x28, 0xf1),
        (0, 60),
        (7, 0x3e),
        (8, 15),
        (0x101, 63),
        (0x108, 0x9f),
        (0x100, 1),
        (0x11, 0x40),
        (0x19, 255),
        (0x1a, 255),
        (0x1b, 255),
        (0x10, 0x90),
    ] {
        write(&mut source, reg, value);
    }
    let rom = vec![0x17; 256];
    source.advance(19_237, &rom, &rom);
    assert!(source.valid_state());
    let bytes = langameos_codec::serde_bridge::encode_bounded::<MAX, _>(&source, MAX).unwrap();
    let mut restored: Ym2610 =
        langameos_codec::serde_bridge::decode_exact_bounded::<MAX, _>(&bytes, MAX).unwrap();
    assert!(restored.valid_state());
    source.advance(80_000, &rom, &rom);
    for _ in 0..800 {
        restored.advance(100, &rom, &rom);
    }
    let pcm = source.drain();
    assert!(pcm.iter().any(|v| *v != 0.0));
    assert_eq!(pcm, restored.drain());
    assert!(source.valid_state());
    restored.address = 512;
    assert!(!restored.valid_state());
    restored = source.clone();
    restored.sample_phase = MASTER_CLOCK;
    assert!(!restored.valid_state());
    restored = source.clone();
    restored.pending.push_back(f32::NAN);
    restored.pending.push_back(0.0);
    assert!(!restored.valid_state());
}
fn write(chip: &mut Ym2610, reg: usize, value: u8) {
    let port = if reg >= 256 { 2 } else { 0 };
    chip.write(port, reg as u8);
    chip.write(port + 1, value);
}
#[test]
fn timer_irq_requires_enable_and_reset_clears_it() {
    let mut chip = Ym2610::default();
    write(&mut chip, 0x24, 255);
    write(&mut chip, 0x25, 3);
    write(&mut chip, 0x27, 5);
    chip.advance(143, &[], &[]);
    assert!(!chip.irq());
    chip.advance(1, &[], &[]);
    assert!(chip.irq());
    write(&mut chip, 0x27, 0x10);
    assert!(!chip.irq());
}
#[test]
fn ssg_registers_generate_clocked_pcm_and_keep_exact_sample_count() {
    let mut chip = Ym2610::default();
    write(&mut chip, 0, 60);
    write(&mut chip, 7, 0x3e);
    write(&mut chip, 8, 15);
    chip.advance(80_000, &[], &[]);
    let samples = chip.drain();
    assert_eq!(samples.len(), 882);
    assert!(samples.iter().any(|v| *v > 0.0));
    // The 2 kHz SSG square is low enough to pass the anti-alias filter, but
    // the biquad no longer emits exact zeros at the edges.
    assert!(samples.iter().any(|v| v.abs() < 0.05));
    assert!(
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .all(|pair| pair[0] == pair[1])
    );
    assert!(chip.drain().is_empty());
}
#[test]
fn adpcm_rom_drives_left_only_output_and_end_flag() {
    let mut chip = Ym2610::default();
    write(&mut chip, 0x101, 63);
    write(&mut chip, 0x108, 0x9f);
    write(&mut chip, 0x100, 1);
    chip.advance(240_000, &vec![0x17; 256], &[]);
    let samples = chip.drain();
    assert!(samples.as_chunks::<2>().0.iter().any(|p| p[0] != 0.0));
    assert!(samples.as_chunks::<2>().0.iter().all(|p| p[1] == 0.0));
    assert_eq!(chip.read(2) & 1, 1);
    write(&mut chip, 0x1c, 1);
    assert_eq!(chip.read(2) & 1, 0);
}
#[test]
fn fm_key_on_produces_signal_and_release_reaches_silence() {
    let mut chip = Ym2610::default();
    for slot in [0, 4, 8, 12] {
        write(&mut chip, 0x31 + slot, 1);
        write(&mut chip, 0x51 + slot, 31);
        write(&mut chip, 0x81 + slot, 15);
    }
    write(&mut chip, 0xa5, 0x24);
    write(&mut chip, 0xa1, 0x10);
    write(&mut chip, 0xb1, 7);
    write(&mut chip, 0xb5, 0x80);
    write(&mut chip, 0x28, 0xf1);
    chip.advance(80_000, &[], &[]);
    let on = chip.drain();
    assert!(on.as_chunks::<2>().0.iter().any(|p| p[0].abs() > 0.01));
    assert!(on.as_chunks::<2>().0.iter().all(|p| p[1] == 0.0));
    write(&mut chip, 0x28, 1);
    chip.advance(4_000_000, &[], &[]);
    assert!(
        chip.drain()
            .iter()
            .rev()
            .take(100)
            .all(|v| v.abs() < 0.0001)
    );
}
#[test]
fn clock_partition_does_not_change_output() {
    let mut whole = Ym2610::default();
    write(&mut whole, 0, 37);
    write(&mut whole, 7, 0x3e);
    write(&mut whole, 8, 15);
    let mut chunks = whole.clone();
    whole.advance(80_000, &[], &[]);
    for _ in 0..800 {
        chunks.advance(100, &[], &[]);
    }
    assert_eq!(whole.drain(), chunks.drain());
}

#[test]
fn delta_t_uses_its_own_rom_and_execute_clear_stops_output() {
    let mut chip = Ym2610::default();
    write(&mut chip, 0x11, 0x40);
    write(&mut chip, 0x19, 255);
    write(&mut chip, 0x1a, 255);
    write(&mut chip, 0x1b, 255);
    write(&mut chip, 0x10, 0x90); // execute and repeat
    chip.advance(80_000, &[0; 256], &[0x17; 256]);
    let playing = chip.drain();
    assert!(
        playing
            .as_chunks::<2>()
            .0
            .iter()
            .any(|frame| frame[1] != 0.0)
    );
    assert!(
        playing
            .as_chunks::<2>()
            .0
            .iter()
            .all(|frame| frame[0] == 0.0)
    );
    write(&mut chip, 0x10, 0);
    chip.advance(80_000, &[0; 256], &[0x17; 256]);
    assert!(
        chip.drain()
            .iter()
            .rev()
            .take(100)
            .all(|sample| *sample == 0.0)
    );
}

/// MAME ymfm OPN envelope: the generator ticks once per three FM samples
/// (ymfm_fm.ipp:1306-1309, EG_CLOCK_DIVIDER 3) and attack steps are integer
/// `att += (~att * increment) >> 4` with the increment from
/// `s_increment_table` (ymfm_fm.ipp:145-166, 675-717). Attack rate 24 gives
/// effective rate 48 (ymfm_opn.cpp:339), increment 1 on every tick.
#[test]
fn fm_attack_follows_ymfm_integer_envelope_steps() {
    let mut regs = [0u8; 512];
    regs[0x51] = 24;
    regs[0xb1] = 7;
    let mut fm = fm::Fm::default();
    fm.key(0x11);
    let mut levels = Vec::new();
    for _ in 0..40 {
        fm.clock(&regs);
        levels.push(fm.attenuation(1, 0));
    }
    let mut runs: Vec<(f64, usize)> = Vec::new();
    for level in levels.into_iter().filter(|level| *level != 1023.0) {
        match runs.last_mut() {
            Some((value, count)) if *value == level => *count += 1,
            _ => runs.push((level, 1)),
        }
    }
    let values: Vec<f64> = runs.iter().map(|(value, _)| *value).collect();
    assert_eq!(&values[..4], &[959.0, 899.0, 842.0, 789.0]);
    assert!(runs[1..4].iter().all(|(_, count)| *count == 3));
}

/// Channel 1 / operator 1 register set for the SSG-EG cases: instant attack
/// (AR 31 -> rate 62, attenuation forced to 0 in start_attack,
/// ymfm_fm.ipp:552-553), D1R 24 (effective rate 48, increment 1 on every EG
/// tick, ymfm_fm.ipp:161), SL 15 and SSG-EG enabled in the given mode
/// (register 0x90 bit 3 / bits 0-2, ymfm_opn.h:231-232).
fn ssg_eg_regs(mode: u8) -> [u8; 512] {
    let mut regs = [0u8; 512];
    regs[0x51] = 31;
    regs[0x61] = 24;
    regs[0x81] = 0xf0;
    regs[0x91] = 0x08 | mode;
    regs[0xb1] = 7;
    regs
}

fn attenuation_trace(regs: &[u8; 512], clocks: usize) -> Vec<f64> {
    let mut fm = fm::Fm::default();
    fm.key(0x11);
    (0..clocks)
        .map(|_| {
            fm.clock(regs);
            fm.attenuation(1, 0)
        })
        .collect()
}

/// With SSG-EG enabled, decay below 0x200 advances at 4x the increment
/// (ymfm_fm.ipp:724-726), once per EG tick (every 3 FM samples,
/// ymfm_fm.ipp:1306-1309, ymfm_opn.h:123).
#[test]
fn fm_ssg_eg_decay_steps_four_times_the_increment() {
    let trace = attenuation_trace(&ssg_eg_regs(0), 40);
    let mut values: Vec<f64> = Vec::new();
    for level in trace.into_iter().filter(|level| *level != 0.0) {
        if values.last() != Some(&level) {
            values.push(level);
        }
    }
    assert_eq!(&values[..4], &[4.0, 8.0, 12.0, 16.0]);
}

/// SSG-EG mode 0 (repeat): once attenuation crosses 0x200 the decay restarts
/// the attack (ymfm_fm.ipp:619-623, 650-656); AR 31 snaps it back to 0
/// (ymfm_fm.ipp:552-553). 128 EG ticks x 3 samples reach 0x200.
#[test]
fn fm_ssg_eg_repeat_mode_restarts_attack_after_midpoint() {
    let trace = attenuation_trace(&ssg_eg_regs(0), 600);
    let crossed = trace
        .iter()
        .position(|level| *level >= 512.0)
        .expect("SSG-EG decay must reach 0x200 within 600 FM samples");
    assert!(crossed <= 400, "crossed 0x200 at sample {crossed}");
    assert!(trace[crossed..].contains(&0.0));
    assert!(trace.iter().all(|level| *level <= 516.0));
}

/// OPNB LFO AM: on the first samples after reset the LFO counter's AM field
/// is 0 and is inverted to 0x3f (ymfm_opn.cpp:216-234); AMS 3 gives shift 0
/// so the offset is 0x3f << 1 = 126 (ymfm_opn.cpp:258, 267), added to the
/// operator attenuation when 0x60 bit 7 is set (ymfm_fm.ipp:777-778,
/// ymfm_opn.h:194-195, 217, 227). 64 attenuation units halve the output, so
/// the AM-on/AM-off output ratio is 2^(-126/64).
#[test]
fn fm_lfo_am_attenuates_by_126_units_at_lfo_start() {
    let mut regs = [0u8; 512];
    regs[0x51] = 31;
    regs[0x81] = 0x00;
    regs[0xa1] = 0x80;
    regs[0xa5] = 0x22;
    regs[0xb1] = 7;
    regs[0xb5] = 0xc0;
    let mut am = regs;
    am[0x22] = 0x0f;
    am[0x61] = 0x80;
    am[0xb5] = 0xf0;
    let (mut plain_fm, mut am_fm) = (fm::Fm::default(), fm::Fm::default());
    plain_fm.key(0x11);
    am_fm.key(0x11);
    let expected = 2.0_f64.powf(-126.0 / 64.0);
    let mut checked = 0;
    for _ in 0..6 {
        let plain = f64::from(plain_fm.clock(&regs)[0]);
        let modulated = f64::from(am_fm.clock(&am)[0]);
        if plain.abs() > 1e-6 {
            let ratio = modulated / plain;
            assert!(
                (ratio - expected).abs() < 0.01,
                "ratio {ratio}, expected {expected}"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no audible samples to compare");
}

/// Phase after `clocks` FM samples for every slot of `channel`.
fn phases_after(regs: &[u8; 512], channel: usize, clocks: u32) -> [u32; 4] {
    let mut fm = fm::Fm::default();
    for _ in 0..clocks {
        fm.clock(regs);
    }
    [0, 1, 2, 3].map(|slot| fm.phase(channel, slot))
}

/// Block/fnum 0x226a: fnum 0x26a, block 4, keycode 16, base step
/// ((0x26a << 1) << 4) >> 2 = 4944 (ymfm_opn.cpp compute_phase_step).
/// ymfm `s_detune_adjustment[16]` = {0, 2, 5, 8} (ymfm_fm.ipp detune_adjustment):
/// DT 3 adds 8, DT 5 (bit 2 = negative, index 1) subtracts 2, MUL 1 keeps the step.
#[test]
fn fm_detune_adds_ymfm_keycode_table_offset_to_phase_step() {
    let mut regs = [0u8; 512];
    regs[0xa5] = 0x22;
    regs[0xa1] = 0x6a;
    regs[0x31] = 0x31; // slot 1: DT 3, MUL 1
    regs[0x39] = 0x51; // slot 2: DT 5, MUL 1
    regs[0x35] = 0x01; // slot 3: DT 0, MUL 1
    regs[0x3d] = 0x71; // slot 4: DT 7 (index 3, negative), MUL 1
    let steps = [4944 + 8, 4944 - 2, 4944, 4944 - 8];
    assert_eq!(
        phases_after(&regs, 1, 10),
        steps.map(|step: u32| (10 * step) << 12)
    );
}

/// Register 0x27 bits 6-7 non-zero select per-operator frequencies on channel 3
/// (choffs 2): slot 1 uses 0xad/0xa9, slot 2 0xae/0xaa, slot 3 0xac/0xa8 and
/// slot 4 the channel's 0xa6/0xa2 (ymfm_opn.cpp cache_operator_data, opn.h
/// multi_block_freq). Port-1 channel 6 never uses them.
#[test]
fn fm_channel3_special_mode_uses_per_operator_block_frequencies() {
    let mut regs = [0u8; 512];
    for (high, low) in [(0xa6, 0xa2), (0x1a6, 0x1a2)] {
        regs[high] = 0x22;
        regs[low] = 0x6a;
    }
    (regs[0xad], regs[0xa9]) = (0x1a, 0x00); // fnum 0x200 block 3 -> 2048
    (regs[0xae], regs[0xaa]) = (0x0c, 0x80); // fnum 0x480 block 1 -> 1152
    (regs[0xac], regs[0xa8]) = (0x2c, 0x40); // fnum 0x440 block 5 -> 17408
    for offset in [0x32, 0x3a, 0x36, 0x3e, 0x132, 0x13a, 0x136, 0x13e] {
        regs[offset] = 0x01;
    }
    let normal = [4944u32; 4].map(|step| (4 * step) << 12);
    assert_eq!(phases_after(&regs, 2, 4), normal);
    regs[0x27] = 0x40;
    assert_eq!(
        phases_after(&regs, 2, 4),
        [2048u32, 1152, 17408, 4944].map(|step| (4 * step) << 12)
    );
    assert_eq!(phases_after(&regs, 5, 4), normal);
}
/// ymfm `opn_registers_base::write`: 0xa4-0xa6 / 0xac-0xae only latch (low 6 bits, in the
/// spare 0xb8 / 0xb9 slots); the 0xa0 / 0xa8 write stores the low byte and applies the latch.
#[test]
fn fm_frequency_high_byte_latches_until_the_low_byte_write() {
    let mut chip = Ym2610::default();
    write(&mut chip, 0xa5, 0xe4);
    assert_eq!(chip.debug_registers()[0xa5], 0);
    write(&mut chip, 0xa1, 0x10);
    assert_eq!(chip.debug_registers()[0xa5], 0x24);
    assert_eq!(chip.debug_registers()[0xa1], 0x10);
    // A second low write re-applies the same latch.
    write(&mut chip, 0xa2, 0x33);
    assert_eq!(chip.debug_registers()[0xa6], 0x24);
    // Channel-3 special registers share their own latch; bank 1 has separate latches.
    write(&mut chip, 0xad, 0x15);
    write(&mut chip, 0x1a5, 0x11);
    write(&mut chip, 0xa9, 0x01);
    write(&mut chip, 0x1a1, 0x02);
    assert_eq!(chip.debug_registers()[0xad], 0x15);
    assert_eq!(chip.debug_registers()[0x1a5], 0x11);
    // xx3 / xx7 and the latch slots themselves ignore writes.
    write(&mut chip, 0xa3, 0x77);
    write(&mut chip, 0xa7, 0x77);
    write(&mut chip, 0xb9, 0x77);
    assert_eq!(chip.debug_registers()[0xa3], 0);
    assert_eq!(chip.debug_registers()[0xa7], 0);
    assert_eq!(chip.debug_registers()[0xb8], 0x24);
    assert_eq!(chip.debug_registers()[0xb9], 0x15);
}

#[test]
fn fm_operator_uses_ymfm_log_sin_and_power_tables() {
    // abs_sin_attenuation: quarter-wave table mirrored by bit 8, sign in bit 15 from bit 9.
    assert_eq!(fm::waveform(0), 0x859);
    assert_eq!(fm::waveform(0xff), 0);
    assert_eq!(fm::waveform(0x100), 0);
    assert_eq!(fm::waveform(0x1ff), 0x859);
    assert_eq!(fm::waveform(0x200), 0x8859);
    assert_eq!(fm::waveform(0x2ff), 0x8000);
    // attenuation_to_volume: 13-bit linear volume, halving per 0x100.
    assert_eq!(fm::attenuation_to_volume(0), (0x3fa | 0x400) << 2);
    assert_eq!(
        fm::attenuation_to_volume(0x100),
        ((0x3fa | 0x400) << 2) >> 1
    );
    assert_eq!(fm::attenuation_to_volume(0xff), 0x400 << 2);
    // Entry 0x55 is X(0x257) = 0x195c.
    assert_eq!(fm::attenuation_to_volume(0x855), 0x195c >> 8);
    assert_eq!(fm::attenuation_to_volume(0x1855), 0);
}

/// ymfm `fm_channel::clock` shifts `m_feedback[1]` into `[0]` and the last operator-1 value
/// into `[1]`; `output_4op` modulates operator 1 by their sum >> (10 - feedback).
#[test]
fn fm_feedback_averages_the_last_two_operator_one_outputs() {
    let mut chip = Ym2610::default();
    for slot in [0, 4, 8, 12] {
        write(&mut chip, 0x31 + slot, 1);
        write(&mut chip, 0x51 + slot, 31);
        write(&mut chip, 0x81 + slot, 15);
    }
    write(&mut chip, 0xa5, 0x24);
    write(&mut chip, 0xa1, 0x10);
    write(&mut chip, 0xb1, 0x38 | 7);
    write(&mut chip, 0xb5, 0xc0);
    write(&mut chip, 0x28, 0xf1);
    let mut nonzero = false;
    for _ in 0..400 {
        let [_, old1, old_in] = chip.fm.feedback_history(1);
        let _ = chip.fm.clock(&chip.regs);
        let [new0, new1, _] = chip.fm.feedback_history(1);
        assert_eq!((new0, new1), (old1, old_in));
        nonzero |= new1 != 0;
        assert!(chip.fm.valid_state());
    }
    assert!(nonzero);
    // Feedback 0 vs 7 changes operator 1's output stream.
    let mut plain = chip.clone();
    plain.regs[0xb1] = 7;
    let with_fb: Vec<_> = (0..64).map(|_| chip.fm.clock(&chip.regs)).collect();
    let without: Vec<_> = (0..64).map(|_| plain.fm.clock(&plain.regs)).collect();
    assert_ne!(with_fb, without);
}

#[test]
fn native_nyquist_hold_is_attenuated_before_downsample() {
    let mut chip = Ym2610::default();
    // +1/-1 at the ~55.555 kHz mix rate sits on the native Nyquist. The
    // bilinear Butterworth zero rejects it before 44.1 kHz decimation. The
    // previous zero-order hold would have emitted nearly full-scale aliases.
    for tick in 0..800 {
        let level = if tick % 2 == 0 { 1.0 } else { -1.0 };
        chip.clock_native_held([level, level], 1);
    }
    let samples = chip.drain();
    assert!(samples.len() >= 200);
    assert!(samples.iter().all(|sample| sample.is_finite()));
    let settled = &samples[samples.len().saturating_sub(200)..];
    let peak = settled
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(
        peak < 1e-5,
        "native Nyquist hold leaked through decimation: peak={peak}"
    );
}

#[test]
fn dc_hold_passes_with_unity_gain_and_stays_finite() {
    let mut chip = Ym2610::default();
    chip.clock_native_held([1.0, 1.0], 400);
    let samples = chip.drain();
    assert!(samples.len() >= 40);
    assert!(samples.iter().all(|sample| sample.is_finite()));
    let settled = &samples[samples.len().saturating_sub(40)..];
    for sample in settled {
        assert!((sample - 1.0).abs() < 1e-5, "DC gain drifted: {sample}");
    }
}

#[test]
fn stereo_filter_state_is_independent_and_reset_clears_history() {
    let mut chip = Ym2610::default();
    for tick in 0..400 {
        let left = if tick % 2 == 0 { 1.0 } else { -1.0 };
        chip.clock_native_held([left, 0.5], 1);
    }
    let samples = chip.drain();
    let frames = samples.as_chunks::<2>().0;
    assert!(frames.len() >= 40);
    let settled = &frames[frames.len().saturating_sub(40)..];
    let left_peak = settled
        .iter()
        .fold(0.0_f32, |peak, frame| peak.max(frame[0].abs()));
    assert!(left_peak < 1e-5, "left Nyquist leaked: {left_peak}");
    for frame in settled {
        assert!(frame[0].is_finite() && frame[1].is_finite());
        assert!(
            (frame[1] - 0.5).abs() < 1e-5,
            "right DC was disturbed by the left channel: {}",
            frame[1]
        );
    }

    // Board soft reset replaces the chip with Default, which must drop both
    // pending PCM and biquad history so a later DC step starts from rest.
    chip = Ym2610::default();
    chip.clock_native_held([1.0, 0.0], 2);
    let first = chip.drain();
    assert!(!first.is_empty());
    assert!(first.iter().all(|sample| sample.is_finite()));
    // Two native DC ticks emit the second cascade step (~0.90), not the
    // settled unity gain that residual history would have produced.
    assert!(
        first[0] > 0.2 && first[0] < 0.95,
        "reset did not clear filter history: first={}",
        first[0]
    );
    assert_eq!(first[1], 0.0);
}
