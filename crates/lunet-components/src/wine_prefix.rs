//! DXVK / VKD3D-Proton DLLs in the guest's Wine prefix.
//!
//! At session start [`sync_dlls`] makes `drive_c/windows/system32` (64-bit) and
//! `drive_c/windows/syswow64` (32-bit) hold exactly the DLLs of the session's pinned DXVK and
//! VKD3D-Proton trees, the same layout DXVK's own setup script produces. Sources are the
//! content-addressed trees of the [`SessionSnapshot`], so the prefix always matches the pinned
//! snapshot, never whatever is selected later.
//!
//! - Idempotent: when the record names the same pinned digests and every placed file is still
//!   byte-identical to its source, nothing is written.
//! - Rollback: a file the prefix already had (Wine's builtin stub, say) is moved to
//!   `.lunet-dll-backup/<rel>` before it is replaced and moved back when the DLL is removed
//!   again. Before touching anything the full set of affected paths is journaled in
//!   `.lunet-dlls.pending`; a failure undoes the attempt at once and a crash is undone by the
//!   next sync, so the prefix ends either fully placed or back to its own files.
//!
//! Tree layout (DXVK and VKD3D-Proton release archives): `x64/*.dll` → system32, `x32/*.dll`
//! (DXVK) or `x86/*.dll` (VKD3D-Proton) → syswow64.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::direct_launch::{PeMachine, wine_has_pe_dir, wine_pe_paths};
use crate::error::{ComponentError, Result};
use crate::manifest::Slot;
use crate::session::SessionSnapshot;
use crate::store::{remove_if_present, write_atomic};

/// Guest path of the session's Wine prefix (`WINEPREFIX`).
pub const GUEST_PREFIX_DIR: &str = "/opt/lunet/prefix";
const SYSTEM32: &str = "drive_c/windows/system32";
const SYSWOW64: &str = "drive_c/windows/syswow64";
const RECORD: &str = ".lunet-dlls.json";
const PENDING: &str = ".lunet-dlls.pending";
const BACKUP: &str = ".lunet-dll-backup";

/// One DLL lunet put into the prefix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlacedDll {
    /// Prefix-relative path, e.g. `drive_c/windows/system32/d3d11.dll`.
    pub path: String,
    /// The prefix had its own file there; it lives in the backup until restored.
    pub had_original: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    /// `slot=id@sha256` of every pinned DLL source, sorted.
    components: Vec<String>,
    files: Vec<PlacedDll>,
}

/// What [`sync_dlls`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DllSync {
    /// The prefix already matched the snapshot.
    Unchanged,
    /// DLLs were (re)placed; `placed` files now come from the snapshot.
    Updated { placed: usize },
}

/// Fault injection for tests: called before placing the n-th DLL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum PlaceFault {
    None,
    /// The copy fails; the sync rolls back.
    Fail,
    /// The process dies here; nothing is cleaned up.
    Crash,
}

/// Host directory of a prefix for `profile` under the component store root.
pub fn prefix_dir(store_root: &Path, profile: crate::session::GuestProfile) -> PathBuf {
    store_root.join("prefixes").join(profile.name())
}

/// Place the snapshot's DXVK / VKD3D-Proton DLLs into `prefix` (see the module docs).
pub fn sync_dlls(prefix: &Path, snapshot: &SessionSnapshot) -> Result<DllSync> {
    sync_dlls_with(prefix, snapshot, &|_| PlaceFault::None)
}

