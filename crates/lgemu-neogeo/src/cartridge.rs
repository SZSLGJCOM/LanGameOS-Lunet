use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use arcade_set_media::{
    ArcadeSetBinding, ArcadeSetManifest, ArcadeSetResolveLimits, ResolvedArcadeSet,
    resolve_set_for_binding_with_control,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{NeoGeoMvsCartridgeError, assembly::assemble_cartridge};

pub const NEOGEO_MVS_RESEARCH_PLATFORM_ID: &str = "snk_neogeo_mvs";
pub const NEOGEO_MVS_CARTRIDGE_CONTRACT_ID: &str = "langameos.neogeo-mvs.cartridge.v1";
pub const NEOGEO_MVS_MAX_REGION_LOADS: usize = 4_096;
pub const NEOGEO_MVS_MAX_REGION_BYTES: u64 = 512 * 1024 * 1024;
pub const NEOGEO_MVS_MAX_TOTAL_REGION_BYTES: u64 = 512 * 1024 * 1024;

/// Raw cartridge regions that later MVS board stages may consume.
///
/// These names deliberately describe cartridge media, not executable or
/// decrypted CPU/video/audio views. The MVS BIOS belongs to the motherboard
/// and is not part of this cartridge contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeoGeoMvsCartridgeRegion {
    MainProgram,
    FixedLayer,
    AudioProgram,
    AdpcmA,
    AdpcmB,
    Sprites,
}

impl NeoGeoMvsCartridgeRegion {
    pub const ALL: [Self; 6] = [
        Self::MainProgram,
        Self::FixedLayer,
        Self::AudioProgram,
        Self::AdpcmA,
        Self::AdpcmB,
        Self::Sprites,
    ];

    pub const REQUIRED: [Self; 5] = [
        Self::MainProgram,
        Self::FixedLayer,
        Self::AudioProgram,
        Self::AdpcmA,
        Self::Sprites,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MainProgram => "main_program",
            Self::FixedLayer => "fixed_layer",
            Self::AudioProgram => "audio_program",
            Self::AdpcmA => "adpcm_a",
            Self::AdpcmB => "adpcm_b",
            Self::Sprites => "sprites",
        }
    }

    pub(crate) const fn assembly_order(self) -> u8 {
        match self {
            Self::MainProgram => 0,
            Self::FixedLayer => 1,
            Self::AudioProgram => 2,
            Self::AdpcmA => 3,
            Self::AdpcmB => 4,
            Self::Sprites => 5,
        }
    }
}

/// Selects exact bytes already verified by the embedded Arcade-set manifest.
///
/// A `RomRole` is the stable `RomRequirement.id`, never a ZIP member name.
/// `Region` is restricted to direct copies from the already assembled current
/// or an earlier MVS region. `Fill` is explicit; undeclared output bytes are
/// always rejected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NeoGeoMvsRegionLoadSource {
    RomRole { id: String },
    Region { region: NeoGeoMvsCartridgeRegion },
    Fill { value: u8 },
}

/// Byte order applied within one interleaved source unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeoGeoMvsLoadByteOrder {
    Native,
    Swap16,
}

/// Explicit source-to-region transforms accepted by the MVS cartridge format.
///
/// `Interleave` is intentionally narrow: its 1/2-byte units and 2/4-byte
/// strides cover the documented MVS cartridge lane arrangements without
/// becoming a generic ROM-loader language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NeoGeoMvsLoadTransform {
    Direct,
    WordSwap16,
    Interleave {
        unit_bytes: u8,
        stride_bytes: u8,
        byte_order: NeoGeoMvsLoadByteOrder,
    },
}

/// One ordered, explicit source load into an MVS cartridge region.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NeoGeoMvsRegionLoad {
    pub source: NeoGeoMvsRegionLoadSource,
    pub source_offset: u64,
    pub destination_offset: u64,
    pub length: u64,
    pub transform: NeoGeoMvsLoadTransform,
}

/// Complete output geometry for one cartridge region.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NeoGeoMvsCartridgeRegionPlan {
    pub region: NeoGeoMvsCartridgeRegion,
    pub size: u64,
    pub loads: Vec<NeoGeoMvsRegionLoad>,
}

