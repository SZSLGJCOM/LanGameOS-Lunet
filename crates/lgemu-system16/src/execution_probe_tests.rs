use super::*;
use crate::input::System16InputPorts;
use crate::mapper::tests::SYSTEM16B_STANDARD_REGIONS;
use crate::media::tests::altbeast_graphics_members;
use crate::media::{System16ProductMedia, System16SoundBanking};
use crate::sound::SYSTEM16_AUDIO_SAMPLE_RATE;
use crate::sound::test_programs::{system16a_latch_program, system16b_latch_program};
use crate::tilemap::Latched16B;
use lgemu_m68k::{LEGACY_AUTOVECTOR_ENTRY_CYCLES, autovector_entry_cycles};
use std::io::Cursor;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// 68000 `BRA.S *` idle loop at the reset PC.
const MAIN_IDLE_LOOP: [u8; 2] = [0x60, 0xfe];

/// Fixture reset PC.
const RESET_PC: u32 = 0x400;

#[test]
fn clone_preserves_frame_and_sound_then_advances_independently() {
    let media =
        System16ProductMedia::assemble_from_zip_bytes("shinobi", &fixture_shinobi_zip()).unwrap();
    let mut original = System16ExecutionProbe::new(media);
    original.apply_main_cpu_reset().unwrap();
    original.run_frame(System16FrameInput::default()).unwrap();
    let mut fork = original.clone();
    assert_eq!(fork.frame(), original.frame());
    assert_eq!(fork.audio_samples(), original.audio_samples());
    let left = original.run_frame(System16FrameInput::default()).unwrap();
    assert_eq!(fork.frame(), 1);
    let right = fork.run_frame(System16FrameInput::default()).unwrap();
    assert_eq!(left, right);
    assert_eq!(fork.framebuffer_rgba(), original.framebuffer_rgba());
    assert_eq!(fork.audio_samples(), original.audio_samples());
    fork.bus.write8(0xffc000, 0x42).unwrap();
    assert_eq!(fork.bus.read8(0xffc000).unwrap(), 0x42);
    assert_ne!(original.bus.read8(0xffc000).unwrap(), 0x42);
}

/// Splits big-endian 68000 code at `address` into even/odd ROM halves.
fn load_main_program_at(even: &mut [u8], odd: &mut [u8], address: u32, program: &[u8]) {
    let first_word = address as usize / 2;
    for (index, word) in program.chunks(2).enumerate() {
        even[first_word + index] = word[0];
        odd[first_word + index] = word[1];
    }
}

fn load_main_program(even: &mut [u8], odd: &mut [u8], program: &[u8]) {
    load_main_program_at(even, odd, RESET_PC, program);
}

fn sound_program_rom(program: &[u8]) -> Vec<u8> {
    let mut rom = vec![0_u8; 0x8000];
    rom[..program.len()].copy_from_slice(program);
    rom
}

fn fixture_shinobi_zip() -> Vec<u8> {
    fixture_shinobi_zip_with(&MAIN_IDLE_LOOP, &[])
}

