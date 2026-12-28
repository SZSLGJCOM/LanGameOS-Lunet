//! Product media assembly for Sega System 16A/16B layouts.

use crate::error::System16Error;
use std::io::{Cursor, Read};
use zip::ZipArchive;

const PROGRAM_HALF_64K: usize = 0x1_0000;
const PROGRAM_HALF_128K: usize = 0x2_0000;
const PROGRAM_HALF_256K: usize = 0x4_0000;
const TILE_PLANE_64K: usize = 0x1_0000;
const TILE_PLANE_128K: usize = 0x2_0000;
const SPRITE_ROM_BYTES: usize = 0x8_0000;
const SPRITE_HALF_64K: usize = 0x1_0000;
const SPRITE_HALF_128K: usize = 0x2_0000;
const SPRITE_FILE_256K: usize = 0x4_0000;
const GOLDNAXE_SPRITE_ROM_BYTES: usize = 0x1c_0000;
const SOUND_PROGRAM_BYTES: usize = 0x8000;
const SOUND_SAMPLE_BASE: usize = 0x1_0000;
const SOUND_SAMPLE_ROM_128K: usize = 0x2_0000;
/// MAME `ROM_REGION( 0x20000, "soundcpu", 0 )` for `shinobi`.
const SHINOBI_SOUND_REGION_BYTES: usize = 0x2_0000;
/// MAME `ROM_REGION( 0x50000, "soundcpu", 0 )` for `altbeast`.
const ALTBEAST_SOUND_REGION_BYTES: usize = 0x5_0000;
/// MAME `ROM_REGION( 0x90000, "soundcpu", 0 )` for `goldnaxe`.
const GOLDNAXE_SOUND_REGION_BYTES: usize = 0x9_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum System16BoardFamily {
    System16A,
    System16B,
    /// Sega System 18 runs on [`crate::System18Machine`].
    System18,
}

/// Z80 sample-bank decoding selected by the ROM board (MAME
/// `segas16b_state::upd7759_control_w`, keyed by `m_romboard`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum System16SoundBanking {
    /// System 16A: the Z80 sees only its fixed 0x0000-0x7fff program ROM.
    Fixed,
    /// ROM board 171-5521/171-5704: D3 selects the A11/A12 ROM, D2-D0 drive A16-A14.
    Board171_5521,
    /// ROM board 171-5797: D4 drives A17, D3 selects the ROM, D2-D0 drive A16-A14.
    Board171_5797,
    /// ROM board 171-5358 (small): active-low D2-D5 select the ROM at A8-A11,
    /// D1-D0 drive A15-A14 (MAME `ROM_BOARD_171_5358_SMALL`).
    Board171_5358Small,
    /// ROM board 171-5358: the same sample decode (MAME shares the case).
    Board171_5358,
}

/// Factory DIP switch banks read by the main CPU (active low; MAME
/// `INPUT_PORTS` defaults for the layout's parent set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct System16DipSwitches {
    /// `DSW1`: `SEGA_COINAGE_LOC(SWA)`, both coin slots 1 coin / 1 credit.
    pub dsw1: u8,
    /// `DSW2`: the game-specific bank.
    pub dsw2: u8,
}

/// MAME `segaipt.h` `SEGA_COINAGE_LOC`: Coin A 0x0f and Coin B 0xf0 default on.
const SEGA_COINAGE_DEFAULT: u8 = 0xff;

#[derive(Debug, Clone)]
pub struct System16ProductMedia {
    pub layout_id: String,
    /// MAME set whose 68000 program ROMs were loaded (e.g. `goldnaxeud`).
    pub program_set: &'static str,
    pub family: System16BoardFamily,
    pub program_rom: Vec<u8>,
    pub tile_rom: Vec<u8>,
    /// Big-endian System 16 sprite ROM bytes (empty when not assembled).
    pub sprite_rom: Vec<u8>,
    /// MAME `soundcpu` region: Z80 program at 0x0000, 16B sample ROMs from 0x10000.
    pub sound_rom: Vec<u8>,
    pub sound_banking: System16SoundBanking,
    /// System 16A N7751 voice MCU internal ROM (MAME `upd7751`); empty on 16B.
    pub n7751_program: Vec<u8>,
    /// System 16A N7751 sample ROMs (MAME `upd7751data`); empty on 16B.
    pub n7751_data: Vec<u8>,
    pub dip_switches: System16DipSwitches,
    /// MAME `TILEMAP_16B_ALT` tile/text attribute layout (`init_timescan_5358_small`).
    pub tilemap_16b_alt: bool,
    /// FD1094 `maincpu:key` region (empty for a plain 68000).
    pub fd1094_key: Vec<u8>,
    /// Per-game board additions (FD1089 opcode view, custom I/O, MCU).
    pub extras: System16BoardExtras,
}