/// Caller-owned, fully explicit MVS cartridge contract.
///
/// The embedded `ArcadeSetManifest` pins storage alternatives and content
/// hashes. This type separately binds each resolved ROM role into the board's
/// raw cartridge regions. It contains no source-owned game table and cannot
/// discover a compatible layout from a filename, ZIP member list, or hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NeoGeoMvsCartridgeManifest {
    pub contract: String,
    pub set_manifest: ArcadeSetManifest,
    pub regions: Vec<NeoGeoMvsCartridgeRegionPlan>,
}

impl NeoGeoMvsCartridgeManifest {
    pub fn new(
        set_manifest: ArcadeSetManifest,
        regions: Vec<NeoGeoMvsCartridgeRegionPlan>,
    ) -> Result<Self, NeoGeoMvsCartridgeError> {
        let manifest = Self {
            contract: NEOGEO_MVS_CARTRIDGE_CONTRACT_ID.to_owned(),
            set_manifest,
            regions,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn selected_set_id(&self) -> &str {
        &self.set_manifest.selected_set_id
    }

    /// Validates all contract geometry and identity references before any
    /// archive path is opened or destination region is allocated.
    pub fn validate(&self) -> Result<(), NeoGeoMvsCartridgeError> {
        if self.contract != NEOGEO_MVS_CARTRIDGE_CONTRACT_ID {
            return Err(invalid_manifest("unsupported MVS cartridge contract"));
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
                "MVS cartridge manifests cannot declare CHD dependencies",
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

        if self.regions.len() < NeoGeoMvsCartridgeRegion::REQUIRED.len()
            || self.regions.len() > NeoGeoMvsCartridgeRegion::ALL.len()
        {
            return Err(invalid_manifest(format!(
                "MVS cartridge manifests must declare {}-{} regions",
                NeoGeoMvsCartridgeRegion::REQUIRED.len(),
                NeoGeoMvsCartridgeRegion::ALL.len()
            )));
        }

        let known_roles = self
            .set_manifest
            .roms
            .iter()
            .map(|requirement| requirement.id.as_str())
            .collect::<HashSet<_>>();
        let mut used_roles = HashSet::with_capacity(known_roles.len());
        let mut regions = HashSet::with_capacity(self.regions.len());
        let mut total_bytes = 0_u64;
        let mut load_count = 0_usize;
        for plan in &self.regions {
            if !regions.insert(plan.region) {
                return Err(invalid_manifest(format!(
                    "MVS cartridge manifest repeats {} region",
                    plan.region.as_str()
                )));
            }
            if plan.size == 0 || plan.size > NEOGEO_MVS_MAX_REGION_BYTES {
                return Err(invalid_manifest(format!(
                    "MVS {} region size must be 1-{NEOGEO_MVS_MAX_REGION_BYTES}",
                    plan.region.as_str()
                )));
            }
            total_bytes = total_bytes.checked_add(plan.size).ok_or_else(|| {
                invalid_manifest("MVS cartridge manifest total region size overflows")
            })?;
            if total_bytes > NEOGEO_MVS_MAX_TOTAL_REGION_BYTES {
                return Err(invalid_manifest(format!(
                    "MVS cartridge region bytes exceed {NEOGEO_MVS_MAX_TOTAL_REGION_BYTES}"
                )));
            }
            if plan.loads.is_empty() {
                return Err(invalid_manifest(format!(
                    "MVS {} region must declare at least one explicit load",
                    plan.region.as_str()
                )));
            }
            load_count = load_count
                .checked_add(plan.loads.len())
                .ok_or_else(|| invalid_manifest("MVS cartridge manifest load count overflows"))?;
            if load_count > NEOGEO_MVS_MAX_REGION_LOADS {
                return Err(invalid_manifest(format!(
                    "MVS cartridge manifest declares more than {NEOGEO_MVS_MAX_REGION_LOADS} loads"
                )));
            }
            for load in &plan.loads {
                validate_load(plan.region, load, &known_roles, &mut used_roles)?;
            }
        }

        for required in NeoGeoMvsCartridgeRegion::REQUIRED {
            if !regions.contains(&required) {
                return Err(invalid_manifest(format!(
                    "MVS cartridge manifest is missing required {} region",
                    required.as_str()
                )));
            }
        }
        for requirement in &self.set_manifest.roms {
            if !used_roles.contains(&requirement.id) {
                return Err(invalid_manifest(format!(
                    "MVS cartridge manifest never maps ROM role '{}'",
                    requirement.id
                )));
            }
        }
        Ok(())
    }

    /// Returns a canonical mapping identity that deliberately excludes media
    /// bytes. A completed cartridge identity binds this value to the shared
    /// verified-set identity and the assembled region digests.
    pub fn fingerprint_sha256(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(b"langameos.neogeo-mvs.cartridge-map.v1\0");
        hash_component(&mut digest, self.contract.as_bytes());
        hash_component(&mut digest, self.selected_set_id().as_bytes());

        let mut regions = self.regions.iter().collect::<Vec<_>>();
        regions.sort_by_key(|region| region.region.assembly_order());
        for plan in regions {
            digest.update(b"region\0");
            hash_component(&mut digest, plan.region.as_str().as_bytes());
            digest.update(plan.size.to_le_bytes());
            for (index, load) in plan.loads.iter().enumerate() {
                digest.update(b"load\0");
                digest.update((index as u64).to_le_bytes());
                hash_load_source(&mut digest, &load.source);
                digest.update(load.source_offset.to_le_bytes());
                digest.update(load.destination_offset.to_le_bytes());
                digest.update(load.length.to_le_bytes());
                hash_load_transform(&mut digest, load.transform);
            }
        }
        digest.finalize().into()
    }

    /// Resolves a manifest-bound MVS cartridge under the shared bounded Arcade
    /// ZIP policy. The default has no ambient cancellation source; callers
    /// executing work in a worker should use `resolve_from_media_root_with_control`.
    pub fn resolve_from_media_root(
        &self,
        media_root: &Path,
    ) -> Result<NeoGeoMvsCartridge, NeoGeoMvsCartridgeError> {
        self.resolve_from_media_root_with_control(
            media_root,
            ArcadeSetResolveLimits::default(),
            || false,
        )
    }

    /// Resolves one caller-selected MVS manifest with an owned cancellation
    /// callback. Cancellation discards both shared-media and partial-region
    /// output before a cartridge can be returned.
    pub fn resolve_from_media_root_with_control<F>(
        &self,
        media_root: &Path,
        limits: ArcadeSetResolveLimits,
        mut should_cancel: F,
    ) -> Result<NeoGeoMvsCartridge, NeoGeoMvsCartridgeError>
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
        .map_err(|reason| NeoGeoMvsCartridgeError::MediaResolution { reason })?;
        self.assemble_resolved_set_with_control(resolved, &mut should_cancel)
    }

    /// Assembles an already verified exact set into raw MVS cartridge regions.
    /// This is the only way the crate accepts resolved bytes, and it validates
    /// the board/set identity again before any output is published.
    pub fn assemble_resolved_set(
        &self,
        resolved_set: ResolvedArcadeSet,
    ) -> Result<NeoGeoMvsCartridge, NeoGeoMvsCartridgeError> {
        self.assemble_resolved_set_with_control(resolved_set, || false)
    }

    pub(crate) fn assemble_resolved_set_with_control<F>(
        &self,
        resolved_set: ResolvedArcadeSet,
        should_cancel: F,
    ) -> Result<NeoGeoMvsCartridge, NeoGeoMvsCartridgeError>
    where
        F: FnMut() -> bool,
    {
        assemble_cartridge(self, resolved_set, should_cancel)
    }
}

/// One immutable, assembled MVS cartridge region.
#[derive(Clone, PartialEq, Eq)]
pub struct NeoGeoMvsCartridgeRegionImage {
    // Shared so that buses resolve their apertures once instead of per access.
    bytes: Arc<[u8]>,
    sha256: [u8; 32],
}

impl fmt::Debug for NeoGeoMvsCartridgeRegionImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsCartridgeRegionImage")
            .field("byte_len", &self.bytes.len())
            .field("contents", &"<redacted>")
            .field("identity", &"<redacted>")
            .finish()
    }
}

