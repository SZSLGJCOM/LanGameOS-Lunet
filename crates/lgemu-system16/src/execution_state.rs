//! Media-bound, bounded board snapshots. ROM is retained by the running
//! instance; deserialization never supplies executable media or derived maps.
use super::*;
use langameos_codec::{ARTIFACT_HEADER_LEN, ArtifactFormat};
use sha2::{Digest, Sha256};

const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
/// Maximum encoded System16 state size, including the integrity envelope.
pub const SYSTEM16_MAX_SAVE_STATE_BYTES: usize = MAX_PAYLOAD_BYTES + ARTIFACT_HEADER_LEN;
const FORMAT: ArtifactFormat = ArtifactFormat::new(*b"LGS16V01", 2, MAX_PAYLOAD_BYTES);

pub(crate) fn media_digest(media: &System16ProductMedia) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"LanGame.System16.media.1");
    // Length-prefix every component so distinct segmentations cannot collide.
    for part in [
        media.layout_id.as_bytes(),
        media.program_set.as_bytes(),
        &media.program_rom,
        &media.tile_rom,
        &media.sprite_rom,
        &media.sound_rom,
        &media.n7751_program,
        &media.n7751_data,
    ] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.update([
        media.family as u8,
        media.sound_banking as u8,
        media.dip_switches.dsw1,
        media.dip_switches.dsw2,
    ]);
    hash.finalize().into()
}

impl System16ExecutionProbe {
    /// Captures all mutable CPU, device, video and sound state, including
    /// current outputs and pending device samples. No ROM bytes are embedded.
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        FORMAT
            .encode_serde::<MAX_PAYLOAD_BYTES, _>(self)
            .map_err(|error| format!("System16 state encode failed: {error}"))
    }

    /// Validates and stages the complete snapshot before replacing live state.
    /// Failed restores leave RAM, CPU state, outputs and mounted media intact.
    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > SYSTEM16_MAX_SAVE_STATE_BYTES {
            return Err("System16 state exceeds size limit".into());
        }
        let mut candidate: Self = FORMAT
            .decode_serde::<MAX_PAYLOAD_BYTES, _>(bytes)
            .map_err(|error| format!("System16 state decode failed: {error}"))?;
        if candidate.media_digest != self.media_digest || candidate.layout_id != self.layout_id {
            return Err("System16 state media or board layout mismatch".into());
        }
        if candidate.framebuffer_rgba.len() != SYSTEM16_PRODUCT_FRAME_RGBA_BYTES {
            return Err("System16 state framebuffer dimensions mismatch".into());
        }
        if candidate
            .last_main_cpu_fault
            .as_ref()
            .is_some_and(|fault| fault.detail.len() > 4096)
        {
            return Err("System16 state CPU fault description exceeds limit".into());
        }
        self.frame_clock.validate_state(&candidate.frame_clock)?;
        candidate.coins.validate_state()?;
        candidate.video.validate_state()?;
        candidate.bus.restore_media(&self.bus)?;
        candidate.sound_board.restore_media(&self.sound_board)?;
        *self = candidate;
        Ok(())
    }
}

#[cfg(test)]
#[path = "execution_state_tests.rs"]
mod tests;