/// An empty System 16A board (no ROMs, all DIP switches off) for callers that
/// fill in only the fields they need.
impl Default for System16ProductMedia {
    fn default() -> Self {
        Self {
            layout_id: String::new(),
            program_set: "",
            family: System16BoardFamily::System16A,
            program_rom: Vec::new(),
            tile_rom: Vec::new(),
            sprite_rom: Vec::new(),
            sound_rom: Vec::new(),
            sound_banking: System16SoundBanking::Fixed,
            n7751_program: Vec::new(),
            n7751_data: Vec::new(),
            dip_switches: System16DipSwitches {
                dsw1: 0xff,
                dsw2: 0xff,
            },
            tilemap_16b_alt: false,
            fd1094_key: Vec::new(),
            extras: System16BoardExtras::default(),
        }
    }
}

/// MAME per-game board differences that only some sets carry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct System16BoardExtras {
    /// FD1089 decrypted opcode view (MAME `fd1089_decrypted_opcodes`); the
    /// program ROM already holds the decrypted data view.
    pub fd1089_opcodes: Vec<u8>,
    pub custom_io: System16CustomIo,
    /// Intel 8751 protection MCU internal ROM (MAME `mcu`); empty without one.
    pub i8751_program: Vec<u8>,
    pub mcu_sim: System16McuSim,
    /// MAME `system16c`: `system16c_map` with 256K of work RAM.
    pub system16c: bool,
}

/// MAME `m_custom_io_r` / `m_custom_io_w` hooks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum System16CustomIo {
    #[default]
    Standard,
    /// `sdi_custom_io_r`: trackballs on P1/P2, joysticks on `UNUSED`.
    Sdi,
    /// 16B `init_exctleag_5358`: `sdi_custom_io_r` (trackballs at 0x3000),
    /// positional bat controls on P1/P2 (at rest 0xff through `exctleag_table`)
    /// and the chase/change/select buttons on `UNUSED`.
    ExcitingLeague,
    /// 16B `init_dunkshot_5358_small`: `dunkshot_custom_io_r` reads four
    /// trackballs at 0x3000 (at rest 0x00).
    Dunkshot,
    /// 16B `init_sjryuko_5358_small`: `sjryuko_custom_io_r` mahjong key
    /// matrix at 0x1000. With no mahjong key pressed both the strobe and data
    /// ports read 0xff whichever row is selected, so the row counter that
    /// `sjryuko_custom_io_w` advances does not affect any read.
    Sjryuko,
    /// 16A `init_mjleague`: `mjleague_custom_io_r` trackballs (at rest 0),
    /// bat sticks (`ANALOGZn`, at rest 0x80) and the stance buttons.
    MjLeague,
    /// 16B `init_hwchamp_5521`: `hwchamp_custom_io_r/w`, an MSM6253 A/D
    /// (MONITOR 0x80, RIGHT/LEFT 0x20 at rest) and the handle limit status.
    Hwchamp,
}

/// MAME `m_i8751_vblank_hook`: VBLANK simulations for sets whose 8751 is
/// undumped (`init_wb3_5704`, `init_tturf_5704`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum System16McuSim {
    #[default]
    None,
    /// `wb3_i8751_sim`.
    Wb3,
    /// `tturf_i8751_sim`.
    ToughTurf,
}

#[derive(Clone, Copy)]
struct RomMember {
    name: &'static str,
    expected_bytes: usize,
}

/// The 68000 program ROM pair of one MAME set. Halves of different sets
/// (revisions, bootleg decryptions, encrypted originals) do not form a
/// program, so a pair is only used when both halves are present.
#[derive(Clone, Copy)]
struct ProgramRomSet {
    /// MAME set name, for documentation and diagnostics.
    mame_set: &'static str,
    even: &'static str,
    odd: &'static str,
}

/// Candidate program sets in order of preference and their half size.
#[derive(Clone, Copy)]
struct ProgramRomSets {
    sets: &'static [ProgramRomSet],
    half_bytes: usize,
}

/// MAME `shinobi` System 16A parent program + tile planes.
const SHINOBI_PROGRAM_EVEN_LO: RomMember = RomMember {
    name: "epr-12010.43",
    expected_bytes: PROGRAM_HALF_64K,
};
const SHINOBI_PROGRAM_ODD_LO: RomMember = RomMember {
    name: "epr-12008.26",
    expected_bytes: PROGRAM_HALF_64K,
};
const SHINOBI_PROGRAM_EVEN_HI: RomMember = RomMember {
    name: "epr-12011.42",
    expected_bytes: PROGRAM_HALF_64K,
};
const SHINOBI_PROGRAM_ODD_HI: RomMember = RomMember {
    name: "epr-12009.25",
    expected_bytes: PROGRAM_HALF_64K,
};
const SHINOBI_TILE_0: RomMember = RomMember {
    name: "epr-11264.95",
    expected_bytes: TILE_PLANE_64K,
};
const SHINOBI_TILE_1: RomMember = RomMember {
    name: "epr-11265.94",
    expected_bytes: TILE_PLANE_64K,
};
const SHINOBI_TILE_2: RomMember = RomMember {
    name: "epr-11266.93",
    expected_bytes: TILE_PLANE_64K,
};