impl NeoGeoMvsCartridgeRegionImage {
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

    pub(crate) fn new(bytes: Box<[u8]>, sha256: [u8; 32]) -> Self {
        Self {
            bytes: Arc::from(bytes),
            sha256,
        }
    }

    /// The same immutable bytes as [`Self::bytes`], shared.
    pub(crate) fn shared_bytes(&self) -> Arc<[u8]> {
        Arc::clone(&self.bytes)
    }
}

/// One complete immutable MVS cartridge image, still outside all product and
/// executable boundaries.
#[derive(Clone, PartialEq, Eq)]
pub struct NeoGeoMvsCartridge {
    selected_set_id: String,
    source_content_identity_sha256: [u8; 32],
    assembly_fingerprint_sha256: [u8; 32],
    cartridge_identity_sha256: [u8; 32],
    regions: BTreeMap<NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionImage>,
}

impl fmt::Debug for NeoGeoMvsCartridge {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsCartridge")
            .field("selected_set_id", &self.selected_set_id)
            .field("source_content_identity", &"<redacted>")
            .field("assembly_fingerprint", &"<redacted>")
            .field("cartridge_identity", &"<redacted>")
            .field("regions", &self.regions)
            .finish()
    }
}

impl NeoGeoMvsCartridge {
    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn source_content_identity_sha256(&self) -> &[u8; 32] {
        &self.source_content_identity_sha256
    }

