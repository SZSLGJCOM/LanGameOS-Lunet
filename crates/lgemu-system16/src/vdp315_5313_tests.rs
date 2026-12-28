//! Expected values follow MAME 315_5313.cpp (ctrl_port_w, data_port_w/r,
//! update_code_and_address, vdp_set_register, ctrl_port_r, megadriv_read_hv_counters).

use super::Sega315_5313;

fn command(vdp: &mut Sega315_5313, first: u16, second: u16) {
    vdp.ctrl_port_w(first);
    vdp.ctrl_port_w(second);
}

/// Mode 5 (reg 1 bit 2), auto-increment `inc`.
fn mode5(inc: u8) -> Sega315_5313 {
    let mut vdp = Sega315_5313::default();
    vdp.ctrl_port_w(0x8104);
    vdp.ctrl_port_w(0x8f00 | u16::from(inc));
    vdp
}

#[test]
fn register_writes_and_mode4_lockout() {
    let mut vdp = Sega315_5313::default();
    vdp.ctrl_port_w(0x8f02);
    assert_eq!(
        vdp.register(0x0f),
        0x00,
        "reg > 10 ignored while reg1 bit 2 is clear"
    );
    vdp.ctrl_port_w(0x8a55);
    assert_eq!(vdp.register(0x0a), 0x55);
    vdp.ctrl_port_w(0x8114);
    assert_eq!(vdp.register(0x01), 0x14);
    vdp.ctrl_port_w(0x8f02);
    assert_eq!(vdp.register(0x0f), 0x02);
    vdp.ctrl_port_w(0xbf9a);
    assert_eq!(vdp.register(0x1f), 0x9a, "register number masked with 0x1f");
    assert!(!vdp.command_pending());
    assert_eq!((vdp.code(), vdp.address()), (0, 0));
}

#[test]
fn two_word_command_decodes_code_and_address() {
    let mut vdp = mode5(2);
    vdp.ctrl_port_w(0x7fff);
    assert!(vdp.command_pending());
    assert_eq!((vdp.code(), vdp.address()), (0x01, 0x3fff));
    vdp.ctrl_port_w(0x8083);
    assert!(!vdp.command_pending());
    assert_eq!(
        (vdp.code(), vdp.address()),
        (0x21, 0xffff),
        "pending word is part 2 even if it looks like a register write"
    );
    assert_eq!(vdp.register(0x00), 0x00);

    command(&mut vdp, 0x4321, 0x0003);
    assert_eq!((vdp.code(), vdp.address()), (0x01, 0xc321));
    command(&mut vdp, 0xc000, 0x0000);
    assert_eq!(vdp.code(), 0x03);
    command(&mut vdp, 0x4000, 0x0010);
    assert_eq!(vdp.code(), 0x05);
    command(&mut vdp, 0x0000, 0x0020);
    assert_eq!(vdp.code(), 0x08);
}

#[test]
fn vram_write_read_byteswap_and_wrap() {
    let mut vdp = mode5(2);
    command(&mut vdp, 0x4000, 0x0000);
    vdp.data_port_w(0x1234);
    vdp.data_port_w(0xabcd);
    assert_eq!(
        (vdp.vram_word(0), vdp.vram_word(1), vdp.address()),
        (0x1234, 0xabcd, 4)
    );

    command(&mut vdp, 0x4001, 0x0000);
    vdp.data_port_w(0x1234);
    assert_eq!(vdp.vram_word(0), 0x3412, "odd address swaps bytes");
    assert_eq!(vdp.address(), 3);

    command(&mut vdp, 0x0001, 0x0000);
    assert_eq!(vdp.data_port_r(), 0x3412, "read ignores address bit 0");
    assert_eq!(vdp.data_port_r(), 0xabcd);
    assert_eq!(vdp.address(), 5);

    command(&mut vdp, 0x7ffe, 0x0003);
    vdp.data_port_w(0x5aa5);
    vdp.data_port_w(0x0f0f);
    assert_eq!(vdp.vram_word(0x7fff), 0x5aa5);
    assert_eq!(vdp.vram_word(0), 0x0f0f, "address wraps at 0x10000");
    assert_eq!(vdp.address(), 0x0002);
}

