//! Neo Geo motherboard firmware discovery for product sessions.
//!
//! Search order: an explicit MVS `neogeo.zip` under
//! `LANGAMEOS_NEOGEO_FIRMWARE_ROOT`; the MVS BIOS carried by a merged cartridge
//! set (`sp-s2.sp1`/`sm1.sm1`/`sfix.sfix` inside the game ZIP); a sibling
//! `neogeo.zip` in the game archive's directory; finally the AES console BIOS
//! (`aes.zip`) from that root or the cartridge's directory. Every candidate is
//! hash-verified by the lgemu-neogeo manifests.

use lgemu_neogeo::{
    NeoGeoAesConsoleBios, NeoGeoMvsCartridge, NeoGeoMvsSystemFirmware,
    neo_geo_mvs_system_firmware_manifest, neo_geo_mvs_system_firmware_manifest_in_archive,
};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

const ZOOM_ROM_NAME: &str = "000-lo.lo";
const ZOOM_ROM_BYTES: u64 = 0x2_0000;

/// Resolved firmware plus the motherboard zoom ROM when one was found.
pub(super) type NeoGeoBoardFirmware = (NeoGeoMvsSystemFirmware, Option<Vec<u8>>);

pub(super) fn load_neogeo_board_firmware(
    cartridge: &NeoGeoMvsCartridge,
    archive: Option<&Path>,
    archive_bytes: &[u8],
) -> Result<NeoGeoBoardFirmware, String> {
    let env_root = std::env::var("LANGAMEOS_NEOGEO_FIRMWARE_ROOT")
        .ok()
        .map(PathBuf::from);
    load_neogeo_board_firmware_from_roots(
        cartridge,
        archive,
        archive_bytes,
        env_root.as_deref(),
    )
}

fn load_neogeo_board_firmware_from_roots(
    cartridge: &NeoGeoMvsCartridge,
    archive: Option<&Path>,
    archive_bytes: &[u8],
    env_root: Option<&Path>,
) -> Result<NeoGeoBoardFirmware, String> {
    let mut errors = match load_mvs_firmware_candidates(archive, archive_bytes, env_root) {
        Ok(found) => return Ok(found),
        Err(errors) => errors,
    };
    let archive_dir = archive.and_then(Path::parent);
    // MVS sources (env, merged game ZIP, sibling neogeo.zip) outrank a sibling
    // `aes.zip`: this board is the MVS, and late cartridges (kof2000, mslug4,
    // rotd, nitd, sengoku3, zupapa) reject the AES home-mode BIOS with the
    // "original SNK boards only" warning.
    for root in env_root.into_iter().chain(archive_dir) {
        let resolved = NeoGeoAesConsoleBios::resolve_from_media_root(root).and_then(|bios| {
            let firmware = bios.firmware_for_cartridge(cartridge)?;
            Ok((firmware, Some(bios.zoom_rom().to_vec())))
        });
        match resolved {
            Ok(found) => return Ok(found),
            Err(error) => errors.push(format!("AES BIOS in {}: {error}", root.display())),
        }
    }
    Err(format!(
        "no Neo Geo motherboard firmware: {}",
        errors.join("; ")
    ))
}

/// Env `neogeo.zip`, then BIOS merged into the selected game ZIP, then a
/// sibling `neogeo.zip` in the same directory. Missing sibling files are
/// skipped; a present but unreadable or hash-invalid sibling is recorded and
/// the search continues.
fn load_mvs_firmware_candidates(
    archive: Option<&Path>,
    archive_bytes: &[u8],
    env_root: Option<&Path>,
) -> Result<NeoGeoBoardFirmware, Vec<String>> {
    let mut errors = Vec::new();
    match load_mvs_firmware_from_env_root(env_root) {
        Ok(found) => return Ok(found),
        Err(error) => errors.push(error),
    }
    let archive_dir = archive.and_then(Path::parent);
    let archive_name = archive
        .and_then(Path::file_name)
        .and_then(|name| name.to_str());
    if let (Some(dir), Some(name)) = (archive_dir, archive_name) {
        match neo_geo_mvs_system_firmware_manifest_in_archive(name).resolve_from_media_root(dir) {
            Ok(firmware) => {
                let zoom = read_zoom_rom(archive_bytes).unwrap_or_else(|error| {
                    errors.push(error);
                    None
                });
                return Ok((firmware, zoom));
            }
            Err(error) => errors.push(format!("merged MVS BIOS in {name}: {error}")),
        }
        if !name.eq_ignore_ascii_case("neogeo.zip") {
            match load_sibling_mvs_firmware(dir) {
                Ok(found) => return Ok(found),
                Err(Some(error)) => errors.push(error),
                Err(None) => {}
            }
        }
    }
    Err(errors)
}

fn load_mvs_firmware_from_env_root(
    root: Option<&Path>,
) -> Result<NeoGeoBoardFirmware, String> {
    let Some(root) = root else {
        return Err("LANGAMEOS_NEOGEO_FIRMWARE_ROOT is unset".to_owned());
    };
    if !root.is_dir() {
        return Err(format!(
            "LANGAMEOS_NEOGEO_FIRMWARE_ROOT {} is not a directory",
            root.display()
        ));
    }
    load_official_mvs_firmware(root).map_err(|error| {
        format!(
            "resolve neogeo system firmware from {}: {error}",
            root.display()
        )
    })
}

