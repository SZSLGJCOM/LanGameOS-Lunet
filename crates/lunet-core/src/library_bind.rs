//! PRoot bind safety and host library-dir policy for a local / Epic / Steam direct launch.
//!
//! PRoot's `-b` argument is `host:guest` and splits on the first `:`. A game id (a local folder
//! name or an Epic `AppName`) or a `hostGamesDir` may contain `:`, so:
//!
//! - the guest path component is a reversible encoding of the id ([`encode_bind_id`]): ids
//!   without `:` are unchanged, so existing prefixes and saves keep their path;
//! - a host path that contains `:` is bound through a colon-free alias under the session
//!   runtime dir ([`colon_free_bind_host`]).
//!
//! `hostGamesDir` / `hostEpicDir` / `hostSteamDir` must be one of the app's own library roots
//! (the same set scanned by `TitleLibraryLocations`): `filesDir/<games|epic|steam>`,
//! the primary external files dir `/storage/emulated/<user>/Android/data/<pkg>/files/<name>`, or
//! another volume's `/storage/<vol>/Android/data/<pkg>/files/<name>`. Relative paths, `..`, and
//! symlink escapes are refused.

use crate::launch_status::{LaunchError, LaunchFailure};
use crate::local_app::RUNTIME_SUFFIX;
use std::path::Path;

/// Prefix of a guest path component that encodes an id containing `:`.
/// A listed title id cannot start with `.`, so this never collides with an unencoded id.
const BIND_ID_PREFIX: &str = ".id.";
const MAX_BIND_COMPONENT: usize = 255;
const BIND_HOST_ALIAS: &str = "bind-hosts/game";

/// Kind of a library directory (`games/` vs `epic/` vs `steam/`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LibraryKind {
    Games,
    Epic,
    Gog,
    Steam,
}

impl LibraryKind {
    pub(crate) fn dir_name(self) -> &'static str {
        match self {
            Self::Games => "games",
            Self::Epic => "epic",
            Self::Gog => "gog",
            Self::Steam => "steam",
        }
    }
}

/// Guest path component for a game id. Ids without `:` are returned unchanged.
pub(crate) fn encode_bind_id(id: &str) -> String {
    if !id.contains(':') {
        return id.to_owned();
    }
    let mut out = String::from(BIND_ID_PREFIX);
    for c in id.chars() {
        match c {
            ':' => out.push_str("%3A"),
            '%' => out.push_str("%25"),
            _ => out.push(c),
        }
    }
    out
}

