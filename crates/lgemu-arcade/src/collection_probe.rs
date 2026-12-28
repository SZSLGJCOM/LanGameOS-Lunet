//! Bounded metadata-only inspection for one local Arcade ZIP.
//!
//! This module is intentionally outside the cartridge and machine paths. It
//! reads ZIP structural metadata only, then applies the static product board
//! selectors. A result is never media admission or launch authorization.

use crate::ArcadeBoardId;
use crate::board_adapter::{
    ARCADE_ARCHIVE_ADAPTERS, ArcadeArchiveAdapter, ArcadeArchiveSelection, probe_arcade_archive,
    registered_adapter_probe_limit,
};
use arcade_set_media::open_pinned_media_file;
use std::io::{Read, Seek};
use std::path::Path;

/// Result of bounded ZIP metadata inspection against registered product selectors.
///
/// `UniqueCandidate` means only that one selector matched the ZIP inventory.
/// It does not validate member bytes, construct a cartridge, or authorize a
/// game launch. A specific board diagnosis is returned as `Rejected` only
/// when there is no matching candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisteredArchiveMetadataMatch {
    NoCandidate,
    UniqueCandidate { board_id: ArcadeBoardId },
    Ambiguous { board_ids: Vec<ArcadeBoardId> },
    Rejected { reason: String },
}

/// Inspects one real ZIP through a pinned handle and applies only bounded,
/// metadata-only product selectors.
///
/// No ZIP member payload is read. This function never constructs
/// `CpsCartridge`, `ArcadeCartridge`, `ArcadeMedia`, or `ArcadeMachine`.
pub fn inspect_registered_zip_metadata(path: &Path) -> RegisteredArchiveMetadataMatch {
    if !is_zip_path(path) {
        return rejected("Arcade collection metadata inspection accepts only .zip files");
    }

    let mut file = match open_pinned_media_file(path, "Arcade collection ZIP") {
        Ok(file) => file,
        Err(error) => return rejected(error),
    };
    let archive_bytes = match file.metadata() {
        Ok(metadata) => metadata.len(),
        Err(error) => {
            return rejected(format!(
                "failed to inspect Arcade collection ZIP {}: {error}",
                path.display()
            ));
        }
    };

    inspect_registered_zip_metadata_reader(path, &mut file, archive_bytes)
}

/// Applies registered Arcade ZIP selectors to an already-open immutable
/// archive snapshot.
///
/// The caller retains ownership of the reader and can continue with a strict
/// board-specific verifier only when this returns a matching registered
/// selector. This function reads ZIP structural metadata only; it never reads
/// member payload bytes or constructs media/runtime state.
pub fn inspect_registered_zip_metadata_reader<R: Read + Seek>(
    archive_identity: &Path,
    reader: &mut R,
    archive_bytes: u64,
) -> RegisteredArchiveMetadataMatch {
    inspect_registered_zip_metadata_snapshot(
        archive_identity,
        reader,
        archive_bytes,
        ARCADE_ARCHIVE_ADAPTERS,
    )
}

fn inspect_registered_zip_metadata_snapshot(
    archive_identity: &Path,
    reader: &mut dyn crate::board_adapter::ReadSeek,
    archive_bytes: u64,
    adapters: &[ArcadeArchiveAdapter],
) -> RegisteredArchiveMetadataMatch {
    let max_probe_archive_bytes = match registered_adapter_probe_limit(adapters) {
        Ok(limit) => limit,
        Err(error) => return rejected(error),
    };
    let probe = match probe_arcade_archive(reader, archive_bytes, max_probe_archive_bytes) {
        Ok(probe) => probe,
        Err(error) => return rejected(error),
    };

    let mut candidates = Vec::with_capacity(adapters.len());
    let mut oversized_matches = Vec::new();
    for adapter in adapters {
        match (adapter.select)(archive_identity, &probe) {
            ArcadeArchiveSelection::Candidate => {}
            _ => continue,
        }
        if archive_bytes > adapter.max_archive_bytes {
            oversized_matches.push((adapter.label, adapter.max_archive_bytes));
            continue;
        }
        if !candidates.contains(&adapter.board_id) {
            candidates.push(adapter.board_id);
        }
    }

    if candidates.is_empty() && !oversized_matches.is_empty() {
        return rejected(render_oversized_match(archive_bytes, &oversized_matches));
    }
    classify_candidates(candidates)
}

fn is_zip_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