pub(crate) fn sync_dlls_with(
    prefix: &Path,
    snapshot: &SessionSnapshot,
    faults: &dyn Fn(usize) -> PlaceFault,
) -> Result<DllSync> {
    fs::create_dir_all(prefix)?;
    recover(prefix)?;
    let (components, wanted) = desired(snapshot)?;
    let old = read_record(prefix)?;
    if old.components == components && unchanged(prefix, &old, &wanted) {
        return Ok(DllSync::Unchanged);
    }
    // had_original is judged against the prefix's own state: a path lunet placed before keeps
    // its recorded answer (its current file is lunet's, not the prefix's).
    let new: Vec<PlacedDll> = wanted
        .keys()
        .map(|path| PlacedDll {
            had_original: match old.files.iter().find(|f| &f.path == path) {
                Some(f) => f.had_original,
                None => prefix.join(path).exists(),
            },
            path: path.clone(),
        })
        .collect();
    let mut affected: BTreeMap<String, PlacedDll> = BTreeMap::new();
    for f in old.files.iter().chain(&new) {
        affected.entry(f.path.clone()).or_insert_with(|| f.clone());
    }
    let pending = Record { components: Vec::new(), files: affected.into_values().collect() };
    write_atomic(&prefix.join(PENDING), &serde_json::to_vec_pretty(&pending)?)?;
    restore_all(prefix, &pending.files)?;
    write_atomic(&prefix.join(RECORD), &serde_json::to_vec_pretty(&Record::default())?)?;
    for (n, f) in new.iter().enumerate() {
        let placed = match faults(n) {
            PlaceFault::None => place(prefix, f, &wanted[&f.path]),
            PlaceFault::Fail => Err(io::Error::other(format!("injected failure placing {}", f.path))),
            PlaceFault::Crash => return Err(ComponentError::Crashed),
        };
        if let Err(e) = placed {
            restore_all(prefix, &pending.files)?;
            remove_if_present(&prefix.join(PENDING))?;
            return Err(ComponentError::Io(e));
        }
    }
    let record = Record { components, files: new };
    write_atomic(&prefix.join(RECORD), &serde_json::to_vec_pretty(&record)?)?;
    remove_if_present(&prefix.join(PENDING))?;
    Ok(DllSync::Updated { placed: record.files.len() })
}

/// Put every lunet DLL back to the prefix's own file (or remove it). Idempotent.
pub fn restore(prefix: &Path) -> Result<()> {
    recover(prefix)?;
    let old = read_record(prefix)?;
    restore_all(prefix, &old.files)?;
    remove_if_present(&prefix.join(RECORD))?;
    Ok(())
}

/// Undo an interrupted sync.
fn recover(prefix: &Path) -> Result<()> {
    let path = prefix.join(PENDING);
    let Ok(bytes) = fs::read(&path) else { return Ok(()) };
    let pending: Record = serde_json::from_slice(&bytes)?;
    restore_all(prefix, &pending.files)?;
    write_atomic(&prefix.join(RECORD), &serde_json::to_vec_pretty(&Record::default())?)?;
    remove_if_present(&path)?;
    Ok(())
}

fn read_record(prefix: &Path) -> Result<Record> {
    match fs::read(prefix.join(RECORD)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Record::default()),
        Err(e) => Err(e.into()),
    }
}