/// Shinobi System 16A sprites (MAME ROM_LOAD16_BYTE + ROM_CONTINUE pairs).
const SHINOBI_SPRITE_EVEN_0: RomMember = RomMember {
    name: "epr-11294.11",
    expected_bytes: SPRITE_HALF_64K,
};
const SHINOBI_SPRITE_ODD_0: RomMember = RomMember {
    name: "epr-11290.10",
    expected_bytes: SPRITE_HALF_64K,
};
const SHINOBI_SPRITE_EVEN_1: RomMember = RomMember {
    name: "epr-11295.18",
    expected_bytes: SPRITE_HALF_64K,
};
const SHINOBI_SPRITE_ODD_1: RomMember = RomMember {
    name: "epr-11291.17",
    expected_bytes: SPRITE_HALF_64K,
};
const SHINOBI_SPRITE_EVEN_2: RomMember = RomMember {
    name: "epr-11296.24",
    expected_bytes: SPRITE_HALF_64K,
};
const SHINOBI_SPRITE_ODD_2: RomMember = RomMember {
    name: "epr-11292.23",
    expected_bytes: SPRITE_HALF_64K,
};
const SHINOBI_SPRITE_EVEN_3: RomMember = RomMember {
    name: "epr-11297.30",
    expected_bytes: SPRITE_HALF_64K,
};
const SHINOBI_SPRITE_ODD_3: RomMember = RomMember {
    name: "epr-11293.29",
    expected_bytes: SPRITE_HALF_64K,
};

/// Shinobi Z80 program (`epr-11267.12`).
const SHINOBI_SOUND_PROGRAM: RomMember = RomMember {
    name: "epr-11267.12",
    expected_bytes: SOUND_PROGRAM_BYTES,
};
/// MAME `ROM_REGION( 0x400, "upd7751", 0 )`: the uPD7751 internal ROM.
const SHINOBI_N7751_PROGRAM: RomMember = RomMember {
    name: "7751.bin",
    expected_bytes: 0x400,
};
/// MAME `ROM_REGION( 0x08000, "upd7751data", 0 )` for `shinobi`.
const SHINOBI_N7751_DATA: RomMember = RomMember {
    name: "epr-11268.1",
    expected_bytes: 0x8000,
};

/// Altered Beast System 16B: prefer the decrypted bootleg program. Both
/// sets are the Japanese set 3 program (MAME `altbeastj3d` / `altbeastj3`),
/// which addresses the 64K-ROM graphics layout below.
const ALTBEAST_PROGRAM: ProgramRomSets = ProgramRomSets {
    sets: &[
        ProgramRomSet {
            mame_set: "altbeastj3d",
            even: "bootleg_epr-11721.a7",
            odd: "bootleg_epr-11720.a5",
        },
        ProgramRomSet {
            mame_set: "altbeastj3",
            even: "epr-11721.a7",
            odd: "epr-11720.a5",
        },
    ],
    half_bytes: PROGRAM_HALF_128K,
};
/// MAME `altbeastj3d` `"tiles"` region (0xc0000): each plane is two 64K ROMs
/// at 0x20000 steps, leaving tile codes 0x2000-0x3fff and 0x6000-0x7fff of
/// every plane empty. The parent's 128K `opr-11674..6` pack the same data
/// contiguously, which moves the second ROM of each plane to other codes.
const ALTBEAST_TILE_REGION_BYTES: usize = 0xc_0000;
const ALTBEAST_TILES: [(RomMember, usize); 6] = [
    (rom64k("epr-11722.a14"), 0x0_0000),
    (rom64k("epr-11736.b14"), 0x2_0000),
    (rom64k("epr-11723.a15"), 0x4_0000),
    (rom64k("epr-11737.b15"), 0x6_0000),
    (rom64k("epr-11724.a16"), 0x8_0000),
    (rom64k("epr-11738.b16"), 0xa_0000),
];

/// Altered Beast Z80 program and uPD7759 sample ROMs (ROM board 171-5521).
const ALTBEAST_SOUND_PROGRAM: RomMember = RomMember {
    name: "epr-11671.a10",
    expected_bytes: SOUND_PROGRAM_BYTES,
};
const ALTBEAST_SOUND_SAMPLES_0: RomMember = RomMember {
    name: "opr-11672.a11",
    expected_bytes: SOUND_SAMPLE_ROM_128K,
};
const ALTBEAST_SOUND_SAMPLES_1: RomMember = RomMember {
    name: "opr-11673.a12",
    expected_bytes: SOUND_SAMPLE_ROM_128K,
};

