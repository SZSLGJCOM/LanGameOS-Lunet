//! System 18 main bus: 315-5195 regions per ROM board, region-7 misc I/O
//! (315-5296, special ports, mixing latch), the VDP window, bank writes and
//! the separate `LGS18V01` save layout.

use super::*;
use lgemu_m68k::M68kBus;
use std::sync::Arc;

const REGISTER_PAGE: u32 = 0x30_0000;

fn rom(bytes: usize) -> Arc<[u8]> {
    (0..bytes)
        .map(|i| (i >> 1) as u8 ^ (i as u8))
        .collect::<Vec<_>>()
        .into()
}

fn new_bus(board: System18RomBoard) -> System18MainBus {
    System18MainBus::new(board, rom(0x8_0000), 0xc_0000, 0x20_0000)
}

#[test]
fn large_5987_board_fetches_above_the_fixed_system16_window() {
    let mut program = vec![0_u8; 0x10_0002];
    program[0x10_0000..].copy_from_slice(&0x2323_u16.to_be_bytes());
    let mut bus = System18MainBus::new(
        System18RomBoard::Board171_5987,
        Arc::from(program),
        0x180000,
        0x800000,
    );
    let key = [0x34; crate::fd1094::FD1094_KEY_BYTES];
    bus.attach_fd1094(&key);
    reg(&mut bus, 0x13, 0xc0);
    assert_eq!(bus.read16(0xc0_0000).unwrap(), 0x2323);
    let expected = crate::fd1094::decrypt_one(0x60_0000, 0x2323, &key, 0, false);
    assert_ne!(expected, 0);
    assert_eq!(bus.read_instruction16(0xc0_0000).unwrap(), expected);
    assert_eq!(bus.fd1094.as_ref().unwrap().fetch(0x10_0000), 0);
}

#[test]
fn encrypted_program_fetches_keep_the_data_bus_raw_and_restore_irq_state() {
    let mut bus = System18MainBus::new(
        System18RomBoard::Board171_5874,
        Arc::from([0x23; 32]),
        0xc0000,
        0x200000,
    );
    let mut unprotected = bus.clone();
    bus.attach_fd1094(&[0x34; crate::fd1094::FD1094_KEY_BYTES]);
    assert_eq!(bus.read16(0).unwrap(), 0x2323);
    assert_ne!(bus.read_instruction16(0).unwrap(), 0x2323);
    bus.acknowledge_irq(4);
    assert_eq!(bus.fd1094.as_ref().unwrap().state(), 0x34);
    let state = bus.save_state().unwrap();
    bus.reset();
    assert_eq!(bus.fd1094.as_ref().unwrap().state(), 0);
    bus.load_state(&state).unwrap();
    assert_eq!(bus.fd1094.as_ref().unwrap().state(), 0x34);
    assert!(unprotected.load_state(&state).is_err());
}

fn reg(bus: &mut System18MainBus, register: u8, value: u8) {
    bus.write8(REGISTER_PAGE | (u32::from(register) << 1) | 1, value)
        .unwrap();
}

/// (size code, base) per region 0..7: ROM 0x000000 (512K), region 1 0xc00000,
/// region 2 0x200000 (512K), work RAM 0xff0000, sprites 0x100000, tile/text
/// 0x400000 (128K), palette 0x840000, misc I/O 0xa40000.
const LAYOUT: [(u8, u8); 8] = [
    (2, 0x00),
    (0, 0xc0),
    (2, 0x20),
    (0, 0xff),
    (0, 0x10),
    (1, 0x40),
    (0, 0x84),
    (0, 0xa4),
];

fn program(bus: &mut System18MainBus) {
    for (index, (size, base)) in (0_u8..).zip(LAYOUT) {
        reg(bus, 0x10 + 2 * index, size);
        reg(bus, 0x11 + 2 * index, base);
    }
}

fn mapped(board: System18RomBoard) -> System18MainBus {
    let mut bus = new_bus(board);
    program(&mut bus);
    bus
}

