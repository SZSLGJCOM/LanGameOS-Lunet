use arcade_set_media::{open_pinned_media_file, preflight_zip_archive};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::Arc;
use zip::ZipArchive;

use crate::romdb::{
    self, ArchiveRomFile, CpsLayout, layout_by_id, layout_member_matches,
    matching_layout_inventories,
};

const MIN_PROGRAM_ROM: usize = 0x2000;
pub const MAX_ROM_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ROM_ARCHIVE_ENTRIES: usize = 1024;
const MAX_ROM_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_ROM_ARCHIVE_INVENTORY_BYTES: usize = 256 * 1024 * 1024;
const MAX_SELECTED_ROM_BYTES: usize = 128 * 1024 * 1024;
const MAX_ROM_ENTRY_NAME_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ArchiveEntryMetadata {
    index: usize,
    name: String,
    declared_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct CpsCartridge {
    pub game_title: String,
    pub layout_id: Option<String>,
    pub board: Option<String>,
    pub rom_files: Vec<String>,
    pub total_rom_size: usize,
    pub program_rom: Vec<u8>,
    pub gfx_rom: Vec<u8>,
    pub z80_rom: Arc<[u8]>,
    pub oki_rom: Arc<[u8]>,
    /// Physical QSound sample ROM bytes for the isolated CPS-QSound research
    /// board. These bytes stay distinct from `oki_rom`, which belongs only to
    /// the ordinary CPS-1 MSM6295 path.
    pub qsound_samples: Arc<[u8]>,
}

impl CpsCartridge {
    /// Resolves a registered CPS-1 set from an absolute MAME-compatible Arcade media directory.
    ///
    /// This supports non-merged, split, and merged parent/clone ZIP storage. MAME itself is not
    /// linked or executed; all resolved bytes still pass through the registered CPS-1 assembler.
    pub fn from_mame_set(media_root: &Path, selected_set_id: &str) -> Result<Self, String> {
        crate::mame_set::load_mame_set(media_root, selected_set_id)
    }

    pub fn from_zip(path: &Path) -> Result<Self, String> {
        let file = open_pinned_media_file(path, "CPS ROM ZIP")?;
        let archive_bytes = file
            .metadata()
            .map_err(|error| format!("Failed to inspect CPS ROM zip {}: {error}", path.display()))?
            .len();
        match Self::from_zip_reader(path, file, archive_bytes) {
            Ok(cartridge) => Ok(cartridge),
            Err(first_error) => {
                if let (Some(parent_dir), Some(stem)) =
                    (path.parent(), path.file_stem().and_then(|s| s.to_str()))
                {
                    let abs_parent = if parent_dir.is_absolute() {
                        parent_dir.to_path_buf()
                    } else {
                        std::fs::canonicalize(parent_dir)
                            .unwrap_or_else(|_| parent_dir.to_path_buf())
                    };
                    if let Ok(cartridge) =
                        Self::from_mame_set(&abs_parent, &stem.to_ascii_lowercase())
                    {
                        return Ok(cartridge);
                    }
                }
                Err(first_error)
            }
        }
    }

    /// Loads one explicitly selected registered CPS-1 layout from a ZIP archive.
    ///
    /// Unlike [`Self::from_zip`], the archive filename never participates in
    /// layout selection. `layout_id` must exactly match a compiled canonical
    /// lower-case CPS-1 layout ID; all required members are then read and
    /// validated against that layout's size, CRC-32, SHA-1, and load-geometry
    /// contract.
    pub fn from_zip_with_layout(path: &Path, layout_id: &str) -> Result<Self, String> {
        let layout = registered_layout(layout_id)?;
        let file = open_pinned_media_file(path, "CPS ROM ZIP")?;
        let archive_bytes = file
            .metadata()
            .map_err(|error| format!("Failed to inspect CPS ROM zip {}: {error}", path.display()))?
            .len();
        Self::from_zip_reader_with_registered_layout(path, layout, file, archive_bytes)
    }

    /// Inspects every fully validated registered CPS-1 layout in a ZIP archive.
    ///
    /// The returned layouts retain compiled registry order. Archive stems and
    /// entry names only bound which registered layouts are checked: a layout is
    /// returned only after its required member bytes pass the complete size,
    /// CRC-32, SHA-1, and load-geometry validation path. An empty result means
    /// no registered layout fully validates; it never admits a generic board.
    pub fn inspect_verified_zip_layouts(path: &Path) -> Result<Vec<&'static CpsLayout>, String> {
        let file = open_pinned_media_file(path, "CPS ROM ZIP")?;
        let archive_bytes = file
            .metadata()
            .map_err(|error| format!("Failed to inspect CPS ROM zip {}: {error}", path.display()))?
            .len();
        Self::inspect_verified_zip_reader_layouts(file, archive_bytes)
    }

    /// Parses a complete CPS board archive from an already-open immutable snapshot.
    ///
    /// The caller supplies the original archive identity separately from the reader so strict
    /// layout selection keeps its stable archive-stem semantics without reopening a mutable path.
    /// Product callers reach this only through the unified `lgemu-arcade` facade. File-backed
    /// callers must retain a deny-write/delete pinned handle through this method; in-memory
    /// readers must not mutate their backing bytes while parsing.
    pub fn from_zip_reader<R: Read + Seek>(
        archive_identity: &Path,
        reader: R,
        archive_bytes: u64,
    ) -> Result<Self, String> {
        let mut archive = open_zip_archive(reader, archive_bytes)?;
        let entries = inspect_archive(&mut archive)?;
        let layout = select_archive_layout(archive_identity, &entries)?;
        let game_title = archive_identity
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Unknown CPS Game");
        assemble_archive_layout(&mut archive, &entries, layout, game_title)
    }

    /// Parses one explicitly selected registered CPS-1 layout from an
    /// already-open immutable ZIP snapshot.
    ///
    /// `archive_identity` contributes only the display title of the loaded
    /// cartridge. It is never used to select `layout_id`, which must exactly
    /// identify a compiled canonical lower-case layout. File-backed callers
    /// must retain a deny-write/delete pinned handle through this method;
    /// in-memory readers must not mutate their backing bytes while parsing.
    pub fn from_zip_reader_with_layout<R: Read + Seek>(
        archive_identity: &Path,
        layout_id: &str,
        reader: R,
        archive_bytes: u64,
    ) -> Result<Self, String> {
        let layout = registered_layout(layout_id)?;
        Self::from_zip_reader_with_registered_layout(
            archive_identity,
            layout,
            reader,
            archive_bytes,
        )
    }

    fn from_zip_reader_with_registered_layout<R: Read + Seek>(
        archive_identity: &Path,
        layout: &'static CpsLayout,
        reader: R,
        archive_bytes: u64,
    ) -> Result<Self, String> {
        assemble_archive_reader_with_layout(archive_identity, layout, reader, archive_bytes)
    }

    /// Inspects every fully validated registered CPS-1 layout from an
    /// already-open immutable ZIP snapshot.
    ///
    /// This intentionally has no archive identity parameter: archive stems do
    /// not influence discovery. The stable result order is the compiled
    /// canonical registry order. File-backed callers must retain a
    /// deny-write/delete pinned handle through this method; in-memory readers
    /// must not mutate their backing bytes while parsing.
    pub fn inspect_verified_zip_reader_layouts<R: Read + Seek>(
        reader: R,
        archive_bytes: u64,
    ) -> Result<Vec<&'static CpsLayout>, String> {
        inspect_verified_archive_reader_layouts(reader, archive_bytes, matching_layout_inventories)
    }

    pub fn from_rom_path(path: &Path) -> Result<Self, String> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if extension.eq_ignore_ascii_case("zip") {
            return Self::from_zip(path);
        }
        let file = File::open(path)
            .map_err(|error| format!("Failed to open CPS ROM {}: {error}", path.display()))?;
        let declared_bytes = file
            .metadata()
            .map_err(|error| format!("Failed to inspect CPS ROM {}: {error}", path.display()))?
            .len();
        let declared_bytes = validate_raw_rom_size(declared_bytes)?;
        let data = read_raw_rom_data(file, path, declared_bytes)?;
        let mut cartridge = Self::from_program_bytes(&data)?;
        cartridge.game_title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Unknown CPS Game")
            .to_owned();
        Ok(cartridge)
    }

    /// Creates an explicit developer program image. Standard multi-chip archives never use this
    /// path and are never repaired with synthetic boot data.
    pub fn from_program_bytes(data: &[u8]) -> Result<Self, String> {
        let mut program_rom = data.to_vec();
        if program_rom.len() < MIN_PROGRAM_ROM {
            program_rom.resize(MIN_PROGRAM_ROM, 0);
        }
        let mut cartridge = Self {
            game_title: "CPS Program".to_owned(),
            layout_id: None,
            board: None,
            rom_files: Vec::new(),
            total_rom_size: program_rom.len(),
            program_rom,
            gfx_rom: Vec::new(),
            z80_rom: Arc::from([]),
            oki_rom: Arc::from([]),
            qsound_samples: Arc::from([]),
        };
        cartridge.install_boot_vectors_if_missing();
        cartridge.install_default_z80_if_missing();
        Ok(cartridge)
    }

    pub fn reset_pc(&self) -> u32 {
        read_be32(&self.program_rom, 4).unwrap_or(0x0000_0200)
    }

    pub fn reset_sp(&self) -> u32 {
        read_be32(&self.program_rom, 0).unwrap_or(0x00ff_0000)
    }

    fn install_boot_vectors_if_missing(&mut self) {
        let sp = read_be32(&self.program_rom, 0).unwrap_or(0);
        let pc = read_be32(&self.program_rom, 4).unwrap_or(0);
        let pc_invalid = pc < 0x200 || pc as usize >= self.program_rom.len() || pc & 1 != 0;
        if (sp == 0 && pc == 0) || pc_invalid {
            write_be32(&mut self.program_rom, 0, 0x00ff_0000);
            write_be32(&mut self.program_rom, 4, 0x0000_0200);
            self.program_rom[0x200..0x204].copy_from_slice(&[0x70, 0x42, 0x4e, 0x71]);
        }
    }

    fn install_default_z80_if_missing(&mut self) {
        if self.z80_rom.is_empty() {
            self.z80_rom = Arc::from(DEFAULT_STUB_Z80);
        }
    }

    pub fn is_default_z80_stub(&self) -> bool {
        self.z80_rom.as_ref() == DEFAULT_STUB_Z80
    }

    pub fn uses_synth_fallback(&self) -> bool {
        self.rom_files.is_empty() && self.is_default_z80_stub()
    }

    pub fn identity_digest(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        // v3 adds an independently hashed QSound sample region. Keeping the
        // domain separator versioned prevents a v2 cartridge identity from
        // being mistaken for a digest over the enlarged media tuple.
        digest.update(b"langameos.cps.cartridge.v3\0");
        update_digest_bytes(&mut digest, &self.program_rom);
        update_digest_bytes(&mut digest, &self.gfx_rom);
        update_digest_bytes(&mut digest, self.z80_rom.as_ref());
        update_digest_bytes(&mut digest, self.oki_rom.as_ref());
        update_digest_bytes(&mut digest, self.qsound_samples.as_ref());
        update_digest_optional_string(&mut digest, self.layout_id.as_deref());
        update_digest_optional_string(&mut digest, self.board.as_deref());
        digest.update((self.rom_files.len() as u64).to_le_bytes());
        for name in &self.rom_files {
            update_digest_string(&mut digest, name);
        }
        digest.update((self.total_rom_size as u64).to_le_bytes());
        digest.finalize().into()
    }
}

