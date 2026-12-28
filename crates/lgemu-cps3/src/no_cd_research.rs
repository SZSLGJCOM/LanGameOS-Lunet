//! Shared strict-media preparation for fixed CPS-3 no-CD research profiles.
//!
//! A definition names one exact MAME-compatible set and every installed ROM member by path and
//! digest.  This module only turns that declaration into verified media and split data/opcode
//! views; it does not scan a collection, install a CD, or create a product launch path.

use std::{fmt, path::Path};

use arcade_set_media::{
    ARCADE_SET_MANIFEST_SCHEMA, ArcadeSetBinding, ArcadeSetManifest, ArcadeSetResolveLimits,
    RomMemberSource, RomRequirement, SetArchiveRole, SetArchiveSpec,
    resolve_set_for_binding_with_control,
};

use crate::cps3_compatibility_security::cps3_security_family_for_set_id;
use crate::{
    CPS3_RESEARCH_BOARD_ID, Cps3ArchiveMember, Cps3GraphicsSimmPairMapping, Cps3InstalledMedia,
    Cps3InstalledMediaError, Cps3InstalledMediaManifest, Cps3ProgramViews, Cps3ProgramViewsError,
    Cps3SecurityDevice, Cps3SecurityError, Cps3SecurityProfile, Cps3SecurityRange,
    Cps3SecuritySimmRange, Cps3SecurityTransform, Cps3SimmLaneMember, Cps3SimmLocation,
};

const CPS3_NO_CD_BOOT_FLASH_BYTE_LEN: usize = 0x0008_0000;
const CPS3_NO_CD_SIMM_LANE_BYTE_LEN: usize = 0x0020_0000;
const CPS3_NO_CD_PROGRAM_SIMM_BYTE_LEN: usize = CPS3_NO_CD_SIMM_LANE_BYTE_LEN * 4;
const CPS3_NO_CD_GRAPHICS_PAIR_BYTE_LEN: u32 = 0x0040_0000;

/// Immutable declaration for one strict no-CD board image.
#[derive(Debug)]
pub(crate) struct Cps3NoCdProfileDefinition {
    pub(crate) manifest_id: &'static str,
    pub(crate) manifest_revision: u32,
    pub(crate) selected_set_id: &'static str,
    pub(crate) archive_id: &'static str,
    pub(crate) archive_file_name: &'static str,
    pub(crate) boot_flash_member_path: &'static str,
    pub(crate) boot_flash_sha1: &'static str,
    pub(crate) simm_members: &'static [Cps3NoCdSimmMember],
}

/// One exact installed SIMM lane in a no-CD definition.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cps3NoCdSimmMember {
    pub(crate) slot: u8,
    pub(crate) lane: u8,
    pub(crate) member_path: &'static str,
    pub(crate) sha1: &'static str,
}

impl Cps3NoCdSimmMember {
    pub(crate) const fn new(
        slot: u8,
        lane: u8,
        member_path: &'static str,
        sha1: &'static str,
    ) -> Self {
        Self {
            slot,
            lane,
            member_path,
            sha1,
        }
    }
}

/// A verified CPS-3 no-CD media contract.
#[derive(Debug, Clone)]
pub struct Cps3NoCdResearchBoardManifest {
    definition: &'static Cps3NoCdProfileDefinition,
    arcade_set_manifest: ArcadeSetManifest,
    installed_media_manifest: Cps3InstalledMediaManifest,
    graphics_simm_pairs: Vec<Cps3GraphicsSimmPairMapping>,
}

