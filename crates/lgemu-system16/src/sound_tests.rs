use super::bus::{OPEN_BUS, SOUND_SAMPLE_BASE};
use super::clock::FrameDivider;
use super::test_programs::{system16a_latch_program, system16b_latch_program};
use super::*;
use crate::media::{System16DipSwitches, System16SoundBanking};
use lgemu_z80::Z80Bus;
use std::sync::Arc;

const TIMER_A_LOAD_AND_ENABLE: u8 = 0x05;
const TIMER_A_STATUS: u8 = 0x01;

pub(super) fn board(
    family: System16BoardFamily,
    banking: System16SoundBanking,
    region_bytes: usize,
    program: &[u8],
) -> System16SoundBoard {
    board_with_n7751(family, banking, region_bytes, program, &[])
}

pub(super) fn board_with_n7751(
    family: System16BoardFamily,
    banking: System16SoundBanking,
    region_bytes: usize,
    program: &[u8],
    n7751_program: &[u8],
) -> System16SoundBoard {
    let mut sound_rom = vec![0_u8; region_bytes];
    sound_rom[..program.len()].copy_from_slice(program);
    let media = System16ProductMedia {
        layout_id: "fixture".to_owned(),
        program_set: "fixture",
        family,
        program_rom: Vec::new(),
        tile_rom: Vec::new(),
        sprite_rom: Vec::new(),
        sound_rom,
        sound_banking: banking,
        n7751_program: n7751_program.to_vec(),
        n7751_data: Vec::new(),
        dip_switches: System16DipSwitches {
            dsw1: 0xff,
            dsw2: 0xff,
        },
        tilemap_16b_alt: false,
        fd1094_key: Vec::new(),
        extras: Default::default(),
    };
    System16SoundBoard::new(&media)
}

#[test]
fn checkpoint_shares_sound_rom_but_owns_z80_ram_and_latch() {
    let original = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &[0x76],
    );
    let mut checkpoint = original.clone();
    assert!(Arc::ptr_eq(&original.bus.rom, &checkpoint.bus.rom));
    checkpoint.bus.ram[0] = 0xab;
    checkpoint.write_latch(0x75);
    assert_eq!(original.bus.ram[0], 0);
    assert!(!original.bus.latch_pending);
    assert!(checkpoint.bus.latch_pending);
}

#[test]
fn system16b_latch_raises_irq_until_the_handler_reads_it() {
    let mut board = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &system16b_latch_program(),
    );
    let idle = board.run_frame();
    assert!(idle.cycles >= 83_257);
    assert_eq!(idle.latch_writes_consumed, 0);
    assert_eq!(board.bus.ym.register(0x28), 0);

    board.write_latch(0x4c);
    let frame = board.run_frame();

    assert_eq!(frame.latch_writes_consumed, 1);
    assert_eq!(frame.ym2151_register_writes, 1);
    assert_eq!(board.bus.ym.register(0x28), 0x4c);
    assert!(!board.bus.irq_asserted());
    assert!(!board.cpu.state().maskable_interrupt_pending);
    assert!(board.cpu.state().halted);
    assert!(board.fault().is_none());
}

#[test]
fn system16a_nmi_is_taken_once_per_line_edge() {
    let mut board = board(
        System16BoardFamily::System16A,
        System16SoundBanking::Fixed,
        0x2_0000,
        &system16a_latch_program(),
    );
    board.write_latch(0x11);
    board.set_nmi_line(true);
    let frame = board.run_frame();
    assert!(frame.cycles >= 66_666);
    assert_eq!(frame.latch_writes_consumed, 1);
    assert_eq!(board.bus.ym.register(0x28), 0x11);
    assert!(board.take_latch_acknowledge());
    assert!(!board.take_latch_acknowledge());

    // The line stays asserted until the PPI sees the ACK: no second NMI.
    board.write_latch(0x22);
    board.set_nmi_line(true);
    let held = board.run_frame();
    assert_eq!(held.latch_writes_consumed, 0);
    assert_eq!(board.bus.ym.register(0x28), 0x11);

    // Released, then asserted again: the next command is taken.
    board.set_nmi_line(false);
    board.set_nmi_line(true);
    let next = board.run_frame();
    assert_eq!(next.latch_writes_consumed, 1);
    assert_eq!(next.ym2151_register_writes, 1);
    assert_eq!(board.bus.ym.register(0x28), 0x22);
    assert!(!board.cpu.state().non_maskable_interrupt_pending);
    assert!(board.cpu.state().halted);
    // 16A has no Z80 IRQ source: a pending latch never asserts IRQ.
    board.bus.latch_pending = true;
    assert!(!board.bus.irq_asserted());
}

