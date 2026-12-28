use std::io::{Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};

use crate::{ChdMediaError, ChdMediaResult, Sha1Digest};

pub const CHD_V5_HEADER_BYTES: usize = 124;
pub const DEFAULT_MAX_CHD_FILE_BYTES: u64 = 512 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_LOGICAL_BYTES: u64 = 2 * 1024 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_DECODED_BYTES: u64 = 2 * 1024 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_HUNK_BYTES: u32 = 16 * 1024 * 1024;
pub const DEFAULT_MAX_HUNKS: u32 = 8 * 1024 * 1024;
pub const DEFAULT_MAX_MAP_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_MAX_METADATA_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_MAX_METADATA_ENTRIES: u32 = 4_096;
pub const DEFAULT_MAX_PARENT_DEPTH: usize = 8;

const CHD_MAGIC: &[u8; 8] = b"MComprHD";
const CHD_V5_UNCOMPRESSED_MAP_ENTRY_BYTES: u64 = 4;
const CHD_V5_COMPRESSED_MAP_HEADER_BYTES: u64 = 16;
const CHD_V5_COMPRESSED_MAP_MAX_BYTES_PER_HUNK: u64 = 8;
const CHD_V5_COMPRESSED_MAP_TREE_ALLOWANCE_BYTES: u64 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChdVerificationLimits {
    pub max_file_bytes: u64,
    pub max_logical_bytes: u64,
    pub max_decoded_bytes: u64,
    pub max_hunk_bytes: u32,
    pub max_hunks: u32,
    pub max_map_bytes: u64,
    pub max_metadata_bytes: u64,
    pub max_metadata_entries: u32,
    pub max_parent_depth: usize,
}

impl Default for ChdVerificationLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_CHD_FILE_BYTES,
            max_logical_bytes: DEFAULT_MAX_LOGICAL_BYTES,
            max_decoded_bytes: DEFAULT_MAX_DECODED_BYTES,
            max_hunk_bytes: DEFAULT_MAX_HUNK_BYTES,
            max_hunks: DEFAULT_MAX_HUNKS,
            max_map_bytes: DEFAULT_MAX_MAP_BYTES,
            max_metadata_bytes: DEFAULT_MAX_METADATA_BYTES,
            max_metadata_entries: DEFAULT_MAX_METADATA_ENTRIES,
            max_parent_depth: DEFAULT_MAX_PARENT_DEPTH,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChdV5Header {
    pub physical_bytes: u64,
    pub compression: [u32; 4],
    pub logical_bytes: u64,
    pub map_offset: u64,
    pub metadata_offset: u64,
    pub hunk_bytes: u32,
    pub unit_bytes: u32,
    pub hunk_count: u32,
    pub raw_sha1: Sha1Digest,
    pub combined_sha1: Sha1Digest,
    pub parent_sha1: Option<Sha1Digest>,
}

impl ChdV5Header {
    pub fn decoded_bytes(&self) -> u64 {
        u64::from(self.hunk_count) * u64::from(self.hunk_bytes)
    }
}

