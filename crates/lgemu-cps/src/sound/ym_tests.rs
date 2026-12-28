//! The YM2151 on the CPS-1 sound Z80: its ports, its timer IRQ, and output
//! whose register writes land at the sample matching the Z80's place in the
//! frame.

use super::tests::{
    YM_TIMER_A_LOAD_AND_ENABLE, YM_TIMER_A_STATUS, blank_sound, sound_with_program,
};
use super::*;
use lgemu_ym2151::Ym2151;

const FRAME_SAMPLES: usize = 740;
const FRAME_Z80_CYCLES: u32 = 59_659;
const FRAME_SLICES: u32 = 8;

/// Busy-waits, keys on channel 0 through the F000/F001 ports, then halts.
const KEY_ON_PROGRAM: [u8; 20] = [
    0x0E, 0x09, // 0000 LD C,9                    7
    0x06, 0x00, // 0002 LD B,0                    7 per outer pass
    0x10, 0xFE, // 0004 DJNZ 0004        255*13 + 8 per outer pass
    0x0D, //       0006 DEC C                     4 per outer pass
    0x20, 0xF9, // 0007 JR NZ,0002       8*12 + 7
    0x3E, 0x08, // 0009 LD A,08h                  7
    0x32, 0x00, 0xF0, // 000B LD (F000h),A       13
    0x3E, 0x78, // 000E LD A,78h                  7
    0x32, 0x01, 0xF0, // 0010 LD (F001h),A   starts at cycle 30_143
    0x76, //       0013 HALT
];
const KEY_ON_WRITE_CYCLE: u64 = 7 + 9 * (7 + 255 * 13 + 8 + 4) + 8 * 12 + 7 + 7 + 13 + 7;

/// Channel 0 M1 alone at 0 dB with the fastest attack, not yet keyed on.
pub(super) fn configure_carrier(ym: &mut Ym2151) {
    ym.write(0x20, 0xC7);
    ym.write(0x28, 0x4A);
    ym.write(0x40, 0x01);
    ym.write(0x80, 0x1F);
}

fn key_on_sound() -> CpsSound {
    let mut sound = sound_with_program(&KEY_ON_PROGRAM);
    configure_carrier(&mut sound.memory.ym);
    sound
}

/// Chip output as the CPS-1 speaker carries it (YM2151 alone).
fn on_the_speaker(chip_output: Vec<f32>) -> Vec<f32> {
    let gain = ym2151_route_gain(CPS1_YM2151_ROUTE);
    chip_output
        .into_iter()
        .map(|sample| sample * gain)
        .collect()
}

/// Runs one frame the way the console does: begin, eight Z80 slices, write.
fn run_frame(sound: &mut CpsSound) -> Vec<f32> {
    sound.begin_frame(FRAME_SAMPLES, u64::from(FRAME_Z80_CYCLES));
    for slice in 0..FRAME_SLICES {
        let start = slice * FRAME_Z80_CYCLES / FRAME_SLICES;
        let end = (slice + 1) * FRAME_Z80_CYCLES / FRAME_SLICES;
        sound.step_cycles(end - start);
    }
    let mut samples = Vec::new();
    let _ = sound.write_samples(&mut samples);
    samples
}

#[test]
fn ym_address_data_and_status_ports_follow_cps1_mapping() {
    let mut sound = blank_sound();
    assert_eq!(sound.memory.read_byte(0xf000), 0xff);
    assert_eq!(sound.memory.read_byte(0xf001), 0);

    sound.memory.write_byte(0xf000, 0x10);
    sound.memory.write_byte(0xf001, 0xff);
    sound.memory.write_byte(0xf000, 0x11);
    sound.memory.write_byte(0xf001, 0x03);
    sound.memory.write_byte(0xf000, 0x14);
    sound.memory.write_byte(0xf001, YM_TIMER_A_LOAD_AND_ENABLE);
    sound.memory.ym.advance_cycles(64);

    assert_eq!(sound.memory.read_byte(0xf001), YM_TIMER_A_STATUS);
    assert_eq!(sound.ym_irq_assertion_count(), 1);
}

