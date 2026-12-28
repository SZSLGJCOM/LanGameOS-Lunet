//! 「重新获取 Steam 客户端」 (`SelfRepairPlan.steamRefetch`): delete the Steam client's own files
//! so its updater downloads and installs the client again at the next Steam start, while the
//! installed games (`steamapps/`), the user data (`userdata/`, `config/`, `local.vdf`, `ssfn*`)
//! and the logs and caches stay.
//!
//! Only allow-listed entries go, all seen in a K50 Steam directory (`package/` listing and
//! `steamrtarm64/` module list of the 2026-11-12 repro, bootstrap log):
//! - [`SteamRefetchScope::Package`] (default): the client's downloaded archives
//!   (`package/*.zip*`), its install record (`package/steam_client_*.installed` / `.manifest`)
//!   and `package/steam_client_metrics.bin`. Without the install record the updater finds
//!   "installed version" unset and installs the whole client again, overwriting its files.
//! - [`SteamRefetchScope::Client`]: also the installed client trees `linuxarm64/`, `clientui/`,
//!   `steamrtarm32/` and everything in `steamrtarm64/` except the updater itself.
//!
//! `steamrtarm64/steam` and `package/beta` always stay: that binary is the only thing that can
//! fetch the client again (nothing in Lunet bootstraps an empty Steam directory) and the app only
//! offers a Steam session, and picks the internal Steam directory, while it exists.
//!
//! Everything else, known or not, is kept and listed with a reason. Symlinks are never followed:
//! an allow-listed symlink is removed as a link, an allow-listed area that is itself a symlink is
//! left alone. Every path is a fixed name or a directory entry name joined to the Steam root. The
//! entries are first renamed into `.lunet-refetch-trash/` in the Steam root and then deleted; a
//! deletion cut short is finished by the next refetch. Refused while a session lease exists.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::unique_in;
use crate::error::{ComponentError, Result};
use crate::store::Store;

/// The client's updater, relative to the Steam root; never deleted.
pub const STEAM_UPDATER: &str = "steamrtarm64/steam";
/// Where removed entries wait for deletion, in the Steam root.
pub const REFETCH_TRASH: &str = ".lunet-refetch-trash";

/// How much of the client goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SteamRefetchScope {
    /// Downloaded archives and install record only; the updater reinstalls over the old files.
    #[default]
    Package,
    /// Also the installed client trees, except the updater.
    Client,
}

impl SteamRefetchScope {
    /// `None` / `"package"` / `"client"`.
    pub fn parse(name: Option<&str>) -> Result<Self> {
        match name {
            None | Some("package") => Ok(Self::Package),
            Some("client") => Ok(Self::Client),
            Some(other) => Err(ComponentError::InvalidInput(format!("重新获取范围无效：{other}"))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

/// One entry the refetch deletes. `path` is relative to the Steam root, `/`-separated; `bytes`
/// counts what is below it without following symlinks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefetchEntry {
    pub path: String,
    pub kind: EntryKind,
    pub bytes: u64,
}

/// Why an entry stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KeepReason {
    /// `steamapps/`: installed games, their manifests and workshop content.
    Games,
    /// `userdata/`, `config/`, `local.vdf`, `registry.vdf`, `ssfn*`: saves, settings, login.
    UserData,
    /// Logs and caches the client rebuilds (`logs/`, `appcache/`, shader caches, ...).
    Cache,
    /// Written by Lunet (`compatibilitytools.d/`, the Lunet Wine tool).
    Lunet,
    /// The updater and the channel file, or the area holding them.
    Updater,
    /// An allow-listed area that is a symlink: never followed, never removed.
    Symlink,
    /// Not known to be part of the client.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptEntry {
    pub path: String,
    pub reason: KeepReason,
}

/// What [`Store::steam_refetch`] would delete and keep.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamRefetchPlan {
    pub scope: SteamRefetchScope,
    /// `steamrtarm64/steam` is a regular file; without it the refetch is refused.
    pub updater_present: bool,
    pub remove: Vec<RefetchEntry>,
    pub remove_bytes: u64,
    pub keep: Vec<KeptEntry>,
}

/// What [`Store::steam_refetch`] deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamRefetchReport {
    pub scope: SteamRefetchScope,
    pub removed: u32,
    pub freed: u64,
}

/// Installed client trees removed whole by [`SteamRefetchScope::Client`].
const CLIENT_TREES: [&str; 3] = ["clientui", "linuxarm64", "steamrtarm32"];

impl Store {
    /// The plan only; changes nothing (also allowed while a session runs).
    pub fn steam_refetch_plan(&self, steam_dir: &Path, scope: SteamRefetchScope) -> Result<SteamRefetchPlan> {
        plan(&steam_root(steam_dir)?, scope)
    }

    /// Rebuild the plan and delete what it lists. Refused while a session lease exists and when
    /// the updater is missing (then the directory may not be a Steam directory, and nothing
    /// could fetch the client again).
    pub fn steam_refetch(&self, steam_dir: &Path, scope: SteamRefetchScope) -> Result<SteamRefetchReport> {
        self.ensure_no_session()?;
        let root = steam_root(steam_dir)?;
        let plan = plan(&root, scope)?;
        if !plan.updater_present {
            return Err(ComponentError::InvalidInput(format!(
                "Steam 目录里没有 {STEAM_UPDATER}，不能重新获取客户端"
            )));
        }
        let trash = root.join(REFETCH_TRASH);
        if fs::symlink_metadata(&trash).is_ok_and(|m| !m.is_dir()) {
            remove_link(&trash)?;
        }
        fs::create_dir_all(&trash)?;
        let mut report = SteamRefetchReport { scope, removed: 0, freed: 0 };
        for entry in &plan.remove {
            if entry.path != REFETCH_TRASH {
                let path = root.join(&entry.path);
                fs::rename(&path, unique_in(&trash, &path))?;
                report.removed += 1;
            }
            report.freed += entry.bytes;
        }
        crate::consistency::remove_tree(&trash)?;
        Ok(report)
    }
}