#[test]
fn reset_maps_the_first_rom_page_and_registers_elsewhere() {
    let bus = new_bus(System18RomBoard::Board171Shadow);
    let program = rom(0x8_0000);
    assert_eq!(
        bus.read16(0x0000).unwrap(),
        u16::from_be_bytes([program[0], program[1]])
    );
    assert_eq!(
        bus.read16(0xfffe).unwrap(),
        u16::from_be_bytes([program[0xfffe], program[0xffff]])
    );
    // Register 2 reads the running status 0x0f on the low byte, high byte open.
    assert_eq!(bus.read16(REGISTER_PAGE | 4).unwrap(), 0xff0f);
}

#[test]
fn programmed_regions_reach_rom_and_every_ram_with_mirrors() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    let program = rom(0x8_0000);
    assert_eq!(
        bus.read16(0x7_fffe).unwrap(),
        u16::from_be_bytes([program[0x7_fffe], program[0x7_ffff]])
    );
    // ROM ignores writes.
    bus.write16(0x10, 0xdead).unwrap();
    assert_eq!(
        bus.read16(0x10).unwrap(),
        u16::from_be_bytes([program[0x10], program[0x11]])
    );
    for (write, read, value) in [
        (0xff_0002, 0xff_c002, 0x1234),
        (0x10_0000, 0x10_0800, 0x5678),
        (0x40_0000, 0x40_0000, 0x9abc),
        (0x41_0000, 0x41_f000, 0xdef0),
        (0x84_0ffe, 0x84_1ffe, 0x0f0f),
    ] {
        bus.write16(write, value).unwrap();
        assert_eq!(bus.read16(read).unwrap(), value, "{write:06x}");
    }
    // Byte writes only touch their lane.
    bus.write8(0xff_0003, 0xaa).unwrap();
    assert_eq!(bus.read16(0xff_0002).unwrap(), 0x12aa);
    assert_eq!(bus.work_ram()[2..4], [0x12, 0xaa]);
}

#[test]
fn misc_io_routes_the_5296_ports_and_outputs() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    bus.set_io_inputs([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    bus.set_open_bus(0xab00);
    assert_eq!(bus.read16(0xa4_0000).unwrap(), 0xab11);
    assert_eq!(bus.read16(0xa4_000c).unwrap(), 0xab77);
    assert_eq!(bus.read16(0xa4_0010).unwrap(), 0xab53, "'S' of SEGA");
    // Ports D and H become outputs.
    bus.write16(0xa4_001e, 0x0088).unwrap();
    bus.write16(0xa4_0006, 0x0000).unwrap();
    assert!(bus.grayscale());
    assert!(!bus.flip());
    bus.write16(0xa4_0006, 0x0063).unwrap();
    assert!(!bus.grayscale());
    assert!(bus.flip());
    assert_eq!(bus.coin_counters(), 0b11);
    // Port D output now reads its latch.
    assert_eq!(bus.read16(0xa4_0006).unwrap(), 0xab63);
    bus.write16(0xa4_000e, 0x0021).unwrap();
    assert_eq!(bus.tile_banks(), [4, 5, 6, 7, 8, 9, 10, 11]);
    // CNT1 = display enable, CNT2 = VDP enable.
    assert!(!bus.display_enable());
    bus.write16(0xa4_001c, 0x0006).unwrap();
    assert!(bus.display_enable());
    assert!(bus.vdp_enable());
    // High-byte-only writes do not reach the chip.
    bus.write8(0xa4_001c, 0x00).unwrap();
    assert!(bus.vdp_enable());
}

#[test]
fn port_h_banks_only_on_5874_and_shadow() {
    for (board, banked) in [
        (System18RomBoard::Board171Shadow, true),
        (System18RomBoard::Board171_5874, true),
        (System18RomBoard::Board171_5987, false),
        (System18RomBoard::Board837_7525, false),
    ] {
        let mut bus = mapped(board);
        bus.write16(0xa4_001e, 0x0080).unwrap();
        bus.write16(0xa4_000e, 0x0010).unwrap();
        // Port H 0x10: nibbles 0/1 -> banks 0..7, the same as the reset identity.
        assert_eq!(bus.tile_banks(), [0, 1, 2, 3, 4, 5, 6, 7], "{board:?}");
        bus.write16(0xa4_000e, 0x0032).unwrap();
        let expected = if banked {
            [8, 9, 10, 11, 12, 13, 14, 15]
        } else {
            [0, 1, 2, 3, 4, 5, 6, 7]
        };
        assert_eq!(bus.tile_banks(), expected, "{board:?}");
    }
}

#[test]
fn special_ports_mixing_latch_and_custom_slot() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    bus.set_special_ports([0xfe, 0xc3]);
    bus.set_open_bus(0x4e71);
    assert_eq!(bus.read16(0xa4_2000).unwrap(), 0x00fe);
    assert_eq!(bus.read16(0xa4_2002).unwrap(), 0x00c3);
    assert_eq!(
        bus.read16(0xa4_3000).unwrap(),
        0x4e71,
        "no custom I/O: open bus"
    );
    bus.write16(0xa4_2000, 0x0105).unwrap();
    assert_eq!(bus.vdp_mixing(), 0x05);
    bus.write8(0xa4_2000, 0x07).unwrap();
    assert_eq!(bus.vdp_mixing(), 0x05, "high byte only");
}

