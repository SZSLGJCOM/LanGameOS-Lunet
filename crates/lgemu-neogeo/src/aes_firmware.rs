//! Neo Geo AES console BIOS as an alternative to MVS motherboard firmware.
//!
//! The AES console has no Z80 BIOS (SM1) and no system fix ROM (SFIX): the
//! console runs the cartridge M1 and S ROMs directly and only the 68000 BIOS
//! lives on the motherboard. Mapping that onto the shared MVS board model
//! places the cartridge's own M1/S images in the audio and fixed firmware
//! slots, so either latch position selects the same bytes, exactly as on the
//! console. The motherboard `000-lo.lo` zoom ROM is resolved alongside.

use std::path::Path;

use arcade_set_media::{
    ARCADE_SET_MANIFEST_SCHEMA, ArcadeSetBinding, ArcadeSetManifest, ArcadeSetResolveLimits,
    RomMemberSource, RomRequirement, SetArchiveRole, SetArchiveSpec,
    resolve_set_for_binding_with_control,
};
use sha2::{Digest, Sha256};

use crate::{
    MVS_AUDIO_BIOS_MAX_BYTES, MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_SYSTEM_FIXED_LAYER_BYTES,
    NEOGEO_MVS_RESEARCH_PLATFORM_ID, NeoGeoMvsCartridge, NeoGeoMvsCartridgeRegion,
    NeoGeoMvsSystemFirmware, NeoGeoMvsSystemFirmwareError,
};

/// MAME set holding the console BIOS images.
pub const NEOGEO_AES_CONSOLE_SET_ID: &str = "aes";
pub const NEOGEO_AES_CONSOLE_ARCHIVE_FILE_NAME: &str = "aes.zip";
const AES_BIOS_BYTES: usize = 0x2_0000;
const ZOOM_ROM_BYTES: usize = 0x2_0000;
const ARCHIVE_ID: &str = "selected";

/// Console BIOS revisions accepted from `aes.zip` (MAME `neo-epo.bin` /
/// `neo-po.bin`), in preference order.
const AES_BIOS_IMAGES: [(&str, &str); 2] = [
    ("neo-epo.bin", "1b3b22092f30c4d1b2c15f04d1670eb1e9fbea07"),
    ("neo-po.bin", "4e4a440cae46f3889d20234aebd7f8d5f522e22c"),
];
const ZOOM_ROM: (&str, &str) = ("000-lo.lo", "5992277debadeb64d1c1c64b0a92d9293eaf7e4a");

/// Resolved AES console motherboard media.
#[derive(Clone)]
pub struct NeoGeoAesConsoleBios {
    bios_member: &'static str,
    main_bios_cpu_view: Vec<u8>,
    zoom_rom: Vec<u8>,
    content_identity_sha256: [u8; 32],
}

impl std::fmt::Debug for NeoGeoAesConsoleBios {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NeoGeoAesConsoleBios")
            .field("bios_member", &self.bios_member)
            .finish_non_exhaustive()
    }
}

fn manifest_for(bios: (&str, &str)) -> ArcadeSetManifest {
    let role = |id: &str, (member, sha1): (&str, &str), size: usize| RomRequirement {
        id: id.to_owned(),
        size: size as u64,
        expected_sha1: Some(sha1.to_owned()),
        expected_sha256: None,
        sources: vec![RomMemberSource {
            archive_id: ARCHIVE_ID.to_owned(),
            member_path: member.to_owned(),
        }],
    };
    ArcadeSetManifest {
        schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
        selected_set_id: NEOGEO_AES_CONSOLE_SET_ID.to_owned(),
        board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
        archives: vec![SetArchiveSpec {
            archive_id: ARCHIVE_ID.to_owned(),
            file_name: NEOGEO_AES_CONSOLE_ARCHIVE_FILE_NAME.to_owned(),
            role: SetArchiveRole::Selected,
        }],
        roms: vec![
            role("main_bios", bios, AES_BIOS_BYTES),
            role("zoom_rom", ZOOM_ROM, ZOOM_ROM_BYTES),
        ],
        disks: Vec::new(),
    }
}

impl NeoGeoAesConsoleBios {
    /// Resolves `aes.zip` under `media_root` with the shared bounded ZIP policy.
    pub fn resolve_from_media_root(
        media_root: &Path,
    ) -> Result<Self, NeoGeoMvsSystemFirmwareError> {
        let binding = ArcadeSetBinding::new(
            NEOGEO_MVS_RESEARCH_PLATFORM_ID,
            NEOGEO_AES_CONSOLE_SET_ID.to_owned(),
        )
        .map_err(|error| NeoGeoMvsSystemFirmwareError::InvalidManifest {
            reason: error.to_string(),
        })?;
        let mut failures = Vec::new();
        for bios in AES_BIOS_IMAGES {
            let resolved = resolve_set_for_binding_with_control(
                media_root,
                &binding,
                &manifest_for(bios),
                ArcadeSetResolveLimits::default(),
                |_, _| false,
            );
            match resolved {
                Ok(set) => {
                    let mut main = None;
                    let mut zoom = None;
                    for rom in set.roms {
                        match rom.id.as_str() {
                            "main_bios" => main = Some(rom.bytes),
                            "zoom_rom" => zoom = Some(rom.bytes),
                            _ => {}
                        }
                    }
                    let (Some(main), Some(zoom)) = (main, zoom) else {
                        failures.push(format!("{}: resolved set lacks a role", bios.0));
                        continue;
                    };
                    return Ok(Self::from_raw(
                        bios.0,
                        &main,
                        zoom,
                        set.content_identity_sha256,
                    ));
                }
                Err(reason) => failures.push(format!("{}: {reason}", bios.0)),
            }
        }
        Err(NeoGeoMvsSystemFirmwareError::MediaResolution {
            reason: failures.join("; "),
        })
    }