    pub const fn assembly_fingerprint_sha256(&self) -> &[u8; 32] {
        &self.assembly_fingerprint_sha256
    }

    pub const fn cartridge_identity_sha256(&self) -> &[u8; 32] {
        &self.cartridge_identity_sha256
    }

    pub fn region(
        &self,
        region: NeoGeoMvsCartridgeRegion,
    ) -> Option<&NeoGeoMvsCartridgeRegionImage> {
        self.regions.get(&region)
    }

    pub fn region_bytes(&self, region: NeoGeoMvsCartridgeRegion) -> Option<&[u8]> {
        self.region(region)
            .map(NeoGeoMvsCartridgeRegionImage::bytes)
    }

    pub fn regions(
        &self,
    ) -> impl ExactSizeIterator<Item = (NeoGeoMvsCartridgeRegion, &NeoGeoMvsCartridgeRegionImage)>
    {
        self.regions.iter().map(|(region, image)| (*region, image))
    }

    /// Rewrites one assembled region in place (post-assembly decryption) and
    /// refreshes that region's digest.
    pub(crate) fn map_region_bytes(
        &mut self,
        region: NeoGeoMvsCartridgeRegion,
        transform: impl FnOnce(&mut [u8]),
    ) {
        if let Some(image) = self.regions.get_mut(&region) {
            if let Some(bytes) = Arc::get_mut(&mut image.bytes) {
                transform(bytes);
            } else {
                let mut bytes = image.bytes.to_vec();
                transform(&mut bytes);
                image.bytes = Arc::from(bytes);
            }
            image.sha256 = Sha256::digest(&image.bytes).into();
        }
    }

    pub(crate) fn new(
        selected_set_id: String,
        source_content_identity_sha256: [u8; 32],
        assembly_fingerprint_sha256: [u8; 32],
        cartridge_identity_sha256: [u8; 32],
        regions: BTreeMap<NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionImage>,
    ) -> Self {
        Self {
            selected_set_id,
            source_content_identity_sha256,
            assembly_fingerprint_sha256,
            cartridge_identity_sha256,
            regions,
        }
    }
}

pub(crate) fn invalid_manifest(reason: impl Into<String>) -> NeoGeoMvsCartridgeError {
    NeoGeoMvsCartridgeError::InvalidManifest {
        reason: reason.into(),
    }
}