/// Internal bounded ZIP-to-assembler bridge shared by registered product layouts and isolated
/// research contracts. The caller owns layout admission: this helper never makes a layout
/// discoverable through the public product registry.
pub(crate) fn assemble_archive_reader_with_layout<R: Read + Seek>(
    archive_identity: &Path,
    layout: &'static CpsLayout,
    reader: R,
    archive_bytes: u64,
) -> Result<CpsCartridge, String> {
    let mut archive = open_zip_archive(reader, archive_bytes)?;
    let entries = inspect_archive(&mut archive)?;
    let game_title = archive_identity
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Unknown CPS Game");
    assemble_archive_layout(&mut archive, &entries, layout, game_title)
}

/// Internal bounded inspection bridge. Unlike the product-facing inspection API, its candidates
/// are supplied by the caller and therefore must remain inside an explicitly isolated domain.
pub(crate) fn inspect_verified_archive_reader_layouts<R: Read + Seek>(
    reader: R,
    archive_bytes: u64,
    candidate_layouts: impl FnOnce(&[String]) -> Vec<&'static CpsLayout>,
) -> Result<Vec<&'static CpsLayout>, String> {
    let mut archive = open_zip_archive(reader, archive_bytes)?;
    let entries = inspect_archive(&mut archive)?;
    let names = entries
        .iter()
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    let mut verified_layouts = Vec::new();

    for layout in candidate_layouts(&names) {
        if assemble_archive_layout(&mut archive, &entries, layout, layout.id).is_ok() {
            verified_layouts.push(layout);
        }
    }

    Ok(verified_layouts)
}

