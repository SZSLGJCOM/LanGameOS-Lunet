//! Explicit CPS-2 physical set profiles.
//!
//! A physical profile names every required member and its board placement. It
//! is deliberately not an archive classifier: callers select the set first,
//! then the profile validates that exact selection and materializes the
//! existing region-manifest format from the verified ZIP snapshot.

use crate::input::Cps2InputLayout;
use crate::media::Cps2Media;
use crate::profile::{
    Cps2InputCapabilities, Cps2RequiredRegion, Cps2RequiredRegions, validate_required_regions,
    validate_revision_identifier,
};
use crate::regions::{
    CPS2_REGION_CONTRACT_ID, Cps2LoadTransform, Cps2ProgramProtection, Cps2Region,
    Cps2RegionManifest, Cps2RegionRange, Cps2RomLoad, Cps2RomMember, validate_set_id,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use zip::ZipArchive;

/// One explicitly placed physical ROM load in a CPS-2 profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2PhysicalRomLoad {
    source_offset: u64,
    length: u64,
    region: Cps2Region,
    destination_offset: u64,
    transform: Cps2LoadTransform,
}

impl Cps2PhysicalRomLoad {
    pub const fn new(
        source_offset: u64,
        length: u64,
        region: Cps2Region,
        destination_offset: u64,
        transform: Cps2LoadTransform,
    ) -> Self {
        Self {
            source_offset,
            length,
            region,
            destination_offset,
            transform,
        }
    }

    pub const fn source_offset(self) -> u64 {
        self.source_offset
    }

    pub const fn length(self) -> u64 {
        self.length
    }

    pub const fn region(self) -> Cps2Region {
        self.region
    }

    pub const fn destination_offset(self) -> u64 {
        self.destination_offset
    }

    pub const fn transform(self) -> Cps2LoadTransform {
        self.transform
    }

    fn as_region_load(self) -> Cps2RomLoad {
        Cps2RomLoad {
            source_offset: self.source_offset,
            length: self.length,
            region: self.region,
            destination_offset: self.destination_offset,
            transform: self.transform,
        }
    }
}

/// One explicitly named physical ROM member in a CPS-2 profile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2PhysicalRomMember {
    member_path: String,
    bytes: u64,
    loads: Vec<Cps2PhysicalRomLoad>,
}

impl Cps2PhysicalRomMember {
    pub fn new(
        member_path: impl Into<String>,
        bytes: u64,
        loads: Vec<Cps2PhysicalRomLoad>,
    ) -> Self {
        Self {
            member_path: member_path.into(),
            bytes,
            loads,
        }
    }

    pub fn member_path(&self) -> &str {
        &self.member_path
    }

    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn loads(&self) -> &[Cps2PhysicalRomLoad] {
        &self.loads
    }

    fn as_region_member(&self, sha256: [u8; 32]) -> Cps2RomMember {
        Cps2RomMember {
            member_path: self.member_path.clone(),
            bytes: self.bytes,
            sha256,
            loads: self
                .loads
                .iter()
                .copied()
                .map(Cps2PhysicalRomLoad::as_region_load)
                .collect(),
        }
    }
}

/// A typed, explicit physical layout and cabinet wiring for one CPS-2 set.
///
/// This is a board-layout description, not an approval record and not an
/// executable-media bridge. The region manifest materialized from it still
/// contains only physical ROM bytes and preserves encrypted opcode status.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2PhysicalSetProfile {
    profile_id: String,
    selected_set_id: String,
    key_member_path: String,
    program_protection: Cps2ProgramProtection,
    input_layout: Cps2InputLayout,
    required_regions: Cps2RequiredRegions,
    members: Vec<Cps2PhysicalRomMember>,
}

impl Cps2PhysicalSetProfile {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        profile_id: impl Into<String>,
        selected_set_id: impl Into<String>,
        key_member_path: impl Into<String>,
        program_protection: Cps2ProgramProtection,
        input_layout: Cps2InputLayout,
        required_regions: Cps2RequiredRegions,
        members: Vec<Cps2PhysicalRomMember>,
    ) -> Result<Self, String> {
        let profile = Self {
            profile_id: profile_id.into(),
            selected_set_id: selected_set_id.into(),
            key_member_path: key_member_path.into(),
            program_protection,
            input_layout,
            required_regions,
            members,
        };
        profile.validate()?;
        Ok(profile)
    }

    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    /// Exact archive member path that must be selected as the board key.
    pub fn key_member_path(&self) -> &str {
        &self.key_member_path
    }

    pub const fn program_protection(&self) -> Cps2ProgramProtection {
        self.program_protection
    }

    pub const fn input_layout(&self) -> Cps2InputLayout {
        self.input_layout
    }

    pub const fn input_capabilities(&self) -> Cps2InputCapabilities {
        Cps2InputCapabilities::for_layout(self.input_layout)
    }

    pub const fn required_regions(&self) -> &Cps2RequiredRegions {
        &self.required_regions
    }

    pub fn members(&self) -> &[Cps2PhysicalRomMember] {
        &self.members
    }

    /// Builds the existing hash-bound region manifest from one already
    /// verified candidate snapshot. No path is reopened and no member is
    /// inferred from a basename or a file extension.
    pub fn materialize_region_manifest(
        &self,
        media: &Cps2Media,
    ) -> Result<Cps2RegionManifest, String> {
        self.validate_media_selection(media)?;

        let mut expected = HashMap::with_capacity(self.members.len());
        for (index, member) in self.members.iter().enumerate() {
            expected.insert(normalize_member_path(&member.member_path), index);
        }

        let cursor = Cursor::new(media.archive_snapshot());
        let mut archive = ZipArchive::new(cursor)
            .map_err(|error| format!("verified CPS-2 snapshot is no longer a ZIP: {error}"))?;
        let mut resolved = HashMap::with_capacity(self.members.len());
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| {
                format!("failed to inspect verified CPS-2 entry {index}: {error}")
            })?;
            if entry.is_dir() {
                continue;
            }
            let normalized = normalize_member_path(entry.name());
            let Some(&member_index) = expected.get(&normalized) else {
                continue;
            };
            let member = &self.members[member_index];
            if entry.size() != member.bytes {
                return Err(format!(
                    "CPS-2 physical profile member {} is {} bytes; expected {}",
                    member.member_path,
                    entry.size(),
                    member.bytes
                ));
            }
            let capacity = usize::try_from(member.bytes).map_err(|_| {
                format!(
                    "CPS-2 physical profile member {} is too large",
                    member.member_path
                )
            })?;
            let mut bytes = Vec::with_capacity(capacity);
            entry.read_to_end(&mut bytes).map_err(|error| {
                format!(
                    "failed to read CPS-2 physical profile member {}: {error}",
                    member.member_path
                )
            })?;
            if bytes.len() as u64 != member.bytes {
                return Err(format!(
                    "CPS-2 physical profile member {} extracted to {} bytes; expected {}",
                    member.member_path,
                    bytes.len(),
                    member.bytes
                ));
            }
            let digest: [u8; 32] = Sha256::digest(&bytes).into();
            if resolved.insert(member_index, digest).is_some() {
                return Err(format!(
                    "CPS-2 physical profile snapshot repeats member {}",
                    member.member_path
                ));
            }
        }

        let mut members = Vec::with_capacity(self.members.len());
        for (index, member) in self.members.iter().enumerate() {
            let digest = resolved.get(&index).copied().ok_or_else(|| {
                format!(
                    "CPS-2 physical profile snapshot is missing required member {}",
                    member.member_path
                )
            })?;
            members.push(member.as_region_member(digest));
        }
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: self.selected_set_id.clone(),
            program_protection: self.program_protection,
            sizes: self.required_regions.sizes(),
            members,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), String> {
        validate_revision_identifier("physical profile id", &self.profile_id)?;
        validate_set_id(&self.selected_set_id)?;
        validate_key_member_path(&self.key_member_path, &self.selected_set_id)?;
        validate_required_regions(&self.required_regions)?;
        if self.members.is_empty() {
            return Err("CPS-2 physical set profile must contain physical ROM members".to_owned());
        }
        if self.members.iter().any(|member| {
            normalize_member_path(&member.member_path)
                == normalize_member_path(&self.key_member_path)
        }) {
            return Err(
                "CPS-2 physical key member must not be loaded into a ROM region".to_owned(),
            );
        }
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: self.selected_set_id.clone(),
            program_protection: self.program_protection,
            sizes: self.required_regions.sizes(),
            members: self
                .members
                .iter()
                .map(|member| member.as_region_member([0; 32]))
                .collect(),
        };
        manifest.validate()
    }

    fn validate_media_selection(&self, media: &Cps2Media) -> Result<(), String> {
        if media.selected_set_id() != self.selected_set_id {
            return Err(format!(
                "CPS-2 physical profile selects {}, but media selects {}",
                self.selected_set_id,
                media.selected_set_id()
            ));
        }
        if normalize_member_path(media.selected_key_entry())
            != normalize_member_path(&self.key_member_path)
        {
            return Err(format!(
                "CPS-2 physical profile expects key {}, but media selected {}",
                self.key_member_path,
                media.selected_key_entry()
            ));
        }
        Ok(())
    }
}

/// Explicit physical profile for the local Quiz Nanairo Dreams set.
pub fn qndream_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x20_0000),
        Cps2RequiredRegion::exact_ranges(
            0x100_0000,
            vec![Cps2RegionRange::new(0x80_0000, 0x80_0000)?],
        ),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "qndream.cps2",
        "qndream",
        "qndream.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::QuizFourButtons,
        required_regions,
        vec![
            physical_member(
                "tqzj.03a",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "tqzj.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "tqzj.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "tqzj.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "tqz.14m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "tqz.16m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "tqz.18m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "tqz.20m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "tqz.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "tqz.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "tqz.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Marvel Vs. Capcom CPS-2 set.
///
/// The Z80's sixteen 16 KiB bank selections address a 0x50_000-byte hardware
/// aperture, but this set only supplies bytes through 0x47_fff. Keeping the
/// assembled backing at that exact loaded end makes unpopulated banks return
/// the audio bus's existing open value instead of materializing zero-filled
/// pseudo-ROM.
pub fn mvsc_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "mvsc.cps2",
        "mvsc",
        "mvsc.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "mvce.03a",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvce.04a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.10",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvc.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvc.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvc.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvc.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvc.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvc.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvc.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "mvc.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "mvc.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "mvc.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvc.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Super Street Fighter II CPS-2 set.
///
/// This profile deliberately names the original set's members rather than
/// treating a merged archive as a generic parent/clone lookup. The sample
/// region is byte-direct for this board layout; applying the word-swapped
/// sample transform used by later CPS-2 layouts would assemble different media.
pub fn ssf2_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        // The original set loads 2.5 MiB of program ROM into the CPS-2's 4 MiB code aperture.
        // The remaining address space is an unpopulated, zero-initialized board region rather
        // than a shorter executable backing or a physically supplied ROM member.
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x28_0000)?]),
        Cps2RequiredRegion::complete(0xc0_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "ssf2.cps2",
        "ssf2",
        "ssf2.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "ssfe-03b",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ssfe.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ssfe.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ssfe-06b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ssfe.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ssf.13m",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ssf.15m",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ssf.17m",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ssf.19m",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ssf.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ssf.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ssf.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ssf.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "ssf-01a",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "ssf.q01",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "ssf.q02",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x8_0000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "ssf.q03",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x10_0000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "ssf.q04",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x18_0000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "ssf.q05",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "ssf.q06",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x28_0000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "ssf.q07",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x30_0000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "ssf.q08",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x38_0000,
                Cps2LoadTransform::Direct,
            ),
        ],
    )
}

