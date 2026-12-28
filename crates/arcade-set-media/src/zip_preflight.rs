//! Allocation-safe ZIP footer admission shared by Arcade media loaders.
//!
//! `zip` 0.6 allocates its entry table while constructing `ZipArchive`, before callers can inspect
//! `ZipArchive::len`. A hostile ZIP64 footer can therefore bypass a post-construction entry limit.
//! This module reads only the bounded end records, rejects non-canonical/multi-disk layouts, and
//! enforces the caller's entry limit before the third-party parser receives the reader.

use std::io::{Read, Seek, SeekFrom};

const CLASSIC_EOCD_SIGNATURE: u32 = 0x0605_4b50;
const ZIP64_EOCD_SIGNATURE: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const CLASSIC_EOCD_BYTES: usize = 22;
const ZIP64_LOCATOR_BYTES: u64 = 20;
const ZIP64_EOCD_FIXED_BYTES: usize = 56;
const ZIP64_EOCD_MIN_RECORD_BYTES: u64 = 44;
const MAX_ZIP_COMMENT_BYTES: u64 = u16::MAX as u64;
const MIN_CENTRAL_DIRECTORY_ENTRY_BYTES: u64 = 46;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipArchivePreflight {
    entries: usize,
    central_directory_offset: u64,
    central_directory_bytes: u64,
    uses_zip64: bool,
}

impl ZipArchivePreflight {
    pub const fn entries(self) -> usize {
        self.entries
    }

    pub const fn central_directory_offset(self) -> u64 {
        self.central_directory_offset
    }

    pub const fn central_directory_bytes(self) -> u64 {
        self.central_directory_bytes
    }

    pub const fn uses_zip64(self) -> bool {
        self.uses_zip64
    }
}

#[derive(Debug, Clone, Copy)]
struct ClassicFooter {
    disk_number: u16,
    central_directory_disk: u16,
    entries_on_disk: u16,
    entries: u16,
    central_directory_bytes: u32,
    central_directory_offset: u32,
}

#[derive(Debug, Clone, Copy)]
struct Zip64Footer {
    disk_number: u32,
    central_directory_disk: u32,
    entries_on_disk: u64,
    entries: u64,
    central_directory_bytes: u64,
    central_directory_offset: u64,
}

