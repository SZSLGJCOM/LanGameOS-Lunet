//! Generic MVS video-register and VRAM storage boundary.
//!
//! The device owns the register transaction surface that populates raw video
//! RAM plus the LSPC timing registers (`lspc.rs`). Palette conversion and
//! framebuffer composition live in the renderer.

use std::fmt;

use crate::NeoGeoMvsLspc;

/// Number of 16-bit words addressable through the generic MVS video RAM
/// register pair.
pub const MVS_VIDEO_VRAM_WORDS: usize = 0x8800;

/// Volatile MVS video-register state and raw 16-bit video RAM.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct NeoGeoMvsVideoRegisters {
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::boxed::<_, _, MVS_VIDEO_VRAM_WORDS>"
    )]
    vram: Box<[u16]>,
    vram_offset: u16,
    vram_read_buffer: u16,
    vram_modulo: u16,
    lspc: NeoGeoMvsLspc,
}

impl Default for NeoGeoMvsVideoRegisters {
    fn default() -> Self {
        Self {
            vram: vec![0; MVS_VIDEO_VRAM_WORDS].into_boxed_slice(),
            vram_offset: 0,
            vram_read_buffer: 0,
            vram_modulo: 0,
            lspc: NeoGeoMvsLspc::default(),
        }
    }
}

impl fmt::Debug for NeoGeoMvsVideoRegisters {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsVideoRegisters")
            .field("vram_words", &self.vram.len())
            .field("vram_offset", &format_args!("{:#06x}", self.vram_offset))
            .field(
                "vram_read_buffer",
                &format_args!("{:#06x}", self.vram_read_buffer),
            )
            .field("vram_modulo", &format_args!("{:#06x}", self.vram_modulo))
            .finish()
    }
}

impl NeoGeoMvsVideoRegisters {
    pub(crate) fn valid_state(&self) -> bool {
        self.vram.len() == MVS_VIDEO_VRAM_WORDS
    }
    pub const fn vram_offset(&self) -> u16 {
        self.vram_offset
    }

    pub const fn vram_read_buffer(&self) -> u16 {
        self.vram_read_buffer
    }

    pub const fn vram_modulo(&self) -> u16 {
        self.vram_modulo
    }

    /// LSPC timing, interrupt and auto-animation state.
    pub const fn lspc(&self) -> &NeoGeoMvsLspc {
        &self.lspc
    }

    pub(crate) fn lspc_mut(&mut self) -> &mut NeoGeoMvsLspc {
        &mut self.lspc
    }

    pub const fn vram_word_count(&self) -> usize {
        MVS_VIDEO_VRAM_WORDS
    }

    /// Reads a raw VRAM word by its bounded physical offset. This is not a
    /// rendered pixel, tile, sprite, or display-list interpretation.
    pub fn vram_word(&self, offset: usize) -> Option<u16> {
        self.vram.get(offset).copied()
    }

    pub(crate) fn read_register(&self, register: u8) -> Option<u16> {
        match register {
            0 | 1 => Some(self.vram_read_buffer),
            2 => Some(self.vram_modulo),
            3 => Some(self.lspc.video_control()),
            _ => None,
        }
    }

    pub(crate) fn write_register(&mut self, register: u8, value: u16) -> bool {
        match register {
            0 => self.set_vram_offset(value),
            1 => self.write_vram_data(value),
            2 => self.vram_modulo = value,
            3 => self.lspc.write_video_control(value),
            4 => self.lspc.write_display_counter_high(value),
            5 => self.lspc.write_display_counter_low(value),
            6 => self.lspc.acknowledge(value),
            // LSPC2 PAL timer pause; NTSC MVS boards ignore it.
            7 => {}
            _ => return false,
        }
        true
    }

    fn set_vram_offset(&mut self, value: u16) {
        self.vram_offset = normalize_vram_offset(value);
        self.vram_read_buffer = self.vram[usize::from(self.vram_offset)];
    }

    fn write_vram_data(&mut self, value: u16) {
        self.vram[usize::from(self.vram_offset)] = value;
        let next_offset = (self.vram_offset & 0x8000)
            | (self.vram_offset.wrapping_add(self.vram_modulo) & 0x7fff);
        self.set_vram_offset(next_offset);
    }
}

fn normalize_vram_offset(value: u16) -> u16 {
    if value & 0x8000 != 0 {
        value & 0x87ff
    } else {
        value
    }
}
