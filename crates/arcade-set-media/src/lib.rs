//! Strict media resolution for MAME-compatible Arcade set layouts.
//!
//! MAME is not linked or executed. Board-specific LanGame code owns the manifest while this crate
//! implements bounded parent/clone/BIOS/device archive lookup and pinned CHD discovery.

#![forbid(unsafe_code)]

use arcade_chd_media::{
    ChdMediaInspection, ChdVerificationLimits, Sha1Digest, VerificationPhase, VerificationProgress,
    VerifiedChd, open_verified_chd_v5_with_admission_and_control,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Component, Path, PathBuf};
use zip::ZipArchive;

mod pinned_file;
mod portable_path;
mod region_assembly;
mod single_archive;
mod zip_preflight;
pub use single_archive::resolve_single_archive_for_binding;

use pinned_file::is_windows_reparse;
pub use pinned_file::open_pinned_media_file;
pub use region_assembly::{
    ArcadeRegionAssemblyLimits, ArcadeRegionAssemblyPlan, ArcadeRegionCopySegment,
    ArcadeRegionPlan, MAX_REGION_ASSEMBLY_REGION_BYTES, MAX_REGION_ASSEMBLY_REGIONS,
    MAX_REGION_ASSEMBLY_TOTAL_BYTES, MAX_REGION_COPY_SEGMENTS, ResolvedArcadeRegion,
    ResolvedArcadeRegions, assemble_regions,
};
pub use zip_preflight::{ZipArchivePreflight, preflight_zip_archive};

pub const ARCADE_SET_MANIFEST_SCHEMA: &str = "langame.arcade-set-media.v1";
pub const MAX_SET_ARCHIVES: usize = 16;
pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_ARCHIVE_ENTRIES: usize = 4_096;
pub const MAX_ARCHIVE_EXPANDED_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_ROM_MEMBER_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_SELECTED_ROM_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_ROM_REQUIREMENTS: usize = 2_048;
pub const MAX_DISK_REQUIREMENTS: usize = 16;
pub const MAX_CHD_PARENT_DEPTH: usize = 8;
pub const DEFAULT_MAX_SET_CHD_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_SET_CHD_DECODED_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_SET_CHD_METADATA_BYTES: u64 = 16 * 1024 * 1024;
pub const DEFAULT_MAX_SET_CHD_HUNKS: u32 = 2 * 1024 * 1024;
pub const DEFAULT_MAX_SET_CHD_PARENT_DEPTH: usize = 4;
pub const DEFAULT_MAX_SET_TOTAL_CHD_PHYSICAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_SET_TOTAL_CHD_DECODED_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Bounds both hunk-loop work and the decoder's retained 12-byte raw-map entry per hunk.
pub const DEFAULT_MAX_SET_TOTAL_CHD_HUNKS: u64 = 4 * 1024 * 1024;
const MAX_MEMBER_PATH_BYTES: usize = 512;
const ZIP_CANCELLATION_GRANULARITY: usize = 1024 * 1024;

/// Resource policy for hostile MAME-compatible set media.
///
/// The conservative default admits CD/DVD-scale media. Callers may explicitly raise it for a
/// reviewed board, but should always use [`resolve_set_with_control`] from a bounded worker and
/// provide cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeSetResolveLimits {
    pub chd: ChdVerificationLimits,
    pub max_total_chd_physical_bytes: u64,
    pub max_total_chd_decoded_bytes: u64,
    pub max_total_chd_hunks: u64,
}

