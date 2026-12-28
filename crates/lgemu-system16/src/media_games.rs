//! Table-driven media for System 16 sets that need no decryption, no MCU and
//! no game-specific I/O: each table is the MAME `ROM_START` block of the
//! named set (`segas16a.cpp` / `segas16b.cpp`), loaded the same way MAME
//! does (`ROM_LOAD16_BYTE`, `ROM_LOAD`, `ROM_CONTINUE`) into zero-filled
//! regions of the MAME size.

use super::{
    RomMember, SEGA_COINAGE_DEFAULT, System16BoardExtras, System16BoardFamily, System16CustomIo,
    System16DipSwitches, System16McuSim, System16ProductMedia, System16SoundBanking, read_member,
};
use crate::error::System16Error;
use crate::fd1089::{FD1089_KEY_BYTES, Fd1089Variant, decrypt_program};
use crate::fd1094::FD1094_KEY_BYTES;
use std::io::Cursor;
use zip::ZipArchive;

/// `ROM_LOAD16_BYTE` pair: even (high byte) ROM, odd ROM, region base,
/// and the `ROM_CONTINUE` base of each ROM's second half when present.
#[derive(Clone, Copy)]
pub(super) struct WordPair {
    even: &'static str,
    odd: &'static str,
    base: usize,
    bytes: usize,
    continue_base: Option<usize>,
}

/// Plain `ROM_LOAD(name, offset, bytes)`.
#[derive(Clone, Copy)]
pub(super) struct ByteRom {
    pub(super) name: &'static str,
    pub(super) offset: usize,
    pub(super) bytes: usize,
}