/// Inverse of [`encode_bind_id`]. Unprefixed strings are returned unchanged.
#[cfg(test)]
pub(crate) fn decode_bind_id(encoded: &str) -> String {
    let Some(rest) = encoded.strip_prefix(BIND_ID_PREFIX) else {
        return encoded.to_owned();
    };
    let mut out = String::new();
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &rest[i + 1..i + 3];
            if hex.eq_ignore_ascii_case("3A") {
                out.push(':');
                i += 3;
                continue;
            }
            if hex.eq_ignore_ascii_case("25") {
                out.push('%');
                i += 3;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// `filesDir` from a session `runtimeDir` (`filesDir/guest/run`), if it has that shape.
pub(crate) fn files_dir_of(runtime_dir: &str) -> Option<&str> {
    runtime_dir
        .trim_end_matches('/')
        .strip_suffix(RUNTIME_SUFFIX)
        .filter(|f| f.starts_with('/') && !f.is_empty())
}

/// Whether `id` would overflow a single path component after encoding.
pub(crate) fn bind_id_too_long(id: &str) -> bool {
    encode_bind_id(id).len() > MAX_BIND_COMPONENT
}

/// Host path to put on the left of a PRoot `-b` argument. When `host` contains `:`, this is
/// `{runtime_dir}/bind-hosts/game` (created as a symlink to `host`). `runtime_dir` itself must
/// not contain `:`.
pub(crate) fn planned_bind_host(host: &str, runtime_dir: &str) -> Result<String, String> {
    let host = host.trim_end_matches('/');
    if !host.contains(':') {
        return Ok(host.to_owned());
    }
    if runtime_dir.contains(':') || runtime_dir.is_empty() || !runtime_dir.starts_with('/') {
        return Err("运行目录含 ':'，无法为带冒号的游戏路径建立绑定别名".into());
    }
    let alias = format!("{}/{BIND_HOST_ALIAS}", runtime_dir.trim_end_matches('/'));
    if alias.contains(':') {
        return Err("绑定别名仍含 ':'".into());
    }
    Ok(alias)
}

/// Creates the colon-free host alias when needed and returns the path for `-b`.
pub(crate) fn colon_free_bind_host(host: &str, runtime_dir: &str) -> Result<String, String> {
    let alias = planned_bind_host(host, runtime_dir)?;
    let host = host.trim_end_matches('/');
    if alias == host {
        return Ok(alias);
    }
    let path = Path::new(&alias);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("绑定别名目录: {e}"))?;
    }
    let _ = std::fs::remove_file(path);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(host, path).map_err(|e| format!("绑定别名: {e}"))?;
        Ok(alias)
    }
    #[cfg(not(unix))]
    {
        let _ = host;
        Err("当前系统无法为带冒号的路径建立绑定别名".into())
    }
}

/// `host:guest` with exactly one separator colon, after both sides have been made colon-free.
pub(crate) fn proot_bind_arg(host: &str, guest: &str) -> Result<String, String> {
    if host.contains(':') || guest.contains(':') {
        return Err("PRoot 绑定参数含未处理的 ':'".into());
    }
    if host.is_empty() || guest.is_empty() {
        return Err("PRoot 绑定参数为空".into());
    }
    Ok(format!("{host}:{guest}"))
}

/// An absolute `/`-separated path with no empty, `.` or `..` parts, NUL or backslash.
fn safe_abs(path: &str) -> Option<&str> {
    let path = path.trim_end_matches('/');
    if path.is_empty()
        || !path.starts_with('/')
        || path.contains('\0')
        || path.contains('\\')
        || path.contains("//")
    {
        return None;
    }
    let ok = path
        .split('/')
        .skip(1)
        .all(|p| !p.is_empty() && p != "." && p != "..");
    ok.then_some(path)
}

fn safe_part(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0', ':'])
}

/// Package name of an Android `filesDir` ending in `/files`.
fn package_of_files_dir(files_dir: &str) -> Option<&str> {
    let files = safe_abs(files_dir)?;
    let parent = files.strip_suffix("/files")?;
    let pkg = parent.rsplit('/').next()?;
    safe_part(pkg).then_some(pkg)
}

fn matches_storage_library(path: &str, files_dir: &str, kind: LibraryKind) -> bool {
    let Some(pkg) = package_of_files_dir(files_dir) else {
        return false;
    };
    let name = kind.dir_name();
    let suffix = format!("/Android/data/{pkg}/files/{name}");
    let Some(rest) = path.strip_prefix("/storage/") else {
        return false;
    };
    let Some((vol, tail)) = rest.split_once('/') else {
        return false;
    };
    // Primary external: /storage/emulated/<user>/Android/data/<pkg>/files/<name>
    if vol == "emulated" {
        let Some((user, rest)) = tail.split_once('/') else {
            return false;
        };
        return safe_part(user) && format!("/{rest}") == suffix;
    }
    // Other volumes (SD cards): /storage/<volid>/Android/data/<pkg>/files/<name>
    // `self` is not a storage volume.
    vol != "self" && safe_part(vol) && format!("/{tail}") == suffix
}

fn unix_path(path: &Path) -> Option<String> {
    let s = path.to_str()?.replace('\\', "/");
    Some(s)
}