impl Default for ArcadeSetResolveLimits {
    fn default() -> Self {
        let defaults = ChdVerificationLimits::default();
        Self {
            chd: ChdVerificationLimits {
                max_file_bytes: DEFAULT_MAX_SET_CHD_FILE_BYTES,
                max_logical_bytes: DEFAULT_MAX_SET_CHD_DECODED_BYTES,
                max_decoded_bytes: DEFAULT_MAX_SET_CHD_DECODED_BYTES,
                max_hunks: DEFAULT_MAX_SET_CHD_HUNKS,
                max_metadata_bytes: DEFAULT_MAX_SET_CHD_METADATA_BYTES,
                max_parent_depth: DEFAULT_MAX_SET_CHD_PARENT_DEPTH,
                ..defaults
            },
            max_total_chd_physical_bytes: DEFAULT_MAX_SET_TOTAL_CHD_PHYSICAL_BYTES,
            max_total_chd_decoded_bytes: DEFAULT_MAX_SET_TOTAL_CHD_DECODED_BYTES,
            max_total_chd_hunks: DEFAULT_MAX_SET_TOTAL_CHD_HUNKS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetArchiveRole {
    Selected,
    Parent,
    Bios,
    Device,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetArchiveSpec {
    /// Manifest-local archive identity used by ROM source records.
    pub archive_id: String,
    /// Physical ZIP filename. It may name a parent archive for a merged clone set.
    pub file_name: String,
    pub role: SetArchiveRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RomMemberSource {
    pub archive_id: String,
    pub member_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RomRequirement {
    /// Stable board-region role, not an untrusted archive member name.
    pub id: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
    /// Ordered storage alternatives. This expresses merged/split/non-merged lookup explicitly.
    pub sources: Vec<RomMemberSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiskRequirement {
    /// Stable board disk role, independent of the MAME-compatible storage directory.
    pub id: String,
    /// Set directory directly below the Arcade media root.
    pub owner_set_id: String,
    /// A single portable `.chd` filename.
    pub file_name: String,
    /// Combined content SHA-1 from the CHD v5 header, not a whole-file digest.
    pub combined_sha1: String,
    /// Complete parent chain ordered from the immediate parent to the root CHD.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_chain: Vec<DiskParentRequirement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiskParentRequirement {
    pub owner_set_id: String,
    pub file_name: String,
    pub combined_sha1: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArcadeSetManifest {
    pub schema: String,
    pub selected_set_id: String,
    pub board_id: String,
    pub archives: Vec<SetArchiveSpec>,
    pub roms: Vec<RomRequirement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disks: Vec<DiskRequirement>,
}

/// Caller-owned identity expected from one board-owned Arcade set manifest.
///
/// This binding is deliberately exact and case-sensitive. It does not discover
/// a board or select a set from a filename; it only prevents a manifest already
/// supplied by a caller from being reused under another board or selected-set
/// identity before the media root is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcadeSetBinding {
    board_id: String,
    selected_set_id: String,
}

impl ArcadeSetBinding {
    pub fn new(
        board_id: impl Into<String>,
        selected_set_id: impl Into<String>,
    ) -> Result<Self, String> {
        let board_id = board_id.into();
        let selected_set_id = selected_set_id.into();
        validate_identifier(&board_id, "board")?;
        validate_identifier(&selected_set_id, "selected set")?;
        Ok(Self {
            board_id,
            selected_set_id,
        })
    }

    pub fn board_id(&self) -> &str {
        &self.board_id
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }
}

impl ArcadeSetManifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != ARCADE_SET_MANIFEST_SCHEMA {
            return Err("Arcade set manifest schema is unsupported".to_string());
        }
        validate_identifier(&self.selected_set_id, "selected set")?;
        validate_identifier(&self.board_id, "board")?;
        if self.archives.len() > MAX_SET_ARCHIVES {
            return Err(format!(
                "Arcade set manifest declares more than {MAX_SET_ARCHIVES} archives"
            ));
        }
        if !self.roms.is_empty() && self.archives.is_empty() {
            return Err("Arcade ROM requirements need at least one set archive".to_string());
        }
        if self.roms.len() > MAX_ROM_REQUIREMENTS {
            return Err(format!(
                "Arcade set manifest declares more than {MAX_ROM_REQUIREMENTS} ROMs"
            ));
        }
        if self.disks.len() > MAX_DISK_REQUIREMENTS {
            return Err(format!(
                "Arcade set manifest declares more than {MAX_DISK_REQUIREMENTS} disks"
            ));
        }
        if self.roms.is_empty() && self.disks.is_empty() {
            return Err("Arcade set manifest must declare at least one ROM or CHD".to_string());
        }

        let mut archive_ids = HashSet::new();
        let mut archive_names = HashSet::new();
        let mut selected_count = 0usize;
        for archive in &self.archives {
            validate_identifier(&archive.archive_id, "archive")?;
            validate_archive_name(&archive.file_name)?;
            if !archive_ids.insert(archive.archive_id.as_str()) {
                return Err(format!(
                    "Arcade set manifest repeats archive {}",
                    archive.archive_id
                ));
            }
            if !archive_names.insert(archive.file_name.to_ascii_lowercase()) {
                return Err(format!(
                    "Arcade set manifest repeats physical archive {}",
                    archive.file_name
                ));
            }
            if archive.role == SetArchiveRole::Selected {
                selected_count += 1;
            }
        }
        let expected_selected_count = usize::from(!self.archives.is_empty());
        if selected_count != expected_selected_count {
            return Err(if expected_selected_count == 0 {
                "CHD-only Arcade sets cannot declare an absent selected archive".to_string()
            } else {
                "Arcade set manifest must declare exactly one selected archive".to_string()
            });
        }

        let mut rom_ids = HashSet::new();
        let mut selected_bytes = 0u64;
        for rom in &self.roms {
            validate_identifier(&rom.id, "ROM role")?;
            if !rom_ids.insert(rom.id.as_str()) {
                return Err(format!("Arcade set manifest repeats ROM role {}", rom.id));
            }
            if rom.size == 0 || rom.size > MAX_ROM_MEMBER_BYTES {
                return Err(format!(
                    "Arcade ROM {} size must be 1-{MAX_ROM_MEMBER_BYTES}",
                    rom.id
                ));
            }
            if rom.expected_sha1.is_none() && rom.expected_sha256.is_none() {
                return Err(format!(
                    "Arcade ROM {} must declare SHA-1, SHA-256, or both",
                    rom.id
                ));
            }
            if let Some(expected) = &rom.expected_sha1 {
                validate_hex_digest(expected, 40, "ROM SHA-1")?;
            }
            if let Some(expected) = &rom.expected_sha256 {
                validate_hex_digest(expected, 64, "ROM SHA-256")?;
            }
            selected_bytes = selected_bytes
                .checked_add(rom.size)
                .ok_or_else(|| "Arcade selected ROM size overflows".to_string())?;
            if selected_bytes > MAX_SELECTED_ROM_BYTES {
                return Err(format!(
                    "Arcade selected ROM bytes exceed {MAX_SELECTED_ROM_BYTES}"
                ));
            }
            if rom.sources.is_empty() || rom.sources.len() > MAX_SET_ARCHIVES {
                return Err(format!(
                    "Arcade ROM {} must declare 1-{MAX_SET_ARCHIVES} sources",
                    rom.id
                ));
            }
            let mut sources = HashSet::new();
            for source in &rom.sources {
                if !archive_ids.contains(source.archive_id.as_str()) {
                    return Err(format!(
                        "Arcade ROM {} references undeclared archive {}",
                        rom.id, source.archive_id
                    ));
                }
                validate_member_path(&source.member_path)?;
                let key = (
                    source.archive_id.to_ascii_lowercase(),
                    source.member_path.replace('\\', "/").to_ascii_lowercase(),
                );
                if !sources.insert(key) {
                    return Err(format!("Arcade ROM {} repeats a source", rom.id));
                }
            }
        }

        let mut disks = HashSet::new();
        let mut disk_ids = HashSet::new();
        for disk in &self.disks {
            validate_identifier(&disk.id, "disk role")?;
            if !disk_ids.insert(disk.id.as_str()) {
                return Err(format!("Arcade set manifest repeats disk role {}", disk.id));
            }
            validate_identifier(&disk.owner_set_id, "disk owner")?;
            validate_disk_name(&disk.file_name)?;
            validate_hex_digest(&disk.combined_sha1, 40, "CHD combined SHA-1")?;
            if disk.parent_chain.len() > MAX_CHD_PARENT_DEPTH {
                return Err(format!(
                    "Arcade CHD parent chain exceeds {MAX_CHD_PARENT_DEPTH} entries"
                ));
            }
            let mut parent_paths = HashSet::from([(
                disk.owner_set_id.to_ascii_lowercase(),
                disk.file_name.to_ascii_lowercase(),
            )]);
            for parent in &disk.parent_chain {
                validate_identifier(&parent.owner_set_id, "parent disk owner")?;
                validate_disk_name(&parent.file_name)?;
                validate_hex_digest(&parent.combined_sha1, 40, "parent CHD combined SHA-1")?;
                if !parent_paths.insert((
                    parent.owner_set_id.to_ascii_lowercase(),
                    parent.file_name.to_ascii_lowercase(),
                )) {
                    return Err("Arcade CHD parent chain repeats a path".to_string());
                }
            }
            if !disks.insert((
                disk.owner_set_id.to_ascii_lowercase(),
                disk.file_name.to_ascii_lowercase(),
            )) {
                return Err("Arcade set manifest repeats a CHD path".to_string());
            }
        }
        Ok(())
    }

    /// Requires this manifest to match an explicit caller-owned board and
    /// selected-set identity before any archive or CHD path is inspected.
    pub fn require_binding(&self, binding: &ArcadeSetBinding) -> Result<(), String> {
        self.validate()?;
        if self.board_id != binding.board_id {
            return Err(format!(
                "Arcade manifest board identity '{}' does not match expected '{}'",
                self.board_id, binding.board_id
            ));
        }
        if self.selected_set_id != binding.selected_set_id {
            return Err(format!(
                "Arcade manifest selected-set identity '{}' does not match expected '{}'",
                self.selected_set_id, binding.selected_set_id
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRom {
    pub id: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub crc32: u32,
    pub source_archive_id: String,
    pub source_member_path: String,
}

pub struct ResolvedDisk {
    pub id: String,
    pub owner_set_id: String,
    pub file_name: String,
    pub combined_sha1: String,
    pub parent_chain: Vec<DiskParentRequirement>,
    pub path: PathBuf,
    media: VerifiedChd,
}

impl std::fmt::Debug for ResolvedDisk {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolvedDisk")
            .field("id", &self.id)
            .field("owner_set_id", &self.owner_set_id)
            .field("file_name", &self.file_name)
            .field("combined_sha1", &self.combined_sha1)
            .field("parent_chain", &self.parent_chain)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ResolvedDisk {
    pub fn media(&self) -> &VerifiedChd {
        &self.media
    }

    pub fn media_mut(&mut self) -> &mut VerifiedChd {
        &mut self.media
    }

    pub fn into_media(self) -> VerifiedChd {
        self.media
    }
}

#[derive(Debug)]
pub struct ResolvedArcadeSet {
    pub selected_set_id: String,
    pub board_id: String,
    pub roms: Vec<ResolvedRom>,
    pub disks: Vec<ResolvedDisk>,
    /// Storage-independent identity of the verified board inputs.
    pub content_identity_sha256: [u8; 32],
}

pub fn resolve_set(
    media_root: &Path,
    manifest: &ArcadeSetManifest,
) -> Result<ResolvedArcadeSet, String> {
    if !manifest.disks.is_empty() {
        return Err(
            "Arcade CHD resolution requires resolve_set_with_control and an owned cancellation source"
                .to_string(),
        );
    }
    resolve_set_with_control(
        media_root,
        manifest,
        ArcadeSetResolveLimits::default(),
        |_, _| false,
    )
}

/// Resolves one set only after its manifest matches the caller-owned board and
/// selected-set binding.
///
/// The binding check happens before the media root is opened. This is a
/// fail-closed helper for board-owned manifest callers; it does not identify
/// ROM collections, register a board, or authorize runtime construction.
pub fn resolve_set_for_binding(
    media_root: &Path,
    binding: &ArcadeSetBinding,
    manifest: &ArcadeSetManifest,
) -> Result<ResolvedArcadeSet, String> {
    manifest.require_binding(binding)?;
    let resolved = resolve_set(media_root, manifest)?;
    require_resolved_set_binding(&resolved, binding)?;
    Ok(resolved)
}

/// Resolves a set under an explicit CHD resource policy and cancellation callback.
///
/// The callback runs during ZIP setup, ZIP extraction and hashing, physical hashing, and hunk
/// verification. ZIP work reuses the PhysicalFile phase: archive setup reports physical archive
/// byte bounds, and each selected ROM reports bounded extraction plus digest work. Pre-open and
/// final publication checks report zero physical work because no physical extent is in progress.
/// Returning `true` rejects the set without publishing a partially verified result.
pub fn resolve_set_with_control<F>(
    media_root: &Path,
    manifest: &ArcadeSetManifest,
    limits: ArcadeSetResolveLimits,
    mut should_cancel: F,
) -> Result<ResolvedArcadeSet, String>
where
    F: FnMut(&str, VerificationProgress) -> bool,
{
    manifest.validate()?;
    if limits.max_total_chd_physical_bytes == 0
        || limits.max_total_chd_decoded_bytes == 0
        || limits.max_total_chd_hunks == 0
    {
        return Err(
            "Arcade set CHD total physical/decoded byte and hunk budgets must be non-zero"
                .to_string(),
        );
    }
    require_real_directory(media_root, "Arcade media root")?;

    let mut archives = HashMap::with_capacity(manifest.archives.len());
    for spec in &manifest.archives {
        let path = media_root.join(&spec.file_name);
        let archive = OpenSetArchive::open(&path, &spec.archive_id, &mut should_cancel)?;
        archives.insert(spec.archive_id.as_str(), archive);
    }

    let mut resolved_roms = Vec::with_capacity(manifest.roms.len());
    for requirement in &manifest.roms {
        let mut failures = Vec::new();
        let mut resolved = None;
        for source in &requirement.sources {
            let archive = archives
                .get_mut(source.archive_id.as_str())
                .ok_or_else(|| "Validated archive dependency disappeared".to_string())?;
            match archive.read_member(
                &source.member_path,
                requirement.size,
                requirement.expected_sha1.as_deref(),
                requirement.expected_sha256.as_deref(),
                &requirement.id,
                &mut should_cancel,
            ) {
                Ok(Some(member)) => {
                    resolved = Some(ResolvedRom {
                        id: requirement.id.clone(),
                        bytes: member.bytes,
                        sha256: member.sha256,
                        crc32: member.crc32,
                        source_archive_id: source.archive_id.clone(),
                        source_member_path: source.member_path.clone(),
                    });
                    break;
                }
                Ok(None) => failures.push(format!(
                    "{}/{} is missing",
                    source.archive_id, source.member_path
                )),
                Err(ArchiveMemberReadError::Cancelled) => {
                    return Err(resolution_cancelled(&requirement.id));
                }
                Err(ArchiveMemberReadError::Failed(error)) => failures.push(error),
            }
        }
        resolved_roms.push(resolved.ok_or_else(|| {
            format!(
                "Arcade ROM {} could not be resolved: {}",
                requirement.id,
                failures.join("; ")
            )
        })?);
    }

    let mut resolved_disks = Vec::with_capacity(manifest.disks.len());
    let mut admitted_chd_physical_bytes = 0_u64;
    let mut admitted_chd_decoded_bytes = 0_u64;
    let mut admitted_chd_hunks = 0_u64;
    for requirement in &manifest.disks {
        if cancellation_requested(
            &mut should_cancel,
            &requirement.id,
            physical_file_progress(0, 0),
        ) {
            return Err(resolution_cancelled(&requirement.id));
        }
        let owner_root = media_root.join(&requirement.owner_set_id);
        require_real_directory(&owner_root, "Arcade CHD owner directory")?;
        let path = owner_root.join(&requirement.file_name);
        let parent_paths = requirement
            .parent_chain
            .iter()
            .map(|parent| {
                let owner_root = media_root.join(&parent.owner_set_id);
                require_real_directory(&owner_root, "Arcade parent CHD owner directory")?;
                Ok(owner_root.join(&parent.file_name))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let media = open_verified_chd_v5_with_admission_and_control(
            &path,
            &parent_paths,
            limits.chd,
            None,
            |inspection| {
                admit_chd_chain(
                    inspection,
                    requirement,
                    &mut admitted_chd_physical_bytes,
                    &mut admitted_chd_decoded_bytes,
                    &mut admitted_chd_hunks,
                    limits,
                )
            },
            |progress| should_cancel(&requirement.id, progress),
        )
        .map_err(|error| format!("Verifying Arcade CHD {} failed: {error}", path.display()))?;
        let actual_combined = media.report().header.combined_sha1.to_string();
        if actual_combined != requirement.combined_sha1 {
            return Err(format!(
                "Arcade CHD {} combined SHA-1 is {actual_combined}; expected {}",
                path.display(),
                requirement.combined_sha1
            ));
        }
        resolved_disks.push(ResolvedDisk {
            id: requirement.id.clone(),
            owner_set_id: requirement.owner_set_id.clone(),
            file_name: requirement.file_name.clone(),
            combined_sha1: requirement.combined_sha1.clone(),
            parent_chain: requirement.parent_chain.clone(),
            path,
            media,
        });
    }

    let content_identity_sha256 = resolved_content_identity(manifest, &resolved_roms);
    if cancellation_requested(
        &mut should_cancel,
        &manifest.selected_set_id,
        physical_file_progress(0, 0),
    ) {
        return Err(resolution_cancelled(&manifest.selected_set_id));
    }
    Ok(ResolvedArcadeSet {
        selected_set_id: manifest.selected_set_id.clone(),
        board_id: manifest.board_id.clone(),
        roms: resolved_roms,
        disks: resolved_disks,
        content_identity_sha256,
    })
}

/// Resolves one set under CHD resource controls only after its manifest matches
/// the caller-owned board and selected-set binding.
pub fn resolve_set_for_binding_with_control<F>(
    media_root: &Path,
    binding: &ArcadeSetBinding,
    manifest: &ArcadeSetManifest,
    limits: ArcadeSetResolveLimits,
    should_cancel: F,
) -> Result<ResolvedArcadeSet, String>
where
    F: FnMut(&str, VerificationProgress) -> bool,
{
    manifest.require_binding(binding)?;
    let resolved = resolve_set_with_control(media_root, manifest, limits, should_cancel)?;
    require_resolved_set_binding(&resolved, binding)?;
    Ok(resolved)
}

fn require_resolved_set_binding(
    resolved: &ResolvedArcadeSet,
    binding: &ArcadeSetBinding,
) -> Result<(), String> {
    if resolved.board_id != binding.board_id {
        return Err(format!(
            "resolved Arcade set board identity '{}' does not match expected '{}'",
            resolved.board_id, binding.board_id
        ));
    }
    if resolved.selected_set_id != binding.selected_set_id {
        return Err(format!(
            "resolved Arcade set selected-set identity '{}' does not match expected '{}'",
            resolved.selected_set_id, binding.selected_set_id
        ));
    }
    Ok(())
}

fn resolved_content_identity(
    manifest: &ArcadeSetManifest,
    resolved_roms: &[ResolvedRom],
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"langame.arcade-set-content.v1\0");
    hash_identity_component(&mut digest, manifest.selected_set_id.as_bytes());
    hash_identity_component(&mut digest, manifest.board_id.as_bytes());

    let mut roms = resolved_roms.iter().collect::<Vec<_>>();
    roms.sort_by(|left, right| left.id.cmp(&right.id));
    for rom in roms {
        digest.update(b"rom\0");
        hash_identity_component(&mut digest, rom.id.as_bytes());
        digest.update((rom.bytes.len() as u64).to_le_bytes());
        hash_identity_component(&mut digest, rom.sha256.as_bytes());
    }

    let mut disks = manifest.disks.iter().collect::<Vec<_>>();
    disks.sort_by(|left, right| left.id.cmp(&right.id));
    for disk in disks {
        digest.update(b"chd\0");
        hash_identity_component(&mut digest, disk.id.as_bytes());
        hash_identity_component(&mut digest, disk.combined_sha1.as_bytes());
    }
    digest.finalize().into()
}

fn hash_identity_component(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_le_bytes());
    digest.update(value);
}

fn admit_chd_chain(
    inspection: &[ChdMediaInspection],
    requirement: &DiskRequirement,
    admitted_physical_bytes: &mut u64,
    admitted_decoded_bytes: &mut u64,
    admitted_hunks: &mut u64,
    limits: ArcadeSetResolveLimits,
) -> Result<(), String> {
    if inspection.len() != requirement.parent_chain.len() + 1 {
        return Err("Pinned Arcade CHD chain disagrees with the manifest".to_string());
    }
    let expected_child = requirement
        .combined_sha1
        .parse::<Sha1Digest>()
        .map_err(|error| format!("Parsing Arcade CHD combined SHA-1 failed: {error}"))?;
    let child = &inspection[0];
    if child.header.combined_sha1 != expected_child {
        return Err(format!(
            "Arcade CHD {} combined SHA-1 is {}; expected {expected_child}",
            child.canonical_path.display(),
            child.header.combined_sha1
        ));
    }
    let mut work = ChdChainWork {
        physical_bytes: child.header.physical_bytes,
        decoded_bytes: child.header.decoded_bytes(),
        hunks: u64::from(child.header.hunk_count),
    };

    let mut required_parent = child.header.parent_sha1;
    for (parent, inspected) in requirement.parent_chain.iter().zip(&inspection[1..]) {
        let expected_parent = parent
            .combined_sha1
            .parse::<Sha1Digest>()
            .map_err(|error| format!("Parsing parent CHD combined SHA-1 failed: {error}"))?;
        if required_parent != Some(expected_parent) {
            return Err(format!(
                "Arcade CHD chain expects parent {:?}, but manifest supplies {expected_parent}",
                required_parent
            ));
        }
        if inspected.header.combined_sha1 != expected_parent {
            return Err(format!(
                "Parent Arcade CHD {} combined SHA-1 is {}; expected {expected_parent}",
                inspected.canonical_path.display(),
                inspected.header.combined_sha1
            ));
        }
        work.physical_bytes = work
            .physical_bytes
            .checked_add(inspected.header.physical_bytes)
            .ok_or_else(|| "Arcade CHD parent-chain physical-byte budget overflowed".to_string())?;
        work.decoded_bytes = work
            .decoded_bytes
            .checked_add(inspected.header.decoded_bytes())
            .ok_or_else(|| "Arcade CHD parent-chain decoded-byte budget overflowed".to_string())?;
        work.hunks = work
            .hunks
            .checked_add(u64::from(inspected.header.hunk_count))
            .ok_or_else(|| "Arcade CHD parent-chain hunk budget overflowed".to_string())?;
        required_parent = inspected.header.parent_sha1;
    }
    if let Some(missing_parent) = required_parent {
        return Err(format!(
            "Arcade CHD parent chain is incomplete; next combined SHA-1 is {missing_parent}"
        ));
    }

    let physical_bytes = admitted_physical_bytes
        .checked_add(work.physical_bytes)
        .ok_or_else(|| "Arcade set CHD physical-byte budget overflowed".to_string())?;
    if physical_bytes > limits.max_total_chd_physical_bytes {
        return Err(format!(
            "Arcade set CHD verification requires {physical_bytes} physical bytes; total limit is {}",
            limits.max_total_chd_physical_bytes
        ));
    }
    let decoded_bytes = admitted_decoded_bytes
        .checked_add(work.decoded_bytes)
        .ok_or_else(|| "Arcade set CHD decoded-byte budget overflowed".to_string())?;
    if decoded_bytes > limits.max_total_chd_decoded_bytes {
        return Err(format!(
            "Arcade set CHD verification requires {decoded_bytes} decoded bytes; total limit is {}",
            limits.max_total_chd_decoded_bytes
        ));
    }
    let hunks = admitted_hunks
        .checked_add(work.hunks)
        .ok_or_else(|| "Arcade set CHD hunk budget overflowed".to_string())?;
    if hunks > limits.max_total_chd_hunks {
        return Err(format!(
            "Arcade set CHD verification requires {hunks} hunks; total limit is {}",
            limits.max_total_chd_hunks
        ));
    }
    *admitted_physical_bytes = physical_bytes;
    *admitted_decoded_bytes = decoded_bytes;
    *admitted_hunks = hunks;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChdChainWork {
    physical_bytes: u64,
    decoded_bytes: u64,
    hunks: u64,
}

struct OpenSetArchive<R: Read + Seek = File> {
    archive: ZipArchive<R>,
    entries: HashMap<String, usize>,
}

struct ResolvedMember {
    bytes: Vec<u8>,
    sha256: String,
    crc32: u32,
}

enum ArchiveMemberReadError {
    Cancelled,
    Failed(String),
}

impl OpenSetArchive<File> {
    fn open<F>(path: &Path, archive_id: &str, should_cancel: &mut F) -> Result<Self, String>
    where
        F: FnMut(&str, VerificationProgress) -> bool,
    {
        if cancellation_requested(should_cancel, archive_id, physical_file_progress(0, 0)) {
            return Err(resolution_cancelled(archive_id));
        }
        let file = open_pinned_media_file(path, "Arcade set archive")?;
        let bytes = file
            .metadata()
            .map_err(|error| {
                format!(
                    "Inspecting Arcade archive {} failed: {error}",
                    path.display()
                )
            })?
            .len();
        Self::from_reader(file, bytes, path, archive_id, should_cancel)
    }
}

impl<R: Read + Seek> OpenSetArchive<R> {
    fn from_reader<F>(
        mut file: R,
        bytes: u64,
        path: &Path,
        archive_id: &str,
        should_cancel: &mut F,
    ) -> Result<Self, String>
    where
        F: FnMut(&str, VerificationProgress) -> bool,
    {
        if cancellation_requested(should_cancel, archive_id, physical_file_progress(0, bytes)) {
            return Err(resolution_cancelled(archive_id));
        }
        if bytes > MAX_ARCHIVE_BYTES {
            return Err(format!(
                "Arcade archive {} is {bytes} bytes; limit is {MAX_ARCHIVE_BYTES}",
                path.display()
            ));
        }
        let preflight =
            preflight_zip_archive(&mut file, bytes, MAX_ARCHIVE_ENTRIES).map_err(|error| {
                format!(
                    "Arcade set archive {} failed bounded ZIP preflight: {error}",
                    path.display()
                )
            })?;
        let mut archive = ZipArchive::new(file).map_err(|error| {
            format!("Arcade set archive {} is invalid: {error}", path.display())
        })?;
        if archive.len() != preflight.entries() {
            return Err(format!(
                "Arcade archive {} parser reported {} entries after preflight admitted {}",
                path.display(),
                archive.len(),
                preflight.entries()
            ));
        }
        let mut entries = HashMap::with_capacity(archive.len());
        let mut expanded = 0u64;
        for index in 0..archive.len() {
            if cancellation_requested(should_cancel, archive_id, physical_file_progress(0, bytes)) {
                return Err(resolution_cancelled(archive_id));
            }
            let entry = archive.by_index(index).map_err(|error| {
                format!(
                    "Inspecting Arcade archive {} entry {index} failed: {error}",
                    path.display()
                )
            })?;
            let name = entry.name().to_string();
            let validated_name = if entry.is_dir() {
                name.trim_end_matches(['/', '\\'])
            } else {
                &name
            };
            validate_member_path(validated_name)?;
            if entry.is_dir() {
                continue;
            }
            if entry.size() > MAX_ROM_MEMBER_BYTES {
                return Err(format!(
                    "Arcade archive member {name} is {} bytes; limit is {MAX_ROM_MEMBER_BYTES}",
                    entry.size()
                ));
            }
            expanded = expanded
                .checked_add(entry.size())
                .ok_or_else(|| "Arcade archive expanded size overflows".to_string())?;
            if expanded > MAX_ARCHIVE_EXPANDED_BYTES {
                return Err(format!(
                    "Arcade archive {} declares more than {MAX_ARCHIVE_EXPANDED_BYTES} expanded bytes",
                    path.display()
                ));
            }
            let normalized = normalize_member_path(&name);
            if entries.insert(normalized, index).is_some() {
                return Err(format!(
                    "Arcade archive {} contains a duplicate case-insensitive path {name}",
                    path.display()
                ));
            }
        }
        if cancellation_requested(
            should_cancel,
            archive_id,
            physical_file_progress(bytes, bytes),
        ) {
            return Err(resolution_cancelled(archive_id));
        }
        Ok(Self { archive, entries })
    }

    fn read_member<F>(
        &mut self,
        member_path: &str,
        expected_size: u64,
        expected_sha1: Option<&str>,
        expected_sha256: Option<&str>,
        requirement_id: &str,
        should_cancel: &mut F,
    ) -> Result<Option<ResolvedMember>, ArchiveMemberReadError>
    where
        F: FnMut(&str, VerificationProgress) -> bool,
    {
        let Some(index) = self
            .entries
            .get(&normalize_member_path(member_path))
            .copied()
        else {
            return Ok(None);
        };
        let total_work = expected_size.checked_mul(2).ok_or_else(|| {
            ArchiveMemberReadError::Failed(format!(
                "Arcade ROM {member_path} byte-work counter overflowed"
            ))
        })?;
        if cancellation_requested(
            should_cancel,
            requirement_id,
            physical_file_progress(0, total_work),
        ) {
            return Err(ArchiveMemberReadError::Cancelled);
        }
        let entry = self.archive.by_index(index).map_err(|error| {
            ArchiveMemberReadError::Failed(format!(
                "Reading Arcade ROM {member_path} failed: {error}"
            ))
        })?;
        let crc32 = entry.crc32();
        if entry.size() != expected_size {
            return Err(ArchiveMemberReadError::Failed(format!(
                "Arcade ROM {member_path} is {} bytes; expected {expected_size}",
                entry.size()
            )));
        }
        let capacity = usize::try_from(expected_size).map_err(|_| {
            ArchiveMemberReadError::Failed(format!(
                "Arcade ROM {member_path} is too large for this platform"
            ))
        })?;
        let read_limit = expected_size.checked_add(1).ok_or_else(|| {
            ArchiveMemberReadError::Failed(format!(
                "Arcade ROM {member_path} extraction limit overflowed"
            ))
        })?;
        let mut bytes = Vec::with_capacity(capacity);
        let mut entry = entry.take(read_limit);
        let mut read_buffer = vec![0_u8; ZIP_CANCELLATION_GRANULARITY];
        let mut extracted = 0_u64;
        loop {
            if cancellation_requested(
                should_cancel,
                requirement_id,
                physical_file_progress(extracted, total_work),
            ) {
                return Err(ArchiveMemberReadError::Cancelled);
            }
            let remaining = read_limit.checked_sub(extracted).ok_or_else(|| {
                ArchiveMemberReadError::Failed(format!(
                    "Arcade ROM {member_path} extraction counter overflowed"
                ))
            })?;
            if remaining == 0 {
                break;
            }
            let read_capacity =
                usize::try_from(remaining.min(read_buffer.len() as u64)).map_err(|_| {
                    ArchiveMemberReadError::Failed(format!(
                        "Arcade ROM {member_path} read buffer exceeds this platform"
                    ))
                })?;
            let read = entry
                .read(&mut read_buffer[..read_capacity])
                .map_err(|error| {
                    ArchiveMemberReadError::Failed(format!(
                        "Reading Arcade ROM {member_path} failed: {error}"
                    ))
                })?;
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&read_buffer[..read]);
            extracted = extracted.checked_add(read as u64).ok_or_else(|| {
                ArchiveMemberReadError::Failed(format!(
                    "Arcade ROM {member_path} extraction counter overflowed"
                ))
            })?;
        }
        if extracted != expected_size {
            return Err(ArchiveMemberReadError::Failed(format!(
                "Arcade ROM {member_path} extracted to {} bytes; expected {expected_size}",
                extracted
            )));
        }
        let sha256 = hash_member(
            &bytes,
            expected_sha1,
            expected_sha256,
            member_path,
            requirement_id,
            total_work,
            should_cancel,
        )?;
        Ok(Some(ResolvedMember {
            bytes,
            sha256,
            crc32,
        }))
    }
}

fn hash_member<F>(
    bytes: &[u8],
    expected_sha1: Option<&str>,
    expected_sha256: Option<&str>,
    member_path: &str,
    requirement_id: &str,
    total_work: u64,
    should_cancel: &mut F,
) -> Result<String, ArchiveMemberReadError>
where
    F: FnMut(&str, VerificationProgress) -> bool,
{
    let mut sha256 = Sha256::new();
    let mut sha1_hasher = expected_sha1.map(|_| sha1::Sha1::new());
    let mut hashed = 0_u64;
    for chunk in bytes.chunks(ZIP_CANCELLATION_GRANULARITY) {
        let completed = bytes.len() as u64 + hashed;
        if cancellation_requested(
            should_cancel,
            requirement_id,
            physical_file_progress(completed, total_work),
        ) {
            return Err(ArchiveMemberReadError::Cancelled);
        }
        sha256.update(chunk);
        if let Some(sha1_hasher) = &mut sha1_hasher {
            sha1_hasher.update(chunk);
        }
        hashed = hashed.checked_add(chunk.len() as u64).ok_or_else(|| {
            ArchiveMemberReadError::Failed(format!(
                "Arcade ROM {member_path} digest counter overflowed"
            ))
        })?;
    }
    let completed = bytes.len() as u64 + hashed;
    if cancellation_requested(
        should_cancel,
        requirement_id,
        physical_file_progress(completed, total_work),
    ) {
        return Err(ArchiveMemberReadError::Cancelled);
    }

    if let (Some(expected_sha1), Some(sha1_hasher)) = (expected_sha1, sha1_hasher) {
        let actual = hex::encode(sha1_hasher.finalize());
        if actual != expected_sha1 {
            return Err(ArchiveMemberReadError::Failed(format!(
                "Arcade ROM {member_path} SHA-1 does not match its board manifest"
            )));
        }
    }
    let sha256 = hex::encode(sha256.finalize());
    if expected_sha256.is_some_and(|expected| sha256 != expected) {
        return Err(ArchiveMemberReadError::Failed(format!(
            "Arcade ROM {member_path} SHA-256 does not match its board manifest"
        )));
    }
    Ok(sha256)
}

fn cancellation_requested<F>(
    should_cancel: &mut F,
    work_id: &str,
    progress: VerificationProgress,
) -> bool
where
    F: FnMut(&str, VerificationProgress) -> bool,
{
    should_cancel(work_id, progress)
}

fn physical_file_progress(completed: u64, total: u64) -> VerificationProgress {
    VerificationProgress {
        phase: VerificationPhase::PhysicalFile,
        completed,
        total,
    }
}

fn resolution_cancelled(work_id: &str) -> String {
    format!("Arcade set resolution for {work_id} was cancelled")
}

fn validate_identifier(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 48
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(format!(
            "Arcade {label} identity must contain 1-48 lowercase ASCII letters, digits, or underscores"
        ));
    }
    Ok(())
}

fn validate_hex_digest(value: &str, length: usize, label: &str) -> Result<(), String> {
    if value.len() != length
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(format!(
            "{label} must be {length} lowercase hexadecimal characters"
        ));
    }
    Ok(())
}

fn validate_member_path(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > MAX_MEMBER_PATH_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(
            "Arcade archive member path is empty, too long, or contains controls".to_string(),
        );
    }
    let normalized = value.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(format!("Arcade archive member path is absolute: {value}"));
    }
    if normalized
        .split('/')
        .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(format!("Arcade archive member path is unsafe: {value}"));
    }
    Ok(())
}

fn validate_disk_name(value: &str) -> Result<(), String> {
    validate_portable_media_name(value, "chd", "Arcade CHD")
}

fn validate_archive_name(value: &str) -> Result<(), String> {
    validate_portable_media_name(value, "zip", "Arcade set archive")
}

fn validate_portable_media_name(
    value: &str,
    expected_extension: &str,
    label: &str,
) -> Result<(), String> {
    let path = Path::new(value);
    let mut components = path.components();
    let Some(Component::Normal(name)) = components.next() else {
        return Err(format!("{label} must be a single portable filename"));
    };
    if components.next().is_some() {
        return Err(format!("{label} must be a single portable filename"));
    }
    let Some(name) = name.to_str() else {
        return Err(format!("{label} filename must be UTF-8"));
    };
    if name.is_empty()
        || name.len() > 128
        || name.chars().any(char::is_control)
        || !path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case(expected_extension))
    {
        return Err(format!("{label} filename is invalid"));
    }
    portable_path::validate_windows_portable_path_component(name)
        .map_err(|error| format!("{label} filename is not portable: {error}"))?;
    Ok(())
}

fn normalize_member_path(value: &str) -> String {
    value.replace('\\', "/").to_ascii_lowercase()
}

fn require_real_directory(path: &Path, label: &str) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Inspecting {label} {} failed: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || is_windows_reparse(&metadata) || !metadata.is_dir() {
        return Err(format!(
            "{label} is not a real directory: {}",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions as FileOptions;

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "langameos-arcade-set-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_archive(root: &Path, set_id: &str, members: &[(&str, &[u8])]) {
        let file = File::create(root.join(format!("{set_id}.zip"))).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        for (name, bytes) in members {
            archive.start_file(*name, FileOptions::default()).unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap();
    }

    fn digest(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    #[test]
    fn split_set_resolves_selected_parent_and_bios_archives() {
        let root = TestRoot::new("split");
        write_archive(&root.0, "clone", &[("clone/program.bin", b"program")]);
        write_archive(&root.0, "parent", &[("gfx.bin", b"graphics")]);
        write_archive(&root.0, "bios", &[("boot.bin", b"bios")]);
        let manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "clone".to_string(),
            board_id: "test_board".to_string(),
            archives: vec![
                SetArchiveSpec {
                    archive_id: "clone".to_string(),
                    file_name: "clone.zip".to_string(),
                    role: SetArchiveRole::Selected,
                },
                SetArchiveSpec {
                    archive_id: "parent".to_string(),
                    file_name: "parent.zip".to_string(),
                    role: SetArchiveRole::Parent,
                },
                SetArchiveSpec {
                    archive_id: "bios".to_string(),
                    file_name: "bios.zip".to_string(),
                    role: SetArchiveRole::Bios,
                },
            ],
            roms: vec![
                requirement("program", b"program", "clone", "clone/program.bin"),
                requirement("gfx", b"graphics", "parent", "gfx.bin"),
                requirement("bios", b"bios", "bios", "boot.bin"),
            ],
            disks: Vec::new(),
        };

        let resolved = resolve_set(&root.0, &manifest).unwrap();

        assert_eq!(resolved.selected_set_id, "clone");
        assert_eq!(resolved.roms[0].bytes, b"program");
        assert_eq!(resolved.roms[1].source_archive_id, "parent");
        assert_eq!(resolved.roms[2].source_archive_id, "bios");
    }

    #[test]
    fn merged_set_uses_an_explicit_nested_clone_member() {
        let root = TestRoot::new("merged");
        write_archive(
            &root.0,
            "parent",
            &[("clone/program.bin", b"program"), ("gfx.bin", b"graphics")],
        );
        let manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "clone".to_string(),
            board_id: "test_board".to_string(),
            archives: vec![SetArchiveSpec {
                archive_id: "selected_storage".to_string(),
                file_name: "parent.zip".to_string(),
                role: SetArchiveRole::Selected,
            }],
            roms: vec![
                requirement(
                    "program",
                    b"program",
                    "selected_storage",
                    "clone/program.bin",
                ),
                requirement("gfx", b"graphics", "selected_storage", "gfx.bin"),
            ],
            disks: Vec::new(),
        };

        let resolved = resolve_set(&root.0, &manifest).unwrap();

        assert_eq!(resolved.selected_set_id, "clone");
        assert_eq!(resolved.roms.len(), 2);
        assert_eq!(resolved.roms[0].source_member_path, "clone/program.bin");
    }

    #[test]
    fn split_and_merged_storage_produce_the_same_content_identity() {
        let split = TestRoot::new("identity-split");
        write_archive(&split.0, "clone", &[("program.bin", b"program")]);
        write_archive(&split.0, "parent", &[("gfx.bin", b"graphics")]);
        let split_manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "clone".to_string(),
            board_id: "test_board".to_string(),
            archives: vec![
                SetArchiveSpec {
                    archive_id: "selected".to_string(),
                    file_name: "clone.zip".to_string(),
                    role: SetArchiveRole::Selected,
                },
                SetArchiveSpec {
                    archive_id: "parent".to_string(),
                    file_name: "parent.zip".to_string(),
                    role: SetArchiveRole::Parent,
                },
            ],
            roms: vec![
                requirement("program", b"program", "selected", "program.bin"),
                requirement("gfx", b"graphics", "parent", "gfx.bin"),
            ],
            disks: Vec::new(),
        };

        let merged = TestRoot::new("identity-merged");
        write_archive(
            &merged.0,
            "parent",
            &[("clone/program.bin", b"program"), ("gfx.bin", b"graphics")],
        );
        let merged_manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "clone".to_string(),
            board_id: "test_board".to_string(),
            archives: vec![SetArchiveSpec {
                archive_id: "selected".to_string(),
                file_name: "parent.zip".to_string(),
                role: SetArchiveRole::Selected,
            }],
            roms: vec![
                requirement("program", b"program", "selected", "clone/program.bin"),
                requirement("gfx", b"graphics", "selected", "gfx.bin"),
            ],
            disks: Vec::new(),
        };

        let split = resolve_set(&split.0, &split_manifest).unwrap();
        let merged = resolve_set(&merged.0, &merged_manifest).unwrap();

        assert_eq!(
            split.content_identity_sha256,
            merged.content_identity_sha256
        );
    }

    #[test]
    fn chd_only_manifest_needs_no_placeholder_zip() {
        let manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "disk_game".to_string(),
            board_id: "test_board".to_string(),
            archives: Vec::new(),
            roms: Vec::new(),
            disks: vec![DiskRequirement {
                id: "drive0".to_string(),
                owner_set_id: "disk_game".to_string(),
                file_name: "disk.chd".to_string(),
                combined_sha1: "11".repeat(20),
                parent_chain: Vec::new(),
            }],
        };

        manifest.validate().unwrap();
    }

    #[test]
    fn chd_content_identity_does_not_depend_on_physical_parent_storage() {
        let base = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "disk_game".to_string(),
            board_id: "test_board".to_string(),
            archives: Vec::new(),
            roms: Vec::new(),
            disks: vec![DiskRequirement {
                id: "drive0".to_string(),
                owner_set_id: "disk_game".to_string(),
                file_name: "disk.chd".to_string(),
                combined_sha1: "11".repeat(20),
                parent_chain: Vec::new(),
            }],
        };
        let mut differencing = base.clone();
        differencing.disks[0].parent_chain = vec![DiskParentRequirement {
            owner_set_id: "disk_parent".to_string(),
            file_name: "parent.chd".to_string(),
            combined_sha1: "22".repeat(20),
        }];

        assert_eq!(
            resolved_content_identity(&base, &[]),
            resolved_content_identity(&differencing, &[])
        );
    }

    #[test]
    fn wrong_member_digest_is_not_admitted() {
        let root = TestRoot::new("digest");
        write_archive(&root.0, "game", &[("program.bin", b"tampered")]);
        let manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "game".to_string(),
            board_id: "test_board".to_string(),
            archives: vec![SetArchiveSpec {
                archive_id: "game".to_string(),
                file_name: "game.zip".to_string(),
                role: SetArchiveRole::Selected,
            }],
            roms: vec![requirement("program", b"expected", "game", "program.bin")],
            disks: Vec::new(),
        };

        let error = resolve_set(&root.0, &manifest).unwrap_err();

        assert!(error.contains("SHA-256"), "{error}");
    }

    #[test]
    fn controlled_resolution_checks_before_and_after_zip_archive_setup() {
        let root = TestRoot::new("zip-setup-cancel");
        write_archive(&root.0, "game", &[("program.bin", b"program")]);
        let manifest = single_member_manifest("game", b"program");
        let mut saw_before_setup = false;
        let mut setup_zero_progress_polls = 0_u32;
        let mut saw_after_setup = false;

        let error = resolve_set_with_control(
            &root.0,
            &manifest,
            ArcadeSetResolveLimits::default(),
            |work_id, progress| {
                if work_id != "game" || progress.phase != VerificationPhase::PhysicalFile {
                    return false;
                }
                if progress.completed == 0 && progress.total == 0 {
                    saw_before_setup = true;
                    return false;
                }
                if progress.completed == 0 && progress.total > 0 {
                    setup_zero_progress_polls += 1;
                    return false;
                }
                if progress.completed == progress.total && progress.total > 0 {
                    saw_after_setup = true;
                    return true;
                }
                false
            },
        )
        .unwrap_err();

        assert!(saw_before_setup);
        assert!(
            setup_zero_progress_polls >= 2,
            "expected a preflight and an entry-enumeration cancellation poll"
        );
        assert!(saw_after_setup);
        assert_eq!(error, "Arcade set resolution for game was cancelled");
    }

    #[test]
    fn controlled_resolution_checks_cancellation_before_publishing_the_resolved_set() {
        let root = TestRoot::new("zip-publish-cancel");
        write_archive(&root.0, "game", &[("program.bin", b"program")]);
        let manifest = single_member_manifest("selected", b"program");

        let error = resolve_set_with_control(
            &root.0,
            &manifest,
            ArcadeSetResolveLimits::default(),
            |work_id, progress| {
                work_id == "selected"
                    && progress.phase == VerificationPhase::PhysicalFile
                    && progress.completed == 0
                    && progress.total == 0
            },
        )
        .unwrap_err();

        assert_eq!(error, "Arcade set resolution for selected was cancelled");
    }

    #[test]
    fn controlled_resolution_checks_cancellation_before_chd_path_setup() {
        let root = TestRoot::new("chd-setup-cancel");
        let manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "disk_game".to_string(),
            board_id: "test_board".to_string(),
            archives: Vec::new(),
            roms: Vec::new(),
            disks: vec![DiskRequirement {
                id: "drive0".to_string(),
                owner_set_id: "disk_game".to_string(),
                file_name: "disk.chd".to_string(),
                combined_sha1: "11".repeat(20),
                parent_chain: Vec::new(),
            }],
        };

        let error = resolve_set_with_control(
            &root.0,
            &manifest,
            ArcadeSetResolveLimits::default(),
            |work_id, progress| {
                work_id == "drive0"
                    && progress.phase == VerificationPhase::PhysicalFile
                    && progress.completed == 0
                    && progress.total == 0
            },
        )
        .unwrap_err();

        assert_eq!(error, "Arcade set resolution for drive0 was cancelled");
    }

