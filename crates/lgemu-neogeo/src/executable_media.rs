//! Immutable MVS motherboard-and-cartridge media binding.
//!
//! A cartridge remains raw game media and system firmware remains raw
//! motherboard media until both are explicitly bound here.  This boundary is
//! intentionally generic: it rejects undersized views rather than guessing
//! cartridge protection, decryption, region, or board revisions.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::{
    MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES, NeoGeoMvsCartridge,
    NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionImage, NeoGeoMvsSystemFirmware,
    NeoGeoMvsSystemFirmwareRegion,
};

pub const NEOGEO_MVS_EXECUTABLE_MEDIA_CONTRACT_ID: &str =
    "langameos.neogeo-mvs.executable-media.v1";
pub const MVS_EXECUTABLE_MAIN_PROGRAM_MIN_BYTES: usize = 0x10_0000;
pub const MVS_EXECUTABLE_AUDIO_PROGRAM_MIN_BYTES: usize = 0x01_0000;

/// Immutable media inputs required by the generic MVS board windows.  The
/// `Arc` ownership makes independently wired CPU devices share large cartridge
/// regions without copying them.
#[derive(Clone, PartialEq, Eq)]
pub struct NeoGeoMvsExecutableMedia {
    cartridge: Arc<NeoGeoMvsCartridge>,
    firmware: Arc<NeoGeoMvsSystemFirmware>,
    identity_sha256: [u8; 32],
}

impl fmt::Debug for NeoGeoMvsExecutableMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsExecutableMedia")
            .field("cartridge_set_id", &self.cartridge.selected_set_id())
            .field("firmware_set_id", &self.firmware.selected_set_id())
            .field("identity", &"<redacted>")
            .finish()
    }
}

impl NeoGeoMvsExecutableMedia {
    pub fn new(
        cartridge: NeoGeoMvsCartridge,
        firmware: NeoGeoMvsSystemFirmware,
    ) -> Result<Self, NeoGeoMvsExecutableMediaError> {
        validate_cartridge_region(
            &cartridge,
            NeoGeoMvsCartridgeRegion::MainProgram,
            MVS_EXECUTABLE_MAIN_PROGRAM_MIN_BYTES,
        )?;
        validate_cartridge_region(
            &cartridge,
            NeoGeoMvsCartridgeRegion::AudioProgram,
            MVS_EXECUTABLE_AUDIO_PROGRAM_MIN_BYTES,
        )?;
        validate_firmware_region(
            &firmware,
            NeoGeoMvsSystemFirmwareRegion::MainBios,
            MVS_MAIN_BIOS_VISIBLE_BYTES,
        )?;
        validate_firmware_region(
            &firmware,
            NeoGeoMvsSystemFirmwareRegion::AudioBios,
            MVS_AUDIO_BIOS_VISIBLE_BYTES,
        )?;
        validate_firmware_region(
            &firmware,
            NeoGeoMvsSystemFirmwareRegion::SystemFixedLayer,
            crate::MVS_SYSTEM_FIXED_LAYER_BYTES,
        )?;

        let cartridge = Arc::new(cartridge);
        let firmware = Arc::new(firmware);
        let identity_sha256 = media_identity(&cartridge, &firmware);
        Ok(Self {
            cartridge,
            firmware,
            identity_sha256,
        })
    }

