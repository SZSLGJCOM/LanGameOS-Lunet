//! Resumable import, used for the desktop rootfs (its pre-unpack and a desktop launch).
//!
//! Same checks and the same end state as [`super::import`]: the bundle digest is verified before
//! anything is written, a fresh start runs the dry pass, and only a complete tree is stamped and
//! renamed from `<dest>.importing` into place. What differs is an interrupted unpack:
//!
//! - The staging tree carries [`JOURNAL_NAME`]: the bundle digest, the entry count of the dry
//!   pass, how many leading entries are completely written (`done`) and their bytes. It is
//!   rewritten atomically every [`CHECKPOINT_EVERY`] entries and whenever the import stops.
//! - An import of the same digest with a journal skips the dry pass and the first `done` entries
//!   (decompressed, not written). Every entry after them is written again after removing
//!   whatever a cut-off run left at its path, so a half-written file is never kept.
//! - Cancel and errors keep the staging tree; the caller removes it to start over (the app's
//!   `discard`). A staging tree without a journal of this digest is removed and started over.
//! - Before the rename every entry is checked against the archive (it exists with its type, and a
//!   regular file has its size). A mismatch rewinds the journal to that entry and fails, so the
//!   next run writes from there. A staging tree is never stamped, so it is never a usable tree.
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use lunet_pc_runtime::manifest::Sha256Digest;
use tar::{Entries, Entry, EntryType};

use super::{
    ImportOutcome, Observer, Phase, Progress, RootfsError, STAMP_NAME, archive, hex, relative,
    report, scan, stamp_matches, staging_path, verified_bundle,
};

/// Journal at the root of a staging tree. No bundle entry may use a name starting with it.
pub const JOURNAL_NAME: &str = ".lunet-import-journal";
/// Entries written between two journal updates.
pub const CHECKPOINT_EVERY: u64 = 256;
const MAGIC: &str = "lunet-import 1";

/// Progress recorded in a staging tree's journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checkpoint {
    /// Entries in the bundle (dry pass).
    pub entries: u64,
    /// Leading entries completely written.
    pub done: u64,
    /// Bytes written by those entries (regular files and hard-link copies).
    pub bytes: u64,
}

/// Checkpoint of an interrupted import into `dest`, if its staging tree has one.
pub fn checkpoint(dest: &Path) -> Option<Checkpoint> {
    read_journal(&staging_path(dest)).map(|(_, cp)| cp)
}

/// [`super::import`] that keeps and resumes an interrupted unpack (module docs).
pub fn import(
    bundle: &Path,
    expected: &Sha256Digest,
    dest: &Path,
    observer: Observer<'_>,
) -> Result<ImportOutcome, RootfsError> {
    if dest.exists() {
        return if stamp_matches(dest, expected) {
            // A run killed between the rename and the journal removal leaves the journal behind.
            remove_file_if_present(&dest.join(JOURNAL_NAME))?;
            Ok(ImportOutcome::AlreadyPresent)
        } else {
            Err(RootfsError::DestinationExists(dest.to_path_buf()))
        };
    }
    let staging = staging_path(dest);
    let sha = hex(expected);
    let (mut file, compressed_bytes) = verified_bundle(bundle, expected, observer)?;
    let start = match read_journal(&staging) {
        Some((digest, cp)) if digest == sha => cp,
        _ => {
            let entries = scan(&mut file, observer)?;
            if staging.exists() {
                remove_tree(&staging)?;
            }
            if let Some(parent) = staging.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::create_dir(&staging)?;
            let cp = Checkpoint { entries, done: 0, bytes: 0 };
            write_journal(&staging, &sha, cp)?;
            cp
        }
    };
    let cp = unpack(&mut file, &staging, &sha, start, observer)?;
    fs::write(staging.join(STAMP_NAME), &sha)?;
    fs::rename(&staging, dest)?;
    remove_file_if_present(&dest.join(JOURNAL_NAME))?;
    Ok(ImportOutcome::Imported {
        entries: cp.entries,
        compressed_bytes,
    })
}

fn read_journal(staging: &Path) -> Option<(String, Checkpoint)> {
    let text = fs::read_to_string(staging.join(JOURNAL_NAME)).ok()?;
    let mut lines = text.lines();
    if lines.next()? != MAGIC {
        return None;
    }
    let mut field = |key: &str| {
        lines
            .next()?
            .strip_prefix(key)?
            .strip_prefix(' ')
            .map(str::to_owned)
    };
    let sha = field("sha256")?;
    let entries = field("entries")?.parse().ok()?;
    let done = field("done")?.parse().ok()?;
    let bytes = field("bytes")?.parse().ok()?;
    (done <= entries).then_some((sha, Checkpoint { entries, done, bytes }))
}

fn write_journal(staging: &Path, sha: &str, cp: Checkpoint) -> io::Result<()> {
    let tmp = staging.join(format!("{JOURNAL_NAME}.tmp"));
    let text = format!(
        "{MAGIC}\nsha256 {sha}\nentries {}\ndone {}\nbytes {}\n",
        cp.entries, cp.done, cp.bytes
    );
    fs::write(&tmp, text)?;
    fs::rename(&tmp, staging.join(JOURNAL_NAME))
}

fn remove_file_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Give the owner write access again (an unpacked entry may be read-only).
fn make_writable(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    let mut perms = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let owner = if meta.is_dir() { 0o700 } else { 0o600 };
        if perms.mode() & owner == owner {
            return Ok(());
        }
        perms.set_mode(perms.mode() | owner);
    }
    #[cfg(not(unix))]
    {
        if !perms.readonly() {
            return Ok(());
        }
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
    }
    fs::set_permissions(path, perms)
}