    #[test]
    fn controlled_resolution_cancels_during_zip_member_read_without_publishing_a_set() {
        let root = TestRoot::new("zip-read-cancel");
        let member = vec![0x5a; ZIP_CANCELLATION_GRANULARITY + 17];
        write_archive(&root.0, "game", &[("program.bin", &member)]);
        let manifest = single_member_manifest("game", &member);
        let mut cancelled_after_partial_read = false;
        let member_bytes = member.len() as u64;

        let error = resolve_set_with_control(
            &root.0,
            &manifest,
            ArcadeSetResolveLimits::default(),
            |work_id, progress| {
                let should_cancel = work_id == "program"
                    && progress.phase == VerificationPhase::PhysicalFile
                    && progress.completed >= ZIP_CANCELLATION_GRANULARITY as u64
                    && progress.completed < member_bytes;
                cancelled_after_partial_read |= should_cancel;
                should_cancel
            },
        )
        .unwrap_err();

        assert!(cancelled_after_partial_read);
        assert_eq!(error, "Arcade set resolution for program was cancelled");
    }

    #[test]
    fn controlled_resolution_cancels_during_zip_member_hash_without_publishing_a_set() {
        let root = TestRoot::new("zip-hash-cancel");
        let member = vec![0xa5; ZIP_CANCELLATION_GRANULARITY * 2 + 17];
        write_archive(&root.0, "game", &[("program.bin", &member)]);
        let manifest = single_member_manifest("game", &member);
        let mut cancelled_during_hash = false;
        let member_bytes = member.len() as u64;

        let error = resolve_set_with_control(
            &root.0,
            &manifest,
            ArcadeSetResolveLimits::default(),
            |work_id, progress| {
                let should_cancel = work_id == "program"
                    && progress.phase == VerificationPhase::PhysicalFile
                    && progress.completed > member_bytes
                    && progress.completed < progress.total;
                cancelled_during_hash |= should_cancel;
                should_cancel
            },
        )
        .unwrap_err();

        assert!(cancelled_during_hash);
        assert_eq!(error, "Arcade set resolution for program was cancelled");
    }

