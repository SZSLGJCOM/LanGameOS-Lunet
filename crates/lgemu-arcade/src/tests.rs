use super::*;
use lgemu_m68k::Cpu68000Lite;
use sha2::{Digest, Sha256};

#[test]
fn registered_archive_identity_is_only_a_case_insensitive_zip_name_hint() {
    assert_eq!(
        registered_archive_set_id(Path::new("D:/games/arcade/SF2.ZIP")),
        Some("sf2")
    );
    assert_eq!(registered_archive_set_id(Path::new("sf2.7z")), None);
    assert_eq!(registered_archive_set_id(Path::new("unknown.zip")), None);
}

#[test]
fn registered_cps1_layouts_expose_their_presentation_orientation_before_runtime_creation() {
    assert_eq!(
        cps1_display_rotation_for_layout("1941"),
        Some(ArcadeDisplayRotation::CounterClockwise90)
    );
    assert_eq!(
        cps1_display_rotation_for_layout("sf2"),
        Some(ArcadeDisplayRotation::None)
    );
    assert_eq!(cps1_display_rotation_for_layout("not-registered"), None);
}

#[test]
fn registered_cps1_layouts_expose_player_titles_without_replacing_set_ids() {
    assert_eq!(cps1_title_for_layout("sf2"), Some("Street Fighter II"));
    assert_eq!(
        cps1_title_for_layout("sf2ua"),
        Some("Street Fighter II (US)")
    );
    assert_eq!(cps1_title_for_layout("not-registered"), None);
}

#[test]
fn canonical_cps1_root_uses_verified_parent_lineage_not_archive_identity() {
    assert_eq!(
        canonical_cps1_root_for_verified_layout_ids(&["sf2ua", "sf2"]),
        Some("sf2")
    );
    assert_eq!(
        canonical_cps1_root_for_verified_layout_ids(&["sf2ua"]),
        None
    );
    assert_eq!(
        canonical_cps1_root_for_verified_layout_ids(&["sf2", "1941"]),
        None
    );
}

#[test]
fn synthetic_rom_boots_and_soaks() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    assert_eq!(console.game_title(), "SYNTH ARCADE");
    assert_eq!(console.board_id(), ArcadeBoardId::LgarcM68kV1);
    let summary = console.run_soak_frame(ArcadeFrameInput::default()).unwrap();
    assert_eq!(summary.frame, 1);
    assert!(summary.executed_instructions > 0);
    assert!(summary.sound_sample_count > 0);
    assert!(
        console
            .drain_audio_samples()
            .iter()
            .any(|sample| *sample != 0.0)
    );
    assert_eq!(console.framebuffer().len(), FRAME_BUFFER_LEN);
}

#[test]
fn m68k_moveq_addq_and_bra_loop() {
    let mut memory = memory::Memory::new();
    // MOVEQ #42, D0 ; ADDQ #8, D0 ; BRA.S .
    memory.write16(0x100, 0x702A).unwrap();
    memory.write16(0x102, 0x5040).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 42);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 50);
    let pc_before = cpu.pc;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, pc_before);
}

#[test]
fn m68k_clr_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0xDEAD_BEEF).unwrap();
    memory.write16(0x100, 0x4290).unwrap(); // clr.l (a0)
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 0);
}

#[test]
fn m68k_addq_subq_an_and_move_postinc() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 10).unwrap();
    memory.write16(0x100, 0x5290).unwrap(); // addq.l #1, (a0)
    memory.write16(0x102, 0x5590).unwrap(); // subq.l #2, (a0)
    memory.write16(0x104, 0x20C1).unwrap(); // move.l d1, (a0)+
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.d[1] = 0xABCD_EF01;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 11);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 9);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 0xABCD_EF01);
    assert_eq!(cpu.a[0], 0x204);
}

#[test]
fn m68k_neg_not_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 5).unwrap();
    memory.write32(0x204, 0xFFFF_0000).unwrap();
    memory.write16(0x100, 0x4490).unwrap(); // neg.l (a0)
    memory.write16(0x102, 0x4691).unwrap(); // not.l (a1)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x204;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 0u32.wrapping_sub(5));
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x204).unwrap(), 0x0000_FFFF);
}

#[test]
fn m68k_eor_dn_to_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0xFF00_FF00).unwrap();
    memory.write16(0x100, 0xB190).unwrap(); // eor.l d0, (a0)
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x00FF_00FF;
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 0xFFFF_FFFF);
}

#[test]
fn m68k_and_or_dn_to_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0x00FF_00FF).unwrap();
    memory.write32(0x204, 0x0F0F_0F0F).unwrap();
    // AND.L D0, (A0) ; OR.L D1, (A1)
    memory.write16(0x100, 0xC190).unwrap();
    memory.write16(0x102, 0x8391).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_FFFF;
    cpu.d[1] = 0xF000_0000;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x204;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 0x0000_00FF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x204).unwrap(), 0xFF0F_0F0F);
}

#[test]
fn m68k_and_or_b_w_dn_to_an_postinc() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0xF0).unwrap();
    memory.write16(0x202, 0x0F0F).unwrap();
    memory.write8(0x204, 0x0F).unwrap();
    memory.write16(0x206, 0xF000).unwrap();
    memory.write16(0x100, 0xC118).unwrap(); // and.b d0, (a0)+
    memory.write16(0x102, 0xC159).unwrap(); // and.w d0, (a1)+
    memory.write16(0x104, 0x811A).unwrap(); // or.b d0, (a2)+
    memory.write16(0x106, 0x815B).unwrap(); // or.w d0, (a3)+
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0F;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.a[2] = 0x204;
    cpu.a[3] = 0x206;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0x00);
    assert_eq!(cpu.a[0], 0x201);
    cpu.d[0] = 0x00F0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x0000);
    assert_eq!(cpu.a[1], 0x204);
    cpu.d[0] = 0xF0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x204).unwrap(), 0xFF);
    assert_eq!(cpu.a[2], 0x205);
    cpu.d[0] = 0x00FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x206).unwrap(), 0xF0FF);
    assert_eq!(cpu.a[3], 0x208);
}

#[test]
fn m68k_add_sub_l_dn_to_abs_w() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 10).unwrap();
    memory.write32(0x304, 20).unwrap();
    memory.write16(0x100, 0xD1B8).unwrap(); // add.l d0, (xxx).w
    memory.write16(0x102, 0x0300).unwrap();
    memory.write16(0x104, 0x91B8).unwrap(); // sub.l d0, (xxx).w
    memory.write16(0x106, 0x0304).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 15);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 15);
}

#[test]
fn m68k_cmpm_b_w_l() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0x10).unwrap();
    memory.write8(0x201, 0x05).unwrap();
    memory.write16(0x210, 0x1000).unwrap();
    memory.write16(0x212, 0x1000).unwrap();
    memory.write32(0x220, 20).unwrap();
    memory.write32(0x224, 20).unwrap();
    memory.write16(0x100, 0xB109).unwrap(); // cmpm.b (a1)+,(a0)+
    memory.write16(0x102, 0xB34A).unwrap(); // cmpm.w (a2)+,(a1)+
    memory.write16(0x104, 0xB58B).unwrap(); // cmpm.l (a3)+,(a2)+
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x201;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 0x201);
    assert_eq!(cpu.a[1], 0x202);
    assert_eq!(cpu.sr & 0x0004, 0); // 0x10-0x05 != 0
    cpu.a[1] = 0x210;
    cpu.a[2] = 0x212;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0x212);
    assert_eq!(cpu.a[2], 0x214);
    assert_eq!(cpu.sr & 0x0004, 0x0004); // equal
    cpu.a[2] = 0x220;
    cpu.a[3] = 0x224;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[2], 0x224);
    assert_eq!(cpu.a[3], 0x228);
    assert_eq!(cpu.sr & 0x0004, 0x0004);
}

#[test]
fn m68k_logic_b_w_dn_to_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write8(0x210, 0xF0).unwrap();
    memory.write16(0x220, 0x0F0F).unwrap();
    memory.write8(0x230, 0x0F).unwrap();
    memory.write16(0x240, 0xF000).unwrap();
    memory.write8(0x250, 0xAA).unwrap();
    memory.write16(0x260, 0x55AA).unwrap();
    memory.write16(0x100, 0xC128).unwrap(); // and.b d0, (0x10,a0)
    memory.write16(0x102, 0x0010).unwrap();
    memory.write16(0x104, 0xC168).unwrap(); // and.w d0, (0x20,a0)
    memory.write16(0x106, 0x0020).unwrap();
    memory.write16(0x108, 0x8128).unwrap(); // or.b d0, (0x30,a0)
    memory.write16(0x10A, 0x0030).unwrap();
    memory.write16(0x10C, 0x8168).unwrap(); // or.w d0, (0x40,a0)
    memory.write16(0x10E, 0x0040).unwrap();
    memory.write16(0x110, 0xB128).unwrap(); // eor.b d0, (0x50,a0)
    memory.write16(0x112, 0x0050).unwrap();
    memory.write16(0x114, 0xB168).unwrap(); // eor.w d0, (0x60,a0)
    memory.write16(0x116, 0x0060).unwrap();
    memory.write16(0x118, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0F;
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x210).unwrap(), 0x00);
    cpu.d[0] = 0x00F0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x220).unwrap(), 0x0000);
    cpu.d[0] = 0xF0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x230).unwrap(), 0xFF);
    cpu.d[0] = 0x00FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x240).unwrap(), 0xF0FF);
    cpu.d[0] = 0x55;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x250).unwrap(), 0xFF);
    cpu.d[0] = 0xAA55;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x260).unwrap(), 0xFFFF);
}

#[test]
fn m68k_add_sub_b_w_dn_to_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write8(0x210, 0x10).unwrap();
    memory.write16(0x220, 0x1000).unwrap();
    memory.write8(0x230, 0x20).unwrap();
    memory.write16(0x240, 0x2000).unwrap();
    memory.write16(0x100, 0xD128).unwrap(); // add.b d0, (0x10,a0)
    memory.write16(0x102, 0x0010).unwrap();
    memory.write16(0x104, 0xD168).unwrap(); // add.w d0, (0x20,a0)
    memory.write16(0x106, 0x0020).unwrap();
    memory.write16(0x108, 0x9128).unwrap(); // sub.b d0, (0x30,a0)
    memory.write16(0x10A, 0x0030).unwrap();
    memory.write16(0x10C, 0x9168).unwrap(); // sub.w d0, (0x40,a0)
    memory.write16(0x10E, 0x0040).unwrap();
    memory.write16(0x110, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x05;
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x210).unwrap(), 0x15);
    cpu.d[0] = 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x220).unwrap(), 0x1010);
    cpu.d[0] = 0x05;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x230).unwrap(), 0x1B);
    cpu.d[0] = 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x240).unwrap(), 0x1FF0);
}

#[test]
fn m68k_logic_l_dn_to_an_postinc() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0x00FF_00FF).unwrap();
    memory.write32(0x204, 0x0F0F_0F0F).unwrap();
    memory.write32(0x208, 0xFF00_FF00).unwrap();
    memory.write16(0x100, 0xC198).unwrap(); // and.l d0, (a0)+
    memory.write16(0x102, 0x8199).unwrap(); // or.l d0, (a1)+
    memory.write16(0x104, 0xB19A).unwrap(); // eor.l d0, (a2)+
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_FFFF;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x204;
    cpu.a[2] = 0x208;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 0x0000_00FF);
    assert_eq!(cpu.a[0], 0x204);
    cpu.d[0] = 0xF000_0000;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x204).unwrap(), 0xFF0F_0F0F);
    assert_eq!(cpu.a[1], 0x208);
    cpu.d[0] = 0x00FF_00FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x208).unwrap(), 0xFFFF_FFFF);
    assert_eq!(cpu.a[2], 0x20C);
}

#[test]
fn m68k_logic_l_dn_to_an_predec() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0x00FF_00FF).unwrap();
    memory.write32(0x204, 0x0F0F_0F0F).unwrap();
    memory.write32(0x208, 0xFF00_FF00).unwrap();
    memory.write16(0x100, 0xC1A0).unwrap(); // and.l d0, -(a0)
    memory.write16(0x102, 0x81A1).unwrap(); // or.l d0, -(a1)
    memory.write16(0x104, 0xB1A2).unwrap(); // eor.l d0, -(a2)
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_FFFF;
    cpu.a[0] = 0x204;
    cpu.a[1] = 0x208;
    cpu.a[2] = 0x20C;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 0x0000_00FF);
    assert_eq!(cpu.a[0], 0x200);
    cpu.d[0] = 0xF000_0000;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x204).unwrap(), 0xFF0F_0F0F);
    assert_eq!(cpu.a[1], 0x204);
    cpu.d[0] = 0x00FF_00FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x208).unwrap(), 0xFFFF_FFFF);
    assert_eq!(cpu.a[2], 0x208);
}

#[test]
fn m68k_add_sub_l_dn_to_an_postinc() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 10).unwrap();
    memory.write32(0x204, 20).unwrap();
    memory.write16(0x100, 0xD198).unwrap(); // add.l d0, (a0)+
    memory.write16(0x102, 0x9199).unwrap(); // sub.l d0, (a1)+
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x204;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 15);
    assert_eq!(cpu.a[0], 0x204);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x204).unwrap(), 15);
    assert_eq!(cpu.a[1], 0x208);
}

#[test]
fn m68k_and_or_b_w_dn_to_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0xF0).unwrap();
    memory.write16(0x202, 0x0F0F).unwrap();
    memory.write8(0x204, 0x0F).unwrap();
    memory.write16(0x206, 0xF000).unwrap();
    memory.write16(0x100, 0xC110).unwrap(); // and.b d0, (a0)
    memory.write16(0x102, 0xC151).unwrap(); // and.w d0, (a1)
    memory.write16(0x104, 0x8112).unwrap(); // or.b d0, (a2)
    memory.write16(0x106, 0x8153).unwrap(); // or.w d0, (a3)
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0F;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.a[2] = 0x204;
    cpu.a[3] = 0x206;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0x00);
    cpu.d[0] = 0x00F0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x0000);
    cpu.d[0] = 0xF0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x204).unwrap(), 0xFF);
    cpu.d[0] = 0x00FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x206).unwrap(), 0xF0FF);
}

#[test]
fn m68k_cmp_an_to_dn() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 10).unwrap();
    // CMP.L (A0), D0 ; BEQ +2; MOVEQ #1,D1 ; MOVEQ #2,D1
    memory.write16(0x100, 0xB090).unwrap();
    memory.write16(0x102, 0x6702).unwrap(); // beq.s +2
    memory.write16(0x104, 0x7201).unwrap(); // moveq #1, d1
    memory.write16(0x106, 0x7202).unwrap(); // moveq #2, d1
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 10;
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap(); // CMP equal → Z set
    assert_ne!(cpu.sr & 0x0004, 0);
    cpu.step(&mut memory).unwrap(); // BEQ taken
    assert_eq!(cpu.pc, 0x106);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 2);
}

#[test]
fn m68k_cmp_b_w_an() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0x10).unwrap();
    memory.write16(0x202, 0x0020).unwrap();
    memory.write16(0x100, 0xB010).unwrap(); // cmp.b (a0), d0
    memory.write16(0x102, 0xB051).unwrap(); // cmp.w (a1), d0 — a1, use d0 vs word
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x10;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.step(&mut memory).unwrap();
    assert_ne!(cpu.sr & 0x0004, 0); // Z
    cpu.d[0] = 0x20;
    cpu.step(&mut memory).unwrap();
    assert_ne!(cpu.sr & 0x0004, 0);
}

#[test]
fn m68k_movea_an_and_tst_an() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0x0000_0400).unwrap();
    memory.write32(0x400, 0xABCD_0000).unwrap();
    // MOVEA.L (A0), A1 ; TST.L (A1)
    memory.write16(0x100, 0x2250).unwrap();
    memory.write16(0x102, 0x4A91).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0x400);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0); // Z clear
    assert_ne!(cpu.sr & 0x0008, 0); // N set
}

#[test]
fn m68k_rol_ror_imm() {
    let mut memory = memory::Memory::new();
    // ROL.L #4, D0 ; ROR.L #4, D1
    memory.write16(0x100, 0xE998).unwrap();
    memory.write16(0x102, 0xE899).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_5678;
    cpu.d[1] = 0x1234_5678;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x2345_6781);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x8123_4567);
}

#[test]
fn m68k_lsr_asr_imm() {
    let mut memory = memory::Memory::new();
    // LSR.L #2, D0 ; ASR.L #1, D1
    memory.write16(0x100, 0xE488).unwrap(); // LSR.L #2, D0
    memory.write16(0x102, 0xE281).unwrap(); // ASR.L #1, D1
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_0010;
    cpu.d[1] = 0xFFFF_FFFC_u32; // -4
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 4);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1] as i32, -2);
}

#[test]
fn m68k_sub_dn_to_an_and_asl() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 20).unwrap();
    // SUB.L D0, (A0) ; ASL.L #2, D1
    memory.write16(0x100, 0x9190).unwrap();
    memory.write16(0x102, 0xE581).unwrap(); // ASL.L #2, D1 = 1110 010 1 10 0 00 001
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.d[1] = 3;
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 15);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 12);
}

#[test]
fn m68k_add_dn_to_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 10).unwrap();
    // ADD.L D0, (A0)
    memory.write16(0x100, 0xD190).unwrap();
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 15);
}

#[test]
fn m68k_add_sub_b_dn_to_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0x10).unwrap();
    memory.write8(0x201, 0x20).unwrap();
    memory.write16(0x100, 0xD110).unwrap(); // add.b d0, (a0)
    memory.write16(0x102, 0x9111).unwrap(); // sub.b d0, (a1)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x05;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x201;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0x15);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x201).unwrap(), 0x1B);
}

#[test]
fn m68k_add_sub_w_dn_to_an_mem() {
    let mut memory = memory::Memory::new();
    memory.write16(0x200, 0x1000).unwrap();
    memory.write16(0x202, 0x2000).unwrap();
    memory.write16(0x100, 0xD150).unwrap(); // add.w d0, (a0)
    memory.write16(0x102, 0x9151).unwrap(); // sub.w d0, (a1)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0010;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x200).unwrap(), 0x1010);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x1FF0);
}

#[test]
fn m68k_logic_b_w_dn_to_an_predec() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0xF0).unwrap();
    memory.write16(0x202, 0x0F0F).unwrap();
    memory.write8(0x204, 0x0F).unwrap();
    memory.write16(0x206, 0xF000).unwrap();
    memory.write8(0x208, 0xAA).unwrap();
    memory.write16(0x20A, 0x55AA).unwrap();
    memory.write16(0x100, 0xC120).unwrap(); // and.b d0, -(a0)
    memory.write16(0x102, 0xC161).unwrap(); // and.w d0, -(a1)
    memory.write16(0x104, 0x8122).unwrap(); // or.b d0, -(a2)
    memory.write16(0x106, 0x8163).unwrap(); // or.w d0, -(a3)
    memory.write16(0x108, 0xB124).unwrap(); // eor.b d0, -(a4)
    memory.write16(0x10A, 0xB165).unwrap(); // eor.w d0, -(a5)
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0F;
    cpu.a[0] = 0x201;
    cpu.a[1] = 0x204;
    cpu.a[2] = 0x205;
    cpu.a[3] = 0x208;
    cpu.a[4] = 0x209;
    cpu.a[5] = 0x20C;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0x00);
    assert_eq!(cpu.a[0], 0x200);
    cpu.d[0] = 0x00F0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x0000);
    assert_eq!(cpu.a[1], 0x202);
    cpu.d[0] = 0xF0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x204).unwrap(), 0xFF);
    assert_eq!(cpu.a[2], 0x204);
    cpu.d[0] = 0x00FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x206).unwrap(), 0xF0FF);
    assert_eq!(cpu.a[3], 0x206);
    cpu.d[0] = 0x55;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x208).unwrap(), 0xFF);
    assert_eq!(cpu.a[4], 0x208);
    cpu.d[0] = 0xAA55;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x20A).unwrap(), 0xFFFF);
    assert_eq!(cpu.a[5], 0x20A);
}

#[test]
fn m68k_add_sub_l_dn_to_an_predec() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 10).unwrap();
    memory.write32(0x204, 20).unwrap();
    memory.write16(0x100, 0xD1A0).unwrap(); // add.l d0, -(a0)
    memory.write16(0x102, 0x91A1).unwrap(); // sub.l d0, -(a1)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.a[0] = 0x204;
    cpu.a[1] = 0x208;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x200).unwrap(), 15);
    assert_eq!(cpu.a[0], 0x200);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x204).unwrap(), 15);
    assert_eq!(cpu.a[1], 0x204);
}

#[test]
fn m68k_add_sub_b_w_dn_to_an_predec() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0x10).unwrap();
    memory.write16(0x202, 0x1000).unwrap();
    memory.write8(0x204, 0x20).unwrap();
    memory.write16(0x206, 0x2000).unwrap();
    memory.write16(0x100, 0xD120).unwrap(); // add.b d0, -(a0)
    memory.write16(0x102, 0xD161).unwrap(); // add.w d0, -(a1)
    memory.write16(0x104, 0x9122).unwrap(); // sub.b d0, -(a2)
    memory.write16(0x106, 0x9163).unwrap(); // sub.w d0, -(a3)
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x05;
    cpu.a[0] = 0x201;
    cpu.a[1] = 0x204;
    cpu.a[2] = 0x205;
    cpu.a[3] = 0x208;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0x15);
    assert_eq!(cpu.a[0], 0x200);
    cpu.d[0] = 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x1010);
    assert_eq!(cpu.a[1], 0x202);
    cpu.d[0] = 0x05;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x204).unwrap(), 0x1B);
    assert_eq!(cpu.a[2], 0x204);
    cpu.d[0] = 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x206).unwrap(), 0x1FF0);
    assert_eq!(cpu.a[3], 0x206);
}

#[test]
fn m68k_eor_b_w_dn_to_an_postinc() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0xF0).unwrap();
    memory.write16(0x202, 0x00FF).unwrap();
    memory.write16(0x100, 0xB118).unwrap(); // eor.b d0, (a0)+
    memory.write16(0x102, 0xB159).unwrap(); // eor.w d0, (a1)+
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0F;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0xFF);
    assert_eq!(cpu.a[0], 0x201);
    cpu.d[0] = 0x00F0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x000F);
    assert_eq!(cpu.a[1], 0x204);
}

#[test]
fn m68k_add_sub_b_w_dn_to_an_postinc() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0x10).unwrap();
    memory.write16(0x202, 0x1000).unwrap();
    memory.write8(0x204, 0x20).unwrap();
    memory.write16(0x206, 0x2000).unwrap();
    memory.write16(0x100, 0xD118).unwrap(); // add.b d0, (a0)+
    memory.write16(0x102, 0xD159).unwrap(); // add.w d0, (a1)+
    memory.write16(0x104, 0x911A).unwrap(); // sub.b d0, (a2)+
    memory.write16(0x106, 0x915B).unwrap(); // sub.w d0, (a3)+
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x05;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.a[2] = 0x204;
    cpu.a[3] = 0x206;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0x15);
    assert_eq!(cpu.a[0], 0x201);
    cpu.d[0] = 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x1010);
    assert_eq!(cpu.a[1], 0x204);
    cpu.d[0] = 0x05;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x204).unwrap(), 0x1B);
    assert_eq!(cpu.a[2], 0x205);
    cpu.d[0] = 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x206).unwrap(), 0x1FF0);
    assert_eq!(cpu.a[3], 0x208);
}