pub(crate) fn preflight_v5<R: Read + Seek>(
    reader: &mut R,
    path: &std::path::Path,
    physical_bytes: u64,
    limits: ChdVerificationLimits,
) -> ChdMediaResult<ChdV5Header> {
    enforce_limit(path, "physical byte", physical_bytes, limits.max_file_bytes)?;
    if physical_bytes < CHD_V5_HEADER_BYTES as u64 {
        return Err(invalid_header(
            path,
            "file is shorter than the 124-byte v5 header",
        ));
    }

    reader
        .seek(SeekFrom::Start(0))
        .map_err(|source| ChdMediaError::io("seek", path, source))?;
    let mut bytes = [0_u8; CHD_V5_HEADER_BYTES];
    reader
        .read_exact(&mut bytes)
        .map_err(|source| ChdMediaError::io("read header from", path, source))?;

    if &bytes[0..8] != CHD_MAGIC {
        return Err(invalid_header(path, "magic is not MComprHD"));
    }
    let header_bytes = be_u32(&bytes, 8);
    if header_bytes != CHD_V5_HEADER_BYTES as u32 {
        return Err(invalid_header(
            path,
            format!("header length is {header_bytes}, expected {CHD_V5_HEADER_BYTES}"),
        ));
    }
    let version = be_u32(&bytes, 12);
    if version != 5 {
        return Err(ChdMediaError::UnsupportedVersion {
            path: path.to_path_buf(),
            found: version,
        });
    }

    let compression = [
        be_u32(&bytes, 16),
        be_u32(&bytes, 20),
        be_u32(&bytes, 24),
        be_u32(&bytes, 28),
    ];
    let logical_bytes = be_u64(&bytes, 32);
    let map_offset = be_u64(&bytes, 40);
    let metadata_offset = be_u64(&bytes, 48);
    let hunk_bytes = be_u32(&bytes, 56);
    let unit_bytes = be_u32(&bytes, 60);
    let raw_sha1 = Sha1Digest::from_bytes(digest_at::<20>(&bytes, 64));
    let combined_sha1 = Sha1Digest::from_bytes(digest_at::<20>(&bytes, 84));
    let parent = Sha1Digest::from_bytes(digest_at::<20>(&bytes, 104));

    if logical_bytes == 0 {
        return Err(invalid_header(path, "logical byte length is zero"));
    }
    enforce_limit(
        path,
        "logical byte",
        logical_bytes,
        limits.max_logical_bytes,
    )?;
    if hunk_bytes == 0 {
        return Err(invalid_header(path, "hunk byte length is zero"));
    }
    enforce_limit(
        path,
        "hunk byte",
        u64::from(hunk_bytes),
        u64::from(limits.max_hunk_bytes),
    )?;
    if unit_bytes == 0 || unit_bytes > hunk_bytes || !hunk_bytes.is_multiple_of(unit_bytes) {
        return Err(invalid_header(
            path,
            format!(
                "unit size {unit_bytes} must be non-zero, no larger than hunk size {hunk_bytes}, and divide it exactly"
            ),
        ));
    }

    let hunk_count_u64 = logical_bytes.div_ceil(u64::from(hunk_bytes));
    enforce_limit(
        path,
        "hunk count",
        hunk_count_u64,
        u64::from(limits.max_hunks),
    )?;
    let hunk_count = u32::try_from(hunk_count_u64)
        .map_err(|_| invalid_header(path, "hunk count does not fit in u32"))?;
    let decoded_bytes = hunk_count_u64
        .checked_mul(u64::from(hunk_bytes))
        .ok_or_else(|| invalid_header(path, "decoded byte length overflowed u64"))?;
    enforce_limit(
        path,
        "decoded byte",
        decoded_bytes,
        limits.max_decoded_bytes,
    )?;

    let mut found_empty_codec_slot = false;
    for codec in compression {
        if codec == 0 {
            found_empty_codec_slot = true;
        } else if found_empty_codec_slot {
            return Err(invalid_header(
                path,
                "v5 compression codecs must form a contiguous non-zero prefix",
            ));
        }
    }
    let is_uncompressed = compression[0] == 0;
    if !(CHD_V5_HEADER_BYTES as u64..physical_bytes).contains(&map_offset) {
        return Err(invalid_header(
            path,
            format!("v5 map offset {map_offset} is outside the file"),
        ));
    }
    if metadata_offset != 0
        && !(CHD_V5_HEADER_BYTES as u64..physical_bytes).contains(&metadata_offset)
    {
        return Err(invalid_header(
            path,
            format!("metadata offset {metadata_offset} is outside the file"),
        ));
    }
    if is_uncompressed {
        preflight_uncompressed_map(path, physical_bytes, map_offset, hunk_count, limits)?;
    } else {
        preflight_compressed_map(reader, path, physical_bytes, map_offset, hunk_count, limits)?;
    }
    if raw_sha1.is_zero() {
        return Err(invalid_header(path, "raw-data SHA-1 is zero"));
    }
    if combined_sha1.is_zero() {
        return Err(invalid_header(path, "combined SHA-1 is zero"));
    }

    Ok(ChdV5Header {
        physical_bytes,
        compression,
        logical_bytes,
        map_offset,
        metadata_offset,
        hunk_bytes,
        unit_bytes,
        hunk_count,
        raw_sha1,
        combined_sha1,
        parent_sha1: (!parent.is_zero()).then_some(parent),
    })
}