impl Cps3NoCdResearchBoardManifest {
    /// Strict no-CD admission from an already-open immutable ZIP snapshot.
    pub fn resolve_from_zip_reader<R: std::io::Read + std::io::Seek>(
        &self,
        reader: R,
        archive_bytes: u64,
    ) -> Result<Cps3NoCdResearchBoundMedia, Cps3NoCdResearchError> {
        let binding = ArcadeSetBinding::new(self.board_id(), self.selected_set_id())
            .map_err(Cps3NoCdResearchError::InvalidDefinition)?;
        let resolved = arcade_set_media::resolve_single_archive_for_binding(
            reader,
            archive_bytes,
            &binding,
            &self.arcade_set_manifest,
            |_, _| false,
        )
        .map_err(Cps3NoCdResearchError::MediaResolution)?;
        let content_identity_sha256 = resolved.content_identity_sha256;
        let installed_media =
            Cps3InstalledMedia::from_resolved_set(resolved, &self.installed_media_manifest)
                .map_err(Cps3NoCdResearchError::InstalledMedia)?;
        Ok(Cps3NoCdResearchBoundMedia {
            definition: self.definition,
            content_identity_sha256,
            installed_media,
            graphics_simm_pairs: self.graphics_simm_pairs.clone(),
        })
    }
    pub const fn manifest_id(&self) -> &'static str {
        self.definition.manifest_id
    }

    pub const fn manifest_revision(&self) -> u32 {
        self.definition.manifest_revision
    }

    pub const fn board_id(&self) -> &'static str {
        CPS3_RESEARCH_BOARD_ID
    }

    pub const fn selected_set_id(&self) -> &'static str {
        self.definition.selected_set_id
    }

    pub fn arcade_set_manifest(&self) -> &ArcadeSetManifest {
        &self.arcade_set_manifest
    }

    pub fn installed_media_manifest(&self) -> &Cps3InstalledMediaManifest {
        &self.installed_media_manifest
    }

    /// Resolves only this fixed profile from the caller-owned media root.
    pub fn resolve_from_media_root<F>(
        &self,
        media_root: &Path,
        limits: ArcadeSetResolveLimits,
        mut should_cancel: F,
    ) -> Result<Cps3NoCdResearchBoundMedia, Cps3NoCdResearchError>
    where
        F: FnMut(&str, u64, u64) -> bool,
    {
        let binding = ArcadeSetBinding::new(self.board_id(), self.selected_set_id())
            .map_err(Cps3NoCdResearchError::InvalidDefinition)?;
        let resolved = resolve_set_for_binding_with_control(
            media_root,
            &binding,
            &self.arcade_set_manifest,
            limits,
            |member_id, progress| should_cancel(member_id, progress.completed, progress.total),
        )
        .map_err(Cps3NoCdResearchError::MediaResolution)?;

        if !resolved.disks.is_empty() {
            return Err(Cps3NoCdResearchError::UnexpectedDiskMedia {
                profile_id: self.manifest_id(),
                disk_count: resolved.disks.len(),
            });
        }

        let content_identity_sha256 = resolved.content_identity_sha256;
        let installed_media =
            Cps3InstalledMedia::from_resolved_set(resolved, &self.installed_media_manifest)
                .map_err(Cps3NoCdResearchError::InstalledMedia)?;

        Ok(Cps3NoCdResearchBoundMedia {
            definition: self.definition,
            content_identity_sha256,
            installed_media,
            graphics_simm_pairs: self.graphics_simm_pairs.clone(),
        })
    }
}

/// Verified no-CD program media with no raw-byte export.
pub struct Cps3NoCdResearchBoundMedia {
    definition: &'static Cps3NoCdProfileDefinition,
    content_identity_sha256: [u8; 32],
    installed_media: Cps3InstalledMedia,
    graphics_simm_pairs: Vec<Cps3GraphicsSimmPairMapping>,
}

impl fmt::Debug for Cps3NoCdResearchBoundMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3NoCdResearchBoundMedia")
            .field("manifest_id", &self.manifest_id())
            .field("manifest_revision", &self.manifest_revision())
            .field("selected_set_id", &self.selected_set_id())
            .field("content_identity_sha256", &"retained")
            .field("simm_lane_count", &self.simm_lane_count())
            .finish()
    }
}