/// Verifies the allocation-controlling ZIP footer facts before `zip::ZipArchive::new`.
///
/// Successful admission rewinds `reader` to offset zero. The accepted format is deliberately
/// canonical: one disk, no prepended archive prefix, no bytes between the central directory and
/// its end record, and no trailing bytes after the EOCD comment. The reader's backing bytes must
/// remain immutable until the caller finishes constructing and using `zip::ZipArchive`; product
/// file paths satisfy this by retaining [`crate::open_pinned_media_file`]'s exact handle.
pub fn preflight_zip_archive<R: Read + Seek>(
    reader: &mut R,
    expected_archive_bytes: u64,
    max_entries: usize,
) -> Result<ZipArchivePreflight, String> {
    let actual_archive_bytes = reader
        .seek(SeekFrom::End(0))
        .map_err(|error| format!("seeking to the ZIP end failed: {error}"))?;
    if actual_archive_bytes != expected_archive_bytes {
        return Err(format!(
            "ZIP reader length is {actual_archive_bytes} bytes; caller declared {expected_archive_bytes}"
        ));
    }
    if actual_archive_bytes < CLASSIC_EOCD_BYTES as u64 {
        return Err("ZIP is too short to contain an end-of-central-directory record".to_string());
    }

    let (eocd_offset, classic) = read_classic_footer(reader, actual_archive_bytes)?;
    let locator = read_zip64_locator_if_present(reader, eocd_offset)?;
    let (entries, central_directory_offset, central_directory_bytes, directory_end, uses_zip64) =
        match locator {
            Some((zip64_offset, locator_disk, total_disks)) => {
                if locator_disk != 0 || total_disks != 1 {
                    return Err("multi-disk ZIP64 media is not supported".to_string());
                }
                let zip64 = read_zip64_footer(reader, zip64_offset, eocd_offset)?;
                validate_zip64_against_classic(classic, zip64)?;
                if zip64.disk_number != 0
                    || zip64.central_directory_disk != 0
                    || zip64.entries_on_disk != zip64.entries
                {
                    return Err("multi-disk ZIP64 media is not supported".to_string());
                }
                (
                    zip64.entries,
                    zip64.central_directory_offset,
                    zip64.central_directory_bytes,
                    zip64_offset,
                    true,
                )
            }
            None => {
                if classic_uses_zip64_sentinel(classic) {
                    return Err("ZIP64 sentinel is present without a ZIP64 locator".to_string());
                }
                if classic.disk_number != 0
                    || classic.central_directory_disk != 0
                    || classic.entries_on_disk != classic.entries
                {
                    return Err("multi-disk ZIP media is not supported".to_string());
                }
                (
                    u64::from(classic.entries),
                    u64::from(classic.central_directory_offset),
                    u64::from(classic.central_directory_bytes),
                    eocd_offset,
                    false,
                )
            }
        };

    let entries_usize = usize::try_from(entries)
        .map_err(|_| "ZIP entry count does not fit this process".to_string())?;
    if entries_usize > max_entries {
        return Err(format!(
            "ZIP declares {entries} entries; pre-parser limit is {max_entries}"
        ));
    }
    let minimum_directory_bytes = entries
        .checked_mul(MIN_CENTRAL_DIRECTORY_ENTRY_BYTES)
        .ok_or_else(|| "ZIP central-directory minimum size overflowed".to_string())?;
    if central_directory_bytes < minimum_directory_bytes {
        return Err(format!(
            "ZIP central directory is {central_directory_bytes} bytes for {entries} entries"
        ));
    }
    let actual_directory_end = central_directory_offset
        .checked_add(central_directory_bytes)
        .ok_or_else(|| "ZIP central-directory range overflowed".to_string())?;
    if actual_directory_end != directory_end {
        return Err(
            "ZIP central directory is not immediately followed by its canonical end record"
                .to_string(),
        );
    }

    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| format!("rewinding admitted ZIP failed: {error}"))?;
    Ok(ZipArchivePreflight {
        entries: entries_usize,
        central_directory_offset,
        central_directory_bytes,
        uses_zip64,
    })
}

fn read_classic_footer<R: Read + Seek>(
    reader: &mut R,
    archive_bytes: u64,
) -> Result<(u64, ClassicFooter), String> {
    let window_bytes = archive_bytes.min(
        (CLASSIC_EOCD_BYTES as u64)
            .checked_add(MAX_ZIP_COMMENT_BYTES)
            .expect("fixed ZIP footer bound cannot overflow"),
    );
    let window_start = archive_bytes - window_bytes;
    let window_len = usize::try_from(window_bytes)
        .map_err(|_| "ZIP footer window does not fit this process".to_string())?;
    let mut tail = Vec::new();
    tail.try_reserve_exact(window_len)
        .map_err(|error| format!("reserving the bounded ZIP footer window failed: {error}"))?;
    tail.resize(window_len, 0);
    reader
        .seek(SeekFrom::Start(window_start))
        .and_then(|_| reader.read_exact(&mut tail))
        .map_err(|error| format!("reading the bounded ZIP footer window failed: {error}"))?;

    // `zip` scans backwards and selects the first EOCD signature it encounters. Admission must
    // make the same choice: skipping a later non-terminal candidate would let preflight validate
    // an earlier low-count record while the parser consumes attacker-controlled count fields from
    // the later record and allocates before callers can compare `ZipArchive::len()`.
    for index in (0..=tail.len() - CLASSIC_EOCD_BYTES).rev() {
        if read_u32(&tail, index)? != CLASSIC_EOCD_SIGNATURE {
            continue;
        }
        if tail.len() - index < CLASSIC_EOCD_BYTES {
            return Err(
                "parser-selected ZIP end-of-central-directory record is truncated".to_string(),
            );
        }
        let comment_bytes = usize::from(read_u16(&tail, index + 20)?);
        let record_end = index
            .checked_add(CLASSIC_EOCD_BYTES)
            .and_then(|end| end.checked_add(comment_bytes))
            .ok_or_else(|| "ZIP EOCD comment range overflowed".to_string())?;
        if record_end != tail.len() {
            return Err(
                "parser-selected ZIP end-of-central-directory record is not at the physical end"
                    .to_string(),
            );
        }
        let footer = ClassicFooter {
            disk_number: read_u16(&tail, index + 4)?,
            central_directory_disk: read_u16(&tail, index + 6)?,
            entries_on_disk: read_u16(&tail, index + 8)?,
            entries: read_u16(&tail, index + 10)?,
            central_directory_bytes: read_u32(&tail, index + 12)?,
            central_directory_offset: read_u32(&tail, index + 16)?,
        };
        let absolute = window_start
            .checked_add(index as u64)
            .ok_or_else(|| "ZIP EOCD offset overflowed".to_string())?;
        return Ok((absolute, footer));
    }
    Err("ZIP end-of-central-directory record was not found at the physical end".to_string())
}

