//! Store upkeep the user triggers: Wine prefix reset, storage usage and explicit garbage
//! collection.
//!
//! A prefix reset moves the prefix into `prefixes/.trash/` with one rename (so a session started
//! afterwards always sees either the old prefix or none, never a half-deleted one), then deletes
//! it; a deletion interrupted by a crash is finished by [`crate::store::Store::recover`]. Both
//! the reset and the collection refuse while a session lease exists, because the running guest
//! uses the prefix and its pinned trees.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::error::{ComponentError, Result};
use crate::game_config::{GameConfig, reset_game_prefix_dirs, session_prefix_dir};
use crate::manifest::safe_name;
use crate::session::GuestProfile;
use crate::store::Store;

const TRASH: &str = ".trash";

/// Bytes on disk below `path` (symlinks are not followed; unreadable entries count as 0).
pub fn disk_usage(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries.filter_map(|e| e.ok()).map(|e| disk_usage(&e.path())).sum()
}

/// Delete everything left in `prefixes/.trash` (an interrupted reset).
pub(crate) fn empty_trash(store_root: &Path) -> io::Result<()> {
    crate::consistency::remove_tree(&store_root.join("prefixes").join(TRASH))
}

/// Storage used by the component store, per area, in bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    /// Verified payload archives (`store/`).
    pub payloads: u64,
    /// Unpacked component trees and imported rootfs trees (`trees/`).
    pub trees: u64,
    /// Partial downloads (`downloads/`).
    pub downloads: u64,
    /// Wine prefixes, shared and per game (`prefixes/`).
    pub prefixes: u64,
    /// Persistent Mesa / DXVK / VKD3D / FEX caches (`caches/`).
    #[serde(default)]
    pub caches: u64,
    pub total: u64,
}

/// What [`Store::collect`] removed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GcReport {
    pub freed: u64,
}

/// Persistent shader/code cache disk usage for one game (plus shared Mesa cache).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameCacheStats {
    pub dxvk_bytes: u64,
    pub vkd3d_bytes: u64,
    pub fex_bytes: u64,
    pub mesa_bytes: u64,
    pub game_bytes: u64,
    pub total_bytes: u64,
}

impl Store {
    pub fn ensure_no_session(&self) -> Result<()> {
        // Any lease file counts, even one that no longer parses: the session may still run.
        if !self.has_lease_files() {
            Ok(())
        } else {
            Err(ComponentError::SessionActive)
        }
    }

    fn has_lease_files(&self) -> bool {
        fs::read_dir(self.root().join("sessions")).is_ok_and(|mut d| d.next().is_some())
    }

    /// Delete the Wine prefix of `profile` (or the game's own prefix). A Steam AppID of the
    /// Steam client or a direct launch clears both `prefixes/steam.games/<id>` and
    /// `prefixes/vkcube.games/<id>` (an absent side is skipped). Returns whether any directory
    /// was removed; if any existing side fails, the other successful removals are kept and the
    /// error lists what was cleared and what failed. Refused while a session lease exists.
    pub fn reset_prefix(&self, profile: GuestProfile, game: Option<&str>) -> Result<PrefixReset> {
        if let Some(id) = game.filter(|id| !safe_name(id, 64)) {
            return Err(ComponentError::InvalidGameConfig(format!("游戏 id 非法：{id:?}")));
        }
        self.ensure_no_session()?;
        let targets: Vec<(GuestProfile, PathBuf)> = match game {
            Some(id) => reset_game_prefix_dirs(self.root(), profile, id),
            None => vec![(profile, session_prefix_dir(self.root(), profile, None))],
        };

        if targets.len() == 1 {
            let (kind, prefix) = &targets[0];
            return match self.trash_prefix(prefix) {
                Ok(true) => Ok(PrefixReset { reset: true, cleared: vec![kind.name().to_string()], skipped: vec![] }),
                Ok(false) => Ok(PrefixReset { reset: false, cleared: vec![], skipped: vec![kind.name().to_string()] }),
                Err(e) => Err(e),
            };
        }

        let mut cleared = Vec::new();
        let mut skipped = Vec::new();
        let mut failed = Vec::new();
        for (kind, prefix) in &targets {
            match self.trash_prefix(prefix) {
                Ok(true) => cleared.push(*kind),
                Ok(false) => skipped.push(*kind),
                Err(e) => failed.push((*kind, e)),
            }
        }
        if !failed.is_empty() {
            return Err(ComponentError::PrefixReset(format_partial(&cleared, &skipped, &failed)));
        }
        Ok(PrefixReset {
            reset: !cleared.is_empty(),
            cleared: cleared.iter().map(|p| p.name().to_string()).collect(),
            skipped: skipped.iter().map(|p| p.name().to_string()).collect(),
        })
    }

