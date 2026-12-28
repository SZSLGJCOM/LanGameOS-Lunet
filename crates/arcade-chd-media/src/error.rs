use std::{io, path::PathBuf};

use thiserror::Error;

use crate::{Sha1Digest, Sha256Digest};

pub type ChdMediaResult<T> = Result<T, ChdMediaError>;

#[derive(Debug, Error)]
pub enum ChdMediaError {
    #[error("CHD media is supported only on Windows")]
    UnsupportedPlatform,
    #[error("CHD path '{}' was rejected: {reason}", path.display())]
    PathRejected { path: PathBuf, reason: String },
    #[error("cannot {operation} CHD path '{}': {source}", path.display())]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("CHD path '{}' is version {found}; only version 5 is accepted", path.display())]
    UnsupportedVersion { path: PathBuf, found: u32 },
    #[error("CHD v5 header at '{}' is invalid: {reason}", path.display())]
    InvalidHeader { path: PathBuf, reason: String },
    #[error("CHD '{}' exceeds {field} limit: {actual} > {maximum}", path.display())]
    LimitExceeded {
        path: PathBuf,
        field: &'static str,
        actual: u64,
        maximum: u64,
    },
    #[error("CHD parent chain contains {actual} entries; maximum is {maximum}")]
    ParentChainTooDeep { actual: usize, maximum: usize },
    #[error("CHD parent chain repeats the same canonical file '{}'", path.display())]
    DuplicateChainPath { path: PathBuf },
    #[error("CHD verification admission was rejected: {reason}")]
    AdmissionRejected { reason: String },
    #[error("CHD '{}' requires parent SHA-1 {expected}, but the supplied chain ended", path.display())]
    MissingParent { path: PathBuf, expected: Sha1Digest },
    #[error("CHD '{}' declares no parent, but another parent-chain entry was supplied", path.display())]
    UnexpectedParent { path: PathBuf },
    #[error("cannot open CHD structure at '{}': {source}", path.display())]
    DecoderOpen {
        path: PathBuf,
        #[source]
        source: chd::Error,
    },
    #[error("CHD decoder panicked while {context} '{}'; media was rejected", path.display())]
    DecoderPanicked { path: PathBuf, context: String },
    #[error("cannot verify hunk {hunk} in CHD '{}': {source}", path.display())]
    HunkVerification {
        path: PathBuf,
        hunk: u32,
        #[source]
        source: chd::Error,
    },
    #[error("CHD '{}' hunk {hunk} decoded {actual} bytes; expected {expected}", path.display())]
    ShortHunk {
        path: PathBuf,
        hunk: u32,
        actual: usize,
        expected: usize,
    },
    #[error("CHD metadata at '{}' is invalid: {reason}", path.display())]
    InvalidMetadata { path: PathBuf, reason: String },
    #[error("CHD '{}' raw SHA-1 mismatch: header {expected}, decoded {actual}", path.display())]
    RawSha1Mismatch {
        path: PathBuf,
        expected: Sha1Digest,
        actual: Sha1Digest,
    },
    #[error("CHD '{}' combined SHA-1 mismatch: header {expected}, verified {actual}", path.display())]
    CombinedSha1Mismatch {
        path: PathBuf,
        expected: Sha1Digest,
        actual: Sha1Digest,
    },
    #[error("CHD '{}' physical size mismatch: expected {expected}, found {actual}", path.display())]
    PhysicalSizeMismatch {
        path: PathBuf,
        expected: u64,
        actual: u64,
    },
    #[error("CHD '{}' physical SHA-256 mismatch: expected {expected}, found {actual}", path.display())]
    PhysicalSha256Mismatch {
        path: PathBuf,
        expected: Sha256Digest,
        actual: Sha256Digest,
    },
    #[error("CHD verification was cancelled during {phase} after {completed} of {total}")]
    Cancelled {
        phase: &'static str,
        completed: u64,
        total: u64,
    },
}

impl ChdMediaError {
    pub(crate) fn io(operation: &'static str, path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            operation,
            path: path.into(),
            source,
        }
    }
}