fn preflight_uncompressed_map(
    path: &std::path::Path,
    physical_bytes: u64,
    map_offset: u64,
    hunk_count: u32,
    limits: ChdVerificationLimits,
) -> ChdMediaResult<()> {
    let map_bytes = u64::from(hunk_count)
        .checked_mul(CHD_V5_UNCOMPRESSED_MAP_ENTRY_BYTES)
        .ok_or_else(|| invalid_header(path, "uncompressed map length overflowed u64"))?;
    enforce_limit(
        path,
        "uncompressed map byte",
        map_bytes,
        limits.max_map_bytes,
    )?;
    let map_end = map_offset
        .checked_add(map_bytes)
        .ok_or_else(|| invalid_header(path, "uncompressed map end offset overflowed u64"))?;
    if map_end > physical_bytes {
        return Err(invalid_header(
            path,
            "uncompressed map data lies outside the physical file",
        ));
    }
    Ok(())
}

fn preflight_compressed_map<R: Read + Seek>(
    reader: &mut R,
    path: &std::path::Path,
    physical_bytes: u64,
    map_offset: u64,
    hunk_count: u32,
    limits: ChdVerificationLimits,
) -> ChdMediaResult<()> {
    let map_data_offset = map_offset
        .checked_add(CHD_V5_COMPRESSED_MAP_HEADER_BYTES)
        .ok_or_else(|| invalid_header(path, "compressed map header offset overflowed u64"))?;
    if map_data_offset > physical_bytes {
        return Err(invalid_header(
            path,
            "compressed map header lies outside the physical file",
        ));
    }

    reader
        .seek(SeekFrom::Start(map_offset))
        .map_err(|source| ChdMediaError::io("seek to compressed map in", path, source))?;
    let mut map_header = [0_u8; CHD_V5_COMPRESSED_MAP_HEADER_BYTES as usize];
    reader
        .read_exact(&mut map_header)
        .map_err(|source| ChdMediaError::io("read compressed map header from", path, source))?;
    let map_bytes = u64::from(be_u32(&map_header, 0));
    enforce_limit(path, "compressed map byte", map_bytes, limits.max_map_bytes)?;

    // MAME's v5 map encoding needs at most 60 bits per hunk. Rounding that to eight bytes per
    // hunk plus a fixed Huffman-tree allowance is deliberately conservative while preventing a
    // tiny logical image from claiming a multi-gigabyte decoder input buffer.
    let hunk_bound = u64::from(hunk_count)
        .checked_mul(CHD_V5_COMPRESSED_MAP_MAX_BYTES_PER_HUNK)
        .and_then(|bytes| bytes.checked_add(CHD_V5_COMPRESSED_MAP_TREE_ALLOWANCE_BYTES))
        .ok_or_else(|| invalid_header(path, "compressed map hunk bound overflowed u64"))?;
    if map_bytes > hunk_bound {
        return Err(invalid_header(
            path,
            format!(
                "compressed map length {map_bytes} exceeds the {hunk_bound}-byte bound for {hunk_count} hunks"
            ),
        ));
    }

    let map_end = map_data_offset
        .checked_add(map_bytes)
        .ok_or_else(|| invalid_header(path, "compressed map end offset overflowed u64"))?;
    if map_end > physical_bytes {
        return Err(invalid_header(
            path,
            "compressed map data lies outside the physical file",
        ));
    }
    Ok(())
}

fn enforce_limit(
    path: &std::path::Path,
    field: &'static str,
    actual: u64,
    maximum: u64,
) -> ChdMediaResult<()> {
    if actual > maximum {
        return Err(ChdMediaError::LimitExceeded {
            path: path.to_path_buf(),
            field,
            actual,
            maximum,
        });
    }
    Ok(())
}

fn invalid_header(path: &std::path::Path, reason: impl Into<String>) -> ChdMediaError {
    ChdMediaError::InvalidHeader {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

fn be_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("fixed header slice"),
    )
}

fn be_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("fixed header slice"),
    )
}