#[test]
fn cram_write_builds_palette_lookup_and_masks_address() {
    let mut vdp = mode5(2);
    command(&mut vdp, 0xc000, 0x0000);
    vdp.data_port_w(0x0eee);
    vdp.data_port_w(0x0246);
    assert_eq!((vdp.cram_word(0), vdp.cram_word(1)), (0x0eee, 0x0246));
    assert_eq!(
        (vdp.palette_lookup(0), vdp.palette_lookup(1)),
        (0x01ff, 0x0053)
    );

    command(&mut vdp, 0xc07e, 0x0000);
    vdp.data_port_w(0x0111);
    vdp.data_port_w(0x0222);
    assert_eq!(vdp.cram_word(0x3f), 0x0111);
    assert_eq!(vdp.cram_word(0), 0x0222, "address 0x80 masks to entry 0");
    assert_eq!(vdp.address(), 0x0082);

    command(&mut vdp, 0x0002, 0x0020);
    assert_eq!(vdp.data_port_r(), 0x0246);
    assert_eq!(vdp.address(), 0x0004);
}

#[test]
fn vsram_write_and_read() {
    let mut vdp = mode5(2);
    command(&mut vdp, 0x407e, 0x0010);
    vdp.data_port_w(0x03ff);
    assert_eq!(vdp.vsram_word(0x3f), 0x03ff);
    command(&mut vdp, 0x007e, 0x0010);
    assert_eq!(vdp.data_port_r(), 0x03ff);
    assert_eq!(vdp.address(), 0x0080);
}

#[test]
fn sprite_table_copy_follows_reg5_and_rs1() {
    let mut vdp = mode5(2);
    vdp.ctrl_port_w(0x857f);
    command(&mut vdp, 0x7e00, 0x0003);
    vdp.data_port_w(0x1111);
    command(&mut vdp, 0x7ffe, 0x0003);
    vdp.data_port_w(0x2222);
    assert_eq!(
        (vdp.sprite_attribute(0), vdp.sprite_attribute(0xff)),
        (0x1111, 0x2222)
    );
    command(&mut vdp, 0x7dfe, 0x0003);
    vdp.data_port_w(0x3333);
    assert_eq!(
        vdp.sprite_attribute(0x1ff),
        0,
        "below the table base is not copied"
    );

    vdp.ctrl_port_w(0x8c01);
    command(&mut vdp, 0x7c02, 0x0003);
    vdp.data_port_w(0x4444);
    assert_eq!(
        vdp.sprite_attribute(1),
        0x4444,
        "RS1 drops reg5 bit 0 and doubles the table"
    );
    assert_eq!(vdp.vram_word(0x7e01), 0x4444);
}

#[test]
fn vram_fill_after_dma_type_2_command() {
    let mut vdp = Sega315_5313::default();
    for word in [0x8114, 0x8f01, 0x9303, 0x9400, 0x9780] {
        vdp.ctrl_port_w(word);
    }
    command(&mut vdp, 0x4000, 0x0080);
    assert_eq!(vdp.code(), 0x21);
    assert!(vdp.fill_pending());
    vdp.data_port_w(0xab12);
    assert_eq!(
        (vdp.vram_word(0), vdp.vram_word(1), vdp.vram_word(2)),
        (0xabab, 0xabab, 0)
    );
    assert_eq!(vdp.address(), 4);
    assert_eq!((vdp.register(0x13), vdp.register(0x14)), (0, 0));
    assert!(
        vdp.fill_pending(),
        "MAME clears the fill only on a control port write"
    );
    vdp.ctrl_port_w(0x8f02);
    assert!(!vdp.fill_pending());

    let mut disabled = Sega315_5313::default();
    for word in [0x8104, 0x9303, 0x9780] {
        disabled.ctrl_port_w(word);
    }
    command(&mut disabled, 0x4000, 0x0080);
    assert!(!disabled.fill_pending(), "reg1 bit 4 gates DMA");
}

#[test]
fn status_word_bits() {
    let mut vdp = Sega315_5313::default();
    assert_eq!(vdp.ctrl_port_r(0), 0x3608, "display off reads as vblank");
    assert_eq!(vdp.ctrl_port_r(401), 0x360c);
    assert_eq!(vdp.ctrl_port_r(460), 0x360c);
    assert_eq!(vdp.ctrl_port_r(461), 0x3608);
    vdp.ctrl_port_w(0x8144);
    assert_eq!(vdp.ctrl_port_r(0), 0x3600);
    vdp.set_vblank_flag(true);
    vdp.set_irq6_pending(true);
    assert_eq!(vdp.ctrl_port_r(400), 0x3688);
}

