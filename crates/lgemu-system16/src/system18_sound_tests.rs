//! System 18 sound board (MAME `segas18.cpp` `sound_map` / `sound_portmap`):
//! Z80 map, YM3438 x2 ports with mirrors, bank register, 315-5195 sound
//! latch (`pread` / `pwrite`, PBF -> NMI) and the YM #1 -> IRQ0 route.

use super::*;
use lgemu_z80::Z80Bus;
use std::sync::Arc;

/// 0x200000 sound region; byte = bank number at each 8K bank's first byte.
fn sound_rom() -> Arc<[u8]> {
    let mut rom = vec![0xff_u8; SYSTEM18_SOUND_ROM_BYTES];
    for bank in 0..256 {
        rom[bank * 0x2000] = bank as u8;
        rom[bank * 0x2000 + 0x1fff] = !(bank as u8);
    }
    Arc::from(rom)
}

#[test]
fn memory_map_rom_bank_pcm_and_ram() {
    let mut bus = System18SoundBus::new(sound_rom());
    assert_eq!(bus.read_memory(0x0000).unwrap(), 0);
    assert_eq!(bus.read_memory(0x8000).unwrap(), 4);
    // bank 0 at reset: 0xa000 reads region offset 0.
    assert_eq!(bus.read_memory(0xa000).unwrap(), 0);
    // 0xa0 mirror 0x1f.
    bus.output_port(0x00bf, 0x9c).unwrap();
    assert_eq!(bus.bank(), 0x9c);
    assert_eq!(bus.read_memory(0xa000).unwrap(), 0x9c);
    assert_eq!(bus.read_memory(0xbfff).unwrap(), !0x9c_u8);
    bus.output_port(0x12a0, 0xff).unwrap();
    assert_eq!(bus.read_memory(0xa000).unwrap(), 0xff);
    // ROM is not writable.
    bus.write_memory(0x0000, 0x77).unwrap();
    assert_eq!(bus.read_memory(0x0000).unwrap(), 0);
    // RAM 0xe000-0xffff.
    bus.write_memory(0xe000, 0x12).unwrap();
    bus.write_memory(0xffff, 0x34).unwrap();
    assert_eq!(bus.read_memory(0xe000).unwrap(), 0x12);
    assert_eq!(bus.read_memory(0xffff).unwrap(), 0x34);
    // RF5C68: register 0x07 = 0x03 selects wave bank 3; 0xd000 is wave RAM.
    bus.write_memory(0xc007, 0x03).unwrap();
    bus.write_memory(0xd123, 0x5a).unwrap();
    assert_eq!(bus.read_memory(0xd123).unwrap(), 0x5a);
    assert_eq!(bus.pcm().mem_read(0x0123), 0x5a);
    bus.write_memory(0xc007, 0x00).unwrap();
    assert_eq!(bus.read_memory(0xd123).unwrap(), 0x00);
}

#[test]
fn ym_ports_mirror_and_only_ym1_drives_irq() {
    let mut bus = System18SoundBus::new(sound_rom());
    // Timer A = 0x3ff, load + enable A flag on YM #2 via mirror 0x9c/0x9d.
    for (port, value) in [
        (0x9c, 0x24),
        (0x9d, 0xff),
        (0x9c, 0x25),
        (0x9d, 0x03),
        (0x9c, 0x27),
        (0x9d, 0x05),
    ] {
        bus.output_port(port, value).unwrap();
    }
    for _ in 0..4 {
        bus.generate_ym_sample();
    }
    assert_ne!(
        bus.input_port(0x0090).unwrap() & 0x01,
        0,
        "ym2 timer A flag"
    );
    assert!(!bus.irq_asserted(), "ym2 irq is not connected");
    for (port, value) in [
        (0x8c, 0x24),
        (0x8d, 0xff),
        (0x8c, 0x25),
        (0x8d, 0x03),
        (0x8c, 0x27),
        (0x8d, 0x05),
    ] {
        bus.output_port(port, value).unwrap();
    }
    for _ in 0..4 {
        bus.generate_ym_sample();
    }
    assert_ne!(
        bus.input_port(0x0080).unwrap() & 0x01,
        0,
        "ym1 timer A flag"
    );
    assert!(bus.irq_asserted(), "ym1 drives Z80 IRQ0");
    // Unmapped port reads high.
    assert_eq!(bus.input_port(0x0000).unwrap(), 0xff);
}