#[test]
fn m68k_movem_push_pop() {
    let mut memory = memory::Memory::new();
    // MOVEM.L D0-D1/A0, -(A7) ; MOVEM.L (A7)+, D2-D3/A1
    memory.write16(0x100, 0x48E7).unwrap();
    memory.write16(0x102, 0xC080).unwrap(); // D0,D1,A0 (-(An) mask: bit 15 = D0)
    memory.write16(0x104, 0x4CDF).unwrap();
    memory.write16(0x106, 0x020C).unwrap(); // D2,D3,A1
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x400;
    cpu.d[0] = 0x1111;
    cpu.d[1] = 0x2222;
    cpu.a[0] = 0x3333;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[7], 0x3F4);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[2], 0x1111);
    assert_eq!(cpu.d[3], 0x2222);
    assert_eq!(cpu.a[1], 0x3333);
    assert_eq!(cpu.a[7], 0x400);
}

#[test]
fn m68k_lea_an_and_movea_imm() {
    let mut memory = memory::Memory::new();
    // LEA (A0), A1 ; MOVEA.L #$300, A2
    memory.write16(0x100, 0x43D0).unwrap();
    memory.write16(0x102, 0x247C).unwrap();
    memory.write32(0x104, 0x0000_0300).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0x200);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[2], 0x300);
}

#[test]
fn m68k_add_sub_an_to_dn() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 5).unwrap();
    memory.write32(0x204, 3).unwrap();
    // ADD.L (A0), D0 ; SUB.L (A1), D0
    memory.write16(0x100, 0xD090).unwrap();
    memory.write16(0x102, 0x9091).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 10;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x204;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 15);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 12);
}

#[test]
fn m68k_add_sub_b_w_an() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 5).unwrap();
    memory.write16(0x202, 3).unwrap();
    memory.write16(0x100, 0xD010).unwrap(); // add.b (a0), d0
    memory.write16(0x102, 0x9051).unwrap(); // sub.w (a1), d0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x100;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x105);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x102);
}

#[test]
fn m68k_and_or_an_to_dn() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0x0000_00F0).unwrap();
    memory.write16(0x204, 0x0F0F).unwrap();
    memory.write16(0x100, 0xC090).unwrap(); // and.l (a0), d0
    memory.write16(0x102, 0x8051).unwrap(); // or.w (a1), d0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_FF00;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x204;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x0000_0000);
    cpu.d[0] = 0xF000;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xFF0F);
}

#[test]
fn m68k_eor_b_w_an() {
    let mut memory = memory::Memory::new();
    memory.write8(0x200, 0xF0).unwrap();
    memory.write16(0x202, 0x00FF).unwrap();
    memory.write16(0x100, 0xB110).unwrap(); // eor.b d0, (a0)
    memory.write16(0x102, 0xB151).unwrap(); // eor.w d0, (a1)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0F;
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x202;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x200).unwrap(), 0xFF);
    cpu.d[0] = 0x00F0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x202).unwrap(), 0x000F);
}

#[test]
fn m68k_asl_lsr_word() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE340).unwrap(); // asl.w #1, d0
    memory.write16(0x102, 0xE249).unwrap(); // lsr.w #1, d1
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_4000;
    cpu.d[1] = 0x1234_8002;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_8000);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x1234_4001);
}

#[test]
fn m68k_asr_rol_word() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE240).unwrap(); // asr.w #1, d0
    memory.write16(0x102, 0xE359).unwrap(); // rol.w #1, d1
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_8000;
    cpu.d[1] = 0x1234_8001;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_C000);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x1234_0003);
}

#[test]
fn m68k_ror_word() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE258).unwrap(); // ror.w #1, d0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_8001;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_C000);
}

#[test]
fn m68k_asl_lsr_word_reg() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE360).unwrap(); // asl.w d1, d0
    memory.write16(0x102, 0xE268).unwrap(); // lsr.w d1, d0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0001;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0002);
    cpu.d[0] = 0xABCD_8002;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_4001);
}

#[test]
fn m68k_asl_lsr_byte_reg() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE320).unwrap(); // asl.b d1, d0
    memory.write16(0x102, 0xE228).unwrap(); // lsr.b d1, d0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0001;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0002);
    cpu.d[0] = 0xABCD_0082;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0041);
}

#[test]
fn m68k_asr_rol_byte_reg() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE220).unwrap(); // asr.b d1, d0
    memory.write16(0x102, 0xE338).unwrap(); // rol.b d1, d0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0080;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_00C0);
    cpu.d[0] = 0x1234_0081;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_0003);
}

#[test]
fn m68k_ror_byte_reg() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE238).unwrap(); // ror.b d1, d0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_0081;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_00C0);
}

#[test]
fn m68k_asr_rol_word_reg() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE260).unwrap(); // asr.w d1, d0
    memory.write16(0x102, 0xE378).unwrap(); // rol.w d1, d0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_8000;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_C000);
    cpu.d[0] = 0x1234_8001;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_0003);
}

#[test]
fn m68k_ror_word_reg() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE278).unwrap(); // ror.w d1, d0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_8001;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_C000);
}

#[test]
fn m68k_asl_byte() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE300).unwrap(); // asl.b #1, d0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0040;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0080);
}

#[test]
fn m68k_lsr_byte() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE208).unwrap(); // lsr.b #1, d0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0081;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0040);
}

#[test]
fn m68k_asr_byte() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE200).unwrap(); // asr.b #1, d0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0080;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_00C0);
}

#[test]
fn m68k_rol_ror_byte() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xE318).unwrap(); // rol.b #1, d0
    memory.write16(0x102, 0xE219).unwrap(); // ror.b #1, d1
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0081;
    cpu.d[1] = 0x1234_0081;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0003);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x1234_00C0);
}

#[test]
fn m68k_move_an_modes() {
    let mut memory = memory::Memory::new();
    memory.write32(0x200, 0x1111_2222).unwrap();
    memory.write32(0x204, 0x3333_4444).unwrap();
    // MOVE.L (A0), D0 ; MOVE.L (A1)+, D1 ; MOVE.L D2, (A2) ; MOVE.L D3, -(A3)
    memory.write16(0x100, 0x2010).unwrap();
    memory.write16(0x102, 0x2219).unwrap();
    memory.write16(0x104, 0x2482).unwrap();
    memory.write16(0x106, 0x2703).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.a[1] = 0x200;
    cpu.a[2] = 0x300;
    cpu.a[3] = 0x310;
    cpu.d[2] = 0xAAAA_BBBB;
    cpu.d[3] = 0xCCCC_DDDD;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1111_2222);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x1111_2222);
    assert_eq!(cpu.a[1], 0x204);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0xAAAA_BBBB);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[3], 0x30C);
    assert_eq!(memory.read32(0x30C).unwrap(), 0xCCCC_DDDD);
}

#[test]
fn m68k_move_add_sub_dn() {
    let mut memory = memory::Memory::new();
    // MOVE.L D1, D0 ; ADD.L D2, D0 ; SUB.L D3, D0
    memory.write16(0x100, 0x2001).unwrap();
    memory.write16(0x102, 0xD082).unwrap();
    memory.write16(0x104, 0x9083).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[1] = 10;
    cpu.d[2] = 5;
    cpu.d[3] = 3;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 10);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 15);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 12);
}

#[test]
fn m68k_jmp_and_jsr_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4E91).unwrap(); // JSR (A1)
    memory.write16(0x102, 0x7001).unwrap(); // MOVEQ #1, D0 (return)
    memory.write16(0x104, 0x60FE).unwrap();
    memory.write16(0x200, 0x7007).unwrap(); // MOVEQ #7, D0
    memory.write16(0x202, 0x4ED2).unwrap(); // JMP (A2)
    memory.write16(0x300, 0x4E75).unwrap(); // RTS
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[1] = 0x200;
    cpu.a[2] = 0x300;
    cpu.a[7] = 0x400;
    cpu.step(&mut memory).unwrap(); // JSR (A1)
    assert_eq!(cpu.pc, 0x200);
    cpu.step(&mut memory).unwrap(); // MOVEQ #7
    assert_eq!(cpu.d[0], 7);
    cpu.step(&mut memory).unwrap(); // JMP (A2)
    assert_eq!(cpu.pc, 0x300);
    cpu.step(&mut memory).unwrap(); // RTS
    assert_eq!(cpu.pc, 0x102);
    cpu.step(&mut memory).unwrap(); // MOVEQ #1
    assert_eq!(cpu.d[0], 1);
}

#[test]
fn m68k_jmp_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4EF9).unwrap(); // JMP (xxx).L
    memory.write32(0x102, 0x0000_0200).unwrap();
    memory.write16(0x200, 0x7007).unwrap(); // MOVEQ #7, D0
    memory.write16(0x202, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, 0x200);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 7);
}

#[test]
fn m68k_jsr_absolute_long_and_rts() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4EB9).unwrap(); // JSR (xxx).L
    memory.write32(0x102, 0x0000_0200).unwrap();
    memory.write16(0x106, 0x7001).unwrap(); // MOVEQ #1, D0 (after return)
    memory.write16(0x108, 0x60FE).unwrap();
    memory.write16(0x200, 0x7007).unwrap(); // MOVEQ #7, D0
    memory.write16(0x202, 0x4E75).unwrap(); // RTS
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x300;
    cpu.step(&mut memory).unwrap(); // JSR
    assert_eq!(cpu.pc, 0x200);
    assert_eq!(cpu.a[7], 0x2FC);
    assert_eq!(memory.read32(0x2FC).unwrap(), 0x106);
    cpu.step(&mut memory).unwrap(); // MOVEQ
    assert_eq!(cpu.d[0], 7);
    cpu.step(&mut memory).unwrap(); // RTS
    assert_eq!(cpu.pc, 0x106);
    assert_eq!(cpu.a[7], 0x300);
    cpu.step(&mut memory).unwrap(); // MOVEQ #1
    assert_eq!(cpu.d[0], 1);
}

#[test]
fn m68k_link_unlk_frame() {
    let mut memory = memory::Memory::new();
    // LINK A6, #-4 ; UNLK A6
    memory.write16(0x100, 0x4E56).unwrap();
    memory.write16(0x102, 0xFFFC).unwrap();
    memory.write16(0x104, 0x4E5E).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x200;
    cpu.a[6] = 0x1111_1111;
    cpu.step(&mut memory).unwrap(); // LINK
    assert_eq!(cpu.a[6], 0x1FC);
    assert_eq!(cpu.a[7], 0x1F8);
    assert_eq!(memory.read32(0x1FC).unwrap(), 0x1111_1111);
    cpu.step(&mut memory).unwrap(); // UNLK
    assert_eq!(cpu.a[6], 0x1111_1111);
    assert_eq!(cpu.a[7], 0x200);
}

#[test]
fn m68k_move_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0xDEAD_BEEF).unwrap();
    memory.write16(0x100, 0x2039).unwrap(); // move.l (xxx).L, d0
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0x23C1).unwrap(); // move.l d1, (xxx).L
    memory.write32(0x108, 0x0000_0304).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[1] = 0xCAFE_BABE;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xDEAD_BEEF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 0xCAFE_BABE);
}

#[test]
fn m68k_clr_neg_not_addq_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write32(0x210, 0x1111_1111).unwrap();
    memory.write32(0x214, 5).unwrap();
    memory.write32(0x218, 0xFFFF_0000).unwrap();
    memory.write32(0x21C, 10).unwrap();
    memory.write16(0x100, 0x42A8).unwrap(); // clr.l (0x10,a0)
    memory.write16(0x102, 0x0010).unwrap();
    memory.write16(0x104, 0x44A8).unwrap(); // neg.l (0x14,a0)
    memory.write16(0x106, 0x0014).unwrap();
    memory.write16(0x108, 0x46A8).unwrap(); // not.l (0x18,a0)
    memory.write16(0x10A, 0x0018).unwrap();
    memory.write16(0x10C, 0x52A8).unwrap(); // addq.l #1, (0x1C,a0)
    memory.write16(0x10E, 0x001C).unwrap();
    memory.write16(0x110, 0x55A8).unwrap(); // subq.l #2, (0x1C,a0)
    memory.write16(0x112, 0x001C).unwrap();
    memory.write16(0x114, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x210).unwrap(), 0);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x214).unwrap(), 0u32.wrapping_sub(5));
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x218).unwrap(), 0x0000_FFFF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x21C).unwrap(), 11);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x21C).unwrap(), 9);
}

#[test]
fn m68k_and_eor_tst_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write32(0x210, 0xFF00_FF00).unwrap();
    memory.write32(0x214, 0x00FF_00FF).unwrap();
    memory.write32(0x218, 0).unwrap();
    memory.write16(0x100, 0xC1A8).unwrap(); // and.l d0, (0x10,a0)
    memory.write16(0x102, 0x0010).unwrap();
    memory.write16(0x104, 0xB3A8).unwrap(); // eor.l d1, (0x14,a0)
    memory.write16(0x106, 0x0014).unwrap();
    memory.write16(0x108, 0x4AA8).unwrap(); // tst.l (0x18,a0)
    memory.write16(0x10A, 0x0018).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.d[0] = 0xF0F0_F0F0;
    cpu.d[1] = 0x0F0F_0F0F;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x210).unwrap(), 0xF000_F000);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x214).unwrap(), 0x0FF0_0FF0);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0x0004);
}

#[test]
fn m68k_sub_or_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write32(0x210, 0x00FF_00FF).unwrap();
    memory.write32(0x214, 0x0F0F_0F0F).unwrap();
    memory.write16(0x100, 0x91A8).unwrap(); // sub.l d0, (0x10,a0)
    memory.write16(0x102, 0x0010).unwrap();
    memory.write16(0x104, 0x83A8).unwrap(); // or.l d1, (0x14,a0)
    memory.write16(0x106, 0x0014).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.d[0] = 0x0000_00F0;
    cpu.d[1] = 0xF000_0000;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x210).unwrap(), 0x00FF_000F);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x214).unwrap(), 0xFF0F_0F0F);
}

#[test]
fn m68k_add_cmp_pea_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write32(0x210, 10).unwrap();
    // add.l d0,(0x10,a0) ; cmp.l (0x10,a0),d1 ; pea (0x10,a0)
    memory.write16(0x100, 0xD1A8).unwrap();
    memory.write16(0x102, 0x0010).unwrap();
    memory.write16(0x104, 0xB2A8).unwrap(); // cmp.l (d16,a0), d1
    memory.write16(0x106, 0x0010).unwrap();
    memory.write16(0x108, 0x4868).unwrap(); // pea (d16,a0)
    memory.write16(0x10A, 0x0010).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.d[0] = 5;
    cpu.d[1] = 15;
    cpu.a[7] = 0x300;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x210).unwrap(), 15);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0x0004);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[7], 0x2FC);
    assert_eq!(memory.read32(0x2FC).unwrap(), 0x210);
}

#[test]
fn m68k_jmp_jsr_movea_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x0000_0400).unwrap(); // target addr stored for movea
    // at 0x400: moveq #7,d0 ; rts
    memory.write16(0x400, 0x7007).unwrap();
    memory.write16(0x402, 0x4E75).unwrap();
    // movea.l (0x100,a0), a1 ; jsr (0x200,a0) — a0=0x200 → jsr 0x400
    memory.write16(0x100, 0x2268).unwrap(); // movea.l (d16,a0), a1
    memory.write16(0x102, 0x0100).unwrap(); // d16=0x100 → read 0x300
    memory.write16(0x104, 0x4EA8).unwrap(); // jsr (d16,a0)
    memory.write16(0x106, 0x0200).unwrap();
    memory.write16(0x108, 0x4EE8).unwrap(); // jmp (d16,a0) → 0x400 again
    memory.write16(0x10A, 0x0200).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.a[7] = 0x500;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0x400);
    cpu.step(&mut memory).unwrap(); // jsr
    assert_eq!(cpu.pc, 0x400);
    cpu.step(&mut memory).unwrap(); // moveq
    cpu.step(&mut memory).unwrap(); // rts
    assert_eq!(cpu.d[0], 7);
    assert_eq!(cpu.pc, 0x108);
    cpu.step(&mut memory).unwrap(); // jmp
    assert_eq!(cpu.pc, 0x400);
}

#[test]
fn m68k_suba_cmpa_and_move_predec() {
    let mut memory = memory::Memory::new();
    memory.write32(0x1FC, 0xCAFE_BABE).unwrap();
    // suba.l d0, a0 ; cmpa.l d1, a0 ; move.l -(a1), d2
    memory.write16(0x100, 0x91C0).unwrap(); // suba.l d0, a0
    memory.write16(0x102, 0xB1C1).unwrap(); // cmpa.l d1, a0
    memory.write16(0x104, 0x2421).unwrap(); // move.l -(a1), d2
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 50;
    cpu.d[0] = 10;
    cpu.d[1] = 40;
    cpu.a[1] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 40);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0x0004); // Z
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0x1FC);
    assert_eq!(cpu.d[2], 0xCAFE_BABE);
}

#[test]
fn m68k_move_lea_d16_an_and_adda() {
    let mut memory = memory::Memory::new();
    memory.write32(0x210, 0x1122_3344).unwrap();
    // lea (0x10,a0), a1 ; move.l (0x10,a0), d0 ; move.l d1, (0x14,a0) ; adda.l d2, a0
    memory.write16(0x100, 0x43E8).unwrap(); // lea (d16,a0), a1
    memory.write16(0x102, 0x0010).unwrap();
    memory.write16(0x104, 0x2028).unwrap(); // move.l (d16,a0), d0
    memory.write16(0x106, 0x0010).unwrap();
    memory.write16(0x108, 0x2141).unwrap(); // move.l d1, (d16,a0)
    memory.write16(0x10A, 0x0014).unwrap();
    memory.write16(0x10C, 0xD1C2).unwrap(); // adda.l d2, a0
    memory.write16(0x10E, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x200;
    cpu.d[1] = 0xAABB_CCDD;
    cpu.d[2] = 0x20;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0x210);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1122_3344);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x214).unwrap(), 0xAABB_CCDD);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 0x220);
}

#[test]
fn m68k_movea_cmp_add_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x1111_2222).unwrap();
    memory.write32(0x304, 0x0000_0010).unwrap();
    // movea.l (0x300).L, a0 ; cmp.l (0x300).L, d0 ; add.l d1, (0x304).L
    memory.write16(0x100, 0x2079).unwrap();
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0xB0B9).unwrap();
    memory.write32(0x108, 0x0000_0300).unwrap();
    memory.write16(0x10C, 0xD3B9).unwrap(); // add.l d1, (xxx).L  (dn=1)
    memory.write32(0x10E, 0x0000_0304).unwrap();
    memory.write16(0x112, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1111_2222;
    cpu.d[1] = 0x20;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 0x1111_2222);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0x0004); // Z
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 0x0000_0030);
}

#[test]
fn m68k_sub_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x50).unwrap();
    memory.write16(0x100, 0x93B9).unwrap(); // sub.l d1, (xxx).L
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[1] = 0x20;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0x30);
}

#[test]
fn m68k_andi_ori_addi_cmpi_imm_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x0280).unwrap(); // andi.l #imm, d0
    memory.write32(0x102, 0x0000_00FF).unwrap();
    memory.write16(0x106, 0x0080).unwrap(); // ori.l #imm, d0
    memory.write32(0x108, 0x0000_FF00).unwrap();
    memory.write16(0x10C, 0x0680).unwrap(); // addi.l #1, d0
    memory.write32(0x10E, 0x0000_0001).unwrap();
    memory.write16(0x112, 0x0C80).unwrap(); // cmpi.l #imm, d0
    memory.write32(0x114, 0x0000_FF00).unwrap();
    memory.write16(0x118, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_56FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xFF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xFFFF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x0001_0000);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0); // not equal
}

#[test]
fn m68k_andi_ori_imm_mem() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0xFFFF_00FF).unwrap();
    memory.write16(0x100, 0x0290).unwrap(); // andi.l #imm, (a0)
    memory.write32(0x102, 0x0000_00FF).unwrap();
    memory.write16(0x106, 0x0090).unwrap(); // ori.l #imm, (a0)
    memory.write32(0x108, 0x0000_FF00).unwrap();
    memory.write16(0x10C, 0x0A90).unwrap(); // eori.l #imm, (a0)
    memory.write32(0x10E, 0x0000_00FF).unwrap();
    memory.write16(0x112, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0x00FF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0xFFFF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0xFF00);
}

#[test]
fn m68k_addi_imm_postinc() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x10).unwrap();
    memory.write16(0x100, 0x0698).unwrap(); // addi.l #imm, (a0)+
    memory.write32(0x102, 0x0000_0005).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0x15);
    assert_eq!(cpu.a[0], 0x304);
}

#[test]
fn m68k_andi_imm_predec() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0xFFFF_00FF).unwrap();
    memory.write16(0x100, 0x02A0).unwrap(); // andi.l #imm, -(a0)
    memory.write32(0x102, 0x0000_00FF).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x304;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0x00FF);
    assert_eq!(cpu.a[0], 0x300);
}

#[test]
fn m68k_ori_imm_d16_an() {
    let mut memory = memory::Memory::new();
    memory.write32(0x308, 0x0000_00FF).unwrap();
    memory.write16(0x100, 0x00A8).unwrap(); // ori.l #imm, (d16,a0)
    memory.write32(0x102, 0x0000_FF00).unwrap();
    memory.write16(0x106, 0x0008).unwrap(); // disp +8
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x308).unwrap(), 0xFFFF);
}

#[test]
fn m68k_andi_imm_abs_w() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0xFFFF_00FF).unwrap();
    memory.write16(0x100, 0x02B8).unwrap(); // andi.l #imm, (xxx).W
    memory.write32(0x102, 0x0000_00FF).unwrap();
    memory.write16(0x106, 0x0300).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0x00FF);
}

#[test]
fn m68k_andi_ori_eori_word_imm_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x0240).unwrap(); // andi.w #imm, d0
    memory.write16(0x102, 0x00FF).unwrap();
    memory.write16(0x104, 0x0040).unwrap(); // ori.w #imm, d0
    memory.write16(0x106, 0xFF00).unwrap();
    memory.write16(0x108, 0x0A40).unwrap(); // eori.w #imm, d0
    memory.write16(0x10A, 0x00FF).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_56FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_00FF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_FFFF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_FF00);
}

#[test]
fn m68k_addi_subi_cmpi_word_imm_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x0640).unwrap(); // addi.w #1, d0
    memory.write16(0x102, 0x0001).unwrap();
    memory.write16(0x104, 0x0440).unwrap(); // subi.w #2, d0
    memory.write16(0x106, 0x0002).unwrap();
    memory.write16(0x108, 0x0C40).unwrap(); // cmpi.w #0x10, d0
    memory.write16(0x10A, 0x0010).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0011);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_000F);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0); // not equal to 0x10
}

#[test]
fn m68k_andi_ori_eori_byte_imm_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x0200).unwrap(); // andi.b #imm, d0
    memory.write16(0x102, 0x000F).unwrap();
    memory.write16(0x104, 0x0000).unwrap(); // ori.b #imm, d0
    memory.write16(0x106, 0x00F0).unwrap();
    memory.write16(0x108, 0x0A00).unwrap(); // eori.b #imm, d0
    memory.write16(0x10A, 0x00FF).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_56FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_560F);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_56FF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x1234_5600);
}

#[test]
fn m68k_addi_subi_cmpi_byte_imm_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x0600).unwrap(); // addi.b #1, d0
    memory.write16(0x102, 0x0001).unwrap();
    memory.write16(0x104, 0x0400).unwrap(); // subi.b #2, d0
    memory.write16(0x106, 0x0002).unwrap();
    memory.write16(0x108, 0x0C00).unwrap(); // cmpi.b #0x10, d0
    memory.write16(0x10A, 0x0010).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0011);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_000F);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0);
}

