//! Caller-owned Neo Geo MVS system-firmware contract.
//!
//! MVS system firmware is motherboard media, not a cartridge region.  This
//! module binds the three raw firmware images required by the generic board
//! windows independently from a game cartridge: the 68000 BIOS, the Z80 SM1
//! BIOS, and the fixed-layer system image.  It does not discover a BIOS,
//! select a regional firmware, or associate one firmware set with a game.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use arcade_set_media::{
    ArcadeSetBinding, ArcadeSetManifest, ArcadeSetResolveLimits, ResolvedArcadeSet, ResolvedRom,
    resolve_set_for_binding_with_control,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::NEOGEO_MVS_RESEARCH_PLATFORM_ID;

pub const NEOGEO_MVS_SYSTEM_FIRMWARE_CONTRACT_ID: &str = "langameos.neogeo-mvs.system-firmware.v1";
pub const MVS_MAIN_BIOS_VISIBLE_BYTES: usize = 0x20_000;
pub const MVS_MAIN_BIOS_MAX_BYTES: usize = 0x80_000;
pub const MVS_AUDIO_BIOS_VISIBLE_BYTES: usize = 0x8_000;
pub const MVS_AUDIO_BIOS_MAX_BYTES: usize = 0x20_000;
pub const MVS_SYSTEM_FIXED_LAYER_BYTES: usize = 0x20_000;

/// Immutable MVS motherboard firmware roles.  They are intentionally not
/// interchangeable with the P/S/M/V/C cartridge roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeoGeoMvsSystemFirmwareRegion {
    MainBios,
    AudioBios,
    SystemFixedLayer,
}

impl NeoGeoMvsSystemFirmwareRegion {
    pub const ALL: [Self; 3] = [Self::MainBios, Self::AudioBios, Self::SystemFixedLayer];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MainBios => "main_bios",
            Self::AudioBios => "audio_bios",
            Self::SystemFixedLayer => "system_fixed_layer",
        }
    }

    const fn assembly_order(self) -> u8 {
        match self {
            Self::MainBios => 0,
            Self::AudioBios => 1,
            Self::SystemFixedLayer => 2,
        }
    }
}

/// Physical byte transform performed while creating the CPU-visible firmware
/// image.  The main MVS BIOS is a 16-bit word-swapped image; the other two
/// board images are copied directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeoGeoMvsSystemFirmwareLoadTransform {
    Direct,
    WordSwap16,
}

/// One complete, caller-named firmware image.  `rom_role` is a stable
/// `RomRequirement.id`; it is never an archive member filename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NeoGeoMvsSystemFirmwareRegionPlan {
    pub region: NeoGeoMvsSystemFirmwareRegion,
    pub rom_role: String,
    pub transform: NeoGeoMvsSystemFirmwareLoadTransform,
}

/// Explicit firmware manifest resolved independently from a cartridge
/// manifest.  The selected-set identity belongs to the firmware supplied by
/// the caller and is not inferred from a game set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NeoGeoMvsSystemFirmwareManifest {
    pub contract: String,
    pub set_manifest: ArcadeSetManifest,
    pub regions: Vec<NeoGeoMvsSystemFirmwareRegionPlan>,
}