fn fixture_shinobi_zip_with(main_program: &[u8], sound_program: &[u8]) -> Vec<u8> {
    let mut even_lo = vec![0_u8; 0x1_0000];
    let mut odd_lo = vec![0_u8; 0x1_0000];
    even_lo[0] = 0xff;
    odd_lo[0] = 0xff;
    even_lo[1] = 0xff;
    odd_lo[1] = 0x00;
    even_lo[2] = 0x00;
    odd_lo[2] = 0x00;
    even_lo[3] = 0x04;
    odd_lo[3] = 0x00;
    load_main_program(&mut even_lo, &mut odd_lo, main_program);

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let mut sprite_plane = vec![0_u8; 0x1_0000];
        // Word index 1 = bytes 2..4 → 0x111F (three opaque pixels + terminator).
        sprite_plane[2] = 0x11;
        sprite_plane[3] = 0x1f;
        let entries: [(&str, Vec<u8>); 18] = [
            ("epr-12010.43", even_lo),
            ("epr-12008.26", odd_lo),
            ("epr-12011.42", vec![0; 0x1_0000]),
            ("epr-12009.25", vec![0; 0x1_0000]),
            ("epr-11264.95", {
                let mut t = vec![0x40; 0x1_0000];
                for i in 0..8 {
                    t[i] = 0xff;
                    t[8 + i] = 0xff;
                }
                t
            }),
            ("epr-11265.94", vec![0x00; 0x1_0000]),
            ("epr-11266.93", vec![0x00; 0x1_0000]),
            ("epr-11294.11", sprite_plane.clone()),
            ("epr-11290.10", sprite_plane.clone()),
            ("epr-11295.18", sprite_plane.clone()),
            ("epr-11291.17", sprite_plane.clone()),
            ("epr-11296.24", sprite_plane.clone()),
            ("epr-11292.23", sprite_plane.clone()),
            ("epr-11297.30", sprite_plane.clone()),
            ("epr-11293.29", sprite_plane),
            ("epr-11267.12", sound_program_rom(sound_program)),
            ("7751.bin", vec![0; 0x400]),
            ("epr-11268.1", vec![0; 0x8000]),
        ];
        for (name, data) in entries {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            use std::io::Write;
            writer.write_all(&data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn run_frame_advances_and_publishes_rgba() {
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &fixture_shinobi_zip())
        .expect("assemble fixture");
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().expect("reset");
    assert_eq!(probe.main_cpu().pc, 0x0000_0400);
    let summary = probe
        .run_frame(System16FrameInput::default())
        .expect("run_frame");
    assert_eq!(summary.frame, 1);
    assert!(summary.main_cycles > 0);
    assert_eq!(summary.main_cpu_stop, System16MainCpuStop::BudgetReached);
    assert_eq!(
        probe.framebuffer_rgba().len(),
        SYSTEM16_PRODUCT_FRAME_RGBA_BYTES
    );
    assert_eq!(probe.framebuffer_rgba()[3], 0xff);
}

/// Every fixture tile has pen 1 somewhere; tile 0 is solid pen 1, so an
/// all-zero tile/text RAM shows palette entry 1 everywhere.
const BLUE_PALETTE_WORD: u16 = 0x4f00;

fn frame_pixels(probe: &System16ExecutionProbe) -> Vec<[u8; 4]> {
    probe.framebuffer_rgba().as_chunks::<4>().0.to_vec()
}

fn shinobi_probe(main_program: &[u8]) -> System16ExecutionProbe {
    let zip = fixture_shinobi_zip_with(main_program, &[]);
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &zip).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    probe
}

#[test]
fn system16a_ppi_port_b_enables_the_display() {
    let mut main = move_word_immediate(BLUE_PALETTE_WORD, 0x84_0002);
    main.extend(BRA_SELF);
    let mut blank = shinobi_probe(&main);
    blank.run_frame(System16FrameInput::default()).unwrap();
    assert!(
        frame_pixels(&blank)
            .iter()
            .all(|pixel| *pixel == [0, 0, 0, 0xff])
    );

    // PPI port B D4 = display enable (MAME `misc_control_w`).
    let mut main = move_word_immediate(BLUE_PALETTE_WORD, 0x84_0002);
    // Mode 0, all ports output: the reset mode (0x9b) floats port B.
    main.extend(move_byte_immediate(0x80, 0xc4_0007));
    main.extend(move_byte_immediate(0x10, 0xc4_0003));
    main.extend(BRA_SELF);
    let mut shown = shinobi_probe(&main);
    shown.run_frame(System16FrameInput::default()).unwrap();
    assert!(
        frame_pixels(&shown)
            .iter()
            .all(|pixel| *pixel == [0, 0, 255, 0xff])
    );
    let control = shown.bus.video_memory().control;
    assert!(control.display_enable && !control.flip);
    // Port C was never written: row and column scroll (active low) enabled.
    assert!(control.rowscroll && control.colscroll);
}

#[test]
fn system16b_standard_io_enables_the_display_and_latches_scroll_registers() {
    let mut main = standard_mapper_setup();
    main.extend(move_word_immediate(BLUE_PALETTE_WORD, 0x84_0002));
    // Foreground page select and X scroll in text RAM.
    main.extend(move_word_immediate(0x1234, 0x41_0e80));
    main.extend(move_word_immediate(0x00c0, 0x41_0e98));
    // `standard_io_w` offset 0: D5 display enable.
    main.extend(move_byte_immediate(0x20, 0xc4_0001));
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &[]);
    assert_eq!(probe.bus.video_memory().tile_banks, [0, 1]);

    probe.run_frame(System16FrameInput::default()).unwrap();

    assert!(probe.bus.video_memory().control.display_enable);
    assert_eq!(
        probe.video.latched(),
        Latched16B::latch(probe.bus.text_ram())
    );
    assert_ne!(probe.video.latched(), Latched16B::default());
    // Fixture tiles hold pen 1 in column 1 only: the frame shows both the
    // pen-0 backdrop (palette entry 0, black) and entry 1 (blue).
    let pixels = frame_pixels(&probe);
    assert!(pixels.contains(&[0, 0, 255, 0xff]));
    assert!(pixels.contains(&[0, 0, 0, 0xff]));
}

fn fixture_altbeast_zip_with(main_program: &[u8], sound_program: &[u8]) -> Vec<u8> {
    fixture_altbeast_zip_with_segments(&[(RESET_PC, main_program)], sound_program)
}