/// The Steam root: absolute and a real directory (not a symlink).
fn steam_root(dir: &Path) -> Result<PathBuf> {
    let real_dir = fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    if dir.is_absolute() && real_dir {
        Ok(dir.to_path_buf())
    } else {
        Err(ComponentError::InvalidInput(format!("Steam 目录无效：{}", dir.display())))
    }
}

fn plan(root: &Path, scope: SteamRefetchScope) -> Result<SteamRefetchPlan> {
    let updater_present = fs::symlink_metadata(root.join(STEAM_UPDATER)).is_ok_and(|m| m.is_file());
    let mut remove = Vec::new();
    let mut keep = Vec::new();
    if let Some(trash) = entry(root, REFETCH_TRASH)? {
        remove.push(trash);
    }
    area(root, "package", |name, kind| kind != EntryKind::Dir && is_package_download(name), &mut remove, &mut keep)?;
    if scope == SteamRefetchScope::Client {
        area(root, "steamrtarm64", |name, _| name != "steam", &mut remove, &mut keep)?;
        for name in CLIENT_TREES {
            remove.extend(entry(root, name)?);
        }
    }
    let mut names: Vec<String> = read_names(root)?;
    names.retain(|name| {
        name != REFETCH_TRASH
            && !remove.iter().any(|e| e.path == *name)
            && !keep.iter().any(|k| k.path == *name)
    });
    keep.extend(names.into_iter().map(|name| KeptEntry { reason: keep_reason(&name), path: name }));
    remove.sort_by(|a, b| a.path.cmp(&b.path));
    keep.sort_by(|a, b| a.path.cmp(&b.path));
    let remove_bytes = remove.iter().map(|e| e.bytes).sum();
    Ok(SteamRefetchPlan { scope, updater_present, remove, remove_bytes, keep })
}

/// The children of the area `dir` that `pick` selects go; the area itself and
/// the other children are kept. A symlinked area is kept whole and not entered.
fn area(
    root: &Path,
    dir: &str,
    pick: impl Fn(&str, EntryKind) -> bool,
    remove: &mut Vec<RefetchEntry>,
    keep: &mut Vec<KeptEntry>,
) -> Result<()> {
    let meta = match fs::symlink_metadata(root.join(dir)) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        let reason = if meta.file_type().is_symlink() { KeepReason::Symlink } else { KeepReason::Unknown };
        keep.push(KeptEntry { path: dir.into(), reason });
        return Ok(());
    }
    keep.push(KeptEntry { path: dir.into(), reason: KeepReason::Updater });
    for name in read_names(&root.join(dir))? {
        let rel = format!("{dir}/{name}");
        match entry(root, &rel)? {
            Some(e) if pick(&name, e.kind) => remove.push(e),
            Some(_) => {
                let reason = if matches!(rel.as_str(), STEAM_UPDATER | "package/beta") {
                    KeepReason::Updater
                } else {
                    KeepReason::Unknown
                };
                keep.push(KeptEntry { path: rel, reason });
            }
            None => {}
        }
    }
    Ok(())
}

/// A downloaded client archive or the client's install record, by the names in `package/`.
fn is_package_download(name: &str) -> bool {
    let record = name.starts_with("steam_client_") && (name.ends_with(".installed") || name.ends_with(".manifest"));
    name.contains(".zip") || record || name == "steam_client_metrics.bin"
}

fn keep_reason(name: &str) -> KeepReason {
    match name {
        "steamapps" => KeepReason::Games,
        "userdata" | "config" | "local.vdf" | "registry.vdf" => KeepReason::UserData,
        _ if name.starts_with("ssfn") => KeepReason::UserData,
        "logs" | "appcache" | "depotcache" | "dumps" => KeepReason::Cache,
        _ if name.starts_with("shader_cache_temp_dir") => KeepReason::Cache,
        "compatibilitytools.d" => KeepReason::Lunet,
        _ => KeepReason::Unknown,
    }
}

/// `rel` below `root` without following a symlink, or `None` when absent.
fn entry(root: &Path, rel: &str) -> Result<Option<RefetchEntry>> {
    let path = root.join(rel);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let kind = if meta.file_type().is_symlink() {
        EntryKind::Symlink
    } else if meta.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    Ok(Some(RefetchEntry { path: rel.into(), kind, bytes: super::disk_usage(&path) }))
}

/// Entry names of `dir`, sorted (not UTF-8 names are skipped: they are never on the allow-list).
fn read_names(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        if let Ok(name) = entry?.file_name().into_string() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// Remove a symlink (or file) itself; a directory symlink on Windows needs `remove_dir`.
fn remove_link(path: &Path) -> io::Result<()> {
    fs::remove_file(path).or_else(|_| fs::remove_dir(path))
}

#[cfg(test)]
#[path = "steam_refetch_tests.rs"]
mod steam_refetch_tests;