/// Explicit physical profile for the original 1944: The Loop Master CPS-2 set.
///
/// This 2-player, 2-button board uses a 1.5 MiB populated prefix in its
/// 2 MiB program region. Its graphics region is fully populated by two
/// differently sized four-lane banks, so the physical member placements stay
/// explicit rather than being inferred from a generic CPS-2 archive shape.
pub fn nineteen_forty_four_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x20_0000, vec![Cps2RegionRange::new(0, 0x18_0000)?]),
        Cps2RequiredRegion::complete(0x140_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "1944.cps2",
        "1944",
        "1944.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerTwoButtons,
        required_regions,
        vec![
            physical_member(
                "nffe.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "nffe.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "nffe.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "nff.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "nff.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "nff.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "nff.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "nff.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "nff.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "nff.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "nff.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "nff.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "nff.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "nff.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original 19XX: The War Against Destiny CPS-2 set.
///
/// The board has a 2.5 MiB populated program prefix and two independently
/// populated graphics ranges. Keeping the six MiB graphics aperture between
/// them unpopulated is part of the physical layout; it must not be synthesized
/// from archive member names or a generic CPS-2 template.
pub fn nineteen_xx_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x28_0000)?]),
        Cps2RequiredRegion::exact_ranges(
            0x100_0000,
            vec![
                Cps2RegionRange::new(0, 0x20_0000)?,
                Cps2RegionRange::new(0x80_0000, 0x80_0000)?,
            ],
        ),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "19xx.cps2",
        "19xx",
        "19xx.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerTwoButtons,
        required_regions,
        vec![
            physical_member(
                "19xe.03b",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "19xe.04b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "19xe.05b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "19xe.06b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "19x.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "19x.13m",
                0x8_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "19x.15m",
                0x8_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "19x.17m",
                0x8_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "19x.19m",
                0x8_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "19x.14m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "19x.16m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "19x.18m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "19x.20m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "19x.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "19x.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "19x.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Super Puzzle Fighter II Turbo CPS-2 set.
///
/// This board reserves its first eight MiB of graphics ROM address space with a
/// hardware zero fill, then populates only the final four MiB through four
/// interleaved lanes. Its Z80 region also combines a continued bank ROM with a
/// second discrete ROM, so the sparse ranges remain part of the selected media
/// contract instead of being inferred from common CPS-2 member names.
pub fn spf2t_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x10_0000)?]),
        Cps2RequiredRegion::exact_ranges(
            0xc0_0000,
            vec![Cps2RegionRange::new(0x80_0000, 0x40_0000)?],
        ),
        Cps2RequiredRegion::exact_ranges(
            0x5_0000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "spf2t.cps2",
        "spf2t",
        "spf2t.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerTwoButtons,
        required_regions,
        vec![
            physical_member(
                "pzfe.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pzf.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pzf.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pzf.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pzf.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pzf.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "pzf.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "pzf.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "pzf.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pzf.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Dungeons & Dragons: Tower of Doom CPS-2 set.
///
/// Its graphics aperture is contiguous but assembled from an eight MiB
/// four-lane bank followed by a four MiB mixed-size bank. The selected audio
/// CPU ROM uses only the fixed and switched windows, so both the exact member
/// loads and the address hole remain part of this media contract.
pub fn ddtod_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x28_0000)?]),
        Cps2RequiredRegion::complete(0xc0_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "ddtod.cps2",
        "ddtod",
        "ddtod.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::FourPlayerFourButtons,
        required_regions,
        vec![
            physical_member(
                "dade.03c",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dade.04c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dade.05c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dad.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dad.07a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dad.13m",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dad.15m",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dad.17m",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dad.19m",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dad.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dad.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dad.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dad.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "dad.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "dad.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dad.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Street Fighter Alpha / Zero CPS-2 set.
///
/// This board leaves the first eight MiB of graphics address space unused and
/// populates only the following four-lane bank. The profile names that sparse
/// arrangement and the selected Euro program revision instead of treating the
/// merged archive as a generic parent/clone lookup.
pub fn sfa_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x20_0000),
        Cps2RequiredRegion::exact_ranges(
            0x100_0000,
            vec![Cps2RegionRange::new(0x80_0000, 0x80_0000)?],
        ),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "sfa.cps2",
        "sfa",
        "sfa.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "sfze.03d",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfze.04b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfz.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfz.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfz.14m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfz.16m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfz.18m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfz.20m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "sfz.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "sfz.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "sfz.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfz.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Hyper Street Fighter II CPS-2 set.
///
/// The selected USA program and shared graphics/audio members fill one large
/// four-lane graphics bank and a single 8 MiB QSound sample ROM. That single
/// sample aperture is part of the media contract for this set.
pub fn hsf2_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "hsf2.cps2",
        "hsf2",
        "hsf2.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "hs2u.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2u.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2.10",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "hs2.13m",
                0x80_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "hs2.15m",
                0x80_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "hs2.17m",
                0x80_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "hs2.19m",
                0x80_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "hs2.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "hs2.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "hs2.11m",
                0x80_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Marvel Super Heroes CPS-2 set.
///
/// Declares the selected Euro program revision and the two contiguous four-lane
/// graphics banks carried by the parent archive, rather than resolving clones
/// from a merged ZIP by basename alone.
pub fn msh_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "msh.cps2",
        "msh",
        "msh.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "mshe.03e",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mshe.04e",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.06b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.07a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.08a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.09a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.10b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "msh.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "msh.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "msh.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "msh.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "msh.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "msh.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "msh.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "msh.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "msh.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "msh.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "msh.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original X-Men: Children of the Atom CPS-2 set.
///
/// The parent set id is `xmcota` while the physical ROM prefix is `xmn`. This
/// profile binds that exact mapping, including the highest selected Euro
/// program and audio revisions present in the parent archive.
pub fn xmcota_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "xmcota.cps2",
        "xmcota",
        "xmcota.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "xmne.03f",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmne.04f",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmne.05b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmn.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmn.07a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmn.08a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmn.09a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmne.10b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmn.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xmn.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xmn.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xmn.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xmn.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xmn.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xmn.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xmn.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "xmn.01a",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "xmn.02a",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "xmn.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xmn.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Vampire Savior CPS-2 set.
///
/// Declares the selected Euro program revision and the two contiguous four-lane
/// graphics banks carried by the parent archive.
pub fn vsav_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "vsav.cps2",
        "vsav",
        "vsav.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "vm3e.03d",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3e.04d",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.07b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.08a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.09b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.10b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vm3.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vm3.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vm3.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vm3.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vm3.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vm3.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vm3.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "vm3.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "vm3.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "vm3.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vm3.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Armored Warriors CPS-2 set.
///
/// Declares the selected Euro program revision and the mixed-size four-lane
/// graphics banks carried by the parent archive. Cabinet wiring is the
/// two-player three-button subset of the board's three-player panel.
pub fn armwar_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x140_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "armwar.cps2",
        "armwar",
        "armwar.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::ThreePlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "pwge.03c",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwge.04c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwge.05b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwg.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwg.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwg.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwg.09a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwg.10",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwg.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pwg.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pwg.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pwg.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pwg.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pwg.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pwg.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pwg.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "pwg.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "pwg.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "pwg.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pwg.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Giga Wing CPS-2 set.
///
/// The parent set uses the USA program prefix `ggwu` with a 1.5 MiB populated
/// program prefix, one four-lane graphics bank at the start of a 16 MiB
/// aperture, and a single Z80 audio ROM.
pub fn gigawing_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x20_0000, vec![Cps2RegionRange::new(0, 0x18_0000)?]),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "gigawing.cps2",
        "gigawing",
        "gigawing.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerTwoButtons,
        required_regions,
        vec![
            physical_member(
                "ggwu.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ggwu.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ggw.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ggw.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ggw.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ggw.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "ggw.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "ggw.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "ggw.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "ggw.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Dimahoo CPS-2 set.
///
/// Declares the selected Euro program revision, one four-lane graphics bank at
/// the start of a 16 MiB aperture, and the board's two-player three-button
/// cabinet wiring.
pub fn dimahoo_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x20_0000),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "dimahoo.cps2",
        "dimahoo",
        "dimahoo.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "gmde.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "gmd.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "gmd.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "gmd.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "gmd.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "gmd.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "gmd.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "gmd.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "gmd.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "gmd.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "gmd.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "gmd.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Street Fighter Alpha 2 CPS-2 set.
///
/// Declares the selected Euro program revision, mixed-size four-lane graphics
/// banks, and six-button cabinet wiring. The 4 MiB code aperture is only
/// populated through 3 MiB.
pub fn sfa2_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x30_0000)?]),
        Cps2RequiredRegion::complete(0x140_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "sfa2.cps2",
        "sfa2",
        "sfa2.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "sz2e.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz2e.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz2.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz2.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz2.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz2.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz2.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz2.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz2.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz2.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz2.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz2.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz2.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz2.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "sz2.01a",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "sz2.02a",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "sz2.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz2.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Street Fighter Alpha 3 CPS-2 set.
///
/// Declares the selected Euro program revision and two contiguous four-lane
/// graphics banks carried by the parent archive.
pub fn sfa3_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "sfa3.cps2",
        "sfa3",
        "sfa3.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "sz3e.03c",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3e.04c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.05c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.06c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.07c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.08c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.09c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.10b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz3.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz3.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz3.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz3.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz3.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz3.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sz3.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "sz3.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "sz3.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "sz3.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sz3.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Marvel Super Heroes vs. Street Fighter.
///
/// Declares the selected Euro program revision and the two contiguous four-lane
/// graphics banks carried by the parent archive.
pub fn mshvsf_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "mshvsf.cps2",
        "mshvsf",
        "mshvsf.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "mvse.03f",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvse.04f",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.07b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.08a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.09b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.10b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvs.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvs.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvs.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvs.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvs.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvs.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mvs.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "mvs.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "mvs.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "mvs.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mvs.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for X-Men vs. Street Fighter.
///
/// Declares the selected Euro program revision. The 4 MiB code aperture is only
/// populated through 3.5 MiB.
pub fn xmvsf_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x38_0000)?]),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "xmvsf.cps2",
        "xmvsf",
        "xmvsf.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "xvse.03f",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvse.04f",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvs.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvs.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvs.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvs.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvs.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvs.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xvs.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xvs.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xvs.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xvs.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xvs.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xvs.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "xvs.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "xvs.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "xvs.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "xvs.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "xvs.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Dungeons & Dragons: Shadow over Mystara.
