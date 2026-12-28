//! Sega System 16 product execution probe for LanGame OS.
//!
//! Product layouts:
//! - System 16A `shinobi`
//! - System 16B `altbeast` / `goldnaxe` (decrypted/bootleg program images)
//!
//! Assembles program/tile ROMs from a zip, resets the shared 68000 core on the
//! System 16A fixed map or, on System 16B, behind the Sega 315-5195 memory
//! mapper that the game's boot code programs, burns a bounded cycle
//! budget, and publishes a 320x224 RGBA framebuffer composed like MAME's
//! `screen_update` (tile/text layers, 16A/16B sprites, priority mixing,
//! shadow/hilight palette).
//! The Z80 sound board (shared `lgemu-z80` core, shared `lgemu-ym2151` FM
//! chip, and on System 16B the shared `lgemu-upd7759` ADPCM chip fed by
//! DRQ-driven Z80 NMIs) runs interleaved with the main CPU scanline by
//! scanline and catches up before every sound command; each frame publishes
//! 44.1 kHz mono audio. Cabinet controls follow MAME's `INPUT_PORTS` with a
//! timed coin pulse. System 16A sample playback runs the N7751 MCS-48 CPU,
//! 8243 ROM address ports and DAC through the shared audio resampler.

mod bus;
mod error;
mod execution_probe;
mod fd1089;
mod fd1094;
mod frame_clock;
mod i8751;
mod input;
mod io315_5296;
mod mapper;
mod math;
mod media;
mod media_rotation;
mod mix;
mod n7751;
mod palette;
mod ppi;
mod sound;
mod sprites;
mod system18_bus;
mod system18_machine;
mod system18_map;
mod system18_sound;
mod system18_video;
mod tilemap;
mod vdp315_5313;
mod video;

pub use bus::System16MainCpuBus;
pub use error::System16Error;
pub use execution_probe::{
    SYSTEM16_MAX_SAVE_STATE_BYTES, SYSTEM16_PRODUCT_FRAME_HEIGHT,
    SYSTEM16_PRODUCT_FRAME_MAIN_CYCLE_BUDGET, SYSTEM16_PRODUCT_FRAME_RGBA_BYTES,
    SYSTEM16_PRODUCT_FRAME_WIDTH, System16ExecutionFrameSummary, System16ExecutionProbe,
    System16MainCpuFault, System16MainCpuStop,
};
pub use input::{SYSTEM16_COIN_PULSE_FRAMES, System16FrameInput, System16PlayerInput};
pub use io315_5296::{Sega315_5296, Sega315_5296Output};
pub use media::{
    System16BoardExtras, System16BoardFamily, System16CustomIo, System16DipSwitches,
    System16McuSim, System16ProductMedia, System16SoundBanking,
};
pub use media_rotation::System16Rotation;
pub use sound::{SYSTEM16_AUDIO_SAMPLE_RATE, System16SoundBoard};
pub use system18_bus::{SYSTEM18_MAX_BUS_STATE_BYTES, System18MainBus};
pub use system18_machine::{System18Machine, System18Summary};
pub use system18_map::*;
pub use system18_sound::{
    SYSTEM18_SOUND_RAM_BYTES, SYSTEM18_SOUND_ROM_BYTES, System18SoundBoard, System18SoundBus,
};
pub use vdp315_5313::Sega315_5313;