fn read_zip64_locator_if_present<R: Read + Seek>(
    reader: &mut R,
    eocd_offset: u64,
) -> Result<Option<(u64, u32, u32)>, String> {
    if eocd_offset < ZIP64_LOCATOR_BYTES {
        return Ok(None);
    }
    let locator_offset = eocd_offset - ZIP64_LOCATOR_BYTES;
    let mut locator = [0_u8; ZIP64_LOCATOR_BYTES as usize];
    read_exact_at(reader, locator_offset, &mut locator, "ZIP64 locator")?;
    if read_u32(&locator, 0)? != ZIP64_LOCATOR_SIGNATURE {
        return Ok(None);
    }
    Ok(Some((
        read_u64(&locator, 8)?,
        read_u32(&locator, 4)?,
        read_u32(&locator, 16)?,
    )))
}

fn read_zip64_footer<R: Read + Seek>(
    reader: &mut R,
    zip64_offset: u64,
    classic_eocd_offset: u64,
) -> Result<Zip64Footer, String> {
    let locator_offset = classic_eocd_offset
        .checked_sub(ZIP64_LOCATOR_BYTES)
        .ok_or_else(|| "ZIP64 locator offset underflowed".to_string())?;
    let fixed_end = zip64_offset
        .checked_add(ZIP64_EOCD_FIXED_BYTES as u64)
        .ok_or_else(|| "ZIP64 EOCD fixed range overflowed".to_string())?;
    if fixed_end > locator_offset {
        return Err("ZIP64 EOCD overlaps its locator".to_string());
    }
    let mut record = [0_u8; ZIP64_EOCD_FIXED_BYTES];
    read_exact_at(reader, zip64_offset, &mut record, "ZIP64 EOCD")?;
    if read_u32(&record, 0)? != ZIP64_EOCD_SIGNATURE {
        return Err("ZIP64 locator does not identify a ZIP64 EOCD record".to_string());
    }
    let record_bytes = read_u64(&record, 4)?;
    if record_bytes < ZIP64_EOCD_MIN_RECORD_BYTES {
        return Err("ZIP64 EOCD record is shorter than its fixed fields".to_string());
    }
    let record_end = zip64_offset
        .checked_add(12)
        .and_then(|offset| offset.checked_add(record_bytes))
        .ok_or_else(|| "ZIP64 EOCD range overflowed".to_string())?;
    if record_end != locator_offset {
        return Err("ZIP64 EOCD is not immediately followed by its locator".to_string());
    }
    Ok(Zip64Footer {
        disk_number: read_u32(&record, 16)?,
        central_directory_disk: read_u32(&record, 20)?,
        entries_on_disk: read_u64(&record, 24)?,
        entries: read_u64(&record, 32)?,
        central_directory_bytes: read_u64(&record, 40)?,
        central_directory_offset: read_u64(&record, 48)?,
    })
}