#[test]
fn vdp_answers_in_region_1_on_shadow_and_region_2_elsewhere() {
    for (board, base) in [
        (System18RomBoard::Board171Shadow, 0xc0_0000_u32),
        (System18RomBoard::Board171_5874, 0x20_0000),
    ] {
        let mut bus = mapped(board);
        // Mode 5 (reg 1 bit 2) first: MAME ignores registers above 0x0a otherwise.
        bus.write16(base + 4, 0x8104).unwrap();
        bus.write16(base + 4, 0x8f02).unwrap();
        bus.write16(base + 4, 0x4000).unwrap();
        bus.write16(base + 4, 0x0000).unwrap();
        bus.write16(base, 0xabcd).unwrap();
        bus.write16(base, 0x1357).unwrap();
        assert_eq!(bus.vdp().vram_word(0), 0xabcd, "{board:?}");
        assert_eq!(bus.vdp().vram_word(1), 0x1357, "{board:?}");
        bus.write16(base + 4, 0x0000).unwrap();
        bus.write16(base + 4, 0x0000).unwrap();
        assert_eq!(bus.read16(base).unwrap(), 0xabcd);
        assert_eq!(
            bus.read16(base + 2).unwrap(),
            0x1357,
            "data port mirror, auto-increment"
        );
    }
    // Region 2 is empty on Shadow Dancer: writes there reach the mapper registers.
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    bus.write16(0x20_0004, 0x8104).unwrap();
    bus.write16(0x20_0004, 0x8f02).unwrap();
    assert_eq!(bus.vdp().register(0x0f), 0);
}

#[test]
fn vdp_68k_dma_reads_the_main_bus() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    bus.write16(0xff_0100, 0x1111).unwrap();
    bus.write16(0xff_0102, 0x2222).unwrap();
    let vdp = 0xc0_0000;
    // Enable DMA (reg 1 bit 4), auto-increment 2, length 2 words, source 0xff0100 >> 1.
    for word in [0x8114_u16, 0x8f02, 0x9302, 0x9400, 0x9580, 0x9680, 0x977f] {
        bus.write16(vdp + 4, word).unwrap();
    }
    bus.write16(vdp + 4, 0x4000).unwrap();
    bus.write16(vdp + 4, 0x0080).unwrap();
    assert_eq!(bus.vdp().vram_word(0), 0x1111);
    assert_eq!(bus.vdp().vram_word(1), 0x2222);
}