pub(crate) fn hash_component(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

fn validate_load(
    destination_region: NeoGeoMvsCartridgeRegion,
    load: &NeoGeoMvsRegionLoad,
    known_roles: &HashSet<&str>,
    used_roles: &mut HashSet<String>,
) -> Result<(), NeoGeoMvsCartridgeError> {
    if load.length == 0 {
        return Err(invalid_manifest(format!(
            "MVS {} region load length must be non-zero",
            destination_region.as_str()
        )));
    }
    match &load.source {
        NeoGeoMvsRegionLoadSource::RomRole { id } => {
            if !known_roles.contains(id.as_str()) {
                return Err(invalid_manifest(format!(
                    "MVS {} region references unknown ROM role '{id}'",
                    destination_region.as_str()
                )));
            }
            used_roles.insert(id.clone());
        }
        NeoGeoMvsRegionLoadSource::Region { region } => {
            if region.assembly_order() > destination_region.assembly_order() {
                return Err(invalid_manifest(format!(
                    "MVS {} region cannot copy from later {} region",
                    destination_region.as_str(),
                    region.as_str()
                )));
            }
            if load.transform != NeoGeoMvsLoadTransform::Direct {
                return Err(invalid_manifest(format!(
                    "MVS {} region copies from {} only support direct byte copies",
                    destination_region.as_str(),
                    region.as_str()
                )));
            }
        }
        NeoGeoMvsRegionLoadSource::Fill { .. } => {
            if load.source_offset != 0 {
                return Err(invalid_manifest(format!(
                    "MVS {} fill load must use source offset zero",
                    destination_region.as_str()
                )));
            }
            if load.transform != NeoGeoMvsLoadTransform::Direct {
                return Err(invalid_manifest(format!(
                    "MVS {} fill load only supports direct bytes",
                    destination_region.as_str()
                )));
            }
        }
    }

    match load.transform {
        NeoGeoMvsLoadTransform::Direct => Ok(()),
        NeoGeoMvsLoadTransform::WordSwap16 => {
            if !load.source_offset.is_multiple_of(2)
                || !load.destination_offset.is_multiple_of(2)
                || !load.length.is_multiple_of(2)
            {
                return Err(invalid_manifest(format!(
                    "MVS {} word-swapped load must have 16-bit-aligned source, destination and length",
                    destination_region.as_str()
                )));
            }
            Ok(())
        }
        NeoGeoMvsLoadTransform::Interleave {
            unit_bytes,
            stride_bytes,
            byte_order,
        } => {
            if !matches!(unit_bytes, 1 | 2) || !matches!(stride_bytes, 2 | 4) {
                return Err(invalid_manifest(format!(
                    "MVS {} interleave supports only 1/2-byte units and 2/4-byte strides",
                    destination_region.as_str()
                )));
            }
            if unit_bytes > stride_bytes || !load.length.is_multiple_of(u64::from(unit_bytes)) {
                return Err(invalid_manifest(format!(
                    "MVS {} interleave length is not an integral supported unit",
                    destination_region.as_str()
                )));
            }
            if !load.source_offset.is_multiple_of(u64::from(unit_bytes))
                || !load
                    .destination_offset
                    .is_multiple_of(u64::from(unit_bytes))
            {
                return Err(invalid_manifest(format!(
                    "MVS {} interleave source and destination must align to its unit",
                    destination_region.as_str()
                )));
            }
            if byte_order == NeoGeoMvsLoadByteOrder::Swap16 && unit_bytes != 2 {
                return Err(invalid_manifest(format!(
                    "MVS {} interleave can swap bytes only in a 16-bit unit",
                    destination_region.as_str()
                )));
            }
            Ok(())
        }
    }
}

fn hash_load_source(digest: &mut Sha256, source: &NeoGeoMvsRegionLoadSource) {
    match source {
        NeoGeoMvsRegionLoadSource::RomRole { id } => {
            digest.update(b"rom_role\0");
            hash_component(digest, id.as_bytes());
        }
        NeoGeoMvsRegionLoadSource::Region { region } => {
            digest.update(b"region\0");
            hash_component(digest, region.as_str().as_bytes());
        }
        NeoGeoMvsRegionLoadSource::Fill { value } => {
            digest.update(b"fill\0");
            digest.update([*value]);
        }
    }
}

fn hash_load_transform(digest: &mut Sha256, transform: NeoGeoMvsLoadTransform) {
    match transform {
        NeoGeoMvsLoadTransform::Direct => digest.update(b"direct\0"),
        NeoGeoMvsLoadTransform::WordSwap16 => digest.update(b"word_swap_16\0"),
        NeoGeoMvsLoadTransform::Interleave {
            unit_bytes,
            stride_bytes,
            byte_order,
        } => {
            digest.update(b"interleave\0");
            digest.update([unit_bytes, stride_bytes]);
            digest.update([match byte_order {
                NeoGeoMvsLoadByteOrder::Native => 0,
                NeoGeoMvsLoadByteOrder::Swap16 => 1,
            }]);
        }
    }
}