impl NeoGeoMvsSystemFirmwareManifest {
    pub fn new(
        set_manifest: ArcadeSetManifest,
        regions: Vec<NeoGeoMvsSystemFirmwareRegionPlan>,
    ) -> Result<Self, NeoGeoMvsSystemFirmwareError> {
        let manifest = Self {
            contract: NEOGEO_MVS_SYSTEM_FIRMWARE_CONTRACT_ID.to_owned(),
            set_manifest,
            regions,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn selected_set_id(&self) -> &str {
        &self.set_manifest.selected_set_id
    }

    /// Validates the fully explicit firmware role mapping before a media path
    /// is opened or any raw image is allocated.
    pub fn validate(&self) -> Result<(), NeoGeoMvsSystemFirmwareError> {
        if self.contract != NEOGEO_MVS_SYSTEM_FIRMWARE_CONTRACT_ID {
            return Err(invalid_manifest("unsupported MVS system-firmware contract"));
        }
        self.set_manifest.validate().map_err(invalid_manifest)?;
        if self.set_manifest.board_id != NEOGEO_MVS_RESEARCH_PLATFORM_ID {
            return Err(invalid_manifest(format!(
                "Arcade set manifest board '{}' is not Neo Geo MVS",
                self.set_manifest.board_id
            )));
        }
        if !self.set_manifest.disks.is_empty() {
            return Err(invalid_manifest(
                "MVS system firmware manifests cannot declare CHD dependencies",
            ));
        }
        let binding = ArcadeSetBinding::new(
            NEOGEO_MVS_RESEARCH_PLATFORM_ID,
            self.set_manifest.selected_set_id.clone(),
        )
        .map_err(invalid_manifest)?;
        self.set_manifest
            .require_binding(&binding)
            .map_err(invalid_manifest)?;

        if self.regions.len() != NeoGeoMvsSystemFirmwareRegion::ALL.len() {
            return Err(invalid_manifest(format!(
                "MVS system firmware manifests must declare exactly {} regions",
                NeoGeoMvsSystemFirmwareRegion::ALL.len()
            )));
        }
        if self.set_manifest.roms.len() != NeoGeoMvsSystemFirmwareRegion::ALL.len() {
            return Err(invalid_manifest(format!(
                "MVS system firmware manifests must declare exactly {} ROM roles",
                NeoGeoMvsSystemFirmwareRegion::ALL.len()
            )));
        }

        let requirements = self
            .set_manifest
            .roms
            .iter()
            .map(|requirement| (requirement.id.as_str(), requirement))
            .collect::<HashMap<_, _>>();
        let mut mapped_regions = HashSet::with_capacity(self.regions.len());
        let mut mapped_roles = HashSet::with_capacity(self.regions.len());
        for plan in &self.regions {
            if !mapped_regions.insert(plan.region) {
                return Err(invalid_manifest(format!(
                    "MVS system firmware manifest repeats {} region",
                    plan.region.as_str()
                )));
            }
            if !mapped_roles.insert(plan.rom_role.as_str()) {
                return Err(invalid_manifest(format!(
                    "MVS system firmware manifest repeats ROM role '{}'",
                    plan.rom_role
                )));
            }
            let Some(requirement) = requirements.get(plan.rom_role.as_str()) else {
                return Err(invalid_manifest(format!(
                    "MVS system firmware {} region references unknown ROM role '{}'",
                    plan.region.as_str(),
                    plan.rom_role
                )));
            };
            validate_plan_shape(plan, requirement.size)?;
        }
        for required in NeoGeoMvsSystemFirmwareRegion::ALL {
            if !mapped_regions.contains(&required) {
                return Err(invalid_manifest(format!(
                    "MVS system firmware manifest is missing required {} region",
                    required.as_str()
                )));
            }
        }
        for requirement in &self.set_manifest.roms {
            if !mapped_roles.contains(requirement.id.as_str()) {
                return Err(invalid_manifest(format!(
                    "MVS system firmware manifest never maps ROM role '{}'",
                    requirement.id
                )));
            }
        }
        Ok(())
    }

    /// Returns a mapping identity that excludes all firmware bytes.
    pub fn fingerprint_sha256(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(b"langameos.neogeo-mvs.system-firmware-map.v1\0");
        hash_component(&mut digest, self.contract.as_bytes());
        hash_component(&mut digest, self.selected_set_id().as_bytes());

        let mut regions = self.regions.iter().collect::<Vec<_>>();
        regions.sort_by_key(|region| region.region.assembly_order());
        for plan in regions {
            digest.update(b"region\0");
            hash_component(&mut digest, plan.region.as_str().as_bytes());
            hash_component(&mut digest, plan.rom_role.as_bytes());
            digest.update([match plan.transform {
                NeoGeoMvsSystemFirmwareLoadTransform::Direct => 0,
                NeoGeoMvsSystemFirmwareLoadTransform::WordSwap16 => 1,
            }]);
        }
        digest.finalize().into()
    }

    /// Resolves exactly one caller-supplied firmware manifest under the shared
    /// bounded Arcade ZIP policy.
    pub fn resolve_from_media_root(
        &self,
        media_root: &Path,
    ) -> Result<NeoGeoMvsSystemFirmware, NeoGeoMvsSystemFirmwareError> {
        self.resolve_from_media_root_with_control(
            media_root,
            ArcadeSetResolveLimits::default(),
            || false,
        )
    }

    /// Resolves firmware with a caller-owned cancellation boundary.  A
    /// cancellation drops verified input and partial transformed output.
    pub fn resolve_from_media_root_with_control<F>(
        &self,
        media_root: &Path,
        limits: ArcadeSetResolveLimits,
        mut should_cancel: F,
    ) -> Result<NeoGeoMvsSystemFirmware, NeoGeoMvsSystemFirmwareError>
    where
        F: FnMut() -> bool,
    {
        self.validate()?;
        let binding = ArcadeSetBinding::new(
            NEOGEO_MVS_RESEARCH_PLATFORM_ID,
            self.selected_set_id().to_owned(),
        )
        .map_err(invalid_manifest)?;
        let resolved = resolve_set_for_binding_with_control(
            media_root,
            &binding,
            &self.set_manifest,
            limits,
            |_, _| should_cancel(),
        )
        .map_err(|reason| NeoGeoMvsSystemFirmwareError::MediaResolution { reason })?;
        self.assemble_resolved_set_with_control(resolved, &mut should_cancel)
    }

    /// Transforms an already verified exact firmware set into immutable
    /// motherboard-owned images.
    pub fn assemble_resolved_set(
        &self,
        resolved_set: ResolvedArcadeSet,
    ) -> Result<NeoGeoMvsSystemFirmware, NeoGeoMvsSystemFirmwareError> {
        self.assemble_resolved_set_with_control(resolved_set, || false)
    }

    fn assemble_resolved_set_with_control<F>(
        &self,
        resolved_set: ResolvedArcadeSet,
        mut should_cancel: F,
    ) -> Result<NeoGeoMvsSystemFirmware, NeoGeoMvsSystemFirmwareError>
    where
        F: FnMut() -> bool,
    {
        self.validate()?;
        if should_cancel() {
            return Err(NeoGeoMvsSystemFirmwareError::AssemblyCancelled);
        }
        if resolved_set.board_id != NEOGEO_MVS_RESEARCH_PLATFORM_ID {
            return Err(NeoGeoMvsSystemFirmwareError::ResolvedBoardMismatch {
                expected: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
                actual: resolved_set.board_id,
            });
        }
        if resolved_set.selected_set_id != self.selected_set_id() {
            return Err(NeoGeoMvsSystemFirmwareError::ResolvedSetMismatch {
                expected: self.selected_set_id().to_owned(),
                actual: resolved_set.selected_set_id,
            });
        }
        if !resolved_set.disks.is_empty() {
            return Err(NeoGeoMvsSystemFirmwareError::ResolvedSetContainsDisks {
                count: resolved_set.disks.len(),
            });
        }

        let source_content_identity_sha256 = resolved_set.content_identity_sha256;
        let mut resolved_roles = BTreeMap::new();
        for rom in resolved_set.roms {
            let id = rom.id.clone();
            if resolved_roles.insert(id.clone(), rom).is_some() {
                return Err(NeoGeoMvsSystemFirmwareError::DuplicateResolvedRomRole { role: id });
            }
        }
        let expected_roles = self
            .set_manifest
            .roms
            .iter()
            .map(|requirement| (requirement.id.as_str(), requirement.size))
            .collect::<HashMap<_, _>>();
        for &role in expected_roles.keys() {
            if !resolved_roles.contains_key(role) {
                return Err(NeoGeoMvsSystemFirmwareError::MissingResolvedRomRole {
                    role: role.to_owned(),
                });
            }
        }
        for role in resolved_roles.keys() {
            if !expected_roles.contains_key(role.as_str()) {
                return Err(NeoGeoMvsSystemFirmwareError::UnexpectedResolvedRomRole {
                    role: role.clone(),
                });
            }
        }

        let mut output = BTreeMap::new();
        let mut plans = self.regions.iter().collect::<Vec<_>>();
        plans.sort_by_key(|plan| plan.region.assembly_order());
        for plan in plans {
            if should_cancel() {
                return Err(NeoGeoMvsSystemFirmwareError::AssemblyCancelled);
            }
            let expected_size = expected_roles
                .get(plan.rom_role.as_str())
                .copied()
                .ok_or_else(|| invalid_manifest("firmware role vanished after validation"))?;
            let rom = resolved_roles
                .remove(plan.rom_role.as_str())
                .ok_or_else(|| NeoGeoMvsSystemFirmwareError::MissingResolvedRomRole {
                    role: plan.rom_role.clone(),
                })?;
            if rom.bytes.len() as u64 != expected_size {
                return Err(NeoGeoMvsSystemFirmwareError::ResolvedRoleSizeMismatch {
                    role: plan.rom_role.clone(),
                    expected: expected_size,
                    actual: rom.bytes.len() as u64,
                });
            }
            let bytes = transform_firmware_bytes(plan, rom)?;
            let image = NeoGeoMvsSystemFirmwareRegionImage::new(bytes.into_boxed_slice());
            if output.insert(plan.region, image).is_some() {
                return Err(invalid_manifest(
                    "firmware region repeated after validation",
                ));
            }
        }
        if !resolved_roles.is_empty() {
            return Err(invalid_manifest("firmware role remained after assembly"));
        }

        let assembly_fingerprint_sha256 = self.fingerprint_sha256();
        let firmware_identity_sha256 = firmware_identity(
            source_content_identity_sha256,
            assembly_fingerprint_sha256,
            &output,
        );
        Ok(NeoGeoMvsSystemFirmware {
            selected_set_id: self.selected_set_id().to_owned(),
            source_content_identity_sha256,
            assembly_fingerprint_sha256,
            firmware_identity_sha256,
            regions: output,
        })
    }
}

/// Immutable assembled system-firmware image.
#[derive(Clone, PartialEq, Eq)]
pub struct NeoGeoMvsSystemFirmwareRegionImage {
    // Shared so that buses resolve their apertures once instead of per access.
    bytes: std::sync::Arc<[u8]>,
    sha256: [u8; 32],
}

impl fmt::Debug for NeoGeoMvsSystemFirmwareRegionImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsSystemFirmwareRegionImage")
            .field("byte_len", &self.bytes.len())
            .field("contents", &"<redacted>")
            .field("identity", &"<redacted>")
            .finish()
    }
}