/// Altbeast-layout zip whose 256K program ROM carries each `(address, code)` segment.
fn fixture_altbeast_zip_with_segments(
    main_segments: &[(u32, &[u8])],
    sound_program: &[u8],
) -> Vec<u8> {
    let mut even = vec![0_u8; 0x2_0000];
    let mut odd = vec![0_u8; 0x2_0000];
    even[0] = 0xff;
    odd[0] = 0xff;
    even[1] = 0xff;
    odd[1] = 0x00;
    even[2] = 0x00;
    odd[2] = 0x00;
    even[3] = 0x04;
    odd[3] = 0x00;
    for (address, code) in main_segments {
        load_main_program_at(&mut even, &mut odd, *address, code);
    }

    let mut entries: Vec<(&str, Vec<u8>)> = vec![
        ("bootleg_epr-11721.a7", even),
        ("bootleg_epr-11720.a5", odd),
        ("epr-11671.a10", sound_program_rom(sound_program)),
        ("opr-11672.a11", vec![0; 0x2_0000]),
        ("opr-11673.a12", vec![0; 0x2_0000]),
    ];
    // Tile plane 0 = 0x40: every tile has pen 1 in pixel column 1 only.
    entries.extend(altbeast_graphics_members(
        [0x40, 0x00, 0x00],
        &[0; 0x1_0000],
        &[0; 0x1_0000],
    ));

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for (name, data) in entries {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            use std::io::Write;
            writer.write_all(&data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn run_frame_runs_the_sound_cpu_and_renders_one_frame_of_audio() {
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &fixture_shinobi_zip())
        .expect("assemble fixture");
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().expect("reset");
    let summary = probe
        .run_frame(System16FrameInput::default())
        .expect("run_frame");

    // 16A: 4 MHz Z80 at MAME's 60 Hz refresh.
    assert!(summary.sound_cycles >= 66_666);
    assert_eq!(
        summary.sound_program_counter,
        probe.sound_board().program_counter()
    );
    assert_eq!(summary.sound_latch_writes_consumed, 0);
    assert_eq!(
        probe.audio_samples().len(),
        (SYSTEM16_AUDIO_SAMPLE_RATE / 60) as usize
    );
    assert!(probe.sound_board().fault().is_none());
}

/// `MOVE.W #count,D0; DBRA D0,*`: about `10 * count` main-CPU cycles.
fn delay_loop(count: u16) -> Vec<u8> {
    let mut code = vec![0x30, 0x3c];
    code.extend_from_slice(&count.to_be_bytes());
    code.extend_from_slice(&[0x51, 0xc8, 0xff, 0xfe]);
    code
}

#[test]
fn system16a_ppi_mode_2_command_round_trips_through_the_z80_within_the_frame() {
    // Shinobi's PPI mode word (group A mode 2), then a command on port A
    // through the I/O mirror (0xc40001 | 0x380000).
    let mut main = move_byte_immediate(0xc0, 0xc4_0007);
    main.extend(move_byte_immediate(0x5a, 0xfc_0001));
    // Port C right after the write, then again ~20000 cycles later.
    main.extend(move_absolute(false, 0xc4_0005, 0xff_c000));
    main.extend(delay_loop(2000));
    main.extend(move_absolute(false, 0xc4_0005, 0xff_c001));
    main.extend(BRA_SELF);
    let zip = fixture_shinobi_zip_with(&main, &system16a_latch_program());
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &zip).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    let summary = probe.run_frame(System16FrameInput::default()).unwrap();

    // /OBF (PC7) low: command pending, Z80 NMI asserted.
    assert_eq!(probe.bus.read8(0xff_c000).unwrap() & 0x80, 0);
    // The Z80 NMI handler read the latch (ACK) before the second read.
    assert_eq!(probe.bus.read8(0xff_c001).unwrap() & 0x80, 0x80);
    // The PPI reset (mode 0x9b, port C floating low) is the boot NMI; the
    // command is the second latch read, both in this frame.
    assert_eq!(summary.sound_latch_writes_consumed, 2);
    assert_eq!(summary.ym2151_register_writes, 2);
    let next = probe.run_frame(System16FrameInput::default()).unwrap();
    assert_eq!(next.sound_latch_writes_consumed, 0);
}

#[test]
fn system16a_port_a_writes_in_the_reset_input_mode_do_not_reach_the_latch() {
    let mut main = move_byte_immediate(0x5a, 0xc4_0001);
    main.extend(BRA_SELF);
    let zip = fixture_shinobi_zip_with(&main, &system16a_latch_program());
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &zip).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    let summary = probe.run_frame(System16FrameInput::default()).unwrap();
    // Only the boot NMI from the PPI reset.
    assert_eq!(summary.sound_latch_writes_consumed, 1);
}

#[test]
fn system16b_sound_commands_a_fraction_of_a_frame_apart_both_reach_the_z80() {
    let mut main = standard_mapper_setup();
    main.extend(move_byte_immediate(0x4c, 0xfe_0007));
    main.extend(delay_loop(2000));
    main.extend(move_byte_immediate(0x4d, 0xfe_0007));
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &system16b_latch_program());
    let summary = probe.run_frame(System16FrameInput::default()).unwrap();
    // A Z80 run after the whole main-CPU frame would see only the second
    // command (the latch is overwritten, as in MAME).
    assert_eq!(summary.sound_latch_writes_consumed, 2);
    assert_eq!(summary.ym2151_register_writes, 2);
}