#[test]
fn m68k_move_imm_to_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x103C).unwrap(); // move.b #imm, d0
    memory.write16(0x102, 0x00AB).unwrap();
    memory.write16(0x104, 0x323C).unwrap(); // move.w #imm, d1
    memory.write16(0x106, 0x1234).unwrap();
    memory.write16(0x108, 0x243C).unwrap(); // move.l #imm, d2
    memory.write32(0x10A, 0x89AB_CDEF).unwrap();
    memory.write16(0x10E, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xFFFF_FF00;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xFFFF_FFAB);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x1234);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[2], 0x89AB_CDEF);
}

#[test]
fn m68k_movea_imm() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x307C).unwrap(); // movea.w #imm, a0
    memory.write16(0x102, 0xFFFE).unwrap(); // sign-extend
    memory.write16(0x104, 0x227C).unwrap(); // movea.l #imm, a1
    memory.write32(0x106, 0x0010_0000).unwrap();
    memory.write16(0x10A, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 0xFFFF_FFFE);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0x0010_0000);
}

#[test]
fn m68k_lea_abs_w() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x41F8).unwrap(); // lea (xxx).W, a0
    memory.write16(0x102, 0x0300).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 0x300);
}

#[test]
fn m68k_pea_abs_w() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4878).unwrap(); // pea (xxx).W
    memory.write16(0x102, 0x0300).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x400;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[7], 0x3FC);
    assert_eq!(memory.read32(0x3FC).unwrap(), 0x300);
}

#[test]
fn m68k_jsr_abs_w_and_rts() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4EB8).unwrap(); // jsr (xxx).W
    memory.write16(0x102, 0x0200).unwrap();
    memory.write16(0x104, 0x60FE).unwrap(); // return here
    memory.write16(0x200, 0x4E75).unwrap(); // rts
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x400;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, 0x200);
    assert_eq!(memory.read32(0x3FC).unwrap(), 0x104);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[7], 0x400);
}

#[test]
fn m68k_jmp_abs_w() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4EF8).unwrap(); // jmp (xxx).W
    memory.write16(0x102, 0x0200).unwrap();
    memory.write16(0x200, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, 0x200);
}

#[test]
fn m68k_clr_neg_not_word() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4240).unwrap(); // clr.w d0
    memory.write16(0x102, 0x4441).unwrap(); // neg.w d1
    memory.write16(0x104, 0x4642).unwrap(); // not.w d2
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_1234;
    cpu.d[1] = 0x1111_0005;
    cpu.d[2] = 0x2222_00FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_0000);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x1111_FFFB);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[2], 0x2222_FF00);
}

#[test]
fn m68k_tst_w_and_movea_w_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x300, 0x8000).unwrap();
    memory.write16(0x100, 0x4A40).unwrap(); // tst.w d0
    memory.write16(0x102, 0x3250).unwrap(); // movea.w (a0), a1
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_8000;
    cpu.a[0] = 0x300;
    cpu.step(&mut memory).unwrap();
    assert_ne!(cpu.sr & 0x0008, 0); // N set
    assert_eq!(cpu.sr & 0x0004, 0); // Z clear
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0xFFFF_8000);
}

#[test]
fn m68k_ext_w_and_movea_w_d16() {
    let mut memory = memory::Memory::new();
    memory.write16(0x310, 0xFF80).unwrap();
    memory.write16(0x100, 0x4880).unwrap(); // ext.w d0
    memory.write16(0x102, 0x3268).unwrap(); // movea.w (d16,a0), a1
    memory.write16(0x104, 0x0010).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_0080;
    cpu.a[0] = 0x300;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_FF80);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[1], 0xFFFF_FF80);
}

#[test]
fn m68k_move_w_an_to_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x300, 0xABCD).unwrap();
    memory.write16(0x100, 0x3010).unwrap(); // move.w (a0), d0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.d[0] = 0xFFFF_FFFF;
    cpu.step(&mut memory).unwrap();
    // MOVE.W to Dn replaces only the low word.
    assert_eq!(cpu.d[0], 0xFFFF_ABCD);
}

#[test]
fn m68k_move_w_dn_to_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x3080).unwrap(); // move.w d0, (a0)
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.d[0] = 0x1234_BEEF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0xBEEF);
}

#[test]
fn m68k_move_b_an_dn_round_trip() {
    let mut memory = memory::Memory::new();
    memory.write8(0x300, 0x80).unwrap();
    memory.write16(0x100, 0x1010).unwrap(); // move.b (a0), d0
    memory.write16(0x102, 0x1081).unwrap(); // move.b d1, (a0)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.d[0] = 0xFFFF_FF00;
    cpu.d[1] = 0x42;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xFFFF_FF80);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0x42);
}

#[test]
fn m68k_movep_long_round_trip() {
    let mut memory = memory::Memory::new();
    // movep.l d0, (0,a0) ; movep.l (0,a0), d1
    memory.write16(0x100, 0x01C8).unwrap();
    memory.write16(0x102, 0x0000).unwrap();
    memory.write16(0x104, 0x0348).unwrap(); // movep.l (d16,a0), d1
    memory.write16(0x106, 0x0000).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.d[0] = 0x1122_3344;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0x11);
    assert_eq!(memory.read8(0x302).unwrap(), 0x22);
    assert_eq!(memory.read8(0x304).unwrap(), 0x33);
    assert_eq!(memory.read8(0x306).unwrap(), 0x44);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x1122_3344);
}

#[test]
fn m68k_andi_ori_eori_ccr() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x003C).unwrap(); // ori #0x05, ccr
    memory.write16(0x102, 0x0005).unwrap();
    memory.write16(0x104, 0x023C).unwrap(); // andi #0x04, ccr
    memory.write16(0x106, 0x0004).unwrap();
    memory.write16(0x108, 0x0A3C).unwrap(); // eori #0x04, ccr
    memory.write16(0x10A, 0x0004).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.sr = 0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x00FF, 0x05);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x00FF, 0x04);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x00FF, 0);
}

#[test]
fn m68k_trapv_rte_and_move_sr() {
    let mut memory = memory::Memory::new();
    // move sr,d0 ; move d1,ccr ; trapv ; rte path via manual stack
    memory.write16(0x100, 0x40C0).unwrap(); // move sr, d0
    memory.write16(0x102, 0x44C1).unwrap(); // move d1, ccr
    memory.write16(0x104, 0x4E76).unwrap(); // trapv
    memory.write16(0x106, 0x4E73).unwrap(); // rte
    memory.write16(0x108, 0x60FE).unwrap();
    // Vector #7 unset → TRAPV stacks then halt (needs valid SSP).
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x400;
    cpu.sr = 0x0004; // Z
    cpu.d[1] = 0x0002; // V
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0] & 0xFF, 0x04);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0002, 0x0002);
    cpu.step(&mut memory).unwrap();
    assert!(memory.take_halt_request());
    assert_eq!(cpu.a[7], 0x400 - 6);
    // RTE: SR=0x0000, PC=0x108
    cpu.pc = 0x106;
    cpu.a[7] = 0x200;
    memory.write16(0x200, 0x0000).unwrap();
    memory.write32(0x202, 0x0000_0108).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, 0x108);
    assert_eq!(cpu.sr & 0x00FF, 0);
}

#[test]
fn m68k_nop_stop_and_chk() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4E71).unwrap(); // nop
    memory.write16(0x102, 0x4181).unwrap(); // chk.w d1, d0
    memory.write16(0x104, 0x4E72).unwrap(); // stop
    memory.write16(0x106, 0x2000).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    memory.write32(6 * 4, 0x0000_0104).unwrap(); // CHK vector -> stop
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x400;
    cpu.d[0] = 5;
    cpu.d[1] = 10;
    cpu.step(&mut memory).unwrap();
    assert!(!memory.halt_requested);
    cpu.step(&mut memory).unwrap(); // chk in range
    assert!(!memory.halt_requested);
    assert_eq!(cpu.pc, 0x104);
    cpu.d[0] = 20;
    cpu.pc = 0x102;
    cpu.step(&mut memory).unwrap(); // chk out of range: vector 6
    assert!(!memory.halt_requested);
    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[7], 0x400 - 6);
    assert_eq!(memory.read16(0x3FA).unwrap(), 0x2700);
    assert_eq!(memory.read32(0x3FC).unwrap(), 0x104); // next instruction
    cpu.step(&mut memory).unwrap(); // stop
    assert!(memory.take_halt_request());
}

#[test]
fn m68k_tas_and_abcd() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4AC0).unwrap(); // tas.b d0
    memory.write16(0x102, 0xC101).unwrap(); // abcd d1, d0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x00;
    cpu.d[1] = 0x09;
    cpu.sr &= !0x0001;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0] as u8, 0x80);
    assert_eq!(cpu.sr & 0x0004, 0x0004); // was zero
    cpu.d[0] = 0x09;
    cpu.d[1] = 0x01;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0] as u8, 0x10); // 9+1 BCD
}

#[test]
fn m68k_asl_reg_and_move_an_to_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x2008).unwrap(); // move.l a0, d0
    memory.write16(0x102, 0xE3A0).unwrap(); // asl.l d1, d0  (d1 is count reg → bits 11-9=001)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x0000_0011;
    cpu.d[1] = 2;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x11);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x44);
}

#[test]
fn m68k_bset_bclr_scc_exg() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x08C0).unwrap(); // bset #3, d0
    memory.write16(0x102, 0x0003).unwrap();
    memory.write16(0x104, 0x0880).unwrap(); // bclr #1, d0
    memory.write16(0x106, 0x0001).unwrap();
    memory.write16(0x108, 0x50C1).unwrap(); // st d1
    memory.write16(0x10A, 0xC142).unwrap(); // exg d0, d2
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0b0010; // bit1 set
    cpu.d[1] = 0;
    cpu.d[2] = 0xAABB_CCDD;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0] & 0b1000, 0b1000);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0] & 0b0010, 0);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1] & 0xFF, 0xFF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xAABB_CCDD);
    assert_eq!(cpu.d[2] & 0b1000, 0b1000);
}

#[test]
fn m68k_mulu_from_abs_and_btst_dbf() {
    let mut memory = memory::Memory::new();
    memory.write16(0x300, 4).unwrap();
    // mulu.w (0x300).L, d0 ; btst #1, d0 ; dbf d1, .-2-ish then bra .
    memory.write16(0x100, 0xC0F9).unwrap(); // mulu.w (xxx).L, d0
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0x0800).unwrap(); // btst #imm, d0
    memory.write16(0x108, 0x0002).unwrap(); // bit 2 of 20 is set
    memory.write16(0x10A, 0x51C9).unwrap(); // dbf d1
    memory.write16(0x10C, 0xFFFE).unwrap(); // disp -2 → re-exec dbf
    memory.write16(0x10E, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.d[1] = 1;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 20);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0); // bit2 set → Z clear
    cpu.step(&mut memory).unwrap(); // d1=0, branch
    assert_eq!(cpu.d[1] as u16, 0);
    assert_eq!(cpu.pc, 0x10A);
    cpu.step(&mut memory).unwrap(); // d1=FFFF, fall through
    assert_eq!(cpu.d[1] as u16, 0xFFFF);
    assert_eq!(cpu.pc, 0x10E);
}

#[test]
fn m68k_mulu_muls_divu_divs_dn() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0xC0C1).unwrap(); // mulu.w d1, d0
    memory.write16(0x102, 0xC3C2).unwrap(); // muls.w d2, d1
    memory.write16(0x104, 0x84C3).unwrap(); // divu.w d3, d2
    memory.write16(0x106, 0x87C4).unwrap(); // divs.w d4, d3
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_000A;
    cpu.d[1] = 0x0000_0003;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 30);
    cpu.d[1] = 0xFFFF_FFFE; // -2 as word
    cpu.d[2] = 0x0000_0005;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1] as i32, -10);
    cpu.d[2] = 100;
    cpu.d[3] = 7;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[2] & 0xFFFF, 14); // quot
    assert_eq!(cpu.d[2] >> 16, 2); // rem
    cpu.d[3] = -20i32 as u32;
    cpu.d[4] = 0x0000_0003;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[3] as i16, -6);
    assert_eq!((cpu.d[3] >> 16) as i16, -2);
}

#[test]
fn m68k_add_sub_and_or_from_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x10).unwrap();
    memory.write32(0x304, 0x03).unwrap();
    memory.write32(0x308, 0x0F0F).unwrap();
    memory.write32(0x30C, 0x00F0).unwrap();
    // add.l (0x300).L, d0 ; sub.l (0x304).L, d1 ; and.l (0x308).L, d2 ; or.l (0x30C).L, d3
    memory.write16(0x100, 0xD0B9).unwrap();
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0x92B9).unwrap(); // sub.l (xxx).L, d1
    memory.write32(0x108, 0x0000_0304).unwrap();
    memory.write16(0x10C, 0xC4B9).unwrap(); // and.l (xxx).L, d2
    memory.write32(0x10E, 0x0000_0308).unwrap();
    memory.write16(0x112, 0x86B9).unwrap(); // or.l (xxx).L, d3
    memory.write32(0x114, 0x0000_030C).unwrap();
    memory.write16(0x118, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.d[1] = 10;
    cpu.d[2] = 0xFFFF;
    cpu.d[3] = 0x000F;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x15);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 7);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[2], 0x0F0F);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[3], 0x00FF);
}

#[test]
fn m68k_addq_subq_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 10).unwrap();
    memory.write32(0x304, 20).unwrap();
    memory.write16(0x100, 0x52B9).unwrap(); // addq.l #1, (0x300).L
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0x55B9).unwrap(); // subq.l #2, (0x304).L
    memory.write32(0x108, 0x0000_0304).unwrap();
    memory.write16(0x10C, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 11);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 18);
}

#[test]
fn m68k_clr_neg_not_tst_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x1111_1111).unwrap();
    memory.write32(0x304, 0x0000_0005).unwrap();
    memory.write32(0x308, 0xFFFF_0000).unwrap();
    memory.write32(0x30C, 0x0000_0000).unwrap();
    memory.write16(0x100, 0x42B9).unwrap(); // clr.l (0x300).L
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0x44B9).unwrap(); // neg.l (0x304).L
    memory.write32(0x108, 0x0000_0304).unwrap();
    memory.write16(0x10C, 0x46B9).unwrap(); // not.l (0x308).L
    memory.write32(0x10E, 0x0000_0308).unwrap();
    memory.write16(0x112, 0x4AB9).unwrap(); // tst.l (0x30C).L
    memory.write32(0x114, 0x0000_030C).unwrap();
    memory.write16(0x118, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 0u32.wrapping_sub(5));
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x308).unwrap(), 0x0000_FFFF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0x0004); // Z
}

#[test]
fn m68k_and_or_eor_absolute_long() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0xFFFF_0000).unwrap();
    memory.write32(0x304, 0x0000_00F0).unwrap();
    memory.write32(0x308, 0xAAAA_AAAA).unwrap();
    // and.l d0, (0x300).L ; or.l d1, (0x304).L ; eor.l d2, (0x308).L
    memory.write16(0x100, 0xC1B9).unwrap();
    memory.write32(0x102, 0x0000_0300).unwrap();
    memory.write16(0x106, 0x83B9).unwrap(); // or.l d1
    memory.write32(0x108, 0x0000_0304).unwrap();
    memory.write16(0x10C, 0xB5B9).unwrap(); // eor.l d2
    memory.write32(0x10E, 0x0000_0308).unwrap();
    memory.write16(0x112, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_FFFF;
    cpu.d[1] = 0x0000_000F;
    cpu.d[2] = 0x5555_5555;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 0x0000_00FF);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x308).unwrap(), 0xFFFF_FFFF);
}

#[test]
fn m68k_addq_subq_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x5288).unwrap(); // addq.l #1, a0
    memory.write16(0x102, 0x5588).unwrap(); // subq.l #2, a0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 100;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 101);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[0], 99);
}

#[test]
fn m68k_pea_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4850).unwrap(); // pea (a0)
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x0000_BEEF;
    cpu.a[7] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[7], 0x1FC);
    assert_eq!(memory.read32(0x1FC).unwrap(), 0x0000_BEEF);
}

#[test]
fn m68k_pea_pushes_absolute_address() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4879).unwrap(); // PEA (xxx).L
    memory.write32(0x102, 0x0000_ABCD).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x200;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.a[7], 0x1FC);
    assert_eq!(memory.read32(0x1FC).unwrap(), 0x0000_ABCD);
}

#[test]
fn m68k_clr_clears_data_register() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4280).unwrap(); // CLR.L D0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xDEAD_BEEF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0);
    assert_eq!(cpu.sr & 0x0004, 0x0004);
}

#[test]
fn m68k_clr_byte() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4200).unwrap(); // CLR.B D0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_12FF;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_1200);
}

#[test]
fn m68k_neg_not_byte() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4400).unwrap(); // NEG.B D0
    memory.write16(0x102, 0x4601).unwrap(); // NOT.B D1
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xABCD_1205;
    cpu.d[1] = 0x2222_00F0;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xABCD_12FB);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[1], 0x2222_000F);
}

#[test]
fn m68k_tst_byte() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4A00).unwrap(); // TST.B D0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_0080;
    cpu.step(&mut memory).unwrap();
    assert_ne!(cpu.sr & 0x0008, 0); // N set
    assert_eq!(cpu.sr & 0x0004, 0); // Z clear
}

#[test]
fn m68k_move_b_imm_to_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x10BC).unwrap(); // MOVE.B #imm, (A0)
    memory.write16(0x102, 0x00AB).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    memory.write8(0x300, 0x00).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0xAB);
}

#[test]
fn m68k_move_b_imm_postinc() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x10FC).unwrap(); // MOVE.B #imm, (A0)+
    memory.write16(0x102, 0x00CD).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0xCD);
    assert_eq!(cpu.a[0], 0x301);
}

#[test]
fn m68k_move_b_imm_predec() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x113C).unwrap(); // MOVE.B #imm, -(A0)
    memory.write16(0x102, 0x00EF).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x301;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0xEF);
    assert_eq!(cpu.a[0], 0x300);
}

#[test]
fn m68k_move_w_imm_predec() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x313C).unwrap(); // MOVE.W #imm, -(A0)
    memory.write16(0x102, 0xBEEF).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x302;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0xBEEF);
    assert_eq!(cpu.a[0], 0x300);
}

#[test]
fn m68k_move_l_imm_predec() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x213C).unwrap(); // MOVE.L #imm, -(A0)
    memory.write16(0x102, 0xDEAD).unwrap();
    memory.write16(0x104, 0xBEEF).unwrap();
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x304;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0xDEAD_BEEF);
    assert_eq!(cpu.a[0], 0x300);
}

#[test]
fn m68k_clr_neg_b_an() {
    let mut memory = memory::Memory::new();
    memory.write8(0x300, 0x12).unwrap();
    memory.write8(0x301, 0x05).unwrap();
    memory.write16(0x100, 0x4210).unwrap(); // CLR.B (A0)
    memory.write16(0x102, 0x4411).unwrap(); // NEG.B (A1)
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x301;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x301).unwrap(), 0xFBu8); // -5
}

#[test]
fn m68k_clr_w_not_tst_b_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x300, 0xABCD).unwrap();
    memory.write8(0x310, 0x0F).unwrap();
    memory.write8(0x320, 0x80).unwrap();
    memory.write16(0x100, 0x4250).unwrap(); // CLR.W (A0)
    memory.write16(0x102, 0x4611).unwrap(); // NOT.B (A1)
    memory.write16(0x104, 0x4A12).unwrap(); // TST.B (A2)
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x310;
    cpu.a[2] = 0x320;
    cpu.sr |= 0x0003;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x310).unwrap(), 0xF0);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0); // N set for 0x80
    assert_eq!(cpu.sr & 0x0003, 0); // C/V clear
}

#[test]
fn m68k_neg_not_tst_w_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x300, 0x0005).unwrap();
    memory.write16(0x310, 0x00FF).unwrap();
    memory.write16(0x320, 0x8000).unwrap();
    memory.write16(0x100, 0x4450).unwrap(); // NEG.W (A0)
    memory.write16(0x102, 0x4651).unwrap(); // NOT.W (A1)
    memory.write16(0x104, 0x4A52).unwrap(); // TST.W (A2)
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x310;
    cpu.a[2] = 0x320;
    cpu.sr |= 0x0003;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0xFFFB);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x310).unwrap(), 0xFF00);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0); // N for 0x8000
    assert_eq!(cpu.sr & 0x0003, 0);
}

#[test]
fn m68k_clr_neg_not_tst_b_postinc() {
    let mut memory = memory::Memory::new();
    memory.write8(0x300, 0x11).unwrap();
    memory.write8(0x301, 0x05).unwrap();
    memory.write8(0x302, 0x0F).unwrap();
    memory.write8(0x303, 0x80).unwrap();
    memory.write16(0x100, 0x4218).unwrap(); // CLR.B (A0)+
    memory.write16(0x102, 0x4419).unwrap(); // NEG.B (A1)+
    memory.write16(0x104, 0x461A).unwrap(); // NOT.B (A2)+
    memory.write16(0x106, 0x4A1B).unwrap(); // TST.B (A3)+
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x301;
    cpu.a[2] = 0x302;
    cpu.a[3] = 0x303;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0);
    assert_eq!(cpu.a[0], 0x301);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x301).unwrap(), 0xFB);
    assert_eq!(cpu.a[1], 0x302);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x302).unwrap(), 0xF0);
    assert_eq!(cpu.a[2], 0x303);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0);
    assert_eq!(cpu.a[3], 0x304);
}

#[test]
fn m68k_clr_neg_not_tst_w_postinc() {
    let mut memory = memory::Memory::new();
    memory.write16(0x300, 0x1111).unwrap();
    memory.write16(0x302, 0x0005).unwrap();
    memory.write16(0x304, 0x00FF).unwrap();
    memory.write16(0x306, 0x8000).unwrap();
    memory.write16(0x100, 0x4258).unwrap(); // CLR.W (A0)+
    memory.write16(0x102, 0x4459).unwrap(); // NEG.W (A1)+
    memory.write16(0x104, 0x465A).unwrap(); // NOT.W (A2)+
    memory.write16(0x106, 0x4A5B).unwrap(); // TST.W (A3)+
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x302;
    cpu.a[2] = 0x304;
    cpu.a[3] = 0x306;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0);
    assert_eq!(cpu.a[0], 0x302);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x302).unwrap(), 0xFFFB);
    assert_eq!(cpu.a[1], 0x304);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x304).unwrap(), 0xFF00);
    assert_eq!(cpu.a[2], 0x306);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0);
    assert_eq!(cpu.a[3], 0x308);
}

#[test]
fn m68k_clr_neg_not_tst_b_predec() {
    let mut memory = memory::Memory::new();
    memory.write8(0x300, 0x11).unwrap();
    memory.write8(0x301, 0x05).unwrap();
    memory.write8(0x302, 0x0F).unwrap();
    memory.write8(0x303, 0x80).unwrap();
    memory.write16(0x100, 0x4220).unwrap(); // CLR.B -(A0)
    memory.write16(0x102, 0x4421).unwrap(); // NEG.B -(A1)
    memory.write16(0x104, 0x4622).unwrap(); // NOT.B -(A2)
    memory.write16(0x106, 0x4A23).unwrap(); // TST.B -(A3)
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x301;
    cpu.a[1] = 0x302;
    cpu.a[2] = 0x303;
    cpu.a[3] = 0x304;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x300).unwrap(), 0);
    assert_eq!(cpu.a[0], 0x300);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x301).unwrap(), 0xFB);
    assert_eq!(cpu.a[1], 0x301);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read8(0x302).unwrap(), 0xF0);
    assert_eq!(cpu.a[2], 0x302);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0);
    assert_eq!(cpu.a[3], 0x303);
}