#[test]
fn latch_pread_pwrite_and_pbf() {
    let mut bus = System18SoundBus::new(sound_rom());
    bus.write_command(0x81);
    assert!(bus.pbf());
    assert_eq!(bus.input_port(0x00df).unwrap(), 0x81);
    assert!(!bus.pbf(), "pread clears PBF");
    bus.output_port(0x00c0, 0x42).unwrap();
    assert_eq!(bus.from_sound(), 0x42);
}

/// IM 1 program: ym1 timer A IRQ -> RST 38h writes 0x55 to 0xe000; NMI at
/// 0x66 reads the latch, echoes it to `pwrite` and stores it at 0xe001.
fn program_rom() -> Arc<[u8]> {
    let mut rom = vec![0xff_u8; SYSTEM18_SOUND_ROM_BYTES];
    let main: [u8; 23] = [
        0xf3, // DI
        0x31, 0x00, 0x00, // LD SP,0000h
        0xed, 0x56, // IM 1
        0x3e, 0x24, 0xd3, 0x80, 0x3e, 0xff, 0xd3, 0x81, // timer A low
        0x3e, 0x25, 0xd3, 0x80, 0x3e, 0x03, 0xd3, 0x81, // timer A high
        0x3e, // LD A,27h (continued below)
    ];
    rom[..main.len()].copy_from_slice(&main);
    let tail: [u8; 8] = [0x27, 0xd3, 0x80, 0x3e, 0x05, 0xd3, 0x81, 0xfb]; // ..; EI
    rom[main.len()..main.len() + tail.len()].copy_from_slice(&tail);
    let spin = main.len() + tail.len();
    rom[spin..spin + 2].copy_from_slice(&[0x18, 0xfe]); // JR $
    // RST 38h: LD A,55h; LD (E000h),A; LD A,27h; OUT (80h),A; LD A,15h (reset A); OUT (81h),A; EI; RETI
    let irq: [u8; 16] = [
        0x3e, 0x55, 0x32, 0x00, 0xe0, 0x3e, 0x27, 0xd3, 0x80, 0x3e, 0x15, 0xd3, 0x81, 0xfb, 0xed,
        0x4d,
    ];
    rom[0x38..0x38 + irq.len()].copy_from_slice(&irq);
    // NMI: IN A,(C0h); OUT (C0h),A; LD (E001h),A; RETN
    let nmi: [u8; 9] = [0xdb, 0xc0, 0xd3, 0xc0, 0x32, 0x01, 0xe0, 0xed, 0x45];
    rom[0x66..0x66 + nmi.len()].copy_from_slice(&nmi);
    Arc::from(rom)
}

#[test]
fn z80_runs_irq_from_ym1_and_nmi_from_sound_command() {
    let mut board = System18SoundBoard::new(program_rom());
    board.run(20_000);
    assert!(board.fault().is_none(), "{:?}", board.fault());
    assert_eq!(board.bus().read_ram(0xe000), 0x55, "ym1 timer IRQ handled");
    board.write_command(0xa7);
    board.run(2_000);
    assert_eq!(
        board.bus().read_ram(0xe001),
        0xa7,
        "NMI handler read the latch"
    );
    assert_eq!(board.from_sound(), 0xa7);
    assert!(!board.bus().pbf());
    assert!(board.t_states() >= 22_000);
}

#[test]
fn board_state_roundtrips_through_serde() {
    let mut board = System18SoundBoard::new(program_rom());
    board.run(5_000);
    board.write_command(0x10);
    let bytes = serde_json_like(&board);
    let mut restored: System18SoundBoard = decode(&bytes);
    restored.restore_rom(program_rom()).unwrap();
    board.run(3_000);
    restored.run(3_000);
    assert_eq!(serde_json_like(&board), serde_json_like(&restored));
}