#[test]
fn hv_counter_ntsc_224_and_240() {
    let mut vdp = mode5(2);
    assert_eq!(vdp.hv_counter(0, 0), 0x0000);
    assert_eq!(vdp.hv_counter(0xe0, 0x10), 0xe010);
    assert_eq!(vdp.hv_counter(234, 0xf7), 0xeaf7);
    assert_eq!(vdp.hv_counter(235, 0), 0xe500);
    assert_eq!(vdp.hv_counter(261, 0), 0xff00);
    assert_eq!(vdp.hv_counter(262, 0), 0x0000);
    assert_eq!(
        vdp.hv_counter(-1, 0),
        0x0000,
        "negative vpos uses total_scanlines"
    );
    assert_eq!(vdp.hv_counter(10, 0xf8), 0x0aaf);
    assert_eq!(vdp.hv_counter(10, 460), 0x0a83);
    assert_eq!(
        vdp.hv_counter(10, 461),
        0x0b84,
        "past hblank counts the next line"
    );
    assert_eq!(vdp.hv_counter(261, 461), 0x0084);

    vdp.ctrl_port_w(0x810c);
    assert_eq!(vdp.hv_counter(235, 0), 0xeb00);
    assert_eq!(vdp.hv_counter(255, 0), 0xff00);
    assert_eq!(vdp.hv_counter(256, 0), 0x0000);
    assert_eq!(vdp.hv_counter(261, 0), 0x0500);
}

#[test]
fn bus_offsets_and_byte_lanes() {
    let mut vdp = mode5(2);
    assert_eq!(vdp.write(2, 0x4000, 0xffff), None);
    assert_eq!(vdp.write(3, 0x0000, 0xffff), None);
    vdp.write(0, 0x0012, 0x00ff);
    vdp.write(1, 0x3400, 0xff00);
    assert_eq!((vdp.vram_word(0), vdp.vram_word(1)), (0x1212, 0x3434));
    vdp.write(4, 0xffff, 0xffff);
    assert_eq!(vdp.address(), 4, "HV counter writes are ignored");
    assert_eq!(vdp.write(8, 0x009f, 0x00ff), Some(0x9f));
    assert_eq!(vdp.write(11, 0x9f00, 0xff00), None);

    vdp.write(2, 0x0000, 0xffff);
    vdp.write(2, 0x0000, 0xffff);
    assert_eq!(vdp.read(0, 0, 0), 0x1212);
    assert_eq!(vdp.read(1, 0, 0), 0x3434);
    assert_eq!(vdp.read(2, 0, 0), 0x3608);
    assert_eq!(vdp.read(6, 0x20, 0x30), 0x2030);
    assert_eq!(vdp.read(8, 0x20, 0x30), 0);
}

#[test]
fn reset_clears_command_state_but_keeps_memory() {
    let mut vdp = mode5(2);
    command(&mut vdp, 0x4000, 0x0000);
    vdp.data_port_w(0x1234);
    vdp.ctrl_port_w(0x4002);
    vdp.set_vblank_flag(true);
    vdp.reset();
    assert!(!vdp.command_pending());
    assert_eq!((vdp.code(), vdp.address()), (0, 0));
    assert_eq!((vdp.vram_word(0), vdp.register(0x0f)), (0x1234, 2));
    vdp.ctrl_port_w(0x8140);
    assert_eq!(vdp.ctrl_port_r(0), 0x3600, "vblank flag cleared");
}
/// MAME `insta_vram_copy`: byte copy inside VRAM, source from regs 0x15/0x16,
/// length from regs 0x13/0x14, destination advanced by reg 0xf.
fn copy_setup() -> Sega315_5313 {
    let mut vdp = mode5(2);
    command(&mut vdp, 0x4002, 0x0000);
    vdp.data_port_w(0x1122);
    vdp.data_port_w(0x3344);
    for word in [0x8114, 0x8f01, 0x9303, 0x9400, 0x9502, 0x9600, 0x97c0] {
        vdp.ctrl_port_w(word);
    }
    vdp
}

