//! Standalone ARM64 tool. A signed catalog (or a reviewed debug asset) supplies
//! the archive. The app pins the inventory separately for the long-lived copy.
use super::payload::{self, FileEntry};
use lunet_components::{ComponentError, extract};
use lunet_pc_runtime::manifest::Sha256Digest;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::{fs, io};
use std::path::Path;

pub(super) const TOOL: &str = "proton-lunet-mobile-arm64";
const MANIFEST: &str = "lunet-manifest.json";
const CONFLICT: &str = "Lunet Proton Mobile 目录冲突或校验失败，已保留原文件。";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pins {
    current: Receipt,
    installed_only: Vec<Receipt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    schema: u32,
    id: String,
    version: String,
    archive_sha256: String,
    manifest_sha256: String,
    files: usize,
    unpacked_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory<'a> {
    schema: u32,
    id: &'a str,
    version: &'a str,
    #[serde(borrow)]
    files: Vec<FileEntry<'a>>,
}

fn pins() -> Result<Pins, String> {
    serde_json::from_str(include_str!("mobile-receipt.json"))
        .map_err(|_| "Lunet Proton Mobile 安装清单不可用".into())
}

fn valid_path(path: &str) -> bool {
    path != MANIFEST
        && path.len() <= 240
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|p| !matches!(p, "" | "." | ".."))
}

fn inventory<'a>(raw: &'a str, pin: &'a Receipt) -> Result<Vec<FileEntry<'a>>, String> {
    let mut doc: Inventory<'_> = serde_json::from_str(raw).map_err(|_| CONFLICT)?;
    if doc.schema != 1
        || pin.schema != 1
        || doc.id != TOOL
        || pin.id != TOOL
        || doc.version != pin.version
        || doc.files.len() != pin.files
        || !doc.files.windows(2).all(|w| w[0].0 < w[1].0)
        || !doc.files.iter().all(|&(path, size, _, hash)| {
            valid_path(path) && size <= 128 << 20 && hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())
        })
        || doc.files.iter().map(|e| e.1).sum::<u64>() + raw.len() as u64 != pin.unpacked_bytes
        || !doc.files.iter().any(|e| e.0 == "lunet-proton" && e.2)
    {
        return Err(CONFLICT.into());
    }
    doc.files.push((MANIFEST, raw.len() as u64, false, &pin.manifest_sha256));
    Ok(doc.files)
}

// An extra Python module (including user_settings.py), a DLL, or a loader
// search directory can alter execution even if every listed file matches.
// The template is created by wineboot and has its own mutable drive links.
fn verify_layout(root: &Path, entries: &[FileEntry<'_>]) -> io::Result<()> {
    let mut files = HashSet::new();
    let mut dirs = HashSet::new();
    for &(name, ..) in entries {
        let path = Path::new(name);
        files.insert(path);
        dirs.extend(path.ancestors().skip(1));
    }
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            let relative = path.strip_prefix(root).map_err(|_| io::ErrorKind::InvalidData)?;
            let kind = item.file_type()?;
            if kind.is_file() && (files.contains(relative) || relative == Path::new("dist.lock")) {
                continue;
            }
            if kind.is_dir() {
                if dirs.contains(relative) {
                    pending.push(path);
                    continue;
                }
                if relative == Path::new("files/share/default_pfx_arm64")
                    || (relative.parent() == Some(Path::new("files/share"))
                        && item.file_name().to_str().is_some_and(|n| n.starts_with(".lunet-wineboot-")))
                {
                    continue;
                }
            }
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}

fn read_manifest(root: &Path) -> Result<String, String> {
    if !payload::directory(root).map_err(|_| CONFLICT)? {
        return Err(CONFLICT.into());
    }
    payload::read_text(&root.join(MANIFEST), 2 << 20).ok_or_else(|| CONFLICT.into())
}

fn verify_tool<'a>(
    root: &Path,
    accepted: impl IntoIterator<Item = &'a Receipt>,
    full: bool,
) -> Result<&'a str, String> {
    let raw = read_manifest(root)?;
    let digest = Sha256Digest(Sha256::digest(raw.as_bytes()).into()).to_string();
    let receipt = accepted.into_iter().find(|r| r.manifest_sha256 == digest).ok_or(CONFLICT)?;
    let entries = inventory(&raw, receipt)?;
    if full {
        verify_layout(root, &entries).map_err(|_| CONFLICT)?;
        payload::verify(root, &entries, None).map_err(|_| CONFLICT)?;
    }
    Ok(&receipt.version)
}

pub(super) fn status(steam: &Path, full: bool) -> Result<bool, String> {
    Ok(installed_version(steam, full)?.is_some())
}

pub(super) fn installed_version(steam: &Path, full: bool) -> Result<Option<String>, String> {
    if !steam.is_absolute() || !payload::directory(steam).map_err(|_| CONFLICT)? {
        return Err(CONFLICT.into());
    }
    let tools = steam.join("compatibilitytools.d");
    let dest = tools.join(TOOL);
    if !payload::directory(&tools).map_err(|_| CONFLICT)?
        || !payload::directory(&dest).map_err(|_| CONFLICT)?
    {
        return Ok(None);
    }
    // An APK update must not invalidate an existing, intact Steam installation.
    // Only an installed tree can match an older receipt. New archives use current.
    let pins = pins()?;
    let accepted = std::iter::once(&pins.current).chain(&pins.installed_only);
    Ok(Some(verify_tool(&dest, accepted, full)?.to_owned()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct D3d9File<'a> {
    file: &'a str,
    arch: &'a str,
    size: u64,
    sha256: &'a str,
}

/// The signed Mobile tree stays immutable. Proton already copies both DLLs
/// from these paths under its prefix lock, including on subsequent launches.
pub(super) fn d3d9_binds(files: &Path, version: &str) -> io::Result<Vec<(String, String)>> {
    if !matches!(version, "11.0-3.1" | "11.0-3.2" | "11.0-3.3") {
        return Ok(Vec::new());
    }
    let pins: [D3d9File<'_>; 2] = serde_json::from_str(include_str!("mobile-d3d9.json"))?;
    let guest = files.join("guest");
    if !guest.join(pins[0].file).try_exists()? && !guest.join(pins[1].file).try_exists()? {
        return Ok(Vec::new()); // Standalone builds without a Mobile payload.
    }
    let entries = pins.each_ref().map(|pin| (pin.file, pin.size, false, pin.sha256));
    payload::verify(&guest, &entries, None)?;
    Ok(pins.map(|pin| (
        guest.join(pin.file).to_string_lossy().into_owned(),
        format!("compatibilitytools.d/{TOOL}/files/lib/wine/dxvk/{}/d3d9.dll", pin.arch),
    )).into())
}

pub(super) fn install(steam: &Path, archive: &Path) -> Result<(), String> {
    let receipt = pins()?.current;
    // The standalone tool is over 1 GiB. Unpack once in the destination
    // filesystem, then publish that exact verified tree with a single rename.
    payload::publish_verified(steam, TOOL, |stage| {
        extract::unpack(archive, &receipt.archive_sha256, stage, &|| false).map_err(|e| match e {
            ComponentError::Io(e) => e,
            _ => io::Error::new(io::ErrorKind::InvalidData, e),
        })?;
        fs::remove_file(stage.join(extract::STAMP_NAME))?;
        verify_tool(stage, [&receipt], true).map(|_| ()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }).map_err(|e| match e.kind() {
        io::ErrorKind::StorageFull => "存储空间不足，无法安装 Lunet Proton Mobile".into(),
        _ => CONFLICT.into(),
    })
}
