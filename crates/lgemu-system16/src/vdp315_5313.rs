//! Sega 315-5313 VDP (MAME `sega315_5313_device`, devices/video/315_5313.cpp) as the
//! System 18 configures it (`segas18.cpp`: NTSC, `set_alt_timing(1)`, `set_use_cram(1)`,
//! `set_pal_write_base(0x1000)`).
//!
//! Implemented: the register / two-word command control port, VRAM / CRAM / VSRAM data
//! port access with auto-increment, the internal sprite attribute table copy, VRAM fill
//! (DMA type 2), VRAM copy (DMA type 3), the status word and the HV counter. With alternate timing the HV counter
//! uses the screen's raster position, which the caller passes in.
//!
//! 68000 DMA (types 0/1) is latched on the control write and run by the caller with a
//! 68000 read callback; VINT/HINT/sound IRQ timing follows the alternate-timing scanline
//! callback (see `vdp315_5313_timing.rs`).
//!
//! The video processor renders a non-interlaced, mode 5 overlay for the
//! System 18 mixer. Undefined reads are deterministic for rollback.

const VRAM_WORDS: usize = 0x8000;
const TOTAL_SCANLINES: i32 = 262;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sega315_5313 {
    regs: [u8; 32],
    vram: Vec<u16>,
    #[serde(with = "words64")]
    cram: [u16; 64],
    #[serde(with = "words64")]
    vsram: [u16; 64],
    /// MAME `m_internal_sprite_attribute_table` (0x400 bytes).
    sprite_table: Vec<u16>,
    /// MAME `m_palette_lookup`: CRAM folded to 9-bit BBBGGGRRR.
    #[serde(with = "words64")]
    palette_lookup: [u16; 64],
    command_pending: bool,
    command_part1: u16,
    command_part2: u16,
    code: u8,
    address: u16,
    fill_pending: bool,
    fill_length: u16,
    vblank_flag: bool,
    irq6_pending: bool,
    sprite_collision: bool,
    irq4_pending: bool,
    /// MAME `m_irq4counter`.
    irq4_counter: i32,
    /// MAME `m_imode` (reg 0x0c interlace bits, latched at end of frame).
    imode: u8,
    imode_odd_frame: bool,
    total_scanlines: i32,
    irq6_scanline: i32,
    z80irq_scanline: i32,
    /// Pending MAME `m_irq6_on_timer` / `m_irq4_on_timer`, in `clock() / 4` ticks.
    irq6_timer: Option<u32>,
    irq4_timer: Option<u32>,
    lv6_line: bool,
    lv4_line: bool,
    snd_line: bool,
    pending_68k_dma: Option<Dma68k>,
}

/// 68000 DMA latched by `handle_dma_bits`: target code, source byte address, length in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Dma68k {
    target: u8,
    source: u32,
    length: u16,
}

impl Default for Sega315_5313 {
    /// MAME `device_start`: registers and all memories zeroed.
    fn default() -> Self {
        Self {
            regs: [0; 32],
            vram: vec![0; VRAM_WORDS],
            cram: [0; 64],
            vsram: [0; 64],
            sprite_table: vec![0; 0x200],
            palette_lookup: [0; 64],
            command_pending: false,
            command_part1: 0,
            command_part2: 0,
            code: 0,
            address: 0,
            fill_pending: false,
            fill_length: 0,
            vblank_flag: false,
            irq6_pending: false,
            sprite_collision: false,
            irq4_pending: false,
            irq4_counter: -1,
            imode: 0,
            imode_odd_frame: false,
            total_scanlines: TOTAL_SCANLINES,
            irq6_scanline: 224,
            z80irq_scanline: 226,
            irq6_timer: None,
            irq4_timer: None,
            lv6_line: false,
            lv4_line: false,
            snd_line: false,
            pending_68k_dma: None,
        }
    }
}

/// MAME `vc_ntsc_224` / `vc_ntsc_240`: V counter value for scanline `index` (0..262).
fn v_counter(index: usize, line_240: bool) -> u8 {
    let value = match (line_240, index) {
        (true, 0..=0xff) => index,
        (true, _) => index - 0x100,
        (false, 0..=0xea) => index,
        (false, _) => index - 0xeb + 0xe5,
    };
    value as u8
}

/// Serde for the 64-word CRAM / VSRAM / palette lookup arrays (serde derives arrays up to 32).
mod words64 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        words: &[u16; 64],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(words.iter())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[u16; 64], D::Error> {
        let words = Vec::<u16>::deserialize(deserializer)?;
        words
            .try_into()
            .map_err(|_| serde::de::Error::custom("expected 64 words"))
    }
}

impl Sega315_5313 {
    /// Restored snapshots must keep MAME's VRAM (64 KiB) and sprite-cache sizes.
    pub fn memory_sizes_valid(&self) -> bool {
        self.vram.len() == VRAM_WORDS && self.sprite_table.len() == 0x200
    }

    pub fn register(&self, index: usize) -> u8 {
        self.regs[index & 0x1f]
    }

    pub fn vram_word(&self, index: usize) -> u16 {
        self.vram[index & (VRAM_WORDS - 1)]
    }

    pub fn cram_word(&self, index: usize) -> u16 {
        self.cram[index & 0x3f]
    }

    pub fn vsram_word(&self, index: usize) -> u16 {
        self.vsram[index & 0x3f]
    }

    pub fn palette_lookup(&self, index: usize) -> u16 {
        self.palette_lookup[index & 0x3f]
    }

    pub fn sprite_attribute(&self, index: usize) -> u16 {
        self.sprite_table[index & 0x1ff]
    }

    /// Access code (MAME `m_vdp_code`, CD5..CD0).
    pub fn code(&self) -> u8 {
        self.code
    }

    pub fn address(&self) -> u16 {
        self.address
    }

    pub fn command_pending(&self) -> bool {
        self.command_pending
    }

    pub fn fill_pending(&self) -> bool {
        self.fill_pending
    }

    /// Scanline timing input (MAME `m_vblank_flag`, set by the scanline callback).
    pub fn set_vblank_flag(&mut self, vblank: bool) {
        self.vblank_flag = vblank;
    }

    /// Scanline timing input (MAME `m_irq6_pending`).
    pub fn set_irq6_pending(&mut self, pending: bool) {
        self.irq6_pending = pending;
    }
}

#[path = "vdp315_5313_ports.rs"]
mod ports;

#[path = "vdp315_5313_timing.rs"]
mod timing;

#[cfg(test)]
#[path = "vdp315_5313_tests.rs"]
mod tests;