    #[test]
    fn manifest_rejects_undeclared_dependencies_and_unsafe_paths() {
        let mut manifest = ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: "game".to_string(),
            board_id: "test_board".to_string(),
            archives: vec![SetArchiveSpec {
                archive_id: "game".to_string(),
                file_name: "game.zip".to_string(),
                role: SetArchiveRole::Selected,
            }],
            roms: vec![requirement(
                "program",
                b"expected",
                "missing",
                "../program.bin",
            )],
            disks: Vec::new(),
        };
        assert!(manifest.validate().is_err());
        manifest.roms[0].sources[0].archive_id = "game".to_string();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn set_binding_rejects_invalid_board_or_selected_set_identity() {
        assert!(ArcadeSetBinding::new("wrong-board", "candidate").is_err());
        assert!(ArcadeSetBinding::new("test_board", "Candidate").is_err());
    }

    #[test]
    fn set_binding_rejects_manifest_mismatch_before_media_root_access() {
        let root = TestRoot::new("binding-mismatch");
        let missing_root = root.0.join("not-opened");
        let manifest = binding_test_manifest("test_board", "candidate");

        for binding in [
            ArcadeSetBinding::new("other_board", "candidate").unwrap(),
            ArcadeSetBinding::new("test_board", "other_set").unwrap(),
        ] {
            let error = resolve_set_for_binding(&missing_root, &binding, &manifest).unwrap_err();
            assert!(
                error.contains("does not match expected"),
                "expected identity rejection before root access, got {error}"
            );
            assert!(
                !error.contains("media root"),
                "identity mismatch must not open the media root: {error}"
            );
        }
    }

