//! Game library: installed Steam games, their cover art and the quick-launch order.
//!
//! The scan reads Steam's own files in the user's Steam directory (the host side of
//! `/mnt/steam`): `steamapps/appmanifest_<appid>.acf` per installed app and
//! `steamapps/libraryfolders.vdf` for further library folders. Only folders inside the Steam
//! directory are reachable (other guest paths are not bound and are skipped). An app counts as
//! installed when its `StateFlags` has the "fully installed" bit (4). Steam's own tools
//! (Proton, Steam Linux Runtime, Steamworks redistributables) are left out.
//!
//! Covers come from Steam's local library cache (`appcache/librarycache`), in both its flat
//! (`<appid>_library_600x900.jpg`) and per-app directory layouts; no image is downloaded.
//! Launch times live in `<store>/library/recent.json`; the list is ordered most recently
//! launched first, then by title. The game id is the Steam AppID, the same id the per-game
//! configuration uses, and a session started for it opens `steam://rungameid/<appid>`.
//! Format knowledge is from Steam's documented/observable files; no third-party code.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::store::write_atomic;

mod client;
pub use client::{ClientSnapshot, client_snapshot};

/// Earlier installations can still have this mount in `libraryfolders.vdf`.
pub const STEAM_GUEST_DIR: &str = "/mnt/steam";
/// Where the Android Steam session actually binds the Steam directory (`lunet-steam` `S=`,
/// `steam_session::STEAM_ROOT`); Steam writes this path into `libraryfolders.vdf`.
pub const STEAM_SESSION_DIR: &str = "/opt/steam";

/// The part of a guest library path after the Steam directory mount, for either mount point
/// (`/opt/steam` from the Android session, `/mnt/steam` from old library records). A path
/// that only shares the prefix text (`/opt/steamx`) is not inside the Steam directory.
fn strip_guest_steam_prefix(path: &str) -> Option<&str> {
    [STEAM_SESSION_DIR, STEAM_GUEST_DIR].iter().find_map(|root| {
        path.strip_prefix(root)
            .filter(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}
/// `StateFlags` bit Steam sets on a fully installed app.
const FULLY_INSTALLED: u32 = 4;
/// AppIDs of Steam's own runtime pieces that are not games.
/// Includes Steamworks Common Redist (228980), Steam Linux Runtime 1.0–4.0
/// (1070560, 1391110, 1628350, 4183110), Proton Experimental (1493710), and Valve FEX (3127680).
const TOOL_APP_IDS: &[u64] = &[228_980, 1_070_560, 1_391_110, 1_493_710, 1_628_350, 3_127_680, 4_183_110, 4_185_400, 4_628_740];
const TOOL_PREFIXES: &[&str] = &["Proton ", "Steam Linux Runtime", "Steamworks Common"];
/// Most library folders read from `libraryfolders.vdf`.
const MAX_FOLDERS: usize = 16;
/// Most remembered launches.
const MAX_RECENT: usize = 256;

/// One node of Valve's text KeyValues format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Vdf {
    Value(String),
    Object(Vec<(String, Vdf)>),
}

impl Vdf {
    /// First child named `key` (case-insensitive, as Steam treats keys).
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Self::Object(items) => items.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v),
            Self::Value(_) => None,
        }
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Self::Value(v) => Some(v),
            Self::Object(_) => None,
        }
    }
}

fn bad(message: impl Into<String>) -> ComponentError {
    ComponentError::InvalidInput(message.into())
}

/// Parse KeyValues text (quoted or bare tokens, `{}` nesting, `//` comments, `\"` `\\` `\n`
/// `\t` escapes) into the root object. Nesting deeper than 32 levels is refused.
pub fn parse_vdf(text: &str) -> Result<Vdf> {
    let mut tokens = Vec::new();
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '/' => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                } else {
                    let mut path = String::from("/");
                    while let Some(&c) = chars.peek() {
                        if c.is_whitespace() || matches!(c, '{' | '}' | '"') {
                            break;
                        }
                        path.push(c);
                        chars.next();
                    }
                    if path.len() == 1 {
                        return Err(bad("VDF 中有多余的 '/'"));
                    }
                    tokens.push(Token::Str(path));
                }
            }
            '{' | '}' => {
                chars.next();
                tokens.push(Token::Brace(c));
            }
            '"' => {
                chars.next();
                let mut s = String::new();
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other),
                            None => return Err(bad("VDF 字符串未结束")),
                        },
                        Some(other) => s.push(other),
                        None => return Err(bad("VDF 字符串未结束")),
                    }
                }
                tokens.push(Token::Str(s));
            }
            _ => {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    s.push(c);
                    chars.next();
                }
                tokens.push(Token::Str(s));
            }
        }
    }
    let mut pos = 0;
    let root = parse_items(&tokens, &mut pos, 0)?;
    if pos != tokens.len() {
        return Err(bad("VDF 中有多余的 '}'"));
    }
    Ok(root)
}