/// Golden Axe System 16B program halves. Prefer the decrypted bootlegs MAME
/// runs on plain `system16b_5797` with the VBLANK IRQ4 this board models
/// (`goldnaxeud`, `goldnaxe1d`); the parent `epr-12545/12544` is
/// `system16b_i8751_5797`, whose unemulated 317-0123a MCU programs the
/// 315-5195 and drives the 68000 interrupts. `epr-12543`/`epr-12389` are
/// FD1094-encrypted (`goldnaxeu`, `goldnaxe1`).
const GOLDNAXE_PROGRAM: ProgramRomSets = ProgramRomSets {
    sets: &[
        ProgramRomSet {
            mame_set: "goldnaxeud",
            even: "bootleg_epr-12543.ic2",
            odd: "bootleg_epr-12542.ic1",
        },
        ProgramRomSet {
            mame_set: "goldnaxe1d",
            even: "bootleg_epr-12389.ic2",
            odd: "bootleg_epr-12388.ic1",
        },
        ProgramRomSet {
            mame_set: "goldnaxe",
            even: "epr-12545.ic2",
            odd: "epr-12544.ic1",
        },
        ProgramRomSet {
            mame_set: "goldnaxeu",
            even: "epr-12543.ic2",
            odd: "epr-12542.ic1",
        },
        ProgramRomSet {
            mame_set: "goldnaxe1",
            even: "epr-12389.ic2",
            odd: "epr-12388.ic1",
        },
    ],
    half_bytes: PROGRAM_HALF_256K,
};
const GOLDNAXE_TILE_0: RomMember = RomMember {
    name: "epr-12385.ic19",
    expected_bytes: TILE_PLANE_128K,
};
const GOLDNAXE_TILE_1: RomMember = RomMember {
    name: "epr-12386.ic20",
    expected_bytes: TILE_PLANE_128K,
};
const GOLDNAXE_TILE_2: RomMember = RomMember {
    name: "epr-12387.ic21",
    expected_bytes: TILE_PLANE_128K,
};

/// Golden Axe Z80 program and uPD7759 sample ROM (ROM board 171-5797).
const GOLDNAXE_SOUND_PROGRAM: RomMember = RomMember {
    name: "epr-12390.ic8",
    expected_bytes: SOUND_PROGRAM_BYTES,
};
const GOLDNAXE_SOUND_SAMPLES_0: RomMember = RomMember {
    name: "mpr-12384.ic6",
    expected_bytes: SOUND_SAMPLE_ROM_128K,
};

/// MAME `altbeastj3d` `"sprites"` region (0x200000): 64K `ROM_LOAD16_BYTE`
/// pairs `(even, odd, base)` at 0x40000 steps, so sprite bank 2n holds pair n
/// and odd banks are empty. The program's sprite bank numbers assume this.
const ALTBEAST_SPRITE_REGION_BYTES: usize = 0x20_0000;
const ALTBEAST_SPRITES: [(RomMember, RomMember, usize); 7] = [
    (rom64k("epr-11729.b5"), rom64k("epr-11725.b1"), 0x00_0000),
    (rom64k("epr-11730.b6"), rom64k("epr-11726.b2"), 0x04_0000),
    (rom64k("epr-11731.b7"), rom64k("epr-11727.b3"), 0x08_0000),
    (rom64k("epr-11732.b8"), rom64k("epr-11728.b4"), 0x0c_0000),
    (rom64k("epr-11733.b10"), rom64k("epr-11717.a1"), 0x10_0000),
    (rom64k("epr-11734.b11"), rom64k("epr-11718.a2"), 0x14_0000),
    (rom64k("epr-11735.b12"), rom64k("epr-11719.a3"), 0x18_0000),
];

/// A 64K graphics ROM member.
const fn rom64k(name: &'static str) -> RomMember {
    RomMember {
        name,
        expected_bytes: 0x1_0000,
    }
}

/// Golden Axe System 16B sprites: 6×256KB with ROM_CONTINUE(+0x100000).
const GOLDNAXE_SPRITE_EVEN_0: RomMember = RomMember {
    name: "mpr-12379.ic12",
    expected_bytes: SPRITE_FILE_256K,
};
const GOLDNAXE_SPRITE_ODD_0: RomMember = RomMember {
    name: "mpr-12378.ic9",
    expected_bytes: SPRITE_FILE_256K,
};
const GOLDNAXE_SPRITE_EVEN_1: RomMember = RomMember {
    name: "mpr-12381.ic13",
    expected_bytes: SPRITE_FILE_256K,
};
const GOLDNAXE_SPRITE_ODD_1: RomMember = RomMember {
    name: "mpr-12380.ic10",
    expected_bytes: SPRITE_FILE_256K,
};
const GOLDNAXE_SPRITE_EVEN_2: RomMember = RomMember {
    name: "mpr-12383.ic14",
    expected_bytes: SPRITE_FILE_256K,
};
const GOLDNAXE_SPRITE_ODD_2: RomMember = RomMember {
    name: "mpr-12382.ic11",
    expected_bytes: SPRITE_FILE_256K,
};

impl System16ProductMedia {
    pub fn assemble_from_zip_bytes(
        layout_id: &str,
        archive_bytes: &[u8],
    ) -> Result<Self, System16Error> {
        Self::assemble_from_zip_bytes_with_parent(layout_id, archive_bytes, None)
    }

    pub fn assemble_from_zip_bytes_with_parent(
        layout_id: &str,
        archive_bytes: &[u8],
        parent_bytes: Option<&[u8]>,
    ) -> Result<Self, System16Error> {
        if let Some(game) = system18::spec(layout_id) {
            return system18::assemble(game, archive_bytes, parent_bytes);
        }
        if let Some(game) = games::spec(layout_id) {
            return games::assemble(game, archive_bytes, parent_bytes);
        }
        let canonical = if layout_id.starts_with("shinobi") {
            "shinobi"
        } else if layout_id.starts_with("altbeast") {
            "altbeast"
        } else if layout_id.starts_with("goldnaxe") {
            "goldnaxe"
        } else {
            return Err(System16Error::UnsupportedLayout {
                layout_id: layout_id.to_owned(),
            });
        };
        match canonical {
            "shinobi" => assemble_shinobi(archive_bytes, parent_bytes),
            "altbeast" => assemble_altbeast(archive_bytes, parent_bytes),
            "goldnaxe" => assemble_goldnaxe(archive_bytes, parent_bytes),
            _ => unreachable!(),
        }
    }

