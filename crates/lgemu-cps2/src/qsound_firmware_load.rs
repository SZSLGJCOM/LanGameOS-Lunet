//! Caller-owned DL-1425 firmware load contract.
//!
//! Competitors (MAME device ROM packing) expose the DSP image as a device set
//! named `qsound` whose sole required member is `dl-1425.bin` (0x2000-byte
//! device region; some dumps are 0x6000 with trailing ignored bytes). LanGame
//! mirrors that file-name / zip-name contract only: this module never embeds,
//! downloads, or synthesizes firmware bytes. Missing media fails closed.

use crate::qsound::{
    CPS2_QSOUND_DSP_DUMP_BYTES, CPS2_QSOUND_DSP_REGION_BYTES, Cps2QSoundDspFirmware,
    Cps2QSoundFirmwareError,
};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;
use zip::ZipArchive;

/// MAME-compatible device archive name that carries the DL-1425 DSP image.
pub const QSOUND_DEVICE_ZIP_NAME: &str = "qsound.zip";
/// Member name inside [`QSOUND_DEVICE_ZIP_NAME`], and the bare-file alias.
pub const QSOUND_DEVICE_MEMBER_NAME: &str = "dl-1425.bin";
/// Public device-region CRC32 published with the competitor ROM_LOAD line.
/// Used only to reject the wrong file; it does not reconstruct firmware.
pub const QSOUND_DEVICE_REGION_CRC32: u32 = 0xd6cf_5ef5;

