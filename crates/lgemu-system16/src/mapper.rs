//! Sega 315-5195 memory mapper (System 16B main-CPU address decoder).
//!
//! Port of MAME `src/mame/sega/315_5195.cpp` (license BSD-3-Clause,
//! copyright-holders Aaron Giles) together with the System 16B region
//! descriptors from `segas16b.cpp` `segas16b_state::memory_mapper`.
//!
//! The chip owns 32 byte-wide registers that answer on the low data byte of
//! every address no region claims (`(address >> 1) & 0x1f`). Registers
//! 0x10-0x1f hold one size/base pair per region; MAME's `update_mapping`
//! rebuilds the whole 24-bit map on every change, installing regions 7 down to
//! 0 so a lower-numbered region wins an overlap. Here the rebuild fills two
//! 256-entry tables (one per 64 KiB page, for reads and for writes); every
//! System 16B descriptor covers whole 64 KiB pages for every size code, so an
//! access is one table lookup plus `(address & !mirror) - start`.
//!
//! After reset all registers are zero: each region is a 64 KiB window at
//! 0x000000, region 0 (program ROM) wins it, and every other address reaches
//! the registers. Boot code in that first ROM page then programs the regions.

use crate::media::System16SoundBanking;

/// MAME `compute_region` `region_size_map`.
const REGION_SIZE_MASKS: [u32; 4] = [0x00_ffff, 0x01_ffff, 0x07_ffff, 0x1f_ffff];
const REGION_COUNT: usize = 8;
const REGISTER_COUNT: usize = 0x20;
const PAGE_SHIFT: u32 = 16;
const PAGE_COUNT: usize = 1 << (24 - PAGE_SHIFT);
const ADDRESS_MASK: u32 = 0x00ff_ffff;
/// MAME `system16b_map`: `workram` share 0x500000-0x503fff (16 KiB).
pub(crate) const SYSTEM16B_WORK_RAM_BYTES: u32 = 0x4000;
/// MAME `system16c_map` work RAM (0x500000-0x53ffff).
pub(crate) const SYSTEM16C_WORK_RAM_BYTES: u32 = 0x4_0000;

/// Register 2 status while the 68000 runs (MAME `read`: `0x0f`, or `0x00` when halted).
const STATUS_RUNNING: u8 = 0x0f;
const STATUS_HALTED: u8 = 0x00;
/// Register 3 read-back (MAME `m_from_sound`). Only `pwrite` changes it, and no
/// System 16B sound map calls `pwrite`, so it keeps its reset value.
const FROM_SOUND_RESET_VALUE: u8 = 0x00;

/// MAME `segas16b_rom_board` values used by the supported System 16B sets.
/// 171-5704 decodes like 171-5521 (MAME `memory_mapper` shares the cases).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Sega315_5195RomBoard {
    Board171_5521,
    Board171_5797,
    /// 171-5358 small: three 128K ROM windows at program offsets 0, 0x10000, 0x20000.
    Board171_5358Small,
    /// 171-5358: three 128K ROM windows at program offsets 0, 0x20000, 0x40000.
    Board171_5358,
}

impl Sega315_5195RomBoard {
    /// The System 16B sound bank decode and the program-ROM decode both follow
    /// MAME `m_romboard`, so the media's banking identifies the ROM board.
    pub(crate) const fn from_sound_banking(banking: System16SoundBanking) -> Self {
        match banking {
            System16SoundBanking::Board171_5797 => Self::Board171_5797,
            System16SoundBanking::Board171_5358Small => Self::Board171_5358Small,
            System16SoundBanking::Board171_5358 => Self::Board171_5358,
            System16SoundBanking::Board171_5521 | System16SoundBanking::Fixed => {
                Self::Board171_5521
            }
        }
    }
}

