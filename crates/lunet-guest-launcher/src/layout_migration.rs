//! Copy a guest tree to the layered layout without modifying the source.
//! Back up Steam configuration and library manifests first. The original
//! tree keeps the game files available for rollback. Only a verified copy
//! may switch the layout marker.

use crate::rootfs_layout::{Layout, LayoutMode, PrefixId};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Name of an existing Wine prefix after migration.
pub const LEGACY_PREFIX_ID: &str = "legacy";
/// Back up account data and manifests separately from the game library.
pub const BACKUP_SOURCES: [&str; 4] = [
    "opt/steam/config",
    "opt/steam/userdata",
    "home/lunet/.steam",
    MANIFESTS_ONLY,
];
/// Backup source of which only top-level `*.acf` and `libraryfolders.vdf` are copied.
pub const MANIFESTS_ONLY: &str = "opt/steam/steamapps";
const GIB: u64 = 1 << 30;
/// Old FEX dir. Never moved: the new HOME (`userdata/home`) is copied without it, so it cannot
/// override `FEX_APP_DATA_LOCATION`.
pub const FEX_HOME: &str = "home/lunet/.fex-emu";

/// Reserve 20% headroom and 1 GiB for the running system.
pub fn required_free(copy_bytes: u64) -> u64 {
    copy_bytes
        .saturating_add(copy_bytes / 5)
        .saturating_add(GIB)
}

fn is_manifest(name: &str) -> bool {
    name.ends_with(".acf") || name == "libraryfolders.vdf"
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyOp {
    /// Relative to the old tree.
    pub src: &'static str,
    pub dst: PathBuf,
    /// Top-level children of `src` left out because another op moves them.
    pub skip: &'static [&'static str],
}

impl CopyOp {
    /// (source, destination) pairs; the Steam library is narrowed to its manifests.
    fn pairs(&self, old_tree: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
        let src = old_tree.join(self.src);
        if self.src != MANIFESTS_ONLY || !src.is_dir() {
            return Ok(vec![(src, self.dst.clone())]);
        }
        let mut out = Vec::new();
        for e in fs::read_dir(&src)? {
            let e = e?;
            if e.file_type()?.is_file() && e.file_name().to_str().is_some_and(is_manifest) {
                out.push((e.path(), self.dst.join(e.file_name())));
            }
        }
        out.sort();
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPlan {
    pub old_tree: PathBuf,
    pub backup: Vec<CopyOp>,
    pub migrate: Vec<CopyOp>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    pub files_copied: u64,
    pub files_skipped: u64,
    pub bytes_copied: u64,
    pub missing_sources: Vec<&'static str>,
    /// Regular files verified byte for byte, including resumed copies.
    pub verified: u64,
}

/// Builds the plan; `backup_label` is a caller-chosen stamp such as `20261102-2145`.
pub fn plan(layout: &Layout, old_tree: &Path, backup_label: &str) -> io::Result<MigrationPlan> {
    PrefixId::new(backup_label)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "backup label"))?;
    let legacy = PrefixId::new(LEGACY_PREFIX_ID).expect("constant prefix id");
    let backup_root = layout.backups().join(backup_label);
    let op = |src, dst, skip| CopyOp { src, dst, skip };
    let backup = BACKUP_SOURCES
        .iter()
        .map(|&src| op(src, backup_root.join(src), &[]))
        .collect();
    let bin = layout.runtime().join("bin");
    let migrate = vec![
        op("opt/steam", layout.steam(), &[]),
        op("home/lunet", layout.home(), &[".fex-emu", ".wine"]),
        op(FEX_HOME, layout.fex(), &[]),
        op("home/lunet/.wine", layout.wine_prefix(&legacy), &[]),
        op("opt/p26/bin", bin.clone(), &[]),
        op("usr/local/bin/lunet-steam", bin.join("lunet-steam"), &[]),
    ];
    Ok(MigrationPlan {
        old_tree: old_tree.to_path_buf(),
        backup,
        migrate,
    })
}

impl MigrationPlan {
    /// Dry-run listing: one line per top-level op, relative to `filesDir`; no file contents.
    pub fn describe(&self, layout: &Layout) -> Vec<String> {
        let rel = |p: &Path| {
            crate::rootfs_layout::guest_str(p.strip_prefix(layout.files_dir()).unwrap_or(p))
        };
        let line = |kind: &str, op: &CopyOp| {
            let state = if self.old_tree.join(op.src).exists() {
                "present"
            } else {
                "missing"
            };
            format!("{kind} {} -> {} ({state})", op.src, rel(&op.dst))
        };
        let mut out: Vec<String> = self.backup.iter().map(|op| line("backup", op)).collect();
        out.extend(self.migrate.iter().map(|op| line("copy", op)));
        out.push("installed game files: not copied to the backup; the old tree (never deleted) is their backup".into());
        out.push(format!(
            "then marker {} = {}",
            crate::rootfs_layout::LAYOUT_MARKER,
            LayoutMode::ThreeLayer.marker()
        ));
        out
    }

    /// Upper bound on regular file bytes, including already copied files.
    pub fn copy_size(&self) -> io::Result<u64> {
        let mut total = 0;
        for op in self.backup.iter().chain(&self.migrate) {
            for (src, _) in op.pairs(&self.old_tree)? {
                total += tree_size(&src, op.skip)?;
            }
        }
        Ok(total)
    }