    /// Move `prefix` into `prefixes/.trash` and delete the trash. Returns whether it existed.
    fn trash_prefix(&self, prefix: &Path) -> Result<bool> {
        if fs::symlink_metadata(prefix).is_err() {
            return Ok(false);
        }
        let trash = self.root().join("prefixes").join(TRASH);
        fs::create_dir_all(&trash)?;
        let target = unique_in(&trash, prefix);
        fs::rename(prefix, &target)?;
        empty_trash(self.root())?;
        Ok(true)
    }

    /// Bytes used per area.
    pub fn usage(&self) -> Usage {
        let area = |name: &str| disk_usage(&self.root().join(name));
        let mut usage = Usage {
            payloads: area("store"),
            trees: area("trees"),
            downloads: area("downloads"),
            prefixes: area("prefixes"),
            caches: area("caches"),
            total: 0,
        };
        usage.total = usage.payloads + usage.trees + usage.downloads + usage.prefixes + usage.caches;
        usage
    }

    /// Clear persistent shader, pipeline, and FEX code caches (`caches/`). Refused while a
    /// session lease exists.
    pub fn clear_caches(&self) -> Result<GcReport> {
        self.recover()?;
        self.ensure_no_session()?;
        let dir = self.root().join("caches");
        let freed = disk_usage(&dir);
        crate::consistency::remove_tree(&dir)?;
        Ok(GcReport { freed })
    }

    /// Measure persistent cache usage (`dxvk`, `vkd3d`, `fex` for `game`, plus shared `mesa`).
    pub fn game_cache_stats(&self, game: &str) -> Result<GameCacheStats> {
        if !safe_name(game, 64) {
            return Err(ComponentError::InvalidGameConfig(format!("游戏 id 非法：{game:?}")));
        }
        let scope = format!("game-{game}");
        let host_root = self.root().join("caches");
        let dxvk_bytes = disk_usage(&host_root.join("dxvk").join(&scope));
        let vkd3d_bytes = disk_usage(&host_root.join("vkd3d").join(&scope));
        let fex_bytes = disk_usage(&host_root.join("fex").join(&scope));
        let mesa_bytes = disk_usage(&host_root.join("mesa"));
        let game_bytes = dxvk_bytes + vkd3d_bytes + fex_bytes;
        Ok(GameCacheStats {
            dxvk_bytes,
            vkd3d_bytes,
            fex_bytes,
            mesa_bytes,
            game_bytes,
            total_bytes: game_bytes + mesa_bytes,
        })
    }

    /// Clear per-game DXVK/VKD3D/FEX caches (`caches/{dxvk,vkd3d,fex}/game-<id>`), leaving
    /// other games and shared Mesa caches untouched. Refused while a session lease exists.
    pub fn clear_game_cache(&self, game: &str) -> Result<GcReport> {
        if !safe_name(game, 64) {
            return Err(ComponentError::InvalidGameConfig(format!("游戏 id 非法：{game:?}")));
        }
        self.recover()?;
        self.ensure_no_session()?;
        let scope = format!("game-{game}");
        let host_root = self.root().join("caches");
        let mut freed = 0u64;
        for kind in ["dxvk", "vkd3d", "fex"] {
            let dir = host_root.join(kind).join(&scope);
            freed += disk_usage(&dir);
            crate::consistency::remove_tree(&dir)?;
        }
        Ok(GcReport { freed })
    }

    /// Remove every payload and tree the state does not reference (old versions, interrupted
    /// unpacks) plus a leftover prefix trash. Refused while a session runs.
    pub fn collect(&self) -> Result<GcReport> {
        self.recover()?;
        self.ensure_no_session()?;
        let trash = disk_usage(&self.root().join("prefixes").join(TRASH));
        empty_trash(self.root())?;
        let freed = self.prune_keeping(&BTreeSet::new())?;
        Ok(GcReport { freed: freed + trash })
    }

    /// 「恢复全部设置」 for the store side: per-game overrides (`games/`) and button layouts
    /// (`input/`) go back to their defaults. Both folders move into [`SETTINGS_BACKUP`] with one
    /// rename each (replacing an older backup), so [`Self::restore_settings`] can undo the last
    /// reset. A game that had its own Wine prefix keeps only `separatePrefix`, so it still finds
    /// its saves. Component selection and holds stay: they decide which downloaded components the
    /// garbage collection keeps. Refused while a session lease exists.
    pub fn reset_settings(&self) -> Result<SettingsReset> {
        self.reset_settings_with_id(None)
    }

