//! Manifest-gated CPS-2 candidate media parsing.
//!
//! This module proves the identity of one selected set inside one immutable ZIP
//! snapshot. It deliberately does not describe ROM regions, decrypt a program,
//! create a machine, or confer product authorization.

use arcade_set_media::preflight_zip_archive;
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fmt::{self, Debug, Display, Formatter};
use std::fs::File;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zeroize::Zeroizing;
use zip::ZipArchive;
use zip::result::ZipError;

pub const CPS2_MEDIA_CONTRACT_ID: &str = "langameos.cps2.candidate-media.v1";
pub const CPS2_KEY_BYTES: usize = 20;
pub const CPS2_MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

const CPS2_MAX_ARCHIVE_ENTRIES: usize = 1_024;
const CPS2_MAX_ENTRY_NAME_BYTES: usize = 1_024;
const CPS2_MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
const CPS2_MAX_EXPANDED_BYTES: u64 = 256 * 1024 * 1024;
const CPS2_MAX_SET_ID_BYTES: usize = 64;

/// An independently supplied identity claim for one selected set in one ZIP.
///
/// Constructing this value validates its canonical representation only. It
/// does not imply that LanGame has approved the content or that a runtime can
/// execute it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2ContentManifest {
    selected_set_id: String,
    archive_bytes: u64,
    archive_sha256: [u8; 32],
}

impl Cps2ContentManifest {
    pub fn new(
        selected_set_id: impl Into<String>,
        archive_bytes: u64,
        archive_sha256: [u8; 32],
    ) -> Result<Self, Cps2MediaError> {
        let selected_set_id = selected_set_id.into();
        validate_selected_set_id(&selected_set_id)?;
        if archive_bytes == 0 || archive_bytes > CPS2_MAX_ARCHIVE_BYTES {
            return Err(Cps2MediaError::ManifestArchiveSizeOutOfRange {
                actual: archive_bytes,
                limit: CPS2_MAX_ARCHIVE_BYTES,
            });
        }
        Ok(Self {
            selected_set_id,
            archive_bytes,
            archive_sha256,
        })
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn archive_bytes(&self) -> u64 {
        self.archive_bytes
    }

    pub const fn archive_sha256(&self) -> [u8; 32] {
        self.archive_sha256
    }
}

/// Canonical identity for a selected set. The selected set remains part of the
/// identity even when two selections share the same merged ZIP bytes.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Cps2ContentIdentity {
    selected_set_id: String,
    archive_sha256: [u8; 32],
    selected_key_sha256: [u8; 32],
    identity_sha256: [u8; 32],
}

impl Cps2ContentIdentity {
    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn archive_sha256(&self) -> [u8; 32] {
        self.archive_sha256
    }

    pub const fn selected_key_sha256(&self) -> [u8; 32] {
        self.selected_key_sha256
    }

    pub const fn identity_sha256(&self) -> [u8; 32] {
        self.identity_sha256
    }
}

/// A verified, immutable candidate ZIP snapshot and its explicitly selected
/// 20-byte key. This is media evidence, not an executable cartridge.
#[derive(Clone)]
pub struct Cps2Media {
    manifest: Cps2ContentManifest,
    identity: Cps2ContentIdentity,
    archive_snapshot: Arc<Vec<u8>>,
    selected_key_entry: String,
    selected_key: Zeroizing<[u8; CPS2_KEY_BYTES]>,
    entry_count: usize,
    expanded_bytes: u64,
}