fn open_zip_archive<R: Read + Seek>(
    mut reader: R,
    archive_bytes: u64,
) -> Result<ZipArchive<R>, String> {
    validate_archive_size(archive_bytes, 0)?;
    let preflight = preflight_zip_archive(&mut reader, archive_bytes, MAX_ROM_ARCHIVE_ENTRIES)
        .map_err(|error| format!("CPS ROM ZIP failed bounded preflight: {error}"))?;
    let archive =
        ZipArchive::new(reader).map_err(|error| format!("Invalid CPS ROM zip: {error}"))?;
    if archive.len() != preflight.entries() {
        return Err(format!(
            "CPS ROM ZIP parser reported {} entries after preflight admitted {}",
            archive.len(),
            preflight.entries()
        ));
    }
    validate_archive_size(archive_bytes, archive.len())?;
    Ok(archive)
}

fn registered_layout(layout_id: &str) -> Result<&'static CpsLayout, String> {
    let layout = layout_by_id(layout_id).ok_or_else(|| {
        "Requested CPS layout is not a registered canonical CPS-1 media contract".to_owned()
    })?;
    if layout.id != layout_id {
        return Err(
            "Requested CPS layout must use a registered canonical lowercase layout ID".to_owned(),
        );
    }
    Ok(layout)
}

