//! Sega System 18 board decode (MAME `segas18.cpp` / `segas18_v.cpp`) as pure
//! functions: the 315-5195 region tables per ROM board, the ROM-board tile
//! and sprite bank writes, the region-7 misc I/O decode and the VDP layer
//! mixing order.
//!
//! Standalone: not yet installed on `System16MainCpuBus` and kept apart from
//! the serialized `Sega315_5195RomBoard`, so the save format is unchanged.

/// MAME `segas18_state` `ROM_BOARD_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum System18RomBoard {
    /// 171-SHADOW (Shadow Dancer): VDP in region 1, region 2 empty.
    Board171Shadow,
    Board171_5874,
    Board171_5987,
    /// 837-7525 (Hammer Away prototype).
    Board837_7525,
}

impl System18RomBoard {
    pub const ALL: [Self; 4] = [
        Self::Board171Shadow,
        Self::Board171_5874,
        Self::Board171_5987,
        Self::Board837_7525,
    ];
}

/// What a 315-5195 region window selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System18Device {
    MiscIo,
    PaletteRam,
    TileRam,
    TextRam,
    SpriteRam,
    WorkRam,
    /// 315-5313 `genesis_vdp_r/w` (16 bytes: data, control, HV counter).
    Vdp,
    /// `map_as_rom` starting at `region_offset` in the program ROM.
    ProgramRom {
        region_offset: u32,
    },
}

/// How writes to a window are handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System18RegionWrite {
    /// `map_as_ram`: the RAM itself takes the write.
    Ram,
    /// The read/write handler pair of `map_as_handler`.
    Handler,
    /// `map_as_rom` with a null write delegate.
    Ignored,
    /// `rom_5987_bank_w`.
    Bank5987,
    /// `rom_837_7525_bank_w`.
    Bank837_7525,
}

/// One `map_as_*` call: `offset`/`length` inside the region, `mirror` mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct System18Window {
    pub offset: u32,
    pub length: u32,
    pub mirror: u32,
    pub device: System18Device,
    pub write: System18RegionWrite,
}

/// Effect of a ROM-board bank write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System18BankWrite {
    /// `tilemap_set_bank(0, index, bank)`.
    Tile { index: u8, bank: u8 },
    /// `m_sprites->set_bank(first + n, banks[n])` for n = 0, 1.
    SpritePair { first: u8, banks: [u16; 2] },
}

/// Region-7 read target (`misc_io_r`); offsets are words after `&= 0x1fff`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System18MiscIoRead {
    /// 315-5296 `read(offset)`; combine with [`system18_io_chip_read_word`].
    IoChip { offset: u32 },
    /// `m_special_ports[port]`: 0 = SERVICE, 1 = COINAGE.
    SpecialPort { port: u8 },
    /// Per-game `m_custom_io_r`, open bus when the game has none.
    Custom { offset: u32 },
}

/// Region-7 write target (`misc_io_w`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System18MiscIoWrite {
    IoChip {
        offset: u32,
        data: u8,
    },
    /// `set_vdp_mixing(data & 0xff)`.
    VdpMixing {
        latch: u8,
    },
    /// Per-game `m_custom_io_w`, ignored when the game has none.
    Custom {
        offset: u32,
        data: u16,
        mem_mask: u16,
    },
}

/// Decoded VDP mixing latch (`screen_update`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct System18VdpMixing {
    /// Draw the VDP after tilemap stage 0..3.
    pub layer: u8,
    /// Priority bits OR-ed into the priority bitmap under VDP pixels.
    pub priority: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System18Tilemap {
    Background,
    Foreground,
    Text,
}

/// One `screen_update` draw call, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System18DrawStep {
    /// `tilemap_draw(.., map, layer | (opaque ? TILEMAP_DRAW_OPAQUE : 0), priority)`.
    Tilemap {
        map: System18Tilemap,
        layer: u8,
        opaque: bool,
        priority: u8,
    },
    /// `draw_vdp(.., priority)`.
    Vdp { priority: u8 },
    /// The sprite mix pass.
    Sprites,
}
const fn window(
    offset: u32,
    length: u32,
    mirror: u32,
    device: System18Device,
    write: System18RegionWrite,
) -> System18Window {
    System18Window {
        offset,
        length,
        mirror,
        device,
        write,
    }
}

const fn rom(length: u32, region_offset: u32, write: System18RegionWrite) -> System18Window {
    let mirror = if length == 0x10_0000 {
        0xf0_0000
    } else {
        0xf8_0000
    };
    window(
        0,
        length,
        mirror,
        System18Device::ProgramRom { region_offset },
        write,
    )
}