    #[test]
    fn set_binding_resolves_only_the_matching_manifest_identity() {
        let root = TestRoot::new("binding-success");
        write_archive(&root.0, "candidate", &[("program.bin", b"program")]);
        let manifest = binding_test_manifest("test_board", "candidate");
        let binding = ArcadeSetBinding::new("test_board", "candidate").unwrap();

        let resolved = resolve_set_for_binding(&root.0, &binding, &manifest).unwrap();
        assert_eq!(resolved.board_id, binding.board_id());
        assert_eq!(resolved.selected_set_id, binding.selected_set_id());
        assert_eq!(resolved.roms.len(), 1);

        let resolved = resolve_set_for_binding_with_control(
            &root.0,
            &binding,
            &manifest,
            ArcadeSetResolveLimits::default(),
            |_, _| false,
        )
        .unwrap();
        assert_eq!(resolved.board_id, binding.board_id());
        assert_eq!(resolved.selected_set_id, binding.selected_set_id());
    }

    fn binding_test_manifest(board_id: &str, selected_set_id: &str) -> ArcadeSetManifest {
        ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: selected_set_id.to_string(),
            board_id: board_id.to_string(),
            archives: vec![SetArchiveSpec {
                archive_id: "selected".to_string(),
                file_name: "candidate.zip".to_string(),
                role: SetArchiveRole::Selected,
            }],
            roms: vec![requirement(
                "program",
                b"program",
                "selected",
                "program.bin",
            )],
            disks: Vec::new(),
        }
    }

    #[test]
    fn single_archive_reader_matches_file_identity_and_verifies_payload() {
        let root = TestRoot::new("reader-parity");
        write_archive(&root.0, "candidate", &[("program.bin", b"program")]);
        let manifest = binding_test_manifest("test_board", "candidate");
        let binding = ArcadeSetBinding::new("test_board", "candidate").unwrap();
        let from_file = resolve_set_for_binding(&root.0, &binding, &manifest).unwrap();
        let bytes = std::fs::read(root.0.join("candidate.zip")).unwrap();
        let resolved = resolve_single_archive_for_binding(
            std::io::Cursor::new(&bytes),
            bytes.len() as u64,
            &binding,
            &manifest,
            |_, _| false,
        )
        .unwrap();
        assert_eq!(
            resolved.content_identity_sha256,
            from_file.content_identity_sha256
        );
        assert_eq!(resolved.roms[0].bytes, b"program");
        let mut corrupt = manifest.clone();
        corrupt.roms[0].expected_sha256 = Some(digest(b"changed"));
        let error = resolve_single_archive_for_binding(
            std::io::Cursor::new(&bytes),
            bytes.len() as u64,
            &binding,
            &corrupt,
            |_, _| false,
        )
        .unwrap_err();
        assert!(error.contains("SHA-256"), "{error}");
        let error = resolve_single_archive_for_binding(
            std::io::Cursor::new(&bytes),
            bytes.len() as u64,
            &binding,
            &manifest,
            |_, _| true,
        )
        .unwrap_err();
        assert!(error.contains("cancelled"), "{error}");
    }

    fn single_member_manifest(selected_set_id: &str, member: &[u8]) -> ArcadeSetManifest {
        ArcadeSetManifest {
            schema: ARCADE_SET_MANIFEST_SCHEMA.to_string(),
            selected_set_id: selected_set_id.to_string(),
            board_id: "test_board".to_string(),
            archives: vec![SetArchiveSpec {
                archive_id: "game".to_string(),
                file_name: "game.zip".to_string(),
                role: SetArchiveRole::Selected,
            }],
            roms: vec![requirement("program", member, "game", "program.bin")],
            disks: Vec::new(),
        }
    }

    fn requirement(id: &str, bytes: &[u8], archive_id: &str, member_path: &str) -> RomRequirement {
        RomRequirement {
            id: id.to_string(),
            size: bytes.len() as u64,
            expected_sha1: None,
            expected_sha256: Some(digest(bytes)),
            sources: vec![RomMemberSource {
                archive_id: archive_id.to_string(),
                member_path: member_path.to_string(),
            }],
        }
    }
}