fn assemble_archive_layout<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entries: &[ArchiveEntryMetadata],
    layout: &CpsLayout,
    game_title: &str,
) -> Result<CpsCartridge, String> {
    let required_entries = select_required_entries(layout, entries)?;
    let files = read_required_files(archive, &required_entries)?;
    romdb::assemble_layout(layout, &files, game_title)
}

fn inspect_archive<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Vec<ArchiveEntryMetadata>, String> {
    let mut entries = Vec::with_capacity(archive.len());
    let mut normalized_paths = HashSet::new();
    let mut declared_bytes_total = 0usize;

    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|error| format!("Failed to inspect CPS ROM zip index {index}: {error}"))?;
        let name = file.name().to_owned();
        validate_entry_name(&name)?;
        let normalized_path = name.replace('\\', "/").to_ascii_lowercase();
        if !normalized_paths.insert(normalized_path) {
            return Err(format!("CPS ROM zip contains duplicate entry path {name}"));
        }

        let declared_bytes = usize::try_from(file.size())
            .map_err(|_| format!("CPS ROM zip entry {name} is too large for this platform"))?;
        declared_bytes_total =
            validate_inventory_entry_size(&name, declared_bytes, declared_bytes_total)?;
        if file.is_dir() {
            continue;
        }
        entries.push(ArchiveEntryMetadata {
            index,
            name,
            declared_bytes,
        });
    }
    Ok(entries)
}

fn select_archive_layout(
    path: &Path,
    entries: &[ArchiveEntryMetadata],
) -> Result<&'static CpsLayout, String> {
    let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    let candidates = matching_layout_inventories(&names);
    if candidates.len() == 1 {
        return Ok(candidates[0]);
    }

    let stem_layout = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(layout_by_id);
    if candidates.len() > 1 {
        if let Some(layout) = stem_layout
            .filter(|layout| candidates.iter().any(|candidate| candidate.id == layout.id))
        {
            return Ok(layout);
        }
        return Err(
            "Ambiguous CPS ROM inventory contains multiple complete supported sets; a supported archive stem is required"
                .to_owned(),
        );
    }

    Err(format!(
        "Unsupported CPS ROM inventory{}; provide one complete verified CPS media contract",
        stem_layout
            .map(|layout| format!(" for archive identity {}", layout.id))
            .unwrap_or_default()
    ))
}

fn select_required_entries<'a>(
    layout: &CpsLayout,
    entries: &'a [ArchiveEntryMetadata],
) -> Result<Vec<&'a ArchiveEntryMetadata>, String> {
    let mut selected = Vec::with_capacity(layout.files.len());
    for spec in layout.files {
        let mut matches = entries
            .iter()
            .filter(|entry| layout_member_matches(layout, spec.name, &entry.name));
        let entry = matches.next().ok_or_else(|| {
            format!(
                "CPS layout {} is missing required ROM {}",
                layout.id, spec.name
            )
        })?;
        if matches.next().is_some() {
            return Err(format!(
                "CPS layout {} has ambiguous duplicate basename {}",
                layout.id, spec.name
            ));
        }
        selected.push(entry);
    }
    Ok(selected)
}

