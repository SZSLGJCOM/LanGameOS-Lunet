//! Sega System 18 main-CPU bus (MAME `segas18.cpp`): a 315-5195 mapper over
//! the System 18 region tables ([`system18_region_windows`]), work / tile /
//! text / sprite / palette RAM, region-7 misc I/O (315-5296, special ports,
//! VDP mixing latch, custom slot), the 315-5313 VDP window and the ROM-board
//! bank registers.
//!
//! A separate type from `System16MainCpuBus` with its own save layout
//! (`LGS18V01`), so System 16A/16B saves and frame output are unchanged.
//! Owns the Z80 sound board ([`System18SoundBoard`]): mapper register 3
//! writes reach its latch (PBF -> Z80 NMI) and reads return `m_from_sound`.
//! Driven by [`crate::System18Machine`].
//!
//! Open bus: MAME `open_bus_r` returns the prefetch word; the runtime passes
//! it in with [`System18MainBus::set_open_bus`] (0xffff after reset).

use std::cell::RefCell;
use std::sync::Arc;

use langameos_codec::{ARTIFACT_HEADER_LEN, ArtifactFormat};
use lgemu_m68k::M68kBus;
use serde::{Deserialize, Serialize};

use crate::fd1094::Fd1094;
use crate::input::System16InputPorts;
use crate::io315_5296::{Sega315_5296, Sega315_5296Output};
use crate::mapper::MapperWriteEffect;
use crate::media::System16DipSwitches;
use crate::system18_map::{
    System18BankWrite, System18Device, System18MiscIoRead, System18MiscIoWrite,
    System18RegionWrite, System18RomBoard, system18_837_7525_bank_write, system18_5874_tile_banks,
    system18_5987_bank_write, system18_io_chip_read_word, system18_misc_io_read,
    system18_misc_io_write, system18_region_windows, system18_tile_bank_count,
};
use crate::system18_sound::System18SoundBoard;
use crate::vdp315_5313::Sega315_5313;
use crate::video::SCREEN_HEIGHT;

const REGISTER_COUNT: usize = 0x20;
const PAGE_SHIFT: u32 = 16;
const PAGE_COUNT: usize = 1 << (24 - PAGE_SHIFT);
const ADDRESS_MASK: u32 = 0x00ff_ffff;
const REGION_SIZE_MASKS: [u32; 4] = [0x00_ffff, 0x01_ffff, 0x07_ffff, 0x1f_ffff];
const WORK_RAM_BYTES: usize = 0x4000;
const TILE_RAM_BYTES: usize = 0x1_0000;
const TEXT_RAM_BYTES: usize = 0x1000;
/// `segaic16 textram_w`: offsets from 0xe80 (page select, scroll, row/column
/// scroll) force a partial update.
const TEXT_RAM_PARTIAL_OFFSET: usize = 0xe80;
const SPRITE_RAM_BYTES: usize = 0x800;
const PALETTE_RAM_BYTES: usize = 0x1000;
const OPEN_BUS_WORD: u16 = 0xffff;
const STATUS_RUNNING: u8 = 0x0f;
const STATUS_HALTED: u8 = 0x00;