/// Make every directory under `root` writable again (after a finished directory pass).
fn make_tree_writable(root: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(root)?;
    if !meta.is_dir() {
        return Ok(());
    }
    make_writable(root, &meta)?;
    for child in fs::read_dir(root)? {
        make_tree_writable(&child?.path())?;
    }
    Ok(())
}

fn remove_tree(root: &Path) -> io::Result<()> {
    if fs::remove_dir_all(root).is_ok() || !root.exists() {
        return Ok(());
    }
    make_tree_writable(root)?;
    fs::remove_dir_all(root)
}

/// Remove what a cut-off run may have left where a non-directory entry goes.
fn clear_leftover(to: &Path) -> io::Result<()> {
    match fs::symlink_metadata(to) {
        Ok(meta) if !meta.is_dir() => {
            if fs::remove_file(to).is_err() {
                make_writable(to, &meta)?;
                fs::remove_file(to)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn reserved(rel: &Path) -> bool {
    rel.components().count() == 1 && rel.to_string_lossy().starts_with(JOURNAL_NAME)
}

fn unpack(
    bundle: &mut File,
    staging: &Path,
    sha: &str,
    mut cp: Checkpoint,
    observer: &mut dyn FnMut(Progress) -> bool,
) -> Result<Checkpoint, RootfsError> {
    let mut archive = archive(bundle)?;
    archive.set_preserve_permissions(true);
    archive.set_preserve_mtime(true);
    archive.set_overwrite(false);
    // Directory modes are applied after their contents, so read-only directories unpack. Skipped
    // directories are collected too: the directory pass always covers all of them.
    let mut directories = Vec::new();
    let written = write_entries(archive.entries()?, staging, sha, &mut cp, &mut directories, observer);
    // Whatever happened, the journal records the entries known to be complete.
    write_journal(staging, sha, cp)?;
    written?;
    if cp.done != cp.entries {
        return Err(RootfsError::UnknownFormat);
    }
    for mut dir in directories.into_iter().rev() {
        let name = dir.path()?.to_string_lossy().into_owned();
        dir.unpack_in(staging).map_err(|e| failed(&name, e))?;
    }
    drop(archive);
    if let Some((index, name)) = first_mismatch(bundle, staging, cp.entries, observer)? {
        // Rewind to the bad entry; its directory may already be read-only.
        cp.done = cp.done.min(index - 1);
        make_tree_writable(staging)?;
        write_journal(staging, sha, cp)?;
        return Err(RootfsError::Unpack {
            entry: name,
            kind: io::ErrorKind::InvalidData,
        });
    }
    Ok(cp)
}

fn failed(name: &str, e: io::Error) -> RootfsError {
    RootfsError::Unpack {
        entry: name.to_string(),
        kind: e.kind(),
    }
}

fn write_entries<'a, R: Read>(
    entries: Entries<'a, R>,
    staging: &Path,
    sha: &str,
    cp: &mut Checkpoint,
    directories: &mut Vec<Entry<'a, R>>,
    observer: &mut dyn FnMut(Progress) -> bool,
) -> Result<(), RootfsError> {
    let mut index = 0u64;
    for entry in entries {
        let mut entry = entry?;
        index += 1;
        report(observer, Phase::Unpack, index, cp.entries)?;
        let kind = entry.header().entry_type();
        if kind == EntryType::Directory {
            directories.push(entry);
            cp.done = cp.done.max(index);
            continue;
        }
        if index <= cp.done {
            continue;
        }
        let rel = relative(&entry.path()?);
        let name = rel.to_string_lossy().into_owned();
        if reserved(&rel) {
            return Err(RootfsError::ForbiddenEntry(name));
        }
        let to = staging.join(&rel);
        clear_leftover(&to).map_err(|e| failed(&name, e))?;
        let bytes = if kind == EntryType::Link {
            // Android's SELinux policy denies link(2) to apps; a hard link becomes a copy.
            let target = entry
                .link_name()?
                .ok_or_else(|| RootfsError::EscapingEntry(name.clone()))?;
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| failed(&name, e))?;
            }
            fs::copy(staging.join(relative(&target)), &to).map_err(|e| failed(&name, e))?
        } else {
            let size = entry.header().size()?;
            entry.unpack_in(staging).map_err(|e| failed(&name, e))?;
            if kind == EntryType::Regular { size } else { 0 }
        };
        cp.done = index;
        cp.bytes += bytes;
        if index.is_multiple_of(CHECKPOINT_EVERY) {
            write_journal(staging, sha, *cp)?;
        }
    }
    Ok(())
}

/// First entry (1-based index and name) missing from `staging` or of the wrong type or size.
fn first_mismatch(
    bundle: &mut File,
    staging: &Path,
    total: u64,
    observer: &mut dyn FnMut(Progress) -> bool,
) -> Result<Option<(u64, String)>, RootfsError> {
    let mut archive = archive(bundle)?;
    let mut index = 0u64;
    for entry in archive.entries()? {
        let entry = entry?;
        index += 1;
        if index.is_multiple_of(CHECKPOINT_EVERY) {
            report(observer, Phase::Unpack, total, total)?;
        }
        let rel: PathBuf = relative(&entry.path()?);
        if rel.as_os_str().is_empty() {
            continue;
        }
        let kind = entry.header().entry_type();
        let ok = match fs::symlink_metadata(staging.join(&rel)) {
            Err(_) => false,
            Ok(meta) => match kind {
                EntryType::Directory => meta.is_dir(),
                EntryType::Symlink => meta.file_type().is_symlink(),
                EntryType::Regular => meta.is_file() && meta.len() == entry.header().size()?,
                _ => meta.is_file(),
            },
        };
        if !ok {
            return Ok(Some((index, rel.to_string_lossy().into_owned())));
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