fn read_required_files<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entries: &[&ArchiveEntryMetadata],
) -> Result<HashMap<String, ArchiveRomFile>, String> {
    let mut files = HashMap::with_capacity(entries.len());
    let mut extracted_bytes = 0usize;
    for metadata in entries {
        let file = archive.by_index(metadata.index).map_err(|error| {
            format!(
                "Failed to read CPS ROM zip entry {}: {error}",
                metadata.name
            )
        })?;
        if file.name() != metadata.name || file.size() != metadata.declared_bytes as u64 {
            return Err(format!(
                "CPS ROM zip entry {} metadata changed while reading",
                metadata.name
            ));
        }
        let crc32 = file.crc32();
        let next_extracted_bytes =
            reserve_selected_rom_bytes(extracted_bytes, metadata.declared_bytes)?;
        let read_limit = u64::try_from(metadata.declared_bytes.saturating_add(1))
            .map_err(|_| "CPS ROM zip entry read limit overflow".to_owned())?;
        let mut data = Vec::with_capacity(metadata.declared_bytes);
        file.take(read_limit)
            .read_to_end(&mut data)
            .map_err(|error| {
                format!("Failed to read {} from CPS ROM zip: {error}", metadata.name)
            })?;
        if data.len() != metadata.declared_bytes {
            return Err(format!(
                "CPS ROM zip entry {} extracted to {} bytes; declared {}",
                metadata.name,
                data.len(),
                metadata.declared_bytes
            ));
        }
        extracted_bytes = next_extracted_bytes;
        files.insert(metadata.name.clone(), ArchiveRomFile { data, crc32 });
    }
    Ok(files)
}

fn read_raw_rom_data(
    file: impl Read,
    path: &Path,
    declared_bytes: usize,
) -> Result<Vec<u8>, String> {
    let read_limit = u64::try_from(declared_bytes.saturating_add(1))
        .map_err(|_| "CPS ROM read limit overflow".to_owned())?;
    let mut data = Vec::with_capacity(declared_bytes);
    file.take(read_limit)
        .read_to_end(&mut data)
        .map_err(|error| format!("Failed to read CPS ROM {}: {error}", path.display()))?;
    if data.len() != declared_bytes {
        return Err(format!(
            "CPS ROM {} read {} bytes; metadata declared {declared_bytes}",
            path.display(),
            data.len()
        ));
    }
    Ok(data)
}

fn validate_archive_size(archive_bytes: u64, entries: usize) -> Result<(), String> {
    if archive_bytes > MAX_ROM_ARCHIVE_BYTES {
        return Err(format!(
            "CPS ROM zip is {archive_bytes} bytes; limit is {MAX_ROM_ARCHIVE_BYTES}"
        ));
    }
    if entries > MAX_ROM_ARCHIVE_ENTRIES {
        return Err(format!(
            "CPS ROM zip has {entries} entries; limit is {MAX_ROM_ARCHIVE_ENTRIES}"
        ));
    }
    Ok(())
}

fn validate_raw_rom_size(file_bytes: u64) -> Result<usize, String> {
    let limit = MAX_ROM_ENTRY_BYTES as u64;
    if file_bytes > limit {
        return Err(format!(
            "CPS ROM is {file_bytes} bytes; single-file limit is {limit}"
        ));
    }
    usize::try_from(file_bytes)
        .map_err(|_| "CPS ROM size is too large for this platform".to_owned())
}

fn validate_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("CPS ROM zip contains an empty entry name".to_owned());
    }
    if name.len() > MAX_ROM_ENTRY_NAME_BYTES {
        return Err(format!(
            "CPS ROM zip entry name is {} bytes; limit is {MAX_ROM_ENTRY_NAME_BYTES}",
            name.len()
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(format!(
            "CPS ROM zip entry {name} contains a control character"
        ));
    }

    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(format!("CPS ROM zip entry {name} uses an absolute path"));
    }
    let path = normalized.strip_suffix('/').unwrap_or(&normalized);
    if path.is_empty()
        || path
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(format!("CPS ROM zip entry {name} uses an unsafe path"));
    }
    Ok(())
}