///
/// Declares the selected Euro program revision and mixed-size four-lane graphics
/// banks. Cabinet wiring follows the shared six-button CPS-2 research layout.
pub fn ddsom_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x180_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "ddsom.cps2",
        "ddsom",
        "ddsom.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::FourPlayerFourButtons,
        required_regions,
        vec![
            physical_member(
                "dd2e.03e",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2e.04e",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2e.05e",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2e.06e",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2e.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2e.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2e.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2e.10",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dd2.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dd2.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dd2.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dd2.14m",
                0x20_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dd2.16m",
                0x20_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dd2.18m",
                0x20_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "dd2.20m",
                0x20_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "dd2.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "dd2.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "dd2.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "dd2.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for the original Cyberbots CPS-2 set.
pub fn cybots_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "cybots.cps2",
        "cybots",
        "cybots.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "cybe.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cybe.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.10",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "cyb.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "cyb.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "cyb.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "cyb.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "cyb.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "cyb.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "cyb.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "cyb.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "cyb.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "cyb.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "cyb.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Darkstalkers / Vampire: The Night Warriors.
///
/// Declares the selected Euro program revision and mixed-size four-lane graphics
/// banks carried by the parent archive.
pub fn dstlk_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x140_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "dstlk.cps2",
        "dstlk",
        "dstlk.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "vame.03a",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vame.04a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vame.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vame.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vame.07a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vame.08a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vame.09a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vame.10a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vam.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vam.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vam.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vam.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vam.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vam.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vam.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vam.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "vam.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "vam.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "vam.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vam.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Night Warriors / Vampire Hunter.
///
/// Declares the selected Euro program revision and two contiguous four-lane
/// graphics banks carried by the parent archive.
pub fn nwarr_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "nwarr.cps2",
        "nwarr",
        "nwarr.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "vphe.03f",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vphe.04c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vphe.05d",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vphe.06c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vphe.07b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vphe.08b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vphe.09b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vphe.10b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vph.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vph.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vph.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vph.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vph.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vph.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vph.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vph.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "vph.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "vph.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "vph.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vph.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Vampire Savior 2.
///
/// Japan-only parent set using the `vs2j` program prefix and two contiguous
/// four-lane graphics banks.
pub fn vsav2_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "vsav2.cps2",
        "vsav2",
        "vsav2.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "vs2j.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2j.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2j.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2j.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2j.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2j.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2j.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2j.10",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vs2.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vs2.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vs2.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vs2.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vs2.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vs2.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vs2.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "vs2.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "vs2.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "vs2.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vs2.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Vampire Hunter 2.
///
/// Japan-only parent set using the highest `vh2j` program revision present in
/// the parent archive.
pub fn vhunt2_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x40_0000),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "vhunt2.cps2",
        "vhunt2",
        "vhunt2.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "vh2j.03a",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2j.04a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2j.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2j.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2j.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2j.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2j.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2j.10",
                0x8_0000,
                Cps2Region::MainCpu,
                0x38_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vh2.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vh2.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vh2.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vh2.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vh2.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vh2.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "vh2.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "vh2.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "vh2.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "vh2.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "vh2.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Super Street Fighter II Turbo.
///
/// Declares the selected Euro program revision and three contiguous four-lane
/// graphics banks. The 4 MiB code aperture is only populated through 3.5 MiB.
pub fn ssf2t_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x38_0000)?]),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "ssf2t.cps2",
        "ssf2t",
        "ssf2t.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "sfxe.03c",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfxe.04a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfxe.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfxe.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfxe.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfxe.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfx.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfx.13m",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.15m",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.17m",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.19m",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.21m",
                0x10_0000,
                Cps2Region::Graphics,
                0xc0_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.23m",
                0x10_0000,
                Cps2Region::Graphics,
                0xc0_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.25m",
                0x10_0000,
                Cps2Region::Graphics,
                0xc0_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sfx.27m",
                0x10_0000,
                Cps2Region::Graphics,
                0xc0_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "sfx.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "sfx.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "sfx.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sfx.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Alien vs. Predator (Europe).
pub fn avsp_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x20_0000),
        Cps2RequiredRegion::exact_ranges(0x100_0000, vec![Cps2RegionRange::new(0, 0xc0_0000)?]),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "avsp.cps2",
        "avsp",
        "avsp.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::ThreePlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "avpe.03d",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "avpe.04d",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "avp.05d",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "avp.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "avp.13m",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "avp.15m",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "avp.17m",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "avp.19m",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "avp.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "avp.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "avp.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "avp.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "avp.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "avp.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "avp.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Battle Circuit (Europe).
pub fn batcir_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x38_0000)?]),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "batcir.cps2",
        "batcir",
        "batcir.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::FourPlayerTwoButtons,
        required_regions,
        vec![
            physical_member(
                "btce.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btce.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btce.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btce.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btc.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btc.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btc.09",
                0x8_0000,
                Cps2Region::MainCpu,
                0x30_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btc.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "btc.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "btc.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "btc.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "btc.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "btc.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "btc.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "btc.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Janpai Puzzle Choukou (SIMM board).
pub fn choko_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x10_0000),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "choko.cps2",
        "choko",
        "choko.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::OnePlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "tkoj.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "tkoj.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "tkoj1_d.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "tkoj1_c.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                1,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "tkoj1_b.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "tkoj1_a.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                3,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "tkoj3_d.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "tkoj3_c.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                5,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "tkoj3_b.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "tkoj3_a.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                7,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "tko.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "tkoj5_a.simm5",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 2 },
            ),
            physical_member(
                "tkoj5_b.simm5",
                0x20_0000,
                Cps2Region::QSoundSamples,
                1,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 2 },
            ),
        ],
    )
}

/// Explicit physical profile for Capcom Sports Club (Europe).
pub fn csclub_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x28_0000)?]),
        Cps2RequiredRegion::exact_ranges(
            0x100_0000,
            vec![Cps2RegionRange::new(0x80_0000, 0x80_0000)?],
        ),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "csclub.cps2",
        "csclub",
        "csclub.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "csce.03a",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csce.04a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csce.05a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csce.06a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csce.07a",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.73",
                0x8_0000,
                Cps2Region::Graphics,
                0x800000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.63",
                0x8_0000,
                Cps2Region::Graphics,
                0x800002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.83",
                0x8_0000,
                Cps2Region::Graphics,
                0x800004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.93",
                0x8_0000,
                Cps2Region::Graphics,
                0x800006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.74",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.64",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.84",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.94",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.75",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.65",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.85",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.95",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.76",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.66",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.86",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "csc.96",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "csc.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "csc.51",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.52",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x80000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.53",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x100000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.54",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x180000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.55",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x200000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.56",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x280000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.57",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x300000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "csc.58",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x380000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Eco Fighters (World).
pub fn ecofghtr_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x20_0000),
        Cps2RequiredRegion::complete(0xc0_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "ecofghtr.cps2",
        "ecofghtr",
        "ecofghtr.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerThreeButtonsWithSpinners,
        required_regions,
        vec![
            physical_member(
                "uece.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "uece.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "uece.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "uece.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "uec.13m",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "uec.15m",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "uec.17m",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "uec.19m",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "uec.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "uec.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "uec.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "uec.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "uec.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "uec.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "uec.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Jyangokushi (SIMM board).
pub fn jyangoku_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x10_0000, vec![Cps2RegionRange::new(0, 0x8_0000)?]),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "jyangoku.cps2",
        "jyangoku",
        "jyangoku.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::OnePlayerTwoButtons,
        required_regions,
        vec![
            physical_member(
                "majj.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "maj1_d.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "maj1_c.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                1,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "maj1_b.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "maj1_a.simm1",
                0x20_0000,
                Cps2Region::Graphics,
                3,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "maj3_d.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "maj3_c.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                5,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "maj3_b.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "maj3_a.simm3",
                0x20_0000,
                Cps2Region::Graphics,
                7,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "maj.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "maj5_a.simm5",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 2 },
            ),
            physical_member(
                "maj5_b.simm5",
                0x20_0000,
                Cps2Region::QSoundSamples,
                1,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 2 },
            ),
        ],
    )
}

/// Explicit physical profile for Mega Man: The Power Battle (CPS-2 USA).
/// The local merged archive stores the shared third program payload under
/// `rcmu_21a.6f` (same CRC as MAME `rcm.05b`) rather than the parent basename.
pub fn mmancp2u_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x20_0000, vec![Cps2RegionRange::new(0, 0x18_0000)?]),
        Cps2RequiredRegion::exact_ranges(
            0x100_0000,
            vec![Cps2RegionRange::new(0x80_0000, 0x80_0000)?],
        ),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "mmancp2u.cps2",
        "mmancp2u",
        "mmancp2u.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "rcmu.03b",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcmu.04b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcmu_21a.6f",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.73",
                0x8_0000,
                Cps2Region::Graphics,
                0x800000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.63",
                0x8_0000,
                Cps2Region::Graphics,
                0x800002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.83",
                0x8_0000,
                Cps2Region::Graphics,
                0x800004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.93",
                0x8_0000,
                Cps2Region::Graphics,
                0x800006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.74",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.64",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.84",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.94",
                0x8_0000,
                Cps2Region::Graphics,
                0xa00006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.75",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.65",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.85",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.95",
                0x8_0000,
                Cps2Region::Graphics,
                0xc00006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.76",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.66",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.86",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rcm.96",
                0x8_0000,
                Cps2Region::Graphics,
                0xe00006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "rcm.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "rcm.51",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.52",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x80000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.53",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x100000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.54",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x180000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.55",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x200000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.56",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x280000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.57",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x300000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rcm.58",
                0x8_0000,
                Cps2Region::QSoundSamples,
                0x380000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Mega Man 2: The Power Fighters (USA).
pub fn megaman2_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x20_0000, vec![Cps2RegionRange::new(0, 0x18_0000)?]),
        Cps2RequiredRegion::exact_ranges(
            0x100_0000,
            vec![Cps2RegionRange::new(0x80_0000, 0x80_0000)?],
        ),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "megaman2.cps2",
        "megaman2",
        "megaman2.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "rm2u.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rm2u.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rm2.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rm2.14m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rm2.16m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rm2.18m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "rm2.20m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "rm2.01a",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "rm2.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "rm2.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "rm2.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Mars Matrix (USA).
