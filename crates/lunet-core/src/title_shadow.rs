//! The library shows the internal copy when both storage locations contain
//! the same title. A direct launch must use that copy or ask the player to
//! resolve the conflict. The source-specific index decides whether an ID exists.

use crate::launch_status::{start_failure, LaunchError};
use crate::local_app::RUNTIME_SUFFIX;
use lunet_components::direct_launch::DirectLaunchErrorKind;
use lunet_components::title_library::{self, TitleSource};
use std::path::{Path, PathBuf};

/// Folder of `source` inside `filesDir` (Kotlin `TitleSource.libraryName`).
fn library_name(source: TitleSource) -> &'static str {
    match source {
        TitleSource::Local => "games",
        TitleSource::Epic => "epic",
        TitleSource::Gog => "gog",
    }
}

/// `filesDir/<games|epic|gog>` from the spec's `runtimeDir` (always `filesDir/guest/run`); None
/// when `runtime_dir` does not have that shape.
pub(crate) fn internal_library(runtime_dir: &str, source: TitleSource) -> Option<PathBuf> {
    let files = runtime_dir
        .trim_end_matches('/')
        .strip_suffix(RUNTIME_SUFFIX)
        .filter(|f| f.starts_with('/'))?;
    Some(Path::new(files).join(library_name(source)))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.components().eq(b.components()),
    }
}

/// The internal copy that shadows `id` of `library_dir`, if any: `None` when `library_dir` is
/// the internal library itself or the internal library does not list `id`.
pub(crate) fn shadowing_copy(source: TitleSource, library_dir: &Path, id: &str, internal: &Path) -> Option<PathBuf> {
    if same_dir(library_dir, internal) {
        return None;
    }
    match source {
        TitleSource::Local => {
            let copy = internal.join(id);
            let listed = std::fs::symlink_metadata(&copy).map(|m| m.file_type().is_dir()).unwrap_or(false);
            listed.then_some(copy)
        }
        TitleSource::Epic => match title_library::resolve_epic(internal, id) {
            Ok(launch) => Some(PathBuf::from(launch.install_dir)),
            Err(e) if e.kind == DirectLaunchErrorKind::AppNotInstalled => None,
            // Listed by the app, just not launchable (missing folder, launcher required, ...).
            Err(_) => Some(internal.join(title_library::EPIC_MANIFESTS)),
        },
        TitleSource::Gog => match title_library::resolve_gog(internal, id) {
            Ok(launch) => Some(PathBuf::from(launch.install_dir)),
            Err(e) if e.kind == DirectLaunchErrorKind::AppNotInstalled => None,
            Err(_) => Some(internal.join(id)),
        },
    }
}

/// Refuses a direct launch of a shadowed copy with
/// `launch_error=title_shadowed <detail>` (thrown by `PlaySessionNative.start`). Skipped when
/// `runtime_dir` does not name `filesDir` (the internal library is then unknown).
pub(crate) fn refuse_shadowed(source: TitleSource, library_dir: &str, id: &str, runtime_dir: &str) -> Result<(), String> {
    let Some(internal) = internal_library(runtime_dir, source) else { return Ok(()) };
    match shadowing_copy(source, Path::new(library_dir), id, &internal) {
        Some(copy) => Err(start_failure(LaunchError::TitleShadowed, false, &shadowed_detail(id, &copy, library_dir))),
        None => Ok(()),
    }
}

fn shadowed_detail(id: &str, copy: &Path, library_dir: &str) -> String {
    format!(
        "{id} 在内部游戏库里也有一份（{}），列表显示和启动的是那份；所选的 {library_dir} 里的副本被它遮住，没有启动",
        copy.display()
    )
}

#[cfg(test)]
#[path = "title_shadow_tests.rs"]
mod tests;