/// What a mapped page reaches on the System 16B board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MappedDevice {
    /// The mapper's own registers (MAME `update_mapping` default handler).
    Registers,
    /// Writes to a ROM region with no write handler (MAME `unmap_write`).
    Unmapped,
    ProgramRom,
    WorkRam,
    TileRam,
    TextRam,
    SpriteRam,
    PaletteRam,
    /// Region 7: `standard_io_r` / `standard_io_w`.
    StandardIo,
    /// 171-5521/5704 region 2 writes: `rom_5704_bank_w`.
    TileBankRegister,
    /// 171-5797 region 1: `rom_5797_bank_math_r/w` (multiplier, compare
    /// timer 1, tile bank register).
    MathAndTileBank,
    /// 171-5797 region 2: `unknown_rgn2_r/w` (compare timer 2).
    CompareTimer,
}

/// A page's target: device offset = `(address & !mirror) - start + base`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageTarget {
    pub device: MappedDevice,
    start: u32,
    mirror: u32,
    base: u32,
}

impl PageTarget {
    const REGISTERS: Self = Self {
        device: MappedDevice::Registers,
        start: 0,
        mirror: 0,
        base: 0,
    };

    /// Byte offset of `address` inside the target device.
    pub const fn offset(&self, address: u32) -> usize {
        ((address & !self.mirror) - self.start + self.base) as usize
    }
}

/// Side effect of a register write that the owning bus must carry out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapperWriteEffect {
    None,
    /// Register 3: `write_to_sound` latches the byte and asserts `PBF` (Z80 IRQ).
    SoundCommand(u8),
    /// Register 4: hold this 68000 interrupt level and clear every other
    /// level (MAME `set_input_line(irqnum, HOLD_LINE / CLEAR_LINE)`).
    HoldInterruptLevel(u8),
    /// Register 5 = 1: write the word latched in registers 0/1.
    WriteWord {
        address: u32,
        value: u16,
    },
    /// Register 5 = 2: read a word into registers 0/1 via [`Sega315_5195Mapper::latch_read_word`].
    ReadWord {
        address: u32,
    },
}

/// MAME `region_info` as produced by `compute_region`.
#[derive(Debug, Clone, Copy)]
struct RegionInfo {
    mirror: u32,
    start: u32,
    end: u32,
}

/// Access rights a descriptor installs (MAME `map_as_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Install {
    /// `map_as_rom` without a write handler: ROM reads, writes unmapped.
    Rom { region_offset: u32 },
    /// `map_as_ram` / `map_as_handler` with both handlers.
    ReadWrite(MappedDevice),
    /// `map_as_handler` with only a write handler; reads fall through.
    WriteOnly(MappedDevice),
}

/// One `mapper.map_as_*(offset, length, mirror, ...)` call.
#[derive(Debug, Clone, Copy)]
struct Descriptor {
    offset: u32,
    length: u32,
    mirror: u32,
    install: Install,
}

