//! State/disk consistency and removal of trees PRoot left behind.
//!
//! A restored state file may reference a payload already removed by garbage collection.
//! Before installing or pinning a session, [Store::reconcile] drops the selection and
//! marks the component uninstalled if the payload is missing or has the wrong size.
//! A tree with a mismatched digest stamp is removed so it can be unpacked again.
//!
//! PRoot creates missing bind targets inside the rootfs tree without owner permissions
//! (`d-w-------`, `d---------`), which `remove_dir_all` cannot descend into (EACCES, os error 13).
//! [`remove_tree`] restores owner `rwx` on every directory first; [`prepare_bind_targets`]
//! creates those targets as `0755` before PRoot starts, so new trees no longer get them.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::error::Result;
use crate::extract::STAMP_NAME;
use crate::store::{Fault, Store};

/// Mode given to bind targets created inside a rootfs tree.
const BIND_TARGET_MODE: u32 = 0o755;

/// What [`Store::reconcile`] repaired.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reconciled {
    /// Components whose state entry was dropped (payload missing or of another size).
    pub uninstalled: Vec<String>,
    /// Trees deleted because their stamp names another digest.
    pub stale_trees: Vec<PathBuf>,
}

impl Reconciled {
    pub fn is_empty(&self) -> bool {
        self.uninstalled.is_empty() && self.stale_trees.is_empty()
    }
}

impl Store {
    /// Make `state.json` agree with the payloads and trees on disk (see the module docs).
    /// Writes the state only when an entry is dropped, through the usual transaction.
    pub fn reconcile(&self) -> Result<Reconciled> {
        self.recover()?;
        let mut report = Reconciled::default();
        let mut state = self.state()?;
        for (id, installed) in &state.installed {
            let payload = self.root().join(Self::payload_rel(id, &installed.sha256));
            let intact = fs::metadata(&payload).is_ok_and(|m| m.is_file() && m.len() == installed.size);
            if !intact {
                report.uninstalled.push(id.clone());
            }
        }
        if !report.uninstalled.is_empty() {
            let gone = report.uninstalled.clone();
            self.transaction_pub(&mut state, &|_| Fault::None, |_, state| {
                for id in &gone {
                    state.installed.remove(id);
                }
                state.selected.retain(|_, id| !gone.contains(id));
                Ok(())
            })?;
        }
        let Ok(ids) = fs::read_dir(self.root().join("trees")) else { return Ok(report) };
        for id in ids {
            let Ok(versions) = fs::read_dir(id?.path()) else { continue };
            for version in versions {
                let path = version?.path();
                let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
                // Rootfs trees (own importer) carry no stamp; only a contradicting stamp is stale.
                let Ok(stamp) = fs::read_to_string(path.join(STAMP_NAME)) else { continue };
                if stamp.trim() != name {
                    remove_tree(&path)?;
                    report.stale_trees.push(path);
                }
            }
        }
        Ok(report)
    }
}

/// Delete `path` (file, symlink or directory tree), first giving the owner `rwx` on every
/// directory below it so unreadable or unwritable directories do not stop the removal.
/// Symlinks are removed, never followed. A missing `path` is not an error.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    make_owner_accessible(path)?;
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Recursively add owner `rwx` to `dir` and every directory below it (symlinks not followed).
fn make_owner_accessible(dir: &Path) -> io::Result<()> {
    grant_owner(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            make_owner_accessible(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn grant_owner(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::symlink_metadata(dir)?.permissions().mode();
    if mode & 0o700 != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(mode | 0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn grant_owner(dir: &Path) -> io::Result<()> {
    let mut perms = fs::symlink_metadata(dir)?.permissions();
    if perms.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(dir, perms)?;
    }
    Ok(())
}

/// Create the directory bind targets `guests` (absolute guest paths) inside `rootfs` as `0755`,
/// and give existing ones owner `rwx`, so PRoot never has to create them itself. Paths that
/// are not absolute and normal, or that cross a symlink or a non-directory, are left to PRoot.
pub fn prepare_bind_targets<'a>(rootfs: &Path, guests: impl IntoIterator<Item = &'a str>) -> io::Result<()> {
    for guest in guests {
        let guest = Path::new(guest);
        let mut parts = guest.components();
        if parts.next() != Some(Component::RootDir) {
            continue;
        }
        let mut current = rootfs.to_path_buf();
        for part in parts {
            let Component::Normal(name) = part else { break };
            current.push(name);
            match fs::symlink_metadata(&current) {
                Ok(meta) if meta.is_dir() => grant_owner(&current)?,
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => create_target(&current)?,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn create_target(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(BIND_TARGET_MODE).create(dir)
}

#[cfg(not(unix))]
fn create_target(dir: &Path) -> io::Result<()> {
    let _ = BIND_TARGET_MODE;
    fs::create_dir(dir)
}
