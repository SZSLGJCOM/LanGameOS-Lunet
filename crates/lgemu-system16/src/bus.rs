//! System 16A/16B main-CPU bus for the product execution probe.
//!
//! System 16A keeps its fixed decode (MAME `segas16a.cpp` has no memory
//! mapper). System 16B decodes every access through the 315-5195 mapper
//! ([`crate::mapper`]) exactly as MAME `system16b_map` hands the whole 24-bit
//! space to it.

use crate::fd1094::Fd1094;
use crate::i8751::{I8751, Mcs51Bus};
use crate::input::System16InputPorts;
use crate::mapper::{
    MappedDevice, MapperWriteEffect, PageTarget, SYSTEM16B_WORK_RAM_BYTES, Sega315_5195Mapper,
    Sega315_5195RomBoard,
};
use crate::math::{Sega315_5248Multiplier, Sega315_5250CompareTimer};
use crate::media::{
    System16BoardFamily, System16CustomIo, System16DipSwitches, System16McuSim,
    System16ProductMedia,
};
use crate::ppi::Ppi8255;
use crate::video::{VideoControl, VideoMemory};
use lgemu_m68k::M68kBus;
use std::sync::Arc;

/// System 16A tile RAM (MAME `segas16a.cpp` `tileram` 0x400000-0x407fff).
pub const SYSTEM16_TILE_RAM_BYTES: usize = 0x8_000;
/// System 16B tile RAM (MAME `system16b_map` `tileram` 0x300000-0x30ffff).
const SYSTEM16B_TILE_RAM_BYTES: usize = 0x1_0000;
pub const SYSTEM16_TEXT_RAM_BYTES: usize = 0x1_000;
pub const SYSTEM16_SPRITE_RAM_BYTES: usize = 0x800;
pub const SYSTEM16_PALETTE_RAM_BYTES: usize = 0x1_000;
pub const SYSTEM16_WORK_RAM_BYTES: usize = 0x4_000;
/// MAME `system16c_map` work RAM (`fantzn2x`).
const SYSTEM16C_WORK_RAM_BYTES_USIZE: usize = crate::mapper::SYSTEM16C_WORK_RAM_BYTES as usize;
const _: () = assert!(SYSTEM16B_WORK_RAM_BYTES as usize == SYSTEM16_WORK_RAM_BYTES);
/// Unmapped 16B reads outside the program view (MAME `unmap_value_high`).
const OPEN_BUS_BYTE: u8 = 0xff;
const OPEN_BUS_WORD: u16 = 0xffff;
/// 16A `standard_io_r` default: `return 0xffff`.
const SYSTEM16A_IO_UNMAPPED: u8 = 0xff;
/// High byte of an input or DIP word: MAME `ioport_port::read` leaves the
/// bits no `PORT_BIT` defines at 0, and the 8255 is an 8-bit device.
const IO_WORD_HIGH_BYTE: u8 = 0x00;

/// Sound-board input changes produced by the main board, in bus order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum SoundEvent {
    /// A command byte reaches the sound latch.
    LatchWrite(u8),
    /// System 16A: the Z80 NMI input level (PPI port C D7 low).
    NmiLine(bool),
}

/// Main-CPU bus: MAME's System 16A fixed map (`shinobi`), or the System 16B
/// 315-5195 mapped space (`altbeast`, `goldnaxe`).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct System16MainCpuBus {
    family: System16BoardFamily,
    /// MAME `TILEMAP_16B_ALT` attribute layout (`init_timescan_5358_small`).
    #[serde(default)]
    tilemap_16b_alt: bool,
    /// FD1094 opcode decryption (MAME `system16a/b_fd1094`).
    #[serde(default)]
    fd1094: Option<Fd1094>,
    /// FD1089 decrypted opcode view (restored from media, not saved).
    #[serde(skip)]
    fd1089_opcodes: Arc<[u8]>,
    #[serde(default)]
    custom_io: System16CustomIo,
    /// MAME `m_last_buttons1/2`: the last stance button held (`mjleague`).
    #[serde(default)]
    mjleague_stance: [u8; 2],
    /// MSM6253 shift register (`hwchamp`); `d0_r` shifts on every read.
    #[serde(default)]
    msm6253_shift: std::cell::Cell<u8>,
    // Rollback checkpoints share immutable media. All writable memory remains per bus.
    #[serde(skip)]
    program_rom: Arc<[u8]>,
    #[serde(skip)]
    tile_rom: Arc<[u8]>,
    #[serde(skip)]
    sprite_rom: Arc<[u8]>,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, SYSTEM16B_TILE_RAM_BYTES>"
    )]
    tile_ram: Vec<u8>,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, SYSTEM16_TEXT_RAM_BYTES>"
    )]
    text_ram: Vec<u8>,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, SYSTEM16_SPRITE_RAM_BYTES>"
    )]
    sprite_ram: Vec<u8>,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, SYSTEM16_PALETTE_RAM_BYTES>"
    )]
    palette_ram: Vec<u8>,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, SYSTEM16C_WORK_RAM_BYTES_USIZE>"
    )]
    work_ram: Vec<u8>,
    dip_switches: System16DipSwitches,
    /// Cabinet controls for the current frame (`standard_io` 0x1000).
    input_ports: System16InputPorts,
    /// System 16A 8255 PPI (sound latch, video control, scroll enables).
    ppi: Ppi8255,
    /// 16A PPI writes waiting for the sound CPU to catch up (MAME
    /// `standard_io_w` defers them through `synchronize`/`ppi_sync`).
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, (usize, u8), 1024>")]
    deferred_ppi_writes: Vec<(usize, u8)>,
    /// Last NMI level driven by PPI port C D7.
    sound_nmi_line: bool,
    /// Sound-board inputs not yet delivered, oldest first.
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, SoundEvent, 1024>")]
    sound_events: Vec<SoundEvent>,
    /// System 16B 315-5195 memory mapper (absent on System 16A).
    mapper: Option<Sega315_5195Mapper>,
    /// PC of the instruction being executed; MAME `open_bus_r` returns the
    /// program word there (the 68000 prefetch).
    open_bus_pc: u32,
    /// 16B `standard_io_w` offset 0 (flip, display enable, lamps, coin counters).
    system_control: u8,
    /// 16B tilemap bank registers (`rom_5704_bank_w` / `rom_5797_bank_math_w`);
    /// MAME `tilemap_init` starts them at `bank[i] = i`.
    tilemap_banks: [u8; 2],
    /// 171-5797 region 1 multiplier (`m_multiplier`).
    multiplier: Sega315_5248Multiplier,
    /// 171-5797 compare/timers: region 1 (`m_cmptimer_1`) and region 2
    /// (`m_cmptimer_2`, `unknown_rgn2_r/w`).
    compare_timers: [Sega315_5250CompareTimer; 2],
    /// Set while a register-5 word transfer runs, so a transfer that lands
    /// back on register 5 cannot recurse without bound.
    mapper_transfer_active: bool,
    halted: bool,
    /// 68000 interrupt inputs asserted with MAME `HOLD_LINE` (bit n = level n);
    /// each level releases when the CPU acknowledges it.
    held_main_irq_levels: u8,
    /// Intel 8751 protection MCU (`system16a_i8751` / `system16b_i8751`).
    #[serde(default)]
    mcu: Option<I8751>,
    #[serde(default)]
    mcu_sim: System16McuSim,
    /// 16A MCU port 1 (`m_mcu_control`): D3-D5 select the MOVX window.
    #[serde(default)]
    mcu_control: u8,
    /// 68000 IRQ level the 16A MCU holds with `ASSERT_LINE` (0 = none).
    #[serde(default)]
    mcu_main_irq_level: u8,
    /// 16A 68000 RESET line (MCU port 1 D6).
    #[serde(default)]
    mcu_main_reset: bool,
    /// The MCU released the 68000 RESET line; the probe reloads the vectors.
    #[serde(default)]
    mcu_main_reset_released: bool,
    /// 16A `mcu_control_w` D6 turns the display on until PPI port B is written.
    #[serde(default)]
    mcu_display_force: bool,
    /// 16B `spin_68k_w`: 68000 cycles still to idle.
    #[serde(default)]
    main_spin_cycles: u64,
}