    fn from_raw(
        bios_member: &'static str,
        raw_bios: &[u8],
        zoom_rom: Vec<u8>,
        content_identity_sha256: [u8; 32],
    ) -> Self {
        // MAME ROM_LOAD16_WORD_SWAP: the dump stores each word byte-swapped.
        let mut main_bios_cpu_view = raw_bios.to_vec();
        for pair in main_bios_cpu_view.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
        Self {
            bios_member,
            main_bios_cpu_view,
            zoom_rom,
            content_identity_sha256,
        }
    }

    pub fn bios_member(&self) -> &str {
        self.bios_member
    }

    /// Motherboard `000-lo.lo` bytes for [`crate::NeoGeoMvsExecutionProbe::bind_zoom_y_rom`].
    pub fn zoom_rom(&self) -> &[u8] {
        &self.zoom_rom
    }

    /// Builds board firmware for one cartridge: console BIOS plus the
    /// cartridge's own M1 and S images in the audio/fixed slots.
    pub fn firmware_for_cartridge(
        &self,
        cartridge: &NeoGeoMvsCartridge,
    ) -> Result<NeoGeoMvsSystemFirmware, NeoGeoMvsSystemFirmwareError> {
        let missing = |region: &str| NeoGeoMvsSystemFirmwareError::MediaResolution {
            reason: format!("AES console needs the cartridge {region} region"),
        };
        let audio = cartridge
            .region_bytes(NeoGeoMvsCartridgeRegion::AudioProgram)
            .ok_or_else(|| missing("M1 audio program"))?;
        let fixed = cartridge
            .region_bytes(NeoGeoMvsCartridgeRegion::FixedLayer)
            .ok_or_else(|| missing("S fixed layer"))?;
        let audio = mirrored_window(
            audio,
            MVS_AUDIO_BIOS_VISIBLE_BYTES,
            MVS_AUDIO_BIOS_MAX_BYTES,
        )
        .ok_or_else(|| missing("non-empty M1 audio program"))?;
        let fixed = mirrored_window(
            fixed,
            MVS_SYSTEM_FIXED_LAYER_BYTES,
            MVS_SYSTEM_FIXED_LAYER_BYTES,
        )
        .ok_or_else(|| missing("non-empty S fixed layer"))?;

        let mut source = Sha256::new();
        source.update(b"langameos.neogeo-aes.console-firmware.v1\0");
        source.update(self.content_identity_sha256);
        source.update(cartridge.cartridge_identity_sha256());
        let mut fingerprint = Sha256::new();
        fingerprint.update(b"langameos.neogeo-aes.console-firmware-map.v1\0");
        fingerprint.update(self.bios_member.as_bytes());
        NeoGeoMvsSystemFirmware::from_cpu_images(
            NEOGEO_AES_CONSOLE_SET_ID,
            source.finalize().into(),
            fingerprint.finalize().into(),
            [self.main_bios_cpu_view.clone(), audio, fixed],
        )
    }
}

/// The first `max` bytes of `bytes`, mirrored up to at least `min` bytes,
/// as the address decoder repeats a smaller ROM.
fn mirrored_window(bytes: &[u8], min: usize, max: usize) -> Option<Vec<u8>> {
    if bytes.is_empty() {
        return None;
    }
    let mut window = bytes[..bytes.len().min(max)].to_vec();
    let chunk = window.len();
    while window.len() < min {
        let take = chunk.min(min - window.len());
        window.extend_from_within(..take);
    }
    Some(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_roms_mirror_and_large_roms_truncate_to_the_slot() {
        assert_eq!(
            mirrored_window(&[1, 2], 6, 8).unwrap(),
            vec![1, 2, 1, 2, 1, 2]
        );
        assert_eq!(mirrored_window(&[1, 2, 3, 4], 2, 3).unwrap(), vec![1, 2, 3]);
        assert!(mirrored_window(&[], 2, 3).is_none());
    }

    #[test]
    fn console_bios_is_word_swapped_into_the_cpu_view() {
        let bios = NeoGeoAesConsoleBios::from_raw(
            "neo-epo.bin",
            &[0x34, 0x12, 0x78, 0x56],
            vec![],
            [0; 32],
        );
        assert_eq!(bios.main_bios_cpu_view, vec![0x12, 0x34, 0x56, 0x78]);
    }

    #[test]
    fn manifest_names_the_mame_console_members() {
        let manifest = manifest_for(AES_BIOS_IMAGES[0]);
        assert_eq!(manifest.archives[0].file_name, "aes.zip");
        assert_eq!(manifest.roms[0].sources[0].member_path, "neo-epo.bin");
        assert_eq!(manifest.roms[1].sources[0].member_path, "000-lo.lo");
    }
}