pub fn mmatrix_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x20_0000, vec![Cps2RegionRange::new(0, 0x18_0000)?]),
        Cps2RequiredRegion::complete(0x200_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "mmatrix.cps2",
        "mmatrix",
        "mmatrix.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerOneButton,
        required_regions,
        vec![
            physical_member(
                "mmxu.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mmxu.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mmxu.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mmx.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mmx.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mmx.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mmx.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mmx.14m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mmx.16m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mmx.18m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "mmx.20m",
                0x40_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "mmx.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "mmx.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mmx.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Mighty! Pang (Europe, SIMM board).
pub fn mpang_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x10_0000),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "mpang.cps2",
        "mpang",
        "mpang.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerOneButton,
        required_regions,
        vec![
            physical_member(
                "mpne.03c",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mpne.04c",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mpn-simm.01c",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "mpn-simm.01d",
                0x20_0000,
                Cps2Region::Graphics,
                1,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "mpn-simm.01a",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "mpn-simm.01b",
                0x20_0000,
                Cps2Region::Graphics,
                3,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "mpn-simm.03c",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "mpn-simm.03d",
                0x20_0000,
                Cps2Region::Graphics,
                5,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "mpn-simm.03a",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "mpn-simm.03b",
                0x20_0000,
                Cps2Region::Graphics,
                7,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "mpn.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "mpn-simm.05a",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "mpn-simm.05b",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Progear (Asia); Europe parent ROMs are absent from the local archive.
pub fn progeara_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x10_0000),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        "progeara.cps2",
        "progeara",
        "progeara.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                "pgaa.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pgaa.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pga-simm.01c",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pga-simm.01d",
                0x20_0000,
                Cps2Region::Graphics,
                1,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pga-simm.01a",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pga-simm.01b",
                0x20_0000,
                Cps2Region::Graphics,
                3,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pga-simm.03c",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pga-simm.03d",
                0x20_0000,
                Cps2Region::Graphics,
                5,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pga-simm.03a",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pga-simm.03b",
                0x20_0000,
                Cps2Region::Graphics,
                7,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "pga.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "pga-simm.05a",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pga-simm.05b",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pga-simm.06a",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pga-simm.06b",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x60_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Puzz Loop 2 (Europe, SIMM board).
pub fn pzloop2_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x20_0000),
        Cps2RequiredRegion::complete(0x100_0000),
        Cps2RequiredRegion::exact_ranges(
            0x28_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x18_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "pzloop2.cps2",
        "pzloop2",
        "pzloop2.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerOneButtonWithPaddles,
        required_regions,
        vec![
            physical_member(
                "pl2e.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pl2e.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pl2e.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pl2e.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pl2-simm.01c",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pl2-simm.01d",
                0x20_0000,
                Cps2Region::Graphics,
                1,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pl2-simm.01a",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pl2-simm.01b",
                0x20_0000,
                Cps2Region::Graphics,
                3,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pl2-simm.03c",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pl2-simm.03d",
                0x20_0000,
                Cps2Region::Graphics,
                5,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pl2-simm.03a",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            physical_member(
                "pl2-simm.03b",
                0x20_0000,
                Cps2Region::Graphics,
                7,
                Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "pl2.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "pl2-simm.05a",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pl2-simm.05b",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Ring of Destruction: Slammasters II (Europe).
pub fn ringdest_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x30_0000)?]),
        Cps2RequiredRegion::complete(0x120_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "ringdest.cps2",
        "ringdest",
        "ringdest.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "smbe.03b",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "smbe.04b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "smbe.05b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "smbe.06b",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "smb.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "smb.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "smb.13m",
                0x20_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.15m",
                0x20_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.17m",
                0x20_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.19m",
                0x20_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.14m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.16m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.18m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.20m",
                0x20_0000,
                Cps2Region::Graphics,
                0x80_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.21m",
                0x8_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.23m",
                0x8_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.25m",
                0x8_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "smb.27m",
                0x8_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "smb.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "smb.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "smb.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "smb.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Street Fighter Zero 2 Alpha (Asia).
pub fn sfz2al_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x30_0000)?]),
        Cps2RequiredRegion::complete(0x140_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x40_0000),
    );
    Cps2PhysicalSetProfile::new(
        "sfz2al.cps2",
        "sfz2al",
        "sfz2al.key",
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        vec![
            physical_member(
                "szaa.03",
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "szaa.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "szaa.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "szaa.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "szaa.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "szaa.08",
                0x8_0000,
                Cps2Region::MainCpu,
                0x28_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sza.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sza.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sza.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sza.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sza.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sza.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sza.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "sza.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "sza.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "sza.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "sza.11m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "sza.12m",
                0x20_0000,
                Cps2Region::QSoundSamples,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

/// Explicit physical profile for Super Gem Fighter: Mini Mix (USA).
pub fn sgemf_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    sgemf_family_profile("sgemf.cps2", "sgemf", "sgemf.key", "pcfu.03")
}

/// Explicit physical profile for Pocket Fighter (Japan 970904), MAME clone of sgemf.
///
/// MAME pfghtj differs from sgemf only in the first main CPU lane (pcfj.03)
/// and the per-set decryption key; graphics, audio and QSound media are shared.
pub fn pfghtj_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    sgemf_family_profile("pfghtj.cps2", "pfghtj", "pfghtj.key", "pcfj.03")
}

/// Builds a MAME program-only clone of `parent`: identical regions, loads and shared
/// graphics/audio/QSound media, with the listed main CPU lanes renamed and a per-set key.
fn program_clone_profile(
    parent: Cps2PhysicalSetProfile,
    set_id: &str,
    key_member: &str,
    renames: &[(&str, &str)],
) -> Result<Cps2PhysicalSetProfile, String> {
    for (from, _) in renames {
        if !parent
            .members()
            .iter()
            .any(|member| member.member_path() == *from)
        {
            return Err(format!(
                "{set_id}: parent {} has no member {from}",
                parent.selected_set_id()
            ));
        }
    }
    let members = parent
        .members()
        .iter()
        .map(|member| {
            let path = renames
                .iter()
                .find(|(from, _)| *from == member.member_path())
                .map_or(member.member_path(), |(_, to)| *to);
            Cps2PhysicalRomMember::new(path, member.bytes(), member.loads().to_vec())
        })
        .collect();
    Cps2PhysicalSetProfile::new(
        format!("{set_id}.cps2"),
        set_id,
        key_member,
        parent.program_protection(),
        parent.input_layout(),
        parent.required_regions().clone(),
        members,
    )
}

/// Super Gem Fighter: Mini Mix (Asia 970904): MAME `sgemfa`, clone of `sgemf` (program lanes and key only).
pub fn sgemfa_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        sgemf_physical_set_profile()?,
        "sgemfa",
        "sgemfa.key",
        &[("pcfu.03", "pcfa.03")],
    )
}

/// Alien vs. Predator (USA 940520): MAME `avspu`, clone of `avsp` (program lanes and key only).
pub fn avspu_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        avsp_physical_set_profile()?,
        "avspu",
        "avspu.key",
        &[("avpe.03d", "avpu.03d"), ("avpe.04d", "avpu.04d")],
    )
}

/// Dungeons & Dragons: Tower of Doom (Japan 940412): MAME `ddtodj`, clone of `ddtod` (program lanes and key only).
pub fn ddtodj_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        ddtod_physical_set_profile()?,
        "ddtodj",
        "ddtodj.key",
        &[
            ("dade.03c", "dadj.03c"),
            ("dade.04c", "dadj.04c"),
            ("dade.05c", "dadj.05c"),
        ],
    )
}

/// Marvel Vs. Capcom: Clash of Super Heroes (USA 980123): MAME `mvscu`, clone of `mvsc` (program lanes and key only).
pub fn mvscu_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        mvsc_physical_set_profile()?,
        "mvscu",
        "mvscu.key",
        &[("mvce.03a", "mvcu.03d"), ("mvce.04a", "mvcu.04d")],
    )
}

/// Street Fighter Alpha 3 (USA 980904): MAME `sfa3u`, clone of `sfa3` (program lanes and key only).
pub fn sfa3u_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        sfa3_physical_set_profile()?,
        "sfa3u",
        "sfa3u.key",
        &[("sz3e.03c", "sz3u.03c"), ("sz3e.04c", "sz3u.04c")],
    )
}

/// Hyper Street Fighter II: The Anniversary Edition (Asia 040202): MAME `hsf2a`, clone of `hsf2` (program lanes and key only).
pub fn hsf2a_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        hsf2_physical_set_profile()?,
        "hsf2a",
        "hsf2a.key",
        &[("hs2u.03", "hs2a.03"), ("hs2u.04", "hs2a.04")],
    )
}

/// Mars Matrix: Hyper Solid Shooting (Japan 000412): MAME `mmatrixj`, clone of `mmatrix` (program lanes and key only).
pub fn mmatrixj_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        mmatrix_physical_set_profile()?,
        "mmatrixj",
        "mmatrixj.key",
        &[
            ("mmxu.03", "mmxj.03"),
            ("mmxu.04", "mmxj.04"),
            ("mmxu.05", "mmxj.05"),
        ],
    )
}

/// 1944: The Loop Master (Japan 000620): MAME `1944j`, clone of `1944` (program lanes and key only).
pub fn nineteen_forty_four_j_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        nineteen_forty_four_physical_set_profile()?,
        "1944j",
        "1944j.key",
        &[("nffe.03", "nffj.03"), ("nffe.05", "nffj.05")],
    )
}

/// Dimahoo (USA 000121): MAME `dimahoou`, clone of `dimahoo` (program lanes and key only).
pub fn dimahoou_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        dimahoo_physical_set_profile()?,
        "dimahoou",
        "dimahoou.key",
        &[("gmde.03", "gmdu.03")],
    )
}

/// Marvel Super Heroes Vs. Street Fighter (USA 970827): MAME `mshvsfu`, clone of `mshvsf` (program lanes and key only).
pub fn mshvsfu_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        mshvsf_physical_set_profile()?,
        "mshvsfu",
        "mshvsfu.key",
        &[
            ("mvse.03f", "mvsu.03g"),
            ("mvse.04f", "mvsu.04g"),
            ("mvs.05a", "mvs.05d"),
        ],
    )
}

/// Eco Fighters (USA 940215): MAME `ecofghtru`, clone of `ecofghtr` (program lanes and key only).
pub fn ecofghtru_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        ecofghtr_physical_set_profile()?,
        "ecofghtru",
        "ecofghtru.key",
        &[
            ("uece.03", "uecu.03a"),
            ("uece.04", "uecu.04a"),
            ("uece.05", "uecu.05a"),
            ("uece.06", "uecu.06a"),
        ],
    )
}

/// Dungeons & Dragons: Tower of Doom (USA 940125): MAME `ddtodu`, clone of `ddtod` (program lanes and key only).
pub fn ddtodu_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        ddtod_physical_set_profile()?,
        "ddtodu",
        "ddtodu.key",
        &[
            ("dade.03c", "dadu.03b"),
            ("dade.04c", "dadu.04b"),
            ("dade.05c", "dadu.05b"),
            ("dad.06a", "dad.06"),
            ("dad.07a", "dad.07"),
        ],
    )
}

/// Super Street Fighter II Turbo (USA 940323): MAME `ssf2tu`, clone of `ssf2t` (program lanes and key only).
pub fn ssf2tu_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        ssf2t_physical_set_profile()?,
        "ssf2tu",
        "ssf2tu.key",
        &[
            ("sfxe.03c", "sfxu.03e"),
            ("sfxe.04a", "sfxu.04a"),
            ("sfxe.05", "sfxu.05"),
            ("sfxe.06a", "sfxu.06b"),
            ("sfxe.07", "sfxu.07a"),
            ("sfxe.08", "sfxu.08"),
        ],
    )
}

/// Alien vs. Predator (Japan 940520): MAME `avspj`, clone of `avsp` (program lanes and key only).
pub fn avspj_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        avsp_physical_set_profile()?,
        "avspj",
        "avspj.key",
        &[("avpe.03d", "avpj.03d"), ("avpe.04d", "avpj.04d")],
    )
}

/// Darkstalkers: The Night Warriors (USA 940818): MAME `dstlku`, clone of `dstlk` (program lanes and key only).
pub fn dstlku_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        dstlk_physical_set_profile()?,
        "dstlku",
        "dstlku.key",
        &[
            ("vame.03a", "vamu.03b"),
            ("vame.04a", "vamu.04b"),
            ("vame.05a", "vamu.05b"),
            ("vame.06a", "vamu.06b"),
            ("vame.07a", "vamu.07b"),
            ("vame.08a", "vamu.08b"),
            ("vame.09a", "vamu.09b"),
            ("vame.10a", "vamu.10b"),
        ],
    )
}

/// Ring of Destruction: Slammasters II (Asia 940831): MAME `ringdesta`, clone of `ringdest` (program lanes and key only).
pub fn ringdesta_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        ringdest_physical_set_profile()?,
        "ringdesta",
        "ringdesta.key",
        &[
            ("smbe.03b", "smba.03a"),
            ("smbe.04b", "smba.04a"),
            ("smbe.05b", "smba.05a"),
            ("smbe.06b", "smba.06a"),
        ],
    )
}

/// Armored Warriors (USA 941024): MAME `armwaru`, clone of `armwar` (program lanes and key only).
pub fn armwaru_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        armwar_physical_set_profile()?,
        "armwaru",
        "armwaru.key",
        &[
            ("pwge.03c", "pwgu.03b"),
            ("pwge.04c", "pwgu.04b"),
            ("pwge.05b", "pwgu.05b"),
        ],
    )
}

/// X-Men Vs. Street Fighter (Asia 961023): MAME `xmvsfa`, clone of `xmvsf` (program lanes and key only).
pub fn xmvsfa_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        xmvsf_physical_set_profile()?,
        "xmvsfa",
        "xmvsfa.key",
        &[("xvse.03f", "xvsa.03k"), ("xvse.04f", "xvsa.04k")],
    )
}

/// Battle Circuit (Asia 970319): MAME `batcira`, clone of `batcir` (program lanes and key only).
pub fn batcira_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        batcir_physical_set_profile()?,
        "batcira",
        "batcira.key",
        &[
            ("btce.03", "btca.03"),
            ("btce.04", "btca.04"),
            ("btce.05", "btca.05"),
            ("btce.06", "btca.06"),
        ],
    )
}

/// Vampire Savior: The Lord of Vampire (USA 970519): MAME `vsavu`, clone of `vsav` (program lanes and key only).
pub fn vsavu_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        vsav_physical_set_profile()?,
        "vsavu",
        "vsavu.key",
        &[("vm3e.03d", "vm3u.03d"), ("vm3e.04d", "vm3u.04d")],
    )
}

/// Vampire Savior: The Lord of Vampire (Asia 970519): MAME `vsava`, clone of `vsav` (program lanes and key only).
pub fn vsava_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        vsav_physical_set_profile()?,
        "vsava",
        "vsava.key",
        &[("vm3e.03d", "vm3a.03d"), ("vm3e.04d", "vm3a.04d")],
    )
}