    /// True when [`Self::assemble_from_zip_bytes_with_parent`] can admit `layout_id`.
    ///
    /// This covers the System 16 game table, the System 18 media table, and the
    /// existing shinobi / altbeast / goldnaxe clone-prefix fallback.
    pub fn recognizes_layout(layout_id: &str) -> bool {
        let layout_id = layout_id.to_ascii_lowercase();
        system18::spec(&layout_id).is_some()
            || games::spec(&layout_id).is_some()
            || layout_id.starts_with("shinobi")
            || layout_id.starts_with("altbeast")
            || layout_id.starts_with("goldnaxe")
    }

    /// Exclusive System 18 route within this crate's shared archive reader.
    pub fn is_system18_layout(layout_id: &str) -> bool {
        system18::spec(&layout_id.to_ascii_lowercase()).is_some()
    }

    /// Parent-ZIP stem used by the facade for clone prefixes already handled
    /// by the assembler. Exact parent stems themselves (`shinobi`, `altbeast`,
    /// `goldnaxe`) return `None`.
    pub fn parent_zip_stem(layout_id: &str) -> Option<&'static str> {
        let layout_id = layout_id.to_ascii_lowercase();
        if layout_id.starts_with("shinobi") && layout_id != "shinobi" {
            Some("shinobi")
        } else if layout_id.starts_with("altbeast") && layout_id != "altbeast" {
            Some("altbeast")
        } else if layout_id.starts_with("goldnaxe") && layout_id != "goldnaxe" {
            Some("goldnaxe")
        } else {
            system18::spec(&layout_id).and_then(|set| set.parent)
        }
    }

    pub fn program_rom(&self) -> &[u8] {
        self.program_rom.as_slice()
    }

    pub fn tile_rom(&self) -> &[u8] {
        self.tile_rom.as_slice()
    }

    pub fn sprite_rom(&self) -> &[u8] {
        self.sprite_rom.as_slice()
    }

    pub fn sound_rom(&self) -> &[u8] {
        self.sound_rom.as_slice()
    }

    pub const fn family(&self) -> System16BoardFamily {
        self.family
    }
}

fn assemble_shinobi(
    archive_bytes: &[u8],
    parent_bytes: Option<&[u8]>,
) -> Result<System16ProductMedia, System16Error> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    let mut parent = parent_bytes
        .map(|bytes| ZipArchive::new(Cursor::new(bytes)))
        .transpose()
        .map_err(|error| System16Error::Zip(error.to_string()))?;

    let even_lo = read_member(&mut archive, &mut parent, SHINOBI_PROGRAM_EVEN_LO)?;
    let odd_lo = read_member(&mut archive, &mut parent, SHINOBI_PROGRAM_ODD_LO)?;
    let even_hi = read_member(&mut archive, &mut parent, SHINOBI_PROGRAM_EVEN_HI)?;
    let odd_hi = read_member(&mut archive, &mut parent, SHINOBI_PROGRAM_ODD_HI)?;

    let mut program_rom = vec![0_u8; 0x4_0000];
    interleave_even_odd(&even_lo, &odd_lo, &mut program_rom[0..0x2_0000]);
    interleave_even_odd(&even_hi, &odd_hi, &mut program_rom[0x2_0000..0x4_0000]);

    let mut tile_rom = vec![0_u8; TILE_PLANE_64K * 3];
    tile_rom[0..TILE_PLANE_64K].copy_from_slice(&read_member(
        &mut archive,
        &mut parent,
        SHINOBI_TILE_0,
    )?);
    tile_rom[TILE_PLANE_64K..2 * TILE_PLANE_64K].copy_from_slice(&read_member(
        &mut archive,
        &mut parent,
        SHINOBI_TILE_1,
    )?);
    tile_rom[2 * TILE_PLANE_64K..3 * TILE_PLANE_64K].copy_from_slice(&read_member(
        &mut archive,
        &mut parent,
        SHINOBI_TILE_2,
    )?);

    let mut sprite_rom = vec![0_u8; SPRITE_ROM_BYTES];
    load_sys16a_sprite_pair(
        &mut sprite_rom,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_EVEN_0)?,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_ODD_0)?,
        0x0_0000,
    );
    load_sys16a_sprite_pair(
        &mut sprite_rom,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_EVEN_1)?,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_ODD_1)?,
        0x1_0000,
    );
    load_sys16a_sprite_pair(
        &mut sprite_rom,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_EVEN_2)?,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_ODD_2)?,
        0x2_0000,
    );
    load_sys16a_sprite_pair(
        &mut sprite_rom,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_EVEN_3)?,
        &read_member(&mut archive, &mut parent, SHINOBI_SPRITE_ODD_3)?,
        0x3_0000,
    );

    let sound_rom = assemble_sound_rom(
        &mut archive,
        &mut parent,
        SHINOBI_SOUND_REGION_BYTES,
        SHINOBI_SOUND_PROGRAM,
        &[],
    )?;

    Ok(System16ProductMedia {
        layout_id: "shinobi".to_owned(),
        program_set: "shinobi",
        family: System16BoardFamily::System16A,
        program_rom,
        tile_rom,
        sprite_rom,
        sound_rom,
        sound_banking: System16SoundBanking::Fixed,
        n7751_program: read_member(&mut archive, &mut parent, SHINOBI_N7751_PROGRAM)?,
        n7751_data: read_member(&mut archive, &mut parent, SHINOBI_N7751_DATA)?,
        // MAME `segas16a.cpp` `INPUT_PORTS_START( shinobi )`: upright, 3 lives,
        // normal difficulty, demo sounds on, slow enemy bullets, Japanese language.
        dip_switches: System16DipSwitches {
            dsw1: SEGA_COINAGE_DEFAULT,
            dsw2: 0xfc,
        },
        tilemap_16b_alt: false,
        fd1094_key: Vec::new(),
        extras: Default::default(),
    })
}