#[test]
fn m68k_clr_neg_not_tst_w_predec() {
    let mut memory = memory::Memory::new();
    memory.write16(0x300, 0x1111).unwrap();
    memory.write16(0x302, 0x0005).unwrap();
    memory.write16(0x304, 0x00FF).unwrap();
    memory.write16(0x306, 0x8000).unwrap();
    memory.write16(0x100, 0x4260).unwrap(); // CLR.W -(A0)
    memory.write16(0x102, 0x4461).unwrap(); // NEG.W -(A1)
    memory.write16(0x104, 0x4662).unwrap(); // NOT.W -(A2)
    memory.write16(0x106, 0x4A63).unwrap(); // TST.W -(A3)
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x302;
    cpu.a[1] = 0x304;
    cpu.a[2] = 0x306;
    cpu.a[3] = 0x308;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0);
    assert_eq!(cpu.a[0], 0x300);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x302).unwrap(), 0xFFFB);
    assert_eq!(cpu.a[1], 0x302);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x304).unwrap(), 0xFF00);
    assert_eq!(cpu.a[2], 0x304);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0);
    assert_eq!(cpu.a[3], 0x306);
}

#[test]
fn m68k_clr_neg_not_tst_l_postinc() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x1111_1111).unwrap();
    memory.write32(0x304, 0x0000_0005).unwrap();
    memory.write32(0x308, 0x0000_00FF).unwrap();
    memory.write32(0x30C, 0x8000_0000).unwrap();
    memory.write16(0x100, 0x4298).unwrap(); // CLR.L (A0)+
    memory.write16(0x102, 0x4499).unwrap(); // NEG.L (A1)+
    memory.write16(0x104, 0x469A).unwrap(); // NOT.L (A2)+
    memory.write16(0x106, 0x4A9B).unwrap(); // TST.L (A3)+
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x304;
    cpu.a[2] = 0x308;
    cpu.a[3] = 0x30C;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0);
    assert_eq!(cpu.a[0], 0x304);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 0xFFFF_FFFB);
    assert_eq!(cpu.a[1], 0x308);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x308).unwrap(), 0xFFFF_FF00);
    assert_eq!(cpu.a[2], 0x30C);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0);
    assert_eq!(cpu.a[3], 0x310);
}

#[test]
fn m68k_clr_neg_not_tst_l_predec() {
    let mut memory = memory::Memory::new();
    memory.write32(0x300, 0x1111_1111).unwrap();
    memory.write32(0x304, 0x0000_0005).unwrap();
    memory.write32(0x308, 0x0000_00FF).unwrap();
    memory.write32(0x30C, 0x8000_0000).unwrap();
    memory.write16(0x100, 0x42A0).unwrap(); // CLR.L -(A0)
    memory.write16(0x102, 0x44A1).unwrap(); // NEG.L -(A1)
    memory.write16(0x104, 0x46A2).unwrap(); // NOT.L -(A2)
    memory.write16(0x106, 0x4AA3).unwrap(); // TST.L -(A3)
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x304;
    cpu.a[1] = 0x308;
    cpu.a[2] = 0x30C;
    cpu.a[3] = 0x310;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x300).unwrap(), 0);
    assert_eq!(cpu.a[0], 0x300);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x304).unwrap(), 0xFFFF_FFFB);
    assert_eq!(cpu.a[1], 0x304);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x308).unwrap(), 0xFFFF_FF00);
    assert_eq!(cpu.a[2], 0x308);
    cpu.step(&mut memory).unwrap();
    assert!(cpu.sr & 0x0008 != 0);
    assert_eq!(cpu.a[3], 0x30C);
}

#[test]
fn m68k_move_w_l_imm_postinc() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x30FC).unwrap(); // MOVE.W #imm, (A0)+
    memory.write16(0x102, 0xABCD).unwrap();
    memory.write16(0x104, 0x22FC).unwrap(); // MOVE.L #imm, (A1)+
    memory.write16(0x106, 0x1234).unwrap();
    memory.write16(0x108, 0x5678).unwrap();
    memory.write16(0x10A, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x310;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0xABCD);
    assert_eq!(cpu.a[0], 0x302);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x310).unwrap(), 0x1234_5678);
    assert_eq!(cpu.a[1], 0x314);
}

#[test]
fn m68k_move_w_l_imm_to_an() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x30BC).unwrap(); // MOVE.W #imm, (A0)
    memory.write16(0x102, 0xABCD).unwrap();
    memory.write16(0x104, 0x22BC).unwrap(); // MOVE.L #imm, (A1)
    memory.write16(0x106, 0x1234).unwrap();
    memory.write16(0x108, 0x5678).unwrap();
    memory.write16(0x10A, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;
    cpu.a[1] = 0x310;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(0x300).unwrap(), 0xABCD);
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read32(0x310).unwrap(), 0x1234_5678);
}

#[test]
fn m68k_ext_sign_extends_word() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x48C0).unwrap(); // EXT.L D0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x0000_FFFE;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0] as i32, -2);
}

#[test]
fn m68k_swap_rotates_halves() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x4840).unwrap(); // SWAP D0
    memory.write16(0x102, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x1234_5678;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x5678_1234);
}

#[test]
fn m68k_tst_sets_zero_flag() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x7000).unwrap(); // MOVEQ #0, D0
    memory.write16(0x102, 0x4A80).unwrap(); // TST.L D0
    memory.write16(0x104, 0x67FE).unwrap(); // BEQ.S .
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0x0004);
    let pc = cpu.pc;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, pc);
}

#[test]
fn m68k_neg_data_register() {
    let mut memory = memory::Memory::new();
    memory.write16(0x100, 0x7005).unwrap(); // MOVEQ #5, D0
    memory.write16(0x102, 0x4480).unwrap(); // NEG.L D0
    memory.write16(0x104, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0] as i32, -5);
}

#[test]
fn m68k_bsr_rts_round_trip() {
    let mut memory = memory::Memory::new();
    // 0x100: BSR.S +4 -> 0x106 ; 0x102: MOVEQ #9, D0 ; 0x104: BRA.S .
    // 0x106: MOVEQ #1, D1 ; 0x108: RTS
    memory.write16(0x100, 0x6104).unwrap();
    memory.write16(0x102, 0x7009).unwrap();
    memory.write16(0x104, 0x60FE).unwrap();
    memory.write16(0x106, 0x7201).unwrap();
    memory.write16(0x108, 0x4E75).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x200;
    cpu.step(&mut memory).unwrap(); // BSR
    assert_eq!(cpu.pc, 0x106);
    assert_eq!(memory.read32(0x1FC).unwrap(), 0x102);
    cpu.step(&mut memory).unwrap(); // MOVEQ #1, D1
    assert_eq!(cpu.d[1], 1);
    cpu.step(&mut memory).unwrap(); // RTS
    assert_eq!(cpu.pc, 0x102);
    cpu.step(&mut memory).unwrap(); // MOVEQ #9, D0
    assert_eq!(cpu.d[0], 9);
}

#[test]
fn m68k_not_and_eor() {
    let mut memory = memory::Memory::new();
    // MOVEQ #0, D0 ; NOT.L D0 ; MOVEQ #0x0F, D1 ; EOR.L D1, D0
    memory.write16(0x100, 0x7000).unwrap();
    memory.write16(0x102, 0x4680).unwrap();
    memory.write16(0x104, 0x720F).unwrap();
    memory.write16(0x106, 0xB380).unwrap(); // EOR.L D1, D0
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xFFFF_FFFF);
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0xFFFF_FFF0);
}

#[test]
fn m68k_cmp_sets_zero_for_beq() {
    let mut memory = memory::Memory::new();
    // MOVEQ #5, D0 ; MOVEQ #5, D1 ; CMP.L D1, D0 ; BEQ.S .
    memory.write16(0x100, 0x7005).unwrap();
    memory.write16(0x102, 0x7205).unwrap();
    memory.write16(0x104, 0xB280).unwrap(); // CMP.L D1, D0
    memory.write16(0x106, 0x67FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0x0004);
    let pc_before = cpu.pc;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, pc_before);
}

#[test]
fn m68k_and_or_data_registers() {
    let mut memory = memory::Memory::new();
    // MOVEQ #0x0F, D0 ; MOVEQ #0x33, D1 ; AND.L D1, D0 ; OR.L D1, D0
    // AND.L D1, D0 encoding: Dn=0 Dm=1 => 0xC081
    // OR.L D1, D0 => 0x8081
    memory.write16(0x100, 0x700F).unwrap();
    memory.write16(0x102, 0x7233).unwrap();
    memory.write16(0x104, 0xC081).unwrap();
    memory.write16(0x106, 0x8081).unwrap();
    memory.write16(0x108, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x03);
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0x33);
}

#[test]
fn m68k_subq_and_beq_loop() {
    let mut memory = memory::Memory::new();
    // MOVEQ #1, D0 ; SUBQ #1, D0 ; BEQ.S .
    memory.write16(0x100, 0x7001).unwrap();
    memory.write16(0x102, 0x5340).unwrap(); // SUBQ.W #1, D0
    memory.write16(0x104, 0x67FE).unwrap(); // BEQ.S -2
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut memory).unwrap();
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0);
    let pc_before = cpu.pc;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.pc, pc_before);
}

#[test]
fn input_ports_latch_coin_and_start() {
    use memory::{IO_BASE, IO_OFF_COIN, IO_OFF_P1};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    let mut input = ArcadeFrameInput::default();
    input.player1.coin = true;
    input.player1.start = true;
    console.run_frame(input).unwrap();
    let p1 = console.memory.read16(IO_BASE + IO_OFF_P1 as u32).unwrap();
    assert_eq!(p1 & (1 << 4), 0); // coin active-low
    assert_eq!(p1 & (1 << 5), 0); // start active-low
    assert_eq!(console.memory.io[IO_OFF_COIN], 1);
}

#[test]
fn m68k_addx_subx_negx_long() {
    let mut memory = memory::Memory::new();
    // ADDX.L D1, D0 ; SUBX.L D1, D0 ; NEGX.L D2
    memory.write16(0x100, 0xD181).unwrap(); // ADDX.L D1, D0
    memory.write16(0x102, 0x9181).unwrap(); // SUBX.L D1, D0
    memory.write16(0x104, 0x4082).unwrap(); // NEGX.L D2
    memory.write16(0x106, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 5;
    cpu.d[1] = 3;
    cpu.sr |= 0x0010; // X set
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 9); // 5+3+1
    cpu.sr |= 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 5); // 9-3-1
    cpu.d[2] = 1;
    cpu.sr |= 0x0010;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[2], 0u32.wrapping_sub(1).wrapping_sub(1));
}

#[test]
fn stop_halts_cpu_loop_then_watchdog_fires_same_frame() {
    use memory::{
        IO_BASE, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_CTRL_RELOADED,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // Replace BRA.S spin with STOP #imm so the CPU loop exits on first step.
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    let summary = console
        .run_frame(ArcadeFrameInput::default())
        .expect("frame");
    // One STOP step reports 4 cycles; spin ROM would burn the instruction budget.
    assert_eq!(summary.executed_instructions, 4);
    assert_eq!(summary.frame, 1);

    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_ne!(ctrl & WATCHDOG_CTRL_RELOADED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);
    // Console drains halt after watchdog tick; sticky FIRED remains for guest.
    assert!(!console.memory.halt_requested);
}

#[test]
fn stop_halt_watchdog_same_frame_then_try_autovector_l5() {
    use memory::{
        IO_BASE, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    console.memory.write32(0x74, 0x0000_0A00).unwrap();
    console.memory.write16(0xA00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x100, 0x4E72).unwrap(); // STOP #imm
    console.memory.write16(0x102, 0x2400).unwrap(); // SR: S + IPL=4
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    console.cpu.pc = 0x100;
    console.cpu.a[7] = 0x1900;
    console.cpu.sr = 0x2700;
    console.cpu.step(&mut console.memory).unwrap();
    assert!(console.memory.halt_requested);

    console.memory.tick_watchdog();
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);
    // Timeout latches watchdog IRQ pending before the guest L5 service.
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);

    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0A00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
}

#[test]
fn stop_watchdog_irq_triple_wake_ack_rte() {
    use memory::{
        IO_BASE, IO_OFF_IRQ_PENDING, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL,
        WATCHDOG_CTRL_ENABLE, WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // Clear RESET PC so watchdog timeout does not also request vector reset.
    console.memory.write32(4, 0).unwrap();
    // L6 @$78 → RTE handler
    console.memory.write32(0x78, 0x0000_0D00).unwrap();
    console.memory.write16(0xD00, 0x4E73).unwrap();

    // STOP #$2000 (S, IPL=0) — open to watchdog L6.
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    console.cpu.pc = 0x100;
    console.cpu.a[7] = 0x1900;
    console.cpu.sr = 0x2700;
    console.cpu.step(&mut console.memory).unwrap();
    assert!(console.memory.halt_requested);
    assert_eq!(console.cpu.sr, 0x2000);

    // ① STOP halted → ② watchdog FIRED + L6 pending.
    console.memory.tick_watchdog();
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert!(console.memory.halt_requested);
    assert!(!console.memory.watchdog_vector_reset_pending);

    // ③ Wake STOP via watchdog IRQ level (clears halt, takes L6).
    assert!(
        console
            .cpu
            .wake_stop_with_irq(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert!(!console.memory.halt_requested);
    assert_eq!(console.cpu.pc, 0x0D00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);

    // Guest W1C acknowledge on `$10`.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);

    // RTE restores STOP SR (IPL=0) and resumes after STOP.
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x104);
    assert_eq!(console.cpu.sr & 0x0700, 0x0000);
    assert_eq!(console.cpu.sr & 0x2000, 0x2000);
    // Sticky FIRED remains for guest poll.
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl_after & WATCHDOG_CTRL_FIRED, 0);
}

#[test]
fn stop_halt_then_try_autovector_l5_still_works() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // L5 @$74 → $0A00
    console.memory.write32(0x74, 0x0000_0A00).unwrap();
    console.memory.write16(0xA00, 0x4E71).unwrap(); // NOP

    // STOP #imm at reset spin site halts after one step.
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2400).unwrap(); // SR: S + IPL=4
    console.cpu.pc = 0x100;
    console.cpu.a[7] = 0x1900;
    console.cpu.sr = 0x2700;
    console.cpu.step(&mut console.memory).unwrap();
    assert!(console.memory.halt_requested);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);

    // L5 > IPL=4 should still autovector while the frame is halted.
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0A00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);
    assert_eq!(console.cpu.a[7], 0x1900 - 6);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
}

#[test]
fn vblank_irq_pending_latches_each_frame_and_w1c_clears() {
    use memory::{IO_BASE, IO_OFF_IRQ_PENDING, VBLANK_IRQ_LEVEL};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    assert_eq!(console.memory.irq_pending(), 0);

    console.run_frame(ArcadeFrameInput::default()).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    console.run_frame(ArcadeFrameInput::default()).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
}

#[test]
fn vblank_irq_autovector_fixture_then_multi_bit_w1c() {
    use memory::{IO_BASE, IO_OFF_IRQ_PENDING, VBLANK_IRQ_LEVEL, WATCHDOG_IRQ_LEVEL};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    console.run_frame(ArcadeFrameInput::default()).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // Vector #26 ($68) = L2 VBlank handler → RTE; arm guest after frame latch.
    console.memory.write32(0x68, 0x0000_0B00).unwrap();
    console.memory.write16(0xB00, 0x4E73).unwrap();
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1A00;
    console.cpu.sr = 0x2000; // S, IPL=0 — open to VBlank L2

    // Guest services latched VBlank (autovector #26).
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0B00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0200);
    assert_eq!(console.cpu.a[7], 0x1A00 - 6);

    // Coexist with other sticky levels, then multi-bit W1C in one write.
    console
        .memory
        .raise_irq_pending_mask((1 << 4) | (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7));
    let pending = console.memory.irq_pending();
    assert_ne!(pending & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(pending & (1 << 4), 0);
    assert_ne!(pending & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(pending & (1 << 7), 0);

    // Clear VBlank+L4+L6 together; leave L7. bit0 in mask is ignored.
    let ack_mask = (1 << VBLANK_IRQ_LEVEL) | (1 << 4) | (1 << WATCHDOG_IRQ_LEVEL) | 0x0001;
    let cleared = console.memory.acknowledge_irq(ack_mask);
    assert_eq!(
        cleared,
        (1 << VBLANK_IRQ_LEVEL) | (1 << 4) | (1 << WATCHDOG_IRQ_LEVEL)
    );
    assert_eq!(console.memory.irq_pending(), 1 << 7);

    // Guest MMIO path: write-1-to-clear remaining L7; 0xFFFF also ignores bit0.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 0xFFFF)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);
}

#[test]
fn vblank_l2_pending_survives_watchdog_same_frame_w1c() {
    use memory::{
        IO_BASE, IO_OFF_IRQ_PENDING, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL,
        WATCHDOG_CTRL_ENABLE, WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap(); // STOP
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    console
        .run_frame(ArcadeFrameInput::default())
        .expect("frame");
    let pending = console.memory.irq_pending();
    assert_ne!(pending & (1 << VBLANK_IRQ_LEVEL), 0, "VBlank L2 latched");
    assert_ne!(
        pending & (1 << WATCHDOG_IRQ_LEVEL),
        0,
        "watchdog L6 latched same frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);

    // W1C watchdog only — VBlank sticky bit must remain.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending(),
        1 << VBLANK_IRQ_LEVEL,
        "clearing L6 must not clear latched VBlank L2"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);
}

#[test]
fn dip_change_raises_l4_irq_pending() {
    use memory::{DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    // Default DIP is 0xFFFF; rewrite same value must not raise.
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xFFFF)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);

    // Any bit change latches sticky L4.
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xFFFE)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP change must raise L4"
    );
    assert_eq!(
        console.memory.read16(IO_BASE + IO_OFF_DIP as u32).unwrap(),
        0xFFFE
    );

    // W1C ack; second identical write is quiet.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xFFFE)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);

    // Byte write to DIP high also edges L4.
    console
        .memory
        .write8(IO_BASE + IO_OFF_DIP as u32 + 1, 0xF0)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP byte write change must raise L4"
    );

    // Vector #28 ($70) = L4 DIP handler → RTE.
    console.memory.write32(0x70, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2000; // S, IPL=0
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);
}

#[test]
fn vblank_coin_watchdog_triple_pending_w1c_sequence() {
    use memory::{
        COIN_IRQ_LEVEL, IO_BASE, IO_OFF_IRQ_PENDING, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL,
        VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE, WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap(); // STOP
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    let mut input = ArcadeFrameInput::default();
    input.player1.coin = true;
    console.run_frame(input).expect("frame");

    let pending = console.memory.irq_pending();
    assert_ne!(pending & (1 << VBLANK_IRQ_LEVEL), 0, "VBlank L2 latched");
    assert_ne!(pending & (1 << COIN_IRQ_LEVEL), 0, "coin L3 latched");
    assert_ne!(
        pending & (1 << WATCHDOG_IRQ_LEVEL),
        0,
        "watchdog L6 latched same frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);

    // W1C coin only — VBlank + watchdog sticky bits remain.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending(),
        (1 << VBLANK_IRQ_LEVEL) | (1 << WATCHDOG_IRQ_LEVEL),
        "clearing L3 must not clear L2/L6"
    );

    // W1C watchdog only — VBlank remains.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending(),
        1 << VBLANK_IRQ_LEVEL,
        "clearing L6 must not clear latched VBlank L2"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);
}

#[test]
fn vblank_l2_autovector_respects_ipl_mask() {
    use memory::VBLANK_IRQ_LEVEL;
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    console.run_frame(ArcadeFrameInput::default()).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // Vector #26 ($68) = L2 VBlank handler → RTE.
    console.memory.write32(0x68, 0x0000_0C00).unwrap();
    console.memory.write16(0xC00, 0x4E73).unwrap();
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1A00;

    // IPL=2 masks L2 (level ≤ IPL) even though pending is latched.
    console.cpu.sr = 0x2200;
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0200);

    // IPL=0 opens to L2; same pending bit is serviced.
    console.cpu.sr = 0x2000;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0C00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0200);
    assert_eq!(console.cpu.a[7], 0x1A00 - 6);
}

#[test]
fn coin_irq_rising_edge_with_vblank_ipl_cofixture() {
    use memory::{COIN_IRQ_LEVEL, IO_BASE, IO_OFF_COIN, IO_OFF_IRQ_PENDING, VBLANK_IRQ_LEVEL};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Idle frame: VBlank L2 only (no coin edge).
    console.run_frame(ArcadeFrameInput::default()).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 0x00FE)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);

    // Rising edge on P1 coin → L3 pending + counter; VBlank also latches.
    let mut input = ArcadeFrameInput::default();
    input.player1.coin = true;
    console.run_frame(input).unwrap();
    assert_eq!(console.memory.io[IO_OFF_COIN], 1);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // Hold coin another frame: counter increments, coin IRQ stays sticky (no re-edge).
    console.run_frame(input).unwrap();
    assert_eq!(console.memory.io[IO_OFF_COIN], 2);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);

    // Ack coin only; VBlank remains.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // Release then press again → second rising edge.
    console.run_frame(ArcadeFrameInput::default()).unwrap();
    input.player1.coin = true;
    console.run_frame(input).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);

    // Vector #27 ($6C) = L3 coin handler → RTE.
    console.memory.write32(0x6C, 0x0000_0D00).unwrap();
    console.memory.write16(0xD00, 0x4E73).unwrap();
    // Vector #26 ($68) = L2 VBlank → RTE.
    console.memory.write32(0x68, 0x0000_0D10).unwrap();
    console.memory.write16(0xD10, 0x4E73).unwrap();
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1B00;

    // IPL=2 masks VBlank L2 but coin L3 still wins (联调).
    console.cpu.sr = 0x2200;
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0140);
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0D00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0300);

    // P2 coin rising edge alone also latches L3.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 0x00FE)
        .unwrap();
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    let mut p2 = ArcadeFrameInput::default();
    p2.player2.coin = true;
    console.memory.set_input_ports(p2);
    assert_eq!(console.memory.io[IO_OFF_COIN + 1], 1);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
}

#[test]
fn coin_l3_pending_ipl3_masks_autovector_while_l5_wins() {
    use memory::{COIN_IRQ_LEVEL, IO_BASE, IO_OFF_IRQ_PENDING};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Latch coin L3 via rising edge.
    let mut coin_on = ArcadeFrameInput::default();
    coin_on.player1.coin = true;
    console.run_frame(coin_on).unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "coin L3 pending latched"
    );

    console.memory.write32(0x6C, 0x0000_0D00).unwrap();
    console.memory.write16(0xD00, 0x4E73).unwrap();
    console.memory.write32(0x74, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.cpu.pc = 0x0200;
    console.cpu.a[7] = 0x1C00;

    // IPL=3 masks L3 (level ≤ IPL) even though pending bit remains.
    console.cpu.sr = 0x2300;
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0200);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "pending sticky while masked"
    );

    // L5 > IPL=3 still services.
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);

    // W1C coin only — pending clears; re-arm and verify IPL=3 still masks.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.run_frame(ArcadeFrameInput::default()).unwrap();
    console.run_frame(coin_on).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0200;
    console.cpu.sr = 0x2300;
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
}