impl Cps2Media {
    /// Opens a path once, snapshots it under the archive bound, and verifies
    /// the exact snapshot described by `manifest`.
    pub fn parse_candidate_from_path(
        path: &Path,
        manifest: &Cps2ContentManifest,
    ) -> Result<Self, Cps2MediaError> {
        let file = File::open(path).map_err(|source| Cps2MediaError::OpenArchive {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse_candidate_from_reader(file, manifest)
    }

    /// Reads a single immutable snapshot. The reader does not need to seek,
    /// preventing a second path read between digest verification and ZIP use.
    pub fn parse_candidate_from_reader(
        reader: impl Read,
        manifest: &Cps2ContentManifest,
    ) -> Result<Self, Cps2MediaError> {
        let snapshot = read_bounded_snapshot(reader, CPS2_MAX_ARCHIVE_BYTES)?;
        let actual_bytes = snapshot.len() as u64;
        if actual_bytes != manifest.archive_bytes {
            return Err(Cps2MediaError::ArchiveSizeMismatch {
                expected: manifest.archive_bytes,
                actual: actual_bytes,
            });
        }

        let archive_sha256 = sha256(&snapshot);
        if archive_sha256 != manifest.archive_sha256 {
            return Err(Cps2MediaError::ArchiveDigestMismatch {
                expected: manifest.archive_sha256,
                actual: archive_sha256,
            });
        }

        let mut cursor = Cursor::new(snapshot.as_slice());
        let preflight = preflight_zip_archive(&mut cursor, actual_bytes, CPS2_MAX_ARCHIVE_ENTRIES)
            .map_err(|reason| Cps2MediaError::ZipAdmissionRejected { reason })?;
        let mut archive =
            ZipArchive::new(cursor).map_err(|source| Cps2MediaError::InvalidZip { source })?;
        if archive.len() != preflight.entries() {
            return Err(Cps2MediaError::ZipAdmissionRejected {
                reason: format!(
                    "parser reported {} entries after preflight admitted {}",
                    archive.len(),
                    preflight.entries()
                ),
            });
        }
        let inspection = inspect_archive(&mut archive, manifest.selected_set_id())?;
        let selected_key = read_selected_key(&mut archive, &inspection)?;
        let selected_key_sha256 = sha256(&selected_key);
        let identity_sha256 =
            content_identity_sha256(manifest, archive_sha256, selected_key_sha256);

        Ok(Self {
            manifest: manifest.clone(),
            identity: Cps2ContentIdentity {
                selected_set_id: manifest.selected_set_id.clone(),
                archive_sha256,
                selected_key_sha256,
                identity_sha256,
            },
            archive_snapshot: Arc::new(snapshot),
            selected_key_entry: inspection.selected_key_entry,
            selected_key: Zeroizing::new(selected_key),
            entry_count: inspection.entry_count,
            expanded_bytes: inspection.expanded_bytes,
        })
    }

    pub fn manifest(&self) -> &Cps2ContentManifest {
        &self.manifest
    }

    pub fn identity(&self) -> &Cps2ContentIdentity {
        &self.identity
    }

    pub fn selected_set_id(&self) -> &str {
        self.manifest.selected_set_id()
    }

    pub fn selected_key_entry(&self) -> &str {
        &self.selected_key_entry
    }

    pub fn selected_key(&self) -> &[u8; CPS2_KEY_BYTES] {
        &self.selected_key
    }

    /// Returns the exact bytes whose size and SHA-256 were verified. Future
    /// board-specific region assembly must consume this snapshot, not reopen a
    /// filesystem path.
    pub fn archive_snapshot(&self) -> &[u8] {
        self.archive_snapshot.as_slice()
    }

    pub const fn entry_count(&self) -> usize {
        self.entry_count
    }

    pub const fn expanded_bytes(&self) -> u64 {
        self.expanded_bytes
    }
}

impl Debug for Cps2Media {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2Media")
            .field("selected_set_id", &self.selected_set_id())
            .field("archive_bytes", &self.archive_snapshot.len())
            .field("selected_key_entry", &self.selected_key_entry)
            .field("entry_count", &self.entry_count)
            .field("expanded_bytes", &self.expanded_bytes)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum Cps2MediaError {
    InvalidSelectedSetId {
        reason: &'static str,
    },
    ManifestArchiveSizeOutOfRange {
        actual: u64,
        limit: u64,
    },
    OpenArchive {
        path: PathBuf,
        source: io::Error,
    },
    ReadArchive {
        source: io::Error,
    },
    ArchiveTooLarge {
        actual_at_least: u64,
        limit: u64,
    },
    ArchiveSizeMismatch {
        expected: u64,
        actual: u64,
    },
    ArchiveDigestMismatch {
        expected: [u8; 32],
        actual: [u8; 32],
    },
    InvalidZip {
        source: ZipError,
    },
    ZipAdmissionRejected {
        reason: String,
    },
    TooManyEntries {
        actual: usize,
        limit: usize,
    },
    InspectEntry {
        index: usize,
        source: ZipError,
    },
    InvalidEntryName {
        index: usize,
        reason: &'static str,
    },
    EntryTooLarge {
        basename: String,
        actual: u64,
        limit: u64,
    },
    ExpandedSizeOverflow,
    ExpandedArchiveTooLarge {
        actual: u64,
        limit: u64,
    },
    DuplicateBasename {
        basename: String,
    },
    MissingSelectedKey {
        selected_set_id: String,
    },
    InvalidSelectedKeySize {
        entry: String,
        actual: u64,
    },
    ArchiveHasNoPayloadEntries,
    OpenSelectedKey {
        entry: String,
        source: ZipError,
    },
    ReadSelectedKey {
        entry: String,
        source: io::Error,
    },
    SelectedKeyLengthMismatch {
        entry: String,
        actual: usize,
    },
}

impl Display for Cps2MediaError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSelectedSetId { reason } => {
                write!(formatter, "invalid CPS-2 selected_set_id: {reason}")
            }
            Self::ManifestArchiveSizeOutOfRange { actual, limit } => write!(
                formatter,
                "CPS-2 manifest archive size {actual} is outside 1..={limit} bytes"
            ),
            Self::OpenArchive { path, .. } => {
                write!(formatter, "failed to open CPS-2 archive {}", path.display())
            }
            Self::ReadArchive { .. } => write!(formatter, "failed to snapshot CPS-2 archive"),
            Self::ArchiveTooLarge {
                actual_at_least,
                limit,
            } => write!(
                formatter,
                "CPS-2 archive is at least {actual_at_least} bytes; limit is {limit}"
            ),
            Self::ArchiveSizeMismatch { expected, actual } => write!(
                formatter,
                "CPS-2 archive size mismatch: manifest {expected}, snapshot {actual}"
            ),
            Self::ArchiveDigestMismatch { expected, actual } => {
                write!(formatter, "CPS-2 archive SHA-256 mismatch: manifest ")?;
                write_sha256(formatter, expected)?;
                write!(formatter, ", snapshot ")?;
                write_sha256(formatter, actual)
            }
            Self::InvalidZip { .. } => write!(formatter, "CPS-2 archive is not a valid ZIP"),
            Self::ZipAdmissionRejected { reason } => {
                write!(formatter, "CPS-2 ZIP admission rejected: {reason}")
            }
            Self::TooManyEntries { actual, limit } => write!(
                formatter,
                "CPS-2 archive has {actual} entries; limit is {limit}"
            ),
            Self::InspectEntry { index, .. } => {
                write!(formatter, "failed to inspect CPS-2 ZIP entry {index}")
            }
            Self::InvalidEntryName { index, reason } => write!(
                formatter,
                "CPS-2 ZIP entry {index} has an invalid name: {reason}"
            ),
            Self::EntryTooLarge {
                basename,
                actual,
                limit,
            } => write!(
                formatter,
                "CPS-2 ZIP entry {basename} declares {actual} bytes; limit is {limit}"
            ),
            Self::ExpandedSizeOverflow => {
                write!(formatter, "CPS-2 ZIP declared expanded size overflow")
            }
            Self::ExpandedArchiveTooLarge { actual, limit } => write!(
                formatter,
                "CPS-2 ZIP declares {actual} expanded bytes; limit is {limit}"
            ),
            Self::DuplicateBasename { basename } => write!(
                formatter,
                "CPS-2 ZIP contains ambiguous duplicate basename {basename}"
            ),
            Self::MissingSelectedKey { selected_set_id } => write!(
                formatter,
                "CPS-2 ZIP has no {selected_set_id}.key entry for selected_set_id {selected_set_id}"
            ),
            Self::InvalidSelectedKeySize { entry, actual } => write!(
                formatter,
                "CPS-2 selected key {entry} is {actual} bytes; expected {CPS2_KEY_BYTES}"
            ),
            Self::ArchiveHasNoPayloadEntries => {
                write!(formatter, "CPS-2 ZIP contains keys but no payload entries")
            }
            Self::OpenSelectedKey { entry, .. } => {
                write!(formatter, "failed to open CPS-2 selected key {entry}")
            }
            Self::ReadSelectedKey { entry, .. } => {
                write!(formatter, "failed to read CPS-2 selected key {entry}")
            }
            Self::SelectedKeyLengthMismatch { entry, actual } => write!(
                formatter,
                "CPS-2 selected key {entry} extracted to {actual} bytes; expected {CPS2_KEY_BYTES}"
            ),
        }
    }
}