impl Cps3NoCdResearchBoundMedia {
    pub const fn manifest_id(&self) -> &'static str {
        self.definition.manifest_id
    }

    pub const fn manifest_revision(&self) -> u32 {
        self.definition.manifest_revision
    }

    pub const fn board_id(&self) -> &'static str {
        CPS3_RESEARCH_BOARD_ID
    }

    pub const fn selected_set_id(&self) -> &'static str {
        self.definition.selected_set_id
    }

    pub const fn content_identity_sha256(&self) -> &[u8; 32] {
        &self.content_identity_sha256
    }

    pub fn simm_lane_count(&self) -> usize {
        self.installed_media.simm_lanes().len()
    }

    /// Prepares raw-data, CPU-opcode, and graphics views for one isolated no-CD research board.
    ///
    /// Program SIMMs use a session-local copy-on-write flash overlay; boot flash stays immutable.
    /// This consumes the bound media, so each constructed board receives an independent flash
    /// command state and never mutates caller-owned archives or installed-media storage.
    pub fn prepare_program_views(self) -> Result<Cps3ProgramViews, Cps3NoCdResearchError> {
        security_profile_for_definition(self.definition)?
            .prepare_program_flash_views(self.installed_media)
            .map_err(Cps3NoCdResearchError::Security)?
            .with_graphics_simm_sources(self.graphics_simm_pairs)
            .map_err(Cps3NoCdResearchError::ProgramViews)
    }
}

/// Builds one validated no-CD profile from source-owned static metadata.
pub(crate) fn build_no_cd_research_board_manifest(
    definition: &'static Cps3NoCdProfileDefinition,
) -> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    validate_definition(definition)?;

    let arcade_set_manifest = ArcadeSetManifest {
        schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
        selected_set_id: definition.selected_set_id.to_owned(),
        board_id: CPS3_RESEARCH_BOARD_ID.to_owned(),
        archives: vec![SetArchiveSpec {
            archive_id: definition.archive_id.to_owned(),
            file_name: definition.archive_file_name.to_owned(),
            role: SetArchiveRole::Selected,
        }],
        roms: rom_requirements(definition),
        disks: Vec::new(),
    };
    arcade_set_manifest
        .validate()
        .map_err(Cps3NoCdResearchError::InvalidDefinition)?;

    Ok(Cps3NoCdResearchBoardManifest {
        definition,
        installed_media_manifest: installed_media_manifest(definition)?,
        graphics_simm_pairs: graphics_simm_pairs(definition)?,
        arcade_set_manifest,
    })
}

/// Creates the fixed CPS-3 security ranges and reviewed key binding for one definition.
pub(crate) fn security_profile_for_definition(
    definition: &'static Cps3NoCdProfileDefinition,
) -> Result<Cps3SecurityProfile, Cps3NoCdResearchError> {
    validate_definition(definition)?;
    let security_family =
        cps3_security_family_for_set_id(definition.selected_set_id).ok_or_else(|| {
            Cps3NoCdResearchError::InvalidDefinition(format!(
                "{} has no reviewed CPS-3 security-family binding",
                definition.manifest_id
            ))
        })?;
    let key = security_family.security_key();
    let boot_flash = security_range(
        Cps3SecurityDevice::BootFlash,
        CPS3_NO_CD_BOOT_FLASH_BYTE_LEN,
    )?;
    let program_simm_transform = security_family.program_simm_transform();
    let simm1 = security_simm_range(Cps3SecurityDevice::Simm1, program_simm_transform)?;
    let simm2 = definition
        .simm_members
        .iter()
        .any(|member| member.slot == 2)
        .then(|| security_simm_range(Cps3SecurityDevice::Simm2, program_simm_transform))
        .transpose()?;

    Cps3SecurityProfile::new(key, boot_flash, simm1, simm2).map_err(Cps3NoCdResearchError::Security)
}

/// A failed static-profile construction, media resolution, or program-view preparation.
#[derive(Debug)]
pub enum Cps3NoCdResearchError {
    InvalidDefinition(String),
    MediaResolution(String),
    UnexpectedDiskMedia {
        profile_id: &'static str,
        disk_count: usize,
    },
    InstalledMedia(Cps3InstalledMediaError),
    Security(Cps3SecurityError),
    ProgramViews(Cps3ProgramViewsError),
}