#[test]
fn vram_copy_dma_type_3() {
    let mut vdp = copy_setup();
    command(&mut vdp, 0x4100, 0x0080);
    assert_eq!(vdp.code(), 0x21);
    assert_eq!((vdp.vram_word(0x80), vdp.vram_word(0x81)), (0x1122, 0x3300));
    assert_eq!(vdp.address(), 0x0103);
    assert_eq!(vdp.register(0x13), 0x03, "copy leaves the length registers");
    assert!(!vdp.fill_pending());

    let mut copy_code = copy_setup();
    command(&mut copy_code, 0x0101, 0x00c0);
    assert_eq!(copy_code.code(), 0x30);
    assert_eq!(
        (copy_code.vram_word(0x80), copy_code.vram_word(0x81)),
        (0x0011, 0x2233)
    );
    assert_eq!(copy_code.address(), 0x0104);

    let mut disabled = copy_setup();
    disabled.ctrl_port_w(0x8104);
    command(&mut disabled, 0x4100, 0x0080);
    assert_eq!(disabled.vram_word(0x80), 0, "reg1 bit 4 gates the copy");
    assert_eq!(disabled.address(), 0x0100);

    let mut empty = copy_setup();
    empty.ctrl_port_w(0x9300);
    command(&mut empty, 0x4100, 0x0080);
    assert_eq!(
        (empty.vram_word(0x80), empty.address()),
        (0, 0x0100),
        "length 0 copies nothing"
    );
}
/// Mode 5 with DMA enabled (reg1 0x14), auto-increment 2, then `words`.
fn dma_setup(words: &[u16]) -> Sega315_5313 {
    let mut vdp = Sega315_5313::default();
    vdp.ctrl_port_w(0x8114);
    vdp.ctrl_port_w(0x8f02);
    for &word in words {
        vdp.ctrl_port_w(word);
    }
    vdp
}

fn run_dma(vdp: &mut Sega315_5313, value: impl Fn(u32) -> u16) -> (bool, Vec<u32>) {
    let mut reads = Vec::new();
    let ran = vdp.run_pending_68k_dma(&mut |address| {
        reads.push(address);
        value(address)
    });
    (ran, reads)
}

fn dma_source_regs(vdp: &Sega315_5313) -> (u8, u8, u8) {
    (vdp.register(0x15), vdp.register(0x16), vdp.register(0x17))
}

/// MAME `insta_68k_to_vram_dma` + `vdp_get_word_from_68k_mem`.
#[test]
fn dma_68k_to_vram() {
    let mut vdp = dma_setup(&[0x9303, 0x9400, 0x9500, 0x9680, 0x9700]);
    command(&mut vdp, 0x4000, 0x0080);
    assert!(vdp.pending_68k_dma());
    let (ran, reads) = run_dma(&mut vdp, |address| (address >> 1) as u16);
    assert!(ran);
    assert_eq!(reads, [0x10000, 0x10002, 0x10004]);
    assert_eq!(
        (vdp.vram_word(0), vdp.vram_word(1), vdp.vram_word(2)),
        (0x8000, 0x8001, 0x8002)
    );
    assert_eq!(
        vdp.sprite_attribute(2),
        0x8002,
        "DMA goes through the VRAM write path"
    );
    assert_eq!(vdp.address(), 6);
    assert_eq!((vdp.register(0x13), vdp.register(0x14)), (0, 0));
    assert_eq!(dma_source_regs(&vdp), (0x03, 0x80, 0x00));
    assert!(!vdp.pending_68k_dma());
    assert!(!run_dma(&mut vdp, |_| 0).0);
}