fn assemble_altbeast(
    archive_bytes: &[u8],
    parent_bytes: Option<&[u8]>,
) -> Result<System16ProductMedia, System16Error> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    let mut parent = parent_bytes
        .map(|bytes| ZipArchive::new(Cursor::new(bytes)))
        .transpose()
        .map_err(|error| System16Error::Zip(error.to_string()))?;

    let (program_set, program_rom) = read_program_set(&mut archive, &mut parent, ALTBEAST_PROGRAM)?;

    let mut tile_rom = vec![0_u8; ALTBEAST_TILE_REGION_BYTES];
    for (member, base) in ALTBEAST_TILES {
        tile_rom[base..base + member.expected_bytes].copy_from_slice(&read_member(
            &mut archive,
            &mut parent,
            member,
        )?);
    }

    let mut sprite_rom = vec![0_u8; ALTBEAST_SPRITE_REGION_BYTES];
    for (even, odd, base) in ALTBEAST_SPRITES {
        load_sys16b_sprite_pair(
            &mut sprite_rom,
            &read_member(&mut archive, &mut parent, even)?,
            &read_member(&mut archive, &mut parent, odd)?,
            base,
        );
    }

    let sound_rom = assemble_sound_rom(
        &mut archive,
        &mut parent,
        ALTBEAST_SOUND_REGION_BYTES,
        ALTBEAST_SOUND_PROGRAM,
        &[ALTBEAST_SOUND_SAMPLES_0, ALTBEAST_SOUND_SAMPLES_1],
    )?;

    Ok(System16ProductMedia {
        layout_id: "altbeast".to_owned(),
        program_set,
        family: System16BoardFamily::System16B,
        program_rom,
        tile_rom,
        sprite_rom,
        sound_rom,
        sound_banking: System16SoundBanking::Board171_5521,
        n7751_program: Vec::new(),
        n7751_data: Vec::new(),
        // MAME `segas16b.cpp` `INPUT_PORTS_START( altbeast )`: credits 1/1 to continue,
        // demo sounds on, 3 lives, normal energy meter and difficulty.
        dip_switches: System16DipSwitches {
            dsw1: SEGA_COINAGE_DEFAULT,
            dsw2: 0xfd,
        },
        tilemap_16b_alt: false,
        fd1094_key: Vec::new(),
        extras: Default::default(),
    })
}

