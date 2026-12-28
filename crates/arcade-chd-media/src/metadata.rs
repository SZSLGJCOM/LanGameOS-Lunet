use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha1::Digest as _;

use crate::{
    ChdMediaError, ChdMediaResult, ChdV5Header, ChdVerificationLimits, Sha1Digest,
    CHD_V5_HEADER_BYTES,
};

const METADATA_HEADER_BYTES: u64 = 16;
const METADATA_FLAG_CHECKSUM: u8 = 0x01;

/// Proof that the complete metadata chain and the CHD combined identity were recomputed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChdMetadataProof {
    pub entries: u32,
    pub bytes: u64,
    pub checksummed_entries: u32,
    pub checksummed_bytes: u64,
    pub combined_sha1: Sha1Digest,
}

pub(crate) fn verify_metadata_and_combined<R: Read + Seek>(
    reader: &mut R,
    path: &Path,
    header: &ChdV5Header,
    limits: ChdVerificationLimits,
    verified_raw_sha1: Sha1Digest,
) -> ChdMediaResult<ChdMetadataProof> {
    let mut offset = header.metadata_offset;
    let mut visited = HashSet::new();
    let mut entries = 0_u32;
    let mut bytes = 0_u64;
    let mut checksummed_entries = 0_u32;
    let mut checksummed_bytes = 0_u64;
    let mut hashes = Vec::<[u8; 24]>::new();

    while offset != 0 {
        if !visited.insert(offset) {
            return Err(invalid(path, "metadata chain contains a cycle"));
        }
        entries = entries
            .checked_add(1)
            .ok_or_else(|| invalid(path, "metadata entry count overflowed"))?;
        if entries > limits.max_metadata_entries {
            return Err(ChdMediaError::LimitExceeded {
                path: path.to_path_buf(),
                field: "metadata entry",
                actual: u64::from(entries),
                maximum: u64::from(limits.max_metadata_entries),
            });
        }
        let header_end = offset
            .checked_add(METADATA_HEADER_BYTES)
            .ok_or_else(|| invalid(path, "metadata header offset overflowed"))?;
        if offset < CHD_V5_HEADER_BYTES as u64 || header_end > header.physical_bytes {
            return Err(invalid(
                path,
                "metadata header lies outside the physical file",
            ));
        }

        reader
            .seek(SeekFrom::Start(offset))
            .map_err(|source| ChdMediaError::io("seek to metadata in", path, source))?;
        let mut raw_header = [0_u8; METADATA_HEADER_BYTES as usize];
        reader
            .read_exact(&mut raw_header)
            .map_err(|source| ChdMediaError::io("read metadata header from", path, source))?;
        let tag: [u8; 4] = raw_header[0..4]
            .try_into()
            .expect("fixed metadata tag slice");
        let length_and_flags = u32::from_be_bytes(
            raw_header[4..8]
                .try_into()
                .expect("fixed metadata length slice"),
        );
        let flags = (length_and_flags >> 24) as u8;
        let length = u64::from(length_and_flags & 0x00ff_ffff);
        let next = u64::from_be_bytes(
            raw_header[8..16]
                .try_into()
                .expect("fixed metadata next slice"),
        );
        if flags & !METADATA_FLAG_CHECKSUM != 0 {
            return Err(invalid(
                path,
                format!("metadata uses unsupported flags {flags:#04x}"),
            ));
        }
        let value_end = header_end
            .checked_add(length)
            .ok_or_else(|| invalid(path, "metadata value offset overflowed"))?;
        if value_end > header.physical_bytes {
            return Err(invalid(
                path,
                "metadata value lies outside the physical file",
            ));
        }
        bytes = bytes
            .checked_add(length)
            .ok_or_else(|| invalid(path, "metadata byte count overflowed"))?;
        if bytes > limits.max_metadata_bytes {
            return Err(ChdMediaError::LimitExceeded {
                path: path.to_path_buf(),
                field: "metadata byte",
                actual: bytes,
                maximum: limits.max_metadata_bytes,
            });
        }

        if flags & METADATA_FLAG_CHECKSUM != 0 {
            let length_usize = usize::try_from(length)
                .map_err(|_| invalid(path, "metadata value is too large for this platform"))?;
            let mut value = vec![0_u8; length_usize];
            reader
                .read_exact(&mut value)
                .map_err(|source| ChdMediaError::io("read metadata value from", path, source))?;
            let value_sha1: [u8; 20] = sha1::Sha1::digest(&value).into();
            let mut record = [0_u8; 24];
            record[0..4].copy_from_slice(&tag);
            record[4..24].copy_from_slice(&value_sha1);
            hashes.push(record);
            checksummed_entries = checksummed_entries
                .checked_add(1)
                .ok_or_else(|| invalid(path, "checksummed metadata entry count overflowed"))?;
            checksummed_bytes = checksummed_bytes
                .checked_add(length)
                .ok_or_else(|| invalid(path, "checksummed metadata byte count overflowed"))?;
        }
        offset = next;
    }

    // CHD's combined identity is SHA-1(raw SHA-1 || sorted(tag || SHA-1(value))). Sorting makes
    // the identity independent of physical linked-list order while retaining duplicate records.
    hashes.sort_unstable();
    let mut combined = sha1::Sha1::new();
    combined.update(verified_raw_sha1.as_bytes());
    for record in hashes {
        combined.update(record);
    }
    let combined_sha1 = Sha1Digest::from_bytes(combined.finalize().into());
    if combined_sha1 != header.combined_sha1 {
        return Err(ChdMediaError::CombinedSha1Mismatch {
            path: path.to_path_buf(),
            expected: header.combined_sha1,
            actual: combined_sha1,
        });
    }

    Ok(ChdMetadataProof {
        entries,
        bytes,
        checksummed_entries,
        checksummed_bytes,
        combined_sha1,
    })
}