    /// Publish the optional Android preferences digest in the same rename as games and input.
    pub fn reset_settings_with_id(&self, id: Option<&str>) -> Result<SettingsReset> {
        if let Some(id) = id {
            validate_settings_id(id)?;
        }
        self.recover()?;
        self.ensure_no_session()?;
        let root = self.root();
        let backup = root.join(SETTINGS_BACKUP);
        let work = root.join(SETTINGS_WORK);
        let pending = work.join("pending");
        if settings_dir(&work)? && settings_dir(&pending)? {
            return Err(ComponentError::InvalidInput("上次重置未完成，请先撤销重置".into()));
        }

        // Build the replacement settings before touching either the active files or the last undo.
        let previous = settings_dir(&backup)?;
        for name in SETTINGS_DIRS {
            settings_dir(&root.join(name))?;
        }
        crate::consistency::remove_tree(&work)?;
        fs::create_dir(&work)?;
        let mut report = SettingsReset::default();
        for (profile, file) in json_files(&root.join("games"), 2)? {
            report.game_configs += 1;
            let config: GameConfig = serde_json::from_slice(&fs::read(&file)?).map_err(|_| {
                ComponentError::InvalidGameConfig("无法确认游戏存档位置，已保留原有设置和撤销记录".into())
            })?;
            if config.separate_prefix {
                let kept = GameConfig { separate_prefix: true, ..GameConfig::default() };
                let target = work.join("games").join(&profile).join(file.file_name().unwrap_or_default());
                fs::create_dir_all(target.parent().expect("config has parent"))?;
                crate::store::write_atomic(&target, &serde_json::to_vec_pretty(&kept)?)?;
                report.kept_prefixes += 1;
            }
        }
        report.input_profiles = json_files(&root.join("input"), 1)?.len() as u32;

        // The final rename publishes the new undo record. Until then, pending holds every
        // original moved out of the way, even if rollback itself is interrupted.
        fs::create_dir(&pending)?;
        let commit = || -> Result<()> {
            if let Some(id) = id {
                crate::store::write_atomic(&pending.join(SETTINGS_ID), id.as_bytes())?;
            }
            for name in SETTINGS_DIRS {
                let current = root.join(name);
                if settings_dir(&current)? {
                    fs::rename(current, pending.join(name))?;
                }
            }
            if report.kept_prefixes > 0 {
                fs::rename(work.join("games"), root.join("games"))?;
            }
            if previous {
                fs::rename(&backup, work.join("previous"))?;
            }
            fs::rename(&pending, &backup)?;
            Ok(())
        };
        if let Err(error) = commit() {
            cancel_settings_reset(root, &work)?;
            return Err(error);
        }
        // Publication already succeeded. The next reset retries any leftover cleanup
        // before staging new files, so a cleanup error must not abort the app-side reset.
        if let Err(error) = crate::consistency::remove_tree(&work) {
            eprintln!("lunet-components: previous settings backup cleanup deferred: {error}");
        }
        Ok(report)
    }

    /// Undo the last [`Self::reset_settings`]: the saved folders replace the current ones.
    /// Returns false when there is no backup. Refused while a session lease exists.
    pub fn restore_settings(&self) -> Result<bool> {
        self.recover()?;
        self.ensure_no_session()?;
        let root = self.root();
        let state = self.settings_backup()?;
        if state.interrupted {
            cancel_settings_reset(root, &root.join(SETTINGS_WORK))?;
        } else if state.backup {
            restore_settings_dirs(root, &root.join(SETTINGS_BACKUP))?;
        }
        Ok(state.backup)
    }

