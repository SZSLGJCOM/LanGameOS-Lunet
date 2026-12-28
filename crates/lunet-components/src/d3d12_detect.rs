//! Pure-Rust PE import scanner for detecting D3D12 games without spawning guest tools.
//!
//! Bounded seeks read the PE header, section table and import descriptors without loading the image.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::library::{library_folders, parse_app_manifest};

const MAX_SECTIONS: usize = 96;
const MAX_DESCRIPTORS: usize = 256;
const MAX_DLL_NAME_LEN: usize = 64;
const SKIP_SCAN_DIRS: &[&str] = &[
    "easyanticheat",
    "battleye",
    "_commonredist",
    "redist",
    "directx",
    "support",
    "installers",
    "content",
    "paks",
    "movies",
    "saved",
    "intermediate",
    "localization",
    "audio",
];

#[derive(Clone, Copy)]
struct PeSection {
    virtual_address: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
}

fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> bool {
    file.seek(SeekFrom::Start(offset)).is_ok() && file.read_exact(buf).is_ok()
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let bytes: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

fn rva_to_offset(sections: &[PeSection], rva: u32) -> Option<u64> {
    for s in sections {
        let span = s.virtual_size.max(s.raw_size);
        let Some(end) = s.virtual_address.checked_add(span) else {
            continue;
        };
        if rva >= s.virtual_address && rva < end {
            let delta = rva - s.virtual_address;
            if delta < s.raw_size {
                return Some(u64::from(s.raw_offset) + u64::from(delta));
            }
        }
    }
    None
}

fn is_d3d12_dll_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("d3d12.dll") || name.eq_ignore_ascii_case("d3d12core.dll")
}

fn read_c_name_at(file: &mut File, offset: u64) -> Option<String> {
    let mut buf = [0u8; MAX_DLL_NAME_LEN];
    file.seek(SeekFrom::Start(offset)).ok()?;
    let n = file.read(&mut buf).ok()?;
    if n == 0 {
        return None;
    }
    let slice = &buf[..n];
    let len = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let base = std::str::from_utf8(&slice[..len]).ok()?;
    Some(base.rsplit(['/', '\\']).next().unwrap_or(base).to_owned())
}

fn scan_import_table(file: &mut File, sections: &[PeSection], import_rva: u32) -> bool {
    let Some(base_off) = rva_to_offset(sections, import_rva) else {
        return false;
    };
    let mut desc = [0u8; 20];
    for idx in 0..MAX_DESCRIPTORS {
        let Some(off) = base_off.checked_add((idx as u64) * 20) else {
            break;
        };
        if !read_exact_at(file, off, &mut desc) {
            break;
        }
        let oft = read_u32_le(&desc, 0).unwrap_or(0);
        let name_rva = read_u32_le(&desc, 12).unwrap_or(0);
        let ft = read_u32_le(&desc, 16).unwrap_or(0);
        if oft == 0 && name_rva == 0 && ft == 0 {
            break;
        }
        if name_rva == 0 {
            continue;
        }
        if let Some(name_off) = rva_to_offset(sections, name_rva)
            && let Some(name) = read_c_name_at(file, name_off)
            && is_d3d12_dll_name(&name)
        {
            return true;
        }
    }
    false
}

fn scan_delay_import_table(
    file: &mut File,
    sections: &[PeSection],
    delay_rva: u32,
    image_base: u64,
) -> bool {
    let Some(base_off) = rva_to_offset(sections, delay_rva) else {
        return false;
    };
    let mut desc = [0u8; 32];
    for idx in 0..MAX_DESCRIPTORS {
        let Some(off) = base_off.checked_add((idx as u64) * 32) else {
            break;
        };
        if !read_exact_at(file, off, &mut desc) {
            break;
        }
        let attrs = read_u32_le(&desc, 0).unwrap_or(0);
        let dll_raw = read_u32_le(&desc, 4).unwrap_or(0);
        if attrs == 0 && dll_raw == 0 {
            break;
        }
        let name_rva = if (attrs & 1) != 0 {
            dll_raw
        } else if u64::from(dll_raw) >= image_base {
            u32::try_from(u64::from(dll_raw) - image_base).unwrap_or(0)
        } else {
            dll_raw
        };
        if name_rva == 0 {
            continue;
        }
        if let Some(name_off) = rva_to_offset(sections, name_rva)
            && let Some(name) = read_c_name_at(file, name_off)
            && is_d3d12_dll_name(&name)
        {
            return true;
        }
    }
    false
}