#[test]
fn dip_l4_vblank_joint_and_coin_dip_dual_edge() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        VBLANK_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // DIP change before frame end → L4 sticky; VBlank L2 latches same frame.
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xFF00)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before VBlank"
    );
    console.run_frame(ArcadeFrameInput::default()).unwrap();
    let pending = console.memory.irq_pending();
    assert_ne!(pending & (1 << VBLANK_IRQ_LEVEL), 0, "VBlank L2 latched");
    assert_ne!(
        pending & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 sticky across frame"
    );
    assert_eq!(
        pending & (1 << COIN_IRQ_LEVEL),
        0,
        "idle coin must not raise L3"
    );

    // W1C VBlank only — DIP L4 remains.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending(),
        1 << DIP_IRQ_LEVEL,
        "clearing L2 must not clear DIP L4"
    );

    // IPL=2 masks VBlank but L4 still services.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 0x00FE)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x00FF)
        .unwrap();
    console.run_frame(ArcadeFrameInput::default()).unwrap();
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    // Vector #26/$68 = L2, #28/$70 = L4 → RTE.
    console.memory.write32(0x68, 0x0000_0C00).unwrap();
    console.memory.write16(0xC00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200; // IPL=2
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);

    // IPL=4 masks L4 service while L2/L3 pending bits still latch as before.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 0x00FE)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xBEEF)
        .unwrap();
    console.run_frame(ArcadeFrameInput::default()).unwrap();
    let ipl4_pending = console.memory.irq_pending();
    assert_ne!(
        ipl4_pending & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 latched"
    );
    assert_ne!(ipl4_pending & (1 << DIP_IRQ_LEVEL), 0, "DIP L4 latched");
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2400; // IPL=4
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    // L5 > IPL=4 still services; L3 ≤ IPL=4 remains masked (unchanged rule).
    console.memory.write32(0x74, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E73).unwrap();
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);

    // coin+DIP dual edge on a fresh console: L3+L4+L2 sticky same frame.
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x1234)
        .unwrap();
    let mut coin_on = ArcadeFrameInput::default();
    coin_on.player1.coin = true;
    console.run_frame(coin_on).unwrap();
    let dual_pending = console.memory.irq_pending();
    assert_ne!(
        dual_pending & (1 << COIN_IRQ_LEVEL),
        0,
        "coin rising edge L3"
    );
    assert_ne!(
        dual_pending & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP change L4 same frame as coin"
    );
    assert_ne!(
        dual_pending & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 still latches with dual edges"
    );

    // W1C L3 only — L2+L4 remain; held coin next frame must not re-edge L3.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    let mut held = ArcadeFrameInput::default();
    held.player1.coin = true;
    console.run_frame(held).unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coin must not re-raise L3"
    );
    // Identical DIP rewrite is quiet (L4 already sticky from earlier edge).
    let l4_before = console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x1234)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        l4_before,
        "identical DIP rewrite is quiet"
    );
}

/// Phase-2 deep: watchdog L6 + DIP L4 sticky same frame, W1C isolation, IPL mask vs L6.
#[test]
fn watchdog_dip_same_frame_pending_w1c_and_ipl_mask() {
    use memory::{
        DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING, IO_OFF_WATCHDOG,
        IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE, WATCHDOG_CTRL_FIRED,
        WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Clear RESET PC so watchdog timeout does not also request vector reset.
    console.memory.write32(4, 0).unwrap();
    // STOP so the frame ends before watchdog tick without executing forever.
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();
    // DIP edge before frame end → L4; watchdog fires at frame end → L6; VBlank → L2.
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA55A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before watchdog tick"
    );

    console
        .run_frame(ArcadeFrameInput::default())
        .expect("frame");
    let pending = console.memory.irq_pending();
    assert_ne!(
        pending & (1 << WATCHDOG_IRQ_LEVEL),
        0,
        "watchdog L6 latched same frame as DIP"
    );
    assert_ne!(
        pending & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 sticky across watchdog frame"
    );
    assert_ne!(
        pending & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 still latches with watchdog+DIP"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // W1C L6 only — L2+L4 remain.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_eq!(
        console.memory.irq_pending() & ((1 << VBLANK_IRQ_LEVEL) | (1 << DIP_IRQ_LEVEL)),
        (1 << VBLANK_IRQ_LEVEL) | (1 << DIP_IRQ_LEVEL),
        "clearing L6 must not clear L2+L4"
    );

    // Re-arm pending for IPL joint: L4+L6 sticky, service under IPL masks.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 0x00FE)
        .unwrap();
    console
        .memory
        .raise_irq_pending_mask((1 << DIP_IRQ_LEVEL) | (1 << WATCHDOG_IRQ_LEVEL));
    // Vector #28/$70 = L4, #30/$78 = L6 → RTE.
    console.memory.write32(0x70, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E73).unwrap();

    // IPL=4 masks DIP L4; watchdog L6 still services.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2400; // IPL=4
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "masked L4 still sticky"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // IPL=6 masks L6; L4 also masked (≤6); NMI L7 still wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2600; // IPL=6
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // Identical DIP rewrite after edge is quiet (does not re-edge while sticky).
    let l4_before = console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA55A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        l4_before,
        "identical DIP rewrite is quiet"
    );
}

/// Phase-2 deep: watchdog+coin+DIP+VBlank 四联 sticky + W1C isolation + IPL=6 屏蔽 L6.
#[test]
fn watchdog_coin_dip_quad_pending_w1c_and_ipl6_masks_l6() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Clear RESET PC so watchdog timeout does not also request vector reset.
    console.memory.write32(4, 0).unwrap();
    // STOP so the frame ends before watchdog tick without executing forever.
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();
    // DIP edge before frame → L4; coin rising + watchdog fire + VBlank same frame.
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x5A5A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before frame"
    );

    let mut coin_on = ArcadeFrameInput::default();
    coin_on.player1.coin = true;
    console.run_frame(coin_on).expect("frame");

    let quad = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << WATCHDOG_IRQ_LEVEL);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & quad,
        quad,
        "VBlank L2 + coin L3 + DIP L4 + watchdog L6 must all latch same frame: {:#06x}",
        pending
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // W1C L3 only — L2+L4+L6 remain.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & quad,
        (1 << VBLANK_IRQ_LEVEL) | (1 << DIP_IRQ_LEVEL) | (1 << WATCHDOG_IRQ_LEVEL),
        "clearing L3 must not clear L2/L4/L6"
    );

    // W1C L4 only — L2+L6 remain.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & quad,
        (1 << VBLANK_IRQ_LEVEL) | (1 << WATCHDOG_IRQ_LEVEL),
        "clearing L4 must not clear L2/L6"
    );

    // W1C L6 only — L2 remains.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & quad,
        1 << VBLANK_IRQ_LEVEL,
        "clearing L6 must not clear latched VBlank L2"
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & quad, 0);

    // Held coin must not re-edge L3 after W1C clear (coin_prev still high).
    let mut held = ArcadeFrameInput::default();
    held.player1.coin = true;
    console.memory.set_input_ports(held);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coin must not re-raise L3 after W1C"
    );
    // Identical DIP rewrite is quiet (L4 already cleared; rewrite same value stays quiet).
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x5A5A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "identical DIP rewrite is quiet under quad sticky"
    );

    // Re-arm all four for IPL joint.
    console.memory.raise_irq_pending_mask(quad);

    // Vectors: L3/$6C, L6/$78, L7/$7C → RTE.
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E73).unwrap();
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();

    // IPL=6 masks L2/L3/L4/L6; NMI L7 still wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2600; // IPL=6
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & quad,
        quad,
        "IPL=6 mask must keep all four sticky pending"
    );
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // IPL=5: L6 (watchdog) services; L3/L4 still masked (≤5).
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Drop to IPL=2: coin L3 services while L4 still sticky.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200; // IPL=2
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0300);
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 remains sticky after coin service"
    );
}

/// Phase-2 deep: quad pending + stepped IPL masks (3→6) + L7 NMI wins + W1C isolation.
#[test]
fn quad_pending_stepped_ipl3_masks_l2_l3_l7_nmi_wins() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_IRQ_PENDING, VBLANK_IRQ_LEVEL,
        WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    let quad = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << WATCHDOG_IRQ_LEVEL);
    console.memory.raise_irq_pending_mask(quad);
    assert_eq!(console.memory.irq_pending() & quad, quad);

    // Vectors: L4 @ (24+4)*4 = $70, L7 @ $7C → RTE.
    console.memory.write32(0x70, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();

    // IPL=3 masks L2/L3; L4 still services.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2300; // IPL=3
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);
    assert_eq!(
        console.memory.irq_pending() & quad,
        quad,
        "servicing L4 at IPL=3 must not clear L2/L3/L4/L6 sticky bits"
    );

    // Re-arm full quad; IPL=6 masks through L6; L7 NMI still wins.
    console.memory.raise_irq_pending_mask(quad);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2600; // IPL=6
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & quad,
        quad,
        "IPL=6 must keep all four sticky pending"
    );
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // W1C L3 only — L2+L4+L6 remain under quad mask.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & quad,
        (1 << VBLANK_IRQ_LEVEL) | (1 << DIP_IRQ_LEVEL) | (1 << WATCHDOG_IRQ_LEVEL),
        "W1C L3 must not clear L2/L4/L6"
    );

    // W1C L6 only — L2+L4 remain.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & quad,
        (1 << VBLANK_IRQ_LEVEL) | (1 << DIP_IRQ_LEVEL),
        "W1C L6 must not clear L2/L4"
    );
}

#[test]
fn quad_pending_held_coin_does_not_re_edge_l3() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_IRQ_PENDING, VBLANK_IRQ_LEVEL,
        WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    let quad = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << WATCHDOG_IRQ_LEVEL);
    console.memory.raise_irq_pending_mask(quad);
    assert_eq!(console.memory.irq_pending() & quad, quad);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "W1C L3 clears coin sticky under quad"
    );
    assert_eq!(
        console.memory.irq_pending() & quad,
        (1 << VBLANK_IRQ_LEVEL) | (1 << DIP_IRQ_LEVEL) | (1 << WATCHDOG_IRQ_LEVEL),
        "W1C L3 must not clear L2/L4/L6"
    );

    let mut held = ArcadeFrameInput::default();
    held.player1.coin = true;
    console.memory.coin_prev_p1 = true;
    console.memory.set_input_ports(held);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coin must not re-raise L3 while quad siblings pending"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 remains sticky"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL),
        0,
        "watchdog L6 remains sticky"
    );
}

/// Phase-2 deep #220: IPL=5→L6 nested edge + held P1/P2 coin 四联不重沿 + P2 独立沿.
#[test]
fn ipl5_l6_nested_edge_held_coin_quad_no_reedge_p2_independent() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_COIN, IO_OFF_IRQ_PENDING,
        VBLANK_IRQ_LEVEL, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    let quad = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << WATCHDOG_IRQ_LEVEL);
    console.memory.raise_irq_pending_mask(quad);

    // Vectors: L3/$6C, L4/$70, L5/$74, L6/$78, L7/$7C → RTE.
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x74, 0x0000_0F80).unwrap();
    console.memory.write16(0xF80, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E73).unwrap();
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();

    // IPL=5 boundary: L5 masked (level ≤ IPL); L6 services → nested IPL=6.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Nested IPL=6 masks L2/L3/L4/L6; L7 NMI still wins.
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // RTE L7 → back to L6 handler (IPL=6); RTE L6 → restore entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);

    // W1C L6+L7 — L2+L3+L4 remain sticky under IPL=5 mask.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & quad,
        (1 << VBLANK_IRQ_LEVEL) | (1 << COIN_IRQ_LEVEL) | (1 << DIP_IRQ_LEVEL),
        "after L6/L7 ack, L2+L3+L4 remain"
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );

    // Held P1+P2 coin: counters advance, L3 must not re-edge (already sticky).
    let coin_before = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    let mut held_both = ArcadeFrameInput::default();
    held_both.player1.coin = true;
    held_both.player2.coin = true;
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = true;
    console.memory.set_input_ports(held_both);
    let coin_after = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        1 << COIN_IRQ_LEVEL,
        "held dual-coin must keep sticky L3 (no clear)"
    );
    assert_ne!(
        coin_after, coin_before,
        "held coin still increments counters"
    );

    // W1C L3 under held dual-coin — still no re-edge.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    let mut still_held = ArcadeFrameInput::default();
    still_held.player1.coin = true;
    still_held.player2.coin = true;
    console.memory.set_input_ports(still_held);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held P1+P2 after W1C must not re-edge L3"
    );

    // Release both, then P1 rising while IPL=5: L3 latches but stays masked.
    let release = ArcadeFrameInput::default();
    console.memory.set_input_ports(release);
    let mut p1_rise = ArcadeFrameInput::default();
    p1_rise.player1.coin = true;
    console.memory.set_input_ports(p1_rise);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "P1 rising edge latches L3 under IPL=5"
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );

    // Drop IPL to 3: L4 services; L3 remains sticky.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2300; // IPL=3
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0F00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 sticky survives L4 service"
    );

    // W1C L4; IPL=2 → coin L3 services.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200; // IPL=2
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0300);

    // After W1C L3 with P1 held: no re-edge; P2 rising while P1 held → independent edge.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p1_held_p2_rise = ArcadeFrameInput::default();
    p1_held_p2_rise.player1.coin = true;
    p1_held_p2_rise.player2.coin = true;
    // First: P1 held alone must stay quiet.
    let mut p1_only = ArcadeFrameInput::default();
    p1_only.player1.coin = true;
    console.memory.set_input_ports(p1_only);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "P1 held alone must not re-edge after W1C"
    );
    // Then P2 rising while P1 still held.
    console.memory.set_input_ports(p1_held_p2_rise);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "P2 rising edge must latch L3 even while P1 held"
    );
    // Hold both another sample: no second edge.
    console.memory.set_input_ports(p1_held_p2_rise);
    // sticky remains (already set); counters still advance — no extra assertion on mask.
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 remains sticky through coin edge expand"
    );
}

/// Round-26 #229: P2 独立沿扩 + IPL=5 嵌套 RTE 恢复.
/// P2-only rise under IPL=5; nested L6→L7→双 RTE 恢复 IPL=5 后仍可服务 L3;
/// P1 held 下 P2 再沿 + 独立 coin 计数器。
#[test]
fn p2_independent_edge_expand_ipl5_nested_rte_restore() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_COIN, IO_OFF_IRQ_PENDING,
        VBLANK_IRQ_LEVEL, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L6/$78, L7/$7C → RTE.
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E73).unwrap();
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();

    // Arm watchdog L6 + VBlank L2 sticky for nested IPL path.
    console
        .memory
        .raise_irq_pending_mask((1 << VBLANK_IRQ_LEVEL) | (1 << WATCHDOG_IRQ_LEVEL));

    // IPL=5 → L6 services (nested IPL=6); L7 NMI; 双 RTE → restore IPL=5.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // RTE L7 → IPL=6
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    console.cpu.step(&mut console.memory).unwrap(); // RTE L6 → IPL=5
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "双 RTE must restore entry IPL=5"
    );

    // W1C L6+L7 — keep VBlank sticky under IPL=5.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();

    // P2-only rising edge under restored IPL=5: L3 latches, stays masked.
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    let coin0 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    let coin1 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "P2-only rising edge must latch L3 under IPL=5"
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    // P2 nibble (high byte) increments; P1 nibble stays.
    assert_eq!(
        coin1 & 0xFF,
        coin0 & 0xFF,
        "P2 edge must not bump P1 counter"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter must advance independently"
    );

    // Held P2: no re-edge; counter still advances.
    let mut held_p2 = ArcadeFrameInput::default();
    held_p2.player2.coin = true;
    console.memory.set_input_ports(held_p2);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held P2 keeps sticky L3"
    );
    let coin2 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        (coin2 >> 8) & 0xFF,
        ((coin1 >> 8) & 0xFF).saturating_add(1),
        "held P2 still increments its counter"
    );

    // W1C L3 under held P2 — no re-edge.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    console.memory.set_input_ports(held_p2);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held P2 after W1C must not re-edge"
    );

    // Release P2 + P1 rising → P1 edge latches L3; ack, then P1 held quiet.
    let mut p1_held = ArcadeFrameInput::default();
    p1_held.player1.coin = true;
    console.memory.set_input_ports(p1_held); // releases P2, rises P1
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "P1 rising (while releasing P2) must latch L3"
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    console.memory.set_input_ports(p1_held);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "P1 held alone after ack must stay quiet"
    );
    // P2 rising while P1 held → independent L3.
    let mut both = ArcadeFrameInput::default();
    both.player1.coin = true;
    both.player2.coin = true;
    console.memory.set_input_ports(both);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "P2 rising while P1 held must re-latch L3"
    );

    // Drop IPL to 2 after nested RTE restore path: coin L3 services.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200; // IPL=2
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0300);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0200,
        "RTE from L3 restores IPL=2"
    );

    // VBlank remains sticky through P2 expand (never W1C'd).
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 sticky survives P2 edge expand"
    );
    // DIP never armed in this fixture.
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 must stay clear"
    );
}

/// Round-27 #238: P2+P1 双沿同帧 + IPL=5→L7 直达（不经 L6）.
/// Same-frame dual coin rise latches L3 once while both counters advance;
/// under IPL=5, NMI L7 services directly even with L6 sticky pending.
#[test]
fn p2_p1_dual_edge_same_frame_ipl5_l7_direct() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_COIN, IO_OFF_IRQ_PENDING,
        VBLANK_IRQ_LEVEL, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L6/$78, L7/$7C → RTE.
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E73).unwrap();
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();

    // --- P2+P1 dual rising edge same frame ---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    let coin0 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);

    let mut dual = ArcadeFrameInput::default();
    dual.player1.coin = true;
    dual.player2.coin = true;
    console.memory.set_input_ports(dual);
    console.memory.tick_vblank_irq();

    let coin1 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter must advance on dual-edge frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter must advance on dual-edge frame"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "dual rising edges must latch L3 once"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 latches with dual coin edges"
    );
    // Sticky OR: dual edges share one L3 bit (not a second pending level).
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        1 << COIN_IRQ_LEVEL
    );

    // Held dual: counters advance, L3 stays sticky (no re-edge needed).
    console.memory.set_input_ports(dual);
    let coin2 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);

    // W1C L3 under held dual — still no re-edge (counters still advance).
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    console.memory.set_input_ports(dual);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held P1+P2 after W1C must not re-edge"
    );
    let coin_held_ack = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        coin_held_ack & 0xFF,
        (coin2 & 0xFF).saturating_add(1),
        "held P1 after W1C still increments"
    );
    assert_eq!(
        (coin_held_ack >> 8) & 0xFF,
        ((coin2 >> 8) & 0xFF).saturating_add(1),
        "held P2 after W1C still increments"
    );

    // Release both, then dual rise again → second same-frame dual edge.
    console.memory.set_input_ports(ArcadeFrameInput::default());
    assert!(!console.memory.coin_prev_p1 && !console.memory.coin_prev_p2);
    let coin_released = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        coin_released, coin_held_ack,
        "release frame must not bump coin counters"
    );
    console.memory.set_input_ports(dual);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "second P2+P1 dual rising frame must re-latch L3"
    );
    let coin3 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(coin3 & 0xFF, (coin_held_ack & 0xFF).saturating_add(1));
    assert_eq!(
        (coin3 >> 8) & 0xFF,
        ((coin_held_ack >> 8) & 0xFF).saturating_add(1)
    );

    // --- IPL=5→L7 直达（L6 sticky but never taken first）---
    console.memory.raise_irq_pending_mask(
        (1 << VBLANK_IRQ_LEVEL)
            | (1 << COIN_IRQ_LEVEL)
            | (1 << DIP_IRQ_LEVEL)
            | (1 << WATCHDOG_IRQ_LEVEL)
            | (1 << 7),
    );
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    // L6 is pending and > IPL=5, but guest takes L7 NMI 直达 first.
    assert!(
        console.cpu.try_autovector(&mut console.memory, 7).unwrap(),
        "IPL=5 must accept L7 NMI directly"
    );
    assert_eq!(console.cpu.pc, 0x1200);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    // L6 still sticky — never serviced before L7.
    assert_ne!(
        console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL),
        0,
        "L6 must remain pending through L7 直达"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 remains sticky under IPL=5 during L7"
    );

    // Nested L6 while inside L7 handler (IPL=7 masks L6).
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // RTE L7 → restore entry IPL=5 (not L6 nested path).
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "RTE from L7 直达 must restore IPL=5"
    );

    // Now L6 can service under restored IPL=5 (after 直达 path).
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    console.cpu.step(&mut console.memory).unwrap(); // RTE L6 → IPL=5
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);

    // W1C L6+L7 — L2+L3+L4 remain; IPL=5 still masks them.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );

    // Drop to IPL=2: coin L3 from dual-edge path services.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0300);
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.sr & 0x0700, 0x0200);

    // VBlank still sticky (never W1C'd in this fixture).
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 sticky survives L7 直达 + coin service"
    );
}

/// Round-28 #247: P2+DIP 双沿同帧 + IPL=5→L6→L7 阶梯.
/// Same-frame P2 coin rise + DIP change latches L3+L4 (+VBlank L2);
/// under IPL=5 guest takes L6 first, then nested L7, then 双 RTE restores IPL=5.
#[test]
fn p2_dip_dual_edge_same_frame_ipl5_l6_l7_ladder() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_COIN, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        VBLANK_IRQ_LEVEL, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L4/$70, L6/$78, L7/$7C → RTE.
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E73).unwrap();
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();

    // --- P2+DIP dual edge same frame ---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    let coin0 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);

    // DIP change before ports → L4; P2 rise + VBlank same tick → L3+L2.
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA55A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP change must latch L4 before P2 edge"
    );

    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    console.memory.tick_vblank_irq();

    let coin1 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        coin1 & 0xFF,
        coin0 & 0xFF,
        "P2+DIP dual must not bump P1 counter"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter must advance on dual-edge frame"
    );
    let dual_pending = console.memory.irq_pending();
    assert_ne!(
        dual_pending & (1 << COIN_IRQ_LEVEL),
        0,
        "P2 rising edge must latch L3"
    );
    assert_ne!(
        dual_pending & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 sticky with P2 edge same frame"
    );
    assert_ne!(
        dual_pending & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 latches with P2+DIP dual edges"
    );
    // P1 idle — no extra coin level.
    assert_eq!(
        dual_pending & (1 << COIN_IRQ_LEVEL),
        1 << COIN_IRQ_LEVEL,
        "single L3 bit for P2-only edge"
    );

    // Held P2 + identical DIP rewrite: counters advance, no re-edge L3/L4.
    console.memory.set_input_ports(p2_only);
    let coin2 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        (coin2 >> 8) & 0xFF,
        ((coin1 >> 8) & 0xFF).saturating_add(1),
        "held P2 still increments"
    );
    let l3_before = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    let l4_before = console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA55A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        l4_before,
        "identical DIP rewrite is quiet"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_before,
        "held P2 must not re-edge L3"
    );

    // W1C L3 under held P2 — still no re-edge; DIP L4 remains; counter still advances.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    console.memory.set_input_ports(p2_only);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held P2 after W1C must not re-edge"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP L4 survives coin W1C"
    );
    let coin_held_ack = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        (coin_held_ack >> 8) & 0xFF,
        ((coin2 >> 8) & 0xFF).saturating_add(1),
        "held P2 after W1C still increments"
    );

    // Release P2, then rise again + second DIP change → re-latch L3+L4.
    console.memory.set_input_ports(ArcadeFrameInput::default());
    assert!(!console.memory.coin_prev_p2);
    let coin_released = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        coin_released, coin_held_ack,
        "release frame must not bump coin counters"
    );
    // Clear prior L4 so second DIP edge is observable as a fresh latch after W1C.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x3C3C)
        .unwrap();
    console.memory.set_input_ports(p2_only);
    assert_ne!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "second P2 rising must re-latch L3"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "second DIP change must re-latch L4"
    );
    let coin3 = console.memory.read16(IO_BASE + IO_OFF_COIN as u32).unwrap();
    assert_eq!(
        (coin3 >> 8) & 0xFF,
        ((coin_held_ack >> 8) & 0xFF).saturating_add(1),
        "second P2 rise advances counter"
    );

    // --- IPL=5→L6→L7 阶梯（先 L6，再嵌套 L7）---
    console.memory.raise_irq_pending_mask(
        (1 << VBLANK_IRQ_LEVEL)
            | (1 << COIN_IRQ_LEVEL)
            | (1 << DIP_IRQ_LEVEL)
            | (1 << WATCHDOG_IRQ_LEVEL)
            | (1 << 7),
    );
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    // Ladder step 1: L6 services under IPL=5 (unlike L7 直达).
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap(),
        "IPL=5 must accept L6 first in ladder"
    );
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    // L7 still sticky — not taken yet.
    assert_ne!(
        console.memory.irq_pending() & (1 << 7),
        0,
        "L7 must remain pending through L6 ladder step"
    );
    // L3/L4 from P2+DIP dual stay masked under nested IPL=6.
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );

    // Ladder step 2: nested L7 NMI under IPL=6.
    assert!(
        console.cpu.try_autovector(&mut console.memory, 7).unwrap(),
        "nested L7 must win over IPL=6"
    );
    assert_eq!(console.cpu.pc, 0x1200);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // 双 RTE: L7 → IPL=6, then L6 → IPL=5.
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0600,
        "RTE from nested L7 restores IPL=6"
    );
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "双 RTE must restore entry IPL=5"
    );

    // W1C L6+L7 — L2+L3+L4 remain; IPL=5 still masks them.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );

    // Drop to IPL=3: DIP L4 from dual-edge path services; coin L3 still masked.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2300; // IPL=3
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0F00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.sr & 0x0700, 0x0300);

    // Drop to IPL=2: coin L3 from P2 dual-edge path services.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0300);
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.sr & 0x0700, 0x0200);

    // VBlank remains sticky through ladder + dual-edge service.
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 sticky survives P2+DIP dual + L6→L7 ladder"
    );
}

