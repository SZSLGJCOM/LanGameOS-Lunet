use std::{
    collections::HashSet,
    io::{BufReader, Read, Seek, SeekFrom},
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
};

use chd::{header::Header, Chd};
use serde::{Deserialize, Serialize};
use sha1::Digest as _;

use crate::{
    header::preflight_v5, media_file::open_pinned_chd, metadata::verify_metadata_and_combined,
    reader::VerifiedChd, ChdMediaError, ChdMediaResult, ChdMetadataProof, ChdV5Header,
    ChdVerificationLimits, Sha1Digest, Sha256Digest,
};

const PHYSICAL_HASH_BUFFER_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChdMediaInspection {
    pub canonical_path: PathBuf,
    pub header: ChdV5Header,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChdPhysicalProof {
    pub bytes: u64,
    pub sha256: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChdVerificationReport {
    pub canonical_path: PathBuf,
    pub header: ChdV5Header,
    pub physical: ChdPhysicalProof,
    pub metadata: ChdMetadataProof,
    pub verified_parent_count: usize,
    pub verified_hunks: u32,
    pub verified_decoded_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationPhase {
    PhysicalFile,
    Hunks,
}

impl VerificationPhase {
    const fn label(self) -> &'static str {
        match self {
            Self::PhysicalFile => "physical_file",
            Self::Hunks => "hunks",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationProgress {
    pub phase: VerificationPhase,
    pub completed: u64,
    pub total: u64,
}

/// Reads only the pinned v5 header and bounded map-range preflight.
///
/// This function deliberately does not construct the third-party CHD decoder: decoder creation
/// expands the raw map and is therefore verification work, not a cheap library-intake probe.
/// Callers must use `open_verified_chd_v5*` before treating any CHD as verified board media.
pub fn inspect_chd_v5(
    path: impl AsRef<Path>,
    limits: ChdVerificationLimits,
) -> ChdMediaResult<ChdMediaInspection> {
    let mut media = open_pinned_chd(path.as_ref(), limits)?;
    let header = preflight_v5(
        &mut media.file,
        &media.canonical_path,
        media.physical_bytes,
        limits,
    )?;

    Ok(ChdMediaInspection {
        canonical_path: media.canonical_path,
        header,
    })
}

pub fn verify_chd_v5(
    path: impl AsRef<Path>,
    parent_chain: &[PathBuf],
    limits: ChdVerificationLimits,
) -> ChdMediaResult<ChdVerificationReport> {
    open_verified_chd_v5(path, parent_chain, limits, None).map(VerifiedChd::into_report)
}

pub fn verify_chd_v5_against(
    path: impl AsRef<Path>,
    parent_chain: &[PathBuf],
    limits: ChdVerificationLimits,
    expected: ChdPhysicalProof,
) -> ChdMediaResult<ChdVerificationReport> {
    open_verified_chd_v5(path, parent_chain, limits, Some(expected)).map(VerifiedChd::into_report)
}

pub fn verify_chd_v5_with_control<F>(
    path: impl AsRef<Path>,
    parent_chain: &[PathBuf],
    limits: ChdVerificationLimits,
    expected: Option<ChdPhysicalProof>,
    should_cancel: F,
) -> ChdMediaResult<ChdVerificationReport>
where
    F: FnMut(VerificationProgress) -> bool,
{
    open_verified_chd_v5_with_control(path, parent_chain, limits, expected, should_cancel)
        .map(VerifiedChd::into_report)
}

pub fn open_verified_chd_v5(
    path: impl AsRef<Path>,
    parent_chain: &[PathBuf],
    limits: ChdVerificationLimits,
    expected: Option<ChdPhysicalProof>,
) -> ChdMediaResult<VerifiedChd> {
    open_verified_chd_v5_with_control(path, parent_chain, limits, expected, |_| false)
}

pub fn open_verified_chd_v5_with_control<F>(
    path: impl AsRef<Path>,
    parent_chain: &[PathBuf],
    limits: ChdVerificationLimits,
    expected: Option<ChdPhysicalProof>,
    should_cancel: F,
) -> ChdMediaResult<VerifiedChd>
where
    F: FnMut(VerificationProgress) -> bool,
{
    open_verified_chd_v5_with_admission_and_control(
        path,
        parent_chain,
        limits,
        expected,
        |_| Ok(()),
        should_cancel,
    )
}

/// Opens and preflights the complete pinned chain before admitting expensive verification work.
///
/// `admit` observes the exact canonical paths, physical sizes, decoded sizes and content hashes
/// belonging to the file handles that will be verified. It runs once, after every chain member is
/// pinned and before any physical-file hashing or hunk decoding. This lets a higher-level set
/// resolver reserve an aggregate work budget without a path reopen/replace window.
pub fn open_verified_chd_v5_with_admission_and_control<A, F>(
    path: impl AsRef<Path>,
    parent_chain: &[PathBuf],
    limits: ChdVerificationLimits,
    expected: Option<ChdPhysicalProof>,
    admit: A,
    mut should_cancel: F,
) -> ChdMediaResult<VerifiedChd>
where
    A: FnOnce(&[ChdMediaInspection]) -> Result<(), String>,
    F: FnMut(VerificationProgress) -> bool,
{
    if parent_chain.len() > limits.max_parent_depth {
        return Err(ChdMediaError::ParentChainTooDeep {
            actual: parent_chain.len(),
            maximum: limits.max_parent_depth,
        });
    }

    let mut paths = Vec::with_capacity(parent_chain.len() + 1);
    paths.push(path.as_ref().to_path_buf());
    paths.extend(parent_chain.iter().cloned());

    let mut opened = Vec::with_capacity(paths.len());
    let mut canonical_paths = HashSet::with_capacity(paths.len());
    for path in paths {
        let mut media = open_pinned_chd(&path, limits)?;
        let path_key = canonical_path_key(&media.canonical_path);
        if !canonical_paths.insert(path_key) {
            return Err(ChdMediaError::DuplicateChainPath {
                path: media.canonical_path,
            });
        }
        let header = preflight_v5(
            &mut media.file,
            &media.canonical_path,
            media.physical_bytes,
            limits,
        )?;
        media
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|source| ChdMediaError::io("rewind", &media.canonical_path, source))?;
        opened.push((media, header));
    }

    let inspection = opened
        .iter()
        .map(|(media, header)| ChdMediaInspection {
            canonical_path: media.canonical_path.clone(),
            header: header.clone(),
        })
        .collect::<Vec<_>>();
    admit(&inspection).map_err(|reason| ChdMediaError::AdmissionRejected { reason })?;

    let child_path = opened[0].0.canonical_path.clone();
    let verified_parent_count = opened.len() - 1;
    let mut parent: Option<Box<Chd<BufReader<std::fs::File>>>> = None;
    while let Some((media, preflight)) = opened.pop() {
        match (preflight.parent_sha1, parent.is_some()) {
            (Some(expected), false) => {
                return Err(ChdMediaError::MissingParent {
                    path: media.canonical_path,
                    expected,
                });
            }
            (None, true) => {
                return Err(ChdMediaError::UnexpectedParent {
                    path: media.canonical_path,
                });
            }
            _ => {}
        }

        let decoder_path = media.canonical_path.clone();
        let mut decoder = catch_unwind(AssertUnwindSafe(|| {
            Chd::open(BufReader::new(media.file), parent)
        }))
        .map_err(|_| ChdMediaError::DecoderPanicked {
            path: decoder_path.clone(),
            context: "opening".to_string(),
        })?
        .map_err(|source| ChdMediaError::DecoderOpen {
            path: decoder_path.clone(),
            source,
        })?;
        ensure_decoder_header(&decoder_path, &preflight, decoder.header())?;
        let (physical, metadata, compressed, decoded) = verify_decoder(
            &mut decoder,
            &decoder_path,
            &preflight,
            limits,
            &mut should_cancel,
        )?;

        let is_child = opened.is_empty();
        if !is_child {
            parent = Some(Box::new(decoder));
            continue;
        }

        if let Some(expected) = expected {
            if expected.bytes != physical.bytes {
                return Err(ChdMediaError::PhysicalSizeMismatch {
                    path: decoder_path,
                    expected: expected.bytes,
                    actual: physical.bytes,
                });
            }
            if expected.sha256 != physical.sha256 {
                return Err(ChdMediaError::PhysicalSha256Mismatch {
                    path: decoder_path,
                    expected: expected.sha256,
                    actual: physical.sha256,
                });
            }
        }

        let report = ChdVerificationReport {
            canonical_path: decoder_path,
            header: preflight.clone(),
            physical,
            metadata,
            verified_parent_count,
            verified_hunks: preflight.hunk_count,
            verified_decoded_bytes: preflight.decoded_bytes(),
        };
        return Ok(VerifiedChd::new(report, decoder, compressed, decoded));
    }

    Err(ChdMediaError::InvalidHeader {
        path: child_path,
        reason: "CHD verification opened no child media".to_string(),
    })
}

fn verify_decoder<F>(
    decoder: &mut Chd<BufReader<std::fs::File>>,
    path: &Path,
    header: &ChdV5Header,
    limits: ChdVerificationLimits,
    should_cancel: &mut F,
) -> ChdMediaResult<(ChdPhysicalProof, ChdMetadataProof, Vec<u8>, Vec<u8>)>
where
    F: FnMut(VerificationProgress) -> bool,
{
    let physical = hash_physical_file(decoder.inner(), path, header.physical_bytes, should_cancel)?;
    let hunk_size = header.hunk_bytes as usize;
    let hunk_count = header.hunk_count;
    let mut decoded = vec![0_u8; hunk_size];
    let mut compressed = Vec::new();
    let mut raw_hasher = sha1::Sha1::new();
    for hunk_index in 0..hunk_count {
        cancel_if_requested(
            should_cancel,
            VerificationProgress {
                phase: VerificationPhase::Hunks,
                completed: u64::from(hunk_index),
                total: u64::from(hunk_count),
            },
        )?;
        let result = catch_unwind(AssertUnwindSafe(|| {
            decoder
                .hunk(hunk_index)?
                .read_hunk_in(&mut compressed, &mut decoded)
        }))
        .map_err(|_| ChdMediaError::DecoderPanicked {
            path: path.to_path_buf(),
            context: format!("verifying hunk {hunk_index}"),
        })?
        .map_err(|source| ChdMediaError::HunkVerification {
            path: path.to_path_buf(),
            hunk: hunk_index,
            source,
        })?;
        if result != hunk_size {
            return Err(ChdMediaError::ShortHunk {
                path: path.to_path_buf(),
                hunk: hunk_index,
                actual: result,
                expected: hunk_size,
            });
        }
        // CHD stores complete hunks, but raw_sha1 covers the logical byte stream only. Exclude
        // format padding from the final hunk while still decoding the full hunk so its map CRC is
        // checked by the decoder.
        let logical_offset = u64::from(hunk_index) * u64::from(header.hunk_bytes);
        let logical_in_hunk = usize::try_from(
            (header.logical_bytes - logical_offset).min(u64::from(header.hunk_bytes)),
        )
        .expect("logical CHD hunk bytes fit in the bounded hunk buffer");
        raw_hasher.update(&decoded[..logical_in_hunk]);
    }
    cancel_if_requested(
        should_cancel,
        VerificationProgress {
            phase: VerificationPhase::Hunks,
            completed: u64::from(hunk_count),
            total: u64::from(hunk_count),
        },
    )?;

    let actual_raw_sha1 = Sha1Digest::from_bytes(raw_hasher.finalize().into());
    if actual_raw_sha1 != header.raw_sha1 {
        return Err(ChdMediaError::RawSha1Mismatch {
            path: path.to_path_buf(),
            expected: header.raw_sha1,
            actual: actual_raw_sha1,
        });
    }
    let metadata =
        verify_metadata_and_combined(decoder.inner(), path, header, limits, actual_raw_sha1)?;

    Ok((physical, metadata, compressed, decoded))
}

fn hash_physical_file<F>(
    reader: &mut BufReader<std::fs::File>,
    path: &Path,
    expected_bytes: u64,
    should_cancel: &mut F,
) -> ChdMediaResult<ChdPhysicalProof>
where
    F: FnMut(VerificationProgress) -> bool,
{
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|source| ChdMediaError::io("rewind", path, source))?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0_u8; PHYSICAL_HASH_BUFFER_BYTES];
    let mut bytes = 0_u64;
    loop {
        cancel_if_requested(
            should_cancel,
            VerificationProgress {
                phase: VerificationPhase::PhysicalFile,
                completed: bytes,
                total: expected_bytes,
            },
        )?;
        let read = reader
            .read(&mut buffer)
            .map_err(|source| ChdMediaError::io("hash", path, source))?;
        if read == 0 {
            break;
        }
        bytes = bytes
            .checked_add(read as u64)
            .ok_or_else(|| ChdMediaError::InvalidHeader {
                path: path.to_path_buf(),
                reason: "physical byte counter overflowed u64".to_string(),
            })?;
        if bytes > expected_bytes {
            return Err(ChdMediaError::PhysicalSizeMismatch {
                path: path.to_path_buf(),
                expected: expected_bytes,
                actual: bytes,
            });
        }
        hasher.update(&buffer[..read]);
    }
    if bytes != expected_bytes {
        return Err(ChdMediaError::PhysicalSizeMismatch {
            path: path.to_path_buf(),
            expected: expected_bytes,
            actual: bytes,
        });
    }
    cancel_if_requested(
        should_cancel,
        VerificationProgress {
            phase: VerificationPhase::PhysicalFile,
            completed: bytes,
            total: expected_bytes,
        },
    )?;
    Ok(ChdPhysicalProof {
        bytes,
        sha256: Sha256Digest::from_bytes(hasher.finalize().into()),
    })
}

fn cancel_if_requested<F>(
    should_cancel: &mut F,
    progress: VerificationProgress,
) -> ChdMediaResult<()>
where
    F: FnMut(VerificationProgress) -> bool,
{
    if should_cancel(progress) {
        return Err(ChdMediaError::Cancelled {
            phase: progress.phase.label(),
            completed: progress.completed,
            total: progress.total,
        });
    }
    Ok(())
}

fn ensure_decoder_header(
    path: &Path,
    expected: &ChdV5Header,
    actual: &Header,
) -> ChdMediaResult<()> {
    let Header::V5Header(actual) = actual else {
        return Err(ChdMediaError::UnsupportedVersion {
            path: path.to_path_buf(),
            found: actual.version() as u32,
        });
    };
    let actual_parent = Sha1Digest::from_bytes(actual.parent_sha1);
    let actual_parent = (!actual_parent.is_zero()).then_some(actual_parent);
    if actual.compression != expected.compression
        || actual.logical_bytes != expected.logical_bytes
        || actual.map_offset != expected.map_offset
        || actual.meta_offset != expected.metadata_offset
        || actual.hunk_bytes != expected.hunk_bytes
        || actual.unit_bytes != expected.unit_bytes
        || actual.hunk_count != expected.hunk_count
        || Sha1Digest::from_bytes(actual.raw_sha1) != expected.raw_sha1
        || Sha1Digest::from_bytes(actual.sha1) != expected.combined_sha1
        || actual_parent != expected.parent_sha1
    {
        return Err(ChdMediaError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "decoder header disagrees with bounded preflight".to_string(),
        });
    }
    Ok(())
}

fn canonical_path_key(path: &Path) -> String {
    #[cfg(windows)]
    {
        path.as_os_str().to_string_lossy().to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.as_os_str().to_string_lossy().into_owned()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    struct TestFile(PathBuf);

    impl Drop for TestFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn admission_observes_the_pinned_chain_before_decoder_work() {
        let path = std::env::temp_dir().join(format!(
            "langame-chd-admission-{}-{}.chd",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _cleanup = TestFile(path.clone());
        let mut header = vec![0_u8; crate::CHD_V5_HEADER_BYTES + 4];
        header[0..8].copy_from_slice(b"MComprHD");
        header[8..12].copy_from_slice(&(crate::CHD_V5_HEADER_BYTES as u32).to_be_bytes());
        header[12..16].copy_from_slice(&5_u32.to_be_bytes());
        header[32..40].copy_from_slice(&1_u64.to_be_bytes());
        header[40..48].copy_from_slice(&(crate::CHD_V5_HEADER_BYTES as u64).to_be_bytes());
        header[56..60].copy_from_slice(&1_u32.to_be_bytes());
        header[60..64].copy_from_slice(&1_u32.to_be_bytes());
        header[64] = 1;
        header[84] = 2;
        std::fs::write(&path, header).unwrap();

        let mut admitted = false;
        let error = open_verified_chd_v5_with_admission_and_control(
            &path,
            &[],
            ChdVerificationLimits::default(),
            None,
            |inspection| {
                admitted = true;
                assert_eq!(inspection.len(), 1);
                assert_eq!(inspection[0].header.physical_bytes, 128);
                Err("aggregate budget exhausted".to_string())
            },
            |_| panic!("rejected admission must precede verification progress"),
        )
        .unwrap_err();

        assert!(admitted);
        assert!(matches!(error, ChdMediaError::AdmissionRejected { .. }));
    }

    #[test]
    fn cheap_inspection_stops_before_decoder_map_expansion() {
        let path = std::env::temp_dir().join(format!(
            "langame-chd-header-only-{}-{}.chd",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _cleanup = TestFile(path.clone());
        let mut media = vec![0_u8; crate::CHD_V5_HEADER_BYTES + 16 + 1];
        media[0..8].copy_from_slice(b"MComprHD");
        media[8..12].copy_from_slice(&(crate::CHD_V5_HEADER_BYTES as u32).to_be_bytes());
        media[12..16].copy_from_slice(&5_u32.to_be_bytes());
        media[16..20].copy_from_slice(b"cdlz");
        media[32..40].copy_from_slice(&19_584_u64.to_be_bytes());
        media[40..48].copy_from_slice(&(crate::CHD_V5_HEADER_BYTES as u64).to_be_bytes());
        media[56..60].copy_from_slice(&19_584_u32.to_be_bytes());
        media[60..64].copy_from_slice(&2_448_u32.to_be_bytes());
        media[64..84].fill(1);
        media[84..104].fill(2);
        media[crate::CHD_V5_HEADER_BYTES..crate::CHD_V5_HEADER_BYTES + 4]
            .copy_from_slice(&1_u32.to_be_bytes());
        std::fs::write(&path, media).unwrap();

        let inspection = inspect_chd_v5(&path, ChdVerificationLimits::default())
            .expect("header-only intake must not construct the decoder");

        assert_eq!(inspection.header.hunk_count, 1);
        assert_eq!(
            inspection.header.compression[0],
            u32::from_be_bytes(*b"cdlz")
        );
    }
}
