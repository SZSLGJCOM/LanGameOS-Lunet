//! Bounded CPS-3 sprite, colour, character, and PPU-DMA state.
//!
//! This module models the exact sprite-RAM aperture, the three initial write-only register groups,
//! the sprite-list snapshot, banked character RAM, and transactional character/palette DMA paths.
//! DMA completion intervals advance only when the owning host supplies elapsed board time. This
//! module emits only source-relevant completion events; the bus owns any source latch. It does not
//! derive time from instruction retirement, choose an interrupt priority/vector, deliver to a CPU,
//! or own a complete video renderer. Its immutable render view can instead be
//! consumed by the separately bounded diagnostic sprite/tilemap preview renderer.

use std::{fmt, ops::Range, sync::Arc};

use lgemu_sh2::Sh2Endianness;

mod character_dma;
mod palette_dma;
mod renderer;
pub(crate) mod score_overlay;

use character_dma::{Cps3CharacterDmaRequest, execute_character_dma};
use palette_dma::{Cps3PaletteDmaRequest, prepare_palette_dma};
pub use renderer::{
    CPS3_SPRITE_PREVIEW_FRAME_HEIGHT, CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES,
    CPS3_SPRITE_PREVIEW_FRAME_WIDTH, CPS3_SPRITE_PREVIEW_MAX_PIXEL_SAMPLES,
    CPS3_SPRITE_PREVIEW_MAX_TILE_INSTANCES, Cps3SpritePreviewRenderReport,
    Cps3SpritePreviewRenderer,
};
pub(crate) use renderer::expand_rgb555;

pub const CPS3_SPRITE_RAM_BASE_ADDRESS: u32 = 0x0400_0000;
pub const CPS3_SPRITE_RAM_END_EXCLUSIVE_ADDRESS: u32 = 0x0408_0000;
pub const CPS3_COLOUR_RAM_BASE_ADDRESS: u32 = 0x0408_0000;
pub const CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_0000;
pub const CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS: u32 = 0x0410_0000;
pub const CPS3_CHARACTER_RAM_WINDOW_END_EXCLUSIVE_ADDRESS: u32 = 0x0420_0000;
pub const CPS3_CHARACTER_RAM_BYTE_LEN: usize = 0x0080_0000;
pub const CPS3_PPU_REGISTER_BASE_ADDRESS: u32 = 0x040c_0000;
pub const CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_0080;
pub const CPS3_PPU_DMA_STATUS_ADDRESS: u32 = 0x040c_000c;
pub const CPS3_PPU_DMA_STATUS_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_000e;
pub const CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS: u32 = 0x040c_0080;
pub const CPS3_PPU_SPRITE_LIST_DMA_CONTROL_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_0084;
pub const CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS: u32 = 0x040c_0084;
pub const CPS3_PPU_CHARACTER_RAM_BANK_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_0088;
pub const CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS: u32 = 0x040c_0088;
pub const CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_008c;
pub const CPS3_PPU_CHARACTER_DMA_ADDRESS: u32 = 0x040c_0094;
pub const CPS3_PPU_CHARACTER_DMA_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_009c;
pub const CPS3_PPU_PALETTE_DMA_ADDRESS: u32 = 0x040c_00a0;
pub const CPS3_PPU_PALETTE_DMA_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_00b0;
pub const CPS3_PPU_SPRITE_LIST_DMA_COMPLETION_MICROSECONDS: u32 = 4;
pub const CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS: u32 = 100;
pub const CPS3_PPU_CHARACTER_DMA_COMPLETION_MICROSECONDS: u32 =
    CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS;
pub const CPS3_PPU_PALETTE_DMA_COMPLETION_MICROSECONDS: u32 =
    CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS;

const CPS3_PPU_REGISTER_BYTE_LEN: usize =
    (CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS - CPS3_PPU_REGISTER_BASE_ADDRESS) as usize;
const CPS3_SPRITE_RAM_BYTE_LEN: usize =
    (CPS3_SPRITE_RAM_END_EXCLUSIVE_ADDRESS - CPS3_SPRITE_RAM_BASE_ADDRESS) as usize;
const CPS3_SPRITE_RAM_WORD_LEN: usize = CPS3_SPRITE_RAM_BYTE_LEN / 4;
const CPS3_COLOUR_RAM_BYTE_LEN: usize =
    (CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS - CPS3_COLOUR_RAM_BASE_ADDRESS) as usize;
const CPS3_PPU_MAIN_SPRITE_LIST_BYTE_LEN: usize = 0x2000;
const CPS3_PPU_SPRITE_RECORD_BYTE_LEN: usize = 16;
const CPS3_PPU_GSCROLL_BUFFER_BYTE_LEN: usize = 0x20;
const CPS3_PPU_SPRITE_LIST_DMA_STATUS_BIT: u16 = 1;
const CPS3_PPU_CHARACTER_DMA_STATUS_BIT: u16 = 2;
const CPS3_PPU_PALETTE_DMA_STATUS_BIT: u16 = 4;
const CPS3_PPU_SPRITE_LIST_DMA_TRIGGER_MASK: u16 = 9;
const CPS3_PPU_SPRITE_LIST_DMA_ARMED_VALUE: u16 = 9;
const CPS3_PPU_SPRITE_LIST_DMA_TRIGGERED_VALUE: u16 = 8;

/// A transaction that cannot be completed within the bounded CPS-3 PPU model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps3PpuError {
    SpriteListSourceOutOfBounds {
        word_offset: u32,
        word_count: u32,
    },
    CharacterDmaRequestAlreadyPending,
    CharacterDmaCommandAllocationFailed {
        record_limit: u16,
    },
    CharacterDmaStagingAllocationFailed {
        byte_len: usize,
    },
    CharacterDmaCommandTableOutOfBounds {
        word_address: u32,
    },
    CharacterDmaCommandTableMissingTerminator {
        list_word_address: u32,
        record_limit: u16,
    },
    CharacterDmaUnsupportedCommand {
        record_index: u16,
        command: u8,
    },
    CharacterDmaOutputLimitExceeded {
        requested_byte_len: u64,
        max_byte_len: u64,
    },
    CharacterDmaGraphicsReadLimitExceeded {
        max_reads: u32,
    },
    CharacterDmaGraphicsSourceUnmapped {
        address: u32,
    },
    CharacterDmaGraphicsAddressOverflow {
        base: u32,
        offset: u32,
    },
    CharacterDmaTableNotSet {
        record_index: u16,
        command: u8,
    },
    PaletteDmaRequestAlreadyPending,
    PaletteDmaPlanAllocationFailed {
        word_len: u32,
    },
    PaletteDmaGraphicsSourceUnmapped {
        address: u32,
    },
    PaletteDmaGraphicsAddressOverflow {
        source: u32,
        word_offset: u32,
    },
}

impl fmt::Display for Cps3PpuError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SpriteListSourceOutOfBounds {
                word_offset,
                word_count,
            } => write!(
                formatter,
                "sprite-list DMA source at word offset {word_offset:#07x} spans {word_count:#05x} words beyond sprite RAM"
            ),
            Self::CharacterDmaRequestAlreadyPending => formatter.write_str(
                "a character-DMA trigger arrived before the previous register transaction was serviced",
            ),
            Self::CharacterDmaCommandAllocationFailed { record_limit } => write!(
                formatter,
                "character-DMA could not allocate its bounded {record_limit}-record command plan"
            ),
            Self::CharacterDmaStagingAllocationFailed { byte_len } => write!(
                formatter,
                "character-DMA could not allocate a transactional {byte_len}-byte character-RAM image"
            ),
            Self::CharacterDmaCommandTableOutOfBounds { word_address } => write!(
                formatter,
                "character-DMA command word {word_address:#08x} is outside 8 MiB character RAM"
            ),
            Self::CharacterDmaCommandTableMissingTerminator {
                list_word_address,
                record_limit,
            } => write!(
                formatter,
                "character-DMA command table at word {list_word_address:#08x} has no terminator within {record_limit} records"
            ),
            Self::CharacterDmaUnsupportedCommand {
                record_index,
                command,
            } => write!(
                formatter,
                "character-DMA record {record_index} requests unsupported command {command}"
            ),
            Self::CharacterDmaOutputLimitExceeded {
                requested_byte_len,
                max_byte_len,
            } => write!(
                formatter,
                "character-DMA requested {requested_byte_len} output bytes, exceeding the bounded {max_byte_len}-byte transaction"
            ),
            Self::CharacterDmaGraphicsReadLimitExceeded { max_reads } => write!(
                formatter,
                "character-DMA exceeded its bounded {max_reads}-read graphics-source transaction"
            ),
            Self::CharacterDmaGraphicsSourceUnmapped { address } => write!(
                formatter,
                "character-DMA graphics source address {address:#010x} is not backed by caller-supplied media"
            ),
            Self::CharacterDmaGraphicsAddressOverflow { base, offset } => write!(
                formatter,
                "character-DMA graphics source {base:#010x} plus offset {offset:#010x} overflows"
            ),
            Self::CharacterDmaTableNotSet {
                record_index,
                command,
            } => write!(
                formatter,
                "character-DMA record {record_index} command {command} needs a prior table command"
            ),
            Self::PaletteDmaRequestAlreadyPending => formatter.write_str(
                "a palette-DMA trigger arrived before the previous register transaction was serviced",
            ),
            Self::PaletteDmaPlanAllocationFailed { word_len } => write!(
                formatter,
                "palette-DMA could not allocate its bounded {word_len}-word transactional plan"
            ),
            Self::PaletteDmaGraphicsSourceUnmapped { address } => write!(
                formatter,
                "palette-DMA graphics source address {address:#010x} is not backed by caller-supplied media"
            ),
            Self::PaletteDmaGraphicsAddressOverflow {
                source,
                word_offset,
            } => write!(
                formatter,
                "palette-DMA graphics source {source:#010x} plus word offset {word_offset:#010x} overflows"
            ),
        }
    }
}