fn validate_zip64_against_classic(
    classic: ClassicFooter,
    zip64: Zip64Footer,
) -> Result<(), String> {
    validate_zip64_u16(classic.disk_number, zip64.disk_number, "disk number")?;
    validate_zip64_u16(
        classic.central_directory_disk,
        zip64.central_directory_disk,
        "central-directory disk",
    )?;
    validate_zip64_u16(
        classic.entries_on_disk,
        zip64.entries_on_disk,
        "entries on disk",
    )?;
    validate_zip64_u16(classic.entries, zip64.entries, "entry count")?;
    validate_zip64_u32(
        classic.central_directory_bytes,
        zip64.central_directory_bytes,
        "central-directory size",
    )?;
    validate_zip64_u32(
        classic.central_directory_offset,
        zip64.central_directory_offset,
        "central-directory offset",
    )
}

fn validate_zip64_u16(classic: u16, zip64: impl Into<u64>, label: &str) -> Result<(), String> {
    if classic != u16::MAX && u64::from(classic) != zip64.into() {
        return Err(format!("classic and ZIP64 {label} fields disagree"));
    }
    Ok(())
}

fn validate_zip64_u32(classic: u32, zip64: u64, label: &str) -> Result<(), String> {
    if classic != u32::MAX && u64::from(classic) != zip64 {
        return Err(format!("classic and ZIP64 {label} fields disagree"));
    }
    Ok(())
}

const fn classic_uses_zip64_sentinel(footer: ClassicFooter) -> bool {
    footer.disk_number == u16::MAX
        || footer.central_directory_disk == u16::MAX
        || footer.entries_on_disk == u16::MAX
        || footer.entries == u16::MAX
        || footer.central_directory_bytes == u32::MAX
        || footer.central_directory_offset == u32::MAX
}

fn read_exact_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    output: &mut [u8],
    label: &str,
) -> Result<(), String> {
    reader
        .seek(SeekFrom::Start(offset))
        .and_then(|_| reader.read_exact(output))
        .map_err(|error| format!("reading {label} failed: {error}"))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let value = bytes
        .get(offset..offset.saturating_add(2))
        .and_then(|value| value.try_into().ok())
        .ok_or_else(|| "ZIP footer u16 field is truncated".to_string())?;
    Ok(u16::from_le_bytes(value))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let value = bytes
        .get(offset..offset.saturating_add(4))
        .and_then(|value| value.try_into().ok())
        .ok_or_else(|| "ZIP footer u32 field is truncated".to_string())?;
    Ok(u32::from_le_bytes(value))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let value = bytes
        .get(offset..offset.saturating_add(8))
        .and_then(|value| value.try_into().ok())
        .ok_or_else(|| "ZIP footer u64 field is truncated".to_string())?;
    Ok(u64::from_le_bytes(value))
}

#[cfg(test)]
mod tests {
    use super::{
        preflight_zip_archive, CLASSIC_EOCD_BYTES, ZIP64_EOCD_SIGNATURE,
        ZIP64_LOCATOR_SIGNATURE,
    };
    use std::io::{Cursor, Read, Seek, SeekFrom};

    #[test]
    fn classic_empty_zip_is_admitted_and_rewound() {
        let mut bytes = Vec::new();
        append_classic_eocd(&mut bytes, 0, 0, 0, &[]);
        let mut reader = Cursor::new(bytes);
        reader.seek(SeekFrom::End(0)).unwrap();

        let facts = preflight_zip_archive(&mut reader, 22, 4_096).unwrap();

        assert_eq!(facts.entries(), 0);
        assert_eq!(facts.central_directory_offset(), 0);
        assert_eq!(facts.central_directory_bytes(), 0);
        assert!(!facts.uses_zip64());
        assert_eq!(reader.stream_position().unwrap(), 0);
    }

    #[test]
    fn zip64_count_is_rejected_before_the_parser_can_allocate_its_entry_tables() {
        const DECLARED_ENTRIES: u64 = 1_000_000;
        const DIRECTORY_BYTES: usize = DECLARED_ENTRIES as usize;
        let mut bytes = vec![0_u8; DIRECTORY_BYTES];
        let zip64_offset = bytes.len() as u64;
        append_zip64_eocd(&mut bytes, DECLARED_ENTRIES, DIRECTORY_BYTES as u64, 0);
        append_zip64_locator(&mut bytes, zip64_offset);
        append_classic_eocd(&mut bytes, u16::MAX, u32::MAX, u32::MAX, &[]);
        let archive_bytes = bytes.len() as u64;
        let mut reader = CountingReader::new(bytes);

        let error = preflight_zip_archive(&mut reader, archive_bytes, 4_096).unwrap_err();

        assert!(error.contains("pre-parser limit"), "{error}");
        assert!(
            reader.bytes_read <= 66_000,
            "read {} bytes",
            reader.bytes_read
        );
    }