/// Why a caller-owned QSound firmware path could not be admitted.
#[derive(Debug)]
pub enum Cps2QSoundFirmwareLoadError {
    Missing {
        searched: Vec<PathBuf>,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
    InvalidZip {
        path: PathBuf,
        source: zip::result::ZipError,
    },
    MissingMember {
        path: PathBuf,
        member: &'static str,
    },
    InvalidFirmware {
        path: PathBuf,
        source: Cps2QSoundFirmwareError,
    },
    CrcMismatch {
        path: PathBuf,
        expected: u32,
        actual: u32,
    },
    AmbiguousLength {
        path: PathBuf,
        bytes: usize,
    },
}

impl std::fmt::Display for Cps2QSoundFirmwareLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing { searched } => {
                write!(
                    f,
                    "QSound DL-1425 firmware not found (expected {QSOUND_DEVICE_ZIP_NAME} containing {QSOUND_DEVICE_MEMBER_NAME}, or a bare {QSOUND_DEVICE_MEMBER_NAME} / 0x2000|0x6000 dump); searched:"
                )?;
                for path in searched {
                    write!(f, " {}", path.display())?;
                }
                Ok(())
            }
            Self::Io { path, source } => {
                write!(
                    f,
                    "could not read QSound firmware {}: {source}",
                    path.display()
                )
            }
            Self::InvalidZip { path, source } => {
                write!(
                    f,
                    "QSound firmware archive {} is not a readable zip: {source}",
                    path.display()
                )
            }
            Self::MissingMember { path, member } => write!(
                f,
                "QSound firmware archive {} is missing required member '{member}'",
                path.display()
            ),
            Self::InvalidFirmware { path, source } => {
                write!(f, "QSound firmware {} is invalid: {source}", path.display())
            }
            Self::CrcMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "QSound firmware {} device-region CRC32 {actual:08x} does not match published DL-1425 identity {expected:08x}",
                path.display()
            ),
            Self::AmbiguousLength { path, bytes } => write!(
                f,
                "QSound firmware {} has unsupported length {bytes:#x}; expected {CPS2_QSOUND_DSP_REGION_BYTES:#x}, {CPS2_QSOUND_DSP_DUMP_BYTES:#x}, or {QSOUND_DEVICE_ZIP_NAME}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for Cps2QSoundFirmwareLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidZip { source, .. } => Some(source),
            Self::InvalidFirmware { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Candidate locations beside a ROM root, matching competitor rompath layout.
pub fn qsound_firmware_candidates_beside(rom_root: &Path) -> Vec<PathBuf> {
    vec![
        rom_root.join(QSOUND_DEVICE_ZIP_NAME),
        rom_root.join(QSOUND_DEVICE_MEMBER_NAME),
    ]
}

/// Resolves the first existing competitor-style firmware path under `rom_root`.
pub fn resolve_qsound_firmware_beside_rom_root(
    rom_root: &Path,
) -> Result<PathBuf, Cps2QSoundFirmwareLoadError> {
    let searched = qsound_firmware_candidates_beside(rom_root);
    for path in &searched {
        if path.is_file() {
            return Ok(path.clone());
        }
    }
    Err(Cps2QSoundFirmwareLoadError::Missing { searched })
}

/// Loads firmware from an explicit file: `qsound.zip`, `dl-1425.bin`, or a raw
/// 0x2000 / 0x6000 dump. Missing or wrong media fails closed.
pub fn load_qsound_firmware_from_path(
    path: &Path,
) -> Result<Cps2QSoundDspFirmware, Cps2QSoundFirmwareLoadError> {
    if !path.is_file() {
        return Err(Cps2QSoundFirmwareLoadError::Missing {
            searched: vec![path.to_path_buf()],
        });
    }

    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if extension == "zip"
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(QSOUND_DEVICE_ZIP_NAME))
    {
        return load_from_device_zip(path);
    }

    load_from_raw_file(path)
}

/// Loads firmware from competitor rompath layout under `rom_root`.
pub fn load_qsound_firmware_from_rom_root(
    rom_root: &Path,
) -> Result<Cps2QSoundDspFirmware, Cps2QSoundFirmwareLoadError> {
    let path = resolve_qsound_firmware_beside_rom_root(rom_root)?;
    load_qsound_firmware_from_path(&path)
}

fn load_from_device_zip(path: &Path) -> Result<Cps2QSoundDspFirmware, Cps2QSoundFirmwareLoadError> {
    let mut file = File::open(path).map_err(|source| Cps2QSoundFirmwareLoadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let length = file
        .metadata()
        .map_err(|source| Cps2QSoundFirmwareLoadError::Io {
            path: path.to_path_buf(),
            source,
        })?
        .len();
    if length > 256 * 1024 {
        return Err(Cps2QSoundFirmwareLoadError::AmbiguousLength {
            path: path.to_path_buf(),
            bytes: length as usize,
        });
    }
    arcade_set_media::preflight_zip_archive(&mut file, length, 64).map_err(|error| {
        Cps2QSoundFirmwareLoadError::Io {
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, error),
        }
    })?;
    let mut archive =
        ZipArchive::new(file).map_err(|source| Cps2QSoundFirmwareLoadError::InvalidZip {
            path: path.to_path_buf(),
            source,
        })?;

    let mut bytes: Option<Zeroizing<Vec<u8>>> = None;
    for index in 0..archive.len() {
        let entry =
            archive
                .by_index(index)
                .map_err(|source| Cps2QSoundFirmwareLoadError::InvalidZip {
                    path: path.to_path_buf(),
                    source,
                })?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name();
        let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if !leaf.eq_ignore_ascii_case(QSOUND_DEVICE_MEMBER_NAME) {
            continue;
        }
        let mut buffer = Zeroizing::new(Vec::new());
        entry
            .take((CPS2_QSOUND_DSP_DUMP_BYTES + 1) as u64)
            .read_to_end(&mut buffer)
            .map_err(|source| Cps2QSoundFirmwareLoadError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        bytes = Some(buffer);
        break;
    }
    let bytes = bytes.ok_or_else(|| Cps2QSoundFirmwareLoadError::MissingMember {
        path: path.to_path_buf(),
        member: QSOUND_DEVICE_MEMBER_NAME,
    })?;
    admit_dump_bytes(path, bytes.as_slice())
}

fn load_from_raw_file(path: &Path) -> Result<Cps2QSoundDspFirmware, Cps2QSoundFirmwareLoadError> {
    let file = File::open(path).map_err(|source| Cps2QSoundFirmwareLoadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take((CPS2_QSOUND_DSP_DUMP_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|source| Cps2QSoundFirmwareLoadError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    admit_dump_bytes(path, bytes.as_slice())
}

fn admit_dump_bytes(
    path: &Path,
    bytes: &[u8],
) -> Result<Cps2QSoundDspFirmware, Cps2QSoundFirmwareLoadError> {
    if !matches!(
        bytes.len(),
        CPS2_QSOUND_DSP_REGION_BYTES | CPS2_QSOUND_DSP_DUMP_BYTES
    ) {
        return Err(Cps2QSoundFirmwareLoadError::AmbiguousLength {
            path: path.to_path_buf(),
            bytes: bytes.len(),
        });
    }

    // The published CRC covers the whole file as MAME hashes it: the full
    // 0x6000-byte dump (its ROM_IGNORE tail included) or a bare 0x2000 region.
    // A 0x6000 file trimmed elsewhere may still carry a matching region, so
    // either digest admits the media; the device only reads the region.
    let actual = crc32_ieee(bytes);
    let region_matches = bytes.len() != CPS2_QSOUND_DSP_REGION_BYTES
        && crc32_ieee(&bytes[..CPS2_QSOUND_DSP_REGION_BYTES]) == QSOUND_DEVICE_REGION_CRC32;
    if actual != QSOUND_DEVICE_REGION_CRC32 && !region_matches {
        return Err(Cps2QSoundFirmwareLoadError::CrcMismatch {
            path: path.to_path_buf(),
            expected: QSOUND_DEVICE_REGION_CRC32,
            actual,
        });
    }

    Cps2QSoundDspFirmware::from_dump_bytes(bytes).map_err(|source| {
        Cps2QSoundFirmwareLoadError::InvalidFirmware {
            path: path.to_path_buf(),
            source,
        }
    })
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    // Independent IEEE CRC-32 (ISO 3309 / PNG / ZIP). Used only to match the
    // published device-region identity; not copied from any emulator source.
    let mut crc = 0xffff_ffff_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions as FileOptions;

    #[test]
    fn missing_rom_root_fail_closes_with_searched_paths() {
        let root = PathBuf::from("Z:/no/such/langame-qsound-root");
        let error = resolve_qsound_firmware_beside_rom_root(&root).unwrap_err();
        match error {
            Cps2QSoundFirmwareLoadError::Missing { searched } => {
                assert!(searched.iter().any(|p| p.ends_with(QSOUND_DEVICE_ZIP_NAME)));
                assert!(
                    searched
                        .iter()
                        .any(|p| p.ends_with(QSOUND_DEVICE_MEMBER_NAME))
                );
            }
            other => panic!("expected Missing, got {other}"),
        }
    }

    #[test]
    fn wrong_length_raw_file_fail_closes() {
        let dir = std::env::temp_dir().join("langame-qsound-fw-len");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(QSOUND_DEVICE_MEMBER_NAME);
        std::fs::write(&path, [0u8; 17]).unwrap();
        let error = load_qsound_firmware_from_path(&path).unwrap_err();
        assert!(matches!(
            error,
            Cps2QSoundFirmwareLoadError::AmbiguousLength { bytes: 17, .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_without_member_fail_closes() {
        let dir = std::env::temp_dir().join("langame-qsound-fw-zip");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(QSOUND_DEVICE_ZIP_NAME);
        {
            let file = File::create(&path).unwrap();
            let mut writer = ZipWriter::new(file);
            let options = FileOptions::default().last_modified_time(zip::DateTime::default());
            writer.start_file("readme.txt", options).unwrap();
            writer.write_all(b"no dsp image").unwrap();
            writer.finish().unwrap();
        }
        let error = load_qsound_firmware_from_path(&path).unwrap_err();
        assert!(matches!(
            error,
            Cps2QSoundFirmwareLoadError::MissingMember { .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_with_wrong_crc_member_fail_closes() {
        let dir = std::env::temp_dir().join("langame-qsound-fw-crc");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(QSOUND_DEVICE_ZIP_NAME);
        {
            let file = File::create(&path).unwrap();
            let mut writer = ZipWriter::new(file);
            let options = FileOptions::default().last_modified_time(zip::DateTime::default());
            writer
                .start_file(QSOUND_DEVICE_MEMBER_NAME, options)
                .unwrap();
            writer
                .write_all(&vec![0u8; CPS2_QSOUND_DSP_REGION_BYTES])
                .unwrap();
            writer.finish().unwrap();
        }
        let error = load_qsound_firmware_from_path(&path).unwrap_err();
        assert!(matches!(
            error,
            Cps2QSoundFirmwareLoadError::CrcMismatch { .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Four trailing bytes that steer `crc32_ieee(prefix ++ suffix)` to
    /// `target` (CRC-32 is invertible over 32 bits). Lets the tests exercise
    /// the published digest without any real DL-1425 content.
    fn crc_steering_suffix(prefix: &[u8], target: u32) -> [u8; 4] {
        let register = !crc32_ieee(prefix);
        let mut wanted = !target;
        for _ in 0..32 {
            wanted = if wanted & 0x8000_0000 != 0 {
                ((wanted ^ 0xedb8_8320) << 1) | 1
            } else {
                wanted << 1
            };
        }
        (wanted ^ register).to_le_bytes()
    }

    #[test]
    fn full_dump_crc_admits_a_0x6000_file_whose_region_alone_differs() {
        let mut dump: Vec<u8> = (0..CPS2_QSOUND_DSP_DUMP_BYTES - 4)
            .map(|index| (index * 7 + 3) as u8)
            .collect();
        let suffix = crc_steering_suffix(&dump, QSOUND_DEVICE_REGION_CRC32);
        dump.extend_from_slice(&suffix);
        assert_eq!(crc32_ieee(&dump), QSOUND_DEVICE_REGION_CRC32);
        assert_ne!(
            crc32_ieee(&dump[..CPS2_QSOUND_DSP_REGION_BYTES]),
            QSOUND_DEVICE_REGION_CRC32
        );
        let path = Path::new("dl-1425.bin");
        let firmware = admit_dump_bytes(path, &dump).expect("whole-file digest admits the dump");
        let expected = Cps2QSoundDspFirmware::from_dump_bytes(&dump).unwrap();
        assert_eq!(
            crate::Cps2QSoundProgram::from(firmware).identity_sha256(),
            crate::Cps2QSoundProgram::from(expected).identity_sha256()
        );

        let mut region: Vec<u8> = dump[..CPS2_QSOUND_DSP_REGION_BYTES - 4].to_vec();
        let suffix = crc_steering_suffix(&region, QSOUND_DEVICE_REGION_CRC32);
        region.extend_from_slice(&suffix);
        let mut trimmed = region.clone();
        trimmed.extend(std::iter::repeat_n(
            0xa5,
            CPS2_QSOUND_DSP_DUMP_BYTES - region.len(),
        ));
        assert!(admit_dump_bytes(path, &region).is_ok());
        assert!(
            admit_dump_bytes(path, &trimmed).is_ok(),
            "region digest still admits"
        );

        let mut corrupt = dump.clone();
        corrupt[0x4000] ^= 1;
        assert!(matches!(
            admit_dump_bytes(path, &corrupt),
            Err(Cps2QSoundFirmwareLoadError::CrcMismatch { .. })
        ));
    }
}