impl std::error::Error for Cps3PpuError {}

/// Register-visible checkpoint for the bounded CPS-3 PPU state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps3PpuState {
    dma_status: u16,
    sprite_list_dma_control: u16,
    character_ram_bank: u32,
    graphics_flash_bank: u32,
    character_dma_source: u32,
    character_dma_other: u32,
    current_character_dma_table_address: Option<u32>,
    palette_dma_source: u32,
    palette_dma_destination: u32,
    palette_dma_fade: u32,
    palette_dma_control: u32,
    palette_dma_length: u32,
    sprite_list_dma_remaining_microseconds: Option<u32>,
    character_palette_dma_remaining_microseconds: Option<u32>,
    /// Saturating count of complete guest writes into the character-DMA aperture.
    character_dma_write_count: u32,
    /// Saturating count of complete guest writes into the palette-DMA aperture.
    palette_dma_write_count: u32,
    /// Saturating count of character-DMA triggers (control bit 0x0040 seen).
    character_dma_trigger_count: u32,
    /// Saturating count of palette-DMA triggers (control bit 2 seen).
    palette_dma_trigger_count: u32,
    /// First physical address written inside the character-DMA aperture, if any.
    first_character_dma_write_address: Option<u32>,
    /// First physical address written inside the palette-DMA aperture, if any.
    first_palette_dma_write_address: Option<u32>,
    /// First character-DMA list word address observed at trigger time, if any.
    first_character_dma_trigger_list_word: Option<u32>,
}

/// Immutable CPS-3 PPU bytes captured for one synchronous renderer pass.
///
/// The sprite-list bytes are the DMA-latched display list, while tilemap
/// commands address the current sprite-RAM aperture. The other slices expose
/// the PPU's current retained state with no mutation capability. A renderer
/// must finish using this view before the owning board is mutably advanced
/// again.
#[derive(Debug, Clone, Copy)]
pub struct Cps3PpuRenderView<'a> {
    registers: &'a [u8],
    sprite_ram: &'a [u8],
    sprite_list: &'a [u8],
    colour_ram: &'a [u8],
    character_ram: &'a [u8],
    gscroll_buffer: &'a [u8],
}

impl<'a> Cps3PpuRenderView<'a> {
    pub fn registers(self) -> &'a [u8] {
        self.registers
    }

    /// Current sprite-RAM bytes used by tilemap commands.
    ///
    /// Unlike [`Self::sprite_list`], this is not DMA-latched.
    pub fn sprite_ram(self) -> &'a [u8] {
        self.sprite_ram
    }

    pub fn sprite_list(self) -> &'a [u8] {
        self.sprite_list
    }

    pub fn colour_ram(self) -> &'a [u8] {
        self.colour_ram
    }

    pub fn character_ram(self) -> &'a [u8] {
        self.character_ram
    }

    pub fn gscroll_buffer(self) -> &'a [u8] {
        self.gscroll_buffer
    }
}

/// Bounded source-relevant PPU completion events produced by one caller-supplied board-time
/// advance.
///
/// Sprite-list completion only changes its own busy bit, so it has no interrupt-source event here.
/// These events do not claim measured DMA durations or imply that a renderer, scanline scheduler,
/// or video frame exists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cps3PpuCompletion {
    character_palette_dma_completed: bool,
}

impl Cps3PpuCompletion {
    pub(crate) const fn character_palette_dma_completed(self) -> bool {
        self.character_palette_dma_completed
    }
}

impl Cps3PpuState {
    pub const fn dma_status(self) -> u16 {
        self.dma_status
    }

    pub const fn sprite_list_dma_control(self) -> u16 {
        self.sprite_list_dma_control
    }

    pub const fn sprite_list_dma_pending(self) -> bool {
        self.dma_status & CPS3_PPU_SPRITE_LIST_DMA_STATUS_BIT != 0
    }

    pub const fn character_ram_bank(self) -> u32 {
        self.character_ram_bank
    }

    pub const fn graphics_flash_bank(self) -> u32 {
        self.graphics_flash_bank
    }

    pub const fn character_dma_source(self) -> u32 {
        self.character_dma_source
    }

    pub const fn character_dma_other(self) -> u32 {
        self.character_dma_other
    }

    pub const fn current_character_dma_table_address(self) -> Option<u32> {
        self.current_character_dma_table_address
    }

    pub const fn character_dma_pending(self) -> bool {
        self.dma_status & CPS3_PPU_CHARACTER_DMA_STATUS_BIT != 0
    }

    pub const fn palette_dma_source(self) -> u32 {
        self.palette_dma_source
    }

    pub const fn palette_dma_destination(self) -> u32 {
        self.palette_dma_destination
    }

    pub const fn palette_dma_fade(self) -> u32 {
        self.palette_dma_fade
    }

    pub const fn palette_dma_control(self) -> u32 {
        self.palette_dma_control
    }

    pub const fn palette_dma_length(self) -> u32 {
        self.palette_dma_length
    }

    pub const fn palette_dma_pending(self) -> bool {
        self.dma_status & CPS3_PPU_PALETTE_DMA_STATUS_BIT != 0
    }

    pub const fn sprite_list_dma_remaining_microseconds(self) -> Option<u32> {
        self.sprite_list_dma_remaining_microseconds
    }

    pub const fn character_palette_dma_remaining_microseconds(self) -> Option<u32> {
        self.character_palette_dma_remaining_microseconds
    }

    pub const fn character_dma_write_count(self) -> u32 {
        self.character_dma_write_count
    }

    pub const fn palette_dma_write_count(self) -> u32 {
        self.palette_dma_write_count
    }

    pub const fn character_dma_trigger_count(self) -> u32 {
        self.character_dma_trigger_count
    }

    pub const fn palette_dma_trigger_count(self) -> u32 {
        self.palette_dma_trigger_count
    }

    pub const fn first_character_dma_write_address(self) -> Option<u32> {
        self.first_character_dma_write_address
    }

    pub const fn first_palette_dma_write_address(self) -> Option<u32> {
        self.first_palette_dma_write_address
    }

    pub const fn first_character_dma_trigger_list_word(self) -> Option<u32> {
        self.first_character_dma_trigger_list_word
    }
}

#[derive(Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Ppu {
    registers: [u8; CPS3_PPU_REGISTER_BYTE_LEN],
    sprite_ram: Box<[u8]>,
    sprite_list: Box<[u8]>,
    colour_ram: Box<[u8]>,
    // Share the 8 MiB tile store across snapshots until a CPU or DMA write.
    // The state codec encodes both owned slice types as length + raw bytes.
    character_ram: Arc<[u8]>,
    gscroll_buffer: [u8; CPS3_PPU_GSCROLL_BUFFER_BYTE_LEN],
    dma_status: u16,
    sprite_list_dma_control: u16,
    character_ram_bank: u32,
    graphics_flash_bank: u32,
    character_dma_source: u32,
    character_dma_other: u32,
    current_character_dma_table_address: Option<u32>,
    pending_character_dma_request: Option<Cps3CharacterDmaRequest>,
    palette_dma_source: u32,
    palette_dma_destination: u32,
    palette_dma_fade: u32,
    palette_dma_control: u32,
    palette_dma_length: u32,
    pending_palette_dma_request: Option<Cps3PaletteDmaRequest>,
    sprite_list_dma_remaining_microseconds: Option<u32>,
    character_palette_dma_remaining_microseconds: Option<u32>,
    character_dma_write_count: u32,
    palette_dma_write_count: u32,
    character_dma_trigger_count: u32,
    palette_dma_trigger_count: u32,
    first_character_dma_write_address: Option<u32>,
    first_palette_dma_write_address: Option<u32>,
    first_character_dma_trigger_list_word: Option<u32>,
}

impl Default for Cps3Ppu {
    fn default() -> Self {
        let mut sprite_list = vec![0; CPS3_SPRITE_RAM_BYTE_LEN].into_boxed_slice();
        sprite_list[..4].copy_from_slice(&0x8000_0000_u32.to_be_bytes());
        Self {
            registers: [0; CPS3_PPU_REGISTER_BYTE_LEN],
            sprite_ram: vec![0; CPS3_SPRITE_RAM_BYTE_LEN].into_boxed_slice(),
            sprite_list,
            colour_ram: vec![0; CPS3_COLOUR_RAM_BYTE_LEN].into_boxed_slice(),
            character_ram: vec![0; CPS3_CHARACTER_RAM_BYTE_LEN].into(),
            gscroll_buffer: [0; CPS3_PPU_GSCROLL_BUFFER_BYTE_LEN],
            dma_status: 0,
            sprite_list_dma_control: 0,
            character_ram_bank: 0,
            graphics_flash_bank: 0,
            character_dma_source: 0,
            character_dma_other: 0,
            current_character_dma_table_address: None,
            pending_character_dma_request: None,
            palette_dma_source: 0,
            palette_dma_destination: 0,
            palette_dma_fade: 0,
            palette_dma_control: 0,
            palette_dma_length: 0,
            pending_palette_dma_request: None,
            sprite_list_dma_remaining_microseconds: None,
            character_palette_dma_remaining_microseconds: None,
            character_dma_write_count: 0,
            palette_dma_write_count: 0,
            character_dma_trigger_count: 0,
            palette_dma_trigger_count: 0,
            first_character_dma_write_address: None,
            first_palette_dma_write_address: None,
            first_character_dma_trigger_list_word: None,
        }
    }
}