/// Round-29 #256: P2+DIP+coin 三联同帧 + IPL=5→L6→L7→RTE 扩.
/// P1+P2 coin rises + DIP change + VBlank → L3+L4+L2; W1C isolation;
/// ladder L6→nested L7 with PC restore after each RTE, then L6-side W1C L3 before RTE.
#[test]
fn p2_dip_coin_triple_same_frame_ipl5_l6_l7_rte_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        VBLANK_IRQ_LEVEL, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L4/$70, L6/$78, L7/$7C → RTE (L6 handler pad for mid-handler W1C).
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP pad — host W1C lands here
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E73).unwrap();

    // --- P2+DIP+coin 三联 (P1+P2 coin rises + DIP + VBlank) ---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();

    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x5A5A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP change must latch L4 before coin edges"
    );

    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();

    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter must advance on triple frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter must advance on triple frame"
    );
    let triple = console.memory.irq_pending();
    assert_eq!(
        triple & (1 << COIN_IRQ_LEVEL),
        1 << COIN_IRQ_LEVEL,
        "P1+P2 dual coin rise must latch single L3 bit"
    );
    assert_ne!(triple & (1 << DIP_IRQ_LEVEL), 0, "DIP L4 sticky in triple");
    assert_ne!(
        triple & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 latches with P2+DIP+coin triple"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x5A5A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3"
    );

    // W1C 三联隔离: L3 → L4 → L2.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x5A5A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "identical DIP after W1C must stay quiet"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending(),
        0,
        "W1C L2 clears triple pending"
    );

    // Second rise + second DIP → re-latch L3+L4 (+ VBlank).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA5A5)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 扩 ---
    console.memory.raise_irq_pending_mask(
        (1 << VBLANK_IRQ_LEVEL)
            | (1 << COIN_IRQ_LEVEL)
            | (1 << DIP_IRQ_LEVEL)
            | (1 << WATCHDOG_IRQ_LEVEL)
            | (1 << 7),
    );
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "nested L7 entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // RTE from L7 → back to L6 NOP pad (PC expand vs bare restore-to-entry).
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(
        console.cpu.pc, 0x1000,
        "RTE from L7 must resume L6 handler PC"
    );
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: host W1C L3 (coin) while nested IPL=6 still masks autovector.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );

    // Step NOP then RTE from L6 → entry IPL=5 / PC=0x0140.
    console.cpu.step(&mut console.memory).unwrap(); // NOP @1000
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "双 RTE + mid-L6 W1C must restore IPL=5"
    );

    // W1C L6+L7 — L2+L4 remain (L3 already cleared mid-handler).
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // Drop IPL=3 → L4; coin already cleared so L3 must not service.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2300;
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0F00);
    console.cpu.step(&mut console.memory).unwrap();

    // Fresh P2-only rise under IPL=2 services L3.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true; // held — no P1 edge
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives P2+DIP+coin triple + RTE expand"
    );
}

/// Round-30 #265: P2+DIP+coin+VBlank 四联同帧 + IPL=5→L6→L7→RTE 嵌套扩.
/// P1+P2 coin rises + DIP + VBlank (+WD sticky) → L3+L4+L2(+L6);
/// W1C isolation L3→L4→L2; ladder L6→nested L7 with mid-L7 W1C DIP,
/// re-nest L7 after first RTE, then NOP+RTE restores IPL=5.
#[test]
fn p2_dip_coin_vblank_quad_same_frame_ipl5_l6_l7_rte_nested_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        VBLANK_IRQ_LEVEL, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L4/$70, L6/$78 (NOP+RTE), L7/$7C (NOP+RTE for mid-handler W1C).
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP — re-nest / W1C window
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP — mid-L7 W1C
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    // --- P2+DIP+coin+VBlank 四联 ---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();

    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x3C3C)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP change must latch L4 before quad edges"
    );

    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();

    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 四联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 四联 frame"
    );
    let quad = console.memory.irq_pending();
    assert_eq!(
        quad & (1 << COIN_IRQ_LEVEL),
        1 << COIN_IRQ_LEVEL,
        "P1+P2 dual coin rise must latch single L3"
    );
    assert_ne!(quad & (1 << DIP_IRQ_LEVEL), 0, "DIP L4 sticky in 四联");
    assert_ne!(
        quad & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank L2 sticky in 四联"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x3C3C)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 四联"
    );

    // W1C 四联隔离: L3 → L4 → L2.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x3C3C)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "identical DIP after W1C must stay quiet"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending(),
        0,
        "W1C L2 clears 四联 pending"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2.
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xC3C3)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 嵌套扩 ---
    console.memory.raise_irq_pending_mask(
        (1 << VBLANK_IRQ_LEVEL)
            | (1 << COIN_IRQ_LEVEL)
            | (1 << DIP_IRQ_LEVEL)
            | (1 << WATCHDOG_IRQ_LEVEL)
            | (1 << 7),
    );
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7 entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);

    // Mid-L7: W1C DIP while NMI IPL=7 still masks L3/L4 autovector.
    console.cpu.step(&mut console.memory).unwrap(); // NOP @1200
    assert_eq!(console.cpu.pc, 0x1202);
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );

    // RTE from L7 → back to L6 NOP pad.
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(
        console.cpu.pc, 0x1000,
        "RTE from L7 must resume L6 handler PC"
    );
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Re-nest L7 while still in L6 (nested expand vs single nest).
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "re-nested L7 entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6 again
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: W1C L3 (coin) while IPL=6 still masks.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );

    // NOP then RTE from L6 → entry IPL=5 / PC=0x0140.
    console.cpu.step(&mut console.memory).unwrap(); // NOP @1000
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "双 L7 nest + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — L2 remains (L3/L4 already cleared mid-handler).
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true; // held — no P1 edge
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 四联 + nested RTE expand"
    );
}

/// Round-31 #274: P2+DIP+coin+VBlank+WD 五联同帧 + IPL=5→L6→L7→RTE 双嵌套扩.
/// P1+P2 coin + DIP + VBlank + watchdog FIRED → L3+L4+L2+L6;
/// W1C isolation L3→L4→L2→L6; ladder L6→L7→RTE→L7→RTE with mid W1C DIP/L3,
/// then NOP+RTE restores IPL=5.
#[test]
fn p2_dip_coin_vblank_wd_penta_same_frame_ipl5_l6_l7_rte_double_nest_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L4/$70, L6/$78 (NOP+RTE), L7/$7C (NOP+RTE).
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    // Clear RESET PC so watchdog timeout does not also request vector reset.
    console.memory.write32(4, 0).unwrap();
    // STOP so the frame ends before watchdog tick without executing forever.
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    // --- P2+DIP+coin+VBlank+WD 五联 ---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x5A5A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before 五联 frame"
    );

    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.run_frame(both_coins).expect("五联 frame");

    let penta = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << WATCHDOG_IRQ_LEVEL);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & penta,
        penta,
        "VBlank L2 + coin L3 + DIP L4 + WD L6 must latch same frame: {:#06x}",
        pending
    );
    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 五联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 五联 frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x5A5A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 五联"
    );

    // W1C 五联隔离: L3 → L4 → L2 → L6.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & penta,
        0,
        "W1C L6 clears last 五联 pending bit"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2 (WD already FIRED sticky).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA5A5)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 双嵌套扩 ---
    console.memory.raise_irq_pending_mask(
        (1 << VBLANK_IRQ_LEVEL)
            | (1 << COIN_IRQ_LEVEL)
            | (1 << DIP_IRQ_LEVEL)
            | (1 << WATCHDOG_IRQ_LEVEL)
            | (1 << 7),
    );
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    // Mid-L7: W1C DIP while NMI masks L3/L4.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Second nested L7 (双嵌套 vs 单次 nest).
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "second nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    // Mid-L7 again: W1C L3 while IPL=7.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: IPL=6 still masks VBlank (sticky); do not try_autovector(DIP)
    // here — try_autovector always re-raises the requested level first.
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP must stay clear after mid-first-L7 W1C (no re-raise)"
    );

    // NOP then RTE from L6 → entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "双嵌套 L7 + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — L2 remains (L3 cleared mid-L7; L4 cleared mid-first-L7).
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 五联 + 双嵌套 mid W1Cs"
    );

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true;
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 五联 + 双嵌套 RTE"
    );
    // Sticky FIRED remains for guest poll after 五联 + 双嵌套.
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(
        ctrl_after & WATCHDOG_CTRL_FIRED,
        0,
        "WD FIRED sticky survives 五联 + 双嵌套 RTE"
    );
}

/// Round-32 #283: P2+DIP+coin+VBlank+WD×IPL 六联同帧 + IPL=5→L6→L7→RTE 三联嵌套扩.
/// Same-frame L3+L4+L2+L6 with IPL=5 as sixth axis (masks L2–L4 service, still latches;
/// L6 services; L7 NMI wins); W1C L3→L4→L2→L6; ladder L6→L7×3 nest with mid W1C,
/// then NOP+RTE restores IPL=5; VBlank+FIRED sticky.
#[test]
fn p2_dip_coin_vblank_wd_ipl_hexa_same_frame_ipl5_l6_l7_rte_triple_nest_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L4/$70, L6/$78 (NOP+RTE), L7/$7C (NOP+RTE).
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    // Clear RESET PC so watchdog timeout does not also request vector reset.
    console.memory.write32(4, 0).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    // --- P2+DIP+coin+VBlank+WD×IPL 六联 ---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x6B6B)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before 六联 frame"
    );

    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.run_frame(both_coins).expect("六联 frame");

    let hexa = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << WATCHDOG_IRQ_LEVEL);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & hexa,
        hexa,
        "VBlank L2 + coin L3 + DIP L4 + WD L6 must latch same frame: {:#06x}",
        pending
    );
    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 六联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 六联 frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // IPL sixth axis: IPL=5 masks L2–L4 service but pending sticks; L6 still wins; L7 NMI wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & hexa,
        hexa,
        "IPL=5 must leave 六联 pending latched while masking L2–L4"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 services under IPL=5");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    // Nested L7 NMI still wins while in L6.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins over IPL=6");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "IPL=5 restored after L6 probe"
    );
    // L6 was consumed by the IPL-axis service probe — re-arm hexa for W1C isolation.
    console.memory.raise_irq_pending_mask(hexa);
    assert_eq!(
        console.memory.irq_pending() & hexa,
        hexa,
        "re-arm 六联 pending after IPL probe"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x6B6B)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 六联"
    );

    // W1C 六联隔离: L3 → L4 → L2 → L6.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & hexa,
        0,
        "W1C L6 clears last 六联 pending bit"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2 (WD FIRED sticky).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xB6B6)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 三联嵌套扩 ---
    console.memory.raise_irq_pending_mask(
        (1 << VBLANK_IRQ_LEVEL)
            | (1 << COIN_IRQ_LEVEL)
            | (1 << DIP_IRQ_LEVEL)
            | (1 << WATCHDOG_IRQ_LEVEL)
            | (1 << 7),
    );
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Second nested L7.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "second nested L7");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Third nested L7 (三联嵌套 vs 双嵌套).
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "third nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    // Mid-third-L7: W1C L2 while IPL=7 (do not try_autovector(DIP) — it re-raises).
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    // IPL=7 still masks coin; try_autovector re-raises L3 (already cleared mid-L7#2).
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    // Clear the L3 bit that try_autovector just re-raised under mask.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: IPL=6 masks a fresh VBlank raise; DIP/L3 stay clear (no re-raise).
    console.memory.tick_vblank_irq();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP must stay clear after mid-first-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 must stay clear after mid-third-L7 W1C"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky under IPL=6 mid-L6 after 三联"
    );

    // NOP then RTE from L6 → entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "三联嵌套 L7 + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — VBlank sticky from mid-L6 tick survives.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 六联 + 三联嵌套 mid W1Cs"
    );

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true;
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 六联 + 三联嵌套 RTE"
    );
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(
        ctrl_after & WATCHDOG_CTRL_FIRED,
        0,
        "WD FIRED sticky survives 六联 + 三联嵌套 RTE"
    );
}

/// Round-33 #292: P2+DIP+coin+VBlank+WD×IPL 七联同帧 + IPL=5→L6→L7→RTE 四联嵌套扩.
/// Same-frame L3+L4+L2+L6+L7 with IPL=5 as seventh-axis probe (masks L2–L4; L6 services;
/// L7 NMI wins); W1C L3→L4→L2→L6→L7; ladder L6→L7×4 nest with mid W1C,
/// then NOP+RTE restores IPL=5; VBlank+FIRED sticky.
#[test]
fn p2_dip_coin_vblank_wd_ipl_hepta_same_frame_ipl5_l6_l7_rte_quad_nest_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L4/$70, L6/$78 (NOP+RTE), L7/$7C (NOP+RTE).
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    console.memory.write32(4, 0).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    // --- P2+DIP+coin+VBlank+WD×IPL 七联（含 L7 第七轴）---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before 七联 frame"
    );

    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.run_frame(both_coins).expect("七联 frame");
    // Latch L7 as seventh same-frame axis (NMI sticky alongside WD/VBlank/coin/DIP).
    console.memory.raise_irq_pending_mask(1 << 7);

    let hepta = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << WATCHDOG_IRQ_LEVEL)
        | (1 << 7);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & hepta,
        hepta,
        "VBlank L2 + coin L3 + DIP L4 + WD L6 + L7 must latch same frame: {:#06x}",
        pending
    );
    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 七联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 七联 frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // IPL seventh-axis probe: IPL=5 masks L2–L4; L6 services; nested L7 wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & hepta,
        hepta,
        "IPL=5 must leave 七联 pending latched while masking L2–L4"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 services under IPL=5");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins over IPL=6");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "IPL=5 restored after L6 probe"
    );
    // L6+L7 consumed by probe — re-arm hepta for W1C isolation.
    console.memory.raise_irq_pending_mask(hepta);
    assert_eq!(
        console.memory.irq_pending() & hepta,
        hepta,
        "re-arm 七联 pending after IPL probe"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 七联"
    );

    // W1C 七联隔离: L3 → L4 → L2 → L6 → L7.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & hepta,
        0,
        "W1C L7 clears last 七联 pending bit"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2 (WD FIRED sticky).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA5A5)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 四联嵌套扩 ---
    console.memory.raise_irq_pending_mask(
        (1 << VBLANK_IRQ_LEVEL)
            | (1 << COIN_IRQ_LEVEL)
            | (1 << DIP_IRQ_LEVEL)
            | (1 << WATCHDOG_IRQ_LEVEL)
            | (1 << 7),
    );
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7 — mid W1C DIP.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Second nested L7 — mid W1C L3.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "second nested L7");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Third nested L7 — mid W1C L2.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "third nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fourth nested L7 (四联嵌套 vs 三联) — mid W1C L6 sticky bit then clear L3 re-raise.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fourth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    // Mid-fourth-L7: W1C WD while IPL=7 (L6 pending may already be clear from entry).
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    // Clear any L4 bit try_autovector re-raised under mask.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: IPL=6 masks a fresh VBlank raise; DIP/L3 stay clear.
    console.memory.tick_vblank_irq();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP must stay clear after mid-first/fourth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 must stay clear after mid-second/third-L7 W1C"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky under IPL=6 mid-L6 after 四联"
    );

    // NOP then RTE from L6 → entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "四联嵌套 L7 + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — VBlank sticky from mid-L6 tick survives.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 七联 + 四联嵌套 mid W1Cs"
    );

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true;
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 七联 + 四联嵌套 RTE"
    );
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(
        ctrl_after & WATCHDOG_CTRL_FIRED,
        0,
        "WD FIRED sticky survives 七联 + 四联嵌套 RTE"
    );
}

/// Round-34 #301: P2+DIP+coin+VBlank+WD×IPL 八联同帧 + IPL=5→L6→L7→RTE 五联嵌套扩.
/// Same-frame L3+L4+L2+L5+L6+L7 with IPL=5 eighth-axis probe (masks L2–L5; L6 services;
/// L7 NMI wins); W1C L3→L4→L2→L5→L6→L7; ladder L6→L7×5 nest with mid W1C,
/// then NOP+RTE restores IPL=5; VBlank+FIRED sticky.
#[test]
fn p2_dip_coin_vblank_wd_ipl_octa_same_frame_ipl5_l6_l7_rte_penta_nest_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L3/$6C, L4/$70, L5/$74 (NOP+RTE), L6/$78 (NOP+RTE), L7/$7C (NOP+RTE).
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x74, 0x0000_0D00).unwrap();
    console.memory.write16(0xD00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0xD02, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    console.memory.write32(4, 0).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    // --- P2+DIP+coin+VBlank+WD×IPL 八联（含 L5 第八轴）---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before 八联 frame"
    );

    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.run_frame(both_coins).expect("八联 frame");
    // Latch L5 + L7 as eighth/seventh same-frame axes.
    console.memory.raise_irq_pending_mask((1 << 5) | (1 << 7));

    let octa = (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << 5)
        | (1 << WATCHDOG_IRQ_LEVEL)
        | (1 << 7);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & octa,
        octa,
        "VBlank L2 + coin L3 + DIP L4 + L5 + WD L6 + L7 must latch same frame: {:#06x}",
        pending
    );
    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 八联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 八联 frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // IPL eighth-axis probe: IPL=5 masks L2–L5; L6 services; nested L7 wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(
        console.memory.irq_pending() & octa,
        octa,
        "IPL=5 must leave 八联 pending latched while masking L2–L5"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 services under IPL=5");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins over IPL=6");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "IPL=5 restored after L6 probe"
    );
    // L6+L7 consumed by probe — re-arm octa for W1C isolation.
    console.memory.raise_irq_pending_mask(octa);
    assert_eq!(
        console.memory.irq_pending() & octa,
        octa,
        "re-arm 八联 pending after IPL probe"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 八联"
    );

    // W1C 八联隔离: L3 → L4 → L2 → L5 → L6 → L7.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & octa,
        0,
        "W1C L7 clears last 八联 pending bit"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2 (WD FIRED sticky).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA5A5)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 五联嵌套扩 ---
    console.memory.raise_irq_pending_mask(octa);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7 — mid W1C DIP.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Second nested L7 — mid W1C L3.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "second nested L7");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Third nested L7 — mid W1C L2.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "third nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fourth nested L7 — mid W1C L5 (八联新轴).
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fourth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    // Clear any L5 bit try_autovector re-raised under mask.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fifth nested L7 (五联嵌套 vs 四联) — mid W1C L6 sticky bit then clear L3 re-raise.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fifth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: IPL=6 masks a fresh VBlank raise; DIP/L3/L5 stay clear.
    console.memory.tick_vblank_irq();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP must stay clear after mid-first/fifth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 must stay clear after mid-second/third-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << 5),
        0,
        "L5 must stay clear after mid-fourth-L7 W1C"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky under IPL=6 mid-L6 after 五联"
    );

    // NOP then RTE from L6 → entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "五联嵌套 L7 + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — VBlank sticky from mid-L6 tick survives.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 八联 + 五联嵌套 mid W1Cs"
    );

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true;
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 八联 + 五联嵌套 RTE"
    );
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(
        ctrl_after & WATCHDOG_CTRL_FIRED,
        0,
        "WD FIRED sticky survives 八联 + 五联嵌套 RTE"
    );

    // Under IPL=4, L5 still services (八联 L5 vector path).
    console.memory.raise_irq_pending_mask(1 << 5);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2400; // IPL=4
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0D00, "L5 services under IPL=4 after 八联");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);
}

/// Round-35 #310: P2+DIP+coin+VBlank+WD×IPL 九联同帧 + IPL=5→L6→L7→RTE 六联嵌套扩.
/// Same-frame L1+L3+L4+L2+L5+L6+L7 with IPL=5 ninth-axis probe (masks L1–L5; L6 services;
/// L7 NMI wins); W1C L3→L4→L2→L5→L1→L6→L7; ladder L6→L7×6 nest with mid W1C,
/// then NOP+RTE restores IPL=5; VBlank+FIRED sticky.
#[test]
fn p2_dip_coin_vblank_wd_ipl_nona_same_frame_ipl5_l6_l7_rte_hexa_nest_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L1/$64, L3/$6C, L4/$70, L5/$74 (NOP+RTE), L6/$78, L7/$7C.
    console.memory.write32(0x64, 0x0000_0C00).unwrap();
    console.memory.write16(0xC00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0xC02, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x74, 0x0000_0D00).unwrap();
    console.memory.write16(0xD00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0xD02, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    console.memory.write32(4, 0).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    // --- P2+DIP+coin+VBlank+WD×IPL 九联（含 L1 第九轴）---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before 九联 frame"
    );

    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.run_frame(both_coins).expect("九联 frame");
    // Latch L1 + L5 + L7 as ninth/eighth/seventh same-frame axes.
    console
        .memory
        .raise_irq_pending_mask((1 << 1) | (1 << 5) | (1 << 7));

    let nona = (1 << 1)
        | (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << 5)
        | (1 << WATCHDOG_IRQ_LEVEL)
        | (1 << 7);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & nona,
        nona,
        "L1 + VBlank L2 + coin L3 + DIP L4 + L5 + WD L6 + L7 must latch same frame: {:#06x}",
        pending
    );
    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 九联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 九联 frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // IPL ninth-axis probe: IPL=5 masks L1–L5; L6 services; nested L7 wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(!console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(
        console.memory.irq_pending() & nona,
        nona,
        "IPL=5 must leave 九联 pending latched while masking L1–L5"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 services under IPL=5");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins over IPL=6");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "IPL=5 restored after L6 probe"
    );
    // L6+L7 consumed by probe — re-arm nona for W1C isolation.
    console.memory.raise_irq_pending_mask(nona);
    assert_eq!(
        console.memory.irq_pending() & nona,
        nona,
        "re-arm 九联 pending after IPL probe"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 九联"
    );

    // W1C 九联隔离: L3 → L4 → L2 → L5 → L1 → L6 → L7.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & nona,
        0,
        "W1C L7 clears last 九联 pending bit"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2 (WD FIRED sticky).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA5A5)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 六联嵌套扩 ---
    console.memory.raise_irq_pending_mask(nona);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7 — mid W1C DIP.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Second nested L7 — mid W1C L3.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "second nested L7");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Third nested L7 — mid W1C L2.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "third nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fourth nested L7 — mid W1C L5.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fourth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fifth nested L7 — mid W1C L1 (九联新轴).
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fifth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert!(!console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Sixth nested L7 (六联嵌套 vs 五联) — mid W1C L6 sticky bit then clear L3 re-raise.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "sixth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: IPL=6 masks a fresh VBlank raise; DIP/L3/L5/L1 stay clear.
    console.memory.tick_vblank_irq();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP must stay clear after mid-first/sixth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 must stay clear after mid-second/third-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << 5),
        0,
        "L5 must stay clear after mid-fourth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << 1),
        0,
        "L1 must stay clear after mid-fifth-L7 W1C"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky under IPL=6 mid-L6 after 六联"
    );

    // NOP then RTE from L6 → entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "六联嵌套 L7 + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — VBlank sticky from mid-L6 tick survives.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 九联 + 六联嵌套 mid W1Cs"
    );

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true;
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 九联 + 六联嵌套 RTE"
    );
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(
        ctrl_after & WATCHDOG_CTRL_FIRED,
        0,
        "WD FIRED sticky survives 九联 + 六联嵌套 RTE"
    );

    // Under IPL=0, L1 still services (九联 L1 vector path).
    console.memory.raise_irq_pending_mask(1 << 1);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2000; // IPL=0
    assert!(console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    assert_eq!(console.cpu.pc, 0x0C00, "L1 services under IPL=0 after 九联");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0000);

    // Under IPL=4, L5 still services.
    console.memory.raise_irq_pending_mask(1 << 5);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2400; // IPL=4
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0D00, "L5 services under IPL=4 after 九联");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);
}