/// MAME `spin_68k_w`: `spin_until_time(cycles_to_attotime(20000))`.
const MCU_MAIN_SPIN_CYCLES: u64 = 20_000;

impl System16MainCpuBus {
    pub fn from_media(media: &System16ProductMedia) -> Self {
        let program_rom = Arc::<[u8]>::from(media.program_rom.as_slice());
        let (tile_ram_bytes, mapper) = match media.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            System16BoardFamily::System16A => (SYSTEM16_TILE_RAM_BYTES, None),
            System16BoardFamily::System16B => (
                SYSTEM16B_TILE_RAM_BYTES,
                Some(
                    Sega315_5195Mapper::new(
                        Sega315_5195RomBoard::from_sound_banking(media.sound_banking),
                        media.program_rom.len(),
                    )
                    .with_system16c(media.extras.system16c),
                ),
            ),
        };
        Self {
            family: media.family,
            tilemap_16b_alt: media.tilemap_16b_alt,
            fd1094: (!media.fd1094_key.is_empty())
                .then(|| Fd1094::new(&media.fd1094_key, Arc::clone(&program_rom))),
            fd1089_opcodes: Arc::from(media.extras.fd1089_opcodes.as_slice()),
            custom_io: media.extras.custom_io,
            mjleague_stance: [0; 2],
            msm6253_shift: std::cell::Cell::new(0),
            program_rom,
            tile_rom: Arc::from(media.tile_rom.as_slice()),
            sprite_rom: Arc::from(media.sprite_rom.as_slice()),
            tile_ram: vec![0; tile_ram_bytes],
            text_ram: vec![0; SYSTEM16_TEXT_RAM_BYTES],
            sprite_ram: vec![0; SYSTEM16_SPRITE_RAM_BYTES],
            palette_ram: vec![0; SYSTEM16_PALETTE_RAM_BYTES],
            work_ram: vec![
                0;
                if media.extras.system16c {
                    SYSTEM16C_WORK_RAM_BYTES_USIZE
                } else {
                    SYSTEM16_WORK_RAM_BYTES
                }
            ],
            dip_switches: media.dip_switches,
            input_ports: System16InputPorts::default(),
            ppi: Ppi8255::default(),
            deferred_ppi_writes: Vec::new(),
            sound_nmi_line: false,
            sound_events: Vec::new(),
            mapper,
            open_bus_pc: 0,
            system_control: 0,
            tilemap_banks: [0, 1],
            multiplier: Sega315_5248Multiplier::default(),
            compare_timers: Default::default(),
            mapper_transfer_active: false,
            halted: false,
            held_main_irq_levels: 0,
            mcu: (!media.extras.i8751_program.is_empty()
                && media.extras.mcu_sim == System16McuSim::None)
                .then(|| I8751::new(media.extras.i8751_program.clone())),
            mcu_sim: media.extras.mcu_sim,
            mcu_control: 0,
            mcu_main_irq_level: 0,
            mcu_main_reset: false,
            mcu_main_reset_released: false,
            mcu_display_force: false,
            main_spin_cycles: 0,
        }
    }

    pub const fn family(&self) -> System16BoardFamily {
        self.family
    }

    /// Current DSW1 / DSW2 bytes as the 68000 reads them on the I/O window.
    pub const fn dip_switches(&self) -> System16DipSwitches {
        self.dip_switches
    }

    /// Replaces the cabinet DIP switch banks. The next I/O read observes the
    /// new values. Save-state already carries this field inside the bus
    /// runtime snapshot; this is not a new archive format.
    pub fn set_dip_switches(&mut self, switches: System16DipSwitches) {
        self.dip_switches = switches;
    }

    pub fn tile_rom(&self) -> &[u8] {
        &self.tile_rom
    }

    pub fn sprite_rom(&self) -> &[u8] {
        &self.sprite_rom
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

    pub fn program_rom_len(&self) -> usize {
        self.program_rom.len()
    }

    /// Latches this frame's cabinet controls.
    pub(crate) fn set_input_ports(&mut self, ports: System16InputPorts) {
        self.input_ports = ports;
        if self.custom_io == System16CustomIo::MjLeague {
            // `mjleague_custom_io_r` offset 2: the lowest held of BUTTON2-5
            // becomes the stance, otherwise the previous stance stays.
            for (stance, player) in self
                .mjleague_stance
                .iter_mut()
                .zip([ports.player1, ports.player2])
            {
                let buttons = Self::mjleague_buttons(player);
                if let Some(bit) = (0..4).find(|bit| buttons & (1 << bit) == 0) {
                    *stance = bit;
                }
            }
        }
    }

    /// MAME `BUTTONS1/2` (active low): BUTTON1 on D7, BUTTON2-5 on D0-D3.
    /// The cabinet's button 1/2/3 (player D1/D2/D0) drive BUTTON1/2/3.
    fn mjleague_buttons(player: u8) -> u8 {
        let button1 = (player >> 1) & 1;
        let button2 = (player >> 2) & 1;
        let button3 = player & 1;
        0x7c | (button1 << 7) | button2 | (button3 << 1)
    }

    /// Main-CPU writes that must wait until the sound CPU reaches their time.
    pub(crate) fn sound_sync_pending(&self) -> bool {
        !self.deferred_ppi_writes.is_empty() || !self.sound_events.is_empty()
    }

    /// Performs the deferred PPI writes (MAME `ppi_sync`) once the sound CPU
    /// has caught up, queueing their sound-latch and NMI effects.
    pub(crate) fn apply_deferred_ppi_writes(&mut self) {
        for (register, value) in std::mem::take(&mut self.deferred_ppi_writes) {
            if let Some(command) = self.ppi.write(register, value) {
                self.sound_events.push(SoundEvent::LatchWrite(command));
            }
            // Port B (`misc_control_w`) sets the display enable again.
            if register & 3 == 1 || (register & 3 == 3 && value & 0x80 != 0) {
                self.mcu_display_force = false;
            }
            self.update_sound_nmi_line();
        }
    }

    /// The Z80 read the 16A sound latch: MAME `sound_data_r` → `pc6_w`.
    pub(crate) fn acknowledge_sound_latch(&mut self) {
        if self.family == System16BoardFamily::System16A {
            self.ppi.acknowledge_port_a();
            self.update_sound_nmi_line();
        }
    }

    /// Sound-board inputs produced since the last drain, oldest first.
    pub(crate) fn drain_sound_events(&mut self) -> std::vec::Drain<'_, SoundEvent> {
        self.sound_events.drain(..)
    }

    /// `tilemap_sound_w`: NMI asserted while PPI port C D7 is low.
    fn update_sound_nmi_line(&mut self) {
        let asserted = self.ppi.port_c() & 0x80 == 0;
        if asserted != self.sound_nmi_line {
            self.sound_nmi_line = asserted;
            self.sound_events.push(SoundEvent::NmiLine(asserted));
        }
    }

    /// Last System 16B `standard_io_w` control byte (MAME `standard_io_w` offset 0).
    pub const fn system_control(&self) -> u8 {
        self.system_control
    }

    /// Display enable latch: 16A PPI port B D4, 16B `standard_io_w` D5.
    pub fn display_enabled(&self) -> bool {
        self.video_memory().control.display_enable
    }

    /// System 16B tilemap bank registers 0/1 (`tilemap_set_bank(0, n, data & 7)`).
    pub const fn tilemap_banks(&self) -> [u8; 2] {
        self.tilemap_banks
    }

    /// Video hardware view of board memory and control latches.
    pub(crate) fn video_memory(&self) -> VideoMemory<'_> {
        let control = match self.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            // PPI port B D4 display enable, D7 flip; port C D1/D2 are active-low
            // row/column scroll enables (`misc_control_w`, `tilemap_sound_w`).
            System16BoardFamily::System16A => VideoControl {
                display_enable: self.ppi.port_b() & 0x10 != 0 || self.mcu_display_force,
                flip: self.ppi.port_b() & 0x80 != 0,
                rowscroll: self.ppi.port_c() & 0x02 == 0,
                colscroll: self.ppi.port_c() & 0x04 == 0,
            },
            // `standard_io_w` offset 0: D5 display enable, D6 flip.
            System16BoardFamily::System16B => VideoControl {
                display_enable: self.system_control & 0x20 != 0,
                flip: self.system_control & 0x40 != 0,
                rowscroll: false,
                colscroll: false,
            },
        };
        VideoMemory {
            family: self.family,
            tile_rom: &self.tile_rom,
            sprite_rom: &self.sprite_rom,
            tile_ram: &self.tile_ram,
            text_ram: &self.text_ram,
            sprite_ram: &self.sprite_ram,
            palette_ram: &self.palette_ram,
            control,
            tile_banks: self.tilemap_banks,
            tilemap_16b_alt: self.tilemap_16b_alt,
        }
    }

    /// Machine reset of board devices: the 16B mapper returns to its boot map,
    /// the 171-5797 math chips clear, and every 68000 interrupt input is released.
    pub(crate) fn reset_board(&mut self) {
        if let Some(fd1094) = &self.fd1094 {
            fd1094.reset();
        }
        if let Some(mapper) = self.mapper.as_mut() {
            mapper.reset();
        }
        self.multiplier.reset();
        self.deferred_ppi_writes.clear();
        self.sound_events.clear();
        if self.family == System16BoardFamily::System16A {
            // MAME `i8255_device::device_reset`: `set_mode(0x9b)` drives the
            // floating port A (0) into the sound latch and port C low.
            let command = self.ppi.reset();
            self.sound_events.push(SoundEvent::LatchWrite(command));
            self.sound_nmi_line = false;
            self.update_sound_nmi_line();
        }
        for timer in &mut self.compare_timers {
            timer.reset();
        }
        self.held_main_irq_levels = 0;
        self.reset_mcu();
    }

    /// Records the PC of the next instruction for open-bus reads.
    pub(crate) fn set_open_bus_pc(&mut self, pc: u32) {
        self.open_bus_pc = pc;
    }

    /// 315-5195 register 2 holding the 68000 in reset.
    pub(crate) fn main_cpu_reset_asserted(&self) -> bool {
        self.mapper
            .as_ref()
            .is_some_and(Sega315_5195Mapper::main_cpu_reset_asserted)
            || self.mcu_main_reset
    }

    /// Asserts a 68000 interrupt level with MAME `HOLD_LINE` semantics
    /// (`irq4_line_hold` for VBLANK).
    pub(crate) fn hold_main_irq(&mut self, level: u8) {
        self.held_main_irq_levels |= 1 << (level & 7);
    }

    /// Highest held 68000 interrupt level (the 68000 IPL encoder priority).
    pub(crate) fn pending_main_irq(&self) -> Option<u8> {
        let mcu_level = if self.mcu_main_irq_level != 0 {
            1 << self.mcu_main_irq_level
        } else {
            0
        };
        let levels = (self.held_main_irq_levels | mcu_level) & 0xfe;
        (levels != 0).then(|| 7 - levels.leading_zeros() as u8)
    }

    /// The 68000 executed STOP and waits for an interrupt (`halt_requested`).
    pub(crate) fn main_cpu_stopped(&self) -> bool {
        self.halted
    }

    /// The 68000 took `level`: its `HOLD_LINE` releases.
    pub(crate) fn acknowledge_main_irq(&mut self, level: u8) {
        if let Some(fd1094) = &self.fd1094 {
            fd1094.acknowledge_interrupt();
        }
        self.held_main_irq_levels &= !(1 << (level & 7));
    }

    fn map_work_offset(address: u32) -> Option<usize> {
        let offset = if (0x00c7_0000..=0x00c7_3fff).contains(&address) {
            (address - 0x00c7_0000) as usize
        } else if (0x00ff_c000..=0x00ff_ffff).contains(&address) {
            (address - 0x00ff_c000) as usize
        } else {
            return None;
        };
        if offset < SYSTEM16_WORK_RAM_BYTES {
            Some(offset)
        } else {
            None
        }
    }

    fn read_program8(&self, address: u32) -> Option<u8> {
        let address = address & 0x00ff_ffff;
        if (address as usize) < self.program_rom.len() {
            return Some(self.program_rom[address as usize]);
        }
        // System 16A mirrors the low program window through bit 0x380000.
        let mirrored = address & !0x0038_0000;
        if (mirrored as usize) < self.program_rom.len() {
            Some(self.program_rom[mirrored as usize])
        } else {
            None
        }
    }

    /// MAME `segas16a_state::standard_io_r`: 0x0000 the 8255 PPI at word
    /// `offset & 3`, 0x1000 the controls (`sysports[offset & 3]`), 0x2000 the
    /// DIP switches (even word DSW1, odd DSW2), all on the low data byte with
    /// a 0 high byte; 0x3000 reads 0xffff.
    fn read_io8(&self, address: u32) -> u8 {
        let offset = Self::system16a_io_offset(address);
        let low_byte = address & 1 == 1;
        match offset & 0x3000 {
            0x0000 if low_byte => self.ppi.read(offset >> 1),
            0x1000 if low_byte => self.read_system16a_ports(offset >> 1),
            0x2000 if low_byte => {
                if offset & 2 == 0 {
                    self.dip_switches.dsw1
                } else {
                    self.dip_switches.dsw2
                }
            }
            0x0000..=0x2000 => IO_WORD_HIGH_BYTE,
            _ => SYSTEM16A_IO_UNMAPPED,
        }
    }

    /// `sysports[offset & 3]` through the game's `m_custom_io_r`.
    fn read_system16a_ports(&self, word: usize) -> u8 {
        match self.custom_io {
            // MAME `mjleague_custom_io_r`; trackballs read 0 and the bat
            // sticks 0x80 while the product has no analog input.
            System16CustomIo::MjLeague => {
                let ports = &self.input_ports;
                let batting = self.ppi.port_b() & 4 != 0;
                match word & 3 {
                    0 => ports.service & 0x3f,
                    1 => Self::mjleague_buttons(ports.player1) & 0x80,
                    2 if batting => (0x80 >> 4) | (0x80 & 0xf0),
                    2 => self.mjleague_stance[0] | (self.mjleague_stance[1] << 4),
                    _ => Self::mjleague_buttons(ports.player2) & 0x80,
                }
            }
            System16CustomIo::Standard
            | System16CustomIo::ExcitingLeague
            | System16CustomIo::Dunkshot
            | System16CustomIo::Sjryuko
            | System16CustomIo::Hwchamp => self.input_ports.port(word),
            // MAME `sdi_custom_io_r` and `INPUT_PORTS_START( sdi )`: P1/P2 are
            // the trackballs (at rest 0x00), `SERVICE` D6/D7 the fire buttons and
            // `UNUSED` the two aiming joysticks (down, up, right, left).
            System16CustomIo::Sdi => {
                let ports = &self.input_ports;
                let stick = |p: u8| (p >> 4) & 0x0f;
                match word & 3 {
                    0 => {
                        (ports.service & 0x3f)
                            | ((ports.player1 & 2) << 5)
                            | ((ports.player2 & 2) << 6)
                    }
                    2 => stick(ports.player1) | (stick(ports.player2) << 4),
                    _ => 0x00,
                }
            }
        }
    }

    /// MAME `segas16a_state::standard_io_w`: low-byte writes to 0x0000-0x0fff
    /// reach the 8255 PPI at word `offset & 3` after the sound CPU catches up
    /// (`synchronize(ppi_sync)`), so the execution probe applies them.
    fn write_io8(&mut self, address: u32, value: u8) {
        let offset = Self::system16a_io_offset(address);
        if offset & 0x3000 == 0 && address & 1 == 1 {
            self.deferred_ppi_writes.push((offset >> 1, value));
        }
    }

    /// MAME `system16a_map`: misc I/O at 0xc40000-0xc43fff, `mirror(0x39c000)`.
    fn in_io_window(address: u32) -> bool {
        (address & 0x00ff_ffff & !0x0039_c000) & !0x3fff == 0x00c4_0000
    }

    fn system16a_io_offset(address: u32) -> usize {
        (address & 0x3fff) as usize
    }

    fn read8_inner(&self, address: u32) -> u8 {
        let address = address & 0x00ff_ffff;
        if let Some(mapper) = self.mapper.as_ref() {
            return self.read_mapped8(mapper, address);
        }
        if let Some(byte) = self.read_program8(address) {
            return byte;
        }
        if (0x0040_0000..=0x0040_7fff).contains(&address) {
            return self.tile_ram[(address - 0x0040_0000) as usize];
        }
        if (0x0041_0000..=0x0041_0fff).contains(&address) {
            return self.text_ram[(address - 0x0041_0000) as usize];
        }
        if (0x0044_0000..=0x0044_07ff).contains(&address) {
            return self.sprite_ram[(address - 0x0044_0000) as usize];
        }
        if (0x0084_0000..=0x0084_0fff).contains(&address) {
            return self.palette_ram[(address - 0x0084_0000) as usize];
        }
        if let Some(offset) = Self::map_work_offset(address) {
            return self.work_ram[offset];
        }
        if Self::in_io_window(address) {
            return self.read_io8(address);
        }
        0xff
    }

    fn write8_inner(&mut self, address: u32, value: u8) {
        let address = address & 0x00ff_ffff;
        if let Some(target) = self
            .mapper
            .as_ref()
            .map(|mapper| mapper.write_target(address))
        {
            self.write_mapped8(target, address, value);
            return;
        }
        if (address as usize) < self.program_rom.len() {
            return;
        }
        if (0x0040_0000..=0x0040_7fff).contains(&address) {
            self.tile_ram[(address - 0x0040_0000) as usize] = value;
            return;
        }
        if (0x0041_0000..=0x0041_0fff).contains(&address) {
            self.text_ram[(address - 0x0041_0000) as usize] = value;
            return;
        }
        if (0x0044_0000..=0x0044_07ff).contains(&address) {
            self.sprite_ram[(address - 0x0044_0000) as usize] = value;
            return;
        }
        if (0x0084_0000..=0x0084_0fff).contains(&address) {
            self.palette_ram[(address - 0x0084_0000) as usize] = value;
            return;
        }
        if let Some(offset) = Self::map_work_offset(address) {
            self.work_ram[offset] = value;
            return;
        }
        if Self::in_io_window(address) {
            self.write_io8(address, value);
        }
    }

    /// Byte of a RAM or ROM target; `None` for handler devices.
    fn memory8(&self, target: PageTarget, address: u32) -> Option<u8> {
        let offset = target.offset(address);
        let memory: &[u8] = match target.device {
            MappedDevice::ProgramRom => &self.program_rom,
            MappedDevice::WorkRam => &self.work_ram,
            MappedDevice::TileRam => &self.tile_ram,
            MappedDevice::TextRam => &self.text_ram,
            MappedDevice::SpriteRam => &self.sprite_ram,
            MappedDevice::PaletteRam => &self.palette_ram,
            _ => return None,
        };
        Some(memory.get(offset).copied().unwrap_or(OPEN_BUS_BYTE))
    }

    /// MAME `sega_315_5195_mapper_device::open_bus_r`: the word at the current
    /// PC, or 0xffff when that is not plain memory (MAME's recursion guard).
    fn open_bus_word(&self) -> u16 {
        let Some(mapper) = self.mapper.as_ref() else {
            return OPEN_BUS_WORD;
        };
        let pc = self.open_bus_pc & 0x00ff_fffe;
        let high = self.memory8(mapper.read_target(pc), pc);
        let low = self.memory8(mapper.read_target(pc | 1), pc | 1);
        match (high, low) {
            (Some(high), Some(low)) => u16::from_be_bytes([high, low]),
            _ => OPEN_BUS_WORD,
        }
    }

    fn open_bus_byte(&self, address: u32) -> u8 {
        let [high, low] = self.open_bus_word().to_be_bytes();
        if address & 1 == 0 { high } else { low }
    }

    fn read_mapped8(&self, mapper: &Sega315_5195Mapper, address: u32) -> u8 {
        let target = mapper.read_target(address);
        if let Some(byte) = self.memory8(target, address) {
            return byte;
        }
        match target.device {
            // The mapper sits on the low data byte (`umask16(0x00ff)`); the
            // high byte reads the map's `unmap_value_high`.
            MappedDevice::Registers if address & 1 == 0 => OPEN_BUS_BYTE,
            MappedDevice::Registers => mapper
                .read_register(Sega315_5195Mapper::register_index(address))
                .unwrap_or_else(|| self.open_bus_byte(address)),
            MappedDevice::StandardIo => self.read_standard_io8(target.offset(address), address),
            MappedDevice::MathAndTileBank | MappedDevice::CompareTimer => {
                let [high, low] = self.read_math16(target, address).to_be_bytes();
                if address & 1 == 0 { high } else { low }
            }
            _ => self.open_bus_byte(address),
        }
    }

    /// MAME `rom_5797_bank_math_r` (word 0x0000 multiplier, 0x0800 compare
    /// timer 1, otherwise open bus) and `unknown_rgn2_r` (compare timer 2).
    fn read_math16(&self, target: PageTarget, address: u32) -> u16 {
        let offset = target.offset(address) >> 1;
        if target.device == MappedDevice::CompareTimer {
            return self.compare_timers[1].read(offset);
        }
        match offset & 0x1800 {
            0x0000 => self.multiplier.read(offset),
            0x0800 => self.compare_timers[0].read(offset),
            _ => self.open_bus_word(),
        }
    }

    /// MAME `rom_5797_bank_math_w` (word 0x0000 multiplier, 0x0800 compare
    /// timer 1, 0x1000 tile banks on the low byte) and `unknown_rgn2_w`.
    /// The chips are 16-bit devices, so a 68000 word write lands once with
    /// `mem_mask` 0xffff and runs a compare once.
    fn write_math16(&mut self, target: PageTarget, address: u32, data: u16, mem_mask: u16) {
        let offset = target.offset(address) >> 1;
        if target.device == MappedDevice::CompareTimer {
            self.compare_timers[1].write(offset, data, mem_mask);
            return;
        }
        match offset & 0x1800 {
            0x0000 => self.multiplier.write(offset, data, mem_mask),
            0x0800 => self.compare_timers[0].write(offset, data, mem_mask),
            0x1000 if mem_mask & 0x00ff != 0 => self.tilemap_banks[offset & 1] = (data & 7) as u8,
            _ => {}
        }
    }

    /// Write target when `address` reaches a 171-5797 math chip.
    fn math_write_target(&self, address: u32) -> Option<PageTarget> {
        let target = self.mapper.as_ref()?.write_target(address & 0x00ff_ffff);
        matches!(
            target.device,
            MappedDevice::MathAndTileBank | MappedDevice::CompareTimer
        )
        .then_some(target)
    }

    /// MAME `segas16b_state::standard_io_r`: 0x1000 the controls
    /// (`sysports[offset & 3]`), 0x2000 the DIP switches (even word DSW2, odd
    /// word DSW1), on the low data byte with a 0 high byte; otherwise the
    /// mapper's open bus.
    fn read_standard_io8(&self, offset: usize, address: u32) -> u8 {
        let low_byte = address & 1 == 1;
        match self.custom_io {
            // MAME `dunkshot_custom_io_r`: `ANALOGXn/ANALOGYn << 4`, at rest 0.
            System16CustomIo::Dunkshot if offset & 0x3000 == 0x3000 => return 0x00,
            // MAME `hwchamp_custom_io_r`: 0x3020 MSM6253 `d0_r` (open bus
            // above D0), 0x3030 the handle limits (at rest 0x80 -> 0xf0).
            System16CustomIo::Hwchamp if offset & 0x3000 == 0x3000 => match offset & 0x30 {
                0x20 if low_byte => {
                    let shift = self.msm6253_shift.get();
                    self.msm6253_shift.set(shift << 1);
                    return 0xfe | (shift >> 7);
                }
                0x20 => return 0xff,
                0x30 => return if low_byte { 0xf0 } else { 0x00 },
                _ => {}
            },
            // MAME `sjryuko_custom_io_r`: words 1 and 2 of 0x1000 read 0xff
            // while no mahjong key is held.
            System16CustomIo::Sjryuko
                if offset & 0x3000 == 0x1000 && matches!((offset >> 1) & 3, 1 | 2) =>
            {
                return 0xff;
            }
            _ => {}
        }
        if self.custom_io == System16CustomIo::ExcitingLeague {
            let ports = &self.input_ports;
            // Player bits D1 button 1, D2 button 2, D0 button 3 map to
            // CHANGE (D1), SELECT (D2) and CHASE (D0).
            match offset & 0x3000 {
                0x3000 => return 0x00,
                0x1000 if low_byte => match (offset >> 1) & 3 {
                    1 | 3 => return 0xff,
                    2 => return (ports.player1 & 0x07) | ((ports.player2 & 0x07) << 4) | 0x88,
                    _ => {}
                },
                _ => {}
            }
        }
        match offset & 0x3000 {
            0x1000 if low_byte => self.input_ports.port(offset >> 1),
            0x2000 if low_byte => {
                if offset & 2 == 0 {
                    self.dip_switches.dsw2
                } else {
                    self.dip_switches.dsw1
                }
            }
            0x1000 | 0x2000 => IO_WORD_HIGH_BYTE,
            _ => self.open_bus_byte(address),
        }
    }

    fn write_mapped8(&mut self, target: PageTarget, address: u32, value: u8) {
        let offset = target.offset(address);
        let low_byte = address & 1 == 1;
        let memory = match target.device {
            MappedDevice::Registers => {
                if low_byte {
                    self.write_mapper_register(address, value);
                }
                return;
            }
            MappedDevice::Unmapped | MappedDevice::ProgramRom => return,
            MappedDevice::StandardIo => {
                // `standard_io_w` offset 0 uses the low data byte; an even-byte
                // write presents 0 there.
                if offset & 0x3000 == 0 {
                    self.system_control = if low_byte { value } else { 0 };
                }
                // MAME `hwchamp_custom_io_w` 0x3020: `m_adc->address_w(offset & 3)`
                // loads the channel (MONITOR, RIGHT, LEFT, unassigned 0xff).
                if self.custom_io == System16CustomIo::Hwchamp && offset & 0x3030 == 0x3020 {
                    let channel = [0x80, 0x20, 0x20, 0xff][(offset >> 1) & 3];
                    self.msm6253_shift.set(channel);
                }
                return;
            }
            MappedDevice::TileBankRegister => {
                if low_byte {
                    self.tilemap_banks[(offset >> 1) & 1] = value & 7;
                }
                return;
            }
            MappedDevice::MathAndTileBank | MappedDevice::CompareTimer => {
                // A byte write drives its lane of the 16-bit data bus.
                let (data, mem_mask) = if low_byte {
                    (u16::from(value), 0x00ff)
                } else {
                    (u16::from(value) << 8, 0xff00)
                };
                self.write_math16(target, address, data, mem_mask);
                return;
            }
            MappedDevice::WorkRam => &mut self.work_ram,
            MappedDevice::TileRam => &mut self.tile_ram,
            MappedDevice::TextRam => &mut self.text_ram,
            MappedDevice::SpriteRam => &mut self.sprite_ram,
            MappedDevice::PaletteRam => &mut self.palette_ram,
        };
        if let Some(byte) = memory.get_mut(offset) {
            *byte = value;
        }
    }

    fn write_mapper_register(&mut self, address: u32, value: u8) {
        self.write_mapper_register_index(Sega315_5195Mapper::register_index(address), value);
    }

    fn write_mapper_register_index(&mut self, register: u8, value: u8) {
        let reset_before = self.main_cpu_reset_asserted();
        self.apply_mapper_register_write(register, value);
        if self.mcu.is_some() && reset_before && !self.main_cpu_reset_asserted() {
            self.mcu_main_reset_released = true;
        }
    }

    fn apply_mapper_register_write(&mut self, register: u8, value: u8) {
        let Some(mapper) = self.mapper.as_mut() else {
            return;
        };
        match mapper.write_register(register, value) {
            MapperWriteEffect::None => {}
            // `write_to_sound` runs after `synchronize`: the probe catches the
            // sound CPU up before delivering the event.
            MapperWriteEffect::SoundCommand(command) => {
                self.sound_events.push(SoundEvent::LatchWrite(command));
            }
            MapperWriteEffect::HoldInterruptLevel(level) => self.held_main_irq_levels = 1 << level,
            MapperWriteEffect::WriteWord { .. } | MapperWriteEffect::ReadWord { .. }
                if self.mapper_transfer_active => {}
            MapperWriteEffect::WriteWord { address, value } => {
                self.mapper_transfer_active = true;
                self.write8_inner(address, (value >> 8) as u8);
                self.write8_inner(address | 1, value as u8);
                self.mapper_transfer_active = false;
            }
            MapperWriteEffect::ReadWord { address } => {
                let value =
                    u16::from_be_bytes([self.read8_inner(address), self.read8_inner(address | 1)]);
                if let Some(mapper) = self.mapper.as_mut() {
                    mapper.latch_read_word(value);
                }
            }
        }
    }
}