fn validate_inventory_entry_size(
    name: &str,
    declared_bytes: usize,
    inventory_bytes: usize,
) -> Result<usize, String> {
    if declared_bytes > MAX_ROM_ENTRY_BYTES {
        return Err(format!(
            "CPS ROM zip entry {name} declares {declared_bytes} bytes; per-entry limit is {MAX_ROM_ENTRY_BYTES}"
        ));
    }
    let total = inventory_bytes
        .checked_add(declared_bytes)
        .ok_or_else(|| "CPS ROM zip inventory size overflow".to_owned())?;
    if total > MAX_ROM_ARCHIVE_INVENTORY_BYTES {
        return Err(format!(
            "CPS ROM zip inventory declares {total} bytes; limit is {MAX_ROM_ARCHIVE_INVENTORY_BYTES}"
        ));
    }
    Ok(total)
}

fn reserve_selected_rom_bytes(
    selected_bytes: usize,
    declared_bytes: usize,
) -> Result<usize, String> {
    let total = selected_bytes
        .checked_add(declared_bytes)
        .ok_or_else(|| "CPS ROM selected size overflow".to_owned())?;
    if total > MAX_SELECTED_ROM_BYTES {
        return Err(format!(
            "CPS ROM selected entries declare {total} bytes; limit is {MAX_SELECTED_ROM_BYTES}"
        ));
    }
    Ok(total)
}

fn update_digest_bytes(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_le_bytes());
    digest.update(value);
}

fn update_digest_string(digest: &mut Sha256, value: &str) {
    update_digest_bytes(digest, value.as_bytes());
}

fn update_digest_optional_string(digest: &mut Sha256, value: Option<&str>) {
    match value {
        Some(value) => {
            digest.update([1]);
            update_digest_string(digest, value);
        }
        None => digest.update([0]),
    }
}

const DEFAULT_STUB_Z80: &[u8] = &[0x3e, 0x10, 0x00, 0x18, 0xfb];

pub fn read_be32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