#[test]
fn mapper_register_effects() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    reg(&mut bus, 0x03, 0x42);
    assert_eq!(bus.take_sound_command(), Some(0x42));
    assert_eq!(bus.take_sound_command(), None);
    reg(&mut bus, 0x04, 0x0b);
    assert_eq!(bus.irq_level(), 4);
    // Register 5 = 1: write the word in regs 0/1 to the address in 0x0a-0x0c.
    for (r, v) in [
        (0x0a, 0x7f),
        (0x0b, 0x80),
        (0x0c, 0x08),
        (0x00, 0x12),
        (0x01, 0x34),
        (0x05, 0x01),
    ] {
        reg(&mut bus, r, v);
    }
    assert_eq!(bus.read16(0xff_0010).unwrap(), 0x1234);
    // Register 5 = 2: read the word at 0x07-0x09 into regs 0/1.
    bus.write16(0xff_0020, 0xbeef).unwrap();
    for (r, v) in [(0x07, 0x7f), (0x08, 0x80), (0x09, 0x10), (0x05, 0x02)] {
        reg(&mut bus, r, v);
    }
    assert_eq!(bus.read16(REGISTER_PAGE).unwrap() & 0xff, 0xbe);
    assert_eq!(bus.read16(REGISTER_PAGE | 2).unwrap() & 0xff, 0xef);
}