const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Maximum encoded System 18 bus state, including the integrity envelope.
pub const SYSTEM18_MAX_BUS_STATE_BYTES: usize = MAX_PAYLOAD_BYTES + ARTIFACT_HEADER_LEN;
const FORMAT: ArtifactFormat = ArtifactFormat::new(*b"LGS18V01", 4, MAX_PAYLOAD_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Registers,
    Unmapped,
    Rom,
    Device(System18Device),
    Bank(System18RegionWrite),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Page {
    target: Target,
    start: u32,
    mirror: u32,
    base: u32,
}

impl Page {
    const REGISTERS: Self = Self {
        target: Target::Registers,
        start: 0,
        mirror: 0,
        base: 0,
    };

    const fn offset(&self, address: u32) -> usize {
        ((address & !self.mirror) - self.start + self.base) as usize
    }
}

fn register_pages() -> Box<[Page; PAGE_COUNT]> {
    Box::new([Page::REGISTERS; PAGE_COUNT])
}

/// 315-5195 registers over the System 18 region tables (MAME `sega_315_5195_mapper_device`).
#[derive(Clone, Serialize, Deserialize)]
struct System18Mapper {
    board: System18RomBoard,
    program_rom_bytes: u32,
    regs: [u8; REGISTER_COUNT],
    #[serde(skip, default = "register_pages")]
    read_pages: Box<[Page; PAGE_COUNT]>,
    #[serde(skip, default = "register_pages")]
    write_pages: Box<[Page; PAGE_COUNT]>,
}

impl System18Mapper {
    fn new(board: System18RomBoard, program_rom_bytes: usize) -> Self {
        let mut mapper = Self {
            board,
            program_rom_bytes: u32::try_from(program_rom_bytes).unwrap_or(u32::MAX),
            regs: [0; REGISTER_COUNT],
            read_pages: register_pages(),
            write_pages: register_pages(),
        };
        mapper.reset();
        mapper
    }

    fn reset(&mut self) {
        self.regs = [0; REGISTER_COUNT];
        self.update_mapping();
    }

    const fn page(address: u32) -> usize {
        ((address & ADDRESS_MASK) >> PAGE_SHIFT) as usize
    }

    fn read_register(&self, register: u8) -> Option<u8> {
        match register & 0x1f {
            register @ (0x00 | 0x01) => Some(self.regs[usize::from(register)]),
            0x02 => Some(if self.regs[0x02] & 3 == 3 {
                STATUS_HALTED
            } else {
                STATUS_RUNNING
            }),
            // 0x03 `m_from_sound` is answered by the bus (sound board).
            _ => None,
        }
    }

    fn latched_address(&self, first: usize) -> u32 {
        ((u32::from(self.regs[first]) << 17)
            | (u32::from(self.regs[first + 1]) << 9)
            | (u32::from(self.regs[first + 2]) << 1))
            & ADDRESS_MASK
    }

    fn write_register(&mut self, register: u8, data: u8) -> MapperWriteEffect {
        let register = usize::from(register & 0x1f);
        let old = self.regs[register];
        self.regs[register] = data;
        match register {
            0x03 => return MapperWriteEffect::SoundCommand(data),
            0x04 if data & 7 != 7 => return MapperWriteEffect::HoldInterruptLevel(!data & 7),
            0x05 if data == 0x01 => {
                return MapperWriteEffect::WriteWord {
                    address: self.latched_address(0x0a),
                    value: u16::from_be_bytes([self.regs[0x00], self.regs[0x01]]),
                };
            }
            0x05 if data == 0x02 => {
                return MapperWriteEffect::ReadWord {
                    address: self.latched_address(0x07),
                };
            }
            0x10..=0x1f if old != data => self.update_mapping(),
            _ => {}
        }
        MapperWriteEffect::None
    }

    fn latch_read_word(&mut self, value: u16) {
        [self.regs[0x00], self.regs[0x01]] = value.to_be_bytes();
    }

    /// MAME `update_mapping`: everything back to the registers, then regions 7..0.
    fn update_mapping(&mut self) {
        self.read_pages.fill(Page::REGISTERS);
        self.write_pages.fill(Page::REGISTERS);
        for index in (0..8_u8).rev() {
            for window in
                system18_region_windows(self.board, self.program_rom_bytes as usize, index)
            {
                self.install(usize::from(index), window);
            }
        }
    }

    fn install(&mut self, index: usize, window: &crate::system18_map::System18Window) {
        let size_mask = REGION_SIZE_MASKS[usize::from(self.regs[0x10 + 2 * index] & 3)];
        let base = (u32::from(self.regs[0x11 + 2 * index]) << 16) & !size_mask;
        let start = base + (window.offset & size_mask);
        let mirror = window.mirror & size_mask;
        let end = start + (window.length - 1).min(size_mask);
        let page = |target, base| Page {
            target,
            start,
            mirror,
            base,
        };
        let pages = |last: u32| {
            (0..PAGE_COUNT).filter(move |page| {
                let canonical = ((*page as u32) << PAGE_SHIFT) & !mirror;
                (start..=last).contains(&canonical)
            })
        };
        match window.device {
            System18Device::ProgramRom { region_offset } => {
                // MAME `map_as_rom`: map only inside the ROM, clamping the end.
                if region_offset < self.program_rom_bytes {
                    let rom_end = end.min(self.program_rom_bytes - 1 - region_offset + start);
                    for index in pages(rom_end) {
                        self.read_pages[index] = page(Target::Rom, region_offset);
                    }
                }
                let write = match window.write {
                    System18RegionWrite::Ignored => Target::Unmapped,
                    other => Target::Bank(other),
                };
                let first = Self::page(start);
                let last = Self::page(end | mirror);
                self.write_pages[first..=last].fill(page(write, 0));
            }
            device => {
                for index in pages(end) {
                    self.read_pages[index] = page(Target::Device(device), 0);
                    self.write_pages[index] = page(Target::Device(device), 0);
                }
            }
        }
    }
}

fn empty_rom() -> Arc<[u8]> {
    Arc::from(Vec::new())
}

/// Video state before a MAME `screen().update_partial(screen().vpos())`:
/// rows up to and including `line` are drawn from it.
#[derive(Clone, Debug)]
pub(crate) struct System18PartialUpdate {
    pub(crate) line: usize,
    pub(crate) text_ram: Vec<u8>,
    pub(crate) tile_banks: [u8; 8],
    pub(crate) flip: bool,
    pub(crate) display_enable: bool,
    pub(crate) vdp_mixing: u8,
}

/// System 18 main-CPU address space and board latches.
#[derive(Clone, Serialize, Deserialize)]
pub struct System18MainBus {
    mapper: System18Mapper,
    #[serde(skip, default = "empty_rom")]
    program_rom: Arc<[u8]>,
    fd1094: Option<Fd1094>,
    tile_rom_bytes: usize,
    sprite_rom_bytes: usize,
    work_ram: Vec<u8>,
    tile_ram: Vec<u8>,
    text_ram: Vec<u8>,
    sprite_ram: Vec<u8>,
    palette_ram: Vec<u8>,
    io: Sega315_5296,
    /// Interior mutability: VDP port reads advance its address / clear the
    /// pending command, and `M68kBus` reads take `&self`.
    vdp: RefCell<Sega315_5313>,
    /// 315-5296 inputs A..H (A P1, B P2, C P3, E SERVICE, F COINAGE, G DSW).
    io_inputs: [u8; 8],
    /// `m_special_ports`: SERVICE, COINAGE.
    special_ports: [u8; 2],
    vdp_mixing: u8,
    vdp_enable: bool,
    display_enable: bool,
    grayscale: bool,
    flip: bool,
    coin_counters: u8,
    tile_banks: [u8; 8],
    sprite_banks: [u16; 16],
    sound_command: Option<u8>,
    irq_level: u8,
    open_bus: u16,
    vpos: i32,
    hpos: u16,
    halted: bool,
    /// Z80 sound board (format version 2); its ROM is attached, not saved.
    sound: System18SoundBoard,
    sound_rom_bytes: usize,
    /// Raised by the current instruction and taken after it; never saved.
    #[serde(skip)]
    partial: Option<System18PartialUpdate>,
    /// Last active line whose first video RAM write split the frame.
    #[serde(skip)]
    split_line: Option<usize>,
    /// Split raised by the current instruction (rows before it are stale).
    #[serde(skip)]
    pending_split: Option<usize>,
    /// Pre-write video RAM bytes while a split or partial is pending.
    #[serde(skip)]
    video_undo: Option<Vec<(System18Device, usize, u8)>>,
    /// Evidence tap: (address, data, mask) of main-CPU writes outside work RAM.
    #[serde(skip)]
    write_log: Option<Vec<(u32, u16, u16)>>,
    /// Machine-driven boards hold sound commands until the Z80 catches up
    /// to the write (315-5195 `write_to_sound` via `synchronize`).
    #[serde(skip)]
    defer_sound_commands: bool,
    #[serde(skip)]
    deferred_sound_command: Option<u8>,
}

impl System18MainBus {
    pub fn new(
        board: System18RomBoard,
        program_rom: Arc<[u8]>,
        tile_rom_bytes: usize,
        sprite_rom_bytes: usize,
    ) -> Self {
        let mut bus = Self {
            mapper: System18Mapper::new(board, program_rom.len()),
            program_rom,
            fd1094: None,
            tile_rom_bytes,
            sprite_rom_bytes,
            work_ram: vec![0; WORK_RAM_BYTES],
            tile_ram: vec![0; TILE_RAM_BYTES],
            text_ram: vec![0; TEXT_RAM_BYTES],
            sprite_ram: vec![0; SPRITE_RAM_BYTES],
            palette_ram: vec![0; PALETTE_RAM_BYTES],
            io: Sega315_5296::default(),
            vdp: RefCell::new(Sega315_5313::default()),
            io_inputs: [0xff; 8],
            special_ports: [0xff; 2],
            vdp_mixing: 0,
            vdp_enable: false,
            display_enable: false,
            grayscale: false,
            flip: false,
            coin_counters: 0,
            tile_banks: [0, 1, 2, 3, 4, 5, 6, 7],
            sprite_banks: core::array::from_fn(|i| i as u16),
            sound_command: None,
            irq_level: 0,
            open_bus: OPEN_BUS_WORD,
            vpos: 0,
            hpos: 0,
            halted: false,
            sound: System18SoundBoard::new(empty_rom()),
            sound_rom_bytes: 0,
            partial: None,
            split_line: None,
            pending_split: None,
            video_undo: None,
            write_log: None,
            defer_sound_commands: false,
            deferred_sound_command: None,
        };
        bus.reset();
        bus
    }

    /// Device resets (mapper, 315-5296 driving its pins low, VDP), then MAME
    /// `machine_reset` (`tilemap_reset`: tile banks back to identity).
    pub fn reset(&mut self) {
        self.mapper.reset();
        if let Some(chip) = &self.fd1094 {
            chip.reset();
        }
        let mut outputs = Vec::new();
        self.io.reset(|output| outputs.push(output));
        for output in outputs {
            self.apply_io_output(output);
        }
        self.vdp.get_mut().reset();
        self.tile_banks = [0, 1, 2, 3, 4, 5, 6, 7];
        self.sprite_banks = core::array::from_fn(|i| i as u16);
        self.sound_command = None;
        self.irq_level = 0;
        self.open_bus = OPEN_BUS_WORD;
        self.partial = None;
        self.split_line = None;
        self.pending_split = None;
        self.video_undo = None;
        self.sound.reset();
    }

    /// Mounts the 0x200000 `soundcpu` region (MAME `ROMREGION_ERASEFF`).
    pub fn set_sound_rom(&mut self, rom: Arc<[u8]>) -> Result<(), String> {
        self.sound.restore_rom(Arc::clone(&rom))?;
        self.sound_rom_bytes = rom.len();
        Ok(())
    }

    pub fn sound(&self) -> &System18SoundBoard {
        &self.sound
    }

    pub fn sound_mut(&mut self) -> &mut System18SoundBoard {
        &mut self.sound
    }

    /// Key size and matching board revision are validated with the media.
    pub(crate) fn attach_fd1094(&mut self, key: &[u8]) {
        self.fd1094 = Some(Fd1094::new(key, Arc::clone(&self.program_rom)));
    }

    /// 68000 interrupt acknowledge of a mapper-held level (`HOLD_LINE`).
    pub fn acknowledge_irq(&mut self, level: u8) {
        if let Some(chip) = &self.fd1094 {
            chip.acknowledge_interrupt();
        }
        if self.irq_level == level {
            self.irq_level = 0;
        }
    }

    pub fn board(&self) -> System18RomBoard {
        self.mapper.board
    }

    pub fn set_io_inputs(&mut self, ports: [u8; 8]) {
        self.io_inputs = ports;
    }

    pub fn set_special_ports(&mut self, ports: [u8; 2]) {
        self.special_ports = ports;
    }

    pub(crate) fn latch_panel(&mut self, ports: System16InputPorts) {
        self.io_inputs[0] = ports.player1;
        self.io_inputs[1] = ports.player2;
        self.io_inputs[4] = ports.service;
        self.special_ports[0] = ports.service;
    }

    pub(crate) fn set_dip_switches(&mut self, dsw: System16DipSwitches) {
        self.io_inputs[5] = dsw.dsw1;
        self.io_inputs[6] = dsw.dsw2;
        self.special_ports[1] = dsw.dsw1;
    }

    pub fn set_open_bus(&mut self, word: u16) {
        self.open_bus = word;
    }

    /// Raster position for the VDP HV counter (alternate timing).
    pub fn set_raster(&mut self, vpos: i32, hpos: u16) {
        self.vpos = vpos;
        self.hpos = hpos;
    }

    /// Hold sound commands for [`Self::take_deferred_sound_command`].
    pub(crate) fn set_defer_sound_commands(&mut self, defer: bool) {
        self.defer_sound_commands = defer;
    }

    /// A held sound command; the caller delivers it once the Z80 is level.
    pub(crate) fn take_deferred_sound_command(&mut self) -> Option<u8> {
        self.deferred_sound_command.take()
    }

    /// The pending partial update, if the last instruction raised one.
    pub(crate) fn take_partial_update(&mut self) -> Option<System18PartialUpdate> {
        self.partial.take()
    }

    /// Evidence tap for [`Self::take_write_log`].
    pub fn set_write_log(&mut self, enabled: bool) {
        self.write_log = enabled.then(Vec::new);
    }

    /// (address, data, mask) writes outside work RAM since the last take.
    pub fn take_write_log(&mut self) -> Vec<(u32, u16, u16)> {
        self.write_log
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The line before which the last instruction split the frame, if any.
    pub(crate) fn take_line_split(&mut self) -> Option<usize> {
        self.pending_split.take()
    }

    /// Pre-write video RAM bytes recorded since the split / partial was raised.
    pub(crate) fn take_video_undo(&mut self) -> Vec<(System18Device, usize, u8)> {
        self.video_undo.take().unwrap_or_default()
    }

    /// Swaps `undo`'s bytes with video RAM: `rollback` (newest first) restores the
    /// pre-write state; a second call in order reapplies the writes.
    pub(crate) fn swap_video_undo(
        &mut self,
        undo: &mut [(System18Device, usize, u8)],
        rollback: bool,
    ) {
        let mut swap = |entry: &mut (System18Device, usize, u8)| {
            if let Some(byte) = self.ram_mut(entry.0).and_then(|ram| ram.get_mut(entry.1)) {
                core::mem::swap(byte, &mut entry.2);
            }
        };
        if rollback {
            undo.iter_mut().rev().for_each(&mut swap);
        } else {
            undo.iter_mut().for_each(&mut swap);
        }
    }

    /// MAME VDP alt-timing `update_partial(vpos - 1)`: the first video RAM
    /// write of an active line draws the rows above it from the old state.
    fn note_video_ram_write(&mut self) {
        let Ok(line) = usize::try_from(self.vpos) else {
            return;
        };
        if line == 0 || line >= SCREEN_HEIGHT || self.split_line == Some(line) {
            return;
        }
        self.split_line = Some(line);
        self.pending_split = Some(line);
        self.video_undo.get_or_insert_with(Vec::new);
    }

    /// MAME `update_partial(vpos)` before a visible-state change: only the
    /// first request per instruction matters and lines past the visible
    /// area render nothing.
    fn request_partial_update(&mut self) {
        let Ok(line) = usize::try_from(self.vpos) else {
            return;
        };
        if self.partial.is_some() || line >= SCREEN_HEIGHT {
            return;
        }
        self.video_undo.get_or_insert_with(Vec::new);
        self.partial = Some(System18PartialUpdate {
            line,
            text_ram: self.text_ram.clone(),
            tile_banks: self.tile_banks,
            flip: self.flip,
            display_enable: self.display_enable,
            vdp_mixing: self.vdp_mixing,
        });
    }

    pub fn vdp(&self) -> std::cell::Ref<'_, Sega315_5313> {
        self.vdp.borrow()
    }

    pub fn vdp_mut(&mut self) -> &mut Sega315_5313 {
        self.vdp.get_mut()
    }

    pub fn vdp_mixing(&self) -> u8 {
        self.vdp_mixing
    }

    pub fn vdp_enable(&self) -> bool {
        self.vdp_enable
    }

    pub fn display_enable(&self) -> bool {
        self.display_enable
    }

    pub fn grayscale(&self) -> bool {
        self.grayscale
    }

    pub fn flip(&self) -> bool {
        self.flip
    }

    /// Coin counters 1/0 in bits 1/0.
    pub fn coin_counters(&self) -> u8 {
        self.coin_counters
    }

    pub fn tile_banks(&self) -> [u8; 8] {
        self.tile_banks
    }

    pub fn sprite_banks(&self) -> [u16; 16] {
        self.sprite_banks
    }

    pub fn irq_level(&self) -> u8 {
        self.irq_level
    }

    pub fn take_sound_command(&mut self) -> Option<u8> {
        self.sound_command.take()
    }

    pub fn work_ram(&self) -> &[u8] {
        &self.work_ram
    }

    pub fn tile_ram(&self) -> &[u8] {
        &self.tile_ram
    }

    pub fn text_ram(&self) -> &[u8] {
        &self.text_ram
    }

    pub fn sprite_ram(&self) -> &[u8] {
        &self.sprite_ram
    }

    pub fn palette_ram(&self) -> &[u8] {
        &self.palette_ram
    }

    fn ram(&self, device: System18Device) -> Option<&[u8]> {
        Some(match device {
            System18Device::WorkRam => &self.work_ram,
            System18Device::TileRam => &self.tile_ram,
            System18Device::TextRam => &self.text_ram,
            System18Device::SpriteRam => &self.sprite_ram,
            System18Device::PaletteRam => &self.palette_ram,
            _ => return None,
        })
    }

    fn ram_mut(&mut self, device: System18Device) -> Option<&mut Vec<u8>> {
        Some(match device {
            System18Device::WorkRam => &mut self.work_ram,
            System18Device::TileRam => &mut self.tile_ram,
            System18Device::TextRam => &mut self.text_ram,
            System18Device::SpriteRam => &mut self.sprite_ram,
            System18Device::PaletteRam => &mut self.palette_ram,
            _ => return None,
        })
    }

    fn rom_word(&self, offset: usize) -> u16 {
        match self.program_rom.get(offset..offset + 2) {
            Some(&[high, low]) => u16::from_be_bytes([high, low]),
            _ => OPEN_BUS_WORD,
        }
    }

    fn read_word(&self, address: u32) -> u16 {
        let address = address & ADDRESS_MASK & !1;
        let page = self.mapper.read_pages[System18Mapper::page(address)];
        let offset = page.offset(address);
        match page.target {
            Target::Registers => {
                let register = ((address >> 1) & 0x1f) as u8;
                let low = if register == 0x03 {
                    self.sound.from_sound()
                } else {
                    self.mapper
                        .read_register(register)
                        .unwrap_or(self.open_bus as u8)
                };
                0xff00 | u16::from(low)
            }
            Target::Rom => self.rom_word(offset),
            Target::Device(System18Device::MiscIo) => self.read_misc_io((offset >> 1) as u32),
            Target::Device(System18Device::Vdp) => {
                self.vdp
                    .borrow_mut()
                    .read(((offset >> 1) & 7) as u32, self.vpos, self.hpos)
            }
            Target::Device(device) => match self.ram(device) {
                Some(ram) => {
                    let offset = offset % ram.len();
                    u16::from_be_bytes([ram[offset], ram[offset + 1]])
                }
                None => self.open_bus,
            },
            Target::Unmapped | Target::Bank(_) => self.open_bus,
        }
    }

    fn read_misc_io(&self, offset: u32) -> u16 {
        match system18_misc_io_read(offset) {
            System18MiscIoRead::IoChip { offset } => {
                let value = self.io.read(offset, |port| self.io_inputs[port & 7]);
                system18_io_chip_read_word(value, self.open_bus)
            }
            System18MiscIoRead::SpecialPort { port } => {
                u16::from(self.special_ports[usize::from(port & 1)])
            }
            System18MiscIoRead::Custom { .. } => self.open_bus,
        }
    }

    fn write_word(&mut self, address: u32, data: u16, mem_mask: u16) {
        let address = address & ADDRESS_MASK & !1;
        let page = self.mapper.write_pages[System18Mapper::page(address)];
        if page.target != Target::Device(System18Device::WorkRam)
            && let Some(log) = self.write_log.as_mut()
        {
            log.push((address, data, mem_mask));
        }
        let offset = page.offset(address);
        match page.target {
            Target::Registers => {
                if mem_mask & 0x00ff != 0 {
                    let effect = self
                        .mapper
                        .write_register(((address >> 1) & 0x1f) as u8, data as u8);
                    self.apply_mapper_effect(effect);
                }
            }
            Target::Rom | Target::Unmapped => {}
            Target::Device(System18Device::MiscIo) => {
                self.write_misc_io((offset >> 1) as u32, data, mem_mask)
            }
            Target::Device(System18Device::Vdp) => {
                let vdp = self.vdp.get_mut();
                let _psg = vdp.write(((offset >> 1) & 7) as u32, data, mem_mask);
                if vdp.pending_68k_dma() {
                    let mut vdp = core::mem::take(self.vdp.get_mut());
                    vdp.run_pending_68k_dma(&mut |source| self.read_word(source));
                    *self.vdp.get_mut() = vdp;
                }
            }
            Target::Device(device) => {
                // `segaic16 textram_w`: page/scroll registers need immediate updates.
                let video = matches!(
                    device,
                    System18Device::TileRam
                        | System18Device::TextRam
                        | System18Device::SpriteRam
                        | System18Device::PaletteRam
                );
                if video {
                    self.note_video_ram_write();
                }
                if device == System18Device::TextRam
                    && offset % TEXT_RAM_BYTES >= TEXT_RAM_PARTIAL_OFFSET
                {
                    self.request_partial_update();
                }
                let mut undo = if video { self.video_undo.take() } else { None };
                if let Some(ram) = self.ram_mut(device) {
                    let offset = offset % ram.len();
                    let [high, low] = data.to_be_bytes();
                    if let Some(undo) = undo.as_mut() {
                        for (byte, lane) in [(offset, 0xff00), (offset + 1, 0x00ff)] {
                            if mem_mask & lane != 0 {
                                undo.push((device, byte, ram[byte]));
                            }
                        }
                    }
                    if mem_mask & 0xff00 != 0 {
                        ram[offset] = high;
                    }
                    if mem_mask & 0x00ff != 0 {
                        ram[offset + 1] = low;
                    }
                }
                if video {
                    self.video_undo = undo;
                }
            }
            Target::Bank(kind) => {
                let word = (offset >> 1) as u32;
                let effect = match kind {
                    System18RegionWrite::Bank5987 => system18_5987_bank_write(
                        word,
                        data,
                        mem_mask,
                        system18_tile_bank_count(self.tile_rom_bytes),
                        self.sprite_rom_bytes,
                    ),
                    System18RegionWrite::Bank837_7525 => {
                        system18_837_7525_bank_write(word, data, mem_mask)
                    }
                    _ => None,
                };
                match effect {
                    Some(System18BankWrite::Tile { index, bank }) => {
                        self.set_tile_banks(index, bank);
                    }
                    Some(System18BankWrite::SpritePair { first, banks }) => {
                        let first = usize::from(first & 0xe);
                        self.sprite_banks[first..first + 2].copy_from_slice(&banks);
                    }
                    None => {}
                }
            }
        }
    }

    fn write_misc_io(&mut self, offset: u32, data: u16, mem_mask: u16) {
        match system18_misc_io_write(offset, data, mem_mask) {
            System18MiscIoWrite::IoChip { offset, data } => {
                let mut outputs = Vec::new();
                self.io.write(offset, data, |output| outputs.push(output));
                for output in outputs {
                    self.apply_io_output(output);
                }
            }
            System18MiscIoWrite::VdpMixing { latch } => {
                if latch != self.vdp_mixing {
                    self.request_partial_update();
                }
                self.vdp_mixing = latch;
            }
            // No System 18 custom I/O device is wired yet.
            System18MiscIoWrite::Custom { .. } => {}
        }
    }

    /// `system18` 315-5296 output callbacks.
    fn apply_io_output(&mut self, output: Sega315_5296Output) {
        match output {
            // `misc_outputs_w`: grayscale on bit 6 clear, flip bit 5, coin counters bits 1/0.
            Sega315_5296Output::Port { port: 3, data } => {
                let (grayscale, flip) = (data & 0x40 == 0, data & 0x20 != 0);
                if (grayscale, flip) != (self.grayscale, self.flip) {
                    self.request_partial_update();
                }
                self.grayscale = grayscale;
                self.flip = flip;
                self.coin_counters = data & 0x03;
            }
            // `rom_5874_bank_w`.
            Sega315_5296Output::Port { port: 7, data } => {
                if matches!(
                    self.mapper.board,
                    System18RomBoard::Board171_5874 | System18RomBoard::Board171Shadow
                ) {
                    let banks = system18_5874_tile_banks(data);
                    if banks != self.tile_banks {
                        self.request_partial_update();
                    }
                    self.tile_banks = banks;
                }
            }
            Sega315_5296Output::Cnt { pin: 1, level } => {
                if level != self.display_enable {
                    self.request_partial_update();
                }
                self.display_enable = level;
            }
            Sega315_5296Output::Cnt { pin: 2, level } => {
                if level != self.vdp_enable {
                    self.request_partial_update();
                }
                self.vdp_enable = level;
            }
            _ => {}
        }
    }

    /// `tilemap_set_bank`.
    fn set_tile_banks(&mut self, index: u8, bank: u8) {
        let slot = usize::from(index & 7);
        if self.tile_banks[slot] != bank {
            self.request_partial_update();
        }
        self.tile_banks[slot] = bank;
    }

    fn apply_mapper_effect(&mut self, effect: MapperWriteEffect) {
        match effect {
            MapperWriteEffect::None => {}
            MapperWriteEffect::SoundCommand(data) => {
                self.sound_command = Some(data);
                if self.defer_sound_commands {
                    self.deferred_sound_command = Some(data);
                } else {
                    self.sound.write_command(data);
                }
            }
            MapperWriteEffect::HoldInterruptLevel(level) => self.irq_level = level,
            MapperWriteEffect::WriteWord { address, value } => {
                self.write_word(address, value, 0xffff)
            }
            MapperWriteEffect::ReadWord { address } => {
                let value = self.read_word(address);
                self.mapper.latch_read_word(value);
            }
        }
    }

    /// Encodes every mutable bus field in the System 18 `LGS18V01` layout.
    /// Program ROM bytes and derived page tables are not embedded.
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        FORMAT
            .encode_serde::<MAX_PAYLOAD_BYTES, _>(self)
            .map_err(|error| format!("System18 bus state encode failed: {error}"))
    }

    /// Validates a snapshot against the mounted media before replacing state.
    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > SYSTEM18_MAX_BUS_STATE_BYTES {
            return Err("System18 bus state exceeds size limit".into());
        }
        let mut candidate: Self = FORMAT
            .decode_serde::<MAX_PAYLOAD_BYTES, _>(bytes)
            .map_err(|error| format!("System18 bus state decode failed: {error}"))?;
        if candidate.mapper.board != self.mapper.board
            || candidate.mapper.program_rom_bytes != self.mapper.program_rom_bytes
            || candidate.tile_rom_bytes != self.tile_rom_bytes
            || candidate.sprite_rom_bytes != self.sprite_rom_bytes
            || candidate.sound_rom_bytes != self.sound_rom_bytes
        {
            return Err("System18 bus state media or ROM board mismatch".into());
        }
        if [
            (candidate.work_ram.len(), WORK_RAM_BYTES),
            (candidate.tile_ram.len(), TILE_RAM_BYTES),
            (candidate.text_ram.len(), TEXT_RAM_BYTES),
            (candidate.sprite_ram.len(), SPRITE_RAM_BYTES),
            (candidate.palette_ram.len(), PALETTE_RAM_BYTES),
        ]
        .iter()
        .any(|(len, expected)| len != expected)
            || !candidate.vdp.get_mut().memory_sizes_valid()
        {
            return Err("System18 bus state memory sizes mismatch".into());
        }
        candidate.program_rom = Arc::clone(&self.program_rom);
        match (&mut candidate.fd1094, &self.fd1094) {
            (Some(staged), Some(chip)) => staged.restore_media(chip),
            (None, None) => {}
            _ => return Err("System 18 CPU protection mismatch".into()),
        }
        candidate.sound.restore_rom(self.sound.rom())?;
        self.sound.validate_audio(&candidate.sound)?;
        candidate.mapper.update_mapping();
        *self = candidate;
        Ok(())
    }
}