/// Return `true` iff `path` is a readable PE32/PE32+ image importing `d3d12.dll` or
/// `d3d12core.dll` (via either standard or delay-load import descriptors).
pub fn pe_imports_d3d12(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut dos = [0u8; 64];
    if !read_exact_at(&mut file, 0, &mut dos) || &dos[0..2] != b"MZ" {
        return false;
    }
    let Some(pe_off_u32) = read_u32_le(&dos, 0x3c) else {
        return false;
    };
    let pe_off = u64::from(pe_off_u32);

    let mut coff = [0u8; 24];
    if !read_exact_at(&mut file, pe_off, &mut coff) || &coff[0..4] != b"PE\0\0" {
        return false;
    }
    let nsec = usize::from(read_u16_le(&coff, 6).unwrap_or(0)).min(MAX_SECTIONS);
    let opt_sz = usize::from(read_u16_le(&coff, 20).unwrap_or(0));
    if nsec == 0 || !(112..=1024).contains(&opt_sz) {
        return false;
    }
    let mut opt = vec![0u8; opt_sz];
    if !read_exact_at(&mut file, pe_off + 24, &mut opt) {
        return false;
    }
    let magic = read_u16_le(&opt, 0).unwrap_or(0);
    let (data_dir_off, image_base) = match magic {
        0x10b if opt_sz >= 96 => (96usize, u64::from(read_u32_le(&opt, 28).unwrap_or(0))),
        0x20b if opt_sz >= 112 => (112usize, read_u64_le(&opt, 24).unwrap_or(0)),
        _ => return false,
    };
    let num_rva = usize::try_from(read_u32_le(&opt, data_dir_off - 4).unwrap_or(0)).unwrap_or(0);
    let import_rva = if num_rva > 1 && opt_sz >= data_dir_off + 16 {
        read_u32_le(&opt, data_dir_off + 8).unwrap_or(0)
    } else {
        0
    };
    let delay_rva = if num_rva > 13 && opt_sz >= data_dir_off + 14 * 8 {
        read_u32_le(&opt, data_dir_off + 13 * 8).unwrap_or(0)
    } else {
        0
    };
    if import_rva == 0 && delay_rva == 0 {
        return false;
    }

    let sec_off = pe_off + 24 + (opt_sz as u64);
    let mut sec_buf = vec![0u8; nsec * 40];
    if !read_exact_at(&mut file, sec_off, &mut sec_buf) {
        return false;
    }
    let mut sections = Vec::with_capacity(nsec);
    for s in sec_buf.as_chunks::<40>().0 {
        sections.push(PeSection {
            virtual_size: read_u32_le(s, 8).unwrap_or(0),
            virtual_address: read_u32_le(s, 12).unwrap_or(0),
            raw_size: read_u32_le(s, 16).unwrap_or(0),
            raw_offset: read_u32_le(s, 20).unwrap_or(0),
        });
    }

    (import_rva != 0 && scan_import_table(&mut file, &sections, import_rva))
        || (delay_rva != 0 && scan_delay_import_table(&mut file, &sections, delay_rva, image_base))
}

fn scan_dir_for_d3d12(dir: &Path, depth: usize, allow_agility_dll: bool) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let lower = name_str.to_ascii_lowercase();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if depth < 4 && !SKIP_SCAN_DIRS.iter().any(|skip| *skip == lower) {
                subdirs.push(path);
            }
        } else if ft.is_file() {
            if allow_agility_dll && lower == "d3d12core.dll" {
                return true;
            }
            if lower.ends_with(".exe") && pe_imports_d3d12(&path) {
                return true;
            }
        }
    }
    subdirs
        .into_iter()
        .any(|sub| scan_dir_for_d3d12(&sub, depth + 1, allow_agility_dll))
}