fn assemble_goldnaxe(
    archive_bytes: &[u8],
    parent_bytes: Option<&[u8]>,
) -> Result<System16ProductMedia, System16Error> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    let mut parent = parent_bytes
        .map(|bytes| ZipArchive::new(Cursor::new(bytes)))
        .transpose()
        .map_err(|error| System16Error::Zip(error.to_string()))?;

    let (program_set, program_rom) = read_program_set(&mut archive, &mut parent, GOLDNAXE_PROGRAM)?;

    let mut tile_rom = vec![0_u8; TILE_PLANE_128K * 3];
    tile_rom[0..TILE_PLANE_128K].copy_from_slice(&read_member(
        &mut archive,
        &mut parent,
        GOLDNAXE_TILE_0,
    )?);
    tile_rom[TILE_PLANE_128K..2 * TILE_PLANE_128K].copy_from_slice(&read_member(
        &mut archive,
        &mut parent,
        GOLDNAXE_TILE_1,
    )?);
    tile_rom[2 * TILE_PLANE_128K..3 * TILE_PLANE_128K].copy_from_slice(&read_member(
        &mut archive,
        &mut parent,
        GOLDNAXE_TILE_2,
    )?);

    let mut sprite_rom = vec![0_u8; GOLDNAXE_SPRITE_ROM_BYTES];
    load_sys16b_sprite_pair_continue(
        &mut sprite_rom,
        &read_member(&mut archive, &mut parent, GOLDNAXE_SPRITE_EVEN_0)?,
        &read_member(&mut archive, &mut parent, GOLDNAXE_SPRITE_ODD_0)?,
        0x0_0000,
        0x10_0000,
    );
    load_sys16b_sprite_pair_continue(
        &mut sprite_rom,
        &read_member(&mut archive, &mut parent, GOLDNAXE_SPRITE_EVEN_1)?,
        &read_member(&mut archive, &mut parent, GOLDNAXE_SPRITE_ODD_1)?,
        0x4_0000,
        0x14_0000,
    );
    load_sys16b_sprite_pair_continue(
        &mut sprite_rom,
        &read_member(&mut archive, &mut parent, GOLDNAXE_SPRITE_EVEN_2)?,
        &read_member(&mut archive, &mut parent, GOLDNAXE_SPRITE_ODD_2)?,
        0x8_0000,
        0x18_0000,
    );

    let sound_rom = assemble_sound_rom(
        &mut archive,
        &mut parent,
        GOLDNAXE_SOUND_REGION_BYTES,
        GOLDNAXE_SOUND_PROGRAM,
        &[GOLDNAXE_SOUND_SAMPLES_0],
    )?;

    Ok(System16ProductMedia {
        layout_id: "goldnaxe".to_owned(),
        program_set,
        family: System16BoardFamily::System16B,
        program_rom,
        tile_rom,
        sprite_rom,
        sound_rom,
        sound_banking: System16SoundBanking::Board171_5797,
        n7751_program: Vec::new(),
        n7751_data: Vec::new(),
        // MAME `segas16b.cpp` `INPUT_PORTS_START( goldnaxe )`: credits 1/1 to continue,
        // demo sounds on, 3 lives, normal energy meter; bits 7-6 unused (high).
        dip_switches: System16DipSwitches {
            dsw1: SEGA_COINAGE_DEFAULT,
            dsw2: 0xfd,
        },
        tilemap_16b_alt: false,
        fd1094_key: Vec::new(),
        extras: Default::default(),
    })
}

/// Builds a zero-filled MAME `soundcpu` region: the Z80 program at 0x0000 and
/// consecutive `ROM_LOAD` sample ROMs from 0x10000.
fn assemble_sound_rom<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    parent: &mut Option<ZipArchive<Cursor<&[u8]>>>,
    region_bytes: usize,
    program: RomMember,
    samples: &[RomMember],
) -> Result<Vec<u8>, System16Error> {
    let mut sound_rom = vec![0_u8; region_bytes];
    sound_rom[..SOUND_PROGRAM_BYTES].copy_from_slice(&read_member(archive, parent, program)?);
    let mut offset = SOUND_SAMPLE_BASE;
    for member in samples {
        sound_rom[offset..offset + member.expected_bytes]
            .copy_from_slice(&read_member(archive, parent, *member)?);
        offset += member.expected_bytes;
    }
    Ok(sound_rom)
}

/// MAME `ROM_LOAD16_BYTE` + `ROM_CONTINUE(+0x40000)` into a big-endian sprite region.
fn load_sys16a_sprite_pair(dest: &mut [u8], even: &[u8], odd: &[u8], base: usize) {
    debug_assert_eq!(even.len(), SPRITE_HALF_64K);
    debug_assert_eq!(odd.len(), SPRITE_HALF_64K);
    for index in 0..0x8000 {
        dest[base + index * 2] = even[index];
        dest[base + index * 2 + 1] = odd[index];
    }
    for index in 0..0x8000 {
        dest[base + 0x4_0000 + index * 2] = even[0x8000 + index];
        dest[base + 0x4_0000 + index * 2 + 1] = odd[0x8000 + index];
    }
}

/// System 16B plain `ROM_LOAD16_BYTE` pair (no CONTINUE).
fn load_sys16b_sprite_pair(dest: &mut [u8], even: &[u8], odd: &[u8], base: usize) {
    debug_assert_eq!(even.len(), odd.len());
    for index in 0..even.len() {
        dest[base + index * 2] = even[index];
        dest[base + index * 2 + 1] = odd[index];
    }
}

/// System 16B `ROM_LOAD16_BYTE` + `ROM_CONTINUE(+0x100000)`: each 256KB file splits
/// first/second 128KB halves into `base` and `continue_base`.
fn load_sys16b_sprite_pair_continue(
    dest: &mut [u8],
    even: &[u8],
    odd: &[u8],
    base: usize,
    continue_base: usize,
) {
    debug_assert_eq!(even.len(), SPRITE_FILE_256K);
    debug_assert_eq!(odd.len(), SPRITE_FILE_256K);
    for index in 0..SPRITE_HALF_128K {
        dest[base + index * 2] = even[index];
        dest[base + index * 2 + 1] = odd[index];
    }
    for index in 0..SPRITE_HALF_128K {
        dest[continue_base + index * 2] = even[SPRITE_HALF_128K + index];
        dest[continue_base + index * 2 + 1] = odd[SPRITE_HALF_128K + index];
    }
}

fn interleave_even_odd(even: &[u8], odd: &[u8], out: &mut [u8]) {
    debug_assert_eq!(even.len(), odd.len());
    debug_assert_eq!(out.len(), even.len() * 2);
    for index in 0..even.len() {
        out[index * 2] = even[index];
        out[index * 2 + 1] = odd[index];
    }
}