impl Cps3Ppu {
    pub(crate) fn validate_state(&self) -> Result<(), crate::Cps3StateError> {
        crate::state::require(
            self.sprite_ram.len() == CPS3_SPRITE_RAM_BYTE_LEN
                && self.sprite_list.len() == CPS3_SPRITE_RAM_BYTE_LEN
                && self.colour_ram.len() == CPS3_COLOUR_RAM_BYTE_LEN
                && self.character_ram.len() == CPS3_CHARACTER_RAM_BYTE_LEN,
            "PPU RAM dimensions",
        )?;
        crate::state::require(
            self.dma_status & !7 == 0
                && self
                    .sprite_list_dma_remaining_microseconds
                    .is_none_or(|ticks| {
                        (1..=CPS3_PPU_SPRITE_LIST_DMA_COMPLETION_MICROSECONDS).contains(&ticks)
                    })
                && self
                    .character_palette_dma_remaining_microseconds
                    .is_none_or(|ticks| {
                        (1..=CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS)
                            .contains(&ticks)
                    }),
            "PPU DMA status or clock",
        )?;
        crate::state::require(
            self.pending_palette_dma_request
                .as_ref()
                .is_none_or(|request| request.word_len <= 0x1ffff),
            "palette DMA length",
        )
    }

    pub(crate) const fn state(&self) -> Cps3PpuState {
        Cps3PpuState {
            dma_status: self.dma_status,
            sprite_list_dma_control: self.sprite_list_dma_control,
            character_ram_bank: self.character_ram_bank,
            graphics_flash_bank: self.graphics_flash_bank,
            character_dma_source: self.character_dma_source,
            character_dma_other: self.character_dma_other,
            current_character_dma_table_address: self.current_character_dma_table_address,
            palette_dma_source: self.palette_dma_source,
            palette_dma_destination: self.palette_dma_destination,
            palette_dma_fade: self.palette_dma_fade,
            palette_dma_control: self.palette_dma_control,
            palette_dma_length: self.palette_dma_length,
            sprite_list_dma_remaining_microseconds: self.sprite_list_dma_remaining_microseconds,
            character_palette_dma_remaining_microseconds: self
                .character_palette_dma_remaining_microseconds,
            character_dma_write_count: self.character_dma_write_count,
            palette_dma_write_count: self.palette_dma_write_count,
            character_dma_trigger_count: self.character_dma_trigger_count,
            palette_dma_trigger_count: self.palette_dma_trigger_count,
            first_character_dma_write_address: self.first_character_dma_write_address,
            first_palette_dma_write_address: self.first_palette_dma_write_address,
            first_character_dma_trigger_list_word: self.first_character_dma_trigger_list_word,
        }
    }