    /// ROM-free motherboard-and-cartridge binding for host NVRAM tests.
    /// Regions are blank synthetic images, not product firmware or game ROMs.
    pub(crate) fn rom_free_host_fixture() -> Result<Self, String> {
        let mut regions = BTreeMap::new();
        for (region, bytes) in [
            (
                NeoGeoMvsCartridgeRegion::MainProgram,
                vec![0; MVS_EXECUTABLE_MAIN_PROGRAM_MIN_BYTES],
            ),
            (
                NeoGeoMvsCartridgeRegion::FixedLayer,
                vec![0; crate::MVS_SYSTEM_FIXED_LAYER_BYTES],
            ),
            (
                NeoGeoMvsCartridgeRegion::AudioProgram,
                vec![0; MVS_EXECUTABLE_AUDIO_PROGRAM_MIN_BYTES],
            ),
            (NeoGeoMvsCartridgeRegion::AdpcmA, vec![0]),
            (NeoGeoMvsCartridgeRegion::Sprites, vec![0]),
        ] {
            let digest = Sha256::digest(&bytes).into();
            regions.insert(
                region,
                NeoGeoMvsCartridgeRegionImage::new(bytes.into_boxed_slice(), digest),
            );
        }
        let cartridge = NeoGeoMvsCartridge::new(
            "rom-free-mvs-nvram-fixture".to_owned(),
            [0x51; 32],
            [0x72; 32],
            crate::assembly::cartridge_identity(
                "rom-free-mvs-nvram-fixture",
                [0x51; 32],
                [0x72; 32],
                &regions,
            ),
            regions,
        );
        let firmware = NeoGeoMvsSystemFirmware::from_cpu_images(
            "rom-free-mvs-firmware",
            [0x91; 32],
            [0x37; 32],
            [
                vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
                vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
                vec![0; crate::MVS_SYSTEM_FIXED_LAYER_BYTES],
            ],
        )
        .map_err(|error| format!("ROM-free MVS firmware fixture: {error}"))?;
        Self::new(cartridge, firmware).map_err(|error| format!("ROM-free MVS media fixture: {error}"))
    }

    pub fn cartridge(&self) -> &NeoGeoMvsCartridge {
        &self.cartridge
    }

    pub fn firmware(&self) -> &NeoGeoMvsSystemFirmware {
        &self.firmware
    }

    pub const fn identity_sha256(&self) -> &[u8; 32] {
        &self.identity_sha256
    }

    pub(crate) fn main_bios_bytes(&self) -> Result<&[u8], NeoGeoMvsExecutableMediaError> {
        required_firmware_bytes(
            &self.firmware,
            NeoGeoMvsSystemFirmwareRegion::MainBios,
            MVS_MAIN_BIOS_VISIBLE_BYTES,
        )
    }

    /// The validated main program (P ROM) view, shared so a bus resolves it once.
    pub(crate) fn main_program_shared(&self) -> Result<Arc<[u8]>, NeoGeoMvsExecutableMediaError> {
        required_cartridge_shared(
            &self.cartridge,
            NeoGeoMvsCartridgeRegion::MainProgram,
            MVS_EXECUTABLE_MAIN_PROGRAM_MIN_BYTES,
        )
    }

    /// The validated audio program (M1) view, shared so a bus resolves it once.
    pub(crate) fn audio_program_shared(&self) -> Result<Arc<[u8]>, NeoGeoMvsExecutableMediaError> {
        required_cartridge_shared(
            &self.cartridge,
            NeoGeoMvsCartridgeRegion::AudioProgram,
            MVS_EXECUTABLE_AUDIO_PROGRAM_MIN_BYTES,
        )
    }

    /// The validated main BIOS view of [`Self::main_bios_bytes`], shared so a bus resolves it
    /// once.
    pub(crate) fn main_bios_shared(&self) -> Result<Arc<[u8]>, NeoGeoMvsExecutableMediaError> {
        required_firmware_shared(
            &self.firmware,
            NeoGeoMvsSystemFirmwareRegion::MainBios,
            MVS_MAIN_BIOS_VISIBLE_BYTES,
        )
    }

    /// The validated audio BIOS view, shared so a bus resolves it once.
    pub(crate) fn audio_bios_shared(&self) -> Result<Arc<[u8]>, NeoGeoMvsExecutableMediaError> {
        required_firmware_shared(
            &self.firmware,
            NeoGeoMvsSystemFirmwareRegion::AudioBios,
            MVS_AUDIO_BIOS_VISIBLE_BYTES,
        )
    }