#[test]
fn rom_5987_and_837_7525_bank_writes_through_region_1() {
    let mut bus = mapped(System18RomBoard::Board171_5987);
    // Region 1 is the second ROM window at 0xc00000 on 171-5987.
    bus.write16(0xc0_0006, 0x0025).unwrap();
    assert_eq!(bus.tile_banks()[3], 37 % 32);
    bus.write16(0xc0_0010, 0x0001).unwrap();
    assert_eq!(bus.sprite_banks()[0..2], [2, 3]);
    bus.write16(0xc0_0012, 0x0009).unwrap();
    assert_eq!(
        bus.sprite_banks()[2..4],
        [510, 511],
        "out of range -> bank 255 pair"
    );
    let mut bus = mapped(System18RomBoard::Board837_7525);
    bus.write16(0xc0_0002, 0x0081).unwrap();
    assert_eq!(bus.tile_banks()[1], (0x81_u8 + 0x20) & 0x3f);
    // ROM board 171-5874 ignores region-1 writes.
    let mut bus = mapped(System18RomBoard::Board171_5874);
    bus.write16(0xc0_0006, 0x0025).unwrap();
    assert_eq!(bus.tile_banks(), [0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn save_layout_roundtrips_and_rejects_other_media() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    bus.write16(0xff_0000, 0x55aa).unwrap();
    bus.write16(0xa4_001e, 0x0088).unwrap();
    bus.write16(0xa4_000e, 0x0021).unwrap();
    bus.write16(0xa4_2000, 0x0003).unwrap();
    bus.write16(0xc0_0004, 0x8104).unwrap();
    bus.write16(0xc0_0004, 0x8f02).unwrap();
    let bytes = bus.save_state().unwrap();
    assert!(bytes.windows(8).any(|w| w == b"LGS18V01"));
    let mut restored = new_bus(System18RomBoard::Board171Shadow);
    restored.load_state(&bytes).unwrap();
    assert_eq!(
        restored.read16(0xff_0000).unwrap(),
        0x55aa,
        "mapping rebuilt after load"
    );
    assert_eq!(restored.tile_banks(), bus.tile_banks());
    assert_eq!(restored.vdp_mixing(), 3);
    assert_eq!(restored.vdp().register(0x0f), 2);
    assert_eq!(restored.save_state().unwrap(), bytes);
    let mut other = new_bus(System18RomBoard::Board171_5874);
    assert!(other.load_state(&bytes).is_err());
    assert!(
        new_bus(System18RomBoard::Board171Shadow)
            .load_state(&bytes[..bytes.len() - 1])
            .is_err()
    );
}
#[test]
fn mapper_sound_latch_reaches_z80_and_register_3_reads_from_sound() {
    let mut bus = new_bus(System18RomBoard::Board171Shadow);
    let mut rom = vec![0xff_u8; crate::system18_sound::SYSTEM18_SOUND_ROM_BYTES];
    // NMI 0x66: IN A,(C0h); INC A; OUT (C0h),A; RETN. Main: JR $.
    rom[0..2].copy_from_slice(&[0x18, 0xfe]);
    rom[0x66..0x6d].copy_from_slice(&[0xdb, 0xc0, 0x3c, 0xd3, 0xc0, 0xed, 0x45]);
    bus.set_sound_rom(Arc::from(rom)).unwrap();
    reg(&mut bus, 0x03, 0x3a);
    assert!(bus.sound().bus().pbf(), "write_to_sound raises PBF");
    bus.sound_mut().run(200);
    assert!(!bus.sound().bus().pbf());
    assert_eq!(bus.sound().from_sound(), 0x3b);
    assert_eq!(
        bus.read16(REGISTER_PAGE | (0x03 << 1)).unwrap() & 0xff,
        0x3b
    );
}

#[test]
fn save_state_v2_carries_sound_board() {
    let mut bus = new_bus(System18RomBoard::Board171Shadow);
    let mut rom = vec![0xff_u8; crate::system18_sound::SYSTEM18_SOUND_ROM_BYTES];
    rom[0..2].copy_from_slice(&[0x18, 0xfe]);
    rom[0x66..0x6d].copy_from_slice(&[0xdb, 0xc0, 0x3c, 0xd3, 0xc0, 0xed, 0x45]);
    let rom: Arc<[u8]> = Arc::from(rom);
    bus.set_sound_rom(Arc::clone(&rom)).unwrap();
    reg(&mut bus, 0x03, 0x10);
    bus.sound_mut().run(200);
    let bytes = bus.save_state().unwrap();
    assert_eq!(&bytes[..8], b"LGS18V01");
    let mut other = new_bus(System18RomBoard::Board171Shadow);
    other.set_sound_rom(Arc::clone(&rom)).unwrap();
    other.load_state(&bytes).unwrap();
    assert_eq!(other.sound().from_sound(), 0x11);
    assert_eq!(other.sound().t_states(), bus.sound().t_states());
    // The ROM survives the load (not embedded): the Z80 keeps running it.
    reg(&mut other, 0x03, 0x20);
    other.sound_mut().run(200);
    assert_eq!(other.sound().from_sound(), 0x21);
    // A bus without the sound ROM refuses the snapshot.
    let mut bare = new_bus(System18RomBoard::Board171Shadow);
    assert!(bare.load_state(&bytes).is_err());
}

/// MAME `screen().update_partial(screen().vpos())`: text RAM writes at 0xe80
/// and up (`segaic16 textram_w`) and tile bank / flip / display / VDP /
/// mixing / grayscale changes during the active display capture the state
/// before the first such write of an instruction; other writes, unchanged
/// latches and VBLANK lines do not.
#[test]
fn partial_update_requests_capture_pre_write_state() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    bus.write16(0xa4_001e, 0x0088).unwrap();
    bus.write16(0xa4_0006, 0x0040).unwrap();
    bus.set_raster(100, 0);
    let _ = bus.take_partial_update();
    bus.write16(0x41_0e7e, 0x1234).unwrap();
    bus.write16(0x40_0000, 0x1234).unwrap();
    bus.write16(0xa4_0006, 0x0040).unwrap();
    assert!(
        bus.take_partial_update().is_none(),
        "plain RAM and unchanged latches"
    );
    bus.write16(0x41_0e98, 0x0055).unwrap();
    bus.write16(0x41_0e9a, 0x0066).unwrap();
    let partial = bus
        .take_partial_update()
        .expect("scroll register write splits the frame");
    assert_eq!(partial.line, 100);
    assert_eq!(partial.text_ram[0xe7e..0xe80], [0x12, 0x34]);
    assert_eq!(
        partial.text_ram[0xe98..0xe9c],
        [0, 0, 0, 0],
        "pre-write state"
    );
    assert_eq!(bus.text_ram()[0xe98..0xe9c], [0, 0x55, 0, 0x66]);
    assert!(bus.take_partial_update().is_none(), "taken once");
    bus.set_raster(20, 0);
    bus.write16(0xa4_000e, 0x0021).unwrap();
    let partial = bus.take_partial_update().expect("tile bank change");
    // Port H reads 0 once the setup switches it to output (5874 banks of data 0x00).
    assert_eq!(
        (partial.line, partial.tile_banks),
        (20, [0, 1, 2, 3, 0, 1, 2, 3])
    );
    bus.write16(0xa4_0006, 0x0060).unwrap();
    let partial = bus.take_partial_update().expect("flip change");
    assert_eq!(
        (partial.flip, partial.tile_banks),
        (false, [4, 5, 6, 7, 8, 9, 10, 11])
    );
    bus.write16(0xa4_2000, 0x0005).unwrap();
    assert_eq!(
        bus.take_partial_update().expect("mixing change").vdp_mixing,
        0
    );
    bus.write16(0xa4_001c, 0x0002).unwrap();
    assert!(
        !bus.take_partial_update()
            .expect("display enable change")
            .display_enable
    );
    bus.set_raster(224, 0);
    bus.write16(0x41_0e98, 0x0077).unwrap();
    bus.write16(0xa4_000e, 0x0043).unwrap();
    assert!(
        bus.take_partial_update().is_none(),
        "VBLANK lines are outside the visible area"
    );
}
/// MAME segas18 renders each scanline (VDP alt timing `update_partial(vpos - 1)`):
/// the first video RAM write of an active line splits the frame before that
/// line, and the bytes written until the split is taken can be rolled back.
#[test]
fn video_ram_writes_split_the_frame_before_their_line() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    bus.set_raster(50, 0);
    bus.write16(0x40_0000, 0xabcd).unwrap();
    bus.write16(0x41_0000, 0x1234).unwrap();
    assert_eq!(bus.take_line_split(), Some(50));
    let mut undo = bus.take_video_undo();
    assert_eq!(
        undo,
        [
            (System18Device::TileRam, 0, 0),
            (System18Device::TileRam, 1, 0),
            (System18Device::TextRam, 0, 0),
            (System18Device::TextRam, 1, 0),
        ]
    );
    bus.swap_video_undo(&mut undo, true);
    assert_eq!(
        (&bus.tile_ram()[..2], &bus.text_ram()[..2]),
        (&[0u8, 0][..], &[0u8, 0][..]),
        "rolled back"
    );
    bus.swap_video_undo(&mut undo, false);
    assert_eq!(
        (&bus.tile_ram()[..2], &bus.text_ram()[..2]),
        (&[0xabu8, 0xcd][..], &[0x12u8, 0x34][..]),
        "reapplied"
    );
    bus.write16(0x40_0002, 0x0001).unwrap();
    assert_eq!(bus.take_line_split(), None, "one split per line");
    assert!(
        bus.take_video_undo().is_empty(),
        "nothing recorded once split"
    );
    for line in [0, 224] {
        bus.set_raster(line, 0);
        bus.write16(0x40_0004, 0x0002).unwrap();
        assert_eq!(
            bus.take_line_split(),
            None,
            "no rows above line 0 or past the display"
        );
    }
}
/// Deferred mode: the latch reaches the Z80 only when the machine delivers it.
#[test]
fn deferred_sound_commands_wait_for_the_z80_catch_up() {
    let mut bus = new_bus(System18RomBoard::Board171Shadow);
    bus.set_defer_sound_commands(true);
    reg(&mut bus, 0x03, 0x3a);
    assert!(
        !bus.sound().bus().pbf(),
        "not delivered before the catch-up"
    );
    assert_eq!(bus.take_deferred_sound_command(), Some(0x3a));
    assert_eq!(bus.take_deferred_sound_command(), None);
}

/// Evidence tap: main-CPU writes outside work RAM, in order.
#[test]
fn write_log_records_writes_outside_work_ram() {
    let mut bus = mapped(System18RomBoard::Board171Shadow);
    assert!(bus.take_write_log().is_empty());
    bus.set_write_log(true);
    bus.write16(0x41_0e98, 0x0055).unwrap();
    bus.write16(0xff_0002, 0x1111).unwrap();
    bus.write8(0xa4_001d, 0x02).unwrap();
    let log = bus.take_write_log();
    assert_eq!(log.len(), 2, "{log:x?}");
    assert_eq!(log[0], (0x41_0e98, 0x0055, 0xffff));
    assert_eq!(
        (log[1].0, log[1].1 & 0xff, log[1].2),
        (0xa4_001c, 0x02, 0x00ff)
    );
    assert!(bus.take_write_log().is_empty(), "taken once");
}