    pub(crate) fn render_view(&self) -> Cps3PpuRenderView<'_> {
        Cps3PpuRenderView {
            registers: &self.registers,
            sprite_ram: &self.sprite_ram,
            sprite_list: &self.sprite_list,
            colour_ram: &self.colour_ram,
            character_ram: &self.character_ram,
            gscroll_buffer: &self.gscroll_buffer,
        }
    }

    pub(crate) fn read_u8(&self, address: u32) -> Option<u8> {
        if let Some(offset) = sprite_ram_offset(address, 1, 0) {
            return Some(self.sprite_ram[offset]);
        }
        if let Some(offset) = colour_ram_offset(address, 1, 0) {
            return Some(self.colour_ram[offset]);
        }
        if let Some(offset) = self.character_ram_offset(address, 1, 0) {
            return Some(self.character_ram[offset]);
        }
        if self.write_only_read_contains_span(address, 1) {
            return Some(0);
        }
        dma_status_offset(address, 1, 0).map(|offset| self.dma_status.to_be_bytes()[offset])
    }

    pub(crate) fn read_u16(&self, address: u32, endianness: Sh2Endianness) -> Option<u16> {
        if address == CPS3_PPU_DMA_STATUS_ADDRESS {
            return Some(decode_u16(self.dma_status.to_be_bytes(), endianness));
        }
        if self.write_only_read_contains_span(address, 2) {
            return Some(0);
        }
        if let Some(offset) = colour_ram_offset(address, 2, 1) {
            let bytes = [self.colour_ram[offset], self.colour_ram[offset + 1]];
            return Some(decode_u16(bytes, endianness));
        }
        if let Some(offset) = self.character_ram_offset(address, 2, 1) {
            let bytes = [self.character_ram[offset], self.character_ram[offset + 1]];
            return Some(decode_u16(bytes, endianness));
        }
        let offset = sprite_ram_offset(address, 2, 1)?;
        let bytes = [self.sprite_ram[offset], self.sprite_ram[offset + 1]];
        Some(decode_u16(bytes, endianness))
    }

    pub(crate) fn read_u32(&self, address: u32, endianness: Sh2Endianness) -> Option<u32> {
        if self.write_only_read_contains_span(address, 4) {
            return Some(0);
        }
        if let Some(offset) = colour_ram_offset(address, 4, 3) {
            let bytes = [
                self.colour_ram[offset],
                self.colour_ram[offset + 1],
                self.colour_ram[offset + 2],
                self.colour_ram[offset + 3],
            ];
            return Some(decode_u32(bytes, endianness));
        }
        if let Some(offset) = self.character_ram_offset(address, 4, 3) {
            let bytes = [
                self.character_ram[offset],
                self.character_ram[offset + 1],
                self.character_ram[offset + 2],
                self.character_ram[offset + 3],
            ];
            return Some(decode_u32(bytes, endianness));
        }
        let offset = sprite_ram_offset(address, 4, 3)?;
        let bytes = [
            self.sprite_ram[offset],
            self.sprite_ram[offset + 1],
            self.sprite_ram[offset + 2],
            self.sprite_ram[offset + 3],
        ];
        Some(decode_u32(bytes, endianness))
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> Result<bool, Cps3PpuError> {
        self.write_transaction(address, &[value], 0)
    }

    pub(crate) fn write_u16(&mut self, address: u32, bytes: [u8; 2]) -> Result<bool, Cps3PpuError> {
        self.write_transaction(address, &bytes, 1)
    }

    pub(crate) fn write_u32(&mut self, address: u32, bytes: [u8; 4]) -> Result<bool, Cps3PpuError> {
        self.write_transaction(address, &bytes, 3)
    }

    fn write_only_read_contains_span(&self, address: u32, byte_len: usize) -> bool {
        self.write_only_register_read_contains_span(address, byte_len)
            || write_only_control_read_contains_span(address, byte_len)
    }

    fn write_only_register_read_contains_span(&self, address: u32, byte_len: usize) -> bool {
        let Some(_) = mapped_offset(
            address,
            byte_len,
            byte_len as u32 - 1,
            CPS3_PPU_REGISTER_BASE_ADDRESS,
            CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS,
        ) else {
            return false;
        };
        let Ok(byte_len) = u32::try_from(byte_len) else {
            return false;
        };
        let Some(end) = address.checked_add(byte_len) else {
            return false;
        };
        end <= CPS3_PPU_DMA_STATUS_ADDRESS || address >= CPS3_PPU_DMA_STATUS_END_EXCLUSIVE_ADDRESS
    }

    fn write_transaction(
        &mut self,
        address: u32,
        bytes: &[u8],
        alignment_mask: u32,
    ) -> Result<bool, Cps3PpuError> {
        if let Some(start) = colour_ram_offset(address, bytes.len(), alignment_mask) {
            self.colour_ram[start..start + bytes.len()].copy_from_slice(bytes);
            return Ok(true);
        }
        if let Some(start) = self.character_ram_offset(address, bytes.len(), alignment_mask) {
            Arc::make_mut(&mut self.character_ram)[start..start + bytes.len()]
                .copy_from_slice(bytes);
            return Ok(true);
        }
        if let Some(start) = sprite_ram_offset(address, bytes.len(), alignment_mask) {
            self.sprite_ram[start..start + bytes.len()].copy_from_slice(bytes);
            return Ok(true);
        }
        if let Some(start) = register_offset(address, bytes.len(), alignment_mask) {
            self.registers[start..start + bytes.len()].copy_from_slice(bytes);
            return Ok(true);
        }
        if let Some(start) = character_ram_bank_offset(address, bytes.len(), alignment_mask) {
            if start + bytes.len() == 4 {
                self.character_ram_bank = register_transaction_data(start, bytes);
            }
            return Ok(true);
        }
        if let Some(start) = graphics_flash_bank_offset(address, bytes.len(), alignment_mask) {
            if start == 0 {
                let data = register_transaction_data(start, bytes);
                self.graphics_flash_bank = ((data & 0xffff_0000) >> 16).wrapping_sub(2);
            }
            return Ok(true);
        }
        if let Some(start) = character_dma_offset(address, bytes.len(), alignment_mask) {
            self.write_character_dma_register(start, bytes)?;
            return Ok(true);
        }
        if let Some(start) = palette_dma_offset(address, bytes.len(), alignment_mask) {
            self.write_palette_dma_register(start, bytes)?;
            return Ok(true);
        }
        let Some(start) = sprite_list_dma_control_offset(address, bytes.len(), alignment_mask)
        else {
            return Ok(false);
        };

        let previous = self.sprite_list_dma_control;
        let mut control_bytes = previous.to_be_bytes();
        for (offset, value) in bytes.iter().copied().enumerate() {
            let control_offset = start + offset;
            if control_offset >= 2 {
                control_bytes[control_offset - 2] = value;
            }
        }
        self.sprite_list_dma_control = u16::from_be_bytes(control_bytes);

        if self.dma_status & CPS3_PPU_SPRITE_LIST_DMA_STATUS_BIT == 0
            && self.sprite_list_dma_control & CPS3_PPU_SPRITE_LIST_DMA_TRIGGER_MASK
                == CPS3_PPU_SPRITE_LIST_DMA_TRIGGERED_VALUE
            && previous & CPS3_PPU_SPRITE_LIST_DMA_TRIGGER_MASK
                == CPS3_PPU_SPRITE_LIST_DMA_ARMED_VALUE
        {
            self.snapshot_sprite_list()?;
        }
        Ok(true)
    }

    fn write_character_dma_register(
        &mut self,
        start: usize,
        bytes: &[u8],
    ) -> Result<(), Cps3PpuError> {
        let write_address = CPS3_PPU_CHARACTER_DMA_ADDRESS.saturating_add(start as u32);
        self.character_dma_write_count = self.character_dma_write_count.saturating_add(1);
        if self.first_character_dma_write_address.is_none() {
            self.first_character_dma_write_address = Some(write_address);
        }
        if start < 4 {
            if start + bytes.len() == 4 {
                self.character_dma_source = register_transaction_data(start, bytes) & 0xffff;
            }
            return Ok(());
        }

        let local_start = start - 4;
        let mut retained = self.character_dma_other.to_be_bytes();
        retained[local_start..local_start + bytes.len()].copy_from_slice(bytes);
        self.character_dma_other = u32::from_be_bytes(retained);
        if local_start == 0 {
            let transaction_data = register_transaction_data(local_start, bytes);
            if (transaction_data >> 16) & 0x0040 != 0 {
                if self.pending_character_dma_request.is_some() {
                    return Err(Cps3PpuError::CharacterDmaRequestAlreadyPending);
                }
                let list_word_address =
                    self.character_dma_source | (self.character_dma_other & 0x003f_0000);
                self.character_dma_trigger_count =
                    self.character_dma_trigger_count.saturating_add(1);
                if self.first_character_dma_trigger_list_word.is_none() {
                    self.first_character_dma_trigger_list_word = Some(list_word_address);
                }
                self.pending_character_dma_request =
                    Some(Cps3CharacterDmaRequest { list_word_address });
            }
        }
        Ok(())
    }

    fn write_palette_dma_register(
        &mut self,
        start: usize,
        bytes: &[u8],
    ) -> Result<(), Cps3PpuError> {
        let write_address = CPS3_PPU_PALETTE_DMA_ADDRESS.saturating_add(start as u32);
        self.palette_dma_write_count = self.palette_dma_write_count.saturating_add(1);
        if self.first_palette_dma_write_address.is_none() {
            self.first_palette_dma_write_address = Some(write_address);
        }
        let register = start / 4;
        let local_start = start % 4;
        let retained = match register {
            0 => &mut self.palette_dma_source,
            1 => &mut self.palette_dma_destination,
            2 => &mut self.palette_dma_fade,
            3 => &mut self.palette_dma_control,
            _ => unreachable!("palette-DMA aperture contains four registers"),
        };
        let mut retained_bytes = retained.to_be_bytes();
        retained_bytes[local_start..local_start + bytes.len()].copy_from_slice(bytes);
        *retained = u32::from_be_bytes(retained_bytes);

        if register != 3 {
            return Ok(());
        }
        let transaction_data = register_transaction_data(local_start, bytes);
        if local_start == 0 {
            self.palette_dma_length = (transaction_data & 0xffff_0000) >> 16;
        }
        if local_start + bytes.len() == 4 && transaction_data & 2 != 0 {
            if self.pending_palette_dma_request.is_some() {
                return Err(Cps3PpuError::PaletteDmaRequestAlreadyPending);
            }
            self.palette_dma_trigger_count = self.palette_dma_trigger_count.saturating_add(1);
            self.pending_palette_dma_request = Some(Cps3PaletteDmaRequest {
                source: self.palette_dma_source,
                destination: self.palette_dma_destination,
                fade: self.palette_dma_fade,
                word_len: self.palette_dma_length | ((transaction_data & 1) << 16),
            });
        }
        Ok(())
    }

    pub(crate) fn run_pending_character_dma<F>(
        &mut self,
        read_graphics: F,
    ) -> Result<(), Cps3PpuError>
    where
        F: FnMut(u32) -> Option<u8>,
    {
        let Some(request) = self.pending_character_dma_request.take() else {
            return Ok(());
        };
        let execution = execute_character_dma(
            Arc::make_mut(&mut self.character_ram),
            request,
            self.current_character_dma_table_address,
            read_graphics,
        )?;
        self.current_character_dma_table_address = execution.current_table_address;
        self.dma_status |= CPS3_PPU_CHARACTER_DMA_STATUS_BIT;
        self.character_palette_dma_remaining_microseconds =
            Some(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS);
        Ok(())
    }

    pub(crate) fn run_pending_palette_dma<F>(
        &mut self,
        read_graphics: F,
    ) -> Result<(), Cps3PpuError>
    where
        F: FnMut(u32) -> Option<u8>,
    {
        let Some(request) = self.pending_palette_dma_request.take() else {
            return Ok(());
        };
        let writes = prepare_palette_dma(request, read_graphics)?;
        for write in writes {
            let byte_offset = write.word_index * 2;
            self.colour_ram[byte_offset..byte_offset + 2]
                .copy_from_slice(&write.value.to_be_bytes());
        }
        self.dma_status |= CPS3_PPU_PALETTE_DMA_STATUS_BIT;
        self.character_palette_dma_remaining_microseconds =
            Some(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS);
        Ok(())
    }

    /// Microseconds until the earliest active DMA timer completes, if any is running.
    #[inline]
    pub(crate) fn next_dma_completion_microseconds(&self) -> Option<u32> {
        match (
            self.sprite_list_dma_remaining_microseconds,
            self.character_palette_dma_remaining_microseconds,
        ) {
            (Some(sprite), Some(character)) => Some(sprite.min(character)),
            (sprite, character) => sprite.or(character),
        }
    }

    pub(crate) fn advance_time(&mut self, elapsed_microseconds: u32) -> Cps3PpuCompletion {
        let sprite_list_dma_completed = advance_timer(
            &mut self.sprite_list_dma_remaining_microseconds,
            elapsed_microseconds,
        );
        if sprite_list_dma_completed {
            self.dma_status &= !CPS3_PPU_SPRITE_LIST_DMA_STATUS_BIT;
        }
        let character_palette_dma_completed = advance_timer(
            &mut self.character_palette_dma_remaining_microseconds,
            elapsed_microseconds,
        );
        if character_palette_dma_completed {
            self.dma_status &=
                !(CPS3_PPU_CHARACTER_DMA_STATUS_BIT | CPS3_PPU_PALETTE_DMA_STATUS_BIT);
        }
        Cps3PpuCompletion {
            character_palette_dma_completed,
        }
    }

    fn character_ram_offset(
        &self,
        address: u32,
        byte_len: usize,
        alignment_mask: u32,
    ) -> Option<usize> {
        let window_offset = mapped_offset(
            address,
            byte_len,
            alignment_mask,
            CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS,
            CPS3_CHARACTER_RAM_WINDOW_END_EXCLUSIVE_ADDRESS,
        )?;
        let bank_offset = (self.character_ram_bank as usize & 7)
            * (CPS3_CHARACTER_RAM_WINDOW_END_EXCLUSIVE_ADDRESS
                - CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS) as usize;
        bank_offset.checked_add(window_offset)
    }

    fn snapshot_sprite_list(&mut self) -> Result<(), Cps3PpuError> {
        self.validate_sprite_list_sources()?;

        for main_byte_offset in
            (0..CPS3_PPU_MAIN_SPRITE_LIST_BYTE_LEN).step_by(CPS3_PPU_SPRITE_RECORD_BYTE_LEN)
        {
            let main_end = main_byte_offset + CPS3_PPU_SPRITE_RECORD_BYTE_LEN;
            self.sprite_list[main_byte_offset..main_end]
                .copy_from_slice(&self.sprite_ram[main_byte_offset..main_end]);
            let descriptor = self.sprite_ram_u32(main_byte_offset);
            if descriptor & 0x8000_0000 != 0 {
                break;
            }
            let sublist = sprite_sublist_byte_range(descriptor)?;
            self.sprite_list[sublist.clone()].copy_from_slice(&self.sprite_ram[sublist]);
        }

        self.gscroll_buffer
            .copy_from_slice(&self.registers[..CPS3_PPU_GSCROLL_BUFFER_BYTE_LEN]);
        self.dma_status |= CPS3_PPU_SPRITE_LIST_DMA_STATUS_BIT;
        self.sprite_list_dma_remaining_microseconds =
            Some(CPS3_PPU_SPRITE_LIST_DMA_COMPLETION_MICROSECONDS);
        Ok(())
    }

    fn validate_sprite_list_sources(&self) -> Result<(), Cps3PpuError> {
        for main_byte_offset in
            (0..CPS3_PPU_MAIN_SPRITE_LIST_BYTE_LEN).step_by(CPS3_PPU_SPRITE_RECORD_BYTE_LEN)
        {
            let descriptor = self.sprite_ram_u32(main_byte_offset);
            if descriptor & 0x8000_0000 != 0 {
                return Ok(());
            }
            sprite_sublist_byte_range(descriptor)?;
        }
        Ok(())
    }

    fn sprite_ram_u32(&self, byte_offset: usize) -> u32 {
        u32::from_be_bytes(
            self.sprite_ram[byte_offset..byte_offset + 4]
                .try_into()
                .expect("fixed sprite-RAM word span is valid"),
        )
    }

    #[cfg(test)]
    fn retained_byte(&self, address: u32) -> Option<u8> {
        register_offset(address, 1, 0).map(|offset| self.registers[offset])
    }

    #[cfg(test)]
    fn write_sprite_ram_u32(&mut self, byte_offset: usize, value: u32) {
        self.sprite_ram[byte_offset..byte_offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    #[cfg(test)]
    fn sprite_list_u32(&self, byte_offset: usize) -> u32 {
        u32::from_be_bytes(
            self.sprite_list[byte_offset..byte_offset + 4]
                .try_into()
                .expect("test sprite-list word span is valid"),
        )
    }

    #[cfg(test)]
    fn gscroll_buffer_byte(&self, offset: usize) -> u8 {
        self.gscroll_buffer[offset]
    }

    #[cfg(test)]
    fn write_character_word(&mut self, word_address: usize, value: u32) {
        let byte_offset = word_address * 4;
        Arc::make_mut(&mut self.character_ram)[byte_offset..byte_offset + 4]
            .copy_from_slice(&value.to_be_bytes());
    }

    #[cfg(test)]
    fn character_dma_output_byte(&self, logical_address: usize) -> u8 {
        self.character_ram[logical_address]
    }
}

fn write_only_control_read_contains_span(address: u32, byte_len: usize) -> bool {
    let alignment_mask = byte_len as u32 - 1;
    sprite_list_dma_control_offset(address, byte_len, alignment_mask).is_some()
        || character_ram_bank_offset(address, byte_len, alignment_mask).is_some()
        || graphics_flash_bank_offset(address, byte_len, alignment_mask).is_some()
        || character_dma_offset(address, byte_len, alignment_mask).is_some()
        || palette_dma_offset(address, byte_len, alignment_mask).is_some()
}

fn decode_u16(bytes: [u8; 2], endianness: Sh2Endianness) -> u16 {
    match endianness {
        Sh2Endianness::Big => u16::from_be_bytes(bytes),
        Sh2Endianness::Little => u16::from_le_bytes(bytes),
    }
}

fn decode_u32(bytes: [u8; 4], endianness: Sh2Endianness) -> u32 {
    match endianness {
        Sh2Endianness::Big => u32::from_be_bytes(bytes),
        Sh2Endianness::Little => u32::from_le_bytes(bytes),
    }
}

fn advance_timer(remaining: &mut Option<u32>, elapsed_microseconds: u32) -> bool {
    let Some(current) = *remaining else {
        return false;
    };
    if elapsed_microseconds >= current {
        *remaining = None;
        true
    } else {
        *remaining = Some(current - elapsed_microseconds);
        false
    }
}

fn register_transaction_data(start: usize, bytes: &[u8]) -> u32 {
    let mut lanes = [0; 4];
    lanes[start..start + bytes.len()].copy_from_slice(bytes);
    u32::from_be_bytes(lanes)
}

fn sprite_sublist_byte_range(descriptor: u32) -> Result<Range<usize>, Cps3PpuError> {
    let word_offset = (descriptor & 0x0000_7fff) << 2;
    let word_count = ((descriptor & 0x01ff_0000) >> 16) << 2;
    let word_end = word_offset as usize + word_count as usize;
    if word_end > CPS3_SPRITE_RAM_WORD_LEN {
        return Err(Cps3PpuError::SpriteListSourceOutOfBounds {
            word_offset,
            word_count,
        });
    }
    let byte_start = word_offset as usize * 4;
    let byte_end = word_end * 4;
    Ok(byte_start..byte_end)
}

fn sprite_ram_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_SPRITE_RAM_BASE_ADDRESS,
        CPS3_SPRITE_RAM_END_EXCLUSIVE_ADDRESS,
    )
}

