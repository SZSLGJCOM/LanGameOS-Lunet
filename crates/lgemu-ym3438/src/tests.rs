//! Expectations derived from ymfm (`ymfm_opn.cpp` / `ymfm_fm.ipp`) as used
//! by MAME `ym3438_device`.
use super::*;

fn reg(chip: &mut Ym3438, address: u8, data: u8) {
    chip.write(0, address);
    chip.write(1, data);
}

#[test]
fn power_on_status_is_clear_and_output_silent() {
    let mut chip = Ym3438::new();
    assert_eq!(chip.read(0), 0);
    assert!(!chip.irq());
    assert_eq!(chip.generate(), (0, 0));
}

#[test]
fn data_write_sets_busy_for_32_prescaled_clocks() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0x30, 0x01);
    assert_eq!(chip.read(0) & STATUS_BUSY, STATUS_BUSY);
    chip.generate();
    assert_eq!(chip.read(0) & STATUS_BUSY, STATUS_BUSY, "192 > 144 clocks");
    chip.generate();
    assert_eq!(chip.read(0) & STATUS_BUSY, 0);
}

#[test]
fn timer_a_expires_after_1024_minus_value_samples_and_raises_irq() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0x24, 0xff);
    reg(&mut chip, 0x25, 0x02); // A = 1022 -> 2 samples
    reg(&mut chip, 0x27, 0x05); // load + enable A
    chip.generate();
    assert_eq!(chip.read(0) & STATUS_TIMER_A, 0);
    chip.generate();
    assert_eq!(chip.read(0) & STATUS_TIMER_A, STATUS_TIMER_A);
    assert!(chip.irq());
    reg(&mut chip, 0x27, 0x15); // reset A, keep running
    assert_eq!(chip.read(0) & STATUS_TIMER_A, 0);
}

#[test]
fn timer_b_counts_sixteen_samples_per_step_and_needs_enable_to_flag() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0x26, 0xff); // 16 * 1 samples
    reg(&mut chip, 0x27, 0x02); // load only
    for _ in 0..40 {
        chip.generate();
    }
    assert_eq!(chip.read(0) & STATUS_TIMER_B, 0);
    reg(&mut chip, 0x27, 0x0a); // load + enable (still running, period kept)
    let mut fired_at = None;
    for sample in 1..=16 {
        chip.generate();
        if fired_at.is_none() && chip.read(0) & STATUS_TIMER_B != 0 {
            fired_at = Some(sample);
        }
    }
    assert!(fired_at.is_some(), "timer B reloads every 16 samples");
}

#[test]
fn frequency_high_byte_is_latched_until_low_byte_write() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0xa4, 0x22);
    assert_eq!(chip.regs.ch_block_freq(0), 0);
    reg(&mut chip, 0xa0, 0x69);
    assert_eq!(chip.regs.ch_block_freq(0), 0x2269);
}

#[test]
fn key_on_with_max_attack_rate_jumps_to_zero_attenuation() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0x50, 0x1f); // ch0 op1 AR=31
    reg(&mut chip, 0x28, 0x10); // ch0 op1 on
    chip.generate();
    assert_eq!(chip.operator_envelope(0), (op::EG_ATTACK, 0));
    reg(&mut chip, 0x28, 0x00);
    chip.generate();
    assert_eq!(chip.operator_envelope(0).0, op::EG_RELEASE);
}

#[test]
fn keyed_carrier_produces_sound_only_on_enabled_pan_side() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0xb0, 0x07); // algorithm 7: all carriers
    reg(&mut chip, 0xb4, 0x80); // left only
    reg(&mut chip, 0x3c, 0x01); // op4 (slot offset 12) MUL=1
    reg(&mut chip, 0x4c, 0x00); // TL 0
    reg(&mut chip, 0x5c, 0x1f); // AR 31
    reg(&mut chip, 0xa4, 0x22);
    reg(&mut chip, 0xa0, 0x69);
    reg(&mut chip, 0x28, 0x80); // ch0 op4 on
    let mut peak = 0;
    for _ in 0..200 {
        let (l, r) = chip.generate();
        assert_eq!(r, 0);
        peak = peak.max(l.abs());
    }
    assert!(peak > 1000, "carrier at TL0 should be loud, got {peak}");
    assert!(peak <= 256 * 128 / 6 + 1, "single channel is clipped to 256 before scaling");
}

#[test]
fn dac_replaces_channel_six_with_nine_bit_signed_sample() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0x2b, 0x80);
    reg(&mut chip, 0x2a, 0xff);
    assert_eq!(chip.generate(), (254 * 128 / 6, 254 * 128 / 6));
    reg(&mut chip, 0x2a, 0x00);
    assert_eq!(chip.generate(), (-256 * 128 / 6, -256 * 128 / 6));
}
/// Hand-derived from ymfm: block 4 / fnum 0x269, MUL 1 (x2 / 2), DT 0 ->
/// phase_step = ((0x269 << 1) << 4 >> 2) = 4936 per sample. Key-on resets
/// phase, so sample 1 reads phase 4936 >> 10 = 4 and sample 2 reads 9.
/// At index 4 the sine table selects power entry 0x2e, giving 7212 before
/// attenuation. Two right shifts by 5 yield 7, scaled to 149 by the mixer.
/// Index 9 selects 0x1a. Shifting 7616 by 4 and then 5 yields 14, scaled to 298.
#[test]
fn first_two_carrier_samples_match_ymfm_derivation() {
    let mut chip = Ym3438::new();
    reg(&mut chip, 0xb0, 0x07);
    reg(&mut chip, 0xb4, 0x80);
    reg(&mut chip, 0x3c, 0x01);
    reg(&mut chip, 0x4c, 0x00);
    reg(&mut chip, 0x5c, 0x1f);
    reg(&mut chip, 0xa4, 0x22);
    reg(&mut chip, 0xa0, 0x69);
    reg(&mut chip, 0x28, 0x80);
    assert_eq!(chip.generate(), (149, 0));
    assert_eq!(chip.generate(), (298, 0));
}