impl M68kBus for System16MainCpuBus {
    fn read8(&self, address: u32) -> Result<u8, String> {
        Ok(self.read8_inner(address))
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        let high = u16::from(self.read8_inner(address));
        let low = u16::from(self.read8_inner(address.wrapping_add(1)));
        Ok((high << 8) | low)
    }

    /// FD1094 boards fetch the instruction stream from MAME's decrypted
    /// opcode space; data reads keep seeing the encrypted ROM.
    fn read_instruction16(&self, address: u32) -> Result<u16, String> {
        match &self.fd1094 {
            Some(fd1094) => Ok(fd1094.fetch(address)),
            // MAME `fd1089_base_device::decrypted_opcodes_map`: 0x00000-0xfffff.
            None if !self.fd1089_opcodes.is_empty() => {
                let offset = (address & 0x00ff_fffe) as usize;
                Ok(
                    if offset < 0x10_0000 && offset + 1 < self.fd1089_opcodes.len() {
                        u16::from_be_bytes([
                            self.fd1089_opcodes[offset],
                            self.fd1089_opcodes[offset + 1],
                        ])
                    } else {
                        0
                    },
                )
            }
            None => self.read16(address),
        }
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        let high = u32::from(self.read16(address)?);
        let low = u32::from(self.read16(address.wrapping_add(2))?);
        Ok((high << 16) | low)
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        self.write8_inner(address, value);
        Ok(())
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        if let Some(target) = self.math_write_target(address) {
            self.write_math16(target, address & 0x00ff_ffff, value, 0xffff);
            return Ok(());
        }
        self.write8_inner(address, (value >> 8) as u8);
        self.write8_inner(address.wrapping_add(1), value as u8);
        Ok(())
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        self.write16(address, (value >> 16) as u16)?;
        self.write16(address.wrapping_add(2), value as u16)?;
        Ok(())
    }

