//! Board audio output: route gains, the N7751 DAC path and YM2151 timing
//! within the frame.

use super::tests::{board, board_with_n7751};
use super::*;
use crate::media::System16SoundBanking;

/// N7751 program: a square wave on the port 1 DAC, 207 machine cycles per
/// half period (400 kHz / 414 ~= 966 Hz).
const N7751_SQUARE_WAVE: [u8; 9] = [
    0x27, // 000: CLR A
    0x39, // 001: OUTL P1,A
    0xba, 0x64, // 002: MOV R2,#100
    0xea, 0x04, // 004: DJNZ R2,004h
    0x37, // 006: CPL A
    0x04, 0x01, // 007: JMP 001h
];

/// 16A Z80 program: YM2151 register 0x1B = `ct_pins`, then HALT.
fn system16a_ct_program(ct_pins: u8) -> Vec<u8> {
    vec![
        0x31, 0x00, 0x00, // LD SP,0000h
        0x3e, 0x1b, // LD A,1Bh
        0xd3, 0x00, // OUT (00h),A   ; YM2151 address
        0x3e, ct_pins, // LD A,ct_pins
        0xd3, 0x01, // OUT (01h),A   ; YM2151 data: CT2/CT1 in D7/D6
        0x76, // HALT
        0x18, 0xfd, // JR -3 (HALT)
    ]
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
}

#[test]
fn system16a_n7751_dac_is_mixed_at_the_mame_route_gain() {
    // CT1 high (running), CT2 high (/INT released).
    let mut board = board_with_n7751(
        System16BoardFamily::System16A,
        System16SoundBanking::Fixed,
        0x2_0000,
        &system16a_ct_program(0xc0),
        &N7751_SQUARE_WAVE,
    );
    let mut total_samples = 0;
    for _ in 0..60 {
        board.run_frame();
        total_samples += board.audio_samples().len();
    }
    assert!(board.fault().is_none());
    assert_eq!(total_samples, SYSTEM16_AUDIO_SAMPLE_RATE as usize);
    // A full-scale DAC square wave, DC-blocked, at MAME `segas16a.cpp`'s DAC
    // route of 0.4 (the YM2151 is silent here).
    let level = rms(board.audio_samples());
    assert!((level - 0.4).abs() < 0.05, "rms {level}");
    let peak = board
        .audio_samples()
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(peak <= 1.0);
    // The DAC stream is produced in MCU time: at most a sample or two waits
    // for the next frame, so audio never drifts from video.
    assert!(board.bus.n7751.as_ref().unwrap().pending_samples() <= 2);
}

#[test]
fn system16a_ct1_low_holds_the_n7751_in_reset_and_its_dac_level() {
    // CT1 low (reset held), CT2 high.
    let mut board = board_with_n7751(
        System16BoardFamily::System16A,
        System16SoundBanking::Fixed,
        0x2_0000,
        &system16a_ct_program(0x80),
        &N7751_SQUARE_WAVE,
    );
    // The MCU wrote the DAC before the Z80 pulled CT1 low; the held MCU
    // stops and leaves that level on port 1 (MAME only resets it on release),
    // so the output holds still at that level.
    for _ in 0..10 {
        board.run_frame();
    }
    let held_dac = board.n7751_dac().unwrap();
    for _ in 0..20 {
        board.run_frame();
    }
    assert_eq!(board.n7751_dac(), Some(held_dac));
    let held_level = (f32::from(held_dac) / 128.0 - 1.0) * 0.4;
    assert!(
        board
            .audio_samples()
            .iter()
            .all(|sample| *sample == held_level)
    );
}

/// N7751 program that parks the DAC at its midpoint, as shinobi's does
/// right after reset.
const N7751_PARK_AT_MIDPOINT: [u8; 5] = [
    0x23, 0x80, // 000: MOV A,#80h
    0x39, //       002: OUTL P1,A
    0x04, 0x03, // 003: JMP 003h
];