fn serde_json_like(board: &System18SoundBoard) -> Vec<u8> {
    langameos_codec::ArtifactFormat::new(*b"LGTEST01", 1, 1 << 20)
        .encode_serde::<{ 1 << 20 }, _>(board)
        .unwrap()
}

fn decode(bytes: &[u8]) -> System18SoundBoard {
    langameos_codec::ArtifactFormat::new(*b"LGTEST01", 1, 1 << 20)
        .decode_serde::<{ 1 << 20 }, _>(bytes)
        .unwrap()
}

#[test]
fn restore_rom_rejects_bad_sizes() {
    let mut board = System18SoundBoard::new(program_rom());
    assert!(board.restore_rom(Arc::from(vec![0_u8; 0x1000])).is_err());
}

/// `JR $` at 0x0000 so the Z80 idles while the chips run.
fn idle_rom() -> Arc<[u8]> {
    let mut rom = vec![0xff_u8; SYSTEM18_SOUND_ROM_BYTES];
    rom[0] = 0x18;
    rom[1] = 0xfe;
    Arc::from(rom)
}

#[test]
fn silent_board_outputs_zero_audio_at_44100() {
    let mut board = System18SoundBoard::new(idle_rom());
    board.run(140_000);
    let mut out = vec![1.0_f32; 700];
    board.take_audio(&mut out);
    assert!(out.iter().all(|&s| s == 0.0));
}

#[test]
fn rf5c68_channel_mixes_into_mono_output() {
    let mut board = System18SoundBoard::new(idle_rom());
    // Wave bank 0 = positive 0x7e; channel 0: env/pan max, step 1.0, start 0.
    board.bus.write_memory(0xc007, 0x80).unwrap();
    for addr in 0xd000..=0xdfff_u16 {
        board.bus.write_memory(addr, 0xfe).unwrap();
    }
    for (reg, value) in [
        (0x07, 0xc0),
        (0x00, 0xff),
        (0x01, 0xff),
        (0x02, 0x00),
        (0x03, 0x08),
        (0x06, 0x00),
        (0x08, 0xfe),
    ] {
        board.bus.write_memory(0xc000 + reg, value).unwrap();
    }
    board.run(140_000);
    let mut out = vec![0.0_f32; 700];
    board.take_audio(&mut out);
    assert!(
        out.iter().all(|&s| s > 0.5 && s <= 1.0),
        "first {:?}",
        &out[..4]
    );
}
#[test]
fn chip_tap_records_each_chip_at_its_native_rate() {
    let mut board = System18SoundBoard::new(idle_rom());
    board.run(1_000);
    assert!(board.take_chip_tap().is_none());
    board.set_chip_tap(true);
    let (ym0, pcm0) = (board.ym_samples(), board.pcm_samples());
    board.run(100_000);
    let (ym, pcm) = board.take_chip_tap().unwrap();
    assert_eq!(ym.len() as u64, board.ym_samples() - ym0);
    assert_eq!(pcm.len() as u64, board.pcm_samples() - pcm0);
    assert!(!ym.is_empty() && !pcm.is_empty());
    let (ym, pcm) = board.take_chip_tap().unwrap();
    assert!(ym.is_empty() && pcm.is_empty());
}

/// Evidence tap: YM register writes and `pread`s carry the Z80 T-state of
/// their instruction's start, in program order.
#[test]
fn port_log_records_ym_writes_and_command_reads() {
    let mut board = System18SoundBoard::new(program_rom());
    assert!(board.take_port_log().is_none());
    board.set_port_log(true);
    board.run(20_000);
    let log = board.take_port_log().unwrap();
    let first: Vec<(u8, u8)> = log
        .iter()
        .take(4)
        .map(|&(_, port, value)| (port, value))
        .collect();
    assert_eq!(
        first,
        [(0x80, 0x24), (0x81, 0xff), (0x80, 0x25), (0x81, 0x03)]
    );
    assert!(log.windows(2).all(|w| w[0].0 < w[1].0), "T-states increase");
    board.write_command(0xa7);
    board.run(2_000);
    let log = board.take_port_log().unwrap();
    assert!(
        log.iter()
            .any(|&(_, port, value)| (port, value) == (0xc0, 0xa7)),
        "{log:?}"
    );
}