/// Reads each `sysports` byte at `base` (0x1000 of the I/O window): the port
/// on the odd byte, 0 on the even byte (MAME's 16-bit handler).
fn assert_input_ports_decode(probe: &mut System16ExecutionProbe, base: u32) {
    let ports = |service, player1, player2| System16InputPorts {
        service,
        player1,
        player2,
    };
    for bit in 0..8 {
        let low = !(1_u8 << bit);
        for (set, word) in [
            (ports(low, 0xff, 0xff), 0),
            (ports(0xff, low, 0xff), 1),
            (ports(0xff, 0xff, low), 3),
        ] {
            probe.bus.set_input_ports(set);
            for index in 0..4_u32 {
                let address = base + 2 * index;
                let expected = if index == word { low } else { 0xff };
                assert_eq!(
                    probe.bus.read8(address + 1).unwrap(),
                    expected,
                    "{address:06x}"
                );
                assert_eq!(probe.bus.read8(address).unwrap(), 0, "{address:06x}");
                assert_eq!(probe.bus.read16(address).unwrap(), u16::from(expected));
            }
        }
    }
}

#[test]
fn system16a_input_ports_read_active_low_at_c41000() {
    let mut probe = shinobi_probe(&BRA_SELF);
    assert_input_ports_decode(&mut probe, 0xc4_1000);
    // `mirror(0x39c000)`, and 0x3000 is unmapped (0xffff).
    assert_input_ports_decode(&mut probe, 0xfc_5000);
    assert_eq!(probe.bus.read16(0xc4_3000).unwrap(), 0xffff);
}

#[test]
fn system16b_input_ports_read_active_low_through_the_mapper() {
    let mut main = standard_mapper_setup();
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &[]);
    probe.run_frame(System16FrameInput::default()).unwrap();
    assert_input_ports_decode(&mut probe, 0xc4_1000);
}

#[test]
fn frame_input_reaches_the_main_cpu_with_a_timed_coin_pulse() {
    // Loop copying SERVICE, P1 and P2 into work RAM.
    let mut main = move_absolute(false, 0xc4_1001, 0xff_c000);
    main.extend(move_absolute(false, 0xc4_1003, 0xff_c001));
    main.extend(move_absolute(false, 0xc4_1007, 0xff_c002));
    let back = -(main.len() as i8 + 2);
    main.extend([0x60, back as u8]); // BRA.S loop
    let mut probe = shinobi_probe(&main);
    let mut input = System16FrameInput::default();
    input.player1.coin = true;
    input.player1.start = true;
    input.player1.right = true;
    input.player1.button1 = true;
    input.player2.left = true;
    let mut service = Vec::new();
    for frame in 0..6 {
        // The coin key is held; start/joystick only on the first frame.
        let frame_input = if frame == 0 {
            input
        } else {
            let mut held = System16FrameInput::default();
            held.player1.coin = true;
            held
        };
        probe.run_frame(frame_input).unwrap();
        if frame == 0 {
            assert_eq!(probe.bus.read8(0xff_c001).unwrap(), 0xbd);
            assert_eq!(probe.bus.read8(0xff_c002).unwrap(), 0x7f);
        }
        service.push(probe.bus.read8(0xff_c000).unwrap());
    }
    assert_eq!(service, [0xee, 0xfe, 0xfe, 0xfe, 0xff, 0xff]);
}

#[test]
fn system16b_mapper_sound_register_write_reaches_the_z80_irq_handler() {
    // MOVE.B #$4C,$FE0007; BRA.S *. After reset only page 0 is ROM, so
    // $FE0007 reaches 315-5195 register 3 ((0xfe0007 >> 1) & 0x1f).
    let main_program = [0x13, 0xfc, 0x00, 0x4c, 0x00, 0xfe, 0x00, 0x07, 0x60, 0xfe];
    let zip = fixture_altbeast_zip_with(&main_program, &system16b_latch_program());
    let media = System16ProductMedia::assemble_from_zip_bytes("altbeast", &zip).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    let summary = probe.run_frame(System16FrameInput::default()).unwrap();

    // 16B: 5 MHz Z80 at 25.1748 MHz / (4 * 400 * 262) ~= 60.05 Hz.
    assert!(summary.sound_cycles >= 83_257);
    assert_eq!(summary.sound_latch_writes_consumed, 1);
    assert_eq!(summary.ym2151_register_writes, 1);
    assert_eq!(probe.audio_samples().len(), 734);
}

fn altbeast_probe(main_segments: &[(u32, &[u8])], sound_program: &[u8]) -> System16ExecutionProbe {
    let zip = fixture_altbeast_zip_with_segments(main_segments, sound_program);
    let media = System16ProductMedia::assemble_from_zip_bytes("altbeast", &zip).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    probe
}

/// `MOVE.B #value,address`.
fn move_byte_immediate(value: u8, address: u32) -> Vec<u8> {
    let mut code = vec![0x13, 0xfc, 0x00, value];
    code.extend_from_slice(&address.to_be_bytes());
    code
}

/// `MOVE.W #value,address`.
fn move_word_immediate(value: u16, address: u32) -> Vec<u8> {
    let mut code = vec![0x33, 0xfc];
    code.extend_from_slice(&value.to_be_bytes());
    code.extend_from_slice(&address.to_be_bytes());
    code
}