/// Whether `dir` is an allowed library root for a local / Epic / Steam launch.
pub(crate) fn allow_library_dir(
    dir: &str,
    files_dir: &str,
    kind: LibraryKind,
) -> Result<(), LaunchFailure> {
    let path = safe_abs(dir).ok_or_else(|| {
        LaunchFailure::new(
            LaunchError::LibraryDirNotAllowed,
            "游戏库目录必须是应用内部或外置存储上的绝对路径，不能使用相对路径或 '..'",
        )
    })?;
    let files = safe_abs(files_dir).ok_or_else(|| {
        LaunchFailure::new(
            LaunchError::LibraryDirNotAllowed,
            "无法确定应用的私有目录，拒绝启动游戏库",
        )
    })?;
    let name = kind.dir_name();
    let internal = format!("{files}/{name}");
    let lexical_ok = path == internal || matches_storage_library(path, files, kind);
    if !lexical_ok {
        return Err(LaunchFailure::new(
            LaunchError::LibraryDirNotAllowed,
            "游戏库不在允许的应用目录里（仅限应用内部、手机存储或外置卷上的应用目录），不能启动",
        ));
    }
    let p = Path::new(path);
    if !p.exists() {
        return Ok(());
    }
    let meta = std::fs::symlink_metadata(p).map_err(|_| {
        LaunchFailure::new(
            LaunchError::LibraryDirNotAllowed,
            "游戏库目录无法访问",
        )
    })?;
    // The library dir itself must be a real directory; a symlink here is an escape.
    if !meta.file_type().is_dir() {
        return Err(LaunchFailure::new(
            LaunchError::LibraryDirNotAllowed,
            "游戏库目录不是允许位置的真实目录（符号链接逃逸已拒绝）",
        ));
    }
    // A parent symlink must not walk the path out of the allowed roots.
    let canon = p.canonicalize().map_err(|_| {
        LaunchFailure::new(
            LaunchError::LibraryDirNotAllowed,
            "游戏库目录不是允许位置的真实目录（符号链接逃逸已拒绝）",
        )
    })?;
    let internal_ok = Path::new(files)
        .canonicalize()
        .is_ok_and(|f| canon == f.join(name));
    let storage_ok = unix_path(&canon)
        .is_some_and(|c| matches_storage_library(&c, files, kind));
    if internal_ok || storage_ok {
        return Ok(());
    }
    Err(LaunchFailure::new(
        LaunchError::LibraryDirNotAllowed,
        "游戏库目录不是允许位置的真实目录（符号链接逃逸已拒绝）",
    ))
}

/// A library or install path on an external volume (`/storage/...`), not under `files_dir`.
pub(crate) fn is_external_volume_path(path: &str, files_dir: &str) -> bool {
    let path = path.trim_end_matches('/');
    if path.contains('\0') || path.contains('\\') || path.contains("/../") || path.ends_with("/..")
    {
        return false;
    }
    if !path.starts_with("/storage/") && path != "/storage" {
        return false;
    }
    !safe_abs(files_dir).is_some_and(|files| {
        path == files
            || path
                .strip_prefix(files)
                .is_some_and(|suffix| suffix.starts_with('/'))
    })
}

/// The host game directory is still a reachable, real directory (not a dangling symlink).
pub(crate) fn host_dir_accessible(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir())
}

/// Missing / unreadable host dir: an external-volume game becomes
/// [`LaunchError::GameVolumeUnavailable`], otherwise [`LaunchError::InstallDirMissing`].
pub(crate) fn unavailable_host_error(dir: &Path, files_dir: Option<&str>) -> LaunchError {
    let path = dir.to_string_lossy();
    if is_external_volume_path(&path, files_dir.unwrap_or("")) {
        LaunchError::GameVolumeUnavailable
    } else {
        LaunchError::InstallDirMissing
    }
}

#[cfg(test)]
#[path = "library_bind_tests.rs"]
mod tests;