    fn halt_requested(&self) -> bool {
        self.halted
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halted = halted;
    }

    fn raise_irq_pending(&mut self, _level: u8) {
        // System 16 probe does not yet model interrupt controller state.
    }
}

impl System16MainCpuBus {
    /// Open-bus word: MAME's 16B prefetch value, 0xffff on System 16A.
    pub fn read_open_bus_word(&self) -> u16 {
        self.open_bus_word()
    }
}

#[path = "bus_state.rs"]
mod state;

impl System16MainCpuBus {
    pub(crate) const fn has_mcu(&self) -> bool {
        self.mcu.is_some()
    }

    /// MCU reset (with the board): ports drive 0xff, then MAME
    /// `machine_reset` clears `m_mcu_control`.
    pub(crate) fn reset_mcu(&mut self) {
        self.mcu_main_reset = false;
        self.mcu_main_reset_released = false;
        self.mcu_main_irq_level = 0;
        self.mcu_display_force = false;
        self.main_spin_cycles = 0;
        if let Some(mut mcu) = self.mcu.take() {
            mcu.reset(self);
            self.mcu = Some(mcu);
        }
        // The reset write to port 1 stays in effect: on 16B it is `spin_68k_w`,
        // which keeps the 68000 idle while the MCU programs the mapper.
        self.mcu_control = 0;
        self.mcu_main_reset_released = false;
    }