/// Whether a pinned Wine tree is an ARM64EC / ARM64X / native AArch64 Wine build.
///
/// Proton can ship both x86 and ARM64 launchers next to the same PE directories. The pinned
/// ELF decides. Before unpacking, only the dedicated ARM64 path identifies that launcher.
/// Keep the directory fallback for single-architecture Wine trees with wrapper scripts.
pub fn wine_tree_is_arm64ec(wine: &crate::session::Pinned) -> bool {
    use std::io::Read as _;
    if let Some(entry) = wine.entry.as_deref() {
        let mut hdr = [0u8; 20];
        match fs::File::open(wine.tree.join(entry)).and_then(|mut f| f.read_exact(&mut hdr)) {
            Ok(()) if hdr.starts_with(b"\x7fELF") => {
                // ELF64, little endian, EM_AARCH64.
                return hdr[4] == 2 && hdr[5] == 1 && u16::from_le_bytes([hdr[18], hdr[19]]) == 183;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && entry == "files/bin-arm64/wine" => {
                return true;
            }
            _ => {}
        }
    }
    wine_has_pe_dir(&wine.tree, PeMachine::Arm64)
}

/// Whether this snapshot should prefer ARM64EC/ARM64X PE DLLs and sync `Slot::FexDll`.
///
/// When `Slot::Wine` is pinned, its real architecture decides — preventing an x86_64 Wine prefix
/// from ever receiving ARM64EC PE DLLs just because `Slot::FexDll` is installed in the store,
/// while still selecting ARM64EC DXVK/VKD3D for an ARM64EC Wine build that bundles FEX DLLs.
fn snapshot_prefers_arm64ec(snapshot: &SessionSnapshot) -> bool {
    match snapshot.get(Slot::Wine) {
        Some(wine) => wine_tree_is_arm64ec(wine),
        None => snapshot.get(Slot::FexDll).is_some(),
    }
}

/// Prefix-relative destination → source file, for every DLL of the pinned DXVK / VKD3D / FEX-DLL trees.
fn desired(snapshot: &SessionSnapshot) -> Result<(Vec<String>, BTreeMap<String, PathBuf>)> {
    let mut components = Vec::new();
    let mut wanted = BTreeMap::new();
    let prefer_arm64ec = snapshot_prefers_arm64ec(snapshot);
    // Ordering alone would leak ARM-only DLLs with no x64 counterpart into x86 prefixes.
    let x86_wine = !prefer_arm64ec && snapshot.get(Slot::Wine).is_some();
    for c in &snapshot.components {
        let arches: &[(&str, &str)] = match c.slot {
            Slot::Dxvk if x86_wine => &[("x64", SYSTEM32), ("x32", SYSWOW64)],
            Slot::Vkd3d if x86_wine => &[("x64", SYSTEM32), ("x86", SYSWOW64)],
            Slot::Dxvk if prefer_arm64ec => &[
                ("x64", SYSTEM32),
                ("arm64ec", SYSTEM32),
                ("arm64x", SYSTEM32),
                ("x32", SYSWOW64),
            ],
            Slot::Dxvk => &[
                ("arm64ec", SYSTEM32),
                ("arm64x", SYSTEM32),
                ("x64", SYSTEM32),
                ("x32", SYSWOW64),
            ],
            Slot::Vkd3d if prefer_arm64ec => &[
                ("x64", SYSTEM32),
                ("arm64ec", SYSTEM32),
                ("arm64x", SYSTEM32),
                ("x86", SYSWOW64),
            ],
            Slot::Vkd3d => &[
                ("arm64ec", SYSTEM32),
                ("arm64x", SYSTEM32),
                ("x64", SYSTEM32),
                ("x86", SYSWOW64),
            ],
            Slot::FexDll if prefer_arm64ec => &[
                ("", SYSTEM32),
                ("system32", SYSTEM32),
                ("arm64ec", SYSTEM32),
                ("aarch64-windows", SYSTEM32),
                ("lib/wine/aarch64-windows", SYSTEM32),
            ],
            _ => continue,
        };
        components.push(format!("{}={}@{}", c.slot.name(), c.id, c.sha256));
        let mut found = 0;
        for (arch, dest) in arches {
            let dir = if arch.is_empty() { c.tree.clone() } else { c.tree.join(arch) };
            let Ok(entries) = fs::read_dir(dir) else { continue };
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.to_ascii_lowercase().ends_with(".dll") || !entry.file_type()?.is_file() {
                    continue;
                }
                found += 1;
                wanted.insert(format!("{dest}/{}", name.to_ascii_lowercase()), entry.path());
            }
        }
        if found == 0 {
            let label = arches
                .iter()
                .map(|(a, _)| if a.is_empty() { "根目录" } else { *a })
                .collect::<Vec<_>>()
                .join("/ 或 ");
            return Err(ComponentError::Archive(format!("{} 不含 DLL（应有 {}/ 目录）", c.id, label)));
        }
    }
    components.sort();
    Ok((components, wanted))
}

fn files_equal(a: &Path, b: &Path, buf_a: &mut [u8], buf_b: &mut [u8]) -> bool {
    use std::io::Read as _;
    let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) else {
        return false;
    };
    if !ma.is_file() || !mb.is_file() || ma.len() != mb.len() {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (fs::File::open(a), fs::File::open(b)) else {
        return false;
    };
    loop {
        let Ok(na) = fa.read(buf_a) else {
            return false;
        };
        if na == 0 {
            return fb.read(&mut buf_b[..1]).ok() == Some(0);
        }
        if fb.read_exact(&mut buf_b[..na]).is_err() || buf_a[..na] != buf_b[..na] {
            return false;
        }
    }
}