    /// One cartridge region's bytes, shared; `None` when the cartridge has no such region.
    pub(crate) fn cartridge_region_shared(
        &self,
        region: NeoGeoMvsCartridgeRegion,
    ) -> Option<Arc<[u8]>> {
        self.cartridge
            .region(region)
            .map(crate::NeoGeoMvsCartridgeRegionImage::shared_bytes)
    }

    #[cfg(test)]
    pub(crate) fn synthetic(
        main_program: Vec<u8>,
        audio_program: Vec<u8>,
        main_bios: Vec<u8>,
        audio_bios: Vec<u8>,
    ) -> Result<Self, NeoGeoMvsExecutableMediaError> {
        Self::synthetic_with_fixed_layers(
            main_program,
            vec![0; crate::MVS_SYSTEM_FIXED_LAYER_BYTES],
            audio_program,
            main_bios,
            audio_bios,
            vec![0; crate::MVS_SYSTEM_FIXED_LAYER_BYTES],
        )
    }

    #[cfg(test)]
    pub(crate) fn synthetic_with_fixed_layers(
        main_program: Vec<u8>,
        fixed_layer: Vec<u8>,
        audio_program: Vec<u8>,
        main_bios: Vec<u8>,
        audio_bios: Vec<u8>,
        system_fixed_layer: Vec<u8>,
    ) -> Result<Self, NeoGeoMvsExecutableMediaError> {
        let mut regions = BTreeMap::new();
        for (region, bytes) in [
            (NeoGeoMvsCartridgeRegion::MainProgram, main_program),
            (NeoGeoMvsCartridgeRegion::FixedLayer, fixed_layer),
            (NeoGeoMvsCartridgeRegion::AudioProgram, audio_program),
            (NeoGeoMvsCartridgeRegion::AdpcmA, vec![0]),
            (NeoGeoMvsCartridgeRegion::Sprites, vec![0]),
        ] {
            let digest = Sha256::digest(&bytes).into();
            regions.insert(
                region,
                NeoGeoMvsCartridgeRegionImage::new(bytes.into_boxed_slice(), digest),
            );
        }
        let cartridge = NeoGeoMvsCartridge::new(
            "synthetic_mvs_cartridge".to_owned(),
            [0x51; 32],
            [0x72; 32],
            crate::assembly::cartridge_identity(
                "synthetic_mvs_cartridge",
                [0x51; 32],
                [0x72; 32],
                &regions,
            ),
            regions,
        );
        let firmware =
            NeoGeoMvsSystemFirmware::synthetic(main_bios, audio_bios, system_fixed_layer)
                .map_err(NeoGeoMvsExecutableMediaError::SyntheticFirmware)?;
        Self::new(cartridge, firmware)
    }
}

/// Failure while binding independently verified system and cartridge media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsExecutableMediaError {
    MissingCartridgeRegion {
        region: NeoGeoMvsCartridgeRegion,
    },
    CartridgeRegionTooShort {
        region: NeoGeoMvsCartridgeRegion,
        required: usize,
        actual: usize,
    },
    MissingFirmwareRegion {
        region: NeoGeoMvsSystemFirmwareRegion,
    },
    FirmwareRegionTooShort {
        region: NeoGeoMvsSystemFirmwareRegion,
        required: usize,
        actual: usize,
    },
    #[cfg(test)]
    SyntheticFirmware(crate::NeoGeoMvsSystemFirmwareError),
}