impl fmt::Display for Cps3NoCdResearchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDefinition(error) => {
                write!(formatter, "invalid CPS-3 no-CD definition: {error}")
            }
            Self::MediaResolution(error) => {
                write!(formatter, "resolving CPS-3 no-CD media failed: {error}")
            }
            Self::UnexpectedDiskMedia {
                profile_id,
                disk_count,
            } => write!(
                formatter,
                "CPS-3 no-CD profile {profile_id} received {disk_count} unexpected disk media item(s)"
            ),
            Self::InstalledMedia(error) => error.fmt(formatter),
            Self::Security(error) => error.fmt(formatter),
            Self::ProgramViews(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Cps3NoCdResearchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InstalledMedia(error) => Some(error),
            Self::Security(error) => Some(error),
            Self::ProgramViews(error) => Some(error),
            Self::InvalidDefinition(_)
            | Self::MediaResolution(_)
            | Self::UnexpectedDiskMedia { .. } => None,
        }
    }
}

fn validate_definition(
    definition: &Cps3NoCdProfileDefinition,
) -> Result<(), Cps3NoCdResearchError> {
    if definition.manifest_id.is_empty()
        || definition.selected_set_id.is_empty()
        || definition.archive_id.is_empty()
        || definition.archive_file_name.is_empty()
        || definition.boot_flash_member_path.is_empty()
        || definition.boot_flash_sha1.is_empty()
    {
        return Err(Cps3NoCdResearchError::InvalidDefinition(
            "profile identity and boot-flash fields must be non-empty".to_owned(),
        ));
    }
    if definition.manifest_revision == 0 {
        return Err(Cps3NoCdResearchError::InvalidDefinition(format!(
            "{} has revision zero",
            definition.manifest_id
        )));
    }

    for member in definition.simm_members {
        Cps3SimmLocation::new(member.slot, member.lane)
            .map_err(Cps3NoCdResearchError::InstalledMedia)?;
        if member.member_path.is_empty() || member.sha1.is_empty() {
            return Err(Cps3NoCdResearchError::InvalidDefinition(format!(
                "{} has an empty SIMM member path or digest",
                definition.manifest_id
            )));
        }
        if definition
            .simm_members
            .iter()
            .filter(|candidate| candidate.slot == member.slot && candidate.lane == member.lane)
            .count()
            != 1
        {
            return Err(Cps3NoCdResearchError::InvalidDefinition(format!(
                "{} duplicates SIMM {}.{}",
                definition.manifest_id, member.slot, member.lane
            )));
        }
    }
    if definition
        .simm_members
        .windows(2)
        .any(|members| (members[0].slot, members[0].lane) >= (members[1].slot, members[1].lane))
    {
        return Err(Cps3NoCdResearchError::InvalidDefinition(format!(
            "{} must list SIMM members in ascending slot/lane order",
            definition.manifest_id
        )));
    }

    validate_program_simm_slot(definition, 1, true)?;
    validate_program_simm_slot(
        definition,
        2,
        definition
            .simm_members
            .iter()
            .any(|member| member.slot == 2),
    )?;
    validate_graphics_simm_pairs(definition)
}

fn validate_program_simm_slot(
    definition: &Cps3NoCdProfileDefinition,
    slot: u8,
    required: bool,
) -> Result<(), Cps3NoCdResearchError> {
    let count = definition
        .simm_members
        .iter()
        .filter(|member| member.slot == slot)
        .count();
    if !required && count == 0 {
        return Ok(());
    }
    if count != 4
        || !(0..4).all(|lane| {
            definition
                .simm_members
                .iter()
                .any(|member| member.slot == slot && member.lane == lane)
        })
    {
        return Err(Cps3NoCdResearchError::InvalidDefinition(format!(
            "{} must declare exactly lanes 0..3 for program SIMM {slot}",
            definition.manifest_id
        )));
    }
    Ok(())
}