#[derive(Debug)]
enum Token {
    Brace(char),
    Str(String),
}

fn parse_items(tokens: &[Token], pos: &mut usize, depth: usize) -> Result<Vdf> {
    if depth > 32 {
        return Err(bad("VDF 嵌套过深"));
    }
    let mut items = Vec::new();
    while let Some(token) = tokens.get(*pos) {
        let key = match token {
            Token::Brace('}') => break,
            Token::Brace(_) => return Err(bad("VDF 缺少键名")),
            Token::Str(k) => k.clone(),
        };
        *pos += 1;
        let value = match tokens.get(*pos) {
            Some(Token::Str(v)) => {
                *pos += 1;
                Vdf::Value(v.clone())
            }
            Some(Token::Brace('{')) => {
                *pos += 1;
                let inner = parse_items(tokens, pos, depth + 1)?;
                match tokens.get(*pos) {
                    Some(Token::Brace('}')) => *pos += 1,
                    _ => return Err(bad("VDF 缺少 '}'")),
                }
                inner
            }
            _ => return Err(bad(format!("VDF 键 {key:?} 没有值"))),
        };
        items.push((key, value));
    }
    Ok(Vdf::Object(items))
}

/// An installed game as the library shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryGame {
    /// Steam AppID as text; also the per-game configuration id.
    pub id: String,
    pub title: String,
    /// Host path of the install directory. Empty for a client-only AppID with no path yet.
    pub install_dir: String,
    /// Host path of a cached cover image, when Steam has one.
    pub cover: Option<String>,
    pub last_updated_seconds: u64,
    /// Unix milliseconds of the last launch from Lunet.
    pub last_launched: Option<u64>,
    /// `steam://rungameid/<appid>`, appended to the Steam client argv by the session.
    pub launch_uri: String,
}

/// Installed app read from one `appmanifest_*.acf`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppManifest {
    pub app_id: u64,
    pub name: String,
    pub install_dir: String,
    pub fully_installed: bool,
    pub last_updated_seconds: u64,
    pub state_flags: Option<u32>,
    pub bytes_downloaded: Option<u64>,
    pub bytes_to_download: Option<u64>,
    pub bytes_staged: Option<u64>,
    pub bytes_to_stage: Option<u64>,
    /// Steam `buildid` from the ACF, when the key is present and non-blank.
    pub build_id: Option<String>,
}

/// Parse an `appmanifest_<appid>.acf` text.
pub fn parse_app_manifest(text: &str) -> Result<AppManifest> {
    let root = parse_vdf(text)?;
    let state = root.get("AppState").ok_or_else(|| bad("appmanifest 缺少 AppState"))?;
    let app_id = state.str("appid")
        .filter(|id| !id.starts_with(['0', '+']))
        .and_then(|id| id.parse::<u64>().ok())
        .ok_or_else(|| bad("appmanifest 缺少 appid"))?;
    let name = state.str("name").unwrap_or_default().trim().to_owned();
    let install_dir = state.str("installdir").unwrap_or_default().to_owned();
    // Android displays signed 64-bit byte counts. Never turn invalid counters into zero progress.
    let counter = |key| state.str(key)?.parse::<u64>().ok().filter(|n| *n <= i64::MAX as u64);
    let flags = state.str("StateFlags").and_then(|v| v.parse::<u32>().ok());
    let build_id = state
        .str("buildid")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Ok(AppManifest {
        app_id,
        name,
        install_dir,
        fully_installed: flags.is_some_and(|v| v & FULLY_INSTALLED != 0),
        last_updated_seconds: counter("LastUpdated").unwrap_or(0),
        state_flags: flags,
        bytes_downloaded: counter("BytesDownloaded"),
        bytes_to_download: counter("BytesToDownload"),
        bytes_staged: counter("BytesStaged"),
        bytes_to_stage: counter("BytesToStage"),
        build_id,
    })
}

/// The `appmanifest_<app_id>.acf` already present in this Steam library, if it parses.
pub fn find_app_manifest(steam_dir: &Path, app_id: u64) -> Option<AppManifest> {
    manifests_for(steam_dir, app_id).next().map(|(_, app)| app)
}

fn manifests_for(steam_dir: &Path, app_id: u64) -> impl Iterator<Item = (PathBuf, AppManifest)> {
    let file = format!("appmanifest_{app_id}.acf");
    library_folders(steam_dir).into_iter().filter_map(move |apps| {
        let app = read_app(&apps.join(&file))?;
        (app.app_id == app_id).then_some((apps, app))
    })
}