pub(super) struct GameSpec {
    layout: &'static str,
    family: System16BoardFamily,
    program_region: usize,
    program: &'static [WordPair],
    tile_region: usize,
    tiles: &'static [ByteRom],
    sprite_region: usize,
    sprites: &'static [WordPair],
    sound_region: usize,
    sound: &'static [ByteRom],
    banking: System16SoundBanking,
    /// System 16A `upd7751` internal ROM and `upd7751data` region.
    n7751: Option<(ByteRom, usize, &'static [ByteRom])>,
    dsw2: u8,
    tilemap_16b_alt: bool,
    /// Program region fill (`ROMREGION_ERASEFF` sets use 0xff).
    program_fill: u8,
    /// FD1094 `maincpu:key` ROM (MAME `ROM_REGION( 0x2000, "maincpu:key", 0 )`).
    fd1094_key: Option<&'static str>,
    /// FD1089 variant and `maincpu:key` ROM.
    fd1089: Option<(Fd1089Variant, &'static str)>,
    custom_io: System16CustomIo,
    /// i8751 `mcu` ROM (0x1000 bytes).
    i8751: Option<&'static str>,
    /// MAME `m_i8751_vblank_hook` simulation (undumped MCU).
    mcu_sim: System16McuSim,
    system16c: bool,
}

pub(super) const fn pair(
    even: &'static str,
    odd: &'static str,
    base: usize,
    bytes: usize,
) -> WordPair {
    WordPair {
        even,
        odd,
        base,
        bytes,
        continue_base: None,
    }
}

const fn pair_continue(
    even: &'static str,
    odd: &'static str,
    base: usize,
    bytes: usize,
    continue_base: usize,
) -> WordPair {
    WordPair {
        even,
        odd,
        base,
        bytes,
        continue_base: Some(continue_base),
    }
}

pub(super) const fn rom(name: &'static str, offset: usize, bytes: usize) -> ByteRom {
    ByteRom {
        name,
        offset,
        bytes,
    }
}

const N7751_INTERNAL: ByteRom = rom("7751.bin", 0, 0x400);

/// MAME `fantzone` (Rev A, unprotected), `system16a_no7751`.
/// `INPUT_PORTS_START( fantzone )`: DSW2 default 0xfc.
const FANTZONE: GameSpec = GameSpec {
    layout: "fantzone",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-7385a.43", "epr-7382a.26", 0x0_0000, 0x8000),
        pair("epr-7386a.42", "epr-7383a.25", 0x1_0000, 0x8000),
        pair("epr-7387.41", "epr-7384.24", 0x2_0000, 0x8000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-7388.95", 0x0_0000, 0x8000),
        rom("epr-7389.94", 0x0_8000, 0x8000),
        rom("epr-7390.93", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x3_0000,
    sprites: &[
        pair("epr-7396.11", "epr-7392.10", 0x0_0000, 0x8000),
        pair("epr-7397.18", "epr-7393.17", 0x1_0000, 0x8000),
        pair("epr-7398.24", "epr-7394.23", 0x2_0000, 0x8000),
    ],
    sound_region: 0x1_0000,
    sound: &[rom("epr-7535a.12", 0, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: None,
    dsw2: 0xfc,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `alexkidd` (set 2, unprotected), `system16a` with the N7751.
/// `INPUT_PORTS_START( alexkidd )`: DSW2 default 0xfc.
const ALEXKIDD: GameSpec = GameSpec {
    layout: "alexkidd",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-10447.43", "epr-10445.26", 0x0_0000, 0x1_0000),
        pair("epr-10448.42", "epr-10446.25", 0x2_0000, 0x1_0000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-10431.95", 0x0_0000, 0x8000),
        rom("epr-10432.94", 0x0_8000, 0x8000),
        rom("epr-10433.93", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x4_0000,
    sprites: &[
        pair("epr-10441.11", "epr-10437.10", 0x0_0000, 0x8000),
        pair("epr-10442.18", "epr-10438.17", 0x1_0000, 0x8000),
        pair("epr-10443.24", "epr-10439.23", 0x2_0000, 0x8000),
        pair("epr-10444.30", "epr-10440.29", 0x3_0000, 0x8000),
    ],
    sound_region: 0x1_0000,
    sound: &[rom("epr-10434.12", 0, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: Some((
        N7751_INTERNAL,
        0x1_0000,
        &[
            rom("epr-10435.1", 0x0000, 0x8000),
            rom("epr-10436.2", 0x8000, 0x8000),
        ],
    )),
    dsw2: 0xfc,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `aliensyn` (set 4, unprotected), `system16b`, `init_generic_5358_small`.
/// `INPUT_PORTS_START( aliensyn )`: DSW2 default 0xfd.
const ALIENSYN: GameSpec = GameSpec {
    layout: "aliensyn",
    family: System16BoardFamily::System16B,
    program_region: 0x3_0000,
    program: &[
        pair("epr-11083.a4", "epr-11080.a1", 0x0_0000, 0x8000),
        pair("epr-11084.a5", "epr-11081.a2", 0x1_0000, 0x8000),
        pair("epr-11085.a6", "epr-11082.a3", 0x2_0000, 0x8000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-10702.b9", 0x0_0000, 0x1_0000),
        rom("epr-10703.b10", 0x1_0000, 0x1_0000),
        rom("epr-10704.b11", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("epr-10713.b5", "epr-10709.b1", 0x0_0000, 0x1_0000),
        pair("epr-10714.b6", "epr-10710.b2", 0x2_0000, 0x1_0000),
        pair("epr-10715.b7", "epr-10711.b3", 0x4_0000, 0x1_0000),
        pair("epr-10716.b8", "epr-10712.b4", 0x6_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-10723.a7", 0x0_0000, 0x8000),
        rom("epr-10724.a8", 0x1_0000, 0x8000),
        rom("epr-10725.a9", 0x2_0000, 0x8000),
        rom("epr-10726.a10", 0x3_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358Small,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `aurail` (set 3, US, unprotected), `system16b`, `init_generic_5704`.
/// `INPUT_PORTS_START( aurail )`: DSW2 default 0xfd.
const AURAIL: GameSpec = GameSpec {
    layout: "aurail",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[
        pair("epr-13577.a7", "epr-13576.a5", 0x0_0000, 0x2_0000),
        pair("epr-13447.a8", "epr-13445.a6", 0x4_0000, 0x2_0000),
    ],
    tile_region: 0xc_0000,
    tiles: &[
        rom("mpr-13450.a14", 0x0_0000, 0x2_0000),
        rom("mpr-13465.b14", 0x2_0000, 0x2_0000),
        rom("mpr-13451.a15", 0x4_0000, 0x2_0000),
        rom("mpr-13466.b15", 0x6_0000, 0x2_0000),
        rom("mpr-13452.a16", 0x8_0000, 0x2_0000),
        rom("mpr-13467.b16", 0xa_0000, 0x2_0000),
    ],
    sprite_region: 0x20_0000,
    sprites: &[
        pair("mpr-13457.b5", "mpr-13453.b1", 0x00_0000, 0x2_0000),
        pair("mpr-13458.b6", "mpr-13454.b2", 0x04_0000, 0x2_0000),
        pair("mpr-13459.b7", "mpr-13455.b3", 0x08_0000, 0x2_0000),
        pair("mpr-13460.b8", "mpr-13456.b4", 0x0c_0000, 0x2_0000),
        pair("mpr-13461.b10", "mpr-13440.a1", 0x10_0000, 0x2_0000),
        pair("mpr-13462.b11", "mpr-13441.a2", 0x14_0000, 0x2_0000),
        pair("mpr-13463.b12", "mpr-13442.a3", 0x18_0000, 0x2_0000),
        pair("mpr-13464.b13", "mpr-13443.a4", 0x1c_0000, 0x2_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-13448.a10", 0x0_0000, 0x8000),
        rom("mpr-13449.a11", 0x1_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `riotcity` (Japan), `system16b`, `init_generic_5704`. MAME marks the
/// program ROMs BAD_DUMP (mametesters 8782).
/// `INPUT_PORTS_START( riotcity )`: DSW2 default 0xf9.
const RIOTCITY: GameSpec = GameSpec {
    layout: "riotcity",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[
        pair("epr-14612.a7", "epr-14610.a5", 0x0_0000, 0x2_0000),
        pair("epr-14613.a8", "epr-14611.a6", 0x4_0000, 0x2_0000),
    ],
    tile_region: 0xc_0000,
    tiles: &[
        rom("epr-14616.a14", 0x0_0000, 0x2_0000),
        rom("epr-14625.b14", 0x2_0000, 0x2_0000),
        rom("epr-14617.a15", 0x4_0000, 0x2_0000),
        rom("epr-14626.b15", 0x6_0000, 0x2_0000),
        rom("epr-14618.a16", 0x8_0000, 0x2_0000),
        rom("epr-14627.b16", 0xa_0000, 0x2_0000),
    ],
    sprite_region: 0x1c_0000,
    sprites: &[
        pair_continue(
            "epr-14622.b5",
            "epr-14619.b1",
            0x00_0000,
            0x2_0000,
            0x10_0000,
        ),
        pair_continue(
            "epr-14623.b6",
            "epr-14620.b2",
            0x04_0000,
            0x2_0000,
            0x14_0000,
        ),
        pair_continue(
            "epr-14624.b7",
            "epr-14621.b3",
            0x08_0000,
            0x2_0000,
            0x18_0000,
        ),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-14614.a10", 0x0_0000, 0x1_0000),
        rom("epr-14615.a11", 0x1_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xf9,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `timescan` (set 2, System 16B), `system16b`,
/// `init_timescan_5358_small` (171-5358 small board, `TILEMAP_16B_ALT`).
/// `INPUT_PORTS_START( timescan )`: DSW2 default 0xff.
const TIMESCAN: GameSpec = GameSpec {
    layout: "timescan",
    family: System16BoardFamily::System16B,
    program_region: 0x3_0000,
    program: &[
        pair("epr-10853.a4", "epr-10850.a1", 0x0_0000, 0x8000),
        pair("epr-10854.a5", "epr-10851.a2", 0x1_0000, 0x8000),
        pair("epr-10855.a6", "epr-10852.a3", 0x2_0000, 0x8000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-10543.b9", 0x0_0000, 0x8000),
        rom("epr-10544.b10", 0x0_8000, 0x8000),
        rom("epr-10545.b11", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("epr-10552.b5", "epr-10548.b1", 0x0_0000, 0x8000),
        pair("epr-10553.b6", "epr-10549.b2", 0x2_0000, 0x8000),
        pair("epr-10554.b7", "epr-10550.b3", 0x4_0000, 0x8000),
        pair("epr-10555.b8", "epr-10551.b4", 0x6_0000, 0x8000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-10562.a7", 0x0_0000, 0x8000),
        rom("epr-10563.a8", 0x1_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358Small,
    n7751: None,
    dsw2: 0xff,
    tilemap_16b_alt: true,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `toryumon`, `system16b_5797`, `init_generic_5797`.
/// `INPUT_PORTS_START( toryumon )`: DSW2 default 0xfe.
const TORYUMON: GameSpec = GameSpec {
    layout: "toryumon",
    family: System16BoardFamily::System16B,
    program_region: 0x4_0000,
    program: &[pair("epr-17689.a2", "epr-17688.a1", 0x0_0000, 0x2_0000)],
    tile_region: 0xc_0000,
    tiles: &[
        rom("epr-17700.b11", 0x0_0000, 0x4_0000),
        rom("epr-17701.b12", 0x4_0000, 0x4_0000),
        rom("epr-17702.b13", 0x8_0000, 0x4_0000),
    ],
    sprite_region: 0x10_0000,
    sprites: &[
        pair("epr-17695.b4", "epr-17692.b1", 0x0_0000, 0x2_0000),
        pair("epr-17696.b5", "epr-17693.b2", 0x4_0000, 0x2_0000),
        pair("epr-17697.b6", "epr-17694.b3", 0x8_0000, 0x2_0000),
        pair("epr-17699.b8", "epr-17698.b7", 0xc_0000, 0x2_0000),
    ],
    sound_region: 0x9_0000,
    sound: &[
        rom("epr-17691.a13", 0x0_0000, 0x8000),
        rom("epr-17690.a11", 0x1_0000, 0x4_0000),
    ],
    banking: System16SoundBanking::Board171_5797,
    n7751: None,
    dsw2: 0xfe,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `tetris` (`segas16a.cpp`, `system16a_fd1094_no7751`).
const TETRIS: GameSpec = GameSpec {
    layout: "tetris",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[pair("epr-12201.rom", "epr-12200.rom", 0x0_0000, 0x8000)],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-12202.rom", 0x0_0000, 0x1_0000),
        rom("epr-12203.rom", 0x1_0000, 0x1_0000),
        rom("epr-12204.rom", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x1_0000,
    sprites: &[pair("epr-12170.b5", "epr-12169.b1", 0x0_0000, 0x8000)],
    sound_region: 0x4_0000,
    sound: &[rom("epr-12205.rom", 0x0_0000, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0xff,
    fd1094_key: Some("317-0093.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `eswat` (`system16b_fd1094_5797`, `init_generic_5797`), key
/// `317-0130.key`; `INPUT_PORTS_START( eswat )` DSW2 default 0xfd.
const ESWAT: GameSpec = GameSpec {
    layout: "eswat",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[pair("epr-12659.a2", "epr-12658.a1", 0x0_0000, 0x4_0000)],
    tile_region: 0xc_0000,
    tiles: &[
        rom("mpr-12624.b11", 0x0_0000, 0x4_0000),
        rom("mpr-12625.b12", 0x4_0000, 0x4_0000),
        rom("mpr-12626.b13", 0x8_0000, 0x4_0000),
    ],
    sprite_region: 0x1c_0000,
    sprites: &[
        pair_continue(
            "mpr-12621.b4",
            "mpr-12618.b1",
            0x00_0000,
            0x2_0000,
            0x10_0000,
        ),
        pair_continue(
            "mpr-12622.b5",
            "mpr-12619.b2",
            0x04_0000,
            0x2_0000,
            0x14_0000,
        ),
        pair_continue(
            "mpr-12623.b6",
            "mpr-12620.b3",
            0x08_0000,
            0x2_0000,
            0x18_0000,
        ),
    ],
    sound_region: 0x9_0000,
    sound: &[
        rom("epr-12617.a13", 0x0_0000, 0x8000),
        rom("mpr-12616.a11", 0x1_0000, 0x4_0000),
    ],
    banking: System16SoundBanking::Board171_5797,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0130.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `ddux` (`system16b_fd1094`, `init_generic_5521`), key
/// `317-0096.key`; DSW2 default 0xfe.
const DDUX: GameSpec = GameSpec {
    layout: "ddux",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[
        pair("epr-11191.a7", "epr-11190.a5", 0x0_0000, 0x2_0000),
        pair("epr-11915.a8", "epr-11913.a6", 0x4_0000, 0x2_0000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("mpr-11917.a14", 0x0_0000, 0x1_0000),
        rom("mpr-11918.a15", 0x1_0000, 0x1_0000),
        rom("mpr-11919.a16", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x10_0000,
    sprites: &[
        pair("mpr-11922.b5", "mpr-11920.b1", 0x0_0000, 0x2_0000),
        pair("mpr-11923.b6", "mpr-11921.b2", 0x4_0000, 0x2_0000),
    ],
    sound_region: 0x1_0000,
    sound: &[rom("epr-11916.a10", 0x0_0000, 0x8000)],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xfe,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0096.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `bayroute` (`system16b_fd1094`, `init_generic_5704`), key
/// `317-0116.key`; DSW2 default 0xbd (difficulty 0x80).
const BAYROUTE: GameSpec = GameSpec {
    layout: "bayroute",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[
        pair("epr-12517.a7", "epr-12516.a5", 0x0_0000, 0x2_0000),
        pair("epr-12458.a8", "epr-12456.a6", 0x4_0000, 0x2_0000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("opr-12462.a14", 0x0_0000, 0x1_0000),
        rom("opr-12463.a15", 0x1_0000, 0x1_0000),
        rom("opr-12464.a16", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("mpr-12467.b5", "mpr-12465.b1", 0x0_0000, 0x2_0000),
        pair("mpr-12468.b6", "mpr-12466.b2", 0x4_0000, 0x2_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-12459.a10", 0x0_0000, 0x8000),
        rom("mpr-12460.a11", 0x1_0000, 0x2_0000),
        rom("mpr-12461.a12", 0x3_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xbd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0116.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `cotton` (`system16b_fd1094`, `init_generic_5704`), key
/// `317-0181a.key`; DSW2 default 0xfe.
const COTTON: GameSpec = GameSpec {
    layout: "cotton",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[
        pair("epr-13921a.a7", "epr-13919a.a5", 0x0_0000, 0x2_0000),
        pair("epr-13922a.a8", "epr-13920a.a6", 0x4_0000, 0x2_0000),
    ],
    tile_region: 0xc_0000,
    tiles: &[
        rom("opr-13862.a14", 0x0_0000, 0x2_0000),
        rom("opr-13877.b14", 0x2_0000, 0x2_0000),
        rom("opr-13863.a15", 0x4_0000, 0x2_0000),
        rom("opr-13878.b15", 0x6_0000, 0x2_0000),
        rom("opr-13864.a16", 0x8_0000, 0x2_0000),
        rom("opr-13879.b16", 0xa_0000, 0x2_0000),
    ],
    sprite_region: 0x20_0000,
    sprites: &[
        pair("opr-13869.b5", "opr-13865.b1", 0x00_0000, 0x2_0000),
        pair("opr-13870.b6", "opr-13866.b2", 0x04_0000, 0x2_0000),
        pair("opr-13871.b7", "opr-13867.b3", 0x08_0000, 0x2_0000),
        pair("opr-13872.b8", "opr-13868.b4", 0x0c_0000, 0x2_0000),
        pair("opr-13873.b10", "opr-13852.a1", 0x10_0000, 0x2_0000),
        pair("opr-13874.b11", "opr-13853.a2", 0x14_0000, 0x2_0000),
        pair("opr-13894.b12", "opr-13891.a3", 0x18_0000, 0x2_0000),
        pair("opr-13876.b13", "opr-13855.a4", 0x1c_0000, 0x2_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-13892.a10", 0x0_0000, 0x8000),
        rom("opr-13893.a11", 0x1_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xfe,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0181a.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `ryukyu` (`system16b_fd1094`, `init_generic_5704`), key
/// `317-5023a.key`; DSW2 default 0xfa.
const RYUKYU: GameSpec = GameSpec {
    layout: "ryukyu",
    family: System16BoardFamily::System16B,
    program_region: 0x2_0000,
    program: &[pair("epr-13348a.a7", "epr-13347a.a5", 0x0_0000, 0x1_0000)],
    tile_region: 0x6_0000,
    tiles: &[
        rom("opr-13351.a14", 0x0_0000, 0x2_0000),
        rom("opr-13352.a15", 0x2_0000, 0x2_0000),
        rom("opr-13353.a16", 0x4_0000, 0x2_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("opr-13356.b5", "opr-13354.b1", 0x0_0000, 0x2_0000),
        pair("opr-13357.b6", "opr-13355.b2", 0x4_0000, 0x2_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-13349.a10", 0x0_0000, 0x8000),
        rom("opr-13350.a11", 0x1_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xfa,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-5023a.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `sdi` (`system16a_fd1089b_no7751`, `init_sdi`), key `317-0027.key`;
/// `INPUT_PORTS_START( sdi )` DSW2 default 0xfd.
const SDI: GameSpec = GameSpec {
    layout: "sdi",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-10970.43", "epr-10968.26", 0x0_0000, 0x8000),
        pair("epr-10971.42", "epr-10969.25", 0x1_0000, 0x8000),
        pair("epr-10755.41", "epr-10752.24", 0x2_0000, 0x8000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-10756.95", 0x0_0000, 0x1_0000),
        rom("epr-10757.94", 0x1_0000, 0x1_0000),
        rom("epr-10758.93", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x7_0000,
    sprites: &[
        pair_continue("epr-10763.11", "epr-10760.10", 0x0_0000, 0x8000, 0x4_0000),
        pair_continue("epr-10764.18", "epr-10761.17", 0x1_0000, 0x8000, 0x5_0000),
        pair_continue("epr-10765.24", "epr-10762.23", 0x2_0000, 0x8000, 0x6_0000),
    ],
    sound_region: 0x1_0000,
    sound: &[rom("epr-10759.12", 0x0_0000, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: Some((Fd1089Variant::B, "317-0027.key")),
    custom_io: System16CustomIo::Sdi,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `afighter` (`system16a_fd1089a_no7751`), key `317-0018.key`;
/// `INPUT_PORTS_START( afighter )` DSW2 default 0xfc.
const AFIGHTER: GameSpec = GameSpec {
    layout: "afighter",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-10353", "epr-10350", 0x0_0000, 0x8000),
        pair("epr-10352", "epr-10349", 0x1_0000, 0x8000),
        pair("epr-10351", "epr-10348", 0x2_0000, 0x8000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-10281.95", 0x0_0000, 0x1_0000),
        rom("epr-10282.94", 0x1_0000, 0x1_0000),
        rom("epr-10283.93", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x4_0000,
    sprites: &[
        pair("epr-10289", "epr-10285", 0x0_0000, 0x8000),
        pair("epr-10290", "epr-10286", 0x1_0000, 0x8000),
        pair("epr-10291", "epr-10287", 0x2_0000, 0x8000),
        pair("epr-10292", "epr-10288", 0x3_0000, 0x8000),
    ],
    sound_region: 0x1_0000,
    sound: &[rom("epr-10284.12", 0x0_0000, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: None,
    dsw2: 0xfc,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: Some((Fd1089Variant::A, "317-0018.key")),
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `fpoint` (`system16b_fd1094`, `init_generic_5358`), key
/// `317-0127a.key`; DSW2 default 0xfd.
const FPOINT: GameSpec = GameSpec {
    layout: "fpoint",
    family: System16BoardFamily::System16B,
    program_region: 0x2_0000,
    program: &[pair("epr-12599b.a4", "epr-12598b.a1", 0x0_0000, 0x1_0000)],
    tile_region: 0x3_0000,
    tiles: &[
        rom("opr-12593.a14", 0x0_0000, 0x1_0000),
        rom("opr-12594.a15", 0x1_0000, 0x1_0000),
        rom("opr-12595.a16", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x2_0000,
    sprites: &[pair("opr-12597.b5", "opr-12596.b1", 0x0_0000, 0x1_0000)],
    sound_region: 0x1_0000,
    sound: &[rom("epr-12592.a10", 0x0_0000, 0x8000)],
    banking: System16SoundBanking::Board171_5358,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0127a.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `passsht` (`system16b_fd1094`, `init_generic_5358`), key
/// `317-0080.key`; DSW2 default 0xfe.
const PASSSHT: GameSpec = GameSpec {
    layout: "passsht",
    family: System16BoardFamily::System16B,
    program_region: 0x2_0000,
    program: &[pair("epr-11871.a4", "epr-11870.a1", 0x0_0000, 0x1_0000)],
    tile_region: 0x3_0000,
    tiles: &[
        rom("opr-11854.b9", 0x0_0000, 0x1_0000),
        rom("opr-11855.b10", 0x1_0000, 0x1_0000),
        rom("opr-11856.b11", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x6_0000,
    sprites: &[
        pair("opr-11865.b5", "opr-11862.b1", 0x0_0000, 0x1_0000),
        pair("opr-11866.b6", "opr-11863.b2", 0x2_0000, 0x1_0000),
        pair("opr-11867.b7", "opr-11864.b3", 0x4_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-11857.a7", 0x0_0000, 0x8000),
        rom("epr-11858.a8", 0x1_0000, 0x8000),
        rom("epr-11859.a9", 0x2_0000, 0x8000),
        rom("epr-11860.a10", 0x3_0000, 0x8000),
        rom("epr-11861.a11", 0x4_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358,
    n7751: None,
    dsw2: 0xfe,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0080.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `exctleag` (`system16b_fd1094`, `init_exctleag_5358`), key
/// `317-0079.key`; DSW2 default 0xfe.
const EXCTLEAG: GameSpec = GameSpec {
    layout: "exctleag",
    family: System16BoardFamily::System16B,
    program_region: 0x6_0000,
    program: &[
        pair("epr-11939.a4", "epr-11936.a1", 0x0_0000, 0x1_0000),
        pair("epr-11940.a5", "epr-11937.a2", 0x2_0000, 0x1_0000),
        pair("epr-11941.a6", "epr-11938.a3", 0x4_0000, 0x1_0000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-11942.b09", 0x0_0000, 0x1_0000),
        rom("epr-11943.b10", 0x1_0000, 0x1_0000),
        rom("epr-11944.b11", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("epr-11954.b5", "epr-11950.b1", 0x0_0000, 0x1_0000),
        pair("epr-11955.b6", "epr-11951.b2", 0x2_0000, 0x1_0000),
        pair("epr-11956.b7", "epr-11952.b3", 0x4_0000, 0x1_0000),
        pair("epr-11957.b8", "epr-11953.b4", 0x6_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-11945.a7", 0x0_0000, 0x8000),
        rom("epr-11140.a8", 0x1_0000, 0x8000),
        rom("epr-11141.a9", 0x2_0000, 0x8000),
        rom("epr-11142.a10", 0x3_0000, 0x8000),
        rom("epr-11143.a11", 0x4_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358,
    n7751: None,
    dsw2: 0xfe,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0079.key"),
    fd1089: None,
    custom_io: System16CustomIo::ExcitingLeague,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `wb3` (set 6, `system16b_i8751`, `init_wb3_5704`): the 8751
/// 317-0098 is undumped, so MAME runs `wb3_i8751_sim` on VBLANK.
/// `INPUT_PORTS_START( wb3 )` DSW2 default 0xfd.
const WB3: GameSpec = GameSpec {
    layout: "wb3",
    family: System16BoardFamily::System16B,
    program_region: 0x4_0000,
    program: &[pair("epr-12259.a7", "epr-12258.a5", 0x0_0000, 0x2_0000)],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-12124.a14", 0x0_0000, 0x1_0000),
        rom("epr-12125.a15", 0x1_0000, 0x1_0000),
        rom("epr-12126.a16", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x10_0000,
    sprites: &[
        pair("epr-12094.b5", "epr-12090.b1", 0x0_0000, 0x1_0000),
        pair("epr-12095.b6", "epr-12091.b2", 0x4_0000, 0x1_0000),
        pair("epr-12096.b7", "epr-12092.b3", 0x8_0000, 0x1_0000),
        pair("epr-12097.b8", "epr-12093.b4", 0xc_0000, 0x1_0000),
    ],
    sound_region: 0x1_0000,
    sound: &[rom("epr-12127.a10", 0x0_0000, 0x8000)],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::Wb3,
    system16c: false,
};

/// MAME `tturf` (set 2, `system16b_i8751`, `init_tturf_5704`): the 8751
/// 317-0104 is undumped, so MAME runs `tturf_i8751_sim` on VBLANK.
/// `INPUT_PORTS_START( tturf )` DSW2 default 0x2c.
const TTURF: GameSpec = GameSpec {
    layout: "tturf",
    family: System16BoardFamily::System16B,
    program_region: 0x4_0000,
    program: &[pair("epr-12327.a7", "epr-12326.a5", 0x0_0000, 0x2_0000)],
    tile_region: 0x3_0000,
    tiles: &[
        rom("opr-12268.a14", 0x0_0000, 0x1_0000),
        rom("opr-12269.a15", 0x1_0000, 0x1_0000),
        rom("opr-12270.a16", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x10_0000,
    sprites: &[
        pair("opr-12283.b5", "opr-12279.b1", 0x0_0000, 0x1_0000),
        pair("opr-12282.b6", "opr-12278.b2", 0x4_0000, 0x1_0000),
        pair("opr-12281.b7", "opr-12277.b3", 0x8_0000, 0x1_0000),
        pair("opr-12280.b8", "opr-12276.b4", 0xc_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-12328.a10", 0x0_0000, 0x8000),
        rom("opr-12329.a11", 0x1_0000, 0x1_0000),
        rom("opr-12330.a12", 0x3_0000, 0x1_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0x2c,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::ToughTurf,
    system16c: false,
};

/// MAME `altbeast` (set 8, `system16b_i8751`, `init_generic_5521`), 8751
/// 317-0078. Layout `altbeast_i8751` keeps the existing `altbeast` layout
/// (the unprotected bootleg sets) unchanged. DSW2 default 0xfd.
const ALTBEAST_I8751: GameSpec = GameSpec {
    layout: "altbeast_i8751",
    family: System16BoardFamily::System16B,
    program_region: 0x4_0000,
    program: &[pair("epr-11907.a7", "epr-11906.a5", 0x0_0000, 0x2_0000)],
    tile_region: 0x6_0000,
    tiles: &[
        rom("opr-11674.a14", 0x0_0000, 0x2_0000),
        rom("opr-11675.a15", 0x2_0000, 0x2_0000),
        rom("opr-11676.a16", 0x4_0000, 0x2_0000),
    ],
    sprite_region: 0x10_0000,
    sprites: &[
        pair("epr-11681.b5", "epr-11677.b1", 0x0_0000, 0x2_0000),
        pair("epr-11682.b6", "epr-11678.b2", 0x4_0000, 0x2_0000),
        pair("epr-11683.b7", "epr-11679.b3", 0x8_0000, 0x2_0000),
        pair("epr-11684.b8", "epr-11680.b4", 0xc_0000, 0x2_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-11671.a10", 0x0_0000, 0x8000),
        rom("opr-11672.a11", 0x1_0000, 0x2_0000),
        rom("opr-11673.a12", 0x3_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: Some("317-0078.c2"),
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `goldnaxe` (set 6, `system16b_i8751_5797`, `init_generic_5797`),
/// 8751 317-123A. Layout `goldnaxe_i8751`. DSW2 default 0xfd.
const GOLDNAXE_I8751: GameSpec = GameSpec {
    layout: "goldnaxe_i8751",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[pair("epr-12545.ic2", "epr-12544.ic1", 0x0_0000, 0x4_0000)],
    tile_region: 0x6_0000,
    tiles: &[
        rom("epr-12385.ic19", 0x0_0000, 0x2_0000),
        rom("epr-12386.ic20", 0x2_0000, 0x2_0000),
        rom("epr-12387.ic21", 0x4_0000, 0x2_0000),
    ],
    sprite_region: 0x1c_0000,
    sprites: &[
        pair_continue(
            "mpr-12379.ic12",
            "mpr-12378.ic9",
            0x00_0000,
            0x2_0000,
            0x10_0000,
        ),
        pair_continue(
            "mpr-12381.ic13",
            "mpr-12380.ic10",
            0x04_0000,
            0x2_0000,
            0x14_0000,
        ),
        pair_continue(
            "mpr-12383.ic14",
            "mpr-12382.ic11",
            0x08_0000,
            0x2_0000,
            0x18_0000,
        ),
    ],
    sound_region: 0x9_0000,
    sound: &[
        rom("epr-12390.ic8", 0x0_0000, 0x8000),
        rom("mpr-12384.ic6", 0x1_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5797,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: Some("317-0123a.c2"),
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `quartet` (Rev A, `system16a_i8751`), 8751 315-5194.
/// `INPUT_PORTS_START( quartet )` DSW2 default 0xfe.
const QUARTET: GameSpec = GameSpec {
    layout: "quartet",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-7458a.9b", "epr-7455a.6b", 0x0_0000, 0x8000),
        pair("epr-7459a.10b", "epr-7456a.7b", 0x1_0000, 0x8000),
        pair("epr-7460.11b", "epr-7457.8b", 0x2_0000, 0x8000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-7461.9c", 0x0_0000, 0x8000),
        rom("epr-7462.10c", 0x0_8000, 0x8000),
        rom("epr-7463.11c", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x4_0000,
    sprites: &[
        pair("epr-7469.2b", "epr-7465.5c", 0x0_0000, 0x8000),
        pair("epr-7470.3b", "epr-7466.6c", 0x1_0000, 0x8000),
        pair("epr-7471.4b", "epr-7467.7c", 0x2_0000, 0x8000),
        pair("epr-7472.5b", "epr-7468.8c", 0x3_0000, 0x8000),
    ],
    sound_region: 0x1_0000,
    sound: &[rom("epr-7464.1b", 0, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: Some((
        N7751_INTERNAL,
        0x2_0000,
        &[
            rom("epr-7473.1c", 0x0_0000, 0x8000),
            rom("epr-7475.2c", 0x0_8000, 0x8000),
            rom("epr-7474.3c", 0x1_0000, 0x8000),
            rom("epr-7476.4c", 0x1_8000, 0x8000),
        ],
    )),
    dsw2: 0xfe,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: Some("315-5194.mcu"),
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `bodyslam` (`system16a_i8751`), 8751 317-0015.
/// `INPUT_PORTS_START( bodyslam )` DSW2 default 0xfd.
const BODYSLAM: GameSpec = GameSpec {
    layout: "bodyslam",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-10066.b9", "epr-10063.b6", 0x0_0000, 0x8000),
        pair("epr-10067.b10", "epr-10064.b7", 0x1_0000, 0x8000),
        pair("epr-10068.b11", "epr-10065.b8", 0x2_0000, 0x8000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-10321.c9", 0x0_0000, 0x8000),
        rom("epr-10322.c10", 0x0_8000, 0x8000),
        rom("epr-10323.c11", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x4_0000,
    sprites: &[
        pair("epr-10016.b2", "epr-10012.c5", 0x0_0000, 0x8000),
        pair("epr-10017.b3", "epr-10013.c6", 0x1_0000, 0x8000),
        pair("epr-10028.b4", "epr-10027.c7", 0x2_0000, 0x8000),
        pair("epr-10019.b5", "epr-10015.c8", 0x3_0000, 0x8000),
    ],
    sound_region: 0x3_0000,
    sound: &[rom("epr-10026.b1", 0, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: Some((
        N7751_INTERNAL,
        0x2_0000,
        &[
            rom("epr-10029.c1", 0x0_0000, 0x8000),
            rom("epr-10030.c2", 0x0_8000, 0x8000),
            rom("epr-10031.c3", 0x1_0000, 0x8000),
            rom("epr-10032.c4", 0x1_8000, 0x8000),
        ],
    )),
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: Some("317-0015.bin"),
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `dunkshot` (Rev C), `system16b_fd1089a`, `init_dunkshot_5358_small` (TILEMAP_16B_ALT), key 317-0022.
const DUNKSHOT: GameSpec = GameSpec {
    layout: "dunkshot",
    family: System16BoardFamily::System16B,
    program_region: 0x3_0000,
    program: &[
        pair("epr-10523c.a4", "epr-10520c.a1", 0x0, 0x8000),
        pair("epr-10524.a5", "epr-10521.a2", 0x1_0000, 0x8000),
        pair("epr-10525.a6", "epr-10522.a3", 0x2_0000, 0x8000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-10528.b9", 0x0, 0x8000),
        rom("epr-10529.b10", 0x8000, 0x8000),
        rom("epr-10530.b11", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("epr-10481.b5", "epr-10477.b1", 0x0, 0x8000),
        pair("epr-10482.b6", "epr-10478.b2", 0x2_0000, 0x8000),
        pair("epr-10483.b7", "epr-10479.b3", 0x4_0000, 0x8000),
        pair("epr-10527.b8", "epr-10526.b4", 0x6_0000, 0x8000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-10473.a7", 0x0, 0x8000),
        rom("epr-10474.a8", 0x1_0000, 0x8000),
        rom("epr-10475.a9", 0x2_0000, 0x8000),
        rom("epr-10476.a10", 0x3_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358Small,
    n7751: None,
    dsw2: 0x7c,
    tilemap_16b_alt: true,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: Some((Fd1089Variant::A, "317-0022.key")),
    custom_io: System16CustomIo::Dunkshot,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `sjryuko` (set 2), `system16b_fd1089b`, `init_sjryuko_5358_small` (TILEMAP_16B_ALT), key 317-5021.
const SJRYUKO: GameSpec = GameSpec {
    layout: "sjryuko",
    family: System16BoardFamily::System16B,
    program_region: 0x2_0000,
    program: &[
        pair("epr-12256.a4", "epr-12253.a1", 0x0, 0x8000),
        pair("epr-12257.a5", "epr-12254.a2", 0x1_0000, 0x8000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-12224-95.b9", 0x0, 0x8000),
        rom("epr-12225-94.b10", 0x8000, 0x8000),
        rom("epr-12226-93.b11", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("epr-12236-11.b5", "epr-12232-10.b1", 0x0, 0x1_0000),
        pair("epr-12237-18.b6", "epr-12233-17.b2", 0x2_0000, 0x1_0000),
        pair("epr-12238-24.b7", "epr-12234-23.b3", 0x4_0000, 0x1_0000),
        pair("epr-12239-30.b8", "epr-12235-29.b4", 0x6_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-12244.a7", 0x0, 0x8000),
        rom("epr-12245.a8", 0x1_0000, 0x8000),
        rom("epr-12246.a9", 0x2_0000, 0x8000),
        rom("epr-12247.a10", 0x3_0000, 0x8000),
        rom("epr-12248.a11", 0x4_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358Small,
    n7751: None,
    dsw2: 0xfb,
    tilemap_16b_alt: true,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: Some((Fd1089Variant::B, "317-5021.key")),
    custom_io: System16CustomIo::Sjryuko,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `mjleague`, `system16a`, `init_mjleague` (`mjleague_custom_io_r`).
const MJLEAGUE: GameSpec = GameSpec {
    layout: "mjleague",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-7404.9b", "epr-7401.6b", 0x0, 0x8000),
        pair("epr-7405.10b", "epr-7402.7b", 0x1_0000, 0x8000),
        pair("epr-7406a.11b", "epr-7403a.8b", 0x2_0000, 0x8000),
    ],
    tile_region: 0x1_8000,
    tiles: &[
        rom("epr-7051.9a", 0x0, 0x8000),
        rom("epr-7052.10a", 0x8000, 0x8000),
        rom("epr-7053.11a", 0x1_0000, 0x8000),
    ],
    sprite_region: 0x4_0000,
    sprites: &[
        pair("epr-7059.2b", "epr-7055.5a", 0x0, 0x8000),
        pair("epr-7060.3b", "epr-7056.6a", 0x1_0000, 0x8000),
        pair("epr-7061.4b", "epr-7057.7a", 0x2_0000, 0x8000),
        pair("epr-7062.5b", "epr-7058.8a", 0x3_0000, 0x8000),
    ],
    sound_region: 0x2_0000,
    sound: &[rom("epr-7054c.1b", 0x0, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: Some((
        N7751_INTERNAL,
        0x2_0000,
        &[
            rom("epr-7063.1a", 0x0, 0x8000),
            rom("epr-7065.2a", 0x8000, 0x8000),
            rom("epr-7064.3a", 0x1_0000, 0x8000),
            rom("epr-7066.4a", 0x1_8000, 0x8000),
        ],
    )),
    dsw2: 0xf0,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::MjLeague,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `hwchamp`, `hwchamp` (MSM6253), `init_hwchamp_5521` (`hwchamp_custom_io_r/w`).
const HWCHAMP: GameSpec = GameSpec {
    layout: "hwchamp",
    family: System16BoardFamily::System16B,
    program_region: 0x4_0000,
    program: &[pair("epr-11239.a7", "epr-11238.a5", 0x0, 0x2_0000)],
    tile_region: 0xc_0000,
    tiles: &[
        rom("mpr-11241.a14", 0x0, 0x2_0000),
        rom("mpr-11166.b14", 0x2_0000, 0x2_0000),
        rom("mpr-11242.a15", 0x4_0000, 0x2_0000),
        rom("mpr-11167.b15", 0x6_0000, 0x2_0000),
        rom("mpr-11243.a16", 0x8_0000, 0x2_0000),
        rom("mpr-11168.b16", 0xa_0000, 0x2_0000),
    ],
    sprite_region: 0x20_0000,
    sprites: &[
        pair_continue("mpr-11162.b5", "mpr-11158.b1", 0x0, 0x1_0000, 0x2_0000),
        pair_continue("mpr-11163.b6", "mpr-11159.b2", 0x4_0000, 0x1_0000, 0x6_0000),
        pair_continue("mpr-11164.b7", "mpr-11160.b3", 0x8_0000, 0x1_0000, 0xa_0000),
        pair_continue("mpr-11165.b8", "mpr-11161.b4", 0xc_0000, 0x1_0000, 0xe_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-11240.a10", 0x0, 0x8000),
        rom("mpr-11244.a11", 0x1_0000, 0x2_0000),
        rom("mpr-11245.a12", 0x3_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xf9,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Hwchamp,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `fantzn2x` (PS2-based), `system16c`, `init_generic_5704`; `system16c_map` gives 256K of work RAM.
const FANTZN2X: GameSpec = GameSpec {
    layout: "fantzn2x",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[
        pair("fz2.a7", "fz2.a5", 0x0, 0x2_0000),
        pair("fz2.a8", "fz2.a6", 0x4_0000, 0x2_0000),
    ],
    tile_region: 0x6_0000,
    tiles: &[
        rom("fz2.a14", 0x0, 0x2_0000),
        rom("fz2.a15", 0x2_0000, 0x2_0000),
        rom("fz2.a16", 0x4_0000, 0x2_0000),
    ],
    sprite_region: 0x18_0000,
    sprites: &[
        pair("fz2.b5", "fz2.b1", 0x0, 0x2_0000),
        pair("fz2.b6", "fz2.b2", 0x4_0000, 0x2_0000),
        pair("fz2.b7", "fz2.b3", 0x8_0000, 0x2_0000),
        pair("fz2.b8", "fz2.b4", 0xc_0000, 0x2_0000),
        pair("fz2.b10", "fz2.a1", 0x10_0000, 0x2_0000),
        pair("fz2.b11", "fz2.a2", 0x14_0000, 0x2_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("fz2.a10", 0x0, 0x8000),
        rom("fz2.a11", 0x1_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xff,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: true,
};

/// MAME `shinobi` (set 6, System 16A, unprotected), `system16a`, `init_generic`.
const SHINOBI: GameSpec = GameSpec {
    layout: "shinobi",
    family: System16BoardFamily::System16A,
    program_region: 0x4_0000,
    program: &[
        pair("epr-12010.43", "epr-12008.26", 0x0, 0x1_0000),
        pair("epr-12011.42", "epr-12009.25", 0x2_0000, 0x1_0000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-11264.95", 0x0, 0x1_0000),
        rom("epr-11265.94", 0x1_0000, 0x1_0000),
        rom("epr-11266.93", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair_continue("epr-11294.11", "epr-11290.10", 0x0, 0x8000, 0x4_0000),
        pair_continue("epr-11295.18", "epr-11291.17", 0x1_0000, 0x8000, 0x5_0000),
        pair_continue("epr-11296.24", "epr-11292.23", 0x2_0000, 0x8000, 0x6_0000),
        pair_continue("epr-11297.30", "epr-11293.29", 0x3_0000, 0x8000, 0x7_0000),
    ],
    sound_region: 0x2_0000,
    sound: &[rom("epr-11267.12", 0x0, 0x8000)],
    banking: System16SoundBanking::Fixed,
    n7751: Some((N7751_INTERNAL, 0x8000, &[rom("epr-11268.1", 0x0, 0x8000)])),
    dsw2: 0xfc,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `mvp` (set 2, US), `system16b_fd1094_5797`, `init_generic_5797`, key 317-0143.
const MVP: GameSpec = GameSpec {
    layout: "mvp",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[pair("epr-13000.a2", "epr-12999.a1", 0x0, 0x4_0000)],
    tile_region: 0xc_0000,
    tiles: &[
        rom("epr-13011.b11", 0x0, 0x4_0000),
        rom("epr-13012.b12", 0x4_0000, 0x4_0000),
        rom("epr-13013.b13", 0x8_0000, 0x4_0000),
    ],
    sprite_region: 0x20_0000,
    sprites: &[
        pair_continue("epr-13006.b4", "epr-13003.b1", 0x0, 0x2_0000, 0x10_0000),
        pair_continue(
            "epr-13007.b5",
            "epr-13004.b2",
            0x4_0000,
            0x2_0000,
            0x14_0000,
        ),
        pair_continue(
            "epr-13008.b6",
            "epr-13005.b3",
            0x8_0000,
            0x2_0000,
            0x18_0000,
        ),
        pair_continue(
            "epr-13010.b8",
            "epr-13009.b7",
            0xc_0000,
            0x2_0000,
            0x1c_0000,
        ),
    ],
    sound_region: 0x9_0000,
    sound: &[
        rom("epr-13002.a13", 0x0, 0x8000),
        rom("epr-13001.a11", 0x1_0000, 0x4_0000),
    ],
    banking: System16SoundBanking::Board171_5797,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0143.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `sonicbom`, `system16b_fd1094`, `init_generic_5358`, key 317-0053.
const SONICBOM: GameSpec = GameSpec {
    layout: "sonicbom",
    family: System16BoardFamily::System16B,
    program_region: 0x4_0000,
    program: &[
        pair("epr-11342.a4", "epr-11340.a1", 0x0, 0x1_0000),
        pair("epr-11343.a5", "epr-11341.a2", 0x2_0000, 0x1_0000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("opr-11344.b9", 0x0, 0x1_0000),
        rom("opr-11345.b10", 0x1_0000, 0x1_0000),
        rom("opr-11346.b11", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("opr-11354.b5", "opr-11350.b1", 0x0, 0x1_0000),
        pair("opr-11355.b6", "opr-11351.b2", 0x2_0000, 0x1_0000),
        pair("opr-11356.b7", "opr-11352.b3", 0x4_0000, 0x1_0000),
        pair("opr-11357.b8", "opr-11353.b4", 0x6_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-11347.a7", 0x0, 0x8000),
        rom("epr-11348.a8", 0x1_0000, 0x8000),
        rom("epr-11349.a9", 0x2_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358,
    n7751: None,
    dsw2: 0x7f,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0053.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `suprleag`, `system16b_fd1094`, `init_exctleag_5358` (exctleag inputs), key 317-0045.
const SUPRLEAG: GameSpec = GameSpec {
    layout: "suprleag",
    family: System16BoardFamily::System16B,
    program_region: 0x6_0000,
    program: &[
        pair("epr-11133.a4", "epr-11130.a1", 0x0, 0x1_0000),
        pair("epr-11134.a5", "epr-11131.a2", 0x2_0000, 0x1_0000),
        pair("epr-11135.a6", "epr-11132.a3", 0x4_0000, 0x1_0000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-11136.b9", 0x0, 0x1_0000),
        rom("epr-11137.b10", 0x1_0000, 0x1_0000),
        rom("epr-11138.b11", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("epr-11148.b5", "epr-11144.b1", 0x0, 0x1_0000),
        pair("epr-11149.b6", "epr-11145.b2", 0x2_0000, 0x1_0000),
        pair("epr-11150.b7", "epr-11146.b3", 0x4_0000, 0x1_0000),
        pair("epr-11151.b8", "epr-11147.b4", 0x6_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-11139.a7", 0x0, 0x8000),
        rom("epr-11140.a8", 0x1_0000, 0x8000),
        rom("epr-11141.a9", 0x2_0000, 0x8000),
        rom("epr-11142.a10", 0x3_0000, 0x8000),
        rom("epr-11143.a11", 0x4_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358,
    n7751: None,
    dsw2: 0xfe,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0045.key"),
    fd1089: None,
    custom_io: System16CustomIo::ExcitingLeague,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `wrestwar` (set 3, World), `system16b_i8751`, `init_generic_5704`, 8751 317-0103.
const WRESTWAR: GameSpec = GameSpec {
    layout: "wrestwar",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[
        pair("epr-12372.a7", "epr-12371.a5", 0x0, 0x2_0000),
        pair("epr-12146.a8", "epr-12144.a6", 0x4_0000, 0x2_0000),
    ],
    tile_region: 0x6_0000,
    tiles: &[
        rom("mpr-12150.a14", 0x0, 0x2_0000),
        rom("mpr-12151.a15", 0x2_0000, 0x2_0000),
        rom("mpr-12152.a16", 0x4_0000, 0x2_0000),
    ],
    sprite_region: 0x18_0000,
    sprites: &[
        pair("mpr-12157.b5", "mpr-12153.b1", 0x0, 0x2_0000),
        pair("mpr-12158.b6", "mpr-12154.b2", 0x4_0000, 0x2_0000),
        pair("mpr-12159.b7", "mpr-12155.b3", 0x8_0000, 0x2_0000),
        pair("opr-12160.b8", "opr-12156.b4", 0xc_0000, 0x2_0000),
        pair("opr-12161.b10", "opr-12141.a1", 0x10_0000, 0x2_0000),
        pair("opr-12162.b11", "opr-12142.a2", 0x14_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-12147.a10", 0x0, 0x8000),
        rom("mpr-12148.a11", 0x1_0000, 0x2_0000),
        rom("mpr-12149.a12", 0x3_0000, 0x2_0000),
    ],
    banking: System16SoundBanking::Board171_5521,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: Some("317-0103.c2"),
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `ultracin`, `system16b_5797`, `init_generic_5797`.
const ULTRACIN: GameSpec = GameSpec {
    layout: "ultracin",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[pair("epr-18946.ic2", "epr-18945.ic1", 0x0, 0x4_0000)],
    tile_region: 0x6_0000,
    tiles: &[
        rom("epr-18956.ic19", 0x0, 0x2_0000),
        rom("epr-18957.ic20", 0x2_0000, 0x2_0000),
        rom("epr-18958.ic21", 0x4_0000, 0x2_0000),
    ],
    sprite_region: 0x1c_0000,
    sprites: &[
        pair_continue("epr-18953.ic12", "epr-18950.ic9", 0x0, 0x2_0000, 0x10_0000),
        pair_continue(
            "epr-18954.ic13",
            "epr-18951.ic10",
            0x4_0000,
            0x2_0000,
            0x14_0000,
        ),
        pair_continue(
            "epr-18955.ic14",
            "epr-18952.ic11",
            0x8_0000,
            0x2_0000,
            0x18_0000,
        ),
    ],
    sound_region: 0x9_0000,
    sound: &[
        rom("epr-18949.ic8", 0x0, 0x8000),
        rom("epr-18947.ic6", 0x1_0000, 0x4_0000),
        rom("epr-18948.ic7", 0x5_0000, 0x4_0000),
    ],
    banking: System16SoundBanking::Board171_5797,
    n7751: None,
    dsw2: 0xff,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `wfishing`, `system16b_5797`, `init_generic_5797` (`MACHINE_NOT_WORKING`
/// in the reference: rod and handle controls are not mapped).
const WFISHING: GameSpec = GameSpec {
    layout: "wfishing",
    family: System16BoardFamily::System16B,
    program_region: 0x8_0000,
    program: &[pair("epr-19516.a2", "epr-19515.a1", 0x0, 0x4_0000)],
    tile_region: 0xc_0000,
    tiles: &[
        rom("epr-19528.b11", 0x0, 0x2_0000),
        rom("epr-19529.b12", 0x4_0000, 0x2_0000),
        rom("epr-19530.b13", 0x8_0000, 0x2_0000),
    ],
    sprite_region: 0x20_0000,
    sprites: &[
        pair_continue("epr-19523.b4", "epr-19520.b1", 0x0, 0x2_0000, 0x10_0000),
        pair_continue(
            "epr-19524.b5",
            "epr-19521.b2",
            0x4_0000,
            0x2_0000,
            0x14_0000,
        ),
        pair_continue(
            "epr-19525.b6",
            "epr-19522.b3",
            0x8_0000,
            0x2_0000,
            0x18_0000,
        ),
        pair_continue(
            "epr-19527.b8",
            "epr-19526.b7",
            0xc_0000,
            0x2_0000,
            0x1c_0000,
        ),
    ],
    sound_region: 0x9_0000,
    sound: &[
        rom("epr-19519.a13", 0x0, 0x8000),
        rom("epr-19517.a11", 0x1_0000, 0x4_0000),
        rom("epr-19518.a12", 0x5_0000, 0x4_0000),
    ],
    banking: System16SoundBanking::Board171_5797,
    n7751: None,
    dsw2: 0xff,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: None,
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

/// MAME `bullet`, `system16b_fd1094`, `init_generic_5358_small`, key 317-0041.
const BULLET: GameSpec = GameSpec {
    layout: "bullet",
    family: System16BoardFamily::System16B,
    program_region: 0x3_0000,
    program: &[
        pair("epr-11010.a4", "epr-11007.a1", 0x0, 0x8000),
        pair("epr-11011.a5", "epr-11008.a2", 0x1_0000, 0x8000),
        pair("epr-11012.a6", "epr-11009.a3", 0x2_0000, 0x8000),
    ],
    tile_region: 0x3_0000,
    tiles: &[
        rom("epr-10994.b9", 0x0, 0x1_0000),
        rom("epr-10995.b10", 0x1_0000, 0x1_0000),
        rom("epr-10996.b11", 0x2_0000, 0x1_0000),
    ],
    sprite_region: 0x8_0000,
    sprites: &[
        pair("epr-11003.b5", "epr-10999.b1", 0x0, 0x1_0000),
        pair("epr-11004.b6", "epr-11000.b2", 0x2_0000, 0x1_0000),
        pair("epr-11005.b7", "epr-11001.b3", 0x4_0000, 0x1_0000),
        pair("epr-11006.b8", "epr-11002.b4", 0x6_0000, 0x1_0000),
    ],
    sound_region: 0x5_0000,
    sound: &[
        rom("epr-10997.a7", 0x0, 0x8000),
        rom("epr-10998.a8", 0x1_0000, 0x8000),
    ],
    banking: System16SoundBanking::Board171_5358Small,
    n7751: None,
    dsw2: 0xfd,
    tilemap_16b_alt: false,
    program_fill: 0x00,
    fd1094_key: Some("317-0041.key"),
    fd1089: None,
    custom_io: System16CustomIo::Standard,
    i8751: None,
    mcu_sim: System16McuSim::None,
    system16c: false,
};

const GAMES: [&GameSpec; 37] = [
    &FANTZONE,
    &ALEXKIDD,
    &ALIENSYN,
    &AURAIL,
    &RIOTCITY,
    &TIMESCAN,
    &TORYUMON,
    &TETRIS,
    &ESWAT,
    &DDUX,
    &BAYROUTE,
    &COTTON,
    &RYUKYU,
    &SDI,
    &AFIGHTER,
    &FPOINT,
    &PASSSHT,
    &EXCTLEAG,
    &WB3,
    &TTURF,
    &ALTBEAST_I8751,
    &GOLDNAXE_I8751,
    &QUARTET,
    &BODYSLAM,
    &SHINOBI,
    &MVP,
    &SONICBOM,
    &SUPRLEAG,
    &WRESTWAR,
    &ULTRACIN,
    &BULLET,
    &DUNKSHOT,
    &SJRYUKO,
    &MJLEAGUE,
    &HWCHAMP,
    &FANTZN2X,
    &WFISHING,
];

pub(super) fn spec(layout_id: &str) -> Option<&'static GameSpec> {
    GAMES.iter().copied().find(|game| game.layout == layout_id)
}

pub(super) type Parent<'a> = Option<ZipArchive<Cursor<&'a [u8]>>>;

pub(super) fn load_word_pairs<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    parent: &mut Parent<'_>,
    region: usize,
    pairs: &[WordPair],
    fill: u8,
) -> Result<Vec<u8>, System16Error> {
    let mut out = vec![fill; region];
    for pair in pairs {
        let file_bytes = pair.bytes * if pair.continue_base.is_some() { 2 } else { 1 };
        let member = |name| RomMember {
            name,
            expected_bytes: file_bytes,
        };
        let even = read_member(archive, parent, member(pair.even))?;
        let odd = read_member(archive, parent, member(pair.odd))?;
        for index in 0..pair.bytes {
            out[pair.base + index * 2] = even[index];
            out[pair.base + index * 2 + 1] = odd[index];
        }
        if let Some(base) = pair.continue_base {
            for index in 0..pair.bytes {
                out[base + index * 2] = even[pair.bytes + index];
                out[base + index * 2 + 1] = odd[pair.bytes + index];
            }
        }
    }
    Ok(out)
}

pub(super) fn load_bytes<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    parent: &mut Parent<'_>,
    region: usize,
    roms: &[ByteRom],
) -> Result<Vec<u8>, System16Error> {
    let mut out = vec![0_u8; region];
    for rom in roms {
        let bytes = read_member(
            archive,
            parent,
            RomMember {
                name: rom.name,
                expected_bytes: rom.bytes,
            },
        )?;
        out[rom.offset..rom.offset + rom.bytes].copy_from_slice(&bytes);
    }
    Ok(out)
}

pub(super) fn assemble(
    game: &GameSpec,
    archive_bytes: &[u8],
    parent_bytes: Option<&[u8]>,
) -> Result<System16ProductMedia, System16Error> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    let mut parent = parent_bytes
        .map(|bytes| ZipArchive::new(Cursor::new(bytes)))
        .transpose()
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    let mut program_rom = load_word_pairs(
        &mut archive,
        &mut parent,
        game.program_region,
        game.program,
        game.program_fill,
    )?;
    let tile_rom = load_bytes(&mut archive, &mut parent, game.tile_region, game.tiles)?;
    let sprite_rom = load_word_pairs(
        &mut archive,
        &mut parent,
        game.sprite_region,
        game.sprites,
        0,
    )?;
    let sound_rom = load_bytes(&mut archive, &mut parent, game.sound_region, game.sound)?;
    let (n7751_program, n7751_data) = match game.n7751 {
        Some((program, data_region, data)) => (
            load_bytes(&mut archive, &mut parent, program.bytes, &[program])?,
            load_bytes(&mut archive, &mut parent, data_region, data)?,
        ),
        None => (Vec::new(), Vec::new()),
    };
    let fd1094_key = match game.fd1094_key {
        Some(name) => load_bytes(
            &mut archive,
            &mut parent,
            FD1094_KEY_BYTES,
            &[rom(name, 0, FD1094_KEY_BYTES)],
        )?,
        None => Vec::new(),
    };
    let fd1089_opcodes = match game.fd1089 {
        Some((variant, name)) => {
            let key = load_bytes(
                &mut archive,
                &mut parent,
                FD1089_KEY_BYTES,
                &[rom(name, 0, FD1089_KEY_BYTES)],
            )?;
            decrypt_program(variant, &mut program_rom, &key)
        }
        None => Vec::new(),
    };
    let i8751_program = match game.i8751 {
        Some(name) => load_bytes(&mut archive, &mut parent, 0x1000, &[rom(name, 0, 0x1000)])?,
        None => Vec::new(),
    };
    Ok(System16ProductMedia {
        layout_id: game.layout.to_owned(),
        program_set: game.layout,
        family: game.family,
        program_rom,
        tile_rom,
        sprite_rom,
        sound_rom,
        sound_banking: game.banking,
        n7751_program,
        n7751_data,
        dip_switches: System16DipSwitches {
            dsw1: SEGA_COINAGE_DEFAULT,
            dsw2: game.dsw2,
        },
        tilemap_16b_alt: game.tilemap_16b_alt,
        fd1094_key,
        extras: System16BoardExtras {
            fd1089_opcodes,
            custom_io: game.custom_io,
            i8751_program,
            mcu_sim: game.mcu_sim,
            system16c: game.system16c,
        },
    })
}

#[cfg(test)]
#[path = "media_wfishing_tests.rs"]
mod wfishing_tests;
