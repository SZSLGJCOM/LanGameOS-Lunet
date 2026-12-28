//! Unpack of a component payload (zstd-compressed tar) into a content-addressed tree.
//!
//! Order: the whole payload is hashed and compared with the pinned digest before anything is
//! decompressed; a dry pass then checks every entry (regular file, directory or symlink only;
//! relative paths without `..`; symlink targets relative and without `..`); only then is the
//! archive unpacked into a staging directory beside the destination, stamped with the digest
//! ([`STAMP_NAME`]) and renamed into place. A destination already stamped with the same digest
//! is reused untouched; any other existing destination is deleted and unpacked again once the
//! payload digest has been verified. The guest rootfs keeps its
//! own importer (`lunet-rootfs`), which additionally checks the Linux tree layout.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use sha2_compat::{Digest, Sha256};
use tar::{Archive, EntryType};

use crate::error::{ComponentError, Result};

/// Digest stamp written at the root of every unpacked tree.
pub const STAMP_NAME: &str = ".lunet-component.sha256";
/// zstd window limit (2^27 = 128 MiB), matching the rootfs bundle format.
pub const WINDOW_LOG_MAX: u32 = 27;
const MAX_ENTRIES: usize = 500_000;

/// Whether [`unpack`] created the tree or found it already in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unpacked {
    Fresh,
    AlreadyPresent,
}

/// Progress of [`unpack_with_progress`]: archive entries written so far out of the total
/// counted by the safety pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// Unpack `payload` (expected lowercase hex SHA-256 `sha256`) at `dest`. `cancel` is polled
/// between entries; a cancelled or failed unpack leaves no staging tree behind.
pub fn unpack(payload: &Path, sha256: &str, dest: &Path, cancel: &dyn Fn() -> bool) -> Result<Unpacked> {
    unpack_with_progress(payload, sha256, dest, cancel, &|_| {})
}

/// [`unpack`] reporting [`Progress`] after every written entry (and once at `0/total` before
/// the first). Cancellation is reported as [`ComponentError::Cancelled`].
pub fn unpack_with_progress(
    payload: &Path,
    sha256: &str,
    dest: &Path,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(Progress),
) -> Result<Unpacked> {
    if dest.exists() && stamp_matches(dest, sha256) {
        return Ok(Unpacked::AlreadyPresent);
    }
    if hash_file(payload)? != sha256 {
        return Err(ComponentError::DigestMismatch);
    }
    // A destination without this digest's stamp (another version, or a partial tree) is
    // replaced: the tree path is content-addressed, so only an unpack of `payload` belongs there.
    crate::consistency::remove_tree(dest)?;
    let total = check_entries(payload, cancel)?;
    let staging = staging_path(dest)?;
    let _ = fs::remove_dir_all(&staging);
    progress(Progress { done: 0, total });
    let result = unpack_into(payload, &staging, sha256, cancel, &|done| progress(Progress { done, total })).and_then(|()| {
        fs::rename(&staging, dest)?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result.map(|()| Unpacked::Fresh)
}

/// True when `dest` carries the stamp of `sha256`.
pub fn stamp_matches(dest: &Path, sha256: &str) -> bool {
    fs::read_to_string(dest.join(STAMP_NAME)).is_ok_and(|s| s.trim() == sha256)
}

fn staging_path(dest: &Path) -> Result<PathBuf> {
    let name = dest.file_name().ok_or_else(|| ComponentError::Archive("目标目录无名称".into()))?;
    let parent = dest.parent().ok_or_else(|| ComponentError::Archive("目标目录无上级".into()))?;
    fs::create_dir_all(parent)?;
    let mut staged = std::ffi::OsString::from(".");
    staged.push(name);
    staged.push(".staging");
    Ok(parent.join(staged))
}

/// SHA-256 of the payload as lowercase hexadecimal.
pub fn hash_file(path: &Path) -> Result<String> {
    Ok(hash_file_with_size(path)?.1)
}

/// Count and hash the same bytes, including when the file changes during a read.
pub fn hash_file_with_size(path: &Path) -> io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut size = 0;
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                size += n as u64;
                hasher.update(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok((size, format!("{:x}", hasher.finalize())))
}

fn open_archive(payload: &Path) -> Result<Archive<zstd::stream::read::Decoder<'static, io::BufReader<File>>>> {
    let mut decoder = zstd::stream::read::Decoder::new(File::open(payload)?)
        .map_err(|e| ComponentError::Archive(format!("不是 zstd 数据：{e}")))?;
    decoder.window_log_max(WINDOW_LOG_MAX).map_err(|e| ComponentError::Archive(e.to_string()))?;
    Ok(Archive::new(decoder))
}

/// Relative, non-empty, and free of `..`/root/prefix components.
fn relative_inside(path: &Path) -> bool {
    path.components().next().is_some()
        && path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn check_entries(payload: &Path, cancel: &dyn Fn() -> bool) -> Result<usize> {
    let bad = |m: String| ComponentError::Archive(m);
    let mut archive = open_archive(payload)?;
    let mut count = 0usize;
    for entry in archive.entries().map_err(|e| bad(e.to_string()))? {
        if cancel() {
            return Err(ComponentError::Cancelled);
        }
        count += 1;
        if count > MAX_ENTRIES {
            return Err(bad("条目过多".into()));
        }
        let entry = entry.map_err(|e| bad(e.to_string()))?;
        let path = entry.path().map_err(|e| bad(e.to_string()))?.into_owned();
        if !relative_inside(&path) {
            return Err(bad(format!("不安全的路径 {}", path.display())));
        }
        match entry.header().entry_type() {
            EntryType::Regular | EntryType::Directory => {}
            EntryType::Symlink => {
                let target = entry
                    .link_name()
                    .map_err(|e| bad(e.to_string()))?
                    .ok_or_else(|| bad(format!("{} 缺少链接目标", path.display())))?;
                if !relative_inside(&target) {
                    return Err(bad(format!("{} 的链接目标不安全", path.display())));
                }
            }
            other => return Err(bad(format!("{} 的类型 {other:?} 不受支持", path.display()))),
        }
    }
    Ok(count)
}

fn unpack_into(
    payload: &Path,
    staging: &Path,
    sha256: &str,
    cancel: &dyn Fn() -> bool,
    written: &dyn Fn(usize),
) -> Result<()> {
    fs::create_dir_all(staging)?;
    let mut archive = open_archive(payload)?;
    archive.set_preserve_permissions(true);
    let mut done = 0usize;
    for entry in archive.entries().map_err(|e| ComponentError::Archive(e.to_string()))? {
        if cancel() {
            return Err(ComponentError::Cancelled);
        }
        let mut entry = entry.map_err(|e| ComponentError::Archive(e.to_string()))?;
        if !entry.unpack_in(staging).map_err(|e| ComponentError::Archive(e.to_string()))? {
            return Err(ComponentError::Archive("条目越出目标目录".into()));
        }
        done += 1;
        written(done);
    }
    fs::write(staging.join(STAMP_NAME), sha256)?;
    Ok(())
}