    /// An interrupted reset must be rolled back without consuming the previous undo.
    pub fn settings_backup(&self) -> Result<SettingsBackup> {
        let work = self.root().join(SETTINGS_WORK);
        if settings_dir(&work)? && settings_dir(&work.join("pending"))? {
            return Ok(SettingsBackup { backup: true, interrupted: true, id: None });
        }
        let backup = self.root().join(SETTINGS_BACKUP);
        if !settings_dir(&backup)? {
            return Ok(SettingsBackup::default());
        }
        let path = backup.join(SETTINGS_ID);
        let id = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() == 64 => {
                let id = fs::read_to_string(path)?;
                validate_settings_id(&id)?;
                Some(id)
            }
            Ok(_) => return Err(ComponentError::InvalidInput(INVALID_SETTINGS_ID.into())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(SettingsBackup { backup: true, interrupted: false, id })
    }
}

#[derive(Debug, Default, Serialize)]
pub struct SettingsBackup {
    pub backup: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

const SETTINGS_ID: &str = "prefs.sha256";
const INVALID_SETTINGS_ID: &str = "无法确认设置备份，已保留原文件";

fn validate_settings_id(id: &str) -> Result<()> {
    if id.len() != 64 || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(ComponentError::InvalidInput(INVALID_SETTINGS_ID.into()));
    }
    Ok(())
}

/// Folder holding the store settings of the last reset (see [`Store::reset_settings`]).
pub const SETTINGS_BACKUP: &str = "settings-backup";
const SETTINGS_WORK: &str = ".settings-reset";
/// Store folders that only hold user settings.
const SETTINGS_DIRS: [&str; 2] = ["games", "input"];

fn settings_dir(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(ComponentError::InvalidInput("设置目录无效，已保留原文件".into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn cancel_settings_reset(root: &Path, work: &Path) -> Result<()> {
    let previous = work.join("previous");
    if settings_dir(&previous)? {
        fs::rename(previous, root.join(SETTINGS_BACKUP))?;
    }
    restore_settings_dirs(root, &work.join("pending"))?;
    crate::consistency::remove_tree(work)?;
    Ok(())
}

/// A completed move consumes its saved directory. On retry a missing entry is left alone,
/// including when an older version already restored it. Never delete the live copy up front.
fn restore_settings_dirs(root: &Path, backup: &Path) -> Result<()> {
    for name in SETTINGS_DIRS {
        let saved = backup.join(name);
        if !settings_dir(&saved)? {
            continue;
        }
        let current = root.join(name);
        let displaced = unique_in(backup, &current);
        let replacing = settings_dir(&current)?;
        if replacing {
            fs::rename(&current, &displaced)?;
        }
        if let Err(error) = fs::rename(&saved, &current) {
            if replacing {
                fs::rename(displaced, current)?;
            }
            return Err(error.into());
        }
    }
    crate::consistency::remove_tree(backup)?;
    Ok(())
}

/// What [`Store::reset_settings`] reset.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsReset {
    pub game_configs: u32,
    pub input_profiles: u32,
    /// Games whose own Wine prefix stays in use (`separatePrefix` kept).
    pub kept_prefixes: u32,
}

/// `*.json` regular files `depth` levels below `dir` (1: `dir/x.json`, 2: `dir/<sub>/x.json`),
/// with the name of the level-1 folder for depth 2. Symlinks are never followed.
fn json_files(dir: &Path, depth: u32) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if depth > 1 && meta.is_dir() {
            out.extend(json_files(&entry.path(), depth - 1)?.into_iter().map(|(_, f)| (name.clone(), f)));
        } else if depth == 1 && meta.is_file() && name.ends_with(".json") {
            out.push((String::new(), entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
#[path = "settings_reset_tests.rs"]
mod settings_reset_tests;
#[cfg(test)]
#[path = "prefix_reset_tests.rs"]
mod prefix_reset_tests;

/// 「重新获取 Steam 客户端」: plan and delete the Steam client's own files, keeping games and data.
#[path = "steam_refetch.rs"]
pub mod steam_refetch;


/// Outcome of [`Store::reset_prefix`] when every existing target was cleared or skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrefixReset {
    /// Whether at least one prefix directory was removed.
    pub reset: bool,
    /// Session types whose own-prefix (or shared prefix, when `game` is `None`) was removed.
    pub cleared: Vec<String>,
    /// Session types whose matching prefix directory was absent.
    pub skipped: Vec<String>,
}

fn prefix_kind_label(profile: GuestProfile) -> &'static str {
    match profile {
        GuestProfile::Steam => "经 Steam 启动的前缀",
        GuestProfile::Vkcube => "直接启动的前缀",
        GuestProfile::Desktop => "桌面前缀",
    }
}

fn format_partial(
    cleared: &[GuestProfile],
    skipped: &[GuestProfile],
    failed: &[(GuestProfile, ComponentError)],
) -> String {
    let mut parts = Vec::new();
    if !cleared.is_empty() {
        parts.push(format!("已清除{}", cleared.iter().map(|p| prefix_kind_label(*p)).collect::<Vec<_>>().join("、")));
    }
    if !skipped.is_empty() {
        parts.push(format!(
            "{}不存在，已跳过",
            skipped.iter().map(|p| prefix_kind_label(*p)).collect::<Vec<_>>().join("、")
        ));
    }
    for (profile, error) in failed {
        parts.push(format!("未能清除{}（{error}）", prefix_kind_label(*profile)));
    }
    format!("未能完成前缀重置：{}。", parts.join("；"))
}

fn unique_in(trash: &Path, prefix: &Path) -> PathBuf {
    let name = prefix.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut n = 0u32;
    loop {
        let candidate = trash.join(format!("{name}-{nanos}-{n}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        n += 1;
    }
}