    #[test]
    fn classic_footer_must_be_physically_terminal() {
        let mut bytes = Vec::new();
        append_classic_eocd(&mut bytes, 0, 0, 0, &[]);
        bytes.push(0);
        let archive_bytes = bytes.len() as u64;

        let error = preflight_zip_archive(&mut Cursor::new(bytes), archive_bytes, 1).unwrap_err();

        assert!(error.contains("physical end"), "{error}");
    }

    #[test]
    fn later_eocd_inside_an_earlier_comment_cannot_bypass_the_entry_limit() {
        const DECLARED_ENTRIES: u64 = 1_000_000;
        let mut hostile_comment = Vec::new();
        let zip64_offset = CLASSIC_EOCD_BYTES as u64;
        append_zip64_eocd(&mut hostile_comment, DECLARED_ENTRIES, DECLARED_ENTRIES, 0);
        append_zip64_locator(&mut hostile_comment, zip64_offset);
        append_classic_eocd(&mut hostile_comment, u16::MAX, u32::MAX, u32::MAX, &[]);
        hostile_comment.push(0);

        let mut bytes = Vec::new();
        append_classic_eocd(&mut bytes, 0, 0, 0, &hostile_comment);
        let archive_bytes = bytes.len() as u64;

        let error =
            preflight_zip_archive(&mut Cursor::new(bytes), archive_bytes, 4_096).unwrap_err();

        assert!(error.contains("parser-selected"), "{error}");
        assert!(error.contains("physical end"), "{error}");
    }

    fn append_zip64_eocd(
        output: &mut Vec<u8>,
        entries: u64,
        directory_bytes: u64,
        directory_offset: u64,
    ) {
        output.extend_from_slice(&ZIP64_EOCD_SIGNATURE.to_le_bytes());
        output.extend_from_slice(&44_u64.to_le_bytes());
        output.extend_from_slice(&45_u16.to_le_bytes());
        output.extend_from_slice(&45_u16.to_le_bytes());
        output.extend_from_slice(&0_u32.to_le_bytes());
        output.extend_from_slice(&0_u32.to_le_bytes());
        output.extend_from_slice(&entries.to_le_bytes());
        output.extend_from_slice(&entries.to_le_bytes());
        output.extend_from_slice(&directory_bytes.to_le_bytes());
        output.extend_from_slice(&directory_offset.to_le_bytes());
    }

    fn append_zip64_locator(output: &mut Vec<u8>, zip64_offset: u64) {
        output.extend_from_slice(&ZIP64_LOCATOR_SIGNATURE.to_le_bytes());
        output.extend_from_slice(&0_u32.to_le_bytes());
        output.extend_from_slice(&zip64_offset.to_le_bytes());
        output.extend_from_slice(&1_u32.to_le_bytes());
    }

    fn append_classic_eocd(
        output: &mut Vec<u8>,
        entries: u16,
        directory_bytes: u32,
        directory_offset: u32,
        comment: &[u8],
    ) {
        output.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&entries.to_le_bytes());
        output.extend_from_slice(&entries.to_le_bytes());
        output.extend_from_slice(&directory_bytes.to_le_bytes());
        output.extend_from_slice(&directory_offset.to_le_bytes());
        output.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        output.extend_from_slice(comment);
    }

    struct CountingReader {
        inner: Cursor<Vec<u8>>,
        bytes_read: usize,
    }

    impl CountingReader {
        fn new(bytes: Vec<u8>) -> Self {
            Self {
                inner: Cursor::new(bytes),
                bytes_read: 0,
            }
        }
    }

    impl Read for CountingReader {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            let read = self.inner.read(output)?;
            self.bytes_read += read;
            Ok(read)
        }
    }

    impl Seek for CountingReader {
        fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(position)
        }
    }
}