/// Round-36 #319: P2+DIP+coin+VBlank+WD×IPL 十联同帧 + IPL=5→L6→L7→RTE 七联嵌套扩.
/// Same-frame L1+L3+L4+L2+L5+L6+L7 with IPL=5 ninth-axis + IPL=6 tenth-axis probe
/// (IPL=6 masks L6; L7 NMI wins); W1C L3→L4→L2→L5→L1→L6→L7; ladder L6→L7×7 nest with
/// mid W1C, then NOP+RTE restores IPL=5; VBlank+FIRED sticky.
#[test]
fn p2_dip_coin_vblank_wd_ipl_deca_same_frame_ipl5_l6_l7_rte_hepta_nest_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L1/$64, L3/$6C, L4/$70, L5/$74 (NOP+RTE), L6/$78, L7/$7C.
    console.memory.write32(0x64, 0x0000_0C00).unwrap();
    console.memory.write16(0xC00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0xC02, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x74, 0x0000_0D00).unwrap();
    console.memory.write16(0xD00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0xD02, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    console.memory.write32(4, 0).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    // --- P2+DIP+coin+VBlank+WD×IPL 十联（含 L1 第九轴 + IPL=6 第十轴）---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before 十联 frame"
    );

    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.run_frame(both_coins).expect("十联 frame");
    // Latch L1 + L5 + L7 as same-frame axes.
    console
        .memory
        .raise_irq_pending_mask((1 << 1) | (1 << 5) | (1 << 7));

    let deca = (1 << 1)
        | (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << 5)
        | (1 << WATCHDOG_IRQ_LEVEL)
        | (1 << 7);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & deca,
        deca,
        "L1 + VBlank L2 + coin L3 + DIP L4 + L5 + WD L6 + L7 must latch same frame: {:#06x}",
        pending
    );
    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 十联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 十联 frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // IPL ninth-axis probe: IPL=5 masks L1–L5; L6 services; nested L7 wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(!console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(
        console.memory.irq_pending() & deca,
        deca,
        "IPL=5 must leave 十联 pending latched while masking L1–L5"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 services under IPL=5");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins over IPL=6");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "IPL=5 restored after L6 probe"
    );

    // Tenth-axis IPL=6 probe: masks L6; L7 still services; pending L1–L5 stay latched.
    console.memory.raise_irq_pending_mask(deca);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2600; // IPL=6
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(
        console.memory.irq_pending() & deca,
        deca,
        "IPL=6 tenth-axis must leave 十联 pending latched while masking L6"
    );
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins under IPL=6 tenth-axis");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0600,
        "IPL=6 restored after L7 tenth-axis probe"
    );
    // L7 consumed — re-arm deca for W1C isolation.
    console.memory.raise_irq_pending_mask(deca);
    assert_eq!(
        console.memory.irq_pending() & deca,
        deca,
        "re-arm 十联 pending after IPL probes"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 十联"
    );

    // W1C 十联隔离: L3 → L4 → L2 → L5 → L1 → L6 → L7.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & deca,
        0,
        "W1C L7 clears last 十联 pending bit"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2 (WD FIRED sticky).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA5A5)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 七联嵌套扩 ---
    console.memory.raise_irq_pending_mask(deca);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7 — mid W1C DIP.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Second nested L7 — mid W1C L3.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "second nested L7");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Third nested L7 — mid W1C L2.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "third nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fourth nested L7 — mid W1C L5.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fourth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fifth nested L7 — mid W1C L1.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fifth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert!(!console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Sixth nested L7 — mid W1C L6 sticky bit then clear L3 re-raise.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "sixth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Seventh nested L7 (七联嵌套 vs 六联) — mid W1C L7 sticky then re-raise mask check.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "seventh nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 7), 0);
    // Re-raise L7 while still nested — sticky again but already in L7 handler.
    console.memory.raise_irq_pending_mask(1 << 7);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 7), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: IPL=6 masks a fresh VBlank raise; DIP/L3/L5/L1 stay clear.
    console.memory.tick_vblank_irq();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP must stay clear after mid-first/sixth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 must stay clear after mid-second/third-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << 5),
        0,
        "L5 must stay clear after mid-fourth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << 1),
        0,
        "L1 must stay clear after mid-fifth-L7 W1C"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky under IPL=6 mid-L6 after 七联"
    );

    // NOP then RTE from L6 → entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "七联嵌套 L7 + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — VBlank sticky from mid-L6 tick survives.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 十联 + 七联嵌套 mid W1Cs"
    );

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true;
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 十联 + 七联嵌套 RTE"
    );
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(
        ctrl_after & WATCHDOG_CTRL_FIRED,
        0,
        "WD FIRED sticky survives 十联 + 七联嵌套 RTE"
    );

    // Under IPL=0, L1 still services (十联 L1 vector path).
    console.memory.raise_irq_pending_mask(1 << 1);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2000; // IPL=0
    assert!(console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    assert_eq!(console.cpu.pc, 0x0C00, "L1 services under IPL=0 after 十联");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0000);

    // Under IPL=4, L5 still services.
    console.memory.raise_irq_pending_mask(1 << 5);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2400; // IPL=4
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0D00, "L5 services under IPL=4 after 十联");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);

    // Under IPL=6, L6 still masked after 十联 (tenth-axis confirmation).
    console
        .memory
        .raise_irq_pending_mask(1 << WATCHDOG_IRQ_LEVEL);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2600; // IPL=6
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL),
        0,
        "L6 remains latched under IPL=6 after 十联"
    );
}

/// Round-37 #328: P2+DIP+coin+VBlank+WD×IPL 十一联同帧 + IPL=5→L6→L7→RTE 八联嵌套扩.
/// Same-frame L1+L3+L4+L2+L5+L6+L7 with IPL=5/6 + **IPL=1 eleventh-axis**
/// (IPL=1 masks L1; L2 services; L7 NMI wins); W1C L3→L4→L2→L5→L1→L6→L7;
/// ladder L6→L7×8 nest with mid W1C, then NOP+RTE restores IPL=5; VBlank+FIRED sticky.
#[test]
fn p2_dip_coin_vblank_wd_ipl_undeca_same_frame_ipl5_l6_l7_rte_octa_nest_expand() {
    use memory::{
        COIN_IRQ_LEVEL, DIP_IRQ_LEVEL, IO_BASE, IO_OFF_DIP, IO_OFF_IRQ_PENDING,
        IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, VBLANK_IRQ_LEVEL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_IRQ_LEVEL,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Vectors: L1/$64, L3/$6C, L4/$70, L5/$74 (NOP+RTE), L6/$78, L7/$7C.
    console.memory.write32(0x64, 0x0000_0C00).unwrap();
    console.memory.write16(0xC00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0xC02, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x6C, 0x0000_0E00).unwrap();
    console.memory.write16(0xE00, 0x4E73).unwrap();
    console.memory.write32(0x70, 0x0000_0F00).unwrap();
    console.memory.write16(0xF00, 0x4E73).unwrap();
    console.memory.write32(0x74, 0x0000_0D00).unwrap();
    console.memory.write16(0xD00, 0x4E71).unwrap(); // NOP
    console.memory.write16(0xD02, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x78, 0x0000_1000).unwrap();
    console.memory.write16(0x1000, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1002, 0x4E73).unwrap(); // RTE
    console.memory.write32(0x7C, 0x0000_1200).unwrap();
    console.memory.write16(0x1200, 0x4E71).unwrap(); // NOP
    console.memory.write16(0x1202, 0x4E73).unwrap(); // RTE

    console.memory.write32(4, 0).unwrap();
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    // --- P2+DIP+coin+VBlank+WD×IPL 十一联（含 L1 第九轴 + IPL=6 第十轴）---
    console.memory.coin_prev_p1 = false;
    console.memory.coin_prev_p2 = false;
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_ne!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP edge raises L4 before 十一联 frame"
    );

    let coin0 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    let mut both_coins = ArcadeFrameInput::default();
    both_coins.player1.coin = true;
    both_coins.player2.coin = true;
    console.run_frame(both_coins).expect("十一联 frame");
    // Latch L1 + L5 + L7 as same-frame axes.
    console
        .memory
        .raise_irq_pending_mask((1 << 1) | (1 << 5) | (1 << 7));

    let deca = (1 << 1)
        | (1 << VBLANK_IRQ_LEVEL)
        | (1 << COIN_IRQ_LEVEL)
        | (1 << DIP_IRQ_LEVEL)
        | (1 << 5)
        | (1 << WATCHDOG_IRQ_LEVEL)
        | (1 << 7);
    let pending = console.memory.irq_pending();
    assert_eq!(
        pending & deca,
        deca,
        "L1 + VBlank L2 + coin L3 + DIP L4 + L5 + WD L6 + L7 must latch same frame: {:#06x}",
        pending
    );
    let coin1 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!(
        coin1 & 0xFF,
        (coin0 & 0xFF).saturating_add(1),
        "P1 counter advances on 十一联 frame"
    );
    assert_eq!(
        (coin1 >> 8) & 0xFF,
        ((coin0 >> 8) & 0xFF).saturating_add(1),
        "P2 counter advances on 十一联 frame"
    );
    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);

    // IPL ninth-axis probe: IPL=5 masks L1–L5; L6 services; nested L7 wins.
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5
    assert!(!console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(
        console.memory.irq_pending() & deca,
        deca,
        "IPL=5 must leave 十一联 pending latched while masking L1–L5"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 services under IPL=5");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins over IPL=6");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "IPL=5 restored after L6 probe"
    );

    // Tenth-axis IPL=6 probe: masks L6; L7 still services; pending L1–L5 stay latched.
    console.memory.raise_irq_pending_mask(deca);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2600; // IPL=6
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(
        console.memory.irq_pending() & deca,
        deca,
        "IPL=6 tenth-axis must leave 十一联 pending latched while masking L6"
    );
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "L7 NMI wins under IPL=6 tenth-axis");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE → entry
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0600,
        "IPL=6 restored after L7 tenth-axis probe"
    );

    // Eleventh-axis IPL=1 probe: masks L1; L3 services; L7 NMI wins; pending stays.
    console.memory.raise_irq_pending_mask(deca);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2100; // IPL=1
    assert!(!console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    assert_eq!(
        console.memory.irq_pending() & deca,
        deca,
        "IPL=1 eleventh-axis must leave 十一联 pending latched while masking L1"
    );
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.cpu.pc, 0x0E00,
        "L3 services under IPL=1 eleventh-axis"
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE (L3 is RTE-only at 0xE00)
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0100,
        "IPL=1 restored after L3 eleventh-axis probe"
    );
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(
        console.cpu.pc, 0x1200,
        "L7 NMI wins under IPL=1 eleventh-axis"
    );
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0100);

    // L7 consumed — re-arm deca for W1C isolation.
    console.memory.raise_irq_pending_mask(deca);
    assert_eq!(
        console.memory.irq_pending() & deca,
        deca,
        "re-arm 十一联 pending after IPL probes"
    );

    // Held coins + identical DIP: counters advance, no re-edge.
    console.memory.set_input_ports(both_coins);
    let coin2 = console
        .memory
        .read16(IO_BASE + memory::IO_OFF_COIN as u32)
        .unwrap();
    assert_eq!((coin2 >> 8) & 0xFF, ((coin1 >> 8) & 0xFF).saturating_add(1));
    assert_eq!(coin2 & 0xFF, (coin1 & 0xFF).saturating_add(1));
    let l3_held = console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL);
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0x7A7A)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        l3_held,
        "held P1+P2 must not re-edge L3 in 十一联"
    );

    // W1C 十一联隔离: L3 → L4 → L2 → L5 → L1 → L6 → L7.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);
    console.memory.set_input_ports(both_coins);
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "held coins after W1C L3 must not re-edge"
    );

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);

    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(
        console.memory.irq_pending() & deca,
        0,
        "W1C L7 clears last 十一联 pending bit"
    );

    // Second rise + second DIP + VBlank → re-latch L3+L4+L2 (WD FIRED sticky).
    console.memory.set_input_ports(ArcadeFrameInput::default());
    console
        .memory
        .write16(IO_BASE + IO_OFF_DIP as u32, 0xA5A5)
        .unwrap();
    console.memory.set_input_ports(both_coins);
    console.memory.tick_vblank_irq();
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_ne!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);

    // --- IPL=5→L6→L7→RTE 八联嵌套扩 ---
    console.memory.raise_irq_pending_mask(deca);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2500; // IPL=5

    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x1000, "L6 ladder entry");
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // First nested L7 — mid W1C DIP.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "first nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Second nested L7 — mid W1C L3.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "second nested L7");
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Third nested L7 — mid W1C L2.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "third nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << VBLANK_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << COIN_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fourth nested L7 — mid W1C L5.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fourth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert!(!console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Fifth nested L7 — mid W1C L1.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "fifth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert!(!console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 1)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Sixth nested L7 — mid W1C L6 sticky bit then clear L3 re-raise.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "sixth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << WATCHDOG_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL), 0);
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, DIP_IRQ_LEVEL)
            .unwrap()
    );
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Seventh nested L7 (八联嵌套 vs 六联) — mid W1C L7 sticky then re-raise mask check.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "seventh nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 7), 0);
    // Re-raise L7 while still nested — sticky again but already in L7 handler.
    console.memory.raise_irq_pending_mask(1 << 7);
    assert_ne!(console.memory.irq_pending() & (1 << 7), 0);
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 7), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Eighth nested L7 (八联嵌套 vs 七联) — mid W1C L4 sticky then clear.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x1200, "eighth nested L7");
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console.memory.raise_irq_pending_mask(1 << DIP_IRQ_LEVEL);
    assert_ne!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << DIP_IRQ_LEVEL)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    console.cpu.step(&mut console.memory).unwrap(); // RTE → L6
    assert_eq!(console.cpu.pc, 0x1000);
    assert_eq!(console.cpu.sr & 0x0700, 0x0600);

    // Mid-L6: IPL=6 masks a fresh VBlank raise; DIP/L3/L5/L1 stay clear.
    console.memory.tick_vblank_irq();
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, VBLANK_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL),
        0,
        "DIP must stay clear after mid-first/sixth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL),
        0,
        "L3 must stay clear after mid-second/third-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << 5),
        0,
        "L5 must stay clear after mid-fourth-L7 W1C"
    );
    assert_eq!(
        console.memory.irq_pending() & (1 << 1),
        0,
        "L1 must stay clear after mid-fifth-L7 W1C"
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky under IPL=6 mid-L6 after 八联"
    );

    // NOP then RTE from L6 → entry IPL=5.
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    assert_eq!(console.cpu.pc, 0x1002);
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(
        console.cpu.sr & 0x0700,
        0x0500,
        "八联嵌套 L7 + mid W1C must restore IPL=5"
    );

    // W1C L6+L7 — VBlank sticky from mid-L6 tick survives.
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_IRQ_PENDING as u32,
            (1 << WATCHDOG_IRQ_LEVEL) | (1 << 7),
        )
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << DIP_IRQ_LEVEL), 0);
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_eq!(console.memory.irq_pending() & (1 << 1), 0);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 十一联 + 八联嵌套 mid W1Cs"
    );

    // Fresh P2-only rise under IPL=2 services L3; VBlank sticky survives.
    console.memory.coin_prev_p1 = true;
    console.memory.coin_prev_p2 = false;
    let mut p2_only = ArcadeFrameInput::default();
    p2_only.player1.coin = true;
    p2_only.player2.coin = true;
    console.memory.set_input_ports(p2_only);
    assert_ne!(console.memory.irq_pending() & (1 << COIN_IRQ_LEVEL), 0);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2200;
    assert!(
        console
            .cpu
            .try_autovector(&mut console.memory, COIN_IRQ_LEVEL)
            .unwrap()
    );
    assert_eq!(console.cpu.pc, 0x0E00);
    assert_ne!(
        console.memory.irq_pending() & (1 << VBLANK_IRQ_LEVEL),
        0,
        "VBlank sticky survives 十一联 + 八联嵌套 RTE"
    );
    let ctrl_after = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(
        ctrl_after & WATCHDOG_CTRL_FIRED,
        0,
        "WD FIRED sticky survives 十一联 + 八联嵌套 RTE"
    );

    // Under IPL=0, L1 still services (十一联 L1 vector path).
    console.memory.raise_irq_pending_mask(1 << 1);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2000; // IPL=0
    assert!(console.cpu.try_autovector(&mut console.memory, 1).unwrap());
    assert_eq!(
        console.cpu.pc, 0x0C00,
        "L1 services under IPL=0 after 十一联"
    );
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0000);

    // Under IPL=4, L5 still services.
    console.memory.raise_irq_pending_mask(1 << 5);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2400; // IPL=4
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(
        console.cpu.pc, 0x0D00,
        "L5 services under IPL=4 after 十一联"
    );
    console.cpu.step(&mut console.memory).unwrap(); // NOP
    console.cpu.step(&mut console.memory).unwrap(); // RTE
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);

    // Under IPL=6, L6 still masked after 十一联 (tenth-axis confirmation).
    console
        .memory
        .raise_irq_pending_mask(1 << WATCHDOG_IRQ_LEVEL);
    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1C00;
    console.cpu.sr = 0x2600; // IPL=6
    assert!(
        !console
            .cpu
            .try_autovector(&mut console.memory, WATCHDOG_IRQ_LEVEL)
            .unwrap()
    );
    assert_ne!(
        console.memory.irq_pending() & (1 << WATCHDOG_IRQ_LEVEL),
        0,
        "L6 remains latched under IPL=6 after 十一联"
    );
}

#[test]
fn irq_pending_multi_bit_w1c_ignores_bit0_and_high_byte() {
    use memory::{IO_BASE, IO_OFF_IRQ_PENDING};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    console
        .memory
        .raise_irq_pending_mask((1 << 1) | (1 << 3) | (1 << 5) | (1 << 7));
    assert_eq!(console.memory.irq_pending(), 0x00AA);

    // bit0-only write is a no-op (levels start at bit1).
    assert_eq!(console.memory.acknowledge_irq(0x0001), 0);
    assert_eq!(console.memory.irq_pending(), 0x00AA);
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 0x0001)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0x00AA);

    // Multi-bit W1C clears L1+L3+L5; L7 remains.
    let cleared = console
        .memory
        .acknowledge_irq((1 << 1) | (1 << 3) | (1 << 5) | 0x0100);
    assert_eq!(cleared, (1 << 1) | (1 << 3) | (1 << 5));
    assert_eq!(console.memory.irq_pending(), 1 << 7);

    // High-byte write8 cannot clear levels 1..=7.
    console
        .memory
        .write8(IO_BASE + IO_OFF_IRQ_PENDING as u32 + 1, 0xFF)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 1 << 7);

    // Byte ack at low address clears L7.
    console
        .memory
        .write8(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 7)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);
}

#[test]
fn irq_acknowledge_write_clears_pending_bits() {
    use memory::{IO_BASE, IO_OFF_IRQ_PENDING};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    console.memory.write32(0x74, 0x0000_0A00).unwrap();
    console.memory.write16(0xA00, 0x60FE).unwrap();
    console.memory.write32(0x6C, 0x0000_0900).unwrap();
    console.memory.write16(0x900, 0x60FE).unwrap();

    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1B00;
    console.cpu.sr = 0x2000;
    console
        .cpu
        .apply_autovector(&mut console.memory, 5)
        .unwrap();
    // Masked L3 still latches sticky pending for guest poll/ack.
    console.cpu.sr = 0x2500;
    assert!(!console.cpu.try_autovector(&mut console.memory, 3).unwrap());
    let pending = console.memory.irq_pending();
    assert_ne!(pending & (1 << 5), 0);
    assert_ne!(pending & (1 << 3), 0);

    // Write-1-to-clear only L5; L3 remains.
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 5)
        .unwrap();
    assert_eq!(console.memory.irq_pending() & (1 << 5), 0);
    assert_ne!(console.memory.irq_pending() & (1 << 3), 0);

    // Byte ack path clears L3.
    console
        .memory
        .write8(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 3)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);
}

#[test]
fn stop_plus_irq_wake_then_ack_and_rte() {
    use memory::{IO_BASE, IO_OFF_IRQ_PENDING};
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // L4 @$70 → RTE handler
    console.memory.write32(0x70, 0x0000_0C00).unwrap();
    console.memory.write16(0xC00, 0x4E73).unwrap();

    // STOP #$2000 (S, IPL=0) then wake with L4.
    console.memory.write16(0x100, 0x4E72).unwrap();
    console.memory.write16(0x102, 0x2000).unwrap();
    console.cpu.pc = 0x100;
    console.cpu.a[7] = 0x1900;
    console.cpu.sr = 0x2700;
    console.cpu.step(&mut console.memory).unwrap();
    assert!(console.memory.halt_requested);
    assert_eq!(console.cpu.sr, 0x2000);

    assert!(
        console
            .cpu
            .wake_stop_with_irq(&mut console.memory, 4)
            .unwrap()
    );
    assert!(!console.memory.halt_requested);
    assert_eq!(console.cpu.pc, 0x0C00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);
    assert_ne!(console.memory.irq_pending() & (1 << 4), 0);

    // Guest IRQ acknowledge write path (W1C bit4).
    console
        .memory
        .write16(IO_BASE + IO_OFF_IRQ_PENDING as u32, 1 << 4)
        .unwrap();
    assert_eq!(console.memory.irq_pending(), 0);

    // RTE restores full STOP SR (IPL=0) and resumes after STOP.
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x104);
    assert_eq!(console.cpu.sr & 0x0700, 0x0000);
    assert_eq!(console.cpu.sr & 0x2000, 0x2000);
}