impl NeoGeoMvsSystemFirmwareRegionImage {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub const fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn new(bytes: Box<[u8]>) -> Self {
        let sha256 = Sha256::digest(&bytes).into();
        Self {
            bytes: std::sync::Arc::from(bytes),
            sha256,
        }
    }

    /// The same immutable bytes as [`Self::bytes`], shared.
    pub(crate) fn shared_bytes(&self) -> std::sync::Arc<[u8]> {
        std::sync::Arc::clone(&self.bytes)
    }
}

/// Complete immutable system-firmware image.  It is separate from the game
/// cartridge and does not itself create a launch route.
#[derive(Clone, PartialEq, Eq)]
pub struct NeoGeoMvsSystemFirmware {
    selected_set_id: String,
    source_content_identity_sha256: [u8; 32],
    assembly_fingerprint_sha256: [u8; 32],
    firmware_identity_sha256: [u8; 32],
    regions: BTreeMap<NeoGeoMvsSystemFirmwareRegion, NeoGeoMvsSystemFirmwareRegionImage>,
}

impl fmt::Debug for NeoGeoMvsSystemFirmware {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsSystemFirmware")
            .field("selected_set_id", &self.selected_set_id)
            .field("source_content_identity", &"<redacted>")
            .field("assembly_fingerprint", &"<redacted>")
            .field("firmware_identity", &"<redacted>")
            .field("regions", &self.regions)
            .finish()
    }
}