#[test]
fn run_until_splits_the_frame_budget_by_main_cpu_progress() {
    let mut board = board(
        System16BoardFamily::System16A,
        System16SoundBanking::Fixed,
        0x2_0000,
        &[0x76], // HALT: 4 T-states per step
    );
    board.begin_frame();
    board.run_until(0, 1000);
    assert_eq!(board.frame_cycles, 0);
    board.run_until(250, 1000);
    // 66_666 / 4 = 16_666.5 -> the first whole step at or past it.
    assert_eq!(board.frame_cycles, 16_668);
    board.run_until(250, 1000);
    assert_eq!(board.frame_cycles, 16_668);
    let frame = board.finish_frame();
    assert_eq!(frame.cycles, 66_668);
    // The 2 T-state overrun comes off the next frame's budget.
    board.begin_frame();
    assert_eq!(board.frame_budget, 66_667 - 2);
}

#[test]
fn system16b_bank_register_selects_sample_rom_window() {
    let program = [
        0x3e, 0x09, // LD A,09h      ; 171-5521: ROM select A12, A16-A14 = 1
        0xd3, 0x40, // OUT (40h),A   ; upd7759_control_w
        0x3a, 0x00, 0x80, // LD A,(8000h)
        0x32, 0x00, 0xf8, // LD (F800h),A
        0x3a, 0xff, 0xdf, // LD A,(DFFFh)
        0x32, 0x01, 0xf8, // LD (F801h),A
        0x76, // HALT
    ];
    let mut board = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &program,
    );
    // 0x10000 + (0x20000 + 1 * 0x4000) % 0x40000 = 0x34000.
    let rom = Arc::get_mut(&mut board.bus.rom).unwrap();
    rom[0x3_4000] = 0xa5;
    rom[0x3_4000 + 0x5fff] = 0x5a;
    board.run_frame();

    assert_eq!(board.upd7759_control(), 0x09);
    assert_eq!(board.bus.bank_base, 0x3_4000);
    assert_eq!(board.bus.ram[0], 0xa5);
    assert_eq!(board.bus.ram[1], 0x5a);

    // Offsets wrap modulo the sample area: (0x20000 + 7 * 0x4000) % 0x40000.
    board.bus.write_upd7759_control(0x0f);
    assert_eq!(board.bus.bank_base, 0x1_0000 + 0x3_c000);

    let mut goldnaxe = self::board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5797,
        0x9_0000,
        &[0x76],
    );
    // 171-5797: D3 * 0x40000 + D4 * 0x20000 + (D2-D0) * 0x4000.
    goldnaxe.bus.write_upd7759_control(0x1b);
    assert_eq!(goldnaxe.bus.bank_base, 0x1_0000 + 0x6_c000);
}