fn unchanged(prefix: &Path, record: &Record, wanted: &BTreeMap<String, PathBuf>) -> bool {
    if record.files.len() != wanted.len() {
        return false;
    }
    let mut buf_a = vec![0u8; 32 * 1024];
    let mut buf_b = vec![0u8; 32 * 1024];
    record.files.iter().all(|f| {
        wanted
            .get(&f.path)
            .is_some_and(|src| files_equal(&prefix.join(&f.path), src, &mut buf_a, &mut buf_b))
    })
}

fn place(prefix: &Path, f: &PlacedDll, src: &Path) -> io::Result<()> {
    let dest = prefix.join(&f.path);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    if f.had_original {
        let backup = prefix.join(BACKUP).join(&f.path);
        if !backup.exists() && dest.exists() {
            if let Some(parent) = backup.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::rename(&dest, &backup)?;
        }
    }
    let tmp = dest.with_extension("dll.lunet-tmp");
    fs::copy(src, &tmp)?;
    fs::rename(&tmp, &dest)
}

/// Return each path to the prefix's own state. Safe to repeat at any point of a sync.
fn restore_all(prefix: &Path, files: &[PlacedDll]) -> io::Result<()> {
    for f in files {
        let dest = prefix.join(&f.path);
        remove_if_present(&dest.with_extension("dll.lunet-tmp"))?;
        if f.had_original {
            let backup = prefix.join(BACKUP).join(&f.path);
            if backup.exists() {
                remove_if_present(&dest)?;
                fs::rename(&backup, &dest)?;
            }
            // No backup yet: the original was never moved and is still in place.
        } else {
            remove_if_present(&dest)?;
        }
    }
    Ok(())
}

/// What [`prepare_winebus`] did to a prefix's `system.reg` / `.update-timestamp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WineBusSync {
    /// Prefix has not created `system.reg` yet.
    Absent,
    /// Prefix already has `PlugPlay` + `winebus` with `DisableUdevd=1` and `DisableHidraw=1`.
    Unchanged,
    /// Prefix's `system.reg` lacked `PlugPlay` or `winebus`; cleared `.update-timestamp` so the
    /// next Wine launch completes `wineboot -u` without touching user saves or games.
    MarkedForRepair,
    /// Added/updated `DisableHidraw=1` and `DisableUdevd=1` under `Services\winebus`.
    Configured,
}

const SYSTEM_REG: &str = "system.reg";
const UPDATE_TIMESTAMP: &str = ".update-timestamp";
const PLUGPLAY_SECTION: &str = "[system\\\\controlset001\\\\services\\\\plugplay]";
const WINEBUS_SECTION: &str = "[system\\\\controlset001\\\\services\\\\winebus]";
const DISABLE_HIDRAW_KEY: &str = "\"disablehidraw\"=";
const DISABLE_UDEVD_KEY: &str = "\"disableudevd\"=";
const DISABLE_HIDRAW_LINE: &str = "\"DisableHidraw\"=dword:00000001";
const DISABLE_UDEVD_LINE: &str = "\"DisableUdevd\"=dword:00000001";