impl Error for Cps2MediaError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::OpenArchive { source, .. }
            | Self::ReadArchive { source }
            | Self::ReadSelectedKey { source, .. } => Some(source),
            Self::InvalidZip { source }
            | Self::InspectEntry { source, .. }
            | Self::OpenSelectedKey { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct ArchiveInspection {
    selected_key_index: usize,
    selected_key_entry: String,
    entry_count: usize,
    expanded_bytes: u64,
}

fn inspect_archive<R: Read + io::Seek>(
    archive: &mut ZipArchive<R>,
    selected_set_id: &str,
) -> Result<ArchiveInspection, Cps2MediaError> {
    if archive.len() > CPS2_MAX_ARCHIVE_ENTRIES {
        return Err(Cps2MediaError::TooManyEntries {
            actual: archive.len(),
            limit: CPS2_MAX_ARCHIVE_ENTRIES,
        });
    }

    let selected_key_basename = format!("{selected_set_id}.key");
    let mut selected_key = None;
    let mut expanded_bytes = 0_u64;
    let mut payload_entries = 0_usize;

    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|source| Cps2MediaError::InspectEntry { index, source })?;
        let entry = normalize_entry_name(file.name_raw(), index)?;
        expanded_bytes = expanded_bytes
            .checked_add(file.size())
            .ok_or(Cps2MediaError::ExpandedSizeOverflow)?;
        if expanded_bytes > CPS2_MAX_EXPANDED_BYTES {
            return Err(Cps2MediaError::ExpandedArchiveTooLarge {
                actual: expanded_bytes,
                limit: CPS2_MAX_EXPANDED_BYTES,
            });
        }
        if entry.is_directory {
            continue;
        }
        if file.size() > CPS2_MAX_ENTRY_BYTES {
            return Err(Cps2MediaError::EntryTooLarge {
                basename: entry.basename.clone(),
                actual: file.size(),
                limit: CPS2_MAX_ENTRY_BYTES,
            });
        }
        if entry.basename == selected_key_basename {
            if selected_key.is_some() {
                return Err(Cps2MediaError::DuplicateBasename {
                    basename: entry.basename,
                });
            }
            selected_key = Some((index, entry.normalized_path, file.size()));
        }
        if !entry.basename.ends_with(".key") {
            payload_entries += 1;
        }
    }

    let (selected_key_index, selected_key_entry, selected_key_bytes) = selected_key
        .as_ref()
        .ok_or_else(|| Cps2MediaError::MissingSelectedKey {
            selected_set_id: selected_set_id.to_owned(),
        })?;
    if *selected_key_bytes != CPS2_KEY_BYTES as u64 {
        return Err(Cps2MediaError::InvalidSelectedKeySize {
            entry: selected_key_entry.clone(),
            actual: *selected_key_bytes,
        });
    }
    if payload_entries == 0 {
        return Err(Cps2MediaError::ArchiveHasNoPayloadEntries);
    }

    Ok(ArchiveInspection {
        selected_key_index: *selected_key_index,
        selected_key_entry: selected_key_entry.clone(),
        entry_count: archive.len(),
        expanded_bytes,
    })
}