pub fn write_be32(data: &mut [u8], offset: usize, value: u32) {
    if let Some(bytes) = data.get_mut(offset..offset.saturating_add(4)) {
        bytes.copy_from_slice(&value.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::SimpleFileOptions as FileOptions;

    struct TempDir(std::path::PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn canonical_archive_with_inventory(layout: &CpsLayout) -> (TempDir, std::path::PathBuf) {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "langame-cps-canonical-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sf2.zip");
        let file = File::create(&path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        let options = FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for spec in layout.files {
            archive.start_file(spec.name, options).unwrap();
            archive.write_all(&[0x42]).unwrap();
        }
        archive.finish().unwrap();
        (TempDir(dir), path)
    }

    #[test]
    fn explicit_program_image_gets_deterministic_boot_and_audio_stubs() {
        let cartridge = CpsCartridge::from_program_bytes(&[]).unwrap();
        assert_eq!(cartridge.program_rom.len(), MIN_PROGRAM_ROM);
        assert_eq!(cartridge.reset_sp(), 0x00ff_0000);
        assert_eq!(cartridge.reset_pc(), 0x200);
        assert_eq!(
            &cartridge.program_rom[0x200..0x204],
            [0x70, 0x42, 0x4e, 0x71]
        );
        assert!(cartridge.uses_synth_fallback());
        assert!(cartridge.oki_rom.is_empty());
    }

    #[test]
    fn identity_includes_independent_oki_region() {
        let cartridge = CpsCartridge::from_program_bytes(&[0; 32]).unwrap();
        let mut changed = cartridge.clone();
        changed.oki_rom = Arc::from([1u8]);
        assert_ne!(cartridge.identity_digest(), changed.identity_digest());
    }

    #[test]
    fn identity_includes_independent_qsound_sample_region() {
        let cartridge = CpsCartridge::from_program_bytes(&[0; 32]).unwrap();
        let mut changed = cartridge.clone();
        changed.qsound_samples = Arc::from([1u8]);
        assert_ne!(cartridge.identity_digest(), changed.identity_digest());
    }

    #[test]
    fn standard_layouts_do_not_use_synthetic_fallback() {
        let mut cartridge = CpsCartridge::from_program_bytes(&[0; 32]).unwrap();
        cartridge.rom_files.push("chip.bin".to_owned());
        cartridge.z80_rom = Arc::from([0u8; 0x18000]);
        cartridge.oki_rom = Arc::from([0u8; 0x40000]);
        assert!(!cartridge.uses_synth_fallback());
    }

    #[test]
    fn archive_inventory_and_selected_rom_limits_are_checked() {
        assert!(validate_archive_size(MAX_ROM_ARCHIVE_BYTES + 1, 0).is_err());
        assert!(validate_archive_size(0, 328).is_ok());
        assert!(validate_archive_size(0, MAX_ROM_ARCHIVE_ENTRIES + 1).is_err());
        assert!(validate_inventory_entry_size("chip", MAX_ROM_ENTRY_BYTES + 1, 0).is_err());
        assert_eq!(
            validate_inventory_entry_size("chip", 1, MAX_SELECTED_ROM_BYTES).unwrap(),
            MAX_SELECTED_ROM_BYTES + 1
        );
        assert!(validate_inventory_entry_size("chip", 1, MAX_ROM_ARCHIVE_INVENTORY_BYTES).is_err());
        assert!(reserve_selected_rom_bytes(MAX_SELECTED_ROM_BYTES, 1).is_err());
    }

    fn metadata_for(names: impl IntoIterator<Item = String>) -> Vec<ArchiveEntryMetadata> {
        names
            .into_iter()
            .enumerate()
            .map(|(index, name)| ArchiveEntryMetadata {
                index,
                name,
                declared_bytes: 1,
            })
            .collect()
    }

    fn merged_runtime_inventory() -> Vec<ArchiveEntryMetadata> {
        let names = romdb::SF2_LAYOUT
            .files
            .iter()
            .chain(romdb::SF2UA_LAYOUT.files)
            .map(|spec| spec.name.to_owned())
            .collect::<HashSet<_>>()
            .into_iter();
        metadata_for(names)
    }

    #[test]
    fn supported_archive_stem_routes_merged_inventory() {
        let entries = merged_runtime_inventory();
        let sf2 = select_archive_layout(Path::new("SF2.zip"), &entries).unwrap();
        let sf2ua = select_archive_layout(Path::new("sf2ua.zip"), &entries).unwrap();

        assert_eq!(sf2.id, "sf2");
        assert_eq!(sf2ua.id, "sf2ua");
        assert_eq!(select_required_entries(sf2, &entries).unwrap().len(), 23);
        assert_eq!(select_required_entries(sf2ua, &entries).unwrap().len(), 23);
        assert!(select_archive_layout(Path::new("collection.zip"), &entries).is_err());
    }

    #[test]
    fn unique_inventory_overrides_a_canonicalized_archive_stem() {
        let entries = metadata_for(
            romdb::SF2UA_LAYOUT
                .files
                .iter()
                .map(|spec| spec.name.to_owned()),
        );

        let selected = select_archive_layout(Path::new("sf2.zip"), &entries).unwrap();

        assert_eq!(selected.id, "sf2ua");
        assert_eq!(
            select_required_entries(selected, &entries).unwrap().len(),
            23
        );
    }

    #[test]
    fn canonicalized_sf2ua_zip_reaches_strict_content_validation_as_sf2ua() {
        let (_dir, path) = canonical_archive_with_inventory(&romdb::SF2UA_LAYOUT);

        let error = CpsCartridge::from_zip(&path).unwrap_err();

        assert!(error.contains("CPS layout sf2ua ROM"), "{error}");
        assert!(error.contains("has 1 bytes; expected"), "{error}");
    }

    #[test]
    fn explicit_layout_bypasses_sf2_archive_identity_but_requires_the_registered_contract() {
        let (_dir, path) = canonical_archive_with_inventory(&romdb::SF2UA_LAYOUT);

        let error = CpsCartridge::from_zip_with_layout(&path, "sf2ua").unwrap_err();
        assert!(error.contains("CPS layout sf2ua ROM"), "{error}");
        assert!(error.contains("has 1 bytes; expected"), "{error}");

        let archive = std::fs::read(&path).unwrap();
        let archive_bytes = archive.len() as u64;
        let error = CpsCartridge::from_zip_reader_with_layout(
            &path,
            "sf2ua",
            Cursor::new(archive),
            archive_bytes,
        )
        .unwrap_err();
        assert!(error.contains("CPS layout sf2ua ROM"), "{error}");

        let error = CpsCartridge::from_zip_reader_with_layout(
            Path::new("sf2.zip"),
            "SF2UA",
            Cursor::new(Vec::<u8>::new()),
            0,
        )
        .unwrap_err();
        assert_eq!(
            error,
            "Requested CPS layout must use a registered canonical lowercase layout ID"
        );

        let error = CpsCartridge::from_zip_reader_with_layout(
            Path::new("sf2.zip"),
            "unregistered-layout",
            Cursor::new(Vec::<u8>::new()),
            0,
        )
        .unwrap_err();
        assert_eq!(
            error,
            "Requested CPS layout is not a registered canonical CPS-1 media contract"
        );
    }

    #[test]
    fn inspection_requires_full_member_validation_instead_of_filename_inventory() {
        let (_dir, path) = canonical_archive_with_inventory(&romdb::SF2UA_LAYOUT);

        let layouts = CpsCartridge::inspect_verified_zip_layouts(&path).unwrap();
        let archive = std::fs::read(&path).unwrap();
        let reader_layouts = CpsCartridge::inspect_verified_zip_reader_layouts(
            Cursor::new(archive.clone()),
            archive.len() as u64,
        )
        .unwrap();

        assert!(
            layouts.is_empty(),
            "synthetic member names must not be admitted"
        );
        assert!(
            reader_layouts.is_empty(),
            "reader inspection must apply full member validation too"
        );
    }

    #[test]
    fn unknown_archive_stem_preserves_unique_inventory_detection() {
        let entries = metadata_for(
            romdb::SF2_LAYOUT
                .files
                .iter()
                .map(|spec| spec.name.to_owned()),
        );
        assert_eq!(
            select_archive_layout(Path::new("game.zip"), &entries)
                .unwrap()
                .id,
            "sf2"
        );
    }

    #[test]
    fn required_entry_selection_rejects_missing_and_duplicate_target_basename() {
        let mut entries = metadata_for(
            romdb::SF2_LAYOUT
                .files
                .iter()
                .map(|spec| spec.name.to_owned()),
        );
        entries.pop();
        assert!(
            select_required_entries(&romdb::SF2_LAYOUT, &entries)
                .unwrap_err()
                .contains("missing required ROM")
        );

        entries = metadata_for(
            romdb::SF2_LAYOUT
                .files
                .iter()
                .map(|spec| spec.name.to_owned()),
        );
        entries.push(ArchiveEntryMetadata {
            index: entries.len(),
            name: format!("nested/{}", romdb::SF2_LAYOUT.files[0].name),
            declared_bytes: romdb::SF2_LAYOUT.files[0].len,
        });
        assert!(
            select_required_entries(&romdb::SF2_LAYOUT, &entries)
                .unwrap_err()
                .contains("ambiguous duplicate basename")
        );
    }

    #[test]
    fn root_scoped_layout_does_not_select_nested_members() {
        let entries = metadata_for(
            romdb::SF2_LAYOUT
                .files
                .iter()
                .map(|spec| format!("nested/{}", spec.name)),
        );
        let root_scoped = CpsLayout {
            member_scope: romdb::CpsArchiveMemberScope::RootExact,
            ..romdb::SF2_LAYOUT
        };

        assert!(
            select_required_entries(&root_scoped, &entries)
                .unwrap_err()
                .contains("missing required ROM")
        );
    }

    #[test]
    fn entry_names_reject_paths_that_are_unsafe_on_windows() {
        for name in [
            "",
            "../chip.bin",
            "nested/../chip.bin",
            "/chip.bin",
            "C:\\chip.bin",
            "nested//chip.bin",
            "./chip.bin",
            "chip\0.bin",
        ] {
            assert!(validate_entry_name(name).is_err(), "accepted {name:?}");
        }
        for name in ["chip.bin", "nested/chip.bin", "nested\\chip.bin", "nested/"] {
            assert!(validate_entry_name(name).is_ok(), "rejected {name:?}");
        }
    }

    #[test]
    fn big_endian_helpers_are_bounds_checked() {
        let mut bytes = [0u8; 4];
        write_be32(&mut bytes, 0, 0x1234_5678);
        assert_eq!(read_be32(&bytes, 0), Some(0x1234_5678));
        assert_eq!(read_be32(&bytes, 1), None);
        write_be32(&mut bytes, 1, 0xaabb_ccdd);
        assert_eq!(bytes, 0x1234_5678u32.to_be_bytes());
    }
}