    /// Screen VBLANK to the MCU INT0 line.
    pub(crate) fn set_mcu_vblank(&mut self, asserted: bool) {
        if let Some(mcu) = self.mcu.as_mut() {
            mcu.set_int_line(0, asserted);
        }
    }

    /// Runs the MCU for `cycles` machine cycles (8 MHz / 12).
    pub(crate) fn run_mcu(&mut self, cycles: i64) {
        let Some(mut mcu) = self.mcu.take() else {
            return;
        };
        if self.family == System16BoardFamily::System16A {
            // PPI port B D6 drives /INT1.
            mcu.set_int_line(1, self.ppi.port_b() & 0x40 == 0);
        }
        mcu.run(cycles, self);
        self.mcu = Some(mcu);
    }

    /// Idle cycles `spin_68k_w` asked for, up to `limit`.
    pub(crate) fn consume_main_spin(&mut self, limit: u64) -> u64 {
        let spent = self.main_spin_cycles.min(limit);
        self.main_spin_cycles -= spent;
        spent
    }

    pub(crate) fn take_main_cpu_reset_release(&mut self) -> bool {
        std::mem::take(&mut self.mcu_main_reset_released)
    }

    fn work_word(&self, offset: usize) -> u16 {
        u16::from_be_bytes([self.work_ram[offset], self.work_ram[offset + 1]])
    }