fn invalid(path: &Path, reason: impl Into<String>) -> ChdMediaError {
    ChdMediaError::InvalidMetadata {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::verify_metadata_and_combined;
    use crate::{ChdV5Header, ChdVerificationLimits, Sha1Digest};

    #[test]
    fn combined_identity_sorts_and_hashes_only_flagged_metadata() {
        let mut bytes = vec![0_u8; 256];
        write_metadata(&mut bytes, 124, b"ZZZZ", 1, b"second", 160);
        write_metadata(&mut bytes, 160, b"AAAA", 1, b"first", 200);
        write_metadata(&mut bytes, 200, b"FREE", 0, b"not-identified", 0);
        let header = fixture_header(
            bytes.len() as u64,
            124,
            "a7a4f886eba0a99c487b4813d00f61c4e57aa636".parse().unwrap(),
        );

        let proof = verify_metadata_and_combined(
            &mut Cursor::new(bytes),
            std::path::Path::new("fixture.chd"),
            &header,
            ChdVerificationLimits::default(),
            Sha1Digest::from_bytes([0x11; 20]),
        )
        .unwrap();

        assert_eq!(proof.entries, 3);
        assert_eq!(proof.checksummed_entries, 2);
        assert_eq!(proof.checksummed_bytes, 11);
    }

    #[test]
    fn metadata_cycles_are_rejected() {
        let mut bytes = vec![0_u8; 192];
        write_metadata(&mut bytes, 124, b"TEST", 1, b"value", 124);
        let header = fixture_header(bytes.len() as u64, 124, Sha1Digest::from_bytes([2; 20]));

        let error = verify_metadata_and_combined(
            &mut Cursor::new(bytes),
            std::path::Path::new("cycle.chd"),
            &header,
            ChdVerificationLimits::default(),
            Sha1Digest::from_bytes([1; 20]),
        )
        .unwrap_err();

        assert!(error.to_string().contains("cycle"));
    }

    fn write_metadata(
        bytes: &mut [u8],
        offset: usize,
        tag: &[u8; 4],
        flags: u8,
        value: &[u8],
        next: u64,
    ) {
        bytes[offset..offset + 4].copy_from_slice(tag);
        let length_and_flags = (u32::from(flags) << 24) | value.len() as u32;
        bytes[offset + 4..offset + 8].copy_from_slice(&length_and_flags.to_be_bytes());
        bytes[offset + 8..offset + 16].copy_from_slice(&next.to_be_bytes());
        bytes[offset + 16..offset + 16 + value.len()].copy_from_slice(value);
    }

    fn fixture_header(
        physical_bytes: u64,
        metadata_offset: u64,
        combined_sha1: Sha1Digest,
    ) -> ChdV5Header {
        ChdV5Header {
            physical_bytes,
            compression: [0; 4],
            logical_bytes: 1,
            map_offset: 0,
            metadata_offset,
            hunk_bytes: 1,
            unit_bytes: 1,
            hunk_count: 1,
            raw_sha1: Sha1Digest::from_bytes([0x11; 20]),
            combined_sha1,
            parent_sha1: None,
        }
    }
}