fn colour_ram_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_COLOUR_RAM_BASE_ADDRESS,
        CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS,
    )
}

fn register_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_PPU_REGISTER_BASE_ADDRESS,
        CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS,
    )
}

fn dma_status_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_PPU_DMA_STATUS_ADDRESS,
        CPS3_PPU_DMA_STATUS_END_EXCLUSIVE_ADDRESS,
    )
}

fn sprite_list_dma_control_offset(
    address: u32,
    byte_len: usize,
    alignment_mask: u32,
) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
        CPS3_PPU_SPRITE_LIST_DMA_CONTROL_END_EXCLUSIVE_ADDRESS,
    )
}

fn character_ram_bank_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS,
        CPS3_PPU_CHARACTER_RAM_BANK_END_EXCLUSIVE_ADDRESS,
    )
}

fn graphics_flash_bank_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
        CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS,
    )
}

fn character_dma_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_PPU_CHARACTER_DMA_ADDRESS,
        CPS3_PPU_CHARACTER_DMA_END_EXCLUSIVE_ADDRESS,
    )
}

fn palette_dma_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    mapped_offset(
        address,
        byte_len,
        alignment_mask,
        CPS3_PPU_PALETTE_DMA_ADDRESS,
        CPS3_PPU_PALETTE_DMA_END_EXCLUSIVE_ADDRESS,
    )
}