fn read_member<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    parent: &mut Option<ZipArchive<Cursor<&[u8]>>>,
    member: RomMember,
) -> Result<Vec<u8>, System16Error> {
    if let Some(index) = find_member_index(archive, member.name) {
        return read_chip(archive, index, member);
    }
    if let Some(parent_archive) = parent.as_mut()
        && let Some(index) = find_member_index(parent_archive, member.name)
    {
        return read_chip(parent_archive, index, member);
    }
    Err(System16Error::MissingRomMember { name: member.name })
}

fn read_chip<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    index: usize,
    member: RomMember,
) -> Result<Vec<u8>, System16Error> {
    let file = archive
        .by_index(index)
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    let mismatch = |actual| System16Error::RomSizeMismatch {
        name: member.name,
        expected: member.expected_bytes,
        actual,
    };
    if file.size() != member.expected_bytes as u64 {
        return Err(mismatch(usize::try_from(file.size()).unwrap_or(usize::MAX)));
    }
    // Even a malformed compressed member cannot exceed the chip socket.
    let mut bytes = Vec::with_capacity(member.expected_bytes);
    file.take(member.expected_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| System16Error::Zip(error.to_string()))?;
    if bytes.len() != member.expected_bytes {
        return Err(mismatch(bytes.len()));
    }
    Ok(bytes)
}

/// MAME set name and interleaved program ROM of the first set in
/// `candidates` whose two halves are both in the archive or parent. With no complete set, the error names the
/// missing partner of a half-present set, else the first set's even half.
fn read_program_set<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    parent: &mut Option<ZipArchive<Cursor<&[u8]>>>,
    candidates: ProgramRomSets,
) -> Result<(&'static str, Vec<u8>), System16Error> {
    let mut partial_missing = None;
    for set in candidates.sets {
        let has_even = find_member_index(archive, set.even).is_some()
            || parent
                .as_mut()
                .is_some_and(|p| find_member_index(p, set.even).is_some());
        let has_odd = find_member_index(archive, set.odd).is_some()
            || parent
                .as_mut()
                .is_some_and(|p| find_member_index(p, set.odd).is_some());
        match (has_even, has_odd) {
            (true, true) => {
                let half = |name| RomMember {
                    name,
                    expected_bytes: candidates.half_bytes,
                };
                let even = read_member(archive, parent, half(set.even))?;
                let odd = read_member(archive, parent, half(set.odd))?;
                let mut program_rom = vec![0_u8; even.len() * 2];
                interleave_even_odd(&even, &odd, &mut program_rom);
                return Ok((set.mame_set, program_rom));
            }
            (true, false) => partial_missing = partial_missing.or(Some(set.odd)),
            (false, true) => partial_missing = partial_missing.or(Some(set.even)),
            (false, false) => {}
        }
    }
    let name = partial_missing.unwrap_or(candidates.sets[0].even);
    Err(System16Error::MissingRomMember { name })
}

fn find_member_index<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    wanted: &str,
) -> Option<usize> {
    let wanted_lower = wanted.to_ascii_lowercase();
    for index in 0..archive.len() {
        let Ok(file) = archive.by_index(index) else {
            continue;
        };
        let name = file.name();
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if base.eq_ignore_ascii_case(wanted) || base.to_ascii_lowercase() == wanted_lower {
            return Some(index);
        }
    }
    None
}

#[path = "media_games.rs"]
mod games;

#[path = "media_system18.rs"]
mod system18;

#[cfg(test)]
#[path = "media_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
mod layout_query_tests {
    use super::System16ProductMedia;

    #[test]
    fn product_tables_and_existing_clone_prefixes_are_recognized() {
        assert!(System16ProductMedia::recognizes_layout("sonicbom"));
        assert!(System16ProductMedia::recognizes_layout("fantzone"));
        assert!(System16ProductMedia::recognizes_layout("shdancer"));
        assert!(System16ProductMedia::recognizes_layout("shinobi"));
        assert!(System16ProductMedia::recognizes_layout("shinobi1"));
        assert!(System16ProductMedia::recognizes_layout("altbeast"));
        assert!(System16ProductMedia::recognizes_layout("altbeast_i8751"));
        assert!(System16ProductMedia::recognizes_layout("goldnaxeud"));
        assert!(!System16ProductMedia::recognizes_layout("not-a-system16-set"));
        assert_eq!(
            System16ProductMedia::parent_zip_stem("shinobi1"),
            Some("shinobi")
        );
        assert_eq!(
            System16ProductMedia::parent_zip_stem("goldnaxeud"),
            Some("goldnaxe")
        );
        assert_eq!(
            System16ProductMedia::parent_zip_stem("altbeast_i8751"),
            Some("altbeast")
        );
        assert_eq!(System16ProductMedia::parent_zip_stem("shinobi"), None);
        assert_eq!(System16ProductMedia::parent_zip_stem("sonicbom"), None);
        assert_eq!(System16ProductMedia::parent_zip_stem("fantzone"), None);
    }
}