/// Prepare an existing Wine prefix so `winebus.sys` enumerates Lunet's virtual evdev gamepads
/// under Android SELinux (where `udev_monitor_new_from_netlink` is blocked).
///
/// Must run while `wineserver` is not running on `prefix` (session startup). Idempotent and
/// preserves all user saves and unrelated registry keys.
pub fn prepare_winebus(prefix: &Path) -> Result<WineBusSync> {
    let reg_path = prefix.join(SYSTEM_REG);
    let raw = match fs::read_to_string(&reg_path) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => return Ok(WineBusSync::Absent),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(WineBusSync::Absent),
        Err(e) => return Err(e.into()),
    };

    let mut has_plugplay = false;
    let mut winebus_header_idx: Option<usize> = None;
    let mut winebus_end_idx: Option<usize> = None;
    let lines: Vec<&str> = raw.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if winebus_header_idx.is_some() && winebus_end_idx.is_none() {
                winebus_end_idx = Some(i);
            }
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with(PLUGPLAY_SECTION) {
                has_plugplay = true;
            } else if lower.starts_with(WINEBUS_SECTION) && winebus_header_idx.is_none() {
                winebus_header_idx = Some(i);
            }
        }
    }

    let Some(start) = winebus_header_idx else {
        remove_if_present(&prefix.join(UPDATE_TIMESTAMP))?;
        return Ok(WineBusSync::MarkedForRepair);
    };
    if !has_plugplay {
        remove_if_present(&prefix.join(UPDATE_TIMESTAMP))?;
        return Ok(WineBusSync::MarkedForRepair);
    }

    let end = winebus_end_idx.unwrap_or(lines.len());
    let mut has_hidraw_ok = false;
    let mut has_udevd_ok = false;
    let mut hidraw_idx: Option<usize> = None;
    let mut udevd_idx: Option<usize> = None;
    let mut last_non_empty = start;
    for (idx, line) in lines.iter().enumerate().take(end).skip(start + 1) {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            last_non_empty = idx;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with(DISABLE_HIDRAW_KEY) {
            hidraw_idx = Some(idx);
            has_hidraw_ok = lower == "\"disablehidraw\"=dword:00000001";
        } else if lower.starts_with(DISABLE_UDEVD_KEY) {
            udevd_idx = Some(idx);
            has_udevd_ok = lower == "\"disableudevd\"=dword:00000001";
        }
    }
    if has_hidraw_ok && has_udevd_ok {
        return Ok(WineBusSync::Unchanged);
    }

    let line_ending = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_newline = raw.ends_with('\n');
    let mut out = String::with_capacity(raw.len() + 96);
    for (idx, line) in lines.iter().enumerate() {
        let rendered = if Some(idx) == hidraw_idx {
            DISABLE_HIDRAW_LINE
        } else if Some(idx) == udevd_idx {
            DISABLE_UDEVD_LINE
        } else {
            *line
        };
        out.push_str(rendered);
        if idx == last_non_empty {
            if hidraw_idx.is_none() {
                out.push_str(line_ending);
                out.push_str(DISABLE_HIDRAW_LINE);
            }
            if udevd_idx.is_none() {
                out.push_str(line_ending);
                out.push_str(DISABLE_UDEVD_LINE);
            }
        }
        if idx + 1 < lines.len() || trailing_newline {
            out.push_str(line_ending);
        }
    }
    write_atomic(&reg_path, out.as_bytes())?;
    Ok(WineBusSync::Configured)
}

/// What [`prepare_wow64_fex`] did to a prefix's `system.reg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wow64FexSync {
    /// Prefix has not created `system.reg` yet.
    Absent,
    /// Not an ARM64EC Wine session or no FEX translation DLLs are present.
    Skipped,
    /// `system.reg` already points `Wow64\amd64` / `Wow64\x86` at the installed FEX DLL(s).
    Unchanged,
    /// Added or updated `[Software\\Microsoft\\Wow64\\amd64]` / `[Software\\Microsoft\\Wow64\\x86]`.
    Configured,
}

const WOW64_AMD64_HEADER: &str = "[Software\\\\Microsoft\\\\Wow64\\\\amd64]";
const WOW64_X86_HEADER: &str = "[Software\\\\Microsoft\\\\Wow64\\\\x86]";
const FEX_ARM64EC_DLL: &str = "libarm64ecfex.dll";
const FEX_WOW64_DLL: &str = "libwow64fex.dll";

fn fex_dll_present(prefix: &Path, snapshot: &SessionSnapshot, dll_name: &str) -> bool {
    prefix.join(SYSTEM32).join(dll_name).is_file()
        || snapshot.get(Slot::Wine).is_some_and(|wine| {
            wine_pe_paths(&wine.tree, PeMachine::Arm64).any(|dir| dir.join(dll_name).is_file())
        })
}