impl NeoGeoMvsSystemFirmware {
    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn source_content_identity_sha256(&self) -> &[u8; 32] {
        &self.source_content_identity_sha256
    }

    pub const fn assembly_fingerprint_sha256(&self) -> &[u8; 32] {
        &self.assembly_fingerprint_sha256
    }

    pub const fn firmware_identity_sha256(&self) -> &[u8; 32] {
        &self.firmware_identity_sha256
    }

    pub fn region(
        &self,
        region: NeoGeoMvsSystemFirmwareRegion,
    ) -> Option<&NeoGeoMvsSystemFirmwareRegionImage> {
        self.regions.get(&region)
    }

    pub fn region_bytes(&self, region: NeoGeoMvsSystemFirmwareRegion) -> Option<&[u8]> {
        self.region(region)
            .map(NeoGeoMvsSystemFirmwareRegionImage::bytes)
    }

    pub fn regions(
        &self,
    ) -> impl ExactSizeIterator<
        Item = (
            NeoGeoMvsSystemFirmwareRegion,
            &NeoGeoMvsSystemFirmwareRegionImage,
        ),
    > {
        self.regions.iter().map(|(region, image)| (*region, image))
    }

    #[cfg(test)]
    pub(crate) fn synthetic(
        main_bios: Vec<u8>,
        audio_bios: Vec<u8>,
        system_fixed_layer: Vec<u8>,
    ) -> Result<Self, NeoGeoMvsSystemFirmwareError> {
        Self::from_cpu_images(
            "synthetic_mvs_firmware",
            [0x91; 32],
            [0x37; 32],
            [main_bios, audio_bios, system_fixed_layer],
        )
    }