#[test]
fn dma_68k_source_wrap_and_unmapped_reads() {
    let mut vdp = dma_setup(&[0x9302, 0x9400, 0x95ff, 0x96ff, 0x977f]);
    command(&mut vdp, 0x4000, 0x0080);
    let (_, reads) = run_dma(&mut vdp, |_| 0x1234);
    assert_eq!(reads, [0xfffffe, 0xe00000], "VRAM DMA wraps to 0xe00000");
    assert_eq!(dma_source_regs(&vdp), (0x01, 0x00, 0x70));

    let mut unmapped = dma_setup(&[]);
    command(&mut unmapped, 0x4000, 0x0000);
    unmapped.data_port_w(0xffff);
    for word in [0x9301, 0x9400, 0x9500, 0x9600, 0x9720] {
        unmapped.ctrl_port_w(word);
    }
    command(&mut unmapped, 0x4000, 0x0080);
    let (ran, reads) = run_dma(&mut unmapped, |_| 0x5555);
    assert!(ran);
    assert!(
        reads.is_empty(),
        "0x400000 is outside both 68000 DMA windows"
    );
    assert_eq!(
        unmapped.vram_word(0),
        0,
        "unmapped source reads 0 (MAME: rand())"
    );

    let mut empty = dma_setup(&[0x9300, 0x9400, 0x9500, 0x9680, 0x9700]);
    command(&mut empty, 0x4000, 0x0080);
    let (_, reads) = run_dma(&mut empty, |_| 0);
    assert_eq!(reads.len(), 0x7fff, "length 0 means 0xffff bytes");
    assert_eq!(empty.address(), 0xfffe);
    assert_eq!(dma_source_regs(&empty), (0xff, 0xff, 0x00));
}

/// MAME `insta_68k_to_cram_dma` / `insta_68k_to_vsram_dma`.
#[test]
fn dma_68k_to_cram_and_vsram() {
    let mut vdp = dma_setup(&[0x9302, 0x9400, 0x9500, 0x9680, 0x9700]);
    command(&mut vdp, 0xc000, 0x0080);
    assert_eq!(vdp.code(), 0x23);
    run_dma(
        &mut vdp,
        |address| if address == 0x10000 { 0x0eee } else { 0x0246 },
    );
    assert_eq!((vdp.cram_word(0), vdp.cram_word(1)), (0x0eee, 0x0246));
    assert_eq!(
        (vdp.palette_lookup(0), vdp.palette_lookup(1)),
        (0x01ff, 0x0053)
    );
    assert_eq!(vdp.address(), 4);
    assert_eq!(dma_source_regs(&vdp), (0x02, 0x80, 0x00));

    let mut wrap = dma_setup(&[0x9302, 0x9400, 0x95ff, 0x96ff, 0x977f]);
    command(&mut wrap, 0xc000, 0x0080);
    let (_, reads) = run_dma(&mut wrap, |_| 0);
    assert_eq!(reads, [0xfffffe, 0xfe0000], "CRAM DMA wraps to 0xfe0000");
    assert_eq!(dma_source_regs(&wrap), (0x01, 0x00, 0x7f));

    let mut vsram = dma_setup(&[0x9304, 0x9400, 0x9500, 0x9680, 0x9700]);
    command(&mut vsram, 0x407c, 0x0090);
    assert_eq!((vsram.code(), vsram.address()), (0x25, 0x007c));
    let (_, reads) = run_dma(&mut vsram, |address| (address >> 1) as u16);
    assert_eq!(
        reads,
        [0x10000, 0x10002],
        "VSRAM DMA abandons at address 0x80"
    );
    assert_eq!(
        (vsram.vsram_word(0x3e), vsram.vsram_word(0x3f)),
        (0x8000, 0x8001)
    );
    assert_eq!(vsram.address(), 0x0080);
    assert_eq!(
        vsram.register(0x13),
        0x04,
        "abandoned DMA leaves the registers"
    );
    assert_eq!(dma_source_regs(&vsram), (0x00, 0x80, 0x00));
}

#[test]
fn dma_68k_requires_dma_enable() {
    let mut vdp = dma_setup(&[0x8104, 0x9303, 0x9680]);
    command(&mut vdp, 0x4000, 0x0080);
    assert!(!vdp.pending_68k_dma());
    assert!(!run_dma(&mut vdp, |_| 0).0);
}

/// Mode 5, HINT reload 2, IRQ4 enable (reg0 bit 4), display + IRQ6 enable.
fn irq_setup() -> Sega315_5313 {
    let mut vdp = Sega315_5313::default();
    for word in [0x8104, 0x8a02, 0x8014, 0x8164] {
        vdp.ctrl_port_w(word);
    }
    vdp
}

fn run_lines(vdp: &mut Sega315_5313, lines: std::ops::RangeInclusive<i32>) {
    for line in lines {
        vdp.scanline(line);
    }
}

