//! Research-only Neo Geo MVS cartridge, firmware, and generic board foundation.
//!
//! This crate accepts only an explicit, caller-owned `ArcadeSetManifest` and a
//! matching MVS cartridge-region mapping. System firmware is supplied through
//! a separate explicit manifest, never discovered from an archive name, ZIP
//! member name, CRC table, or generic driver database. The resulting regions
//! preserve raw storage boundaries; no program, sound, graphics, or sample
//! decryption is implied.
//!
//! MVS is registered in the Arcade product catalog; cartridge assembly still uses an explicit caller-owned manifest. This crate does
//! not own host import/launch policy. Its 68000/Z80 execution probe uses
//! explicit bound media, runs a scanline scheduler with LSPC vblank/timer/
//! cold-boot interrupts, composes sprites and the fixed layer, and produces
//! YM2610 stereo PCM. Qualification against commercial games remains separate work.

#![forbid(unsafe_code)]

mod aes_firmware;
mod assembly;
mod audio;
mod audio_cpu;
mod board;
mod cartridge;
mod cmc;
mod error;
mod executable_media;
mod execution_probe;
mod firmware;
mod fixed_layer;
mod generated_layouts;
mod input;
mod lspc;
mod main_cpu;
mod nvram;
mod palette;
mod palette_color;
mod protection;
mod research_layouts;
mod rtc;
mod sma;
mod sound_latch;
mod sprite_control;
mod sprite_renderer;
mod sprite_tile_descriptor;
mod video;
mod video_registers;
mod watchdog;
mod ym2610;
pub use ym2610::MVS_AUDIO_SAMPLE_RATE;

pub use audio::{
    MVS_YM2610_MAX_SAMPLE_ADDRESS, MVS_YM2610_SAMPLE_ADDRESS_BITS, NeoGeoMvsYm2610DataWrite,
    NeoGeoMvsYm2610PortSnapshot, NeoGeoMvsYm2610SampleBus, NeoGeoMvsYm2610SampleBusError,
};
pub use audio_cpu::{
    MVS_AUDIO_CPU_BANK_8000_END_ADDRESS, MVS_AUDIO_CPU_BANK_8000_START_ADDRESS,
    MVS_AUDIO_CPU_BANK_C000_END_ADDRESS, MVS_AUDIO_CPU_BANK_C000_START_ADDRESS,
    MVS_AUDIO_CPU_BANK_E000_END_ADDRESS, MVS_AUDIO_CPU_BANK_E000_START_ADDRESS,
    MVS_AUDIO_CPU_BANK_F000_END_ADDRESS, MVS_AUDIO_CPU_BANK_F000_START_ADDRESS,
    MVS_AUDIO_CPU_FIXED_PROGRAM_END_ADDRESS, MVS_AUDIO_CPU_RAM_BYTES,
    MVS_AUDIO_CPU_RAM_END_ADDRESS, MVS_AUDIO_CPU_RAM_START_ADDRESS, NeoGeoMvsAudioCpuBus,
    NeoGeoMvsAudioCpuBusError,
};
pub use board::{
    MVS_MAIN_CPU_SYSTEM_CONTROL_END_ADDRESS, MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS,
    NeoGeoMvsAudioProgramSource, NeoGeoMvsBoardWiring, NeoGeoMvsBoardWiringError,
    NeoGeoMvsFixedLayerSource, NeoGeoMvsSystemControlSnapshot, NeoGeoMvsVectorSource,
};