/// `Ok` on a hash-verified sibling `neogeo.zip`, `Err(None)` when the file is
/// absent, and `Err(Some(_))` when the file exists but cannot be used.
fn load_sibling_mvs_firmware(dir: &Path) -> Result<NeoGeoBoardFirmware, Option<String>> {
    let sibling = dir.join("neogeo.zip");
    if !sibling.is_file() {
        return Err(None);
    }
    load_official_mvs_firmware(dir).map_err(|error| {
        Some(format!(
            "sibling MVS BIOS in {}: {error}",
            sibling.display()
        ))
    })
}

fn load_official_mvs_firmware(root: &Path) -> Result<NeoGeoBoardFirmware, String> {
    let firmware = neo_geo_mvs_system_firmware_manifest()
        .resolve_from_media_root(root)
        .map_err(|error| error.to_string())?;
    let sibling = root.join("neogeo.zip");
    let zoom = if sibling.is_file() {
        match std::fs::read(&sibling) {
            Ok(bytes) => read_zoom_rom(&bytes).ok().flatten(),
            Err(_) => None,
        }
    } else {
        None
    };
    Ok((firmware, zoom))
}

/// Reads the optional `000-lo.lo` zoom ROM from an in-memory cartridge ZIP.
/// Absent is `Ok(None)`; a present entry of the wrong size is an error.
pub(super) fn read_zoom_rom(archive_bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| format!("zoom ROM archive: {error}"))?;
    let mut entry = match archive.by_name(ZOOM_ROM_NAME) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(format!("zoom ROM {ZOOM_ROM_NAME}: {error}")),
    };
    if entry.size() != ZOOM_ROM_BYTES {
        return Err(format!(
            "zoom ROM {ZOOM_ROM_NAME} is {} bytes, expected {ZOOM_ROM_BYTES}",
            entry.size()
        ));
    }
    let mut bytes = Vec::with_capacity(ZOOM_ROM_BYTES as usize);
    (&mut entry)
        .take(ZOOM_ROM_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("zoom ROM {ZOOM_ROM_NAME}: {error}"))?;
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(name: &str, bytes: &[u8]) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(&mut out);
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap();
        out.into_inner()
    }

    #[test]
    fn zoom_rom_is_optional_but_size_checked() {
        let absent = zip_with("other.bin", &[1, 2, 3]);
        assert_eq!(read_zoom_rom(&absent).unwrap(), None);
        let present = zip_with(ZOOM_ROM_NAME, &vec![7; ZOOM_ROM_BYTES as usize]);
        assert_eq!(read_zoom_rom(&present).unwrap().unwrap().len(), 0x2_0000);
        let short = zip_with(ZOOM_ROM_NAME, &[0; 16]);
        assert!(read_zoom_rom(&short).unwrap_err().contains("expected"));
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn create(prefix: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "{prefix}{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("system time is after the epoch")
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).expect("temp firmware dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sibling_neogeo_zip_is_consulted_when_game_archive_has_no_merged_bios() {
        let dir = TempDir::create("lgemu-arcade-neogeo-sibling-");
        let cart = dir.0.join("mslug.zip");
        let bios = dir.0.join("neogeo.zip");
        std::fs::write(&cart, zip_with("p1.bin", b"cart")).unwrap();
        std::fs::write(&bios, zip_with("readme.txt", b"not-bios")).unwrap();
        let bytes = std::fs::read(&cart).unwrap();
        let errors = load_mvs_firmware_candidates(Some(&cart), &bytes, None).unwrap_err();
        let joined = errors.join("; ");
        assert!(
            errors.iter().any(|error| error.contains("sibling MVS BIOS")
                && error.contains("neogeo.zip")),
            "old single-archive search must not swallow a sibling neogeo.zip: {joined}"
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("merged MVS BIOS in mslug.zip")),
            "merged game ZIP is still consulted first: {joined}"
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("LANGAMEOS_NEOGEO_FIRMWARE_ROOT is unset")),
            "env root remains the first candidate: {joined}"
        );
    }

    #[test]
    fn missing_sibling_neogeo_zip_is_skipped_rather_than_consulted() {
        let dir = TempDir::create("lgemu-arcade-neogeo-no-sibling-");
        let cart = dir.0.join("mslug.zip");
        std::fs::write(&cart, zip_with("p1.bin", b"cart")).unwrap();
        let bytes = std::fs::read(&cart).unwrap();
        let errors = load_mvs_firmware_candidates(Some(&cart), &bytes, None).unwrap_err();
        let joined = errors.join("; ");
        assert!(
            errors.iter().all(|error| !error.contains("sibling MVS BIOS")),
            "absent sibling neogeo.zip must not be recorded as a failed source: {joined}"
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("merged MVS BIOS in mslug.zip")),
            "{joined}"
        );
    }
}