/// MAME `megadriv_scanline_timer_callback_alt_timing`, `vdp_handle_eof`,
/// `vdp_handle_scanline_callback`.
#[test]
fn scanline_irq6_irq4_and_sound_lines() {
    let mut vdp = irq_setup();
    assert_eq!(vdp.irq4_counter(), -1);
    run_lines(&mut vdp, 0..=223);
    assert!(!vdp.irq6_pending() && !vdp.irq4_pending());
    assert_eq!(
        vdp.irq4_counter(),
        -225,
        "first frame counts down from -1 without reloading"
    );
    vdp.scanline(224);
    assert!(vdp.irq6_pending() && vdp.snd_line());
    assert_eq!(vdp.ctrl_port_r(0), 0x3688);
    assert!(!vdp.lv6_line());
    vdp.advance_ticks(31);
    assert!(!vdp.lv6_line());
    vdp.advance_ticks(1);
    assert!(vdp.lv6_line(), "IRQ6 line 32 ticks after the vblank line");
    vdp.scanline(225);
    assert!(!vdp.snd_line());
    assert_eq!(
        vdp.irq4_counter(),
        2,
        "reloaded from reg 0x0a below the active area"
    );
    run_lines(&mut vdp, 226..=261);

    vdp.scanline(0);
    assert_eq!(
        vdp.ctrl_port_r(0),
        0x3680,
        "end of frame clears vblank, not IRQ6"
    );
    vdp.scanline(1);
    assert!(!vdp.irq4_pending());
    vdp.scanline(2);
    assert!(vdp.irq4_pending());
    assert_eq!(vdp.irq4_counter(), 2);
    vdp.advance_ticks(32);
    assert!(vdp.lv4_line());

    vdp.irq_ack();
    assert!(!vdp.irq6_pending() && !vdp.lv6_line());
    assert!(
        vdp.irq4_pending() && vdp.lv4_line(),
        "IRQ6 is acknowledged first"
    );
    vdp.irq_ack();
    assert!(!vdp.irq4_pending() && !vdp.lv4_line());
}

#[test]
fn irq_enable_register_writes() {
    let mut vdp = irq_setup();
    vdp.ctrl_port_w(0x8144);
    run_lines(&mut vdp, 0..=224);
    vdp.advance_ticks(32);
    assert!(
        vdp.irq6_pending() && !vdp.lv6_line(),
        "IRQ6 disabled when the timer fires"
    );
    vdp.irq_ack();
    assert!(vdp.irq6_pending(), "ack ignores a disabled IRQ6");
    vdp.ctrl_port_w(0x8164);
    vdp.advance_ticks(15);
    assert!(!vdp.lv6_line());
    vdp.advance_ticks(1);
    assert!(
        vdp.lv6_line(),
        "enabling with IRQ6 pending raises it 16 ticks later"
    );
    vdp.ctrl_port_w(0x8144);
    assert!(!vdp.lv6_line());

    let mut hint = irq_setup();
    hint.ctrl_port_w(0x8004);
    run_lines(&mut hint, 0..=261);
    run_lines(&mut hint, 0..=2);
    assert!(hint.irq4_pending());
    hint.advance_ticks(32);
    assert!(
        !hint.lv4_line(),
        "IRQ4 timer is not armed while reg0 bit 4 is clear"
    );
    hint.ctrl_port_w(0x8014);
    hint.advance_ticks(16);
    assert!(hint.lv4_line());
    hint.ctrl_port_w(0x8004);
    assert!(!hint.lv4_line());
}

#[test]
fn interlace_mode_from_reg_0c_at_end_of_frame() {
    let mut vdp = irq_setup();
    vdp.ctrl_port_w(0x8c02);
    assert_eq!(vdp.ctrl_port_r(0), 0x3600);
    vdp.scanline(0);
    assert_eq!(
        vdp.ctrl_port_r(0),
        0x3600,
        "imode 1, odd frame 1 reads bit 4 clear"
    );
    run_lines(&mut vdp, 1..=261);
    vdp.scanline(0);
    assert_eq!(
        vdp.ctrl_port_r(0),
        0x3690,
        "even frame sets bit 4; IRQ6 from line 224 still pending"
    );

    let mut double = irq_setup();
    double.ctrl_port_w(0x8c06);
    run_lines(&mut double, 0..=225);
    assert!(!double.irq6_pending(), "imode 3 doubles the vblank line");
    assert_eq!(double.irq4_counter(), 4, "imode 3 doubles the HINT reload");
    run_lines(&mut double, 226..=448);
    assert!(double.irq6_pending());
}