const MISC_IO: [System18Window; 1] = [window(
    0,
    0x4000,
    0xff_c000,
    System18Device::MiscIo,
    System18RegionWrite::Handler,
)];
const PALETTE: [System18Window; 1] = [window(
    0,
    0x1000,
    0xff_f000,
    System18Device::PaletteRam,
    System18RegionWrite::Ram,
)];
const TILE_TEXT: [System18Window; 2] = [
    window(
        0,
        0x1_0000,
        0xfe_0000,
        System18Device::TileRam,
        System18RegionWrite::Ram,
    ),
    window(
        0x1_0000,
        0x1000,
        0xfe_f000,
        System18Device::TextRam,
        System18RegionWrite::Ram,
    ),
];
const SPRITES: [System18Window; 1] = [window(
    0,
    0x800,
    0xff_f800,
    System18Device::SpriteRam,
    System18RegionWrite::Ram,
)];
const WORK_RAM: [System18Window; 1] = [window(
    0,
    0x4000,
    0xff_c000,
    System18Device::WorkRam,
    System18RegionWrite::Ram,
)];
const VDP: [System18Window; 1] = [window(
    0,
    0x10,
    0xff_fff0,
    System18Device::Vdp,
    System18RegionWrite::Handler,
)];
const ROM0_512K: [System18Window; 1] = [rom(0x8_0000, 0, System18RegionWrite::Ignored)];
const ROM0_1M: [System18Window; 1] = [rom(0x10_0000, 0, System18RegionWrite::Ignored)];
const ROM1_5874: [System18Window; 1] = [rom(0x8_0000, 0x8_0000, System18RegionWrite::Ignored)];
const ROM1_5987_512K: [System18Window; 1] =
    [rom(0x8_0000, 0x8_0000, System18RegionWrite::Bank5987)];
const ROM1_5987_1M: [System18Window; 1] =
    [rom(0x10_0000, 0x10_0000, System18RegionWrite::Bank5987)];
const ROM1_7525: [System18Window; 1] = [rom(0x8_0000, 0x8_0000, System18RegionWrite::Bank837_7525)];

/// MAME `segas18_state::memory_mapper(mapper, index)`; `index` wraps modulo 8.
pub fn system18_region_windows(
    board: System18RomBoard,
    program_rom_bytes: usize,
    index: u8,
) -> &'static [System18Window] {
    use System18RomBoard::{Board171_5874, Board171_5987, Board171Shadow, Board837_7525};
    let big = program_rom_bytes > 0x10_0000;
    match (index & 7, board) {
        (7, _) => &MISC_IO,
        (6, _) => &PALETTE,
        (5, _) => &TILE_TEXT,
        (4, _) => &SPRITES,
        (3, _) => &WORK_RAM,
        (2, Board171Shadow) => &[],
        (2, _) | (1, Board171Shadow) => &VDP,
        (1, Board171_5874) => &ROM1_5874,
        (1, Board171_5987) if big => &ROM1_5987_1M,
        (1, Board171_5987) => &ROM1_5987_512K,
        (1, Board837_7525) => &ROM1_7525,
        (_, Board171Shadow | Board171_5874) => &ROM0_512K,
        (_, Board171_5987 | Board837_7525) if big => &ROM0_1M,
        (_, Board171_5987 | Board837_7525) => &ROM0_512K,
    }
}

/// `rom_5874_bank_w` (315-5296 port H on 171-5874 and 171-SHADOW): tile banks 0..7.
pub fn system18_5874_tile_banks(data: u8) -> [u8; 8] {
    let low = (data & 0xf) * 4;
    let high = (data >> 4) * 4;
    [
        low,
        low + 1,
        low + 2,
        low + 3,
        high,
        high + 1,
        high + 2,
        high + 3,
    ]
}

/// `m_gfxdecode->gfx(0)->elements() >> 10` for the 8x8 3bpp planar tile ROM.
pub fn system18_tile_bank_count(tile_rom_bytes: usize) -> u32 {
    u32::try_from((tile_rom_bytes / 24) >> 10).unwrap_or(u32::MAX)
}

const fn low_byte_written(mem_mask: u16) -> bool {
    mem_mask & 0x00ff != 0
}

/// `rom_5987_bank_w`; `offset` is the word offset inside ROM region 1.
pub fn system18_5987_bank_write(
    offset: u32,
    data: u16,
    mem_mask: u16,
    tile_banks: u32,
    sprite_rom_bytes: usize,
) -> Option<System18BankWrite> {
    if !low_byte_written(mem_mask) {
        return None;
    }
    let offset = (offset & 0xf) as u8;
    let data = data & 0xff;
    if offset < 8 {
        let bank = u32::from(data).checked_rem(tile_banks).unwrap_or(0);
        return Some(System18BankWrite::Tile {
            index: offset,
            bank: bank as u8,
        });
    }
    let max = sprite_rom_bytes >> 18;
    let data = if usize::from(data) >= max { 255 } else { data };
    Some(System18BankWrite::SpritePair {
        first: (offset - 8) * 2,
        banks: [data * 2, data * 2 + 1],
    })
}