#[test]
fn watchdog_fired_count_and_reset_vectors() {
    use memory::{
        IO_BASE, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, IO_OFF_WATCHDOG_FIRED_COUNT,
        WATCHDOG_CTRL_ENABLE, WATCHDOG_CTRL_FIRED,
    };
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();

    // Plant RESET vectors + a landing BRA.S at $0200.
    console.memory.write32(0, 0x0000_1000).unwrap(); // SSP
    console.memory.write32(4, 0x0000_0200).unwrap(); // PC
    console.memory.write16(0x200, 0x60FE).unwrap(); // BRA.S .
    console.cpu.pc = 0x100;
    console.cpu.a[7] = 0;
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();

    console
        .run_frame(ArcadeFrameInput::default())
        .expect("frame");

    let ctrl = console
        .memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_eq!(console.memory.watchdog_timeout_resets, 1);
    assert_eq!(
        console
            .memory
            .read16(IO_BASE + IO_OFF_WATCHDOG_FIRED_COUNT as u32)
            .unwrap(),
        1
    );
    assert_eq!(console.cpu.pc, 0x200);
    assert_eq!(console.cpu.a[7], 0x1000);

    // Second timeout bumps the guest-visible FIRED count.
    console
        .memory
        .write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1)
        .unwrap();
    console
        .memory
        .write16(
            IO_BASE + IO_OFF_WATCHDOG_CTRL as u32,
            WATCHDOG_CTRL_ENABLE | WATCHDOG_CTRL_FIRED,
        )
        .unwrap();
    console
        .run_frame(ArcadeFrameInput::default())
        .expect("frame 2");
    assert_eq!(console.memory.watchdog_timeout_resets, 2);
    assert_eq!(
        console
            .memory
            .read16(IO_BASE + IO_OFF_WATCHDOG_FIRED_COUNT as u32)
            .unwrap(),
        2
    );
    assert_eq!(console.cpu.pc, 0x200);
}

#[test]
fn nmi_autovector_stacks_and_jumps() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // NMI vector #31 @ $7C → handler $0300 (BRA.S .)
    console.memory.write32(0x7C, 0x0000_0300).unwrap();
    console.memory.write16(0x300, 0x60FE).unwrap();
    console.cpu.pc = 0x0100;
    console.cpu.a[7] = 0x1000;
    console.cpu.sr = 0x2000; // supervisor, IPL=0
    console
        .cpu
        .apply_autovector(&mut console.memory, 7)
        .unwrap();
    assert_eq!(console.cpu.pc, 0x0300);
    assert_eq!(console.cpu.a[7], 0x1000 - 6);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700); // IPL=7
    assert_eq!(console.memory.read16(0x0FFA).unwrap(), 0x2000); // stacked SR
    assert_eq!(console.memory.read32(0x0FFC).unwrap(), 0x0100); // stacked PC
}

#[test]
fn trap_n_uses_exception_vector() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // TRAP #3 → vector 35 @ $8C
    console.memory.write32(0x8C, 0x0000_0400).unwrap();
    console.memory.write16(0x400, 0x4E71).unwrap(); // NOP
    console.cpu.pc = 0x0200;
    console.cpu.a[7] = 0x2000;
    console.cpu.sr = 0x2700;
    console.memory.write16(0x0200, 0x4E43).unwrap(); // TRAP #3
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x0400);
    assert_eq!(console.cpu.a[7], 0x2000 - 6);
    // IPL unchanged for TRAP.
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
    assert!(!console.memory.halt_requested);
}

#[test]
fn irq_level2_autovector_and_trapv_vector() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // Level-2 autovector #26 @ $68 → $0500
    console.memory.write32(0x68, 0x0000_0500).unwrap();
    console.memory.write16(0x500, 0x4E71).unwrap(); // NOP
    // TRAPV vector #7 @ $1C → $0600
    console.memory.write32(0x1C, 0x0000_0600).unwrap();
    console.memory.write16(0x600, 0x4E71).unwrap();

    console.cpu.pc = 0x0100;
    console.cpu.a[7] = 0x1800;
    console.cpu.sr = 0x2000;
    console
        .cpu
        .apply_autovector(&mut console.memory, 2)
        .unwrap();
    assert_eq!(console.cpu.pc, 0x0500);
    assert_eq!(console.cpu.sr & 0x0700, 0x0200); // IPL=2
    assert_eq!(console.cpu.a[7], 0x1800 - 6);

    // TRAPV with V clear → no jump.
    console.cpu.pc = 0x0200;
    console.cpu.a[7] = 0x1800;
    console.cpu.sr = 0x2000; // V=0
    console.memory.write16(0x0200, 0x4E76).unwrap();
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x0202);

    // TRAPV with V set → vector handler.
    console.cpu.pc = 0x0210;
    console.cpu.a[7] = 0x1800;
    console.cpu.sr = 0x2002; // V=1
    console.memory.write16(0x0210, 0x4E76).unwrap();
    console.cpu.step(&mut console.memory).unwrap();
    assert_eq!(console.cpu.pc, 0x0600);
    assert_eq!(console.cpu.a[7], 0x1800 - 6);
}

#[test]
fn irq_level1_and_level4_autovector() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // Level-1 autovector #25 @ $64 → $0700 (BRA.S .)
    console.memory.write32(0x64, 0x0000_0700).unwrap();
    console.memory.write16(0x700, 0x60FE).unwrap();
    // Level-4 autovector #28 @ $70 → $0800 (BRA.S .)
    console.memory.write32(0x70, 0x0000_0800).unwrap();
    console.memory.write16(0x800, 0x60FE).unwrap();

    console.cpu.pc = 0x0100;
    console.cpu.a[7] = 0x1900;
    console.cpu.sr = 0x2000; // supervisor, IPL=0
    console
        .cpu
        .apply_autovector(&mut console.memory, 1)
        .unwrap();
    assert_eq!(console.cpu.pc, 0x0700);
    assert_eq!(console.cpu.sr & 0x0700, 0x0100); // IPL=1
    assert_eq!(console.cpu.a[7], 0x1900 - 6);
    assert_eq!(console.memory.read16(0x18FA).unwrap(), 0x2000); // stacked SR
    assert_eq!(console.memory.read32(0x18FC).unwrap(), 0x0100); // stacked PC

    console.cpu.pc = 0x0110;
    console.cpu.a[7] = 0x1900;
    console.cpu.sr = 0x2000;
    console
        .cpu
        .apply_autovector(&mut console.memory, 4)
        .unwrap();
    assert_eq!(console.cpu.pc, 0x0800);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400); // IPL=4
    assert_eq!(console.cpu.a[7], 0x1900 - 6);
    assert_eq!(console.memory.read16(0x18FA).unwrap(), 0x2000); // stacked SR
    assert_eq!(console.memory.read32(0x18FC).unwrap(), 0x0110); // stacked PC
    assert!(!console.memory.halt_requested);
}

#[test]
fn irq_ipl_mask_ignores_lower_levels() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // L3 @$6C → $0900; L5 @$74 → $0A00; L7 @$7C → $0B00
    console.memory.write32(0x6C, 0x0000_0900).unwrap();
    console.memory.write16(0x900, 0x60FE).unwrap();
    console.memory.write32(0x74, 0x0000_0A00).unwrap();
    console.memory.write16(0xA00, 0x60FE).unwrap();
    console.memory.write32(0x7C, 0x0000_0B00).unwrap();
    console.memory.write16(0xB00, 0x60FE).unwrap();

    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1B00;
    console.cpu.sr = 0x2400; // IPL=4
    // L3 ≤ IPL → ignored.
    assert!(!console.cpu.try_autovector(&mut console.memory, 3).unwrap());
    assert_eq!(console.cpu.pc, 0x0140);
    assert_eq!(console.cpu.sr & 0x0700, 0x0400);

    // L5 > IPL → taken.
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0A00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);

    // L7 (NMI) always wins even when IPL=7.
    console.cpu.pc = 0x0150;
    console.cpu.a[7] = 0x1B00;
    console.cpu.sr = 0x2700;
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x0B00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
}

#[test]
fn irq_nested_l5_then_l4_ignored_l7_nmi_wins() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // L4 @$70 → $0800; L5 @$74 → $0A00; L7 @$7C → $0B00
    console.memory.write32(0x70, 0x0000_0800).unwrap();
    console.memory.write16(0x800, 0x60FE).unwrap();
    console.memory.write32(0x74, 0x0000_0A00).unwrap();
    console.memory.write16(0xA00, 0x60FE).unwrap();
    console.memory.write32(0x7C, 0x0000_0B00).unwrap();
    console.memory.write16(0xB00, 0x60FE).unwrap();

    console.cpu.pc = 0x0140;
    console.cpu.a[7] = 0x1B00;
    console.cpu.sr = 0x2400; // IPL=4

    // L5 > IPL=4 → taken; nested IPL=5 masks lower levels.
    assert!(console.cpu.try_autovector(&mut console.memory, 5).unwrap());
    assert_eq!(console.cpu.pc, 0x0A00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);

    // L4 ≤ IPL=5 → ignored while inside L5 handler.
    assert!(!console.cpu.try_autovector(&mut console.memory, 4).unwrap());
    assert_eq!(console.cpu.pc, 0x0A00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0500);

    // L7 (NMI) always wins even when IPL=5.
    assert!(console.cpu.try_autovector(&mut console.memory, 7).unwrap());
    assert_eq!(console.cpu.pc, 0x0B00);
    assert_eq!(console.cpu.sr & 0x0700, 0x0700);
}

#[test]
fn irq_level3_level5_and_level6_autovector() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    // L3 #27 @$6C → $0900; L5 #29 @$74 → $0A00; L6 #30 @$78 → $0B00
    console.memory.write32(0x6C, 0x0000_0900).unwrap();
    console.memory.write16(0x900, 0x60FE).unwrap();
    console.memory.write32(0x74, 0x0000_0A00).unwrap();
    console.memory.write16(0xA00, 0x60FE).unwrap();
    console.memory.write32(0x78, 0x0000_0B00).unwrap();
    console.memory.write16(0xB00, 0x60FE).unwrap();

    for (level, pc, ipl) in [
        (3u8, 0x0900u32, 0x0300u16),
        (5, 0x0A00, 0x0500),
        (6, 0x0B00, 0x0600),
    ] {
        console.cpu.pc = 0x0120;
        console.cpu.a[7] = 0x1A00;
        console.cpu.sr = 0x2000;
        console
            .cpu
            .apply_autovector(&mut console.memory, level)
            .unwrap();
        assert_eq!(console.cpu.pc, pc);
        assert_eq!(console.cpu.sr & 0x0700, ipl);
        assert_eq!(console.cpu.a[7], 0x1A00 - 6);
    }
}

#[test]
fn watchdog_kick_alias_reloads_countdown() {
    use memory::{IO_BASE, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_KICK, WATCHDOG_DEFAULT_PERIOD};
    let mut memory = memory::Memory::new();
    memory.write16(IO_BASE + IO_OFF_WATCHDOG as u32, 2).unwrap();
    memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_KICK as u32, 0)
        .unwrap(); // 0 → default period
    assert_eq!(
        memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(),
        WATCHDOG_DEFAULT_PERIOD
    );
    memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_KICK as u32, 5)
        .unwrap();
    assert_eq!(memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(), 5);
}

#[test]
fn watchdog_counts_down_fires_and_clears() {
    use memory::{
        IO_BASE, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED, WATCHDOG_DEFAULT_PERIOD,
    };
    let mut memory = memory::Memory::new();
    memory.write16(IO_BASE + IO_OFF_WATCHDOG as u32, 3).unwrap();
    memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();
    memory.tick_watchdog();
    memory.tick_watchdog();
    assert_eq!(memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(), 1);
    memory.tick_watchdog();
    let ctrl = memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert!(memory.take_halt_request());

    // write-1-to-clear fired; zero reload uses default period.
    memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_FIRED)
        .unwrap();
    assert_eq!(
        memory
            .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
            .unwrap()
            & WATCHDOG_CTRL_FIRED,
        0
    );
    memory.write16(IO_BASE + IO_OFF_WATCHDOG as u32, 0).unwrap();
    assert_eq!(
        memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(),
        WATCHDOG_DEFAULT_PERIOD
    );
}

#[test]
fn watchdog_timeout_resets_counter_and_io_bits() {
    use crate::input::{ArcadeFrameInput, ArcadePad};
    use memory::{
        IO_BASE, IO_OFF_COIN, IO_OFF_DIP, IO_OFF_P1, IO_OFF_P2, IO_OFF_WATCHDOG,
        IO_OFF_WATCHDOG_CTRL, WATCHDOG_CTRL_ENABLE, WATCHDOG_CTRL_FIRED,
        WATCHDOG_CTRL_RELOADED, WATCHDOG_DEFAULT_PERIOD,
    };

    let mut memory = memory::Memory::new();
    memory.write16(IO_BASE + IO_OFF_WATCHDOG as u32, 1).unwrap();
    memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();
    memory.tick_watchdog(); // 1→0 → timeout reset path
    assert_eq!(memory.watchdog_timeout_resets, 1);
    assert_eq!(
        memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(),
        WATCHDOG_DEFAULT_PERIOD
    );
    let ctrl = memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_ne!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert_ne!(ctrl & WATCHDOG_CTRL_RELOADED, 0);
    assert!(memory.take_halt_request());

    // Clear sticky status bits; enable stays so next period can run.
    memory
        .write16(
            IO_BASE + IO_OFF_WATCHDOG_CTRL as u32,
            WATCHDOG_CTRL_ENABLE | WATCHDOG_CTRL_FIRED | WATCHDOG_CTRL_RELOADED,
        )
        .unwrap();
    assert_eq!(
        memory
            .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
            .unwrap(),
        WATCHDOG_CTRL_ENABLE
    );

    // More IO bits: P2 buttons active-low, coin sticky + W1C, DIP nibble.
    let input = ArcadeFrameInput {
        player2: ArcadePad {
            button1: true,
            button4: true,
            coin: true,
            ..ArcadePad::default()
        },
        ..ArcadeFrameInput::default()
    };
    memory.set_input_ports(input);
    let p2 = memory.read16(IO_BASE + IO_OFF_P2 as u32).unwrap();
    assert_eq!(p2 & (1 << 6), 0);
    assert_eq!(p2 & (1 << 9), 0);
    assert_ne!(p2 & (1 << 0), 0); // up released
    assert_eq!(memory.read8(IO_BASE + IO_OFF_COIN as u32 + 1).unwrap(), 1);
    memory
        .write16(IO_BASE + IO_OFF_COIN as u32, 0x0100)
        .unwrap();
    assert_eq!(memory.read8(IO_BASE + IO_OFF_COIN as u32 + 1).unwrap(), 0);

    memory.write16(IO_BASE + IO_OFF_DIP as u32, 0xF0F0).unwrap();
    assert_eq!(memory.read16(IO_BASE + IO_OFF_DIP as u32).unwrap(), 0xF0F0);
    let _ = memory.read16(IO_BASE + IO_OFF_P1 as u32).unwrap();
}

#[test]
fn movep_can_touch_io_watchdog_bytes() {
    use memory::{IO_BASE, IO_OFF_WATCHDOG};
    let mut memory = memory::Memory::new();
    // MOVEP.W D0,(0,A0) — peripheral-style byte lanes at base,+2
    memory.write16(0x200, 0x0188).unwrap();
    memory.write16(0x202, 0x0000).unwrap();
    memory.write16(0x204, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x200);
    cpu.a[0] = IO_BASE + IO_OFF_WATCHDOG as u32;
    cpu.d[0] = 0x0000_ABCD;
    cpu.step(&mut memory).unwrap();
    assert_eq!(
        memory.read8(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(),
        0xAB
    );
    assert_eq!(
        memory.read8(IO_BASE + IO_OFF_WATCHDOG as u32 + 2).unwrap(),
        0xCD
    );
}

#[test]
fn ori_andi_w_absolute_long_touch_io_ports() {
    use memory::{IO_BASE, IO_OFF_DIP, IO_OFF_WATCHDOG_CTRL, WATCHDOG_CTRL_ENABLE};
    let mut memory = memory::Memory::new();
    // ORI.W #ENABLE, (WATCHDOG_CTRL).L  — opcode 0x0079
    memory.write16(0x200, 0x0079).unwrap();
    memory.write16(0x202, WATCHDOG_CTRL_ENABLE).unwrap();
    memory
        .write32(0x204, IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    memory.write16(0x208, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x200);
    cpu.step(&mut memory).unwrap();
    assert_eq!(
        memory
            .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
            .unwrap()
            & WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_ENABLE
    );

    // ANDI.W #0xFFFE, (DIP).L — clear bit0
    memory.write16(0x300, 0x0279).unwrap();
    memory.write16(0x302, 0xFFFE).unwrap();
    memory.write32(0x304, IO_BASE + IO_OFF_DIP as u32).unwrap();
    memory.write16(0x308, 0x60FE).unwrap();
    let mut cpu2 = Cpu68000Lite::new(0x300);
    cpu2.step(&mut memory).unwrap();
    assert_eq!(memory.read16(IO_BASE + IO_OFF_DIP as u32).unwrap(), 0xFFFE);
}

#[test]
fn watchdog_kick_via_move_w_imm_an_prevents_fire() {
    use memory::{
        IO_BASE, IO_OFF_WATCHDOG, IO_OFF_WATCHDOG_CTRL, WATCHDOG_CTRL_ENABLE,
        WATCHDOG_CTRL_FIRED,
    };
    let mut memory = memory::Memory::new();
    memory.write16(IO_BASE + IO_OFF_WATCHDOG as u32, 2).unwrap();
    memory
        .write16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32, WATCHDOG_CTRL_ENABLE)
        .unwrap();
    memory.tick_watchdog(); // → 1
    assert_eq!(memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(), 1);

    // MOVE.W #8, (A0) — kick/reload before the final tick.
    memory.write16(0x200, 0x30BC).unwrap();
    memory.write16(0x202, 8).unwrap();
    memory.write16(0x204, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x200);
    cpu.a[0] = IO_BASE + IO_OFF_WATCHDOG as u32;
    cpu.step(&mut memory).unwrap();
    assert_eq!(memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(), 8);

    memory.tick_watchdog(); // → 7, must not fire
    let ctrl = memory
        .read16(IO_BASE + IO_OFF_WATCHDOG_CTRL as u32)
        .unwrap();
    assert_eq!(ctrl & WATCHDOG_CTRL_FIRED, 0);
    assert!(!memory.take_halt_request());
    assert_eq!(memory.read16(IO_BASE + IO_OFF_WATCHDOG as u32).unwrap(), 7);
}

#[test]
fn dip_switch_port_and_bset_bclr_btst() {
    use memory::{IO_BASE, IO_OFF_DIP};
    let mut memory = memory::Memory::new();
    assert_eq!(memory.read16(IO_BASE + IO_OFF_DIP as u32).unwrap(), 0xFFFF);
    memory.write16(IO_BASE + IO_OFF_DIP as u32, 0xFFFE).unwrap();
    assert_eq!(memory.read16(IO_BASE + IO_OFF_DIP as u32).unwrap(), 0xFFFE);

    // BTST D1,D0 ; BCLR D1,D0 ; BSET D1,D0  (bit index in D1)
    memory.write16(0x200, 0x0300).unwrap(); // BTST D1, D0
    memory.write16(0x202, 0x0380).unwrap(); // BCLR D1, D0
    memory.write16(0x204, 0x03C0).unwrap(); // BSET D1, D0
    memory.write16(0x206, 0x60FE).unwrap();
    let mut cpu = Cpu68000Lite::new(0x200);
    cpu.d[0] = 0b0100;
    cpu.d[1] = 2;
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.sr & 0x0004, 0); // bit2 set → Z clear
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0);
    assert_eq!(cpu.sr & 0x0004, 0); // was set before clear
    cpu.step(&mut memory).unwrap();
    assert_eq!(cpu.d[0], 0b0100);
    assert_ne!(cpu.sr & 0x0004, 0); // was clear before set
}

#[test]
fn save_state_round_trip_is_transactional() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    let first = console.run_soak_frame(ArcadeFrameInput::default()).unwrap();
    let state = console.save_state().unwrap();
    assert_eq!(console.save_state().unwrap(), state);
    assert_eq!(&state[..8], b"LGARCST4");
    assert_eq!(&state[8..10], &1_u16.to_le_bytes());
    assert_eq!(&state[10..12], &1_u16.to_le_bytes());
    assert_eq!(&state[12..16], &4_u32.to_le_bytes());
    assert_eq!(
        u64::from_le_bytes(state[16..24].try_into().unwrap()),
        u64::try_from(state.len() - 56).unwrap()
    );
    let digest: [u8; 32] = Sha256::digest(&state[56..]).into();
    assert_eq!(&state[24..56], digest.as_slice());

    let second = console.run_soak_frame(ArcadeFrameInput::default()).unwrap();
    assert!(second.frame > first.frame);
    console.load_state(&state).unwrap();
    assert_eq!(console.frame(), first.frame);
    assert_eq!(console.cpu_cycles(), first.cpu_cycles);

    let baseline = (console.frame(), console.cpu.pc);
    let mut bad = state.clone();
    bad[0] ^= 0xff;
    assert!(console.load_state(&bad).unwrap_err().contains("magic"));
    assert_eq!(baseline, (console.frame(), console.cpu.pc));

    let mut wrong_version = state.clone();
    wrong_version[8..10].copy_from_slice(&2_u16.to_le_bytes());
    assert!(
        console
            .load_state(&wrong_version)
            .unwrap_err()
            .contains("envelope version")
    );

    let mut wrong_codec = state.clone();
    wrong_codec[10..12].copy_from_slice(&2_u16.to_le_bytes());
    assert!(
        console
            .load_state(&wrong_codec)
            .unwrap_err()
            .contains("artifact codec")
    );

    let mut wrong_schema = state.clone();
    wrong_schema[12..16].copy_from_slice(&5_u32.to_le_bytes());
    assert!(
        console
            .load_state(&wrong_schema)
            .unwrap_err()
            .contains("schema version")
    );

    let mut oversized = state[..56].to_vec();
    oversized[16..24].copy_from_slice(&(64_u64 * 1024 * 1024 + 1).to_le_bytes());
    assert!(
        console
            .load_state(&oversized)
            .unwrap_err()
            .contains("exceeds limit")
    );

    let mut corrupt = state.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(
        console
            .load_state(&corrupt)
            .unwrap_err()
            .contains("integrity")
    );

    let mut trailing = state.clone();
    trailing.push(0);
    assert!(
        console
            .load_state(&trailing)
            .unwrap_err()
            .contains("length mismatch")
    );
    assert!(
        console
            .load_state(&state[..55])
            .unwrap_err()
            .contains("truncated")
    );
    assert_eq!(baseline, (console.frame(), console.cpu.pc));
}

#[test]
fn terminal_console_fault_snapshot_round_trips_without_relaxing_live_pc_validation() {
    let rom = build_synthetic_arcade_rom();
    let mut console = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    console.cpu.pc = 0x101;

    assert!(
        console
            .run_soak_frame(ArcadeFrameInput::default())
            .unwrap_err()
            .contains("arcade 68000 fault")
    );
    let state = console.save_state().unwrap();

    let mut restored = ArcadeConsole::from_rom_bytes(&rom).unwrap();
    restored.load_state(&state).unwrap();
    assert_eq!(restored.cpu.pc, 0x101);
    assert!(
        restored
            .run_soak_frame(ArcadeFrameInput::default())
            .unwrap_err()
            .contains("arcade 68000 fault")
    );
}