fn digest_at<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    bytes[offset..offset + N]
        .try_into()
        .expect("fixed header digest slice")
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{
        preflight_v5, ChdVerificationLimits, CHD_V5_COMPRESSED_MAP_HEADER_BYTES,
        CHD_V5_HEADER_BYTES,
    };
    use crate::ChdMediaError;

    fn valid_header() -> Vec<u8> {
        let mut bytes =
            vec![0_u8; CHD_V5_HEADER_BYTES + CHD_V5_COMPRESSED_MAP_HEADER_BYTES as usize + 1];
        bytes[0..8].copy_from_slice(b"MComprHD");
        bytes[8..12].copy_from_slice(&(CHD_V5_HEADER_BYTES as u32).to_be_bytes());
        bytes[12..16].copy_from_slice(&5_u32.to_be_bytes());
        bytes[16..20].copy_from_slice(b"cdlz");
        bytes[32..40].copy_from_slice(&19_584_u64.to_be_bytes());
        bytes[40..48].copy_from_slice(&124_u64.to_be_bytes());
        bytes[56..60].copy_from_slice(&19_584_u32.to_be_bytes());
        bytes[60..64].copy_from_slice(&2_448_u32.to_be_bytes());
        bytes[64..84].fill(1);
        bytes[84..104].fill(2);
        bytes[CHD_V5_HEADER_BYTES..CHD_V5_HEADER_BYTES + 4].copy_from_slice(&1_u32.to_be_bytes());
        bytes
    }

    fn valid_uncompressed_header(hunk_count: u32) -> Vec<u8> {
        let logical_bytes = u64::from(hunk_count) * 19_584;
        let map_bytes = usize::try_from(hunk_count).unwrap() * 4;
        let mut bytes = vec![0_u8; CHD_V5_HEADER_BYTES + map_bytes];
        bytes[0..8].copy_from_slice(b"MComprHD");
        bytes[8..12].copy_from_slice(&(CHD_V5_HEADER_BYTES as u32).to_be_bytes());
        bytes[12..16].copy_from_slice(&5_u32.to_be_bytes());
        bytes[32..40].copy_from_slice(&logical_bytes.to_be_bytes());
        bytes[40..48].copy_from_slice(&(CHD_V5_HEADER_BYTES as u64).to_be_bytes());
        bytes[56..60].copy_from_slice(&19_584_u32.to_be_bytes());
        bytes[60..64].copy_from_slice(&2_448_u32.to_be_bytes());
        bytes[64..84].fill(1);
        bytes[84..104].fill(2);
        bytes
    }

    #[test]
    fn preflight_parses_v5_before_map_allocation() {
        let bytes = valid_header();
        let physical_bytes = bytes.len() as u64;
        let header = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("fixture.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect("valid header");
        assert_eq!(header.hunk_count, 1);
        assert_eq!(header.unit_bytes, 2_448);
        assert!(header.parent_sha1.is_none());
    }

    #[test]
    fn preflight_rejects_hunk_count_before_decoder_open() {
        let bytes = valid_header();
        let physical_bytes = bytes.len() as u64;
        let limits = ChdVerificationLimits {
            max_hunks: 0,
            ..ChdVerificationLimits::default()
        };
        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("fixture.chd"),
            physical_bytes,
            limits,
        )
        .expect_err("hunk count must be bounded");
        assert!(matches!(
            error,
            ChdMediaError::LimitExceeded {
                field: "hunk count",
                ..
            }
        ));
    }

    #[test]
    fn preflight_rejects_compressed_map_allocation_above_limit() {
        let mut bytes = valid_header();
        bytes[CHD_V5_HEADER_BYTES..CHD_V5_HEADER_BYTES + 4]
            .copy_from_slice(&u32::MAX.to_be_bytes());
        let physical_bytes = bytes.len() as u64;
        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("oversized-map.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect_err("compressed map input allocation must be bounded");

        assert!(matches!(
            error,
            ChdMediaError::LimitExceeded {
                field: "compressed map byte",
                actual,
                ..
            } if actual == u64::from(u32::MAX)
        ));
    }

    #[test]
    fn preflight_rejects_compressed_map_beyond_file() {
        let mut bytes = valid_header();
        bytes[CHD_V5_HEADER_BYTES..CHD_V5_HEADER_BYTES + 4].copy_from_slice(&2_u32.to_be_bytes());
        let physical_bytes = bytes.len() as u64;
        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("truncated-map.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect_err("compressed map must fit inside the pinned file");

        assert!(matches!(&error, ChdMediaError::InvalidHeader { .. }));
        assert!(error.to_string().contains("map data lies outside"));
    }

    #[test]
    fn preflight_relates_compressed_map_size_to_hunk_count() {
        let mut bytes = valid_header();
        let excessive_map_bytes = 25_u32;
        bytes[CHD_V5_HEADER_BYTES..CHD_V5_HEADER_BYTES + 4]
            .copy_from_slice(&excessive_map_bytes.to_be_bytes());
        bytes.resize(
            CHD_V5_HEADER_BYTES
                + CHD_V5_COMPRESSED_MAP_HEADER_BYTES as usize
                + excessive_map_bytes as usize,
            0,
        );
        let physical_bytes = bytes.len() as u64;
        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("disproportionate-map.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect_err("one hunk cannot justify an arbitrary map allocation");

        assert!(matches!(&error, ChdMediaError::InvalidHeader { .. }));
        assert!(error.to_string().contains("bound for 1 hunks"));
    }

    #[test]
    fn preflight_accepts_bounded_uncompressed_v5_map() {
        let bytes = valid_uncompressed_header(2);
        let physical_bytes = bytes.len() as u64;

        let header = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("uncompressed.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect("a canonical four-byte-per-hunk map is valid");

        assert_eq!(header.compression, [0; 4]);
        assert_eq!(header.map_offset, CHD_V5_HEADER_BYTES as u64);
        assert_eq!(header.hunk_count, 2);
    }

    #[test]
    fn preflight_rejects_uncompressed_map_beyond_file() {
        let mut bytes = valid_uncompressed_header(2);
        bytes.truncate(bytes.len() - 1);
        let physical_bytes = bytes.len() as u64;

        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("truncated-uncompressed-map.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect_err("the complete fixed-width map must fit inside the file");

        assert!(matches!(&error, ChdMediaError::InvalidHeader { .. }));
        assert!(error.to_string().contains("uncompressed map data"));
    }

    #[test]
    fn preflight_bounds_uncompressed_map_before_decoder_open() {
        let bytes = valid_uncompressed_header(2);
        let physical_bytes = bytes.len() as u64;
        let limits = ChdVerificationLimits {
            max_map_bytes: 7,
            ..ChdVerificationLimits::default()
        };

        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("oversized-uncompressed-map.chd"),
            physical_bytes,
            limits,
        )
        .expect_err("uncompressed map allocation must be bounded");

        assert!(matches!(
            error,
            ChdMediaError::LimitExceeded {
                field: "uncompressed map byte",
                actual: 8,
                maximum: 7,
                ..
            }
        ));
    }

    #[test]
    fn preflight_rejects_mixed_uncompressed_codec_table() {
        let mut bytes = valid_uncompressed_header(1);
        bytes[20..24].copy_from_slice(b"cdlz");
        let physical_bytes = bytes.len() as u64;

        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("mixed-codecs.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect_err("codec zero in slot zero must identify a fully uncompressed table");

        assert!(matches!(&error, ChdMediaError::InvalidHeader { .. }));
        assert!(error.to_string().contains("contiguous non-zero prefix"));
    }

    #[test]
    fn preflight_rejects_nonzero_codec_after_an_empty_compressed_slot() {
        let mut bytes = valid_header();
        bytes[24..28].copy_from_slice(b"cdzs");
        let physical_bytes = bytes.len() as u64;

        let error = preflight_v5(
            &mut Cursor::new(bytes),
            std::path::Path::new("codec-gap.chd"),
            physical_bytes,
            ChdVerificationLimits::default(),
        )
        .expect_err("compression codec slots must be a dense prefix");

        assert!(matches!(&error, ChdMediaError::InvalidHeader { .. }));
        assert!(error.to_string().contains("contiguous non-zero prefix"));
    }
}