/// `rom_837_7525_bank_w`: tile banks only (MAME leaves sprite writes as "not needed?").
pub fn system18_837_7525_bank_write(
    offset: u32,
    data: u16,
    mem_mask: u16,
) -> Option<System18BankWrite> {
    let offset = (offset & 0xf) as u8;
    if !low_byte_written(mem_mask) || offset >= 8 {
        return None;
    }
    let mut bank = (data & 0x9f) as u8;
    if bank & 0x80 != 0 {
        bank = bank.wrapping_add(0x20);
    }
    Some(System18BankWrite::Tile {
        index: offset,
        bank: bank & 0x3f,
    })
}

/// `misc_io_r`: word `offset` inside region 7.
pub const fn system18_misc_io_read(offset: u32) -> System18MiscIoRead {
    let offset = offset & 0x1fff;
    match offset & 0x1800 {
        0x0000 | 0x0800 => System18MiscIoRead::IoChip { offset },
        0x1000 => System18MiscIoRead::SpecialPort {
            port: (offset & 1) as u8,
        },
        _ => System18MiscIoRead::Custom { offset },
    }
}

/// `misc_io_w`: low-byte writes reach the I/O chip or the mixing latch;
/// everything else falls through to the custom handler.
pub const fn system18_misc_io_write(offset: u32, data: u16, mem_mask: u16) -> System18MiscIoWrite {
    let offset = offset & 0x1fff;
    if low_byte_written(mem_mask) {
        match offset & 0x1800 {
            0x0000 | 0x0800 => {
                return System18MiscIoWrite::IoChip {
                    offset,
                    data: data as u8,
                };
            }
            0x1000 => return System18MiscIoWrite::VdpMixing { latch: data as u8 },
            _ => {}
        }
    }
    System18MiscIoWrite::Custom {
        offset,
        data,
        mem_mask,
    }
}

/// `m_io->read(offset) | (open_bus_r() & 0xff00)`.
pub const fn system18_io_chip_read_word(io: u8, open_bus: u16) -> u16 {
    io as u16 | (open_bus & 0xff00)
}

/// `vdplayer = (mixing >> 1) & 3`, `vdppri = mixing & 1 ? 1 << vdplayer : 0`.
pub const fn system18_vdp_mixing(latch: u8) -> System18VdpMixing {
    let layer = (latch >> 1) & 3;
    let priority = if latch & 1 != 0 { 1 << layer } else { 0 };
    System18VdpMixing { layer, priority }
}

/// `draw_vdp`: a raw VDP line pixel with bit 8 set and a nonzero colour index
/// becomes pen `0x1000 + (raw & 0x3f)` (all four MAME cases add 0x1000).
pub const fn system18_vdp_pen(raw: u16) -> Option<u16> {
    let pix = raw & 0x3f;
    if raw & 0x100 != 0 && pix & 0xf != 0 {
        Some(0x1000 + pix)
    } else {
        None
    }
}

/// Sprite mix test: `(1 << ((pix >> 10) & 3)) > pri[x]`.
pub const fn system18_sprite_wins(sprite_pix: u16, priority: u8) -> bool {
    (1_u8 << ((sprite_pix >> 10) & 3)) > priority
}

/// `screen_update` draw sequence. Empty when the display is disabled (MAME
/// fills the black pen and returns).
pub fn system18_draw_steps(
    latch: u8,
    vdp_enable: bool,
    display_enable: bool,
) -> Vec<System18DrawStep> {
    use System18DrawStep::{Sprites, Tilemap, Vdp};
    use System18Tilemap::{Background, Foreground, Text};
    if !display_enable {
        return Vec::new();
    }
    let mixing = system18_vdp_mixing(latch);
    let stages: [[System18DrawStep; 2]; 4] = [
        [
            Tilemap {
                map: Background,
                layer: 0,
                opaque: true,
                priority: 0x00,
            },
            Tilemap {
                map: Background,
                layer: 1,
                opaque: true,
                priority: 0x00,
            },
        ],
        [
            Tilemap {
                map: Background,
                layer: 0,
                opaque: false,
                priority: 0x01,
            },
            Tilemap {
                map: Background,
                layer: 1,
                opaque: false,
                priority: 0x02,
            },
        ],
        [
            Tilemap {
                map: Foreground,
                layer: 0,
                opaque: false,
                priority: 0x02,
            },
            Tilemap {
                map: Foreground,
                layer: 1,
                opaque: false,
                priority: 0x04,
            },
        ],
        [
            Tilemap {
                map: Text,
                layer: 0,
                opaque: false,
                priority: 0x04,
            },
            Tilemap {
                map: Text,
                layer: 1,
                opaque: false,
                priority: 0x08,
            },
        ],
    ];
    let mut steps = Vec::with_capacity(10);
    for (stage, pair) in (0_u8..).zip(stages) {
        steps.extend(pair);
        if vdp_enable && mixing.layer == stage {
            steps.push(Vdp {
                priority: mixing.priority,
            });
        }
    }
    steps.push(Sprites);
    steps
}
#[cfg(test)]
#[path = "system18_map_tests.rs"]
mod tests;