fn validate_graphics_simm_pairs(
    definition: &Cps3NoCdProfileDefinition,
) -> Result<(), Cps3NoCdResearchError> {
    let mut graphics_member_count = 0_usize;
    for member in definition
        .simm_members
        .iter()
        .filter(|member| member.slot >= 3)
    {
        graphics_member_count += 1;
        if !definition
            .simm_members
            .iter()
            .any(|candidate| candidate.slot == member.slot && candidate.lane == (member.lane ^ 1))
        {
            return Err(Cps3NoCdResearchError::InvalidDefinition(format!(
                "{} has an unpaired graphics SIMM {}.{}",
                definition.manifest_id, member.slot, member.lane
            )));
        }
    }
    if graphics_member_count == 0 {
        return Err(Cps3NoCdResearchError::InvalidDefinition(format!(
            "{} declares no graphics SIMM lanes",
            definition.manifest_id
        )));
    }
    Ok(())
}

fn rom_requirements(definition: &Cps3NoCdProfileDefinition) -> Vec<RomRequirement> {
    let mut roms = Vec::with_capacity(definition.simm_members.len() + 1);
    roms.push(rom_requirement(
        definition,
        "boot_flash".to_owned(),
        definition.boot_flash_member_path.to_owned(),
        CPS3_NO_CD_BOOT_FLASH_BYTE_LEN as u64,
        definition.boot_flash_sha1,
    ));
    for member in definition.simm_members {
        roms.push(rom_requirement(
            definition,
            format!("simm_{}_{}", member.slot, member.lane),
            member.member_path.to_owned(),
            CPS3_NO_CD_SIMM_LANE_BYTE_LEN as u64,
            member.sha1,
        ));
    }
    roms
}

fn rom_requirement(
    definition: &Cps3NoCdProfileDefinition,
    id: String,
    member_path: String,
    size: u64,
    expected_sha1: &str,
) -> RomRequirement {
    RomRequirement {
        id,
        size,
        expected_sha1: Some(expected_sha1.to_owned()),
        expected_sha256: None,
        sources: vec![RomMemberSource {
            archive_id: definition.archive_id.to_owned(),
            member_path,
        }],
    }
}

fn installed_media_manifest(
    definition: &Cps3NoCdProfileDefinition,
) -> Result<Cps3InstalledMediaManifest, Cps3NoCdResearchError> {
    let boot_flash = archive_member(definition, definition.boot_flash_member_path)?;
    let mut lanes = Vec::with_capacity(definition.simm_members.len());
    for member in definition.simm_members {
        let location = Cps3SimmLocation::new(member.slot, member.lane)
            .map_err(Cps3NoCdResearchError::InstalledMedia)?;
        lanes.push(Cps3SimmLaneMember::new(
            location,
            archive_member(definition, member.member_path)?,
        ));
    }
    Ok(Cps3InstalledMediaManifest::preinstalled(boot_flash, lanes))
}

fn graphics_simm_pairs(
    definition: &Cps3NoCdProfileDefinition,
) -> Result<Vec<Cps3GraphicsSimmPairMapping>, Cps3NoCdResearchError> {
    let mut pairs = Vec::new();
    let mut base_address = 0_u32;
    for member in definition
        .simm_members
        .iter()
        .filter(|member| member.slot >= 3 && member.lane % 2 == 0)
    {
        let first = Cps3SimmLocation::new(member.slot, member.lane)
            .map_err(Cps3NoCdResearchError::InstalledMedia)?;
        let second = Cps3SimmLocation::new(member.slot, member.lane + 1)
            .map_err(Cps3NoCdResearchError::InstalledMedia)?;
        pairs.push(Cps3GraphicsSimmPairMapping::new(
            base_address,
            first,
            second,
        ));
        base_address = base_address
            .checked_add(CPS3_NO_CD_GRAPHICS_PAIR_BYTE_LEN)
            .ok_or_else(|| {
                Cps3NoCdResearchError::InvalidDefinition(format!(
                    "{} graphics source addresses overflow u32",
                    definition.manifest_id
                ))
            })?;
    }
    Ok(pairs)
}