#[test]
fn sample_chip_ports_follow_the_mame_port_maps() {
    let mut system16b = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &[0x76],
    );
    // `upd7759_status_r`: /BUSY (1 = idle) in D7, mirrored across 0x80-0xbf.
    assert_eq!(system16b.bus.input_port(0x80).unwrap(), 0x80);
    assert_eq!(system16b.bus.input_port(0xbf).unwrap(), 0x80);
    system16b.bus.output_port(0x81, 0x33).unwrap();
    assert_eq!(system16b.upd7759_data(), 0x33);
    // D7 set drives /MD low while idle and out of reset: slave playback starts.
    system16b.bus.output_port(0x40, 0xc0).unwrap();
    assert_eq!(system16b.bus.input_port(0x80).unwrap(), 0x00);
    // D6 clear pulls /RESET low and aborts it.
    system16b.bus.output_port(0x7f, 0x80).unwrap();
    assert_eq!(system16b.bus.input_port(0x80).unwrap(), 0x80);
    assert_eq!(system16b.upd7759_control(), 0x80);
    assert_eq!(system16b.n7751_command(), None);

    let mut system16a = board_with_n7751(
        System16BoardFamily::System16A,
        System16SoundBanking::Fixed,
        0x2_0000,
        &[0x76],
        &[0; 0x400],
    );
    assert_eq!(system16a.bus.input_port(0x80).unwrap(), OPEN_BUS);
    system16a.bus.output_port(0x80, 0x5e).unwrap();
    assert_eq!(system16a.n7751_command(), Some(0x5e));
    // 16A has no sample bank: 0x8000-0xdfff is unmapped.
    Arc::get_mut(&mut system16a.bus.rom).unwrap()[0x8000] = 0x12;
    assert_eq!(system16a.bus.read_memory(0x8000).unwrap(), OPEN_BUS);
}

#[test]
fn system16b_upd7759_drq_nmi_streams_a_sample_from_the_banked_rom() {
    let mut program = vec![0_u8; 0x70];
    program[..0x11].copy_from_slice(&[
        0x31, 0x00, 0x00, // LD SP,0000h
        0x21, 0x00, 0x80, // LD HL,8000h   ; sample stream in the bank window
        0x3e, 0x40, // LD A,40h      ; /MD high, /RESET high, bank 0
        0xd3, 0x40, // OUT (40h),A
        0x3e, 0xc0, // LD A,C0h      ; /MD low: slave mode start
        0xd3, 0x40, // OUT (40h),A
        0x76, // HALT
        0x18, 0xfd, // JR -3 (HALT)
    ]);
    // NMI (uPD7759 DRQ): feed the next stream byte to port 80h.
    program[0x66..0x6e].copy_from_slice(&[
        0xf5, // PUSH AF
        0x7e, // LD A,(HL)
        0xd3, 0x80, // OUT (80h),A
        0x23, // INC HL
        0xf1, // POP AF
        0xed, 0x45, // RETN
    ]);
    // Last sample 0xff, dummy, address, dummy, "n nibbles" header at rate 16,
    // 16 nibbles, 8 data bytes, end header, plus the byte the end DRQ asks for.
    let stream = [
        0xff, 0x00, 0x12, 0x34, 0x00, 0x8f, 0x0f, 0x77, 0x71, 0xfd, 0x29, 0x5c, 0x3a, 0x18, 0x90,
        0x00, 0x55,
    ];
    let mut board = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &program,
    );
    Arc::get_mut(&mut board.bus.rom).unwrap()[SOUND_SAMPLE_BASE..SOUND_SAMPLE_BASE + stream.len()]
        .copy_from_slice(&stream);

    board.run_frame();

    assert!(board.fault().is_none());
    assert_eq!(board.bus.upd7759.drq_assertion_count(), stream.len() as u64);
    assert_eq!(
        board.cpu.state().registers.hl(),
        0x8000 + stream.len() as u16
    );
    assert_eq!(board.upd7759_data(), 0x55);
    assert_eq!(board.bus.input_port(0x80).unwrap(), 0x80);
    assert!(board.cpu.state().halted);
    // Every nibble arrived in time: the ADPCM walk peaks at 68 (third data
    // byte's high nibble), held long enough for whole 44.1 kHz output samples.
    let peak = board
        .audio_samples()
        .iter()
        .copied()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    // MAME `segas16b.cpp`: the uPD7759 routes to the speaker at 0.48.
    let expected = 68.0 / 256.0 * 0.48;
    assert!(
        (peak - expected).abs() < 1.0e-6,
        "peak {peak}, expected {expected}"
    );
    assert_eq!(board.audio_samples().last().copied(), Some(0.0));

    // The next frame is silent: the chip is idle and the YM2151 is untouched.
    board.run_frame();
    assert!(board.audio_samples().iter().all(|sample| *sample == 0.0));
}