pub use aes_firmware::{
    NEOGEO_AES_CONSOLE_ARCHIVE_FILE_NAME, NEOGEO_AES_CONSOLE_SET_ID, NeoGeoAesConsoleBios,
};
pub use cartridge::{
    NEOGEO_MVS_CARTRIDGE_CONTRACT_ID, NEOGEO_MVS_MAX_REGION_BYTES, NEOGEO_MVS_MAX_REGION_LOADS,
    NEOGEO_MVS_MAX_TOTAL_REGION_BYTES, NEOGEO_MVS_RESEARCH_PLATFORM_ID, NeoGeoMvsCartridge,
    NeoGeoMvsCartridgeManifest, NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionImage,
    NeoGeoMvsCartridgeRegionPlan, NeoGeoMvsLoadByteOrder, NeoGeoMvsLoadTransform,
    NeoGeoMvsRegionLoad, NeoGeoMvsRegionLoadSource,
};
pub use error::NeoGeoMvsCartridgeError;
pub use executable_media::{
    MVS_EXECUTABLE_AUDIO_PROGRAM_MIN_BYTES, MVS_EXECUTABLE_MAIN_PROGRAM_MIN_BYTES,
    NEOGEO_MVS_EXECUTABLE_MEDIA_CONTRACT_ID, NeoGeoMvsExecutableMedia,
    NeoGeoMvsExecutableMediaError,
};
pub use execution_probe::{
    MVS_PRODUCT_FRAME_HEIGHT, MVS_PRODUCT_FRAME_RGBA_BYTES, MVS_PRODUCT_FRAME_WIDTH,
    NEOGEO_ROOM_STATE_SCHEMA_VERSION, NEOGEO_STATE_MAX_BYTES, NEOGEO_STATE_SCHEMA_VERSION,
    NeoGeoMvsExecutionFrameSummary, NeoGeoMvsExecutionProbe, NeoGeoMvsExecutionProbeError,
};
pub use firmware::{
    MVS_AUDIO_BIOS_MAX_BYTES, MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_MAX_BYTES,
    MVS_MAIN_BIOS_VISIBLE_BYTES, MVS_SYSTEM_FIXED_LAYER_BYTES,
    NEOGEO_MVS_SYSTEM_FIRMWARE_CONTRACT_ID, NeoGeoMvsSystemFirmware, NeoGeoMvsSystemFirmwareError,
    NeoGeoMvsSystemFirmwareLoadTransform, NeoGeoMvsSystemFirmwareManifest,
    NeoGeoMvsSystemFirmwareRegion, NeoGeoMvsSystemFirmwareRegionImage,
    NeoGeoMvsSystemFirmwareRegionPlan,
};
pub use fixed_layer::{
    MVS_FIXED_LAYER_LOGICAL_SCANLINES, MVS_FIXED_LAYER_LOGICAL_WIDTH, MVS_FIXED_LAYER_TILE_COLUMNS,
    MVS_FIXED_LAYER_TILE_ROWS, MVS_STANDARD_FIXED_LAYER_BYTES, NeoGeoMvsFixedLayerPixel,
    NeoGeoMvsFixedLayerRgbScanline, NeoGeoMvsFixedLayerSampleError, NeoGeoMvsFixedLayerScanline,
};
pub use generated_layouts::{
    NeoGeoGeneratedSet, generated_cartridge_manifest, neogeo_generated_set,
    neogeo_generated_set_ids,
};
pub use input::{NeoGeoMvsInputPort, NeoGeoMvsInputSnapshot};
pub use lspc::{
    MVS_COLD_BOOT_IRQ_LEVEL, MVS_FIRST_VISIBLE_SCANLINE, MVS_PIXELS_PER_SCANLINE,
    MVS_SCANLINES_PER_FRAME, MVS_TIMER_IRQ_LEVEL, MVS_VBLANK_IRQ_LEVEL, MVS_VBLANK_START_SCANLINE,
    NeoGeoMvsLspc,
};
pub use main_cpu::{
    MVS_MAIN_CPU_AUDIO_COIN_INPUT_END_ADDRESS, MVS_MAIN_CPU_AUDIO_COIN_INPUT_START_ADDRESS,
    MVS_MAIN_CPU_BANKED_PROGRAM_END_ADDRESS, MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS,
    MVS_MAIN_CPU_FIXED_PROGRAM_END_ADDRESS, MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS,
    MVS_MAIN_CPU_MAIN_BIOS_END_ADDRESS, MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS,
    MVS_MAIN_CPU_PALETTE_RAM_END_ADDRESS, MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS,
    MVS_MAIN_CPU_PLAYER_ONE_INPUT_END_ADDRESS, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS,
    MVS_MAIN_CPU_PLAYER_TWO_INPUT_END_ADDRESS, MVS_MAIN_CPU_PLAYER_TWO_INPUT_START_ADDRESS,
    MVS_MAIN_CPU_SAVE_RAM_BYTES, MVS_MAIN_CPU_SAVE_RAM_END_ADDRESS,
    MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS, MVS_MAIN_CPU_SYSTEM_INPUT_END_ADDRESS,
    MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS, MVS_MAIN_CPU_VIDEO_REGISTER_END_ADDRESS,
    MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS, MVS_MAIN_CPU_WORK_RAM_BYTES,
    MVS_MAIN_CPU_WORK_RAM_END_ADDRESS, MVS_MAIN_CPU_WORK_RAM_START_ADDRESS, MVS_MEMORY_CARD_BYTES,
    MVS_MEMORY_CARD_WINDOW_END_ADDRESS, MVS_MEMORY_CARD_WINDOW_START_ADDRESS, NeoGeoMvsMainCpuBus,
    NeoGeoMvsMainCpuBusError,
};
pub use nvram::{
    NEOGEO_NVRAM_MAX_BYTES, NEOGEO_NVRAM_SCHEMA_VERSION, NeoGeoMvsNvramError, export_nvram_bundle,
    import_nvram_bundle,
};
pub use palette::{
    MVS_PALETTE_RAM_BANKS, MVS_PALETTE_RAM_WORDS, MVS_PALETTE_RAM_WORDS_PER_BANK,
    NeoGeoMvsPaletteRam,
};
pub use palette_color::{
    NeoGeoMvsPaletteOutputMode, NeoGeoMvsPaletteRgb, NeoGeoMvsPaletteWordComponents,
    decode_mvs_palette_word, unpack_mvs_palette_word,
};
pub use protection::{KOF98_PROTECTION_WRITE_ADDRESS, apply_cartridge_decryption};
pub use research_layouts::{
    NEOGEO_KOF97_RESEARCH_ARCHIVE_FILE_NAME, NEOGEO_KOF97_RESEARCH_SET_ID,
    NEOGEO_MSLUG_RESEARCH_ARCHIVE_FILE_NAME, NEOGEO_MSLUG_RESEARCH_SET_ID,
    kof97_research_cartridge_manifest, mslug_research_cartridge_manifest,
    neo_geo_mvs_system_firmware_manifest, neo_geo_mvs_system_firmware_manifest_in_archive,
};
pub use rtc::{MVS_RTC_DEFAULT_TIME, MVS_RTC_INPUT_CLOCK_HZ, NeoGeoMvsRtc, NeoGeoMvsRtcTime};
pub use sound_latch::{
    MVS_MAIN_CPU_AUDIO_COMMAND_END_ADDRESS, MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS,
    NeoGeoMvsSoundCommandSnapshot, NeoGeoMvsSoundResponseSnapshot,
};
pub use sprite_control::{
    MVS_SPRITE_RAW_SCANLINES, MVS_SPRITES_PER_SCANLINE, NeoGeoMvsSpriteScanlineControl,
    NeoGeoMvsSpriteScanlineControlError, NeoGeoMvsSpriteScanlineControls,
    sample_mvs_sprite_scanline_controls,
};
pub use sprite_renderer::{
    MVS_MAX_SPRITES_PER_LINE, MVS_SPRITE_LINE_WIDTH, MVS_SPRITES_PER_SCREEN,
    MVS_ZOOM_Y_TABLE_BYTES, NeoGeoMvsSpriteLine, NeoGeoMvsSpriteSource, NeoGeoMvsZoomYTable,
};
pub use sprite_tile_descriptor::{
    MVS_SPRITE_TILES_PER_CONTROL, NeoGeoMvsSpriteAutoAnimationMode, NeoGeoMvsSpriteTileDescriptor,
    NeoGeoMvsSpriteTileDescriptorError, sample_mvs_sprite_tile_descriptor,
};
pub use video::{
    MVS_FIXED_LAYER_TILE_BYTES, MVS_FIXED_LAYER_TILE_HEIGHT, MVS_FIXED_LAYER_TILE_WIDTH,
    MVS_SPRITE_TILE_BYTES, MVS_SPRITE_TILE_HEIGHT, MVS_SPRITE_TILE_WIDTH, NeoGeoMvsFixedLayerTile,
    NeoGeoMvsFixedLayerTileRow, NeoGeoMvsSpriteTile, NeoGeoMvsVideoDecodeError,
    decode_mvs_fixed_layer_tile, decode_mvs_fixed_layer_tile_row, decode_mvs_sprite_tile,
    decode_mvs_sprite_tile_row,
};
pub use video_registers::{MVS_VIDEO_VRAM_WORDS, NeoGeoMvsVideoRegisters};
pub use watchdog::MVS_WATCHDOG_VBLANKS;

use emulator_research_boundary::ZeroCapabilityPolicy;
use lgemu_arcade_contract::{ArcadeBoardId, board_descriptor};

pub const NEOGEO_MVS_PRODUCT_BOARD_ID: ArcadeBoardId = ArcadeBoardId::SnkNeoGeoMvs;
#[deprecated(note = "NeoGeo MVS is product-registered; use NEOGEO_MVS_PRODUCT_BOARD_ID")]
pub const NEOGEO_MVS_RESEARCH_BOARD_ID: ArcadeBoardId = NEOGEO_MVS_PRODUCT_BOARD_ID;

pub const fn product_board_descriptor() -> &'static lgemu_arcade_contract::ArcadeBoardDescriptor {
    board_descriptor(NEOGEO_MVS_PRODUCT_BOARD_ID)
}

#[deprecated(note = "NeoGeo MVS is product-registered; use product_board_descriptor")]
pub const fn research_board_descriptor() -> &'static lgemu_arcade_contract::ArcadeBoardDescriptor {
    product_board_descriptor()
}

pub const fn host_policy() -> ZeroCapabilityPolicy {
    ZeroCapabilityPolicy
}

#[cfg(test)]
mod aes_boot_probe_tests;
#[cfg(test)]
mod tests;
