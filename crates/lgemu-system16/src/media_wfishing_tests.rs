//! Wanpaku Fishing (MAME `wfishing`, `system16b_5797`, `init_generic_5797`):
//! generic 16B I/O, so the set is a plain table entry. MAME itself marks it
//! `MACHINE_NOT_WORKING` ("needs correct controls").

use super::super::{System16CustomIo, System16ProductMedia, System16SoundBanking};
use std::io::Cursor;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// File filled with `tag` in its first half and `tag + 1` in its second.
fn file(tag: u8, bytes: usize) -> Vec<u8> {
    let mut data = vec![tag; bytes];
    data[bytes / 2..].fill(tag.wrapping_add(1));
    data
}

fn archive() -> Vec<u8> {
    let entries: Vec<(&str, Vec<u8>)> = vec![
        ("epr-19516.a2", file(0x10, 0x4_0000)),
        ("epr-19515.a1", file(0x20, 0x4_0000)),
        ("epr-19528.b11", file(0x30, 0x2_0000)),
        ("epr-19529.b12", file(0x32, 0x2_0000)),
        ("epr-19530.b13", file(0x34, 0x2_0000)),
        ("epr-19520.b1", file(0x40, 0x4_0000)),
        ("epr-19523.b4", file(0x42, 0x4_0000)),
        ("epr-19521.b2", file(0x44, 0x4_0000)),
        ("epr-19524.b5", file(0x46, 0x4_0000)),
        ("epr-19522.b3", file(0x48, 0x4_0000)),
        ("epr-19525.b6", file(0x4a, 0x4_0000)),
        ("epr-19526.b7", file(0x4c, 0x4_0000)),
        ("epr-19527.b8", file(0x4e, 0x4_0000)),
        ("epr-19519.a13", file(0x50, 0x8000)),
        ("epr-19517.a11", file(0x52, 0x4_0000)),
        ("epr-19518.a12", file(0x54, 0x4_0000)),
    ];
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for (name, data) in &entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .expect("start");
            std::io::Write::write_all(&mut writer, data).expect("write");
        }
        writer.finish().expect("finish");
    }
    cursor.into_inner()
}

#[test]
fn wfishing_assembles_like_the_reference_rom_block() {
    let media =
        System16ProductMedia::assemble_from_zip_bytes("wfishing", &archive()).expect("wfishing");
    // maincpu: epr-19516 even (0x000000), epr-19515 odd (0x000001).
    assert_eq!(media.program_rom.len(), 0x8_0000);
    assert_eq!(&media.program_rom[..2], &[0x10, 0x20]);
    assert_eq!(&media.program_rom[0x7_fffe..], &[0x11, 0x21]);
    // tiles: ROMREGION_ERASE00 with 0x20000 files every 0x40000.
    assert_eq!(media.tile_rom.len(), 0xc_0000);
    assert_eq!(media.tile_rom[0], 0x30);
    assert_eq!(media.tile_rom[0x2_0000], 0x00);
    assert_eq!(media.tile_rom[0x4_0000], 0x32);
    assert_eq!(media.tile_rom[0x8_0000], 0x34);
    assert_eq!(media.tile_rom[0xb_ffff], 0x00);
    // sprites: ROM_LOAD16_BYTE + ROM_CONTINUE at +0x100000.
    assert_eq!(media.sprite_rom.len(), 0x20_0000);
    assert_eq!(&media.sprite_rom[..2], &[0x42, 0x40]);
    assert_eq!(&media.sprite_rom[0x10_0000..0x10_0002], &[0x43, 0x41]);
    assert_eq!(&media.sprite_rom[0xc_0000..0xc_0002], &[0x4e, 0x4c]);
    assert_eq!(&media.sprite_rom[0x1f_fffe..], &[0x4f, 0x4d]);
    // soundcpu.
    assert_eq!(media.sound_rom.len(), 0x9_0000);
    assert_eq!(media.sound_rom[0], 0x50);
    assert_eq!(media.sound_rom[0x1_0000], 0x52);
    assert_eq!(media.sound_rom[0x5_0000], 0x54);
    assert_eq!(media.sound_banking, System16SoundBanking::Board171_5797);
    assert_eq!(
        (media.dip_switches.dsw1, media.dip_switches.dsw2),
        (0xff, 0xff)
    );
    assert_eq!(media.extras.custom_io, System16CustomIo::Standard);
    assert!(media.fd1094_key.is_empty() && media.extras.i8751_program.is_empty());
}

#[test]
fn wfishing_reports_a_missing_member() {
    let empty = {
        let mut cursor = Cursor::new(Vec::new());
        ZipWriter::new(&mut cursor).finish().expect("finish");
        cursor.into_inner()
    };
    assert!(System16ProductMedia::assemble_from_zip_bytes("wfishing", &empty).is_err());
}