/// Giga Wing (Hispanic 990222): MAME `gigawingh`, clone of `gigawing` (program lanes and key only).
pub fn gigawingh_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        gigawing_physical_set_profile()?,
        "gigawingh",
        "gigawingh.key",
        &[("ggwu.03", "ggwh.03a"), ("ggwu.04", "ggwh.04a")],
    )
}

/// 1944: The Loop Master (USA 000620): MAME `1944u`, clone of `1944` (program lanes and key only).
pub fn nineteen_forty_four_u_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        nineteen_forty_four_physical_set_profile()?,
        "1944u",
        "1944u.key",
        &[("nffe.03", "nffu.03"), ("nffe.05", "nffu.05")],
    )
}

/// X-Men: Children of the Atom (USA 950105): MAME `xmcotau`, clone of `xmcota` (program lanes and key only).
pub fn xmcotau_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        xmcota_physical_set_profile()?,
        "xmcotau",
        "xmcotau.key",
        &[
            ("xmne.03f", "xmnu.03e"),
            ("xmne.04f", "xmnu.04e"),
            ("xmne.05b", "xmn.05a"),
            ("xmne.10b", "xmn.10a"),
        ],
    )
}

/// Darkstalkers: The Night Warriors (Asia 940705): MAME `dstlka`, clone of `dstlk` (program lanes and key only).
pub fn dstlka_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        dstlk_physical_set_profile()?,
        "dstlka",
        "dstlka.key",
        &[
            ("vame.03a", "vama.03a"),
            ("vame.04a", "vama.04a"),
            ("vame.05a", "vama.05a"),
            ("vame.06a", "vama.06a"),
            ("vame.07a", "vama.07a"),
            ("vame.08a", "vama.08a"),
            ("vame.09a", "vama.09a"),
            ("vame.10a", "vama.10a"),
        ],
    )
}

/// Super Street Fighter II Turbo (Asia 940223): MAME `ssf2ta`, clone of `ssf2t` (program lanes and key only).
pub fn ssf2ta_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        ssf2t_physical_set_profile()?,
        "ssf2ta",
        "ssf2ta.key",
        &[
            ("sfxe.03c", "sfxa.03c"),
            ("sfxe.04a", "sfxa.04a"),
            ("sfxe.05", "sfxa.05"),
            ("sfxe.06a", "sfxa.06a"),
            ("sfxe.07", "sfxa.07"),
            ("sfxe.08", "sfxa.08"),
        ],
    )
}

/// Ring of Destruction: Slammasters II (Hispanic 940902): MAME `ringdesth`, clone of `ringdest` (program lanes and key only).
pub fn ringdesth_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        ringdest_physical_set_profile()?,
        "ringdesth",
        "ringdesth.key",
        &[
            ("smbe.03b", "smbh.03b"),
            ("smbe.04b", "smbh.04b"),
            ("smbe.05b", "smbh.05b"),
        ],
    )
}

/// Marvel Super Heroes Vs. Street Fighter (Asia 970625): MAME `mshvsfa`, clone of `mshvsf` (program lanes and key only).
pub fn mshvsfa_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        mshvsf_physical_set_profile()?,
        "mshvsfa",
        "mshvsfa.key",
        &[("mvse.03f", "mvsa.03f"), ("mvse.04f", "mvsa.04f")],
    )
}

/// Battle Circuit (Japan 970319): MAME `batcirj`, clone of `batcir` (program lanes and key only).
pub fn batcirj_physical_set_profile() -> Result<Cps2PhysicalSetProfile, String> {
    program_clone_profile(
        batcir_physical_set_profile()?,
        "batcirj",
        "batcirj.key",
        &[
            ("btce.03", "btcj.03"),
            ("btce.04", "btcj.04"),
            ("btce.05", "btcj.05"),
            ("btce.06", "btcj.06"),
        ],
    )
}

fn sgemf_family_profile(
    profile_id: &str,
    set_id: &str,
    key_member: &str,
    first_program_member: &str,
) -> Result<Cps2PhysicalSetProfile, String> {
    let required_regions = Cps2RequiredRegions::new(
        Cps2RequiredRegion::exact_ranges(0x40_0000, vec![Cps2RegionRange::new(0, 0x28_0000)?]),
        Cps2RequiredRegion::complete(0x140_0000),
        Cps2RequiredRegion::exact_ranges(
            0x48_000,
            vec![
                Cps2RegionRange::new(0, 0x8_000)?,
                Cps2RegionRange::new(0x10_000, 0x38_000)?,
            ],
        ),
        Cps2RequiredRegion::complete(0x80_0000),
    );
    Cps2PhysicalSetProfile::new(
        profile_id,
        set_id,
        key_member,
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2InputLayout::TwoPlayerThreeButtons,
        required_regions,
        vec![
            physical_member(
                first_program_member,
                0x8_0000,
                Cps2Region::MainCpu,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pcf.04",
                0x8_0000,
                Cps2Region::MainCpu,
                0x8_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pcf.05",
                0x8_0000,
                Cps2Region::MainCpu,
                0x10_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pcf.06",
                0x8_0000,
                Cps2Region::MainCpu,
                0x18_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pcf.07",
                0x8_0000,
                Cps2Region::MainCpu,
                0x20_0000,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pcf.13m",
                0x40_0000,
                Cps2Region::Graphics,
                0,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pcf.15m",
                0x40_0000,
                Cps2Region::Graphics,
                2,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pcf.17m",
                0x40_0000,
                Cps2Region::Graphics,
                4,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pcf.19m",
                0x40_0000,
                Cps2Region::Graphics,
                6,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pcf.14m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0000,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pcf.16m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0002,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pcf.18m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0004,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            physical_member(
                "pcf.20m",
                0x10_0000,
                Cps2Region::Graphics,
                0x100_0006,
                Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ),
            Cps2PhysicalRomMember::new(
                "pcf.01",
                0x20_000,
                vec![
                    Cps2PhysicalRomLoad::new(
                        0,
                        0x8_000,
                        Cps2Region::AudioCpu,
                        0,
                        Cps2LoadTransform::Direct,
                    ),
                    Cps2PhysicalRomLoad::new(
                        0x8_000,
                        0x18_000,
                        Cps2Region::AudioCpu,
                        0x10_000,
                        Cps2LoadTransform::Direct,
                    ),
                ],
            ),
            physical_member(
                "pcf.02",
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            ),
            physical_member(
                "pcf.11m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0,
                Cps2LoadTransform::WordSwap16,
            ),
            physical_member(
                "pcf.12m",
                0x40_0000,
                Cps2Region::QSoundSamples,
                0x40_0000,
                Cps2LoadTransform::WordSwap16,
            ),
        ],
    )
}

fn physical_member(
    member_path: &str,
    bytes: u64,
    region: Cps2Region,
    destination_offset: u64,
    transform: Cps2LoadTransform,
) -> Cps2PhysicalRomMember {
    Cps2PhysicalRomMember::new(
        member_path,
        bytes,
        vec![Cps2PhysicalRomLoad::new(
            0,
            bytes,
            region,
            destination_offset,
            transform,
        )],
    )
}

fn validate_key_member_path(value: &str, selected_set_id: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 1_024
        || !value.is_ascii()
        || value.chars().any(char::is_control)
    {
        return Err("CPS-2 physical key member path is invalid".to_owned());
    }
    let normalized = value.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.contains(':')
        || normalized
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err("CPS-2 physical key member path is unsafe".to_owned());
    }
    let expected = format!("{selected_set_id}.key");
    let Some(basename) = normalized.rsplit('/').next() else {
        return Err("CPS-2 physical key member path has no basename".to_owned());
    };
    if !basename.eq_ignore_ascii_case(&expected) {
        return Err(format!(
            "CPS-2 physical key member must have basename {expected}"
        ));
    }
    Ok(())
}