/// Installed game used for engine detection and build-specific launch decisions. Resolve only
/// inside this selected library, including its mapped guest sublibraries. Steam tools, incomplete
/// downloads, and directory links that escape the library are not game installations.
pub fn installed_game(steam_dir: &Path, app_id: u64) -> Option<(PathBuf, AppManifest)> {
    let root = steam_dir.canonicalize().ok()?;
    manifests_for(&root, app_id).find_map(|(apps, app)| {
        if !app.fully_installed || is_tool(&app) || !safe_install_dir(&app.install_dir) {
            return None;
        }
        let common = apps.join("common").canonicalize().ok()?;
        let game_dir = common.join(&app.install_dir);
        if !fs::symlink_metadata(&game_dir).ok()?.is_dir() {
            return None;
        }
        let install = game_dir.canonicalize().ok()?;
        (common.starts_with(&root) && install.parent() == Some(common.as_path()) && install.is_dir())
            .then_some((install, app))
    })
}

fn is_tool(app: &AppManifest) -> bool {
    TOOL_APP_IDS.contains(&app.app_id) || TOOL_PREFIXES.iter().any(|p| app.name.starts_with(p))
}

/// Install directory names must stay inside `steamapps/common`.
fn safe_install_dir(dir: &str) -> bool {
    !dir.is_empty() && !dir.contains(['/', '\\', '\0']) && dir != "." && dir != ".."
}

/// `steamapps` directories of the library: the Steam directory's own, then the folders listed
/// in its `libraryfolders.vdf` that lie inside the Steam directory (guest paths under
/// [`STEAM_SESSION_DIR`] or [`STEAM_GUEST_DIR`] are mapped back to `steam_dir`).
pub fn library_folders(steam_dir: &Path) -> Vec<PathBuf> {
    let main = steam_dir.join("steamapps");
    if !plain_dir(steam_dir) || !plain_dir(&main) {
        return Vec::new();
    }
    let mut out = vec![main.clone()];
    let Some(text) = read_vdf_file(&main.join("libraryfolders.vdf")) else { return out };
    let Ok(root) = parse_vdf(&text) else { return out };
    let Some(Vdf::Object(folders)) = root.get("libraryfolders") else { return out };
    for (_, folder) in folders.iter().take(MAX_FOLDERS) {
        let path = match folder {
            Vdf::Value(value) => value,
            Vdf::Object(_) => match folder.str("path") {
                Some(value) => value,
                None => continue,
            },
        };
        let relative = if let Some(rest) = strip_guest_steam_prefix(path) {
            Path::new(rest.trim_start_matches('/'))
        } else if let Ok(rest) = Path::new(path).strip_prefix(steam_dir) {
            rest
        } else {
            continue;
        };
        let mut candidate = steam_dir.to_owned();
        if !relative.components().all(|part| {
            let std::path::Component::Normal(name) = part else { return false };
            candidate.push(name);
            plain_dir(&candidate)
        }) {
            continue;
        }
        let apps = candidate.join("steamapps");
        if !out.contains(&apps) && plain_dir(&apps) {
            out.push(apps);
        }
    }
    out
}

fn plain_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Bound both the metadata and the actual read. Steam can replace a file mid-scan.
pub(crate) fn read_vdf_file(path: &Path) -> Option<String> {
    const MAX_BYTES: u64 = 1024 * 1024;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || !(1..=MAX_BYTES).contains(&meta.len()) {
        return None;
    }
    let mut text = String::with_capacity(meta.len() as usize);
    fs::File::open(path).ok()?.take(meta.len() + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 == meta.len()).then_some(text)
}

fn read_app(path: &Path) -> Option<AppManifest> {
    let app = parse_app_manifest(&read_vdf_file(path)?).ok()?;
    let expected = format!("appmanifest_{}.acf", app.app_id);
    (path.file_name()?.to_str()? == expected).then_some(app)
}

/// Cached cover of `app_id` in Steam's library cache, portrait art first.
pub fn find_cover(steam_dir: &Path, app_id: u64) -> Option<PathBuf> {
    let cache = steam_dir.join("appcache").join("librarycache");
    const NAMES: &[&str] = &["library_600x900.jpg", "library_capsule.jpg", "header.jpg", "library_hero.jpg"];
    for name in NAMES {
        let flat = cache.join(format!("{app_id}_{name}"));
        if flat.is_file() {
            return Some(flat);
        }
        let dir = cache.join(app_id.to_string());
        let direct = dir.join(name);
        if direct.is_file() {
            return Some(direct);
        }
        // Newer clients keep some art one directory deeper (a hash-named subdirectory).
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut nested: Vec<PathBuf> =
                entries.filter_map(|e| e.ok()).map(|e| e.path().join(name)).filter(|p| p.is_file()).collect();
            nested.sort();
            if let Some(first) = nested.into_iter().next() {
                return Some(first);
            }
        }
    }
    None
}