/// `MOVE.x source,D0; MOVE.x D0,destination` (absolute long, byte or word).
fn move_absolute(word: bool, source: u32, destination: u32) -> Vec<u8> {
    let (load, store) = if word {
        ([0x30, 0x39], [0x33, 0xc0])
    } else {
        ([0x10, 0x39], [0x13, 0xc0])
    };
    let mut code = load.to_vec();
    code.extend_from_slice(&source.to_be_bytes());
    code.extend_from_slice(&store);
    code.extend_from_slice(&destination.to_be_bytes());
    code
}

/// Boot code as 16B games run it: program 315-5195 regions 0-7 through
/// the odd bytes of registers 0x10-0x1f ($FE0021-$FE003F in the boot map).
fn standard_mapper_setup() -> Vec<u8> {
    SYSTEM16B_STANDARD_REGIONS
        .iter()
        .enumerate()
        .flat_map(|(index, value)| move_byte_immediate(*value, 0xfe_0021 + 2 * index as u32))
        .collect()
}

const BRA_SELF: [u8; 2] = [0x60, 0xfe];

#[test]
fn system16b_boot_code_programs_the_mapper_and_runs_from_the_remapped_space() {
    let mut boot = standard_mapper_setup();
    // JMP $00020000 (second 64K of the first ROM region)
    boot.extend_from_slice(&[0x4e, 0xf9, 0x00, 0x02, 0x00, 0x00]);
    let mut main = Vec::new();
    main.extend(move_word_immediate(0x1234, 0xff_c000)); // work RAM
    main.extend(move_word_immediate(0x2345, 0x40_0000)); // tile RAM
    main.extend(move_word_immediate(0x3456, 0x41_0000)); // text RAM
    main.extend(move_word_immediate(0x4567, 0x44_0000)); // sprite RAM
    main.extend(move_word_immediate(0x5678, 0x84_0000)); // palette RAM
    main.extend(move_absolute(false, 0xc4_1003, 0xff_c010)); // P1 inputs
    main.extend(move_byte_immediate(0x4c, 0xfe_0007)); // sound command
    main.extend(move_absolute(false, 0xfe_0005, 0xff_c012)); // register 2 status
    main.extend(move_absolute(false, 0xfe_0007, 0xff_c013)); // register 3 sound response
    main.extend(move_absolute(true, 0xfe_0006, 0xff_c014)); // word read of register 3
    main.extend(move_byte_immediate(0xa5, 0x00_0100)); // ROM write is dropped
    main.extend(move_byte_immediate(0x03, 0x3f_0003)); // tilemap bank 1
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(
        &[(RESET_PC, &boot), (0x2_0000, &main)],
        &system16b_latch_program(),
    );

    let summary = probe.run_frame(System16FrameInput::default()).unwrap();

    assert!(
        (0x2_0000..0x2_0100).contains(&summary.program_counter),
        "pc {:06x}",
        summary.program_counter
    );
    let bus = &probe.bus;
    assert_eq!(bus.read16(0xff_c000).unwrap(), 0x1234);
    // 16K work RAM mirrors through the whole 64K window (MAME `~(bytes - 1)`).
    assert_eq!(bus.read16(0xff_0000).unwrap(), 0x1234);
    assert_eq!(&bus.tile_ram()[..2], &[0x23, 0x45]);
    assert_eq!(&bus.text_ram()[..2], &[0x34, 0x56]);
    assert_eq!(&bus.sprite_ram()[..2], &[0x45, 0x67]);
    assert_eq!(&bus.palette_ram()[..2], &[0x56, 0x78]);
    assert_eq!(bus.read8(0xff_c010).unwrap(), 0xff);
    // Register 2 reads 0x0f while the 68000 is not held in reset.
    assert_eq!(bus.read8(0xff_c012).unwrap(), 0x0f);
    // Register 3 returns the (never written on 16B) sound-to-main byte.
    assert_eq!(bus.read8(0xff_c013).unwrap(), 0x00);
    assert_eq!(bus.read16(0xff_c014).unwrap(), 0xff00);
    assert_eq!(bus.read8(0x00_0100).unwrap(), 0x00);
    assert_eq!(bus.tilemap_banks(), [0, 3]);
    // Region 0's 512K window mirrors the 256K ROM (mirror 0xfc0000 & 0x7ffff).
    assert_eq!(
        bus.read16(0x04_0000).unwrap(),
        bus.read16(0x00_0000).unwrap()
    );
    assert_eq!(summary.sound_latch_writes_consumed, 1);
    assert_eq!(summary.ym2151_register_writes, 1);
}

/// `ADDQ.B #1,$FFC020; RTE`: counts interrupts in work RAM.
fn counting_irq_handler() -> Vec<u8> {
    vec![0x52, 0x39, 0x00, 0xff, 0xc0, 0x20, 0x4e, 0x73]
}