fn normalize_member_path(value: &str) -> String {
    value.replace('\\', "/").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Cps2ExecutionProbeInput, Cps2ExecutionProbePlayerInput};
    use crate::media::Cps2ContentManifest;
    use crate::regions::Cps2RegionCoverage;
    use std::io::Write;
    use zip::write::SimpleFileOptions as FileOptions;

    #[test]
    fn materialized_manifest_hashes_only_declared_members() {
        let archive = archive(&[
            ("fixture.key", &[0x5a; 20]),
            ("program.03", &[0x10, 0x11, 0x12, 0x13]),
            ("graphics.13m", &[0x20, 0x21, 0x22, 0x23]),
            ("audio.01", &[0x30, 0x31, 0x32, 0x33]),
            ("samples.11m", &[0x40, 0x41, 0x42, 0x43]),
            ("unrelated.bin", &[0x50, 0x51]),
        ]);
        let content = Cps2ContentManifest::new(
            "fixture",
            archive.len() as u64,
            Sha256::digest(&archive).into(),
        )
        .unwrap();
        let media = Cps2Media::parse_candidate_from_reader(Cursor::new(archive), &content).unwrap();
        let profile = fixture_profile();

        let manifest = profile.materialize_region_manifest(&media).unwrap();

        assert_eq!(manifest.members.len(), 4);
        assert!(
            manifest
                .members
                .iter()
                .all(|member| member.member_path != "unrelated.bin")
        );
        let expected_digest: [u8; 32] = Sha256::digest([0x10, 0x11, 0x12, 0x13]).into();
        assert_eq!(manifest.members[0].sha256, expected_digest);
    }

    #[test]
    fn qndream_profile_preserves_physical_layout_and_quiz_input_masks() {
        let profile = qndream_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "qndream");
        assert_eq!(profile.key_member_path(), "qndream.key");
        assert_eq!(
            profile.program_protection(),
            Cps2ProgramProtection::EncryptedOpcodes
        );
        assert_eq!(profile.input_layout(), Cps2InputLayout::QuizFourButtons);
        assert_eq!(profile.input_capabilities().players(), 2);
        assert_eq!(profile.input_capabilities().action_buttons_per_player(), 4);
        assert_eq!(
            profile.required_regions().graphics().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0x80_0000, 0x80_0000).unwrap(),
            ])
        );
        assert_eq!(
            profile.required_regions().audio_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0, 0x8_000).unwrap(),
                Cps2RegionRange::new(0x10_000, 0x18_000).unwrap(),
            ])
        );

        let program_offsets: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            program_offsets,
            vec![
                ("tqzj.03a", 0, Cps2LoadTransform::WordSwap16),
                ("tqzj.04", 0x8_0000, Cps2LoadTransform::WordSwap16),
                ("tqzj.05", 0x10_0000, Cps2LoadTransform::WordSwap16),
                ("tqzj.06", 0x18_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let graphics_offsets: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            graphics_offsets,
            vec![
                (
                    "tqz.14m",
                    0x80_0000,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "tqz.16m",
                    0x80_0002,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "tqz.18m",
                    0x80_0004,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "tqz.20m",
                    0x80_0006,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
            ]
        );

        let audio = profile
            .members()
            .iter()
            .find(|member| member.member_path() == "tqz.01")
            .unwrap();
        assert_eq!(
            audio.loads(),
            [
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    0x18_000,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    Cps2LoadTransform::Direct,
                ),
            ]
        );

        let sample_offsets: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::QSoundSamples)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            sample_offsets,
            vec![
                ("tqz.11m", 0, Cps2LoadTransform::WordSwap16),
                ("tqz.12m", 0x20_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let ports = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                button_4: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                button_2: true,
                button_3: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        }
        .to_input_ports_with_layout(profile.input_layout());
        assert_eq!(ports.input0 & 0x0609, 0);
        assert_eq!(ports.input1, 0xffff);
        assert_eq!(ports.input2 & 0x3300, 0);
    }

    #[test]
    fn mvsc_profile_preserves_full_board_layout_and_six_button_input_masks() {
        let profile = mvsc_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "mvsc");
        assert_eq!(profile.key_member_path(), "mvsc.key");
        assert_eq!(
            profile.program_protection(),
            Cps2ProgramProtection::EncryptedOpcodes
        );
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.input_capabilities().players(), 2);
        assert_eq!(profile.input_capabilities().action_buttons_per_player(), 6);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x200_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x80_0000
        );
        assert_eq!(
            profile.required_regions().audio_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0, 0x8_000).unwrap(),
                Cps2RegionRange::new(0x10_000, 0x38_000).unwrap(),
            ])
        );

        let main_cpu: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            main_cpu,
            vec![
                ("mvce.03a", 0, Cps2LoadTransform::WordSwap16),
                ("mvce.04a", 0x8_0000, Cps2LoadTransform::WordSwap16),
                ("mvc.05a", 0x10_0000, Cps2LoadTransform::WordSwap16),
                ("mvc.06a", 0x18_0000, Cps2LoadTransform::WordSwap16),
                ("mvc.07", 0x20_0000, Cps2LoadTransform::WordSwap16),
                ("mvc.08", 0x28_0000, Cps2LoadTransform::WordSwap16),
                ("mvc.09", 0x30_0000, Cps2LoadTransform::WordSwap16),
                ("mvc.10", 0x38_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let graphics: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            graphics,
            vec![
                (
                    "mvc.13m",
                    0,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "mvc.15m",
                    2,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "mvc.17m",
                    4,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "mvc.19m",
                    6,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "mvc.14m",
                    0x100_0000,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "mvc.16m",
                    0x100_0002,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "mvc.18m",
                    0x100_0004,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "mvc.20m",
                    0x100_0006,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
            ]
        );

        let audio = profile
            .members()
            .iter()
            .find(|member| member.member_path() == "mvc.01")
            .unwrap();
        assert_eq!(
            audio.loads(),
            [
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    0x18_000,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    Cps2LoadTransform::Direct,
                ),
            ]
        );
        let second_audio = profile
            .members()
            .iter()
            .find(|member| member.member_path() == "mvc.02")
            .unwrap();
        assert_eq!(
            second_audio.loads(),
            [Cps2PhysicalRomLoad::new(
                0,
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            )]
        );

        let ports = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_4: true,
                button_5: true,
                button_6: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                up: true,
                button_4: true,
                button_5: true,
                button_6: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        }
        .to_input_ports_with_layout(profile.input_layout());
        assert_eq!(ports.input0 & 0x0801, 0);
        assert_eq!(ports.input1 & 0x0033, 0);
        assert_eq!(ports.input2 & 0x7300, 0);
    }

    #[test]
    fn ssf2_profile_preserves_its_merged_archive_layout_and_direct_samples() {
        let profile = ssf2_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "ssf2");
        assert_eq!(profile.key_member_path(), "ssf2.key");
        assert_eq!(
            profile.program_protection(),
            Cps2ProgramProtection::EncryptedOpcodes
        );
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0xc0_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );
        assert_eq!(
            profile.required_regions().audio_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0, 0x8_000).unwrap(),
                Cps2RegionRange::new(0x10_000, 0x18_000).unwrap(),
            ])
        );
        assert_eq!(
            profile.required_regions().main_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![Cps2RegionRange::new(0, 0x28_0000).unwrap(),])
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            program,
            vec![
                ("ssfe-03b", 0, Cps2LoadTransform::WordSwap16),
                ("ssfe.04", 0x8_0000, Cps2LoadTransform::WordSwap16),
                ("ssfe.05", 0x10_0000, Cps2LoadTransform::WordSwap16),
                ("ssfe-06b", 0x18_0000, Cps2LoadTransform::WordSwap16),
                ("ssfe.07", 0x20_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let graphics: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].length(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            graphics,
            vec![
                (
                    "ssf.13m",
                    0x20_0000,
                    0,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "ssf.15m",
                    0x20_0000,
                    2,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "ssf.17m",
                    0x20_0000,
                    4,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "ssf.19m",
                    0x20_0000,
                    6,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "ssf.14m",
                    0x10_0000,
                    0x80_0000,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "ssf.16m",
                    0x10_0000,
                    0x80_0002,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "ssf.18m",
                    0x10_0000,
                    0x80_0004,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "ssf.20m",
                    0x10_0000,
                    0x80_0006,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
            ]
        );

        let audio = profile
            .members()
            .iter()
            .find(|member| member.member_path() == "ssf-01a")
            .unwrap();
        assert_eq!(
            audio.loads(),
            [
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    0x18_000,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    Cps2LoadTransform::Direct,
                ),
            ]
        );

        let samples: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::QSoundSamples)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            samples,
            vec![
                ("ssf.q01", 0, Cps2LoadTransform::Direct),
                ("ssf.q02", 0x8_0000, Cps2LoadTransform::Direct),
                ("ssf.q03", 0x10_0000, Cps2LoadTransform::Direct),
                ("ssf.q04", 0x18_0000, Cps2LoadTransform::Direct),
                ("ssf.q05", 0x20_0000, Cps2LoadTransform::Direct),
                ("ssf.q06", 0x28_0000, Cps2LoadTransform::Direct),
                ("ssf.q07", 0x30_0000, Cps2LoadTransform::Direct),
                ("ssf.q08", 0x38_0000, Cps2LoadTransform::Direct),
            ]
        );
    }

    #[test]
    fn nineteen_forty_four_profile_preserves_two_button_wiring_and_mixed_graphics_banks() {
        let profile = nineteen_forty_four_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "1944");
        assert_eq!(profile.key_member_path(), "1944.key");
        assert_eq!(
            profile.program_protection(),
            Cps2ProgramProtection::EncryptedOpcodes
        );
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerTwoButtons);
        assert_eq!(profile.input_capabilities().players(), 2);
        assert_eq!(profile.input_capabilities().action_buttons_per_player(), 2);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x20_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x140_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x80_0000
        );
        assert_eq!(
            profile.required_regions().main_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![Cps2RegionRange::new(0, 0x18_0000).unwrap()])
        );
        assert_eq!(
            profile.required_regions().graphics().coverage(),
            &Cps2RegionCoverage::Complete
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            program,
            vec![
                ("nffe.03", 0, Cps2LoadTransform::WordSwap16),
                ("nffe.04", 0x8_0000, Cps2LoadTransform::WordSwap16),
                ("nffe.05", 0x10_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let graphics: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].length(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            graphics,
            vec![
                (
                    "nff.13m",
                    0x40_0000,
                    0,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "nff.15m",
                    0x40_0000,
                    2,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "nff.17m",
                    0x40_0000,
                    4,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "nff.19m",
                    0x40_0000,
                    6,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "nff.14m",
                    0x10_0000,
                    0x100_0000,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "nff.16m",
                    0x10_0000,
                    0x100_0002,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "nff.18m",
                    0x10_0000,
                    0x100_0004,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "nff.20m",
                    0x10_0000,
                    0x100_0006,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
            ]
        );

        let audio = profile
            .members()
            .iter()
            .find(|member| member.member_path() == "nff.01")
            .unwrap();
        assert_eq!(
            audio.loads(),
            [
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    0x18_000,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    Cps2LoadTransform::Direct,
                ),
            ]
        );

        let ports = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                button_2: true,
                button_3: true,
                button_4: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_1: true,
                button_2: true,
                button_3: true,
                button_6: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        }
        .to_input_ports_with_layout(profile.input_layout());
        assert_eq!(ports.input0 & 0x3231, 0);
        assert_ne!(ports.input0 & ((1 << 6) | (1 << 14)), 0);
        assert_eq!(ports.input1, 0xffff);
        assert_eq!(ports.input2 & 0x3300, 0);
    }

    #[test]
    fn nineteen_xx_profile_preserves_sparse_graphics_and_two_button_wiring() {
        let profile = nineteen_xx_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "19xx");
        assert_eq!(profile.key_member_path(), "19xx.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerTwoButtons);
        assert_eq!(profile.input_capabilities().players(), 2);
        assert_eq!(profile.input_capabilities().action_buttons_per_player(), 2);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x100_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );
        assert_eq!(
            profile.required_regions().main_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![Cps2RegionRange::new(0, 0x28_0000).unwrap()])
        );
        assert_eq!(
            profile.required_regions().graphics().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0, 0x20_0000).unwrap(),
                Cps2RegionRange::new(0x80_0000, 0x80_0000).unwrap(),
            ])
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            program,
            vec![
                ("19xe.03b", 0, Cps2LoadTransform::WordSwap16),
                ("19xe.04b", 0x8_0000, Cps2LoadTransform::WordSwap16),
                ("19xe.05b", 0x10_0000, Cps2LoadTransform::WordSwap16),
                ("19xe.06b", 0x18_0000, Cps2LoadTransform::WordSwap16),
                ("19x.07", 0x20_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let graphics: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].length(),
                    member.loads()[0].destination_offset(),
                )
            })
            .collect();
        assert_eq!(
            graphics,
            vec![
                ("19x.13m", 0x8_0000, 0),
                ("19x.15m", 0x8_0000, 2),
                ("19x.17m", 0x8_0000, 4),
                ("19x.19m", 0x8_0000, 6),
                ("19x.14m", 0x20_0000, 0x80_0000),
                ("19x.16m", 0x20_0000, 0x80_0002),
                ("19x.18m", 0x20_0000, 0x80_0004),
                ("19x.20m", 0x20_0000, 0x80_0006),
            ]
        );
        assert_eq!(
            profile
                .members()
                .iter()
                .find(|member| member.member_path() == "19x.01")
                .unwrap()
                .loads(),
            [
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    0x18_000,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    Cps2LoadTransform::Direct,
                ),
            ]
        );
    }

    #[test]
    fn spf2t_profile_preserves_zero_filled_graphics_prefix_and_banked_audio() {
        let profile = spf2t_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "spf2t");
        assert_eq!(profile.key_member_path(), "spf2t.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerTwoButtons);
        assert_eq!(profile.input_capabilities().players(), 2);
        assert_eq!(profile.input_capabilities().action_buttons_per_player(), 2);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0xc0_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x5_0000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );
        assert_eq!(
            profile.required_regions().main_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![Cps2RegionRange::new(0, 0x10_0000).unwrap()])
        );
        assert_eq!(
            profile.required_regions().graphics().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0x80_0000, 0x40_0000).unwrap(),
            ])
        );
        assert_eq!(
            profile.required_regions().audio_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0, 0x8_000).unwrap(),
                Cps2RegionRange::new(0x10_000, 0x38_000).unwrap(),
            ])
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            program,
            vec![
                ("pzfe.03", 0, Cps2LoadTransform::WordSwap16),
                ("pzf.04", 0x8_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let graphics: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            graphics,
            vec![
                (
                    "pzf.14m",
                    0x80_0000,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "pzf.16m",
                    0x80_0002,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "pzf.18m",
                    0x80_0004,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
                (
                    "pzf.20m",
                    0x80_0006,
                    Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
                ),
            ]
        );
        assert_eq!(
            profile
                .members()
                .iter()
                .find(|member| member.member_path() == "pzf.01")
                .unwrap()
                .loads(),
            [
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    0x18_000,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    Cps2LoadTransform::Direct,
                ),
            ]
        );
        assert_eq!(
            profile
                .members()
                .iter()
                .find(|member| member.member_path() == "pzf.02")
                .unwrap()
                .loads(),
            [Cps2PhysicalRomLoad::new(
                0,
                0x20_000,
                Cps2Region::AudioCpu,
                0x28_000,
                Cps2LoadTransform::Direct,
            )]
        );
    }

    #[test]
    fn ddtod_profile_preserves_mixed_graphics_banks_and_six_button_wiring() {
        let profile = ddtod_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "ddtod");
        assert_eq!(profile.key_member_path(), "ddtod.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::FourPlayerFourButtons
        );
        assert_eq!(profile.input_capabilities().players(), 4);
        assert_eq!(profile.input_capabilities().action_buttons_per_player(), 4);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0xc0_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );
        assert_eq!(
            profile.required_regions().main_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![Cps2RegionRange::new(0, 0x28_0000).unwrap()])
        );
        assert_eq!(
            profile.required_regions().graphics().coverage(),
            &Cps2RegionCoverage::Complete
        );
        assert_eq!(
            profile.required_regions().audio_cpu().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0, 0x8_000).unwrap(),
                Cps2RegionRange::new(0x10_000, 0x18_000).unwrap(),
            ])
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].destination_offset(),
                    member.loads()[0].transform(),
                )
            })
            .collect();
        assert_eq!(
            program,
            vec![
                ("dade.03c", 0, Cps2LoadTransform::WordSwap16),
                ("dade.04c", 0x8_0000, Cps2LoadTransform::WordSwap16),
                ("dade.05c", 0x10_0000, Cps2LoadTransform::WordSwap16),
                ("dad.06a", 0x18_0000, Cps2LoadTransform::WordSwap16),
                ("dad.07a", 0x20_0000, Cps2LoadTransform::WordSwap16),
            ]
        );

        let graphics: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| {
                (
                    member.member_path(),
                    member.loads()[0].length(),
                    member.loads()[0].destination_offset(),
                )
            })
            .collect();
        assert_eq!(
            graphics,
            vec![
                ("dad.13m", 0x20_0000, 0),
                ("dad.15m", 0x20_0000, 2),
                ("dad.17m", 0x20_0000, 4),
                ("dad.19m", 0x20_0000, 6),
                ("dad.14m", 0x10_0000, 0x80_0000),
                ("dad.16m", 0x10_0000, 0x80_0002),
                ("dad.18m", 0x10_0000, 0x80_0004),
                ("dad.20m", 0x10_0000, 0x80_0006),
            ]
        );
        assert_eq!(
            profile
                .members()
                .iter()
                .find(|member| member.member_path() == "dad.01")
                .unwrap()
                .loads(),
            [
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    0x18_000,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    Cps2LoadTransform::Direct,
                ),
            ]
        );
    }

    #[test]
    fn sfa_profile_preserves_sparse_graphics_prefix_and_six_button_wiring() {
        let profile = sfa_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "sfa");
        assert_eq!(profile.key_member_path(), "sfa.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x20_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x100_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );
        assert_eq!(
            profile.required_regions().graphics().coverage(),
            &Cps2RegionCoverage::ExactRanges(vec![
                Cps2RegionRange::new(0x80_0000, 0x80_0000).unwrap()
            ])
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| (member.member_path(), member.loads()[0].destination_offset()))
            .collect();
        assert_eq!(
            program,
            vec![
                ("sfze.03d", 0),
                ("sfze.04b", 0x8_0000),
                ("sfz.05a", 0x10_0000),
                ("sfz.06", 0x18_0000),
            ]
        );
        let graphics: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::Graphics)
            .map(|member| (member.member_path(), member.loads()[0].destination_offset()))
            .collect();
        assert_eq!(
            graphics,
            vec![
                ("sfz.14m", 0x80_0000),
                ("sfz.16m", 0x80_0002),
                ("sfz.18m", 0x80_0004),
                ("sfz.20m", 0x80_0006),
            ]
        );
    }

    #[test]
    fn hsf2_profile_preserves_single_graphics_bank_and_single_qsound_sample() {
        let profile = hsf2_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "hsf2");
        assert_eq!(profile.key_member_path(), "hsf2.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x200_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x80_0000
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| member.member_path())
            .collect();
        assert_eq!(
            program,
            vec![
                "hs2u.03", "hs2u.04", "hs2.05", "hs2.06", "hs2.07", "hs2.08", "hs2.09", "hs2.10",
            ]
        );
        assert_eq!(
            profile
                .members()
                .iter()
                .filter(|member| member.loads()[0].region() == Cps2Region::QSoundSamples)
                .map(|member| member.member_path())
                .collect::<Vec<_>>(),
            vec!["hs2.11m"]
        );
    }

    #[test]
    fn msh_profile_preserves_dual_graphics_banks_and_six_button_wiring() {
        let profile = msh_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "msh");
        assert_eq!(profile.key_member_path(), "msh.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x200_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| member.member_path())
            .collect();
        assert_eq!(
            program,
            vec![
                "mshe.03e", "mshe.04e", "msh.05a", "msh.06b", "msh.07a", "msh.08a", "msh.09a",
                "msh.10b",
            ]
        );
    }

    #[test]
    fn xmcota_profile_preserves_xmn_prefix_mapping_and_six_button_wiring() {
        let profile = xmcota_physical_set_profile().unwrap();

        assert_eq!(profile.selected_set_id(), "xmcota");
        assert_eq!(profile.key_member_path(), "xmcota.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x200_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );

        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| member.member_path())
            .collect();
        assert_eq!(
            program,
            vec![
                "xmne.03f", "xmne.04f", "xmne.05b", "xmn.06a", "xmn.07a", "xmn.08a", "xmn.09a",
                "xmne.10b",
            ]
        );
        assert!(
            profile
                .members()
                .iter()
                .any(|member| member.member_path() == "xmn.01a")
        );
        assert!(
            profile
                .members()
                .iter()
                .any(|member| member.member_path() == "xmn.02a")
        );
    }

    #[test]
    fn vsav_profile_preserves_dual_graphics_banks_and_six_button_wiring() {
        let profile = vsav_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "vsav");
        assert_eq!(profile.key_member_path(), "vsav.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x200_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x80_0000
        );
        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| member.member_path())
            .collect();
        assert_eq!(
            program,
            vec![
                "vm3e.03d", "vm3e.04d", "vm3.05a", "vm3.06a", "vm3.07b", "vm3.08a", "vm3.09b",
                "vm3.10b",
            ]
        );
    }

    #[test]
    fn armwar_profile_preserves_mixed_graphics_banks_and_three_button_wiring() {
        let profile = armwar_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "armwar");
        assert_eq!(profile.key_member_path(), "armwar.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::ThreePlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x40_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x140_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x40_0000
        );
        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| member.member_path())
            .collect();
        assert_eq!(
            program,
            vec![
                "pwge.03c", "pwge.04c", "pwge.05b", "pwg.06", "pwg.07", "pwg.08", "pwg.09a",
                "pwg.10",
            ]
        );
    }

    #[test]
    fn gigawing_profile_preserves_usa_prefix_single_bank_and_two_button_wiring() {
        let profile = gigawing_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "gigawing");
        assert_eq!(profile.key_member_path(), "gigawing.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerTwoButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x20_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x100_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x80_0000
        );
        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| member.member_path())
            .collect();
        assert_eq!(program, vec!["ggwu.03", "ggwu.04", "ggw.05"]);
    }

    #[test]
    fn dimahoo_profile_preserves_single_graphics_bank_and_three_button_wiring() {
        let profile = dimahoo_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "dimahoo");
        assert_eq!(profile.key_member_path(), "dimahoo.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x20_0000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x100_0000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48_000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x80_0000
        );
        let program: Vec<_> = profile
            .members()
            .iter()
            .filter(|member| member.loads()[0].region() == Cps2Region::MainCpu)
            .map(|member| member.member_path())
            .collect();
        assert_eq!(program, vec!["gmde.03", "gmd.04", "gmd.05", "gmd.06"]);
    }

    #[test]
    fn avsp_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = avsp_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "avsp");
        assert_eq!(profile.key_member_path(), "avsp.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::ThreePlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x200000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn batcir_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = batcir_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "batcir");
        assert_eq!(profile.key_member_path(), "batcir.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::FourPlayerTwoButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x400000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn choko_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = choko_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "choko");
        assert_eq!(profile.key_member_path(), "choko.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::OnePlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x100000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn csclub_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = csclub_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "csclub");
        assert_eq!(profile.key_member_path(), "csclub.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x400000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
        // Each single-board socket row (73, 63, 83, 93) is one 16-bit lane of the
        // 64-bit graphics word; the trailing digit selects the 2 MiB bank. This matches
        // the byte layout of the csc.14m..20m mask ROMs interleaved at 0x800000.
        let destination = |path: &str| {
            let member = profile
                .members()
                .iter()
                .find(|member| member.member_path() == path)
                .unwrap();
            member.loads()[0].destination_offset()
        };
        for (bank, base) in [
            (3, 0x80_0000),
            (4, 0xa0_0000),
            (5, 0xc0_0000),
            (6, 0xe0_0000),
        ] {
            for (lane, socket) in [7, 6, 8, 9].into_iter().enumerate() {
                assert_eq!(
                    destination(&format!("csc.{socket}{bank}")),
                    base + lane as u64 * 2
                );
            }
        }
    }

    #[test]
    fn ecofghtr_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = ecofghtr_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "ecofghtr");
        assert_eq!(profile.key_member_path(), "ecofghtr.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtonsWithSpinners
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x200000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0xc00000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn jyangoku_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = jyangoku_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "jyangoku");
        assert_eq!(profile.key_member_path(), "jyangoku.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::OnePlayerTwoButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x100000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn mmancp2u_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = mmancp2u_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "mmancp2u");
        assert_eq!(profile.key_member_path(), "mmancp2u.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x200000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn megaman2_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = megaman2_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "megaman2");
        assert_eq!(profile.key_member_path(), "megaman2.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x200000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn mmatrix_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = mmatrix_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "mmatrix");
        assert_eq!(profile.key_member_path(), "mmatrix.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerOneButton);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x200000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x2000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x800000
        );
    }

    #[test]
    fn mpang_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = mpang_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "mpang");
        assert_eq!(profile.key_member_path(), "mpang.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerOneButton);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x100000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn progeara_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = progeara_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "progeara");
        assert_eq!(profile.key_member_path(), "progeara.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x100000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x800000
        );
    }

    #[test]
    fn pzloop2_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = pzloop2_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "pzloop2");
        assert_eq!(profile.key_member_path(), "pzloop2.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerOneButtonWithPaddles
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x200000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1000000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x28000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn ringdest_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = ringdest_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "ringdest");
        assert_eq!(profile.key_member_path(), "ringdest.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x400000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1200000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn sfz2al_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = sfz2al_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "sfz2al");
        assert_eq!(profile.key_member_path(), "sfz2al.key");
        assert_eq!(profile.input_layout(), Cps2InputLayout::TwoPlayerSixButtons);
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x400000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1400000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x400000
        );
    }

    #[test]
    fn sgemf_profile_preserves_declared_layout_and_cabinet_wiring() {
        let profile = sgemf_physical_set_profile().unwrap();
        assert_eq!(profile.selected_set_id(), "sgemf");
        assert_eq!(profile.key_member_path(), "sgemf.key");
        assert_eq!(
            profile.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
        assert_eq!(profile.required_regions().main_cpu().bytes(), 0x400000);
        assert_eq!(profile.required_regions().graphics().bytes(), 0x1400000);
        assert_eq!(profile.required_regions().audio_cpu().bytes(), 0x48000);
        assert_eq!(
            profile.required_regions().qsound_samples().bytes(),
            0x800000
        );
    }

    #[test]
    fn pfghtj_clone_swaps_only_the_mame_japan_program_lane_and_key() {
        let parent = sgemf_physical_set_profile().unwrap();
        let clone = pfghtj_physical_set_profile().unwrap();
        assert_eq!(clone.profile_id(), "pfghtj.cps2");
        assert_eq!(clone.selected_set_id(), "pfghtj");
        assert_eq!(clone.key_member_path(), "pfghtj.key");
        assert_eq!(clone.input_layout(), parent.input_layout());
        assert_eq!(clone.required_regions(), parent.required_regions());
        assert_eq!(clone.members().len(), parent.members().len());
        for (index, (left, right)) in parent.members().iter().zip(clone.members()).enumerate() {
            if index == 0 {
                assert_eq!(left.member_path(), "pcfu.03");
                assert_eq!(right.member_path(), "pcfj.03");
            } else {
                assert_eq!(left.member_path(), right.member_path());
            }
            assert_eq!(left.loads(), right.loads());
        }
    }
    type ProfileFn = fn() -> Result<Cps2PhysicalSetProfile, String>;
    type ProgramOnlyClone = (
        ProfileFn,
        ProfileFn,
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
    );

    /// MAME cps2.cpp clones whose ROM_START differs from the parent only in maincpu lanes and key
    /// (same machine, input ports, init and ROM_LOAD layout).
    const PROGRAM_ONLY_CLONES: &[ProgramOnlyClone] = &[
        (
            sgemfa_physical_set_profile,
            sgemf_physical_set_profile,
            "sgemfa",
            "sgemfa.key",
            &[("pcfu.03", "pcfa.03")],
        ),
        (
            avspu_physical_set_profile,
            avsp_physical_set_profile,
            "avspu",
            "avspu.key",
            &[("avpe.03d", "avpu.03d"), ("avpe.04d", "avpu.04d")],
        ),
        (
            ddtodj_physical_set_profile,
            ddtod_physical_set_profile,
            "ddtodj",
            "ddtodj.key",
            &[
                ("dade.03c", "dadj.03c"),
                ("dade.04c", "dadj.04c"),
                ("dade.05c", "dadj.05c"),
            ],
        ),
        (
            mvscu_physical_set_profile,
            mvsc_physical_set_profile,
            "mvscu",
            "mvscu.key",
            &[("mvce.03a", "mvcu.03d"), ("mvce.04a", "mvcu.04d")],
        ),
        (
            sfa3u_physical_set_profile,
            sfa3_physical_set_profile,
            "sfa3u",
            "sfa3u.key",
            &[("sz3e.03c", "sz3u.03c"), ("sz3e.04c", "sz3u.04c")],
        ),
        (
            hsf2a_physical_set_profile,
            hsf2_physical_set_profile,
            "hsf2a",
            "hsf2a.key",
            &[("hs2u.03", "hs2a.03"), ("hs2u.04", "hs2a.04")],
        ),
        (
            mmatrixj_physical_set_profile,
            mmatrix_physical_set_profile,
            "mmatrixj",
            "mmatrixj.key",
            &[
                ("mmxu.03", "mmxj.03"),
                ("mmxu.04", "mmxj.04"),
                ("mmxu.05", "mmxj.05"),
            ],
        ),
        (
            nineteen_forty_four_j_physical_set_profile,
            nineteen_forty_four_physical_set_profile,
            "1944j",
            "1944j.key",
            &[("nffe.03", "nffj.03"), ("nffe.05", "nffj.05")],
        ),
        (
            dimahoou_physical_set_profile,
            dimahoo_physical_set_profile,
            "dimahoou",
            "dimahoou.key",
            &[("gmde.03", "gmdu.03")],
        ),
        (
            mshvsfu_physical_set_profile,
            mshvsf_physical_set_profile,
            "mshvsfu",
            "mshvsfu.key",
            &[
                ("mvse.03f", "mvsu.03g"),
                ("mvse.04f", "mvsu.04g"),
                ("mvs.05a", "mvs.05d"),
            ],
        ),
        (
            ecofghtru_physical_set_profile,
            ecofghtr_physical_set_profile,
            "ecofghtru",
            "ecofghtru.key",
            &[
                ("uece.03", "uecu.03a"),
                ("uece.04", "uecu.04a"),
                ("uece.05", "uecu.05a"),
                ("uece.06", "uecu.06a"),
            ],
        ),
        (
            ddtodu_physical_set_profile,
            ddtod_physical_set_profile,
            "ddtodu",
            "ddtodu.key",
            &[
                ("dade.03c", "dadu.03b"),
                ("dade.04c", "dadu.04b"),
                ("dade.05c", "dadu.05b"),
                ("dad.06a", "dad.06"),
                ("dad.07a", "dad.07"),
            ],
        ),
        (
            ssf2tu_physical_set_profile,
            ssf2t_physical_set_profile,
            "ssf2tu",
            "ssf2tu.key",
            &[
                ("sfxe.03c", "sfxu.03e"),
                ("sfxe.04a", "sfxu.04a"),
                ("sfxe.05", "sfxu.05"),
                ("sfxe.06a", "sfxu.06b"),
                ("sfxe.07", "sfxu.07a"),
                ("sfxe.08", "sfxu.08"),
            ],
        ),
        (
            avspj_physical_set_profile,
            avsp_physical_set_profile,
            "avspj",
            "avspj.key",
            &[("avpe.03d", "avpj.03d"), ("avpe.04d", "avpj.04d")],
        ),
        (
            dstlku_physical_set_profile,
            dstlk_physical_set_profile,
            "dstlku",
            "dstlku.key",
            &[
                ("vame.03a", "vamu.03b"),
                ("vame.04a", "vamu.04b"),
                ("vame.05a", "vamu.05b"),
                ("vame.06a", "vamu.06b"),
                ("vame.07a", "vamu.07b"),
                ("vame.08a", "vamu.08b"),
                ("vame.09a", "vamu.09b"),
                ("vame.10a", "vamu.10b"),
            ],
        ),
        (
            ringdesta_physical_set_profile,
            ringdest_physical_set_profile,
            "ringdesta",
            "ringdesta.key",
            &[
                ("smbe.03b", "smba.03a"),
                ("smbe.04b", "smba.04a"),
                ("smbe.05b", "smba.05a"),
                ("smbe.06b", "smba.06a"),
            ],
        ),
        (
            armwaru_physical_set_profile,
            armwar_physical_set_profile,
            "armwaru",
            "armwaru.key",
            &[
                ("pwge.03c", "pwgu.03b"),
                ("pwge.04c", "pwgu.04b"),
                ("pwge.05b", "pwgu.05b"),
            ],
        ),
        (
            xmvsfa_physical_set_profile,
            xmvsf_physical_set_profile,
            "xmvsfa",
            "xmvsfa.key",
            &[("xvse.03f", "xvsa.03k"), ("xvse.04f", "xvsa.04k")],
        ),
        (
            batcira_physical_set_profile,
            batcir_physical_set_profile,
            "batcira",
            "batcira.key",
            &[
                ("btce.03", "btca.03"),
                ("btce.04", "btca.04"),
                ("btce.05", "btca.05"),
                ("btce.06", "btca.06"),
            ],
        ),
        (
            vsavu_physical_set_profile,
            vsav_physical_set_profile,
            "vsavu",
            "vsavu.key",
            &[("vm3e.03d", "vm3u.03d"), ("vm3e.04d", "vm3u.04d")],
        ),
        (
            vsava_physical_set_profile,
            vsav_physical_set_profile,
            "vsava",
            "vsava.key",
            &[("vm3e.03d", "vm3a.03d"), ("vm3e.04d", "vm3a.04d")],
        ),
        (
            gigawingh_physical_set_profile,
            gigawing_physical_set_profile,
            "gigawingh",
            "gigawingh.key",
            &[("ggwu.03", "ggwh.03a"), ("ggwu.04", "ggwh.04a")],
        ),
        (
            nineteen_forty_four_u_physical_set_profile,
            nineteen_forty_four_physical_set_profile,
            "1944u",
            "1944u.key",
            &[("nffe.03", "nffu.03"), ("nffe.05", "nffu.05")],
        ),
        (
            xmcotau_physical_set_profile,
            xmcota_physical_set_profile,
            "xmcotau",
            "xmcotau.key",
            &[
                ("xmne.03f", "xmnu.03e"),
                ("xmne.04f", "xmnu.04e"),
                ("xmne.05b", "xmn.05a"),
                ("xmne.10b", "xmn.10a"),
            ],
        ),
        (
            dstlka_physical_set_profile,
            dstlk_physical_set_profile,
            "dstlka",
            "dstlka.key",
            &[
                ("vame.03a", "vama.03a"),
                ("vame.04a", "vama.04a"),
                ("vame.05a", "vama.05a"),
                ("vame.06a", "vama.06a"),
                ("vame.07a", "vama.07a"),
                ("vame.08a", "vama.08a"),
                ("vame.09a", "vama.09a"),
                ("vame.10a", "vama.10a"),
            ],
        ),
        (
            ssf2ta_physical_set_profile,
            ssf2t_physical_set_profile,
            "ssf2ta",
            "ssf2ta.key",
            &[
                ("sfxe.03c", "sfxa.03c"),
                ("sfxe.04a", "sfxa.04a"),
                ("sfxe.05", "sfxa.05"),
                ("sfxe.06a", "sfxa.06a"),
                ("sfxe.07", "sfxa.07"),
                ("sfxe.08", "sfxa.08"),
            ],
        ),
        (
            ringdesth_physical_set_profile,
            ringdest_physical_set_profile,
            "ringdesth",
            "ringdesth.key",
            &[
                ("smbe.03b", "smbh.03b"),
                ("smbe.04b", "smbh.04b"),
                ("smbe.05b", "smbh.05b"),
            ],
        ),
        (
            mshvsfa_physical_set_profile,
            mshvsf_physical_set_profile,
            "mshvsfa",
            "mshvsfa.key",
            &[("mvse.03f", "mvsa.03f"), ("mvse.04f", "mvsa.04f")],
        ),
        (
            batcirj_physical_set_profile,
            batcir_physical_set_profile,
            "batcirj",
            "batcirj.key",
            &[
                ("btce.03", "btcj.03"),
                ("btce.04", "btcj.04"),
                ("btce.05", "btcj.05"),
                ("btce.06", "btcj.06"),
            ],
        ),
    ];

    #[test]
    fn program_only_clones_rename_exactly_the_mame_program_lanes_and_key() {
        for (clone_fn, parent_fn, set_id, key, renames) in PROGRAM_ONLY_CLONES {
            let parent = parent_fn().unwrap();
            let clone = clone_fn().unwrap();
            assert_eq!(clone.selected_set_id(), *set_id);
            assert_eq!(clone.profile_id(), format!("{set_id}.cps2"));
            assert_eq!(clone.key_member_path(), *key);
            assert_eq!(
                clone.program_protection(),
                parent.program_protection(),
                "{set_id}"
            );
            assert_eq!(clone.input_layout(), parent.input_layout(), "{set_id}");
            assert_eq!(
                clone.required_regions(),
                parent.required_regions(),
                "{set_id}"
            );
            assert_eq!(clone.members().len(), parent.members().len(), "{set_id}");
            let mut renamed = Vec::new();
            for (left, right) in parent.members().iter().zip(clone.members()) {
                assert_eq!(left.bytes(), right.bytes(), "{set_id}");
                assert_eq!(left.loads(), right.loads(), "{set_id}");
                if left.member_path() != right.member_path() {
                    renamed.push((left.member_path(), right.member_path()));
                }
            }
            assert_eq!(renamed, renames.to_vec(), "{set_id}");
        }
    }

    fn fixture_profile() -> Cps2PhysicalSetProfile {
        Cps2PhysicalSetProfile::new(
            "fixture.cps2",
            "fixture",
            "fixture.key",
            Cps2ProgramProtection::EncryptedOpcodes,
            Cps2InputLayout::TwoPlayerSixButtons,
            Cps2RequiredRegions::complete(crate::regions::Cps2RegionSizes {
                main_cpu: 4,
                graphics: 4,
                audio_cpu: 4,
                qsound_samples: 4,
            }),
            vec![
                physical_member(
                    "program.03",
                    4,
                    Cps2Region::MainCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                physical_member(
                    "graphics.13m",
                    4,
                    Cps2Region::Graphics,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                physical_member(
                    "audio.01",
                    4,
                    Cps2Region::AudioCpu,
                    0,
                    Cps2LoadTransform::Direct,
                ),
                physical_member(
                    "samples.11m",
                    4,
                    Cps2Region::QSoundSamples,
                    0,
                    Cps2LoadTransform::Direct,
                ),
            ],
        )
        .unwrap()
    }

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer.start_file(*name, FileOptions::default()).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }
}