    /// Builds firmware from already CPU-visible main/audio/fixed images.
    pub(crate) fn from_cpu_images(
        selected_set_id: &str,
        source_content_identity_sha256: [u8; 32],
        assembly_fingerprint_sha256: [u8; 32],
        [main_bios, audio_bios, system_fixed_layer]: [Vec<u8>; 3],
    ) -> Result<Self, NeoGeoMvsSystemFirmwareError> {
        let entries = [
            (NeoGeoMvsSystemFirmwareRegion::MainBios, main_bios),
            (NeoGeoMvsSystemFirmwareRegion::AudioBios, audio_bios),
            (
                NeoGeoMvsSystemFirmwareRegion::SystemFixedLayer,
                system_fixed_layer,
            ),
        ];
        let mut regions = BTreeMap::new();
        for (region, bytes) in entries {
            validate_region_size(region, bytes.len() as u64)?;
            regions.insert(
                region,
                NeoGeoMvsSystemFirmwareRegionImage::new(bytes.into_boxed_slice()),
            );
        }
        let firmware_identity_sha256 = firmware_identity(
            source_content_identity_sha256,
            assembly_fingerprint_sha256,
            &regions,
        );
        Ok(Self {
            selected_set_id: selected_set_id.to_owned(),
            source_content_identity_sha256,
            assembly_fingerprint_sha256,
            firmware_identity_sha256,
            regions,
        })
    }
}

/// Failure while resolving or binding MVS motherboard firmware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsSystemFirmwareError {
    InvalidManifest {
        reason: String,
    },
    MediaResolution {
        reason: String,
    },
    AssemblyCancelled,
    ResolvedBoardMismatch {
        expected: String,
        actual: String,
    },
    ResolvedSetMismatch {
        expected: String,
        actual: String,
    },
    ResolvedSetContainsDisks {
        count: usize,
    },
    DuplicateResolvedRomRole {
        role: String,
    },
    MissingResolvedRomRole {
        role: String,
    },
    UnexpectedResolvedRomRole {
        role: String,
    },
    ResolvedRoleSizeMismatch {
        role: String,
        expected: u64,
        actual: u64,
    },
    RegionSizeUnsupported {
        region: NeoGeoMvsSystemFirmwareRegion,
        bytes: u64,
    },
    InvalidRegionTransform {
        region: NeoGeoMvsSystemFirmwareRegion,
        transform: NeoGeoMvsSystemFirmwareLoadTransform,
    },
    OddWordSwapSource {
        role: String,
        bytes: usize,
    },
}

