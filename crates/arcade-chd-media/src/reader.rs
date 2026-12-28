use std::{
    io::BufReader,
    panic::{catch_unwind, AssertUnwindSafe},
};

use chd::Chd;

use crate::{ChdMediaError, ChdMediaResult, ChdVerificationReport};

/// A fully verified CHD whose child and complete parent chain remain pinned.
///
/// Keeping this object alive preserves the same deny-write/delete handles that
/// were used for verification. Reads reuse bounded buffers and re-check the
/// CHD map's per-hunk CRC when one is present.
pub struct VerifiedChd {
    report: ChdVerificationReport,
    decoder: Chd<BufReader<std::fs::File>>,
    compressed: Vec<u8>,
    decoded: Vec<u8>,
}

impl std::fmt::Debug for VerifiedChd {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerifiedChd")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl VerifiedChd {
    pub(crate) fn new(
        report: ChdVerificationReport,
        decoder: Chd<BufReader<std::fs::File>>,
        compressed: Vec<u8>,
        decoded: Vec<u8>,
    ) -> Self {
        Self {
            report,
            decoder,
            compressed,
            decoded,
        }
    }

    pub fn report(&self) -> &ChdVerificationReport {
        &self.report
    }

    pub fn into_report(self) -> ChdVerificationReport {
        self.report
    }

    /// Reads one full hunk, including any format-level padding in the last hunk.
    /// The returned slice is valid until the next mutable operation on this object.
    pub fn read_hunk(&mut self, hunk_index: u32) -> ChdMediaResult<&[u8]> {
        let path = &self.report.canonical_path;
        let expected = self.report.header.hunk_bytes as usize;
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.decoder
                .hunk(hunk_index)?
                .read_hunk_in(&mut self.compressed, &mut self.decoded)
        }))
        .map_err(|_| ChdMediaError::DecoderPanicked {
            path: path.clone(),
            context: format!("reading verified hunk {hunk_index}"),
        })?
        .map_err(|source| ChdMediaError::HunkVerification {
            path: path.clone(),
            hunk: hunk_index,
            source,
        })?;
        if result != expected {
            return Err(ChdMediaError::ShortHunk {
                path: path.clone(),
                hunk: hunk_index,
                actual: result,
                expected,
            });
        }
        Ok(&self.decoded)
    }

    /// Reads from the logical uncompressed address space without exposing CHD padding.
    pub fn read_at(&mut self, offset: u64, output: &mut [u8]) -> ChdMediaResult<usize> {
        let logical_bytes = self.report.header.logical_bytes;
        if offset >= logical_bytes || output.is_empty() {
            return Ok(0);
        }
        let available = logical_bytes - offset;
        let requested = usize::try_from(available.min(output.len() as u64))
            .expect("requested length is bounded by output length");
        let hunk_bytes = u64::from(self.report.header.hunk_bytes);
        let mut position = offset;
        let mut written = 0_usize;
        while written < requested {
            let hunk_index =
                u32::try_from(position / hunk_bytes).map_err(|_| ChdMediaError::InvalidHeader {
                    path: self.report.canonical_path.clone(),
                    reason: "logical read hunk index does not fit in u32".to_string(),
                })?;
            let in_hunk = usize::try_from(position % hunk_bytes)
                .expect("in-hunk offset is bounded by u32 hunk size");
            let remaining = requested - written;
            let chunk = (self.report.header.hunk_bytes as usize - in_hunk).min(remaining);
            let hunk = self.read_hunk(hunk_index)?;
            output[written..written + chunk].copy_from_slice(&hunk[in_hunk..in_hunk + chunk]);
            written += chunk;
            position += chunk as u64;
        }
        Ok(written)
    }
}
