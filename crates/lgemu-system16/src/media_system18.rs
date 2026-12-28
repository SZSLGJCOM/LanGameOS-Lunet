//! Sega System 18 media for [`crate::System18Machine`]. Each revision
//! selects its own program and sound files while sharing graphics and PCM.

use super::games::{ByteRom, Parent, WordPair, load_bytes, load_word_pairs, pair, rom};
use super::{
    RomMember, SEGA_COINAGE_DEFAULT, System16BoardExtras, System16BoardFamily, System16DipSwitches,
    System16ProductMedia, System16SoundBanking, read_member,
};
use crate::error::System16Error;
use crate::fd1094::FD1094_KEY_BYTES;
use crate::system18_map::System18RomBoard;
use std::io::Cursor;
use zip::ZipArchive;

pub(crate) struct System18Spec {
    layout: &'static str,
    pub(super) parent: Option<&'static str>,
    pub(crate) board: System18RomBoard,
    pub(crate) first_coin_on_d7: bool,
    key: Option<&'static str>,
    program_region: usize,
    program: &'static [WordPair],
    tile_region: usize,
    tiles: &'static [ByteRom],
    sprite_region: usize,
    sprite_fill: u8,
    sprites: &'static [WordPair],
    /// MAME `ROM_REGION( .., "soundcpu", ROMREGION_ERASEFF )`.
    sound_region: usize,
    sound: &'static [ByteRom],
    dsw2: u8,
}

/// MAME `segas18.cpp` `ROM_START( shdancer )` (World, unencrypted 68000).
/// `INPUT_PORTS_START( shdancer )` DSW defaults: 0x01|0x00|0x0c|0x30|0xc0.
const SHDANCER: System18Spec = System18Spec {
    layout: "shdancer",
    parent: None,
    board: System18RomBoard::Board171Shadow,
    first_coin_on_d7: false,
    key: None,
    program_region: 0x8_0000,
    program: &[pair("epr-12774b.a6", "epr-12773b.a5", 0x0_0000, 0x4_0000)],
    tile_region: 0xc_0000,
    tiles: &[
        rom("mpr-12712.b1", 0x0_0000, 0x4_0000),
        rom("mpr-12713.b2", 0x4_0000, 0x4_0000),
        rom("mpr-12714.b3", 0x8_0000, 0x4_0000),
    ],
    sprite_region: 0x20_0000,
    sprite_fill: 0,
    sprites: &[
        pair("mpr-12726.a11", "mpr-12719.b11", 0x00_0000, 0x4_0000),
        pair("mpr-12725.a10", "mpr-12718.b10", 0x08_0000, 0x4_0000),
        pair("mpr-12724.a9", "mpr-12717.b9", 0x10_0000, 0x4_0000),
        pair("epr-12723.a8", "epr-12716.b8", 0x18_0000, 0x4_0000),
    ],
    sound_region: 0x20_0000,
    sound: &[
        rom("epr-12987.a4", 0x0_0000, 0x2_0000),
        rom("mpr-12715.b4", 0x8_0000, 0x4_0000),
    ],
    dsw2: 0xfd,
};

pub(super) fn spec(layout_id: &str) -> Option<&'static System18Spec> {
    if layout_id == SHDANCER.layout {
        return Some(&SHDANCER);
    }
    None
}

impl System16ProductMedia {
    pub(crate) fn system18_spec(&self) -> Option<&'static System18Spec> {
        let set = spec(&self.layout_id)?;
        (self.family == System16BoardFamily::System18
            && self.program_rom.len() == set.program_region
            && self.tile_rom.len() == set.tile_region
            && self.sprite_rom.len() == set.sprite_region
            && self.sound_rom.len() == set.sound_region
            && self.fd1094_key.len() == set.key.map_or(0, |_| FD1094_KEY_BYTES))
        .then_some(set)
    }
}

/// `ROMREGION_ERASEFF`: unmapped sound-region bytes read 0xff.
fn load_erase_ff<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    parent: &mut Parent<'_>,
    region: usize,
    roms: &[ByteRom],
) -> Result<Vec<u8>, System16Error> {
    let mut out = vec![0xff_u8; region];
    for item in roms {
        let bytes = read_member(
            archive,
            parent,
            RomMember {
                name: item.name,
                expected_bytes: item.bytes,
            },
        )?;
        out[item.offset..item.offset + item.bytes].copy_from_slice(&bytes);
    }
    Ok(out)
}

pub(super) fn assemble(
    set: &System18Spec,
    archive_bytes: &[u8],
    parent_bytes: Option<&[u8]>,
) -> Result<System16ProductMedia, System16Error> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    let mut parent = parent_bytes
        .map(|bytes| ZipArchive::new(Cursor::new(bytes)))
        .transpose()
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    Ok(System16ProductMedia {
        layout_id: set.layout.to_owned(),
        program_set: set.layout,
        family: System16BoardFamily::System18,
        program_rom: load_word_pairs(
            &mut archive,
            &mut parent,
            set.program_region,
            set.program,
            0,
        )?,
        tile_rom: load_bytes(&mut archive, &mut parent, set.tile_region, set.tiles)?,
        sprite_rom: load_word_pairs(
            &mut archive,
            &mut parent,
            set.sprite_region,
            set.sprites,
            set.sprite_fill,
        )?,
        sound_rom: load_erase_ff(&mut archive, &mut parent, set.sound_region, set.sound)?,
        sound_banking: System16SoundBanking::Fixed,
        n7751_program: Vec::new(),
        n7751_data: Vec::new(),
        dip_switches: System16DipSwitches {
            dsw1: SEGA_COINAGE_DEFAULT,
            dsw2: set.dsw2,
        },
        tilemap_16b_alt: false,
        fd1094_key: match set.key {
            Some(name) => read_member(
                &mut archive,
                &mut parent,
                RomMember {
                    name,
                    expected_bytes: FD1094_KEY_BYTES,
                },
            )?,
            None => Vec::new(),
        },
        extras: System16BoardExtras::default(),
    })
}