    fn set_work_word(&mut self, offset: usize, value: u16) {
        self.work_ram[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
    }

    /// MAME `wb3_i8751_sim` / `tturf_i8751_sim` (the IRQ4 hold stays with the
    /// probe's VBLANK).
    pub(crate) fn run_mcu_vblank_sim(&mut self) {
        match self.mcu_sim {
            System16McuSim::None => {}
            System16McuSim::Wb3 => {
                let temp = self.work_word(0x0008);
                if temp & 0x00ff != 0 {
                    self.write_mapper_register_index(0x03, (temp >> 8) as u8);
                    self.set_work_word(0x0008, temp & 0xff00);
                }
            }
            System16McuSim::ToughTurf => {
                let temp = self.work_word(0x01d0);
                if temp & 0xff00 != 0 {
                    self.write_mapper_register_index(0x03, temp as u8);
                    self.set_work_word(0x01d0, temp & 0x00ff);
                }
                let ports = self.input_ports;
                self.set_work_word(0x01e6, u16::from(ports.service) << 8);
                self.set_work_word(0x01e8, u16::from(ports.player1) << 8);
                self.set_work_word(0x01ea, u16::from(ports.player2) << 8);
            }
        }
    }

    /// 16A `mcu_control_w`.
    fn mcu_control_w(&mut self, data: u8) {
        let reset = data & 0x40 != 0;
        if self.mcu_main_reset && !reset {
            self.mcu_main_reset_released = true;
        }
        self.mcu_main_reset = reset;
        self.mcu_main_irq_level = !data & 7;
        if reset {
            self.mcu_display_force = true;
        }
        self.mcu_control = data;
    }

    /// 16A `mcu_data_r`: MOVX reads into the 68000 space.
    fn mcu_16a_read(&mut self, offset: u16) -> u8 {
        let offset = u32::from(offset);
        match (self.mcu_control >> 3) & 7 {
            0 if offset < 0x3fff => 0xff,
            0 if (0x4000..0x8000).contains(&offset) => {
                self.read8_inner(0x00c7_0001 ^ (offset & 0x3fff))
            }
            0 if (0x8000..0xc000).contains(&offset) => {
                self.read8_inner(0x00c4_0001 ^ (offset & 0x3fff))
            }
            1 if offset < 0x8000 => self.read8_inner(0x0040_0001 ^ (offset & 0x7fff)),
            1 if offset < 0x9000 => self.read8_inner(0x0041_0001 ^ (offset & 0x0fff)),
            3 => self.read8_inner(0x0084_0001 ^ offset),
            // `memregion("maincpu")->base()` holds host-order (little-endian) words.
            mode @ 5..=7 => {
                let index = ((u32::from(mode) - 5) * 0x1_0000 + offset) as usize;
                self.program_rom.get(index ^ 1).copied().unwrap_or(0)
            }
            _ => 0xff,
        }
    }

    /// 16A `mcu_data_w`.
    fn mcu_16a_write(&mut self, offset: u16, value: u8) {
        let offset = u32::from(offset);
        match (self.mcu_control >> 3) & 7 {
            0 if (0x4000..0x8000).contains(&offset) => {
                self.write8_inner(0x00c7_0001 ^ (offset & 0x3fff), value)
            }
            0 if (0x8000..0xc000).contains(&offset) => {
                self.write8_inner(0x00c4_0001 ^ (offset & 0x3fff), value)
            }
            1 if offset < 0x8000 => self.write8_inner(0x0040_0001 ^ (offset & 0x7fff), value),
            1 if offset < 0x9000 => self.write8_inner(0x0041_0001 ^ (offset & 0x0fff), value),
            3 => self.write8_inner(0x0084_0001 ^ offset, value),
            _ => {}
        }
    }
}

impl Mcs51Bus for System16MainCpuBus {
    fn port_in(&mut self, port: usize) -> u8 {
        match (self.family, port) {
            // `port_in_cb<1>().set_ioport("SERVICE")`.
            (System16BoardFamily::System16B, 1) => self.input_ports.service,
            _ => 0xff,
        }
    }

    fn port_out(&mut self, port: usize, value: u8) {
        if port != 1 {
            return;
        }
        match self.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            System16BoardFamily::System16A => self.mcu_control_w(value),
            System16BoardFamily::System16B => self.main_spin_cycles = MCU_MAIN_SPIN_CYCLES,
        }
    }

    fn movx_read(&mut self, address: u16) -> u8 {
        match self.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            System16BoardFamily::System16A => self.mcu_16a_read(address),
            // `mcu_data_map`: global mask 0xff, mapper at 0x00-0x1f, rest high.
            System16BoardFamily::System16B => {
                let register = (address & 0xff) as u8;
                if register < 0x20 {
                    self.mapper
                        .as_ref()
                        .and_then(|mapper| mapper.read_register(register))
                        .unwrap_or(0xff)
                } else {
                    0xff
                }
            }
        }
    }

    fn movx_write(&mut self, address: u16, value: u8) {
        match self.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            System16BoardFamily::System16A => self.mcu_16a_write(address, value),
            System16BoardFamily::System16B => {
                let register = (address & 0xff) as u8;
                if register < 0x20 {
                    self.write_mapper_register_index(register, value);
                }
            }
        }
    }
}