#[test]
fn ym2151_timers_advance_at_four_fifths_of_the_16b_z80_clock() {
    let mut board = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5521,
        0x5_0000,
        &[0x76], // HALT: 4 T-states per step
    );
    // Timer A period = (1024 - 1023) * 64 = 64 YM2151 cycles = 80 Z80 T-states.
    board.bus.ym.write(0x10, 0xff);
    board.bus.ym.write(0x11, 0x03);
    board.bus.ym.write(0x14, TIMER_A_LOAD_AND_ENABLE);
    for _ in 0..19 {
        board.step().unwrap();
    }
    assert_eq!(board.bus.ym.read_status(), 0);
    board.step().unwrap();
    assert_eq!(board.bus.ym.read_status(), TIMER_A_STATUS);
    assert_eq!(board.bus.input_port(0x01).unwrap(), TIMER_A_STATUS);
    // The YM2151 IRQ output is not wired to the System 16 Z80.
    assert!(!board.bus.irq_asserted());
}

#[test]
fn frame_budgets_follow_mame_refresh_rates() {
    let mut system16a = FrameDivider::new(SYSTEM16A_Z80_CLOCK_HZ, SYSTEM16A_FRAME_RATE);
    assert_eq!(system16a.next_frame(), 66_666);
    assert_eq!(system16a.next_frame(), 66_667);

    // 5 MHz * 419_200 / 25_174_800 = 83_257.86... T-states per 16B frame.
    let mut system16b = FrameDivider::new(SYSTEM16B_Z80_CLOCK_HZ, SYSTEM16B_FRAME_RATE);
    assert_eq!(system16b.next_frame(), 83_257);
    let thousand_frames = 83_257 + (1..1000).map(|_| system16b.next_frame()).sum::<u64>();
    assert_eq!(thousand_frames, 83_257_861);

    let mut samples =
        FrameDivider::new(u64::from(SYSTEM16_AUDIO_SAMPLE_RATE), SYSTEM16A_FRAME_RATE);
    assert_eq!(samples.next_frame(), 735);

    // 44_100 * 419_200 / 25_174_800 = 734.33... samples per 16B frame.
    let mut samples =
        FrameDivider::new(u64::from(SYSTEM16_AUDIO_SAMPLE_RATE), SYSTEM16B_FRAME_RATE);
    assert_eq!(samples.next_frame(), 734);
    let thousand_frames = 734 + (1..1000).map(|_| samples.next_frame()).sum::<u64>();
    assert_eq!(thousand_frames, 734_334);
}

/// MAME `system16a_no7751` (`fantzone`): no `upd7751` region means no
/// N7751 board, so port 0x80 writes reach nothing.
#[test]
fn system16a_without_an_n7751_rom_has_no_voice_board() {
    let mut board = board(
        System16BoardFamily::System16A,
        System16SoundBanking::Fixed,
        0x1_0000,
        &[0x76],
    );
    board.bus.output_port(0x80, 0x5e).unwrap();
    assert_eq!(board.n7751_command(), None);
    assert_eq!(board.n7751_dac(), None);
}

/// MAME `upd7759_control_w` for `ROM_BOARD_171_5358_SMALL`: active-low
/// D2-D5 select the 32K ROM at 0x10000 steps, D1-D0 pick a 16K window.
#[test]
fn rom_board_5358_small_sample_banks_follow_the_active_low_rom_selects() {
    let mut board = board(
        System16BoardFamily::System16B,
        System16SoundBanking::Board171_5358Small,
        0x5_0000,
        &[0x76],
    );
    for (data, bank) in [
        (0xf8_u8, 0x0_0000),
        (0xf4, 0x1_0000),
        (0xec, 0x2_0000),
        (0xdc, 0x3_0000),
        (0xfb, 0x0_c000),
        (0xd5, 0x3_4000),
        (0xf2, 0x1_8000),
    ] {
        board.bus.output_port(0x40, data).unwrap();
        assert_eq!(
            board.bus.bank_base,
            SOUND_SAMPLE_BASE + bank,
            "data {data:#04x}"
        );
    }
}