impl M68kBus for System18MainBus {
    fn read8(&self, address: u32) -> Result<u8, String> {
        let [high, low] = self.read_word(address).to_be_bytes();
        Ok(if address & 1 == 0 { high } else { low })
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        Ok(self.read_word(address))
    }

    fn read_instruction16(&self, address: u32) -> Result<u16, String> {
        // Mask out mirror bits before sending the logical address and the
        // selected ROM word to the FD1094.
        let address = address & ADDRESS_MASK & !1;
        if let Some(chip) = &self.fd1094 {
            let page = self.mapper.read_pages[System18Mapper::page(address)];
            if page.target == Target::Rom {
                return Ok(chip.fetch_mapped(address & !page.mirror, page.offset(address) as u32));
            }
        }
        Ok(self.read_word(address))
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        let high = u32::from(self.read_word(address));
        let low = u32::from(self.read_word(address.wrapping_add(2)));
        Ok((high << 16) | low)
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        let data = u16::from_be_bytes([value, value]);
        let mem_mask = if address & 1 == 0 { 0xff00 } else { 0x00ff };
        self.write_word(address, data, mem_mask);
        Ok(())
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        self.write_word(address, value, 0xffff);
        Ok(())
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        self.write_word(address, (value >> 16) as u16, 0xffff);
        self.write_word(address.wrapping_add(2), value as u16, 0xffff);
        Ok(())
    }

    fn halt_requested(&self) -> bool {
        self.halted
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halted = halted;
    }

    fn raise_irq_pending(&mut self, _level: u8) {}
}

#[cfg(test)]
#[path = "system18_bus_tests.rs"]
mod tests;