#[test]
fn system16b_mapper_register_4_raises_a_held_level_4_interrupt() {
    let mut main = standard_mapper_setup();
    main.extend_from_slice(&[0x46, 0xfc, 0x20, 0x00]); // MOVE #$2000,SR
    main.extend(move_byte_immediate(0x0b, 0xfe_0009)); // register 4 = $B -> IRQ4
    main.extend(BRA_SELF);
    let vector: [u8; 4] = [0x00, 0x00, 0x06, 0x00];
    let mut probe = altbeast_probe(
        &[
            (RESET_PC, &main),
            (0x70, &vector),
            (0x600, &counting_irq_handler()),
        ],
        &[],
    );
    let setup_steps = SYSTEM16B_STANDARD_REGIONS.len() + 2;
    for _ in 0..setup_steps {
        probe.step_main_cpu().unwrap();
    }
    assert_eq!(probe.bus.pending_main_irq(), Some(4));

    // Interrupt entry plus the handler's ADDQ, then its RTE.
    probe.step_main_cpu().unwrap();
    probe.step_main_cpu().unwrap();

    assert_eq!(probe.bus.read8(0xff_c020).unwrap(), 1);
    assert_eq!(probe.bus.pending_main_irq(), None);
    assert_eq!(probe.main_cpu().pc, RESET_PC + main.len() as u32 - 2);
}

#[test]
fn irq_entry_waits_for_the_e_clock_unless_switched_off() {
    let mut main = standard_mapper_setup();
    main.extend_from_slice(&[0x46, 0xfc, 0x20, 0x00]); // MOVE #$2000,SR
    main.extend(move_byte_immediate(0x0b, 0xfe_0009)); // register 4 = $B -> IRQ4
    main.extend(BRA_SELF);
    let vector: [u8; 4] = [0x00, 0x00, 0x06, 0x00];
    let mut probe = altbeast_probe(
        &[
            (RESET_PC, &main),
            (0x70, &vector),
            (0x600, &counting_irq_handler()),
        ],
        &[],
    );
    for _ in 0..SYSTEM16B_STANDARD_REGIONS.len() + 2 {
        probe.step_main_cpu().unwrap();
    }
    let mut legacy = probe.clone();
    legacy.irq_entry = M68kIrqEntryTiming::new(false);
    let mut e_clock = probe.clone();
    e_clock.irq_entry = M68kIrqEntryTiming::new(true);
    for accept in [0_u64, 3, 6, 9] {
        legacy.total_main_cycles = accept;
        e_clock.total_main_cycles = accept;
        let legacy_cycles = u64::from(legacy.clone().step_main_cpu().unwrap());
        let e_clock_cycles = u64::from(e_clock.clone().step_main_cpu().unwrap());
        let handler = legacy_cycles - LEGACY_AUTOVECTOR_ENTRY_CYCLES;
        assert_eq!(
            e_clock_cycles,
            handler + autovector_entry_cycles(accept),
            "p{accept}"
        );
    }
}

#[test]
fn held_interrupt_lines_follow_68000_priority_and_release_on_acknowledge() {
    let mut probe = altbeast_probe(&[(RESET_PC, &BRA_SELF)], &[]);
    let bus = &mut probe.bus;
    bus.hold_main_irq(2);
    bus.hold_main_irq(4);
    assert_eq!(bus.pending_main_irq(), Some(4));
    bus.acknowledge_main_irq(4);
    assert_eq!(bus.pending_main_irq(), Some(2));

    // 315-5195 register 4 holds its level and clears every other line
    // (MAME `315_5195.cpp` `set_input_line(i, (i == irqnum) ? HOLD_LINE : CLEAR_LINE)`).
    bus.write8(0xfe_0009, !6 & 7).unwrap();
    assert_eq!(bus.pending_main_irq(), Some(6));
    bus.acknowledge_main_irq(6);
    assert_eq!(bus.pending_main_irq(), None);

    bus.hold_main_irq(4);
    bus.reset_board();
    assert_eq!(bus.pending_main_irq(), None);
}

#[test]
fn vblank_holds_level_4_once_per_frame_at_scanline_224() {
    let mut main = standard_mapper_setup();
    main.extend_from_slice(&[0x46, 0xfc, 0x20, 0x00]); // MOVE #$2000,SR
    // loop: ADDQ.L #1,D1; BRA.S loop
    main.extend_from_slice(&[0x52, 0x81, 0x60, 0xfc]);
    // MOVE.L D1,$FFC024; then count the interrupt.
    let mut handler = vec![0x23, 0xc1, 0x00, 0xff, 0xc0, 0x24];
    handler.extend(counting_irq_handler());
    let vector: [u8; 4] = [0x00, 0x00, 0x06, 0x00];
    let mut probe = altbeast_probe(
        &[(RESET_PC, &main), (0x70, &vector), (0x600, &handler)],
        &[],
    );
    // Boot: 8 x MOVE.B #imm,abs.l (20 cycles) + MOVE #imm,SR (12 cycles).
    let setup_cycles = 20 * SYSTEM16B_STANDARD_REGIONS.len() as u64 + 12;
    const LOOP_CYCLES: u64 = 8 + 10;

    probe.run_frame(System16FrameInput::default()).unwrap();

    assert_eq!(probe.bus.read8(0xff_c020).unwrap(), 1);
    let loops_before_vblank = u64::from(probe.bus.read32(0xff_c024).unwrap());
    // Altered Beast is a 16B board: its first frame runs the 62_937 / 1_048 Hz budget.
    let frame_budget =
        crate::frame_clock::System16FrameClock::new(crate::media::System16BoardFamily::System16B)
            .next_frame()
            .main_cycles;
    let vblank_start = frame_budget * SCREEN_VBLANK_START_LINE / SCREEN_TOTAL_LINES;
    let loops_expected = (vblank_start - setup_cycles).div_ceil(LOOP_CYCLES);
    assert!(
        loops_before_vblank.abs_diff(loops_expected) <= 1,
        "loops before VBLANK {loops_before_vblank}, expected {loops_expected}"
    );

    probe.run_frame(System16FrameInput::default()).unwrap();
    probe.run_frame(System16FrameInput::default()).unwrap();
    assert_eq!(probe.bus.read8(0xff_c020).unwrap(), 3);
}