    /// Checks free space, backs up, migrates, then switches the marker. Aborts before writing
    /// anything when `free_bytes` < [`required_free`]. Re-running skips files already copied.
    pub fn apply(&self, layout: &Layout, pre: &Preflight) -> io::Result<ApplyReport> {
        if pre.wineserver_running {
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "wineserver is running",
            ));
        }
        if !fs::metadata(&self.old_tree)?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        if pre.free_bytes < required_free(self.copy_size()?) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "free < copy x 1.2 + 1 GiB",
            ));
        }
        let mut report = ApplyReport::default();
        let mut buffer = vec![0; 2 * 64 * 1024];
        for op in self.backup.iter().chain(&self.migrate) {
            if metadata_if_present(&self.old_tree.join(op.src))?.is_none() {
                report.missing_sources.push(op.src);
                continue;
            }
            for (src, dst) in op.pairs(&self.old_tree)? {
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)?;
                }
                copy_tree(&src, &dst, op.skip, &mut report, &mut buffer)?;
            }
        }
        if report.missing_sources.len() == self.backup.len() + self.migrate.len() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no guest data to migrate",
            ));
        }
        write_marker(layout, LayoutMode::ThreeLayer)?;
        Ok(report)
    }
}

/// Host-side facts `apply` must not start without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preflight {
    pub free_bytes: u64,
    /// `pidof wineserver` found a process: the legacy prefix may be mid-write.
    pub wineserver_running: bool,
}

fn metadata_if_present(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn verify_file(src: &Path, dst: &Path, buffer: &mut [u8]) -> io::Result<()> {
    let mut source = fs::File::open(src)?;
    let mut copy = fs::File::open(dst)?;
    let mut remaining = source.metadata()?.len();
    let mismatch = || io::Error::new(io::ErrorKind::InvalidData, "migration content mismatch");
    if copy.metadata()?.len() != remaining {
        return Err(mismatch());
    }
    let (a, b) = buffer.split_at_mut(buffer.len() / 2);
    while remaining > 0 {
        let n = remaining.min(a.len() as u64) as usize;
        source.read_exact(&mut a[..n])?;
        copy.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Err(mismatch());
        }
        remaining -= n as u64;
    }
    Ok(())
}

/// `skip` names also cover variants such as `.wine.bak`.
fn skipped(name: &std::ffi::OsStr, skip: &[&str]) -> bool {
    let name = name.to_string_lossy();
    skip.iter()
        .any(|s| name == *s || name.starts_with(&format!("{s}.")))
}

fn tree_size(path: &Path, skip: &[&str]) -> io::Result<u64> {
    let Some(meta) = metadata_if_present(path)? else {
        return Ok(0);
    };
    if meta.is_file() {
        return Ok(meta.len());
    }
    let mut total = 0;
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if !skipped(&entry.file_name(), skip) {
                total += tree_size(&entry.path(), &[])?;
            }
        }
    }
    Ok(total)
}

/// Rollback selects the original tree and leaves every copy in place.
pub fn rollback(layout: &Layout) -> io::Result<()> {
    write_marker(layout, LayoutMode::SingleTree)
}

pub fn current_mode(layout: &Layout) -> LayoutMode {
    LayoutMode::from_marker(fs::read_to_string(layout.marker()).ok().as_deref())
}

fn write_marker(layout: &Layout, mode: LayoutMode) -> io::Result<()> {
    stage(&layout.marker(), |mut file, _| {
        writeln!(file, "{}", mode.marker())
    })
}

// Never truncate a leftover temporary file or a user file with a similar name.
fn stage(dst: &Path, write: impl FnOnce(fs::File, &Path) -> io::Result<()>) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = dst.with_file_name(format!(".lunet-{}-{id}.tmp", std::process::id()));
    let file = fs::File::create_new(&tmp)?;
    let result = write(file, &tmp).and_then(|()| fs::rename(&tmp, dst));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(unix)]
fn make_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// The migration runs on Android only; host builds (Windows CI) refuse symlinks.
#[cfg(not(unix))]
fn make_symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Recursive copy that never deletes and never replaces a different existing file.
fn copy_tree(
    src: &Path,
    dst: &Path,
    skip: &[&str],
    report: &mut ApplyReport,
    buffer: &mut [u8],
) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    let existing = metadata_if_present(dst)?;
    let conflict = || {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "different migration destination",
        )
    };
    if meta.is_symlink() {
        let target = fs::read_link(src)?;
        return match existing {
            None => make_symlink(&target, dst),
            Some(other) if other.is_symlink() && fs::read_link(dst)? == target => Ok(()),
            _ => Err(conflict()),
        };
    }
    if meta.is_dir() {
        match existing {
            None => fs::create_dir(dst)?,
            Some(other) if other.is_dir() => {}
            _ => return Err(conflict()),
        }
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            if !skipped(&entry.file_name(), skip) {
                copy_tree(
                    &entry.path(),
                    &dst.join(entry.file_name()),
                    &[],
                    report,
                    buffer,
                )?;
            }
        }
    } else if meta.is_file() {
        if let Some(other) = existing {
            if !other.is_file() || other.len() != meta.len() {
                return Err(conflict());
            }
            verify_file(src, dst, buffer)?;
            report.files_skipped += 1;
        } else {
            stage(dst, |mut file, path| {
                report.bytes_copied += io::copy(&mut fs::File::open(src)?, &mut file)?;
                file.set_permissions(meta.permissions())?;
                drop(file);
                verify_file(src, path, buffer)
            })?;
            report.files_copied += 1;
        }
        report.verified += 1;
    }
    Ok(())
}

#[cfg(test)]
#[path = "layout_migration_tests.rs"]
mod tests;