#[test]
fn ym_timer_irq0_wakes_im1_halt_and_runs_the_handler() {
    let mut program = vec![0; 0x50];
    program[0..7].copy_from_slice(&[
        0xed, 0x56, // IM 1
        0xfb, // EI
        0x00, // interrupt enable delay slot
        0x76, // HALT
        0x18, 0xfd, // JR back to HALT
    ]);
    program[0x38..0x44].copy_from_slice(&[
        0x3e, 0x14, // LD A,14
        0x32, 0x00, 0xf0, // LD (F000),A
        0x3e, 0x10, // LD A,TIMER_A_CLEAR
        0x32, 0x01, 0xf0, // LD (F001),A
        0xed, 0x4d, // RETI
    ]);
    let mut sound = sound_with_program(&program);
    sound.memory.ym.write(0x10, 0xff);
    sound.memory.ym.write(0x11, 0x03);
    sound.memory.ym.write(0x14, YM_TIMER_A_LOAD_AND_ENABLE);

    sound.step_cycles(512);

    assert_eq!(sound.ym_irq_assertion_count(), 1);
    assert_eq!(sound.memory.ym.read_status(), 0);
    assert!(!sound.cpu.state().maskable_interrupt_pending);
}

#[test]
fn ym_register_program_produces_bounded_non_square_pcm() {
    let mut sound = blank_sound();
    sound.memory.ym.write(0x20, 0xc7);
    sound.memory.ym.write(0x28, 0x4c);
    sound.memory.ym.write(0x30, 0);
    for offset in [0, 16, 8, 24] {
        sound.memory.ym.write(0x40 + offset, 0x01);
        sound.memory.ym.write(0x60 + offset, 0);
        sound.memory.ym.write(0x80 + offset, 0x1f);
    }
    sound.memory.ym.write(0x08, 0x78);

    let mut samples = Vec::new();
    sound.begin_frame(512, 0);
    let evidence = sound.write_samples(&mut samples);
    assert!(evidence.ym_nonzero_samples > 0);
    assert_eq!(evidence.oki_nonzero_samples, 0);
    assert!(samples.iter().any(|sample| sample.abs() > 0.001));
    assert!(
        samples
            .iter()
            .all(|sample| sample.is_finite() && (-1.0..=1.0).contains(sample))
    );
    assert!(samples.windows(3).any(|window| {
        let first = window[1] - window[0];
        let second = window[2] - window[1];
        (first - second).abs() > f32::EPSILON
    }));
}

#[test]
fn a_mid_frame_key_on_sounds_from_the_sample_at_the_z80_position() {
    let mut sound = key_on_sound();
    let reference_start = sound.memory.ym.clone();
    let samples = run_frame(&mut sound);

    let key_on_sample =
        (KEY_ON_WRITE_CYCLE * FRAME_SAMPLES as u64 / u64::from(FRAME_Z80_CYCLES)) as usize;
    assert_eq!(key_on_sample, 373);
    assert_eq!(samples.len(), FRAME_SAMPLES);
    assert!(samples[..key_on_sample].iter().all(|sample| *sample == 0.0));
    assert!(
        samples[key_on_sample..]
            .iter()
            .any(|sample| sample.abs() > 0.01)
    );

    let mut reference = reference_start;
    let mut expected = vec![0.0; FRAME_SAMPLES];
    reference.write_samples(&mut expected[..key_on_sample]);
    reference.write(0x08, 0x78);
    reference.write_samples(&mut expected[key_on_sample..]);
    assert_eq!(samples, on_the_speaker(expected));
}

#[test]
fn consecutive_frames_continue_the_chip_output_without_gaps() {
    let mut sound = key_on_sound();
    let mut reference = sound.memory.ym.clone();
    let first = run_frame(&mut sound);
    let second = run_frame(&mut sound);

    let key_on_sample = 373;
    let mut expected = vec![0.0; 2 * FRAME_SAMPLES];
    reference.write_samples(&mut expected[..key_on_sample]);
    reference.write(0x08, 0x78);
    reference.write_samples(&mut expected[key_on_sample..]);
    assert_eq!([first, second].concat(), on_the_speaker(expected));
}