#[test]
fn system16a_io_reads_dip_switch_defaults_through_the_io_mirror() {
    // DSW1, DSW2, DSW2 again at 0xfc6003 (0xc42003 | mirror 0x384000), P1.
    let mut main = move_absolute(false, 0xc4_2001, 0xff_c000);
    main.extend(move_absolute(false, 0xc4_2003, 0xff_c001));
    main.extend(move_absolute(false, 0xfc_6003, 0xff_c002));
    main.extend(move_absolute(false, 0xc4_1003, 0xff_c003));
    main.extend(BRA_SELF);
    let zip = fixture_shinobi_zip_with(&main, &[]);
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &zip).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();

    probe.run_frame(System16FrameInput::default()).unwrap();

    assert_eq!(probe.bus.read8(0xff_c000).unwrap(), 0xff);
    assert_eq!(probe.bus.read8(0xff_c001).unwrap(), 0xfc);
    assert_eq!(probe.bus.read8(0xff_c002).unwrap(), 0xfc);
    assert_eq!(probe.bus.read8(0xff_c003).unwrap(), 0xff);
}

#[test]
fn system16b_standard_io_reads_dip_switch_defaults() {
    let mut main = standard_mapper_setup();
    main.extend(move_absolute(false, 0xc4_2001, 0xff_c000)); // DSW2
    main.extend(move_absolute(false, 0xc4_2003, 0xff_c001)); // DSW1
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &[]);

    probe.run_frame(System16FrameInput::default()).unwrap();

    assert_eq!(probe.bus.read8(0xff_c000).unwrap(), 0xfd);
    assert_eq!(probe.bus.read8(0xff_c001).unwrap(), 0xff);
}

#[test]
fn rom_board_5797_math_chips_answer_the_68000() {
    let mut main = standard_mapper_setup();
    // Region 1 at $200000: 315-5248 multiplier, -3 * 12.
    main.extend(move_word_immediate(0xfffd, 0x20_0000));
    main.extend(move_word_immediate(0x000c, 0x20_0002));
    main.extend(move_absolute(true, 0x20_0004, 0xff_c000));
    main.extend(move_absolute(true, 0x20_0006, 0xff_c002));
    // Compare timer 1 at $201000, as Golden Axe's range test at $3515E runs it.
    main.extend(move_word_immediate(0x0000, 0x20_1008));
    main.extend(move_word_immediate(0x0000, 0x20_1002));
    main.extend(move_word_immediate(0x0020, 0x20_1000));
    main.extend(move_word_immediate(0x0010, 0x20_1004));
    main.extend(move_word_immediate(0x0110, 0x20_1004));
    main.extend(move_absolute(true, 0x20_1008, 0xff_c004));
    main.extend(move_absolute(true, 0x20_100e, 0xff_c006));
    // Region 2 at $3F0000: compare timer 2.
    main.extend(move_word_immediate(0x0005, 0x3f_0000));
    main.extend(move_absolute(true, 0x3f_0000, 0xff_c008));
    main.extend(move_byte_immediate(0x03, 0x20_2003)); // tile bank 1
    main.extend(BRA_SELF);
    let zip = fixture_altbeast_zip_with_segments(&[(RESET_PC, &main)], &[]);
    let mut media = System16ProductMedia::assemble_from_zip_bytes("altbeast", &zip).unwrap();
    media.sound_banking = System16SoundBanking::Board171_5797;
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();

    probe.run_frame(System16FrameInput::default()).unwrap();

    let bus = &probe.bus;
    assert_eq!(bus.read16(0xff_c000).unwrap(), 0xffff);
    assert_eq!(bus.read16(0xff_c002).unwrap(), 0xffdc);
    // One history bit per word write: inside, then above the bounds.
    assert_eq!(bus.read16(0xff_c004).unwrap(), 0x0001);
    assert_eq!(bus.read16(0xff_c006).unwrap(), 0x0020);
    assert_eq!(bus.read16(0xff_c008).unwrap(), 0x0005);
    assert_eq!(bus.tilemap_banks(), [0, 3]);
}