impl fmt::Display for NeoGeoMvsSystemFirmwareError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidManifest { reason } => {
                write!(formatter, "invalid MVS firmware manifest: {reason}")
            }
            Self::MediaResolution { reason } => {
                write!(formatter, "MVS firmware media resolution failed: {reason}")
            }
            Self::AssemblyCancelled => formatter.write_str("MVS firmware assembly was cancelled"),
            Self::ResolvedBoardMismatch { expected, actual } => write!(
                formatter,
                "resolved firmware board '{actual}' does not match expected '{expected}'"
            ),
            Self::ResolvedSetMismatch { expected, actual } => write!(
                formatter,
                "resolved firmware set '{actual}' does not match expected '{expected}'"
            ),
            Self::ResolvedSetContainsDisks { count } => write!(
                formatter,
                "resolved MVS firmware unexpectedly contains {count} disk dependencies"
            ),
            Self::DuplicateResolvedRomRole { role } => {
                write!(formatter, "resolved MVS firmware repeats ROM role '{role}'")
            }
            Self::MissingResolvedRomRole { role } => {
                write!(
                    formatter,
                    "resolved MVS firmware is missing ROM role '{role}'"
                )
            }
            Self::UnexpectedResolvedRomRole { role } => {
                write!(
                    formatter,
                    "resolved MVS firmware exposes unassigned ROM role '{role}'"
                )
            }
            Self::ResolvedRoleSizeMismatch {
                role,
                expected,
                actual,
            } => write!(
                formatter,
                "resolved MVS firmware ROM role '{role}' has {actual:#x} bytes, expected {expected:#x}"
            ),
            Self::RegionSizeUnsupported { region, bytes } => write!(
                formatter,
                "MVS {} firmware image has unsupported {bytes:#x}-byte length",
                region.as_str()
            ),
            Self::InvalidRegionTransform { region, transform } => write!(
                formatter,
                "MVS {} firmware region does not permit {transform:?}",
                region.as_str()
            ),
            Self::OddWordSwapSource { role, bytes } => write!(
                formatter,
                "MVS main BIOS ROM role '{role}' has odd {bytes:#x}-byte word-swap input"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsSystemFirmwareError {}

fn invalid_manifest(reason: impl Into<String>) -> NeoGeoMvsSystemFirmwareError {
    NeoGeoMvsSystemFirmwareError::InvalidManifest {
        reason: reason.into(),
    }
}

fn validate_plan_shape(
    plan: &NeoGeoMvsSystemFirmwareRegionPlan,
    source_bytes: u64,
) -> Result<(), NeoGeoMvsSystemFirmwareError> {
    validate_region_size(plan.region, source_bytes)?;
    let allowed = match plan.region {
        NeoGeoMvsSystemFirmwareRegion::MainBios => NeoGeoMvsSystemFirmwareLoadTransform::WordSwap16,
        NeoGeoMvsSystemFirmwareRegion::AudioBios
        | NeoGeoMvsSystemFirmwareRegion::SystemFixedLayer => {
            NeoGeoMvsSystemFirmwareLoadTransform::Direct
        }
    };
    if plan.transform != allowed {
        return Err(NeoGeoMvsSystemFirmwareError::InvalidRegionTransform {
            region: plan.region,
            transform: plan.transform,
        });
    }
    Ok(())
}

fn validate_region_size(
    region: NeoGeoMvsSystemFirmwareRegion,
    bytes: u64,
) -> Result<(), NeoGeoMvsSystemFirmwareError> {
    let valid = match region {
        NeoGeoMvsSystemFirmwareRegion::MainBios => {
            (MVS_MAIN_BIOS_VISIBLE_BYTES as u64..=MVS_MAIN_BIOS_MAX_BYTES as u64).contains(&bytes)
                && bytes.is_multiple_of(2)
        }
        NeoGeoMvsSystemFirmwareRegion::AudioBios => {
            (MVS_AUDIO_BIOS_VISIBLE_BYTES as u64..=MVS_AUDIO_BIOS_MAX_BYTES as u64).contains(&bytes)
        }
        NeoGeoMvsSystemFirmwareRegion::SystemFixedLayer => {
            bytes == MVS_SYSTEM_FIXED_LAYER_BYTES as u64
        }
    };
    if valid {
        Ok(())
    } else {
        Err(NeoGeoMvsSystemFirmwareError::RegionSizeUnsupported { region, bytes })
    }
}

fn transform_firmware_bytes(
    plan: &NeoGeoMvsSystemFirmwareRegionPlan,
    rom: ResolvedRom,
) -> Result<Vec<u8>, NeoGeoMvsSystemFirmwareError> {
    validate_plan_shape(plan, rom.bytes.len() as u64)?;
    match plan.transform {
        NeoGeoMvsSystemFirmwareLoadTransform::Direct => Ok(rom.bytes),
        NeoGeoMvsSystemFirmwareLoadTransform::WordSwap16 => {
            let byte_count = rom.bytes.len();
            if !byte_count.is_multiple_of(2) {
                return Err(NeoGeoMvsSystemFirmwareError::OddWordSwapSource {
                    role: plan.rom_role.clone(),
                    bytes: byte_count,
                });
            }
            let mut bytes = rom.bytes;
            let (words, remainder) = bytes.as_chunks_mut::<2>();
            if !remainder.is_empty() {
                return Err(NeoGeoMvsSystemFirmwareError::OddWordSwapSource {
                    role: plan.rom_role.clone(),
                    bytes: byte_count,
                });
            }
            for word in words {
                word.swap(0, 1);
            }
            Ok(bytes)
        }
    }
}

fn firmware_identity(
    source_content_identity_sha256: [u8; 32],
    assembly_fingerprint_sha256: [u8; 32],
    regions: &BTreeMap<NeoGeoMvsSystemFirmwareRegion, NeoGeoMvsSystemFirmwareRegionImage>,
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"langameos.neogeo-mvs.system-firmware.v1\0");
    digest.update(source_content_identity_sha256);
    digest.update(assembly_fingerprint_sha256);
    for region in NeoGeoMvsSystemFirmwareRegion::ALL {
        let Some(image) = regions.get(&region) else {
            continue;
        };
        digest.update(region.as_str().as_bytes());
        digest.update([0]);
        digest.update((image.len() as u64).to_le_bytes());
        digest.update(image.sha256());
    }
    digest.finalize().into()
}

