//! System 18 media and board separation.
//! MAME segas18.cpp:3424 `shdancer` is the unencrypted System 18 set
//! (system18 machine: 68000 @10MHz :1366, Z80 @8MHz :1370, 315-5195 :1376,
//! 315-5296 I/O :1380, 315-5313 VDP :1392, 2x YM3438 + RF5C68 :1421-1428).

use lgemu_system16::System16ProductMedia;
use std::path::PathBuf;

#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn shdancer_assembles_as_system18_board() {
    let dir = std::env::var("LANGAME_S16_ROMS")
        .unwrap_or_else(|_| "test_roms".to_owned());
    let path = PathBuf::from(dir).join("shdancer.zip");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let media = System16ProductMedia::assemble_from_zip_bytes("shdancer", &bytes)
        .expect("shdancer (segas18.cpp:3424) must assemble");
    assert_eq!(format!("{:?}", media.family()), "System18");
}
#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn shdancer_is_refused_by_the_system16_execution_probe() {
    let dir = std::env::var("LANGAME_S16_ROMS")
        .unwrap_or_else(|_| "test_roms".to_owned());
    let path = PathBuf::from(dir).join("shdancer.zip");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let media = System16ProductMedia::assemble_from_zip_bytes("shdancer", &bytes).unwrap();
    // MAME region sizes: maincpu 0x80000, tiles 0xc0000, sprites 0x200000,
    // soundcpu 0x200000 ROMREGION_ERASEFF (gap 0x20000..0x80000 reads 0xff).
    assert_eq!(media.program_rom().len(), 0x8_0000);
    assert_eq!(media.tile_rom().len(), 0xc_0000);
    assert_eq!(media.sprite_rom().len(), 0x20_0000);
    assert_eq!(media.sound_rom().len(), 0x20_0000);
    assert!(
        media.sound_rom()[0x2_0000..0x8_0000]
            .iter()
            .all(|&b| b == 0xff)
    );
    assert_eq!(media.dip_switches.dsw2, 0xfd);
    match lgemu_system16::System16ExecutionProbe::try_new(media) {
        Err(lgemu_system16::System16Error::RuntimeNotImplemented { layout_id, board }) => {
            assert_eq!((layout_id.as_str(), board), ("shdancer", "Sega System 18"));
        }
        Err(other) => panic!("unexpected error: {other}"),
        Ok(_) => panic!("System 18 must not run on the System 16 model"),
    }
}