/// Return `true` when an installed game directory contains any `.exe` importing D3D12 (or ships
/// `d3d12core.dll` in a non-Unity layout).
pub fn dir_has_d3d12_exe(install_dir: &Path) -> bool {
    if !install_dir.is_dir() {
        return false;
    }
    let is_unity =
        install_dir.join("UnityPlayer.dll").is_file() || install_dir.join("unityplayer.dll").is_file();
    scan_dir_for_d3d12(install_dir, 0, !is_unity)
}

/// Scan all `appmanifest_*.acf` manifests in Steam libraries rooted at `steam_dir` and return the
/// sorted list of AppIDs whose installed game directory requires D3D12.
pub fn detect_d3d12_steam_app_ids(steam_dir: &Path) -> Vec<String> {
    let mut app_ids = BTreeSet::new();
    for steamapps in library_folders(steam_dir) {
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };
        let common = steamapps.join("common");
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.starts_with("appmanifest_") || !name_str.ends_with(".acf") {
                continue;
            }
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(manifest) = parse_app_manifest(&text) else {
                continue;
            };
            if manifest.install_dir.is_empty()
                || manifest.install_dir.contains("..")
                || manifest.install_dir.contains(['/', '\\'])
            {
                continue;
            }
            if dir_has_d3d12_exe(&common.join(&manifest.install_dir)) {
                app_ids.insert(manifest.app_id.to_string());
            }
        }
    }
    app_ids.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("lunet-d3d12-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_synthetic_pe64(dll_name: &str, delay_load: bool) -> Vec<u8> {
        let pe_off = 0x80usize;
        let opt_sz = 240usize;
        let sec_off = pe_off + 24 + opt_sz;
        let raw_off = 0x400usize;
        let sec_va = 0x1000u32;
        let mut buf = vec![0u8; 0x800];

        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3c..0x40].copy_from_slice(&(pe_off as u32).to_le_bytes());

        buf[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
        buf[pe_off + 4..pe_off + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        buf[pe_off + 6..pe_off + 8].copy_from_slice(&1u16.to_le_bytes());
        buf[pe_off + 20..pe_off + 22].copy_from_slice(&(opt_sz as u16).to_le_bytes());

        let opt = pe_off + 24;
        buf[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        buf[opt + 24..opt + 32].copy_from_slice(&0x1_4000_0000u64.to_le_bytes());
        buf[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let dir_idx = if delay_load { 13 } else { 1 };
        let dir_entry = opt + 112 + dir_idx * 8;
        buf[dir_entry..dir_entry + 4].copy_from_slice(&sec_va.to_le_bytes());
        buf[dir_entry + 4..dir_entry + 8].copy_from_slice(&40u32.to_le_bytes());

        // Single .rdata section mapping RVA 0x1000 -> file offset 0x400.
        buf[sec_off..sec_off + 6].copy_from_slice(b".rdata");
        buf[sec_off + 8..sec_off + 12].copy_from_slice(&0x400u32.to_le_bytes());
        buf[sec_off + 12..sec_off + 16].copy_from_slice(&sec_va.to_le_bytes());
        buf[sec_off + 16..sec_off + 20].copy_from_slice(&0x400u32.to_le_bytes());
        buf[sec_off + 20..sec_off + 24].copy_from_slice(&(raw_off as u32).to_le_bytes());

        let name_rva = sec_va + 0x100;
        if delay_load {
            buf[raw_off..raw_off + 4].copy_from_slice(&1u32.to_le_bytes());
            buf[raw_off + 4..raw_off + 8].copy_from_slice(&name_rva.to_le_bytes());
        } else {
            buf[raw_off + 12..raw_off + 16].copy_from_slice(&name_rva.to_le_bytes());
        }
        let name_off = raw_off + 0x100;
        buf[name_off..name_off + dll_name.len()].copy_from_slice(dll_name.as_bytes());
        buf[name_off + dll_name.len()] = 0;
        buf
    }

    #[test]
    fn pe_imports_d3d12_handles_standard_delay_and_non_d3d12_binaries() {
        let dir = make_temp_dir("pe");
        let p_std = dir.join("game_dx12.exe");
        let p_delay = dir.join("game_delay.exe");
        let p_dx11 = dir.join("game_dx11.exe");
        let p_bad = dir.join("not_pe.exe");

        fs::write(&p_std, build_synthetic_pe64("d3d12.dll", false)).unwrap();
        fs::write(&p_delay, build_synthetic_pe64("D3D12.DLL", true)).unwrap();
        fs::write(&p_dx11, build_synthetic_pe64("d3d11.dll", false)).unwrap();
        fs::write(&p_bad, b"not a pe image").unwrap();

        assert!(pe_imports_d3d12(&p_std));
        assert!(pe_imports_d3d12(&p_delay));
        assert!(!pe_imports_d3d12(&p_dx11));
        assert!(!pe_imports_d3d12(&p_bad));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_d3d12_steam_app_ids_scans_appmanifests_and_skips_non_d3d12() {
        let steam = make_temp_dir("steam");
        let apps = steam.join("steamapps");
        let common = apps.join("common");
        fs::create_dir_all(common.join("Nightreign/Game")).unwrap();
        fs::create_dir_all(common.join("IndieDx11")).unwrap();

        fs::write(
            apps.join("appmanifest_2622380.acf"),
            "\"AppState\"\n{\n\"appid\" \"2622380\"\n\"installdir\" \"Nightreign\"\n}\n",
        )
        .unwrap();
        fs::write(
            apps.join("appmanifest_1001.acf"),
            "\"AppState\"\n{\n\"appid\" \"1001\"\n\"installdir\" \"IndieDx11\"\n}\n",
        )
        .unwrap();

        fs::write(
            common.join("Nightreign/Game/nightreign.exe"),
            build_synthetic_pe64("d3d12.dll", false),
        )
        .unwrap();
        fs::write(
            common.join("IndieDx11/game.exe"),
            build_synthetic_pe64("d3d11.dll", false),
        )
        .unwrap();

        assert_eq!(detect_d3d12_steam_app_ids(&steam), vec!["2622380"]);

        let _ = fs::remove_dir_all(&steam);
    }

    #[test]
    fn detect_d3d12_steam_app_ids_detects_depth4_ue5_agility_sdk_and_skips_content() {
        let steam = make_temp_dir("ue5-depth4");
        let apps = steam.join("steamapps");
        let common = apps.join("common");
        // Depth 4: common/<Game>/<Project>/Binaries/Win64/D3D12/D3D12Core.dll
        fs::create_dir_all(common.join("WukongUE5/b1/Binaries/Win64/D3D12")).unwrap();
        // Heavy UE Content subtree should be skipped cleanly.
        fs::create_dir_all(common.join("UeDx11Only/Game/Content/Paks")).unwrap();

        fs::write(
            apps.join("appmanifest_2358720.acf"),
            "\"AppState\"\n{\n\"appid\" \"2358720\"\n\"installdir\" \"WukongUE5\"\n}\n",
        )
        .unwrap();
        fs::write(
            apps.join("appmanifest_2002.acf"),
            "\"AppState\"\n{\n\"appid\" \"2002\"\n\"installdir\" \"UeDx11Only\"\n}\n",
        )
        .unwrap();

        fs::write(
            common.join("WukongUE5/b1/Binaries/Win64/b1-Win64-Shipping.exe"),
            build_synthetic_pe64("d3d11.dll", false),
        )
        .unwrap();
        fs::write(
            common.join("WukongUE5/b1/Binaries/Win64/D3D12/D3D12Core.dll"),
            b"stub-agility-sdk",
        )
        .unwrap();
        fs::write(
            common.join("UeDx11Only/Game/Content/Paks/D3D12Core.dll"),
            b"ignored-inside-content",
        )
        .unwrap();

        assert_eq!(detect_d3d12_steam_app_ids(&steam), vec!["2358720"]);

        let _ = fs::remove_dir_all(&steam);
    }

    #[test]
    fn unity_d3d11_with_unused_d3d12core_is_not_flagged_as_d3d12() {
        let dir = make_temp_dir("unity-d3d12core");
        fs::create_dir_all(dir.join("D3D12")).unwrap();
        fs::write(dir.join("UnityPlayer.dll"), b"unity").unwrap();
        fs::write(dir.join("D3D12/D3D12Core.dll"), b"unused-agility").unwrap();
        fs::write(dir.join("Content Warning.exe"), build_synthetic_pe64("d3d11.dll", false)).unwrap();

        assert!(!dir_has_d3d12_exe(&dir));

        let _ = fs::remove_dir_all(&dir);
    }
}