fn hash_component(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

#[cfg(test)]
mod tests {
    use arcade_set_media::{
        ARCADE_SET_MANIFEST_SCHEMA, ArcadeSetManifest, ResolvedArcadeSet, ResolvedRom,
        RomMemberSource, RomRequirement, SetArchiveRole, SetArchiveSpec,
    };
    use sha2::{Digest, Sha256};

    use super::{
        MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES, MVS_SYSTEM_FIXED_LAYER_BYTES,
        NeoGeoMvsSystemFirmwareError, NeoGeoMvsSystemFirmwareLoadTransform,
        NeoGeoMvsSystemFirmwareManifest, NeoGeoMvsSystemFirmwareRegion,
        NeoGeoMvsSystemFirmwareRegionPlan,
    };
    use crate::NEOGEO_MVS_RESEARCH_PLATFORM_ID;

    #[test]
    fn firmware_contract_assembles_a_separate_word_swapped_main_bios() {
        let (manifest, resolved) = firmware_fixture();

        let firmware = manifest.assemble_resolved_set(resolved).unwrap();

        assert_eq!(firmware.selected_set_id(), "synthetic_firmware");
        assert_eq!(
            &firmware
                .region_bytes(NeoGeoMvsSystemFirmwareRegion::MainBios)
                .unwrap()[0..4],
            &[0x10, 0x11, 0x20, 0x21]
        );
        assert_eq!(
            firmware
                .region_bytes(NeoGeoMvsSystemFirmwareRegion::AudioBios)
                .unwrap()[0],
            0x31
        );
        assert_ne!(
            firmware.source_content_identity_sha256(),
            firmware.firmware_identity_sha256()
        );
    }

    #[test]
    fn firmware_contract_rejects_a_main_bios_without_the_explicit_word_swap() {
        let (mut manifest, _) = firmware_fixture();
        manifest
            .regions
            .iter_mut()
            .find(|plan| plan.region == NeoGeoMvsSystemFirmwareRegion::MainBios)
            .unwrap()
            .transform = NeoGeoMvsSystemFirmwareLoadTransform::Direct;

        assert_eq!(
            manifest.validate().unwrap_err(),
            NeoGeoMvsSystemFirmwareError::InvalidRegionTransform {
                region: NeoGeoMvsSystemFirmwareRegion::MainBios,
                transform: NeoGeoMvsSystemFirmwareLoadTransform::Direct,
            }
        );
    }

    #[test]
    fn firmware_contract_rejects_an_unassigned_resolved_role() {
        let (manifest, mut resolved) = firmware_fixture();
        resolved.roms.push(ResolvedRom {
            id: "unexpected".to_owned(),
            bytes: vec![0],
            sha256: "synthetic".to_owned(),
            crc32: 0,
            source_archive_id: "selected".to_owned(),
            source_member_path: "unexpected.bin".to_owned(),
        });

        assert_eq!(
            manifest.assemble_resolved_set(resolved).unwrap_err(),
            NeoGeoMvsSystemFirmwareError::UnexpectedResolvedRomRole {
                role: "unexpected".to_owned(),
            }
        );
    }

    fn firmware_fixture() -> (NeoGeoMvsSystemFirmwareManifest, ResolvedArcadeSet) {
        let mut main_bios = vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES];
        main_bios[0..4].copy_from_slice(&[0x11, 0x10, 0x21, 0x20]);
        let audio_bios = vec![0x31; MVS_AUDIO_BIOS_VISIBLE_BYTES];
        let system_fixed = vec![0x41; MVS_SYSTEM_FIXED_LAYER_BYTES];
        let roles = [
            ("firmware_main", main_bios),
            ("firmware_audio", audio_bios),
            ("firmware_fixed", system_fixed),
        ];
        let set_manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
            selected_set_id: "synthetic_firmware".to_owned(),
            board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
            archives: vec![SetArchiveSpec {
                archive_id: "selected".to_owned(),
                file_name: "synthetic-firmware.zip".to_owned(),
                role: SetArchiveRole::Selected,
            }],
            roms: roles
                .iter()
                .map(|(id, bytes)| rom_requirement(id, bytes))
                .collect(),
            disks: Vec::new(),
        };
        let manifest = NeoGeoMvsSystemFirmwareManifest::new(
            set_manifest,
            vec![
                NeoGeoMvsSystemFirmwareRegionPlan {
                    region: NeoGeoMvsSystemFirmwareRegion::MainBios,
                    rom_role: "firmware_main".to_owned(),
                    transform: NeoGeoMvsSystemFirmwareLoadTransform::WordSwap16,
                },
                NeoGeoMvsSystemFirmwareRegionPlan {
                    region: NeoGeoMvsSystemFirmwareRegion::AudioBios,
                    rom_role: "firmware_audio".to_owned(),
                    transform: NeoGeoMvsSystemFirmwareLoadTransform::Direct,
                },
                NeoGeoMvsSystemFirmwareRegionPlan {
                    region: NeoGeoMvsSystemFirmwareRegion::SystemFixedLayer,
                    rom_role: "firmware_fixed".to_owned(),
                    transform: NeoGeoMvsSystemFirmwareLoadTransform::Direct,
                },
            ],
        )
        .unwrap();
        let resolved = ResolvedArcadeSet {
            selected_set_id: "synthetic_firmware".to_owned(),
            board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
            roms: roles
                .iter()
                .map(|(id, bytes)| ResolvedRom {
                    id: (*id).to_owned(),
                    bytes: bytes.clone(),
                    sha256: "synthetic".to_owned(),
                    crc32: 0,
                    source_archive_id: "selected".to_owned(),
                    source_member_path: format!("{id}.bin"),
                })
                .collect(),
            disks: Vec::new(),
            content_identity_sha256: [0x57; 32],
        };
        (manifest, resolved)
    }

    fn rom_requirement(id: &str, bytes: &[u8]) -> RomRequirement {
        RomRequirement {
            id: id.to_owned(),
            size: bytes.len() as u64,
            expected_sha1: None,
            expected_sha256: Some(
                Sha256::digest(bytes)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
            ),
            sources: vec![RomMemberSource {
                archive_id: "selected".to_owned(),
                member_path: format!("{id}.bin"),
            }],
        }
    }
}