fn mapped_offset(
    address: u32,
    byte_len: usize,
    alignment_mask: u32,
    base_address: u32,
    end_exclusive_address: u32,
) -> Option<usize> {
    if address & alignment_mask != 0 {
        return None;
    }
    let byte_len = u32::try_from(byte_len).ok()?;
    let end = address.checked_add(byte_len)?;
    (base_address <= address && end <= end_exclusive_address)
        .then(|| (address - base_address) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_only_register_groups_retain_exact_lanes_and_bounds() {
        let mut ppu = Cps3Ppu::default();

        assert_eq!(
            ppu.write_u32(CPS3_PPU_REGISTER_BASE_ADDRESS, [0x12, 0x34, 0x56, 0x78]),
            Ok(true)
        );
        assert_eq!(
            ppu.write_u16(CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS - 2, [0xab, 0xcd]),
            Ok(true)
        );
        assert_eq!(
            ppu.retained_byte(CPS3_PPU_REGISTER_BASE_ADDRESS),
            Some(0x12)
        );
        assert_eq!(
            ppu.retained_byte(CPS3_PPU_REGISTER_BASE_ADDRESS + 3),
            Some(0x78)
        );
        assert_eq!(
            ppu.retained_byte(CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS - 1),
            Some(0xcd)
        );
        assert_eq!(
            ppu.write_u8(CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS, 0xff),
            Ok(false)
        );
        assert_eq!(
            ppu.write_u16(CPS3_PPU_REGISTER_BASE_ADDRESS + 1, [0xff; 2]),
            Ok(false)
        );
    }

    #[test]
    fn character_and_graphics_bank_registers_apply_their_exact_write_lanes() {
        let mut ppu = Cps3Ppu::default();

        assert_eq!(
            ppu.write_u16(CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS, [0x12, 0x34]),
            Ok(true)
        );
        assert_eq!(ppu.state().character_ram_bank(), 0);
        assert_eq!(
            ppu.write_u16(CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS + 2, [0x56, 0x78]),
            Ok(true)
        );
        assert_eq!(ppu.state().character_ram_bank(), 0x5678);
        assert_eq!(
            ppu.write_u32(
                CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS,
                0x89ab_cdef_u32.to_be_bytes(),
            ),
            Ok(true)
        );
        assert_eq!(ppu.state().character_ram_bank(), 0x89ab_cdef);

        assert_eq!(
            ppu.write_u8(CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS + 1, 0x99),
            Ok(true)
        );
        assert_eq!(ppu.state().graphics_flash_bank(), 0);
        assert_eq!(
            ppu.write_u16(CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS, [0x00, 0x05]),
            Ok(true)
        );
        assert_eq!(ppu.state().graphics_flash_bank(), 3);
        assert_eq!(
            ppu.write_u32(
                CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
                0x0002_ffff_u32.to_be_bytes(),
            ),
            Ok(true)
        );
        assert_eq!(ppu.state().graphics_flash_bank(), 0);
        assert_eq!(
            ppu.write_u8(CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS, 0x12),
            Ok(true)
        );
        assert_eq!(ppu.state().graphics_flash_bank(), 0x11fe);
        assert_eq!(
            ppu.write_u8(CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS, 0),
            Ok(false)
        );
    }

    #[test]
    fn character_ram_snapshots_share_until_written_and_read_legacy_bytes() {
        use langameos_codec::__wincode::{deserialize, serialize};

        let mut ppu = Cps3Ppu::default();
        let original = ppu.clone();
        ppu.run_pending_character_dma(|_| None).unwrap();
        assert!(Arc::ptr_eq(&ppu.character_ram, &original.character_ram));
        let base = CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS;
        ppu.write_u32(base, 0x1234_5678_u32.to_be_bytes()).unwrap();
        assert_eq!(original.read_u8(base), Some(0));
        assert_eq!(ppu.read_u8(base), Some(0x12));
        let legacy: Box<[u8]> = ppu.character_ram[..16].into();
        let encoded = serialize(&legacy).unwrap();
        let loaded: Arc<[u8]> = deserialize(&encoded).unwrap();
        assert_eq!(loaded.as_ref(), legacy.as_ref());
        assert_eq!(serialize(&loaded).unwrap(), encoded);
    }

    #[test]
    fn character_ram_window_selects_one_of_eight_physical_megabyte_banks() {
        let mut ppu = Cps3Ppu::default();

        ppu.write_u32(CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS, 1_u32.to_be_bytes())
            .unwrap();
        ppu.write_u32(
            CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS,
            0x1234_5678_u32.to_be_bytes(),
        )
        .unwrap();
        ppu.write_u32(CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS, 0_u32.to_be_bytes())
            .unwrap();
        assert_eq!(
            ppu.read_u32(CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0)
        );
        ppu.write_u32(CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS, 1_u32.to_be_bytes())
            .unwrap();
        assert_eq!(
            ppu.read_u32(CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0x1234_5678)
        );
        assert_eq!(
            ppu.read_u8(CPS3_CHARACTER_RAM_WINDOW_END_EXCLUSIVE_ADDRESS),
            None
        );
    }

    #[test]
    fn colour_ram_maps_exact_big_endian_transactions() {
        let mut ppu = Cps3Ppu::default();

        assert_eq!(
            ppu.write_u32(CPS3_COLOUR_RAM_BASE_ADDRESS, 0x1234_5678_u32.to_be_bytes(),),
            Ok(true)
        );
        assert_eq!(
            ppu.read_u32(CPS3_COLOUR_RAM_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0x1234_5678)
        );
        assert_eq!(
            ppu.read_u16(CPS3_COLOUR_RAM_BASE_ADDRESS + 2, Sh2Endianness::Big),
            Some(0x5678)
        );
        assert_eq!(
            ppu.write_u8(CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS - 1, 0xab),
            Ok(true)
        );
        assert_eq!(
            ppu.read_u8(CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS - 1),
            Some(0xab)
        );
        assert_eq!(ppu.read_u8(CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS), Some(0));
    }

    #[test]
    fn character_dma_executes_table_six_bit_and_eight_bit_commands_transactionally() {
        let mut ppu = Cps3Ppu::default();
        let mut graphics = vec![0_u8; 0x400];
        graphics[0x100..0x102].copy_from_slice(&[0x11, 0x22]);
        graphics[0x200..0x204].copy_from_slice(&[0x80; 4]);
        graphics[0x300] = 0;
        graphics[0x301..0x309].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);

        ppu.write_character_word(0, 4 << 21);
        ppu.write_character_word(1, 0);
        ppu.write_character_word(2, (0x0040_0000 + 0x100) >> 1);
        ppu.write_character_word(3, 2 << 21);
        ppu.write_character_word(4, 0x100 >> 3);
        ppu.write_character_word(5, (0x0040_0000 + 0x200) >> 1);
        ppu.write_character_word(6, 3 << 21);
        ppu.write_character_word(7, 0x200 >> 3);
        ppu.write_character_word(8, (0x0040_0000 + 0x300) >> 1);
        ppu.write_character_word(9, 0x0100_0000);

        assert_eq!(
            ppu.write_u16(CPS3_PPU_CHARACTER_DMA_ADDRESS + 2, 0_u16.to_be_bytes()),
            Ok(true)
        );
        assert_eq!(ppu.state().character_dma_source(), 0);
        assert_eq!(
            ppu.write_u16(CPS3_PPU_CHARACTER_DMA_ADDRESS + 4, 0x0040_u16.to_be_bytes()),
            Ok(true)
        );
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("synthetic graphics source covers the complete compressed transaction");

        assert_eq!(
            (0..8)
                .map(|offset| ppu.character_dma_output_byte(0x100 + offset))
                .collect::<Vec<_>>(),
            [0x11, 0x22, 0x11, 0x22, 0x11, 0x22, 0x11, 0x22]
        );
        assert_eq!(
            (0..8)
                .map(|offset| ppu.character_dma_output_byte(0x200 + offset))
                .collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert_eq!(
            ppu.state().current_character_dma_table_address(),
            Some(0x100)
        );
        assert!(ppu.state().character_dma_pending());
        assert_eq!(
            ppu.state().character_palette_dma_remaining_microseconds(),
            Some(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS)
        );
        ppu.advance_time(CPS3_PPU_CHARACTER_DMA_COMPLETION_MICROSECONDS - 1);
        assert!(ppu.state().character_dma_pending());
        assert_eq!(
            ppu.state().character_palette_dma_remaining_microseconds(),
            Some(1)
        );
        ppu.advance_time(1);
        assert!(!ppu.state().character_dma_pending());
    }

    #[test]
    fn raw_character_dma_masks_each_destination_byte_across_the_ram_end() {
        let mut ppu = Cps3Ppu::default();
        let graphics = (0_u8..16).collect::<Vec<_>>();
        ppu.write_character_word(0, 1);
        ppu.write_character_word(1, 0x007f_fff8 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);
        trigger_character_dma(&mut ppu);
        let original = ppu.clone();
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("raw synthetic source covers the complete wrapping transfer");
        assert_eq!(original.character_dma_output_byte(0x007f_ffff), 0);
        assert_eq!(ppu.character_dma_output_byte(0x007f_ffff), 7);

        for logical_offset in 0..16 {
            let logical_address = (0x007f_fff8 + logical_offset) & 0x007f_ffff;
            assert_eq!(
                ppu.character_dma_output_byte(logical_address),
                logical_offset as u8
            );
        }
    }

    #[test]
    fn six_bit_character_dma_stops_at_the_ram_end_before_the_next_normal_token() {
        let mut ppu = Cps3Ppu::default();
        let graphics = (1_u8..=16).collect::<Vec<_>>();
        ppu.write_character_word(0, (2 << 21) | 1);
        ppu.write_character_word(1, 0x007f_fff8 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);
        let wrapped_destination_before = (0..8)
            .map(|logical_offset| ppu.character_dma_output_byte(logical_offset))
            .collect::<Vec<_>>();

        trigger_character_dma(&mut ppu);
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("six-bit synthetic source reaches the physical RAM boundary");

        for (logical_offset, previous_wrapped_value) in
            wrapped_destination_before.iter().copied().enumerate()
        {
            assert_eq!(
                ppu.character_dma_output_byte(0x007f_fff8 + logical_offset),
                logical_offset as u8 + 1
            );
            assert_eq!(
                ppu.character_dma_output_byte(logical_offset),
                previous_wrapped_value
            );
        }
    }

    #[test]
    fn six_bit_character_dma_rle_that_exactly_fills_the_ram_end_does_not_wrap() {
        let mut ppu = Cps3Ppu::default();
        let graphics = [0x2a, 0x46, 0x35];
        ppu.write_character_word(0, (2 << 21) | 1);
        ppu.write_character_word(1, 0x007f_fff8 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);
        let wrapped_destination_before = ppu.character_dma_output_byte(0);

        trigger_character_dma(&mut ppu);
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("the exact-fill RLE token reaches the last physical character byte");

        for logical_offset in 0..8 {
            assert_eq!(
                ppu.character_dma_output_byte(0x007f_fff8 + logical_offset),
                0x2a
            );
        }
        assert_eq!(ppu.character_dma_output_byte(0), wrapped_destination_before);
    }

    #[test]
    fn six_bit_character_dma_rle_crossing_the_ram_end_is_truncated_without_wrap() {
        let mut ppu = Cps3Ppu::default();
        let graphics = [0x2a, 0x47];
        ppu.write_character_word(0, (2 << 21) | 1);
        ppu.write_character_word(1, 0x007f_fff8 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);
        let wrapped_destination_before = ppu.character_dma_output_byte(0);

        trigger_character_dma(&mut ppu);
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("the crossing RLE token is bounded at the physical character-RAM end");

        for logical_offset in 0..8 {
            assert_eq!(
                ppu.character_dma_output_byte(0x007f_fff8 + logical_offset),
                0x2a
            );
        }
        assert_eq!(ppu.character_dma_output_byte(0), wrapped_destination_before);
    }

    #[test]
    fn six_bit_character_dma_masks_one_token_then_stops_when_destination_starts_past_ram() {
        let mut ppu = Cps3Ppu::default();
        let graphics = [0x2a, 0x35];
        ppu.write_character_word(0, (2 << 21) | 1);
        ppu.write_character_word(1, 0x0080_0000 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);
        let second_destination_before = ppu.character_dma_output_byte(1);

        trigger_character_dma(&mut ppu);
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("six-bit source supplies the one token processed past the RAM boundary");

        assert_eq!(ppu.character_dma_output_byte(0), 0x2a);
        assert_eq!(ppu.character_dma_output_byte(1), second_destination_before);
    }

    #[test]
    fn eight_bit_character_dma_masks_writes_across_the_ram_end() {
        let mut ppu = Cps3Ppu::default();
        let mut graphics = Vec::with_capacity(18);
        graphics.push(0);
        graphics.extend(1_u8..=8);
        graphics.push(0);
        graphics.extend(9_u8..=16);
        ppu.write_character_word(0, (3 << 21) | 1);
        ppu.write_character_word(1, 0x007f_fff8 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);

        trigger_character_dma(&mut ppu);
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("eight-bit synthetic source covers the complete wrapping transfer");

        for logical_offset in 0..16 {
            let logical_address = (0x007f_fff8 + logical_offset) & 0x007f_ffff;
            assert_eq!(
                ppu.character_dma_output_byte(logical_address),
                logical_offset as u8 + 1
            );
        }
    }

    #[test]
    fn missing_graphics_source_rejects_character_dma_without_partial_ram_or_status() {
        let mut ppu = Cps3Ppu::default();
        ppu.write_character_word(0, 0);
        ppu.write_character_word(1, 0x100 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);
        Arc::make_mut(&mut ppu.character_ram)[0x100] = 0x5a;
        ppu.write_u16(CPS3_PPU_CHARACTER_DMA_ADDRESS + 2, 0_u16.to_be_bytes())
            .unwrap();
        ppu.write_u16(CPS3_PPU_CHARACTER_DMA_ADDRESS + 4, 0x0040_u16.to_be_bytes())
            .unwrap();

        assert_eq!(
            ppu.run_pending_character_dma(|_| None),
            Err(Cps3PpuError::CharacterDmaGraphicsSourceUnmapped { address: 0 })
        );
        assert_eq!(ppu.character_dma_output_byte(0x100), 0x5a);
        assert!(!ppu.state().character_dma_pending());
        assert_eq!(ppu.state().current_character_dma_table_address(), None);
    }

    #[test]
    fn failed_character_dma_rolls_back_bytes_written_by_earlier_commands() {
        let mut ppu = Cps3Ppu::default();
        let graphics = [0xa5_u8; 16];
        // Command 0 copies 16 bytes across a 4 KiB page boundary; command 1 reads past the
        // synthetic source and fails after command 0 has already written.
        ppu.write_character_word(0, 1);
        ppu.write_character_word(1, 0x0ff8 >> 3);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0);
        ppu.write_character_word(4, 0x4000 >> 3);
        ppu.write_character_word(5, (0x0040_0000 + 0x100) >> 1);
        ppu.write_character_word(6, 0x0100_0000);
        Arc::make_mut(&mut ppu.character_ram)[0x0ffc] = 0x11;
        Arc::make_mut(&mut ppu.character_ram)[0x1004] = 0x22;
        let before = ppu.character_ram.clone();
        trigger_character_dma(&mut ppu);

        assert_eq!(
            ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied()),
            Err(Cps3PpuError::CharacterDmaGraphicsSourceUnmapped { address: 0x100 })
        );
        assert!(
            ppu.character_ram == before,
            "a failed DMA must not leave partial writes"
        );
        assert!(!ppu.state().character_dma_pending());
    }
    #[test]
    fn palette_dma_combines_register_lanes_copies_raw_words_and_completes_on_board_time() {
        let mut ppu = Cps3Ppu::default();
        let graphics = [0x12, 0x34, 0x56, 0x78];

        ppu.write_u16(CPS3_PPU_PALETTE_DMA_ADDRESS, 0x0020_u16.to_be_bytes())
            .unwrap();
        ppu.write_u16(CPS3_PPU_PALETTE_DMA_ADDRESS + 2, 0x0000_u16.to_be_bytes())
            .unwrap();
        assert_eq!(ppu.state().palette_dma_source(), 0x0020_0000);
        ppu.write_u8(CPS3_PPU_PALETTE_DMA_ADDRESS + 7, 0).unwrap();
        ppu.write_u16(CPS3_PPU_PALETTE_DMA_ADDRESS + 8, 0x0000_u16.to_be_bytes())
            .unwrap();
        ppu.write_u16(CPS3_PPU_PALETTE_DMA_ADDRESS + 10, 0x0000_u16.to_be_bytes())
            .unwrap();
        ppu.write_u16(CPS3_PPU_PALETTE_DMA_ADDRESS + 12, 0x0002_u16.to_be_bytes())
            .unwrap();
        assert_eq!(ppu.state().palette_dma_length(), 2);
        assert!(!ppu.state().palette_dma_pending());
        ppu.write_u8(CPS3_PPU_PALETTE_DMA_ADDRESS + 15, 2).unwrap();
        assert_eq!(ppu.state().palette_dma_control(), 0x0002_0002);

        ppu.run_pending_palette_dma(|address| graphics.get(address as usize).copied())
            .expect("the explicit graphics pair covers both palette words");
        assert_eq!(
            ppu.read_u32(CPS3_COLOUR_RAM_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0x1234_5678)
        );
        assert_eq!(ppu.state().dma_status(), 4);
        assert!(ppu.state().palette_dma_pending());
        assert_eq!(
            ppu.state().character_palette_dma_remaining_microseconds(),
            Some(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS)
        );
        ppu.advance_time(CPS3_PPU_PALETTE_DMA_COMPLETION_MICROSECONDS);
        assert!(!ppu.state().palette_dma_pending());
    }

    #[test]
    fn palette_dma_preflight_applies_fade_and_rejects_missing_source_without_partial_writes() {
        let mut ppu = Cps3Ppu::default();
        ppu.write_u16(CPS3_COLOUR_RAM_BASE_ADDRESS, 0xbeef_u16.to_be_bytes())
            .unwrap();
        ppu.write_u32(CPS3_PPU_PALETTE_DMA_ADDRESS, 0x0020_0000_u32.to_be_bytes())
            .unwrap();
        ppu.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 8,
            0x5000_0000_u32.to_be_bytes(),
        )
        .unwrap();
        ppu.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 12,
            0x0001_0002_u32.to_be_bytes(),
        )
        .unwrap();

        assert_eq!(
            ppu.run_pending_palette_dma(|_| None),
            Err(Cps3PpuError::PaletteDmaGraphicsSourceUnmapped { address: 2 })
        );
        assert_eq!(
            ppu.read_u16(CPS3_COLOUR_RAM_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0xbeef)
        );
        assert!(!ppu.state().palette_dma_pending());

        ppu.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 12,
            0x0001_0002_u32.to_be_bytes(),
        )
        .unwrap();
        let graphics = [0, 0, 0x00, 0x1f];
        ppu.run_pending_palette_dma(|address| graphics.get(address as usize).copied())
            .expect("one source word is available after complete preflight");
        assert_eq!(
            ppu.read_u16(CPS3_COLOUR_RAM_BASE_ADDRESS + 2, Sh2Endianness::Big),
            Some(0x000f)
        );
    }

    #[test]
    fn palette_dma_masks_each_destination_word_across_colour_ram() {
        let mut ppu = Cps3Ppu::default();
        let graphics = [0x12, 0x34, 0x56, 0x78];
        ppu.write_u32(CPS3_PPU_PALETTE_DMA_ADDRESS, 0x0020_0000_u32.to_be_bytes())
            .unwrap();
        ppu.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 4,
            0x0001_ffff_u32.to_be_bytes(),
        )
        .unwrap();
        ppu.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 12,
            0x0002_0002_u32.to_be_bytes(),
        )
        .unwrap();

        ppu.run_pending_palette_dma(|address| graphics.get(address as usize).copied())
            .expect("two raw palette words are available across the masked destination edge");

        assert_eq!(
            ppu.read_u16(CPS3_COLOUR_RAM_BASE_ADDRESS + 2, Sh2Endianness::Big),
            Some(0x1234)
        );
        assert_eq!(
            ppu.read_u16(
                CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS - 4,
                Sh2Endianness::Big,
            ),
            Some(0x5678)
        );
    }

    #[test]
    fn character_and_palette_dma_share_one_resettable_completion_timer() {
        let mut ppu = Cps3Ppu::default();
        let graphics = [0_u8; 8];
        ppu.write_character_word(0, 0);
        ppu.write_character_word(1, 0);
        ppu.write_character_word(2, 0x0040_0000 >> 1);
        ppu.write_character_word(3, 0x0100_0000);
        trigger_character_dma(&mut ppu);
        ppu.run_pending_character_dma(|address| graphics.get(address as usize).copied())
            .expect("the raw character transfer has a complete synthetic source");

        ppu.advance_time(60);
        assert_eq!(ppu.state().dma_status(), 2);
        assert_eq!(
            ppu.state().character_palette_dma_remaining_microseconds(),
            Some(40)
        );

        ppu.write_u32(CPS3_PPU_PALETTE_DMA_ADDRESS, 0x0020_0000_u32.to_be_bytes())
            .unwrap();
        ppu.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 12,
            0x0001_0002_u32.to_be_bytes(),
        )
        .unwrap();
        ppu.run_pending_palette_dma(|address| graphics.get(address as usize).copied())
            .expect("the palette transfer resets the common completion deadline");

        assert_eq!(ppu.state().dma_status(), 6);
        assert!(ppu.state().character_dma_pending());
        assert!(ppu.state().palette_dma_pending());
        assert_eq!(
            ppu.state().character_palette_dma_remaining_microseconds(),
            Some(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS)
        );
        ppu.advance_time(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS - 1);
        assert_eq!(ppu.state().dma_status(), 6);
        ppu.advance_time(1);
        assert_eq!(ppu.state().dma_status(), 0);
        assert!(!ppu.state().character_dma_pending());
        assert!(!ppu.state().palette_dma_pending());
    }

    fn trigger_character_dma(ppu: &mut Cps3Ppu) {
        ppu.write_u16(CPS3_PPU_CHARACTER_DMA_ADDRESS + 2, 0_u16.to_be_bytes())
            .expect("synthetic command list selects the first character-RAM words");
        ppu.write_u16(CPS3_PPU_CHARACTER_DMA_ADDRESS + 4, 0x0040_u16.to_be_bytes())
            .expect("synthetic trigger uses the character-DMA MSB word lane");
    }

    #[test]
    fn write_only_ppu_register_groups_read_zero_without_exposing_retained_values() {
        let mut ppu = Cps3Ppu::default();

        assert_eq!(
            ppu.read_u32(CPS3_PPU_REGISTER_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0)
        );
        assert_eq!(
            ppu.read_u16(CPS3_PPU_REGISTER_BASE_ADDRESS + 6, Sh2Endianness::Big),
            Some(0)
        );
        for offset in [0x001f, 0x0020, 0x005f, 0x0060, 0x007f] {
            assert_eq!(
                ppu.read_u8(CPS3_PPU_REGISTER_BASE_ADDRESS + offset),
                Some(0),
                "write-only PPU register at offset {offset:#04x} reads as the exact map default"
            );
        }
        ppu.write_u16(
            CPS3_PPU_REGISTER_BASE_ADDRESS + 0x006a,
            0xbeef_u16.to_be_bytes(),
        )
        .expect("the retained full-screen-zoom register write is mapped");
        assert_eq!(
            ppu.retained_byte(CPS3_PPU_REGISTER_BASE_ADDRESS + 0x006a),
            Some(0xbe)
        );
        assert_eq!(
            ppu.read_u16(CPS3_PPU_REGISTER_BASE_ADDRESS + 0x006a, Sh2Endianness::Big),
            Some(0),
            "write-only PPU state remains visible only to a later renderer"
        );
        assert_eq!(
            ppu.read_u32(CPS3_PPU_REGISTER_BASE_ADDRESS + 4, Sh2Endianness::Big),
            Some(0)
        );
        assert_eq!(
            ppu.read_u16(CPS3_PPU_DMA_STATUS_ADDRESS, Sh2Endianness::Big),
            Some(0)
        );
        assert_eq!(ppu.read_u8(CPS3_PPU_DMA_STATUS_ADDRESS), Some(0));
        assert_eq!(
            ppu.read_u8(CPS3_PPU_DMA_STATUS_END_EXCLUSIVE_ADDRESS),
            Some(0),
            "the byte immediately after DMA status is still inside the first write-only group"
        );
        assert_eq!(
            ppu.read_u16(CPS3_PPU_DMA_STATUS_ADDRESS + 1, Sh2Endianness::Big),
            None,
            "a word spanning the readable DMA-status lane and write-only lane is not fabricated"
        );
        assert_eq!(
            ppu.read_u32(CPS3_PPU_DMA_STATUS_ADDRESS, Sh2Endianness::Big),
            None
        );
        assert_eq!(
            ppu.read_u8(CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS),
            Some(0),
            "the next exact PPU control aperture starts immediately after the register groups"
        );
    }

    #[test]
    fn write_only_ppu_control_apertures_read_zero_without_claiming_their_gaps() {
        let ppu = Cps3Ppu::default();

        for (name, base_address, end_exclusive_address) in [
            (
                "sprite-list DMA control",
                CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
                CPS3_PPU_SPRITE_LIST_DMA_CONTROL_END_EXCLUSIVE_ADDRESS,
            ),
            (
                "character-RAM bank control",
                CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS,
                CPS3_PPU_CHARACTER_RAM_BANK_END_EXCLUSIVE_ADDRESS,
            ),
            (
                "graphics flash bank control",
                CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
                CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS,
            ),
            (
                "character DMA control",
                CPS3_PPU_CHARACTER_DMA_ADDRESS,
                CPS3_PPU_CHARACTER_DMA_END_EXCLUSIVE_ADDRESS,
            ),
            (
                "palette DMA control",
                CPS3_PPU_PALETTE_DMA_ADDRESS,
                CPS3_PPU_PALETTE_DMA_END_EXCLUSIVE_ADDRESS,
            ),
        ] {
            assert_eq!(
                ppu.read_u8(base_address),
                Some(0),
                "{name} starts as an exact write-only PPU aperture"
            );
            assert_eq!(
                ppu.read_u16(base_address, Sh2Endianness::Big),
                Some(0),
                "{name} accepts aligned word reads as the map default"
            );
            assert_eq!(
                ppu.read_u32(base_address, Sh2Endianness::Big),
                Some(0),
                "{name} accepts aligned longword reads as the map default"
            );
            assert_eq!(
                ppu.read_u8(end_exclusive_address - 1),
                Some(0),
                "the final byte of {name} remains inside that exact aperture"
            );
        }

        assert_eq!(
            ppu.read_u8(CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS),
            None,
            "the PPU itself does not claim the separately modelled unselected-bus gap"
        );
        assert_eq!(
            ppu.read_u8(CPS3_PPU_CHARACTER_DMA_END_EXCLUSIVE_ADDRESS),
            None,
            "the PPU does not manufacture a mapping for the gap before palette DMA"
        );
    }

    #[test]
    fn sprite_ram_maps_exact_big_endian_transactions() {
        let mut ppu = Cps3Ppu::default();

        assert_eq!(
            ppu.write_u32(CPS3_SPRITE_RAM_BASE_ADDRESS, 0x1234_5678_u32.to_be_bytes()),
            Ok(true)
        );
        assert_eq!(
            ppu.read_u32(CPS3_SPRITE_RAM_BASE_ADDRESS, Sh2Endianness::Big),
            Some(0x1234_5678)
        );
        assert_eq!(
            ppu.read_u16(CPS3_SPRITE_RAM_BASE_ADDRESS + 2, Sh2Endianness::Big),
            Some(0x5678)
        );
        assert_eq!(
            ppu.write_u8(CPS3_SPRITE_RAM_END_EXCLUSIVE_ADDRESS, 0xff),
            Ok(true)
        );
        assert_eq!(ppu.read_u8(CPS3_COLOUR_RAM_BASE_ADDRESS), Some(0xff));
    }

    #[test]
    fn sprite_list_dma_snapshots_main_sublist_and_gscroll_on_the_exact_falling_edge() {
        let mut ppu = Cps3Ppu::default();
        let main_record = [0x0001_0004, 0x1122_3344, 0x5566_7788, 0x99aa_bbcc];
        let terminator = [0x8000_0000, 0, 0, 0];
        let sublist = [0x0102_0304, 0x1112_1314, 0x2122_2324, 0x3132_3334];

        for (index, value) in main_record.into_iter().enumerate() {
            ppu.write_sprite_ram_u32(index * 4, value);
        }
        for (index, value) in terminator.into_iter().enumerate() {
            ppu.write_sprite_ram_u32(16 + index * 4, value);
        }
        for (index, value) in sublist.into_iter().enumerate() {
            ppu.write_sprite_ram_u32(64 + index * 4, value);
        }
        for offset in 0..CPS3_PPU_GSCROLL_BUFFER_BYTE_LEN {
            assert_eq!(
                ppu.write_u8(CPS3_PPU_REGISTER_BASE_ADDRESS + offset as u32, offset as u8,),
                Ok(true)
            );
        }

        assert_eq!(
            ppu.write_u16(
                CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2,
                9_u16.to_be_bytes(),
            ),
            Ok(true)
        );
        assert!(!ppu.state().sprite_list_dma_pending());
        assert_eq!(
            ppu.write_u16(
                CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2,
                8_u16.to_be_bytes(),
            ),
            Ok(true)
        );

        assert_eq!(ppu.state().sprite_list_dma_control(), 8);
        assert_eq!(ppu.state().dma_status(), 1);
        assert!(ppu.state().sprite_list_dma_pending());
        for (index, expected) in main_record.into_iter().enumerate() {
            assert_eq!(ppu.sprite_list_u32(index * 4), expected);
        }
        for (index, expected) in terminator.into_iter().enumerate() {
            assert_eq!(ppu.sprite_list_u32(16 + index * 4), expected);
        }
        for (index, expected) in sublist.into_iter().enumerate() {
            assert_eq!(ppu.sprite_list_u32(64 + index * 4), expected);
        }
        for offset in 0..CPS3_PPU_GSCROLL_BUFFER_BYTE_LEN {
            assert_eq!(ppu.gscroll_buffer_byte(offset), offset as u8);
        }

        ppu.write_sprite_ram_u32(64, 0xdead_beef);
        ppu.write_u16(
            CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2,
            9_u16.to_be_bytes(),
        )
        .unwrap();
        ppu.write_u16(
            CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2,
            8_u16.to_be_bytes(),
        )
        .unwrap();
        assert_eq!(ppu.sprite_list_u32(64), sublist[0]);

        ppu.advance_time(CPS3_PPU_SPRITE_LIST_DMA_COMPLETION_MICROSECONDS - 1);
        assert!(ppu.state().sprite_list_dma_pending());

        ppu.advance_time(1);
        assert!(!ppu.state().sprite_list_dma_pending());
    }

    #[test]
    fn invalid_sprite_sublist_span_is_rejected_before_any_snapshot_mutation() {
        let mut ppu = Cps3Ppu::default();
        ppu.write_sprite_ram_u32(0, 0x01ff_7fff);
        ppu.write_u16(
            CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2,
            9_u16.to_be_bytes(),
        )
        .unwrap();

        assert_eq!(
            ppu.write_u16(
                CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2,
                8_u16.to_be_bytes(),
            ),
            Err(Cps3PpuError::SpriteListSourceOutOfBounds {
                word_offset: 0x1fffc,
                word_count: 0x7fc,
            })
        );
        assert_eq!(ppu.state().sprite_list_dma_control(), 8);
        assert!(!ppu.state().sprite_list_dma_pending());
        assert_eq!(ppu.sprite_list_u32(0), 0x8000_0000);
    }
}