fn security_range(
    device: Cps3SecurityDevice,
    byte_len: usize,
) -> Result<Cps3SecurityRange, Cps3NoCdResearchError> {
    Cps3SecurityRange::new(
        device,
        device.base_address(),
        byte_len,
        Cps3SecurityTransform::AddressMaskXor,
    )
    .map_err(Cps3NoCdResearchError::Security)
}

fn security_simm_range(
    device: Cps3SecurityDevice,
    transform: Cps3SecurityTransform,
) -> Result<Cps3SecuritySimmRange, Cps3NoCdResearchError> {
    let slot = match device {
        Cps3SecurityDevice::Simm1 => 1,
        Cps3SecurityDevice::Simm2 => 2,
        Cps3SecurityDevice::BootFlash => {
            return Err(Cps3NoCdResearchError::InvalidDefinition(
                "boot flash cannot select SIMM lanes".to_owned(),
            ));
        }
    };
    let range = Cps3SecurityRange::new(
        device,
        device.base_address(),
        CPS3_NO_CD_PROGRAM_SIMM_BYTE_LEN,
        transform,
    )
    .map_err(Cps3NoCdResearchError::Security)?;
    let lanes = [
        Cps3SimmLocation::new(slot, 0).map_err(Cps3NoCdResearchError::InstalledMedia)?,
        Cps3SimmLocation::new(slot, 1).map_err(Cps3NoCdResearchError::InstalledMedia)?,
        Cps3SimmLocation::new(slot, 2).map_err(Cps3NoCdResearchError::InstalledMedia)?,
        Cps3SimmLocation::new(slot, 3).map_err(Cps3NoCdResearchError::InstalledMedia)?,
    ];
    Cps3SecuritySimmRange::new(range, lanes).map_err(Cps3NoCdResearchError::Security)
}

fn archive_member(
    definition: &Cps3NoCdProfileDefinition,
    member_path: &str,
) -> Result<Cps3ArchiveMember, Cps3NoCdResearchError> {
    Cps3ArchiveMember::new(definition.archive_id, member_path)
        .map_err(Cps3NoCdResearchError::InstalledMedia)
}

#[cfg(test)]
mod tests {
    use super::{
        Cps3NoCdProfileDefinition, Cps3NoCdSimmMember, build_no_cd_research_board_manifest,
    };

    const TEST_SHA1: &str = "0000000000000000000000000000000000000000";
    const TEST_MEMBERS: [Cps3NoCdSimmMember; 12] = [
        Cps3NoCdSimmMember::new(1, 0, "s1.0", TEST_SHA1),
        Cps3NoCdSimmMember::new(1, 1, "s1.1", TEST_SHA1),
        Cps3NoCdSimmMember::new(1, 2, "s1.2", TEST_SHA1),
        Cps3NoCdSimmMember::new(1, 3, "s1.3", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 0, "s3.0", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 1, "s3.1", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 2, "s3.2", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 3, "s3.3", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 4, "s3.4", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 5, "s3.5", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 6, "s3.6", TEST_SHA1),
        Cps3NoCdSimmMember::new(3, 7, "s3.7", TEST_SHA1),
    ];
    const TEST_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
        manifest_id: "sfiii3n.test",
        manifest_revision: 1,
        selected_set_id: "sfiii3n",
        archive_id: "test",
        archive_file_name: "test.zip",
        boot_flash_member_path: "boot.bin",
        boot_flash_sha1: TEST_SHA1,
        simm_members: &TEST_MEMBERS,
    };

    #[test]
    fn definition_builds_program_and_graphics_ranges_without_a_disk() {
        let manifest =
            build_no_cd_research_board_manifest(&TEST_DEFINITION).expect("definition is valid");
        assert_eq!(manifest.arcade_set_manifest().roms.len(), 13);
        assert!(manifest.arcade_set_manifest().disks.is_empty());
        assert_eq!(manifest.installed_media_manifest().simm_lanes().len(), 12);
    }
}
