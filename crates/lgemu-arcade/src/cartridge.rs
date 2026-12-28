use arcade_set_media::{open_pinned_media_file, preflight_zip_archive};
use lgemu_arcade_contract::{
    ArcadeBoardDescriptor, ArcadeBoardId, LGARC_HEADER_SIZE, LGARC_MAX_IMAGE_BYTES,
    LgarcFormatError, LgarcHeader, board_descriptor,
};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek};
use std::path::Path;
use zip::ZipArchive;

/// Maximum compressed container size accepted for a single LGARC board image.
///
/// The image itself remains bounded by [`LGARC_MAX_IMAGE_BYTES`]. Keeping the
/// container limit separate lets import reject oversized ZIP files without
/// rejecting a valid maximum-sized image plus normal ZIP metadata.
pub const LGARC_MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 64;
const MAX_ARCHIVE_ENTRY_NAME_BYTES: usize = 256;

/// A validated LGARC homebrew board image.
///
/// This is intentionally not a generic MAME ROM-set loader. New hardware families
/// must add their own board contract and loader instead of being guessed from ZIP
/// member names.
#[derive(Debug, Clone)]
pub struct ArcadeCartridge {
    header: LgarcHeader,
    rom: Vec<u8>,
}

impl ArcadeCartridge {
    /// Loads only LanGame-authored LGARC media.
    ///
    /// This deliberately does not probe other registered board contracts. Product
    /// routes use it when their authorization limits the Arcade surface to LGARC.
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if extension.eq_ignore_ascii_case("lgarc") {
            return Self::from_rom_path(path);
        }
        if extension.eq_ignore_ascii_case("zip") {
            return Self::from_zip(path);
        }
        Err(format!(
            "unsupported LGARC media extension for {}; expected .lgarc or .zip",
            path.display()
        ))
    }

    pub fn from_rom_path(path: &Path) -> Result<Self, String> {
        let mut file = open_pinned_media_file(path, "LGARC board image")?;
        let expected_len = file
            .metadata()
            .map_err(|error| format!("failed to inspect arcade ROM {}: {error}", path.display()))?
            .len();
        validate_image_len(expected_len)?;

        let mut rom = Vec::with_capacity(
            usize::try_from(expected_len)
                .map_err(|_| "arcade ROM length does not fit this process".to_string())?,
        );
        file.read_to_end(&mut rom)
            .map_err(|error| format!("failed to read arcade ROM {}: {error}", path.display()))?;
        let final_len = file
            .metadata()
            .map_err(|error| format!("failed to re-check arcade ROM {}: {error}", path.display()))?
            .len();
        if final_len != expected_len || u64::try_from(rom.len()).ok() != Some(expected_len) {
            return Err("arcade ROM changed while it was being loaded".to_string());
        }
        Self::from_rom_bytes(&rom)
    }

    pub fn from_zip(path: &Path) -> Result<Self, String> {
        let file = open_pinned_media_file(path, "LGARC archive")?;
        let archive_len = file
            .metadata()
            .map_err(|error| {
                format!(
                    "failed to inspect arcade archive {}: {error}",
                    path.display()
                )
            })?
            .len();
        Self::from_zip_reader(file, archive_len)
    }

    /// Parses one LGARC archive from an already-open immutable snapshot.
    ///
    /// This is crate-private because the product-facing multi-board route is
    /// [`crate::ArcadeMedia::from_zip_reader`]. File-backed callers must retain a
    /// deny-write/delete pinned handle through this method.
    pub(crate) fn from_zip_reader<R: Read + Seek>(
        mut reader: R,
        archive_len: u64,
    ) -> Result<Self, String> {
        if archive_len > LGARC_MAX_ARCHIVE_BYTES {
            return Err(format!(
                "arcade archive exceeds the {LGARC_MAX_ARCHIVE_BYTES} byte limit"
            ));
        }
        let preflight = preflight_zip_archive(&mut reader, archive_len, MAX_ARCHIVE_ENTRIES)
            .map_err(|error| format!("arcade ZIP failed bounded preflight: {error}"))?;
        let mut archive =
            ZipArchive::new(reader).map_err(|error| format!("invalid arcade archive: {error}"))?;
        if archive.len() != preflight.entries() {
            return Err(format!(
                "arcade ZIP parser reported {} entries after preflight admitted {}",
                archive.len(),
                preflight.entries()
            ));
        }

        let mut lgarc_member: Option<(usize, String)> = None;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| {
                format!("failed to inspect arcade archive entry {index}: {error}")
            })?;
            let name = entry.name().to_string();
            validate_archive_entry_name(&name)?;
            if entry.is_dir() {
                return Err(
                    "arcade archive must contain a single LGARC file, not directories".to_string(),
                );
            }
            if !name.to_ascii_lowercase().ends_with(".lgarc") {
                return Err("arcade archive may only contain one .lgarc board image".to_string());
            }
            validate_image_len(entry.size())?;
            let mut header = [0_u8; LGARC_HEADER_SIZE];
            entry.read_exact(&mut header).map_err(|error| {
                format!("failed to read arcade archive header from {name}: {error}")
            })?;
            LgarcHeader::parse_with_len(&header, entry.size())
                .map_err(|error| format!("invalid LGARC member {name}: {error}"))?;
            if lgarc_member.replace((index, name.clone())).is_some() {
                return Err("arcade archive contains more than one LGARC board image".to_string());
            }
        }

        let (index, name) = lgarc_member
            .ok_or_else(|| "arcade archive contains no LGARC board image".to_string())?;
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("failed to reopen arcade archive member {name}: {error}"))?;
        let expected_len = entry.size();
        let mut rom =
            Vec::with_capacity(usize::try_from(expected_len).map_err(|_| {
                "arcade archive member length does not fit this process".to_string()
            })?);
        entry
            .read_to_end(&mut rom)
            .map_err(|error| format!("failed to read arcade archive member {name}: {error}"))?;
        if u64::try_from(rom.len()).ok() != Some(expected_len) {
            return Err(format!(
                "arcade archive member {name} changed while it was read"
            ));
        }
        Self::from_rom_bytes(&rom)
    }

    pub fn from_rom_bytes(rom: &[u8]) -> Result<Self, String> {
        let image_len = u64::try_from(rom.len())
            .map_err(|_| "arcade ROM length does not fit u64".to_string())?;
        validate_image_len(image_len)?;
        let header = LgarcHeader::parse(rom).map_err(format_lgarc_error)?;
        Ok(Self {
            header,
            rom: rom.to_vec(),
        })
    }

    pub fn game_title(&self) -> &str {
        &self.header.game_title
    }

    pub fn board_id(&self) -> ArcadeBoardId {
        self.header.board_id
    }

    pub fn board_descriptor(&self) -> &'static ArcadeBoardDescriptor {
        board_descriptor(self.header.board_id)
    }

    pub fn entry_point(&self) -> u32 {
        self.header.entry_point
    }

    pub fn load_address(&self) -> u32 {
        self.header.load_address
    }

    pub fn program_image(&self) -> &[u8] {
        &self.rom[LGARC_HEADER_SIZE..]
    }

    pub fn rom_digest(&self) -> [u8; 32] {
        Sha256::digest(&self.rom).into()
    }
}

fn validate_image_len(image_len: u64) -> Result<(), String> {
    if image_len < LGARC_HEADER_SIZE as u64 {
        return Err("arcade ROM is shorter than the LGARC header".to_string());
    }
    if image_len > LGARC_MAX_IMAGE_BYTES {
        return Err(format!(
            "arcade ROM exceeds the {LGARC_MAX_IMAGE_BYTES} byte LGARC limit"
        ));
    }
    Ok(())
}

fn validate_archive_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > MAX_ARCHIVE_ENTRY_NAME_BYTES
        || name
            .chars()
            .any(|character| matches!(character, '/' | '\\' | ':' | '\0'))
        || name == "."
        || name == ".."
    {
        return Err("arcade archive contains an invalid member name".to_string());
    }
    Ok(())
}

fn format_lgarc_error(error: LgarcFormatError) -> String {
    format!("invalid LGARC board image: {error}")
}