fn classify_candidates(candidates: Vec<ArcadeBoardId>) -> RegisteredArchiveMetadataMatch {
    if candidates.is_empty() {
        RegisteredArchiveMetadataMatch::NoCandidate
    } else if candidates.len() == 1 {
        RegisteredArchiveMetadataMatch::UniqueCandidate {
            board_id: candidates[0],
        }
    } else {
        RegisteredArchiveMetadataMatch::Ambiguous {
            board_ids: candidates,
        }
    }
}

fn render_oversized_match(archive_bytes: u64, matches: &[(&'static str, u64)]) -> String {
    let limits = matches
        .iter()
        .map(|(label, limit)| format!("{label}={limit}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Arcade ZIP is {archive_bytes} bytes and matches only selector(s) beyond their board limit: {limits}"
    )
}

fn rejected(reason: impl Into<String>) -> RegisteredArchiveMetadataMatch {
    RegisteredArchiveMetadataMatch::Rejected {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::{Cursor, Write};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions as FileOptions;

    struct TestArchive(PathBuf);

    impl TestArchive {
        fn create(label: &str, names: impl IntoIterator<Item = &'static str>) -> Self {
            let path = std::env::temp_dir().join(format!(
                "langameos-arcade-collection-probe-{label}-{}-{}.zip",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system time after epoch")
                    .as_nanos()
            ));
            let file = File::create(&path).expect("create metadata probe ZIP fixture");
            let mut archive = ZipWriter::new(file);
            for name in names {
                archive
                    .start_file(name, FileOptions::default())
                    .expect("start metadata-only ZIP fixture member");
                archive
                    .write_all(b"intentionally unverified member bytes")
                    .expect("write metadata-only ZIP fixture member");
            }
            archive.finish().expect("finish metadata probe ZIP fixture");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestArchive {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn lgarc_metadata_candidate_does_not_validate_or_read_member_payload() {
        let archive = TestArchive::create("lgarc", ["invalid-payload.lgarc"]);

        assert_eq!(
            inspect_registered_zip_metadata(archive.path()),
            RegisteredArchiveMetadataMatch::UniqueCandidate {
                board_id: ArcadeBoardId::LgarcM68kV1,
            }
        );
    }

    #[test]
    fn cps1_inventory_candidate_does_not_construct_or_validate_a_cartridge() {
        let archive = TestArchive::create(
            "cps1",
            lgemu_cps::romdb::SF2_LAYOUT
                .files
                .iter()
                .map(|file| file.name),
        );

        assert_eq!(
            inspect_registered_zip_metadata(archive.path()),
            RegisteredArchiveMetadataMatch::UniqueCandidate {
                board_id: ArcadeBoardId::CapcomCps1,
            }
        );
    }

    #[test]
    fn unknown_zip_inventory_has_no_registered_candidate() {
        let archive = TestArchive::create("unknown", ["unregistered-board.bin"]);

        assert_eq!(
            inspect_registered_zip_metadata(archive.path()),
            RegisteredArchiveMetadataMatch::NoCandidate
        );
    }

    #[test]
    fn probe_rejects_non_zip_paths_before_opening_them() {
        assert!(matches!(
            inspect_registered_zip_metadata(Path::new("not-an-arcade-archive.rar")),
            RegisteredArchiveMetadataMatch::Rejected { .. }
        ));
    }

    #[test]
    fn reader_probe_leaves_strict_verification_to_its_caller() {
        let mut bytes = Vec::new();
        {
            let mut archive = ZipWriter::new(Cursor::new(&mut bytes));
            for file in lgemu_cps::romdb::SF2_LAYOUT.files {
                archive
                    .start_file(file.name, FileOptions::default())
                    .expect("start CPS-1 inventory member");
                archive
                    .write_all(b"intentionally unverified member bytes")
                    .expect("write CPS-1 inventory member");
            }
            archive.finish().expect("finish CPS-1 inventory ZIP");
        }
        let archive_bytes = bytes.len() as u64;
        let mut reader = Cursor::new(bytes);

        assert_eq!(
            inspect_registered_zip_metadata_reader(
                Path::new("registered-inventory.zip"),
                &mut reader,
                archive_bytes,
            ),
            RegisteredArchiveMetadataMatch::UniqueCandidate {
                board_id: ArcadeBoardId::CapcomCps1,
            }
        );
    }

    #[test]
    fn multiple_registered_selectors_remain_explicitly_ambiguous() {
        assert_eq!(
            classify_candidates(vec![ArcadeBoardId::LgarcM68kV1, ArcadeBoardId::CapcomCps1]),
            RegisteredArchiveMetadataMatch::Ambiguous {
                board_ids: vec![ArcadeBoardId::LgarcM68kV1, ArcadeBoardId::CapcomCps1],
            }
        );
    }
}