#[test]
fn system16b_mapper_register_2_holds_the_main_cpu_in_reset() {
    let mut main = standard_mapper_setup();
    main.extend(move_byte_immediate(0x03, 0xfe_0005));
    main.extend(move_byte_immediate(0x55, 0xff_c000));
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &[]);

    let first = probe.run_frame(System16FrameInput::default()).unwrap();
    let second = probe.run_frame(System16FrameInput::default()).unwrap();

    assert!(probe.bus.main_cpu_reset_asserted());
    assert_eq!(first.main_cpu_stop, System16MainCpuStop::ResetHeld);
    assert_eq!(second.main_cpu_stop, System16MainCpuStop::ResetHeld);
    assert_eq!(probe.bus.read8(0xff_c000).unwrap(), 0x00);
    assert_eq!(second.main_cycles, 0);
    assert_eq!(second.program_counter, first.program_counter);
    // Register 2 reads back 0x00 while reset is held.
    assert_eq!(probe.bus.read8(0xfe_0005).unwrap(), 0x00);
}

#[test]
fn system16b_mapper_register_5_moves_words_through_the_mapped_space() {
    let mut main = standard_mapper_setup();
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &[]);
    probe.run_frame(System16FrameInput::default()).unwrap();
    let bus = &mut probe.bus;

    // Write 0xbeef to (0x7f << 17) | (0xe0 << 9) | (0x08 << 1) = 0xffc010.
    for (register, value) in [
        (0x00, 0xbe),
        (0x01, 0xef),
        (0x0a, 0x7f),
        (0x0b, 0xe0),
        (0x0c, 0x08),
    ] {
        bus.write8(0xfe_0001 + 2 * register, value).unwrap();
    }
    bus.write8(0xfe_000b, 0x01).unwrap();
    assert_eq!(bus.read16(0xff_c010).unwrap(), 0xbeef);

    // Read the word at (0x20 << 9) | (0x00 << 1) = 0x4000 (tile RAM page) back.
    bus.write16(0x40_4000, 0xcafe).unwrap();
    for (register, value) in [(0x07, 0x00), (0x08, 0x20), (0x09, 0x00)] {
        bus.write8(0xfe_0001 + 2 * register, value).unwrap();
    }
    bus.write8(0xfe_000b, 0x02).unwrap();
    // Region 0 ROM answers 0x004000, so the latch holds ROM (zero), not tile RAM.
    assert_eq!(bus.read8(0xfe_0001).unwrap(), 0x00);
    assert_eq!(bus.read8(0xfe_0003).unwrap(), 0x00);
    for (register, value) in [(0x07, 0x00), (0x08, 0x02), (0x09, 0x00)] {
        bus.write8(0xfe_0001 + 2 * register, value).unwrap();
    }
    bus.write8(0xfe_000b, 0x02).unwrap();
    // (0x02 << 9) = 0x400: the fixture boot code's first word, MOVE.B #imm.
    assert_eq!(bus.read8(0xfe_0001).unwrap(), 0x13);
    assert_eq!(bus.read8(0xfe_0003).unwrap(), 0xfc);
}

#[test]
fn system16b_open_bus_reads_return_the_prefetched_program_word() {
    // MOVE.W $C43000,D0; MOVE.W D0,$FFC000: I/O offset 0x3000 is open bus
    // in `standard_io_r`.
    let mut main = standard_mapper_setup();
    let load_pc = RESET_PC + main.len() as u32;
    main.extend(move_absolute(true, 0xc4_3000, 0xff_c000));
    main.extend(BRA_SELF);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &[]);
    probe.run_frame(System16FrameInput::default()).unwrap();

    // MAME returns the word at the executing PC: the MOVE.W opcode 0x3039.
    assert_eq!(probe.bus.read16(load_pc).unwrap(), 0x3039);
    assert_eq!(probe.bus.read16(0xff_c000).unwrap(), 0x3039);
}

#[test]
fn main_cpu_fault_is_reported_with_its_program_counter_and_opcode() {
    // MOVE.B #1,D0; then MOVE.W D0,$FFC001 (0x33C0): a word write to an
    // odd address is a 68000 address error, which the probe's plain
    // `step` surfaces as a fault instead of delivering vector 3.
    let mut main = vec![0x10, 0x3c, 0x00, 0x01];
    let fault_pc = RESET_PC + main.len() as u32;
    main.extend_from_slice(&[0x33, 0xc0, 0x00, 0xff, 0xc0, 0x01]);
    let mut probe = altbeast_probe(&[(RESET_PC, &main)], &[]);

    let summary = probe.run_frame(System16FrameInput::default()).unwrap();

    let System16MainCpuStop::Fault(fault) = &summary.main_cpu_stop else {
        panic!("expected a main-CPU fault, got {:?}", summary.main_cpu_stop);
    };
    assert_eq!(fault.program_counter, fault_pc);
    assert_eq!(fault.opcode, Some(0x33c0));
    assert!(
        fault.detail.contains("unaligned"),
        "detail: {}",
        fault.detail
    );
    assert_eq!(summary.frame, 1);
    assert!(summary.main_cycles > 0);
    assert_eq!(probe.last_main_cpu_fault(), Some(fault));

    probe.apply_main_cpu_reset().unwrap();
    assert_eq!(probe.last_main_cpu_fault(), None);
}