#[derive(Debug)]
struct NormalizedEntryName {
    normalized_path: String,
    basename: String,
    is_directory: bool,
}

fn normalize_entry_name(
    raw_name: &[u8],
    index: usize,
) -> Result<NormalizedEntryName, Cps2MediaError> {
    let name = std::str::from_utf8(raw_name).map_err(|_| Cps2MediaError::InvalidEntryName {
        index,
        reason: "name is not UTF-8",
    })?;
    if name.is_empty() {
        return Err(Cps2MediaError::InvalidEntryName {
            index,
            reason: "name is empty",
        });
    }
    if name.len() > CPS2_MAX_ENTRY_NAME_BYTES {
        return Err(Cps2MediaError::InvalidEntryName {
            index,
            reason: "name exceeds the byte limit",
        });
    }
    if !name.is_ascii() || name.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(Cps2MediaError::InvalidEntryName {
            index,
            reason: "name must be printable ASCII",
        });
    }

    let normalized_path = name.replace('\\', "/");
    if normalized_path.starts_with('/') || normalized_path.contains(':') {
        return Err(Cps2MediaError::InvalidEntryName {
            index,
            reason: "absolute paths are forbidden",
        });
    }
    let is_directory = normalized_path.ends_with('/');
    let path_without_separator = normalized_path
        .strip_suffix('/')
        .unwrap_or(&normalized_path);
    let mut components = path_without_separator.split('/');
    let mut basename = None;
    for component in &mut components {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.ends_with('.')
            || component.ends_with(' ')
        {
            return Err(Cps2MediaError::InvalidEntryName {
                index,
                reason: "path has an unsafe or Windows-ambiguous component",
            });
        }
        basename = Some(component);
    }
    let basename = basename
        .ok_or(Cps2MediaError::InvalidEntryName {
            index,
            reason: "path has no basename",
        })?
        .to_ascii_lowercase();

    Ok(NormalizedEntryName {
        normalized_path,
        basename,
        is_directory,
    })
}