/// Ensure a Wine `system.reg` section sets `@="<value>"` (updating in place or appending cleanly).
/// Returns `true` if `content` was modified.
fn upsert_reg_default_string(content: &mut String, section_header: &str, value: &str) -> bool {
    let want_line = format!("@=\"{value}\"");
    let section_lower = section_header.to_ascii_lowercase();
    let line_ending = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_newline = content.ends_with('\n');
    let lines: Vec<&str> = content.lines().collect();

    let mut header_idx: Option<usize> = None;
    let mut end_idx: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if header_idx.is_some() && end_idx.is_none() {
                end_idx = Some(i);
            }
            if trimmed.to_ascii_lowercase().starts_with(&section_lower) && header_idx.is_none() {
                header_idx = Some(i);
            }
        }
    }

    let Some(start) = header_idx else {
        if !content.is_empty() && !content.ends_with('\n') {
            content.push_str(line_ending);
        }
        if !content.ends_with("\n\n") && !content.ends_with("\r\n\r\n") {
            content.push_str(line_ending);
        }
        content.push_str(section_header);
        content.push_str(" 1");
        content.push_str(line_ending);
        content.push_str(&want_line);
        content.push_str(line_ending);
        return true;
    };

    let end = end_idx.unwrap_or(lines.len());
    let mut default_idx: Option<usize> = None;
    let mut last_non_empty = start;
    for (idx, line) in lines.iter().enumerate().take(end).skip(start + 1) {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            last_non_empty = idx;
        }
        if trimmed.starts_with("@=") {
            default_idx = Some(idx);
            if trimmed == want_line {
                return false;
            }
        }
    }

    let mut out = String::with_capacity(content.len() + want_line.len() + 8);
    for (idx, line) in lines.iter().enumerate() {
        let rendered = if Some(idx) == default_idx {
            want_line.as_str()
        } else {
            *line
        };
        out.push_str(rendered);
        if idx == last_non_empty && default_idx.is_none() {
            out.push_str(line_ending);
            out.push_str(&want_line);
        }
        if idx + 1 < lines.len() || trailing_newline {
            out.push_str(line_ending);
        }
    }
    *content = out;
    true
}

/// Configure upstream Wine 11's ARM64EC / WoW64 emulator DLL registry keys in `system.reg`:
/// - `[Software\\Microsoft\\Wow64\\amd64]` `@="libarm64ecfex.dll"`
/// - `[Software\\Microsoft\\Wow64\\x86]` `@="libwow64fex.dll"`
///
/// Runs host-side alongside [`prepare_winebus`] while no `wineserver` is active on `prefix`.
pub fn prepare_wow64_fex(prefix: &Path, snapshot: &SessionSnapshot) -> Result<Wow64FexSync> {
    if !snapshot_prefers_arm64ec(snapshot) {
        return Ok(Wow64FexSync::Skipped);
    }
    let has_amd64 = fex_dll_present(prefix, snapshot, FEX_ARM64EC_DLL);
    let has_x86 = fex_dll_present(prefix, snapshot, FEX_WOW64_DLL);
    if !has_amd64 && !has_x86 {
        return Ok(Wow64FexSync::Skipped);
    }
    let reg_path = prefix.join(SYSTEM_REG);
    let mut raw = match fs::read_to_string(&reg_path) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => return Ok(Wow64FexSync::Absent),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Wow64FexSync::Absent),
        Err(e) => return Err(e.into()),
    };
    let mut changed = false;
    if has_amd64 {
        changed |= upsert_reg_default_string(&mut raw, WOW64_AMD64_HEADER, FEX_ARM64EC_DLL);
    }
    if has_x86 {
        changed |= upsert_reg_default_string(&mut raw, WOW64_X86_HEADER, FEX_WOW64_DLL);
    }
    if !changed {
        return Ok(Wow64FexSync::Unchanged);
    }
    write_atomic(&reg_path, raw.as_bytes())?;
    Ok(Wow64FexSync::Configured)
}

#[cfg(test)]
#[path = "wine_prefix_tests.rs"]
mod tests;