impl fmt::Display for NeoGeoMvsExecutableMediaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCartridgeRegion { region } => write!(
                formatter,
                "MVS executable-media binding is missing required cartridge {} region",
                region.as_str()
            ),
            Self::CartridgeRegionTooShort {
                region,
                required,
                actual,
            } => write!(
                formatter,
                "MVS executable-media {} cartridge region has {actual:#x} bytes, needs at least {required:#x}",
                region.as_str()
            ),
            Self::MissingFirmwareRegion { region } => write!(
                formatter,
                "MVS executable-media binding is missing required {} firmware region",
                region.as_str()
            ),
            Self::FirmwareRegionTooShort {
                region,
                required,
                actual,
            } => write!(
                formatter,
                "MVS executable-media {} firmware region has {actual:#x} bytes, needs at least {required:#x}",
                region.as_str()
            ),
            #[cfg(test)]
            Self::SyntheticFirmware(error) => write!(
                formatter,
                "synthetic MVS firmware fixture is invalid: {error}"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsExecutableMediaError {}

fn validate_cartridge_region(
    cartridge: &NeoGeoMvsCartridge,
    region: NeoGeoMvsCartridgeRegion,
    minimum_bytes: usize,
) -> Result<(), NeoGeoMvsExecutableMediaError> {
    let Some(image) = cartridge.region(region) else {
        return Err(NeoGeoMvsExecutableMediaError::MissingCartridgeRegion { region });
    };
    if image.len() < minimum_bytes {
        return Err(NeoGeoMvsExecutableMediaError::CartridgeRegionTooShort {
            region,
            required: minimum_bytes,
            actual: image.len(),
        });
    }
    Ok(())
}

fn validate_firmware_region(
    firmware: &NeoGeoMvsSystemFirmware,
    region: NeoGeoMvsSystemFirmwareRegion,
    minimum_bytes: usize,
) -> Result<(), NeoGeoMvsExecutableMediaError> {
    let Some(image) = firmware.region(region) else {
        return Err(NeoGeoMvsExecutableMediaError::MissingFirmwareRegion { region });
    };
    if image.len() < minimum_bytes {
        return Err(NeoGeoMvsExecutableMediaError::FirmwareRegionTooShort {
            region,
            required: minimum_bytes,
            actual: image.len(),
        });
    }
    Ok(())
}

fn required_firmware_bytes(
    firmware: &NeoGeoMvsSystemFirmware,
    region: NeoGeoMvsSystemFirmwareRegion,
    minimum_bytes: usize,
) -> Result<&[u8], NeoGeoMvsExecutableMediaError> {
    validate_firmware_region(firmware, region, minimum_bytes)?;
    firmware
        .region_bytes(region)
        .ok_or(NeoGeoMvsExecutableMediaError::MissingFirmwareRegion { region })
}

fn required_cartridge_shared(
    cartridge: &NeoGeoMvsCartridge,
    region: NeoGeoMvsCartridgeRegion,
    minimum_bytes: usize,
) -> Result<Arc<[u8]>, NeoGeoMvsExecutableMediaError> {
    validate_cartridge_region(cartridge, region, minimum_bytes)?;
    cartridge
        .region(region)
        .map(crate::NeoGeoMvsCartridgeRegionImage::shared_bytes)
        .ok_or(NeoGeoMvsExecutableMediaError::MissingCartridgeRegion { region })
}

fn required_firmware_shared(
    firmware: &NeoGeoMvsSystemFirmware,
    region: NeoGeoMvsSystemFirmwareRegion,
    minimum_bytes: usize,
) -> Result<Arc<[u8]>, NeoGeoMvsExecutableMediaError> {
    validate_firmware_region(firmware, region, minimum_bytes)?;
    firmware
        .region(region)
        .map(crate::NeoGeoMvsSystemFirmwareRegionImage::shared_bytes)
        .ok_or(NeoGeoMvsExecutableMediaError::MissingFirmwareRegion { region })
}

fn media_identity(cartridge: &NeoGeoMvsCartridge, firmware: &NeoGeoMvsSystemFirmware) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"langameos.neogeo-mvs.executable-media.v1\0");
    digest.update(cartridge.cartridge_identity_sha256());
    digest.update(firmware.firmware_identity_sha256());
    digest.finalize().into()
}