/// Launch record kept by the store.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recent {
    #[serde(default)]
    pub launches: BTreeMap<String, u64>,
}

fn recent_path(store_root: &Path) -> PathBuf {
    store_root.join("library").join("recent.json")
}

/// Stored launch times; a missing file is empty, a corrupt one is reported.
pub fn load_recent(store_root: &Path) -> Result<Recent> {
    match fs::read(recent_path(store_root)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| bad(format!("最近启动记录损坏：{e}"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Recent::default()),
        Err(e) => Err(e.into()),
    }
}

fn valid_game_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Remember that `game` was launched at `at_ms` (atomic; the oldest entries beyond
/// [`MAX_RECENT`] are dropped).
pub fn record_launch(store_root: &Path, game: &str, at_ms: u64) -> Result<()> {
    if !valid_game_id(game) {
        return Err(bad(format!("游戏 id 非法：{game:?}")));
    }
    let mut recent = load_recent(store_root)?;
    recent.launches.insert(game.to_owned(), at_ms);
    while recent.launches.len() > MAX_RECENT {
        let oldest = recent.launches.iter().min_by_key(|(id, at)| (**at, (*id).clone())).map(|(id, _)| id.clone());
        match oldest {
            Some(id) => recent.launches.remove(&id),
            None => break,
        };
    }
    let path = recent_path(store_root);
    fs::create_dir_all(path.parent().expect("recent has parent"))?;
    Ok(write_atomic(&path, &serde_json::to_vec_pretty(&recent)?)?)
}

/// Installed games of the Steam directory, most recently launched first. A missing Steam
/// directory yields an empty list; unreadable manifests are skipped.
pub fn scan(steam_dir: &Path, store_root: &Path) -> Result<Vec<LibraryGame>> {
    Ok(collect_games(steam_dir, &load_recent(store_root)?, None))
}

fn visit_apps(steam_dir: &Path, mut visit: impl FnMut(&Path, AppManifest)) {
    for apps in library_folders(steam_dir) {
        let Ok(entries) = fs::read_dir(&apps) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
                continue;
            }
            if let Some(app) = read_app(&entry.path()) && !is_tool(&app) {
                visit(&apps, app);
            }
        }
    }
}

fn collect_games(
    steam_dir: &Path,
    recent: &Recent,
    mut transfers: Option<&mut client::Transfers>,
) -> Vec<LibraryGame> {
    let mut games = BTreeMap::new();
    visit_apps(steam_dir, |apps, app| {
        if let Some(rows) = transfers.as_mut() {
            rows.record(&app);
        }
        if !app.fully_installed {
            return;
        }
        // Steam can launch by AppID before it has written an install path.
        // Never invent a direct-launch directory or accept an unsafe path.
        let install_dir = if safe_install_dir(&app.install_dir) {
            apps.join("common").join(&app.install_dir).to_string_lossy().into_owned()
        } else if transfers.is_some() && app.install_dir.is_empty() {
            String::new()
        } else {
            return;
        };
        let id = app.app_id.to_string();
        games.entry(app.app_id).or_insert_with(|| LibraryGame {
            last_updated_seconds: app.last_updated_seconds,
            last_launched: recent.launches.get(&id).copied(),
            cover: find_cover(steam_dir, app.app_id).map(|p| p.to_string_lossy().into_owned()),
            install_dir,
            launch_uri: launch_uri(app.app_id),
            title: if app.name.is_empty() { format!("App {id}") } else { app.name },
            id,
        });
    });
    let mut list: Vec<_> = games.into_values().collect();
    list.sort_by(|a, b| {
        b.last_launched.cmp(&a.last_launched).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())).then_with(|| a.id.cmp(&b.id))
    });
    list
}

/// `steam://rungameid/<appid>`.
pub fn launch_uri(app_id: u64) -> String {
    format!("steam://rungameid/{app_id}")
}

/// Extra Steam client arguments for a session started for `game`: the run URI when the id is
/// a Steam AppID, nothing otherwise.
pub fn steam_launch_args(game: Option<&str>) -> Vec<String> {
    match game.filter(|g| valid_game_id(g)).and_then(|g| g.parse::<u64>().ok()).filter(|&id| id > 0) {
        Some(id) => vec![launch_uri(id)],
        None => Vec::new(),
    }
}