impl Descriptor {
    const fn new(offset: u32, length: u32, mirror: u32, install: Install) -> Self {
        Self {
            offset,
            length,
            mirror,
            install,
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Sega315_5195Mapper {
    board: Sega315_5195RomBoard,
    program_rom_bytes: u32,
    regs: [u8; REGISTER_COUNT],
    /// MAME `system16c_map`: region 3 maps 256K of work RAM.
    #[serde(default)]
    system16c: bool,
    #[serde(skip, default = "empty_pages")]
    read_pages: Box<[PageTarget; PAGE_COUNT]>,
    #[serde(skip, default = "empty_pages")]
    write_pages: Box<[PageTarget; PAGE_COUNT]>,
}

impl Sega315_5195Mapper {
    pub(crate) fn new(board: Sega315_5195RomBoard, program_rom_bytes: usize) -> Self {
        let mut mapper = Self {
            board,
            program_rom_bytes: u32::try_from(program_rom_bytes).unwrap_or(u32::MAX),
            regs: [0; REGISTER_COUNT],
            system16c: false,
            read_pages: Box::new([PageTarget::REGISTERS; PAGE_COUNT]),
            write_pages: Box::new([PageTarget::REGISTERS; PAGE_COUNT]),
        };
        mapper.reset();
        mapper
    }

    /// MAME `system16c`: the same mapper over `system16c_map`.
    pub(crate) fn with_system16c(mut self, system16c: bool) -> Self {
        self.system16c = system16c;
        self.update_mapping();
        self
    }

    /// MAME `device_reset`: clear every register and rebuild the boot map.
    pub(crate) fn reset(&mut self) {
        self.regs = [0; REGISTER_COUNT];
        self.update_mapping();
    }

    pub(crate) fn read_target(&self, address: u32) -> PageTarget {
        self.read_pages[Self::page(address)]
    }

    pub(crate) fn write_target(&self, address: u32) -> PageTarget {
        self.write_pages[Self::page(address)]
    }

    /// Register addressed by an access that reaches the mapper.
    pub(crate) const fn register_index(address: u32) -> u8 {
        ((address >> 1) & 0x1f) as u8
    }

    /// MAME `read`. `None` means the register is not readable and the bus
    /// returns open-bus data (MAME `open_bus_r`).
    pub(crate) fn read_register(&self, register: u8) -> Option<u8> {
        match register & 0x1f {
            register @ (0x00 | 0x01) => Some(self.regs[usize::from(register)]),
            0x02 => Some(if self.main_cpu_reset_asserted() {
                STATUS_HALTED
            } else {
                STATUS_RUNNING
            }),
            0x03 => Some(FROM_SOUND_RESET_VALUE),
            _ => None,
        }
    }

    /// MAME `write`.
    pub(crate) fn write_register(&mut self, register: u8, data: u8) -> MapperWriteEffect {
        let register = usize::from(register & 0x1f);
        let old = self.regs[register];
        self.regs[register] = data;
        match register {
            // Register 2 bits 0-1 == 3 hold the 68000 in reset; see
            // `main_cpu_reset_asserted`.
            0x03 => return MapperWriteEffect::SoundCommand(data),
            0x04 => {
                // Negative logic: `$B` requests IRQ4; 7 in the low bits changes nothing.
                if data & 7 != 7 {
                    return MapperWriteEffect::HoldInterruptLevel(!data & 7);
                }
            }
            0x05 => match data {
                0x01 => {
                    return MapperWriteEffect::WriteWord {
                        address: self.latched_address(0x0a),
                        value: u16::from_be_bytes([self.regs[0x00], self.regs[0x01]]),
                    };
                }
                0x02 => {
                    return MapperWriteEffect::ReadWord {
                        address: self.latched_address(0x07),
                    };
                }
                _ => {}
            },
            0x10..=0x1f if old != data => self.update_mapping(),
            _ => {}
        }
        MapperWriteEffect::None
    }

    /// Completes a register 5 = 2 read by latching the word into registers 0/1.
    pub(crate) fn latch_read_word(&mut self, value: u16) {
        [self.regs[0x00], self.regs[0x01]] = value.to_be_bytes();
    }

    /// Register 2 bits 0-1 == 3 assert the 68000 `RESET` line (MAME `write` case 2).
    pub(crate) const fn main_cpu_reset_asserted(&self) -> bool {
        self.regs[0x02] & 3 == 3
    }

    /// Registers 0x07-0x09 / 0x0a-0x0c hold a 68000 word address (`<< 17 | << 9 | << 1`).
    fn latched_address(&self, first: usize) -> u32 {
        ((u32::from(self.regs[first]) << 17)
            | (u32::from(self.regs[first + 1]) << 9)
            | (u32::from(self.regs[first + 2]) << 1))
            & ADDRESS_MASK
    }

    const fn page(address: u32) -> usize {
        ((address & ADDRESS_MASK) >> PAGE_SHIFT) as usize
    }

    /// MAME `update_mapping`: everything back to the registers, then regions 7..0.
    fn update_mapping(&mut self) {
        self.read_pages.fill(PageTarget::REGISTERS);
        self.write_pages.fill(PageTarget::REGISTERS);
        for index in (0..REGION_COUNT).rev() {
            for descriptor in self.region_descriptors(index) {
                self.install(index, *descriptor);
            }
        }
    }

    /// MAME `compute_region`.
    fn compute_region(&self, index: usize, descriptor: &Descriptor) -> RegionInfo {
        let size_mask = REGION_SIZE_MASKS[usize::from(self.regs[0x10 + 2 * index] & 3)];
        let base = (u32::from(self.regs[0x11 + 2 * index]) << 16) & !size_mask;
        let start = base + (descriptor.offset & size_mask);
        RegionInfo {
            mirror: descriptor.mirror & size_mask,
            start,
            end: start + (descriptor.length - 1).min(size_mask),
        }
    }

    fn install(&mut self, index: usize, descriptor: Descriptor) {
        let info = self.compute_region(index, &descriptor);
        let covered = |page: usize| {
            let canonical = ((page as u32) << PAGE_SHIFT) & !info.mirror;
            (info.start..=info.end).contains(&canonical)
        };
        let target = |device| PageTarget {
            device,
            start: info.start,
            mirror: info.mirror,
            base: 0,
        };
        match descriptor.install {
            Install::Rom { region_offset } => {
                // MAME `map_as_rom`: map only while inside the ROM, clamping the end.
                if region_offset < self.program_rom_bytes {
                    let rom_end = info
                        .end
                        .min(self.program_rom_bytes - 1 - region_offset + info.start);
                    let rom = PageTarget {
                        base: region_offset,
                        ..target(MappedDevice::ProgramRom)
                    };
                    for page in 0..PAGE_COUNT {
                        let canonical = ((page as u32) << PAGE_SHIFT) & !info.mirror;
                        if (info.start..=rom_end).contains(&canonical) {
                            self.read_pages[page] = rom;
                        }
                    }
                }
                // `unmap_write(info.start, info.end | info.mirror)`.
                let first = Self::page(info.start);
                let last = Self::page(info.end | info.mirror);
                self.write_pages[first..=last].fill(target(MappedDevice::Unmapped));
            }
            Install::ReadWrite(device) => {
                for page in (0..PAGE_COUNT).filter(|page| covered(*page)) {
                    self.read_pages[page] = target(device);
                    self.write_pages[page] = target(device);
                }
            }
            Install::WriteOnly(device) => {
                for page in (0..PAGE_COUNT).filter(|page| covered(*page)) {
                    self.write_pages[page] = target(device);
                }
            }
        }
    }

    /// `segas16b_state::memory_mapper` for the supported ROM boards.
    fn region_descriptors(&self, index: usize) -> &'static [Descriptor] {
        use Sega315_5195RomBoard::{
            Board171_5358, Board171_5358Small, Board171_5521, Board171_5797,
        };
        match (index, self.board) {
            (7, _) => &IO_REGION,
            (6, _) => &PALETTE_REGION,
            (5, _) => &TILE_TEXT_REGION,
            (4, _) => &SPRITE_REGION,
            (3, _) if self.system16c => &WORK_RAM_REGION_16C,
            (3, _) => &WORK_RAM_REGION,
            (2, Board171_5358Small) => &THIRD_ROM_REGION_5358_SMALL,
            (1, Board171_5358Small) => &SECOND_ROM_REGION_5358_SMALL,
            (_, Board171_5358Small) => &FIRST_ROM_REGION_5358_SMALL,
            (2, Board171_5358) => &THIRD_ROM_REGION_5358,
            (1, Board171_5358) => &SECOND_ROM_REGION_5358,
            (_, Board171_5358) => &FIRST_ROM_REGION_5358_SMALL,
            (2, Board171_5521) => &TILE_BANK_REGION,
            (2, Board171_5797) => &COMPARE_TIMER_REGION,
            (1, Board171_5521) => &SECOND_ROM_REGION_5521,
            (1, Board171_5797) => &MATH_REGION_5797,
            (_, Board171_5521) => &FIRST_ROM_REGION_5521,
            (_, Board171_5797) => &FIRST_ROM_REGION_5797,
        }
    }
}

// MAME `segas16b_state::memory_mapper` descriptors, by region.
/// Region 7: 16k of I/O space.
const IO_REGION: [Descriptor; 1] = [Descriptor::new(
    0,
    0x4000,
    0xff_c000,
    Install::ReadWrite(MappedDevice::StandardIo),
)];
/// Region 6: 4k of paletteram.
const PALETTE_REGION: [Descriptor; 1] = [Descriptor::new(
    0,
    0x1000,
    0xff_f000,
    Install::ReadWrite(MappedDevice::PaletteRam),
)];
/// Region 5: 64k of tileram + 4k of textram.
const TILE_TEXT_REGION: [Descriptor; 2] = [
    Descriptor::new(
        0,
        0x1_0000,
        0xfe_0000,
        Install::ReadWrite(MappedDevice::TileRam),
    ),
    Descriptor::new(
        0x1_0000,
        0x1000,
        0xfe_f000,
        Install::ReadWrite(MappedDevice::TextRam),
    ),
];
/// Region 4: 2k of spriteram.
const SPRITE_REGION: [Descriptor; 1] = [Descriptor::new(
    0,
    0x800,
    0xff_f800,
    Install::ReadWrite(MappedDevice::SpriteRam),
)];
/// Region 3: 16k of work RAM (`~(m_workram.bytes() - 1)` mirror).
const WORK_RAM_REGION: [Descriptor; 1] = [Descriptor::new(
    0,
    SYSTEM16B_WORK_RAM_BYTES,
    !(SYSTEM16B_WORK_RAM_BYTES - 1),
    Install::ReadWrite(MappedDevice::WorkRam),
)];
/// Region 3, System 16C: 256k of work RAM.
const WORK_RAM_REGION_16C: [Descriptor; 1] = [Descriptor::new(
    0,
    SYSTEM16C_WORK_RAM_BYTES,
    !(SYSTEM16C_WORK_RAM_BYTES - 1),
    Install::ReadWrite(MappedDevice::WorkRam),
)];
/// Region 2, 171-5521/5704: write-only `rom_5704_bank_w`.
const TILE_BANK_REGION: [Descriptor; 1] = [Descriptor::new(
    0,
    0x1_0000,
    0xff_0000,
    Install::WriteOnly(MappedDevice::TileBankRegister),
)];
/// Region 2, 171-5797: `unknown_rgn2_r/w`.
const COMPARE_TIMER_REGION: [Descriptor; 1] = [Descriptor::new(
    0,
    0x1_0000,
    0xff_0000,
    Install::ReadWrite(MappedDevice::CompareTimer),
)];
/// Region 1, 171-5521/5704: second 256K of program ROM.
const SECOND_ROM_REGION_5521: [Descriptor; 1] = [Descriptor::new(
    0,
    0x4_0000,
    0xfc_0000,
    Install::Rom {
        region_offset: 0x4_0000,
    },
)];
/// Region 1, 171-5797: `rom_5797_bank_math_r/w`.
const MATH_REGION_5797: [Descriptor; 1] = [Descriptor::new(
    0,
    0x4000,
    0xff_c000,
    Install::ReadWrite(MappedDevice::MathAndTileBank),
)];
/// Region 0, 171-5521/5704: first 256K of program ROM.
const FIRST_ROM_REGION_5521: [Descriptor; 1] = [Descriptor::new(
    0,
    0x4_0000,
    0xfc_0000,
    Install::Rom { region_offset: 0 },
)];
/// Regions 0-2, 171-5358 small: `map_as_rom(0, 0x20000, 0xfe0000, rgnoffs)`.
const FIRST_ROM_REGION_5358_SMALL: [Descriptor; 1] = [Descriptor::new(
    0,
    0x2_0000,
    0xfe_0000,
    Install::Rom { region_offset: 0 },
)];
const SECOND_ROM_REGION_5358_SMALL: [Descriptor; 1] = [Descriptor::new(
    0,
    0x2_0000,
    0xfe_0000,
    Install::Rom {
        region_offset: 0x1_0000,
    },
)];
const THIRD_ROM_REGION_5358_SMALL: [Descriptor; 1] = [Descriptor::new(
    0,
    0x2_0000,
    0xfe_0000,
    Install::Rom {
        region_offset: 0x2_0000,
    },
)];
/// Regions 1-2, 171-5358: `map_as_rom(0, 0x20000, 0xfe0000, 0x20000 / 0x40000)`;
/// region 0 is the small board's.
const SECOND_ROM_REGION_5358: [Descriptor; 1] = [Descriptor::new(
    0,
    0x2_0000,
    0xfe_0000,
    Install::Rom {
        region_offset: 0x2_0000,
    },
)];
const THIRD_ROM_REGION_5358: [Descriptor; 1] = [Descriptor::new(
    0,
    0x2_0000,
    0xfe_0000,
    Install::Rom {
        region_offset: 0x4_0000,
    },
)];
/// Region 0, 171-5797: 512K of program ROM.
const FIRST_ROM_REGION_5797: [Descriptor; 1] = [Descriptor::new(
    0,
    0x8_0000,
    0xf8_0000,
    Install::Rom { region_offset: 0 },
)];

fn empty_pages() -> Box<[PageTarget; PAGE_COUNT]> {
    Box::new([PageTarget::REGISTERS; PAGE_COUNT])
}

impl Sega315_5195Mapper {
    pub(crate) fn restore_mapping(&mut self, runtime: &Self) -> Result<(), String> {
        if self.board != runtime.board
            || self.program_rom_bytes != runtime.program_rom_bytes
            || self.system16c != runtime.system16c
        {
            return Err("System16 mapper board or program size mismatch".into());
        }
        self.update_mapping();
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Region registers 0x10-0x1f for the layout MAME hard-wires in
    /// `system16b_bootleg_map` (the map 171-5521/5704 games program): ROM at
    /// 0x000000 (512K window), region 1 at 0x200000, tile bank at 0x3f0000,
    /// work RAM at 0xff0000 (16K mirrored, so 0xffc000), sprites at 0x440000,
    /// tile/text RAM at 0x400000 (128K), palette at 0x840000, I/O at 0xc40000.
    pub(crate) const SYSTEM16B_STANDARD_REGIONS: [u8; 16] = [
        0x02, 0x00, 0x02, 0x20, 0x00, 0x3f, 0x00, 0xff, 0x00, 0x44, 0x01, 0x40, 0x00, 0x84, 0x00,
        0xc4,
    ];

    fn programmed(board: Sega315_5195RomBoard, rom_bytes: usize) -> Sega315_5195Mapper {
        let mut mapper = Sega315_5195Mapper::new(board, rom_bytes);
        for (index, value) in SYSTEM16B_STANDARD_REGIONS.iter().enumerate() {
            let effect = mapper.write_register(0x10 + index as u8, *value);
            assert_eq!(effect, MapperWriteEffect::None);
        }
        mapper
    }

    fn device_at(mapper: &Sega315_5195Mapper, address: u32) -> (MappedDevice, usize) {
        let target = mapper.read_target(address);
        (target.device, target.offset(address))
    }

    #[test]
    fn reset_maps_program_rom_page_zero_and_registers_everywhere_else() {
        let mapper = Sega315_5195Mapper::new(Sega315_5195RomBoard::Board171_5521, 0x4_0000);
        assert_eq!(device_at(&mapper, 0x00_0000), (MappedDevice::ProgramRom, 0));
        assert_eq!(
            device_at(&mapper, 0x00_fffe),
            (MappedDevice::ProgramRom, 0xfffe)
        );
        assert_eq!(
            mapper.write_target(0x00_1000).device,
            MappedDevice::Unmapped
        );
        for address in [0x01_0000, 0x40_0000, 0xc4_0000, 0xfe_0007, 0xff_ffff] {
            assert_eq!(mapper.read_target(address).device, MappedDevice::Registers);
            assert_eq!(mapper.write_target(address).device, MappedDevice::Registers);
        }
        // The register file repeats every 32 bytes on the odd byte lane.
        assert_eq!(Sega315_5195Mapper::register_index(0xfe_0007), 3);
        assert_eq!(Sega315_5195Mapper::register_index(0xfe_0021), 0x10);
        assert_eq!(Sega315_5195Mapper::register_index(0xff_ffff), 0x1f);
    }

    #[test]
    fn programmed_regions_follow_the_segas16b_descriptors() {
        let mapper = programmed(Sega315_5195RomBoard::Board171_5521, 0x4_0000);
        // Region 0: 256K ROM in a 512K window, mirrored once.
        assert_eq!(
            device_at(&mapper, 0x02_0000),
            (MappedDevice::ProgramRom, 0x2_0000)
        );
        assert_eq!(device_at(&mapper, 0x04_0002), (MappedDevice::ProgramRom, 2));
        // Region 1 starts past this 256K image: not mapped, writes still unmapped.
        assert_eq!(
            mapper.read_target(0x20_0000).device,
            MappedDevice::Registers
        );
        assert_eq!(
            mapper.write_target(0x27_0000).device,
            MappedDevice::Unmapped
        );
        // Region 2 is write-only on 171-5521; reads fall through to the registers.
        assert_eq!(
            mapper.write_target(0x3f_0001).device,
            MappedDevice::TileBankRegister
        );
        assert_eq!(
            mapper.read_target(0x3f_0001).device,
            MappedDevice::Registers
        );
        // Region 3: 16K work RAM repeated through its 64K window.
        assert_eq!(device_at(&mapper, 0xff_c000), (MappedDevice::WorkRam, 0));
        assert_eq!(device_at(&mapper, 0xff_0010), (MappedDevice::WorkRam, 0x10));
        assert_eq!(
            device_at(&mapper, 0xff_ffff),
            (MappedDevice::WorkRam, 0x3fff)
        );
        // Regions 4-7.
        assert_eq!(device_at(&mapper, 0x44_0802), (MappedDevice::SpriteRam, 2));
        assert_eq!(
            device_at(&mapper, 0x40_fffe),
            (MappedDevice::TileRam, 0xfffe)
        );
        assert_eq!(
            device_at(&mapper, 0x41_0ffe),
            (MappedDevice::TextRam, 0xffe)
        );
        assert_eq!(device_at(&mapper, 0x41_f000), (MappedDevice::TextRam, 0));
        assert_eq!(device_at(&mapper, 0x84_1004), (MappedDevice::PaletteRam, 4));
        assert_eq!(
            device_at(&mapper, 0xc4_1002),
            (MappedDevice::StandardIo, 0x1002)
        );
        assert_eq!(
            device_at(&mapper, 0xc4_5002),
            (MappedDevice::StandardIo, 0x1002)
        );
        // Unclaimed pages still reach the registers (sound command at $FE0007).
        assert_eq!(
            mapper.write_target(0xfe_0007).device,
            MappedDevice::Registers
        );
    }

    #[test]
    fn golden_axe_board_maps_math_timer_and_a_512k_rom() {
        let mapper = programmed(Sega315_5195RomBoard::Board171_5797, 0x8_0000);
        assert_eq!(
            device_at(&mapper, 0x07_fffe),
            (MappedDevice::ProgramRom, 0x7_fffe)
        );
        assert_eq!(
            device_at(&mapper, 0x20_2002),
            (MappedDevice::MathAndTileBank, 0x2002)
        );
        assert_eq!(
            device_at(&mapper, 0x3f_0010),
            (MappedDevice::CompareTimer, 0x10)
        );
    }

    #[test]
    fn lower_numbered_regions_win_overlaps() {
        let mut mapper = programmed(Sega315_5195RomBoard::Board171_5521, 0x4_0000);
        // Move palette (region 6) onto the sprite window (region 4): sprites win.
        mapper.write_register(0x1d, 0x44);
        assert_eq!(
            mapper.read_target(0x44_0000).device,
            MappedDevice::SpriteRam
        );
        assert_eq!(
            mapper.read_target(0x84_0000).device,
            MappedDevice::Registers
        );
        // A 64K tile window: the textram descriptor (offset folds to 0) covers it.
        mapper.write_register(0x1a, 0x00);
        assert_eq!(device_at(&mapper, 0x40_1002), (MappedDevice::TextRam, 2));
    }

    #[test]
    fn every_descriptor_covers_whole_pages_for_every_size_code() {
        for board in [
            Sega315_5195RomBoard::Board171_5521,
            Sega315_5195RomBoard::Board171_5797,
        ] {
            for size in 0..4 {
                let mut mapper = Sega315_5195Mapper::new(board, 0x10_0000);
                for index in 0..REGION_COUNT {
                    mapper.regs[0x10 + 2 * index] = size;
                    mapper.regs[0x11 + 2 * index] = 0x40;
                }
                for index in 0..REGION_COUNT {
                    for descriptor in mapper.region_descriptors(index) {
                        let info = mapper.compute_region(index, descriptor);
                        for page in 0..PAGE_COUNT as u32 {
                            let first = (page << PAGE_SHIFT) & !info.mirror;
                            let last = ((page << PAGE_SHIFT) | 0xffff) & !info.mirror;
                            let range = info.start..=info.end;
                            assert_eq!(range.contains(&first), range.contains(&last));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn control_registers_follow_mame_write_and_read_semantics() {
        let mut mapper = Sega315_5195Mapper::new(Sega315_5195RomBoard::Board171_5521, 0x4_0000);
        assert_eq!(mapper.read_register(0x02), Some(STATUS_RUNNING));
        assert_eq!(mapper.read_register(0x03), Some(FROM_SOUND_RESET_VALUE));
        assert_eq!(mapper.read_register(0x06), None);
        assert_eq!(
            mapper.write_register(0x03, 0x4c),
            MapperWriteEffect::SoundCommand(0x4c)
        );

        mapper.write_register(0x02, 0x03);
        assert!(mapper.main_cpu_reset_asserted());
        assert_eq!(mapper.read_register(0x02), Some(STATUS_HALTED));
        mapper.write_register(0x02, 0x00);
        assert!(!mapper.main_cpu_reset_asserted());

        assert_eq!(
            mapper.write_register(0x04, 0x0b),
            MapperWriteEffect::HoldInterruptLevel(4)
        );
        assert_eq!(mapper.write_register(0x04, 0x07), MapperWriteEffect::None);

        mapper.write_register(0x00, 0xbe);
        mapper.write_register(0x01, 0xef);
        for (register, value) in [(0x0a, 0x7f), (0x0b, 0xf0), (0x0c, 0x02)] {
            mapper.write_register(register, value);
        }
        assert_eq!(
            mapper.write_register(0x05, 0x01),
            MapperWriteEffect::WriteWord {
                address: 0xff_e004,
                value: 0xbeef
            }
        );
        for (register, value) in [(0x07, 0x00), (0x08, 0x00), (0x09, 0x02)] {
            mapper.write_register(register, value);
        }
        assert_eq!(
            mapper.write_register(0x05, 0x02),
            MapperWriteEffect::ReadWord { address: 0x4 }
        );
        mapper.latch_read_word(0x1234);
        assert_eq!(mapper.read_register(0x00), Some(0x12));
        assert_eq!(mapper.read_register(0x01), Some(0x34));

        mapper.reset();
        assert_eq!(mapper.read_register(0x00), Some(0));
    }
}