#[test]
fn system16a_power_on_dac_step_to_midpoint_leaves_silence_without_a_thump() {
    // MAME: the MCU reset drives port 1 to 0xFF, the program writes 0x80
    // (0.0) four machine cycles (10 us) later, and the DAC reaches the
    // speaker unfiltered: only the first output sample carries the 0xFF blip.
    let mut board = board_with_n7751(
        System16BoardFamily::System16A,
        System16SoundBanking::Fixed,
        0x2_0000,
        &[0x76], // HALT
        &N7751_PARK_AT_MIDPOINT,
    );
    board.run_frame();
    let samples = board.audio_samples();
    assert!(samples[0] > 0.0 && samples[0] < 0.4, "{}", samples[0]);
    assert!(samples[1..].iter().all(|sample| *sample == 0.0));
}

#[test]
fn ym2151_full_scale_carrier_is_mixed_at_the_mame_route_gain() {
    let mut board = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &[0x76], // HALT
    );
    // Channel 0: both outputs, algorithm 7, no feedback; operator M1 alone
    // at 0 dB with the fastest attack and no decay, keyed on.
    board.bus.ym.write(0x20, 0xc7);
    board.bus.ym.write(0x28, 0x4a);
    board.bus.ym.write(0x40, 0x01);
    board.bus.ym.write(0x60, 0x00);
    board.bus.ym.write(0x80, 0x1f);
    board.bus.ym.write(0x08, 0x08);
    for _ in 0..10 {
        board.run_frame();
    }
    // ymfm puts a full carrier at 8191/32768 on each of its two outputs;
    // MAME `segas16b.cpp` routes both to the mono speaker at 0.43, so the
    // sine peaks at 0.43 * 0.5 and its RMS is that over sqrt(2).
    let expected = 0.43 * 2.0 * (8191.0 / 32768.0) / std::f32::consts::SQRT_2;
    let level = rms(board.audio_samples());
    assert!(
        (level - expected).abs() < 0.01,
        "rms {level}, expected {expected}"
    );
}

#[test]
fn ym2151_write_mid_frame_changes_only_the_samples_after_its_position() {
    // Voice set up before the frame; the Z80 keys it on at T-state 40189:
    // 35 (setup) + 11 * 3346 + 3341 (C = 12 outer loops of B = 256 DJNZ)
    // + 7 (LD A) before the OUT starts.
    let program = [
        0x31, 0x00, 0x00, // 0000: LD SP,0000h      10
        0x3e, 0x08, //       0003: LD A,08h          7
        0xd3, 0x00, //       0005: OUT (00h),A      11  ; YM2151 address: key on
        0x0e, 0x0c, //       0007: LD C,12           7
        0x06, 0x00, //       0009: LD B,0            7
        0x10, 0xfe, //       000B: DJNZ 000Bh       13 * 255 + 8
        0x0d, //             000D: DEC C             4
        0x20, 0xf9, //       000E: JR NZ,0009h      12 / 7
        0x3e, 0x08, //       0010: LD A,08h          7  ; channel 0, M1
        0xd3, 0x01, //       0012: OUT (01h),A      11
        0x76, //             0014: HALT
        0x18, 0xfd, //       0015: JR -3
    ];
    let mut board = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &program,
    );
    board.bus.ym.write(0x20, 0xc7);
    board.bus.ym.write(0x28, 0x4a);
    board.bus.ym.write(0x40, 0x01);
    board.bus.ym.write(0x60, 0x00);
    board.bus.ym.write(0x80, 0x1f);

    board.run_frame();

    // First 16B frame: 83258 T-states and 734 samples, so the write lands at
    // sample 40189 * 734 / 83258 = 354.
    let samples = board.audio_samples();
    assert_eq!(samples.len(), 734);
    assert!(samples[..354].iter().all(|sample| *sample == 0.0));
    assert_ne!(samples[354], 0.0);
    assert!(rms(&samples[354..]) > 0.05);
}