fn read_selected_key<R: Read + io::Seek>(
    archive: &mut ZipArchive<R>,
    inspection: &ArchiveInspection,
) -> Result<[u8; CPS2_KEY_BYTES], Cps2MediaError> {
    let file = archive
        .by_index(inspection.selected_key_index)
        .map_err(|source| Cps2MediaError::OpenSelectedKey {
            entry: inspection.selected_key_entry.clone(),
            source,
        })?;
    let mut bytes = Vec::with_capacity(CPS2_KEY_BYTES);
    file.take((CPS2_KEY_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|source| Cps2MediaError::ReadSelectedKey {
            entry: inspection.selected_key_entry.clone(),
            source,
        })?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| Cps2MediaError::SelectedKeyLengthMismatch {
            entry: inspection.selected_key_entry.clone(),
            actual: bytes.len(),
        })
}

fn read_bounded_snapshot(reader: impl Read, limit: u64) -> Result<Vec<u8>, Cps2MediaError> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|source| Cps2MediaError::ReadArchive { source })?;
    if bytes.len() as u64 > limit {
        return Err(Cps2MediaError::ArchiveTooLarge {
            actual_at_least: bytes.len() as u64,
            limit,
        });
    }
    Ok(bytes)
}

fn validate_selected_set_id(selected_set_id: &str) -> Result<(), Cps2MediaError> {
    if selected_set_id.is_empty() {
        return Err(Cps2MediaError::InvalidSelectedSetId {
            reason: "value is empty",
        });
    }
    if selected_set_id.len() > CPS2_MAX_SET_ID_BYTES {
        return Err(Cps2MediaError::InvalidSelectedSetId {
            reason: "value exceeds the byte limit",
        });
    }
    if !selected_set_id.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
    }) || !selected_set_id
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        return Err(Cps2MediaError::InvalidSelectedSetId {
            reason: "value must be canonical lowercase ASCII and start with a letter or digit",
        });
    }
    Ok(())
}

fn content_identity_sha256(
    manifest: &Cps2ContentManifest,
    archive_sha256: [u8; 32],
    selected_key_sha256: [u8; 32],
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(CPS2_MEDIA_CONTRACT_ID.as_bytes());
    digest.update([0]);
    digest.update((manifest.selected_set_id.len() as u64).to_le_bytes());
    digest.update(manifest.selected_set_id.as_bytes());
    digest.update(manifest.archive_bytes.to_le_bytes());
    digest.update(archive_sha256);
    digest.update(selected_key_sha256);
    digest.finalize().into()
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn write_sha256(formatter: &mut Formatter<'_>, digest: &[u8; 32]) -> fmt::Result {
    for byte in digest {
        write!(formatter, "{byte:02x}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_snapshot_stops_after_the_first_excess_byte() {
        let error = read_bounded_snapshot(Cursor::new([0_u8; 9]), 8).unwrap_err();
        assert!(matches!(
            error,
            Cps2MediaError::ArchiveTooLarge {
                actual_at_least: 9,
                limit: 8
            }
        ));
    }

    #[test]
    fn entry_names_reject_traversal_and_windows_aliases() {
        for name in [
            "",
            "../chip.bin",
            "nested/../chip.bin",
            "/chip.bin",
            "C:\\chip.bin",
            "nested//chip.bin",
            "./chip.bin",
            "chip.bin.",
            "chip.bin ",
            "chip\0.bin",
        ] {
            assert!(
                normalize_entry_name(name.as_bytes(), 0).is_err(),
                "accepted {name:?}"
            );
        }
        for name in ["chip.bin", "nested/chip.bin", "nested\\chip.bin", "nested/"] {
            assert!(
                normalize_entry_name(name.as_bytes(), 0).is_ok(),
                "rejected {name:?}"
            );
        }
    }
}
