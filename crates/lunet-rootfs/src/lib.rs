//! Import of a Lunet guest rootfs bundle.
//!
//! Bundle format v1 is a zstd-compressed tar of a complete aarch64 Linux tree,
//! produced with `tar -C root . | zstd --ultra -22 --long=27` and decoded with a window limit of
//! [`WINDOW_LOG_MAX`] (2^27 = 128 MiB). The format is
//! recognised structurally: every entry is a file, directory, symlink or hard link with a
//! relative path, and the tree carries [`OS_RELEASE`] and the aarch64 loader [`AARCH64_LOADER`].
//!
//! Import order: the whole file is hashed and compared with the pinned SHA-256 before a single
//! byte is decompressed; the zstd frame magic and every entry are then checked in a dry pass;
//! only then is the tree unpacked into a staging directory beside the destination, stamped with
//! the digest ([`STAMP_NAME`]) and renamed into place. A destination whose stamp already holds
//! the same digest is reported as present and left untouched; any other existing destination is
//! refused. There is no fallback reader.
//!
//! Every phase reports [`Progress`] to the caller's observer, whose `false` return cancels the
//! import ([`RootfsError::Cancelled`]); a cancelled import leaves no staging tree behind.
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Component, Path, PathBuf};

use lunet_pc_runtime::manifest::Sha256Digest;
use sha2_compat::{Digest, Sha256};
use tar::{Archive, EntryType};

/// Stamp written at the root of an imported tree; holds the bundle SHA-256 as lowercase hex.
pub const STAMP_NAME: &str = ".lunet-rootfs.sha256";
pub const OS_RELEASE: &str = "usr/lib/os-release";
pub const AARCH64_LOADER: &str = "usr/lib/ld-linux-aarch64.so.1";
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
/// Largest zstd window accepted, matching the producer's `--long=27`.
pub const WINDOW_LOG_MAX: u32 = 27;

/// Resumable import of the desktop rootfs ([`resume::import`]).
pub mod resume;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootfsError {
    Io(io::ErrorKind),
    DigestMismatch,
    /// Not a zstd stream, or the tree lacks `usr/lib/os-release`.
    UnknownFormat,
    /// The tree has no aarch64 loader.
    UnsupportedArch,
    /// Entry type other than file, directory, symlink or hard link (devices, fifos, ...).
    ForbiddenEntry(String),
    /// Absolute or `..` path: the entry would land outside the destination.
    EscapingEntry(String),
    /// Writing one entry failed (the dry pass had accepted it).
    Unpack { entry: String, kind: io::ErrorKind },
    /// Destination exists without a stamp for this digest.
    DestinationExists(PathBuf),
    /// The progress observer asked to stop.
    Cancelled,
}

/// Import phase reported to the progress observer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Hashing the bundle; units are compressed bytes.
    Verify,
    /// Dry pass over the entries; units are entries, total unknown (0).
    Scan,
    /// Writing the tree; units are entries, total from the dry pass.
    Unpack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}

/// Progress observer; returning `false` cancels the import.
pub type Observer<'a> = &'a mut dyn FnMut(Progress) -> bool;

fn report(
    observer: &mut dyn FnMut(Progress) -> bool,
    phase: Phase,
    done: u64,
    total: u64,
) -> Result<(), RootfsError> {
    if observer(Progress { phase, done, total }) {
        Ok(())
    } else {
        Err(RootfsError::Cancelled)
    }
}

impl From<io::Error> for RootfsError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportOutcome {
    Imported { entries: u64, compressed_bytes: u64 },
    AlreadyPresent,
}

/// Stream the file through SHA-256; returns the digest and length.
pub fn hash_file(path: &Path) -> Result<(Sha256Digest, u64), RootfsError> {
    hash_observed(&mut File::open(path)?, &mut |_| true)
}

fn hash_observed(
    file: &mut File,
    observer: &mut dyn FnMut(Progress) -> bool,
) -> Result<(Sha256Digest, u64), RootfsError> {
    let total = file.metadata()?.len();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        len += n as u64;
        report(observer, Phase::Verify, len, total)?;
    }
    Ok((Sha256Digest(hasher.finalize().into()), len))
}

fn verified_bundle(
    bundle: &Path,
    expected: &Sha256Digest,
    observer: Observer<'_>,
) -> Result<(File, u64), RootfsError> {
    // Android publishes an image by renaming it over the previous path. Keep the
    // verified handle through both archive passes even if a new copy arrives.
    let mut file = File::open(bundle)?;
    let (actual, compressed_bytes) = hash_observed(&mut file, observer)?;
    if &actual != expected {
        return Err(RootfsError::DigestMismatch);
    }
    let mut magic = [0u8; 4];
    file.rewind()?;
    if file.read_exact(&mut magic).is_err() || magic != ZSTD_MAGIC {
        return Err(RootfsError::UnknownFormat);
    }
    Ok((file, compressed_bytes))
}

fn hex(digest: &Sha256Digest) -> String {
    digest.0.iter().map(|b| format!("{b:02x}")).collect()
}

fn staging_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".importing");
    dest.with_file_name(name)
}

fn stamp_matches(dest: &Path, expected: &Sha256Digest) -> bool {
    fs::read_to_string(dest.join(STAMP_NAME)).is_ok_and(|s| s.trim() == hex(expected))
}

/// Install `bundle` at `dest` after verifying it against `expected`; a tree already imported
/// from the same digest is kept as is. `observer` sees every phase and may cancel.
pub fn import(
    bundle: &Path,
    expected: &Sha256Digest,
    dest: &Path,
    observer: Observer<'_>,
) -> Result<ImportOutcome, RootfsError> {
    if dest.exists() {
        return if stamp_matches(dest, expected) {
            Ok(ImportOutcome::AlreadyPresent)
        } else {
            Err(RootfsError::DestinationExists(dest.to_path_buf()))
        };
    }
    let staging = staging_path(dest);
    if staging.exists() {
        return Err(RootfsError::DestinationExists(staging));
    }
    let (mut file, compressed_bytes) = verified_bundle(bundle, expected, observer)?;
    let entries = scan(&mut file, observer)?;

    // The staging tree sits beside the destination, so its parent (e.g. `files/guest` on a fresh
    // install) must exist first. It is created here and kept even if the import then fails: at
    // most an empty parent directory is left, never a partial tree.
    if let Some(parent) = staging.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(&staging)?;
    let unpacked = unpack(&mut file, &staging, entries, observer)
        .and_then(|()| Ok(fs::write(staging.join(STAMP_NAME), hex(expected))?));
    match unpacked {
        Ok(()) => {
            fs::rename(&staging, dest)?;
            Ok(ImportOutcome::Imported {
                entries,
                compressed_bytes,
            })
        }
        Err(e) => {
            // The staging tree is ours alone; a failed import leaves no staging tree behind. A parent
            // directory created above for the staging tree is not removed and may remain, empty.
            fs::remove_dir_all(&staging)?;
            Err(e)
        }
    }
}

fn archive(bundle: &mut File) -> Result<Archive<impl Read + '_>, RootfsError> {
    bundle.rewind()?;
    let mut decoder = zstd::stream::read::Decoder::new(bundle)?;
    decoder.window_log_max(WINDOW_LOG_MAX)?;
    Ok(Archive::new(decoder))
}

/// A relative path made only of normal components (and `.`).
fn contained(path: &Path) -> bool {
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn relative(path: &Path) -> PathBuf {
    path.components().filter(|c| *c != Component::CurDir).collect()
}

/// Dry pass: checks entry types, paths and the required tree members without writing anything.
fn scan(bundle: &mut File, observer: &mut dyn FnMut(Progress) -> bool) -> Result<u64, RootfsError> {
    let mut archive = archive(bundle)?;
    let (mut os_release, mut loader, mut count) = (false, false, 0u64);
    for entry in archive.entries()? {
        let entry = entry?;
        let path = entry.path()?.into_owned();
        let name = path.to_string_lossy().into_owned();
        match entry.header().entry_type() {
            EntryType::Regular | EntryType::Directory | EntryType::Symlink | EntryType::Link => {}
            _ => return Err(RootfsError::ForbiddenEntry(name)),
        }
        if !contained(&path) {
            return Err(RootfsError::EscapingEntry(name));
        }
        if entry.header().entry_type() == EntryType::Link
            && !entry.link_name()?.is_some_and(|target| contained(&target))
        {
            return Err(RootfsError::EscapingEntry(name));
        }
        let rel = relative(&path);
        os_release |= rel == Path::new(OS_RELEASE);
        loader |= rel == Path::new(AARCH64_LOADER);
        count += 1;
        report(observer, Phase::Scan, count, 0)?;
    }
    if !os_release {
        return Err(RootfsError::UnknownFormat);
    }
    if !loader {
        return Err(RootfsError::UnsupportedArch);
    }
    Ok(count)
}

fn unpack(
    bundle: &mut File,
    staging: &Path,
    total: u64,
    observer: &mut dyn FnMut(Progress) -> bool,
) -> Result<(), RootfsError> {
    let mut archive = archive(bundle)?;
    archive.set_preserve_permissions(true);
    archive.set_preserve_mtime(true);
    archive.set_overwrite(false);
    let failed = |name: &str, e: io::Error| RootfsError::Unpack {
        entry: name.to_string(),
        kind: e.kind(),
    };
    // Directory modes are applied after their contents, so read-only directories unpack.
    let mut directories = Vec::new();
    let mut done = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        done += 1;
        report(observer, Phase::Unpack, done, total)?;
        if entry.header().entry_type() == EntryType::Directory {
            directories.push(entry);
            continue;
        }
        let name = entry.path()?.to_string_lossy().into_owned();
        if entry.header().entry_type() == EntryType::Link {
            // Android's SELinux policy denies link(2) to apps; a hard link becomes a copy.
            let target = entry
                .link_name()?
                .ok_or_else(|| RootfsError::EscapingEntry(name.clone()))?;
            let to = staging.join(relative(&entry.path()?));
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| failed(&name, e))?;
            }
            fs::copy(staging.join(relative(&target)), &to).map_err(|e| failed(&name, e))?;
            continue;
        }
        entry.unpack_in(staging).map_err(|e| failed(&name, e))?;
    }
    for mut dir in directories.into_iter().rev() {
        let name = dir.path()?.to_string_lossy().into_owned();
        dir.unpack_in(staging).map_err(|e| failed(&name, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "lunet-rootfs-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            if dir.exists() {
                fs::remove_dir_all(&dir).expect("clean scratch");
            }
            fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(EntryType::Regular);
            header.set_cksum();
            builder.append_data(&mut header, name, *data).expect("append");
        }
        builder.into_inner().expect("tar")
    }

    type Files<'a> = &'a [(&'a str, &'a [u8])];

    const OS: (&str, &[u8]) = ("./usr/lib/os-release", b"NAME=\"Arch Linux ARM\"\n");
    const LD: (&str, &[u8]) = ("./usr/lib/ld-linux-aarch64.so.1", b"\x7fELF");

    fn write_bundle(dir: &Path, bytes: &[u8]) -> (PathBuf, Sha256Digest) {
        let path = dir.join("rootfs.tar.zst");
        fs::write(&path, bytes).expect("write bundle");
        (path, Sha256Digest(Sha256::digest(bytes).into()))
    }

    fn zstd(bytes: &[u8]) -> Vec<u8> {
        zstd::encode_all(bytes, 3).expect("zstd")
    }

    /// Same frame shape as `zstd --long=27`: long-distance matching, 2^`log` window, no pledged size.
    fn zstd_long(bytes: &[u8], log: u32) -> Vec<u8> {
        let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).expect("encoder");
        enc.long_distance_matching(true).expect("ldm");
        enc.window_log(log).expect("window log");
        io::Write::write_all(&mut enc, bytes).expect("encode");
        enc.finish().expect("finish")
    }

    #[test]
    fn long27_bundle_is_imported_and_wider_window_is_refused() {
        let s = Scratch::new("long27");
        let bytes = zstd_long(&tar_of(&[OS, LD, ("./usr/bin/true", b"x")]), WINDOW_LOG_MAX);
        let (bundle, digest) = write_bundle(&s.0, &bytes);
        let dest = s.0.join("root");
        assert_eq!(
            import(&bundle, &digest, &dest, &mut |_| true),
            Ok(ImportOutcome::Imported {
                entries: 3,
                compressed_bytes: bytes.len() as u64
            })
        );
        assert!(dest.join("usr/bin/true").is_file());

        let wide = zstd_long(&tar_of(&[OS, LD]), WINDOW_LOG_MAX + 1);
        let (bundle, digest) = write_bundle(&s.0, &wide);
        let dest = s.0.join("wide");
        assert!(import(&bundle, &digest, &dest, &mut |_| true).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn verified_bundle_is_installed_then_skipped() {
        let s = Scratch::new("ok");
        let bytes = zstd(&tar_of(&[OS, LD, ("./usr/bin/true", b"x")]));
        let (bundle, digest) = write_bundle(&s.0, &bytes);
        let dest = s.0.join("root");
        assert_eq!(
            import(&bundle, &digest, &dest, &mut |_| true),
            Ok(ImportOutcome::Imported {
                entries: 3,
                compressed_bytes: bytes.len() as u64
            })
        );
        assert_eq!(fs::read(dest.join(OS_RELEASE)).expect("file"), OS.1);
        assert!(!staging_path(&dest).exists());
        assert_eq!(
            import(&bundle, &digest, &dest, &mut |_| true),
            Ok(ImportOutcome::AlreadyPresent)
        );
    }

    #[test]
    fn publishing_a_new_bundle_during_import_does_not_change_the_verified_input() {
        for install in [import, resume::import] {
            for phase in [Phase::Verify, Phase::Scan] {
                let s = Scratch::new("replace");
                let original = zstd(&tar_of(&[OS, LD, ("payload", b"verified")]));
                let replacement = zstd(&tar_of(&[OS, LD, ("payload", b"different")]));
                let (bundle, digest) = write_bundle(&s.0, &original);
                let dest = s.0.join("root");
                let mut replaced = false;
                let result = install(&bundle, &digest, &dest, &mut |progress| {
                    if progress.phase == phase && !replaced {
                        fs::rename(&bundle, s.0.join("previous")).unwrap();
                        fs::write(&bundle, &replacement).unwrap();
                        replaced = true;
                    }
                    true
                });
                assert!(replaced, "{phase:?}");
                assert!(matches!(result, Ok(ImportOutcome::Imported { .. })), "{result:?}");
                assert_eq!(fs::read(dest.join("payload")).unwrap(), b"verified", "{phase:?}");
            }
        }
    }

    #[test]
    fn missing_destination_parent_is_created() {
        let s = Scratch::new("parent");
        let bytes = zstd(&tar_of(&[OS, LD]));
        let (bundle, digest) = write_bundle(&s.0, &bytes);
        // Mirrors a fresh app install: `files` exists, `files/guest` does not.
        let dest = s.0.join("guest").join("rootfs");
        assert!(!s.0.join("guest").exists());
        assert_eq!(
            import(&bundle, &digest, &dest, &mut |_| true),
            Ok(ImportOutcome::Imported {
                entries: 2,
                compressed_bytes: bytes.len() as u64
            })
        );
        assert_eq!(fs::read(dest.join(OS_RELEASE)).expect("file"), OS.1);
        assert!(!staging_path(&dest).exists());
    }

    #[test]
    fn hard_links_are_materialised_as_copies() {
        let s = Scratch::new("link");
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in [OS, LD, ("./usr/bin/dumpe2fs", b"elf".as_slice())] {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_entry_type(EntryType::Regular);
            builder.append_data(&mut header, name, data).expect("append");
        }
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(EntryType::Link);
        header.set_size(0);
        header.set_mode(0o755);
        builder
            .append_link(&mut header, "./usr/sbin/e2mmpstatus", "./usr/bin/dumpe2fs")
            .expect("link");
        let (bundle, digest) = write_bundle(&s.0, &zstd(&builder.into_inner().expect("tar")));
        let dest = s.0.join("root");
        assert!(matches!(
            import(&bundle, &digest, &dest, &mut |_| true),
            Ok(ImportOutcome::Imported { entries: 4, .. })
        ));
        assert_eq!(fs::read(dest.join("usr/sbin/e2mmpstatus")).expect("copy"), b"elf");
    }

    #[test]
    fn digest_mismatch_is_rejected_before_unpacking() {
        let s = Scratch::new("digest");
        let (bundle, _) = write_bundle(&s.0, &zstd(&tar_of(&[OS, LD])));
        let dest = s.0.join("root");
        assert_eq!(
            import(&bundle, &Sha256Digest([0; 32]), &dest, &mut |_| true),
            Err(RootfsError::DigestMismatch)
        );
        assert!(!dest.exists());
        assert!(!staging_path(&dest).exists());
    }

    #[test]
    fn uncompressed_tar_is_an_unknown_format() {
        let s = Scratch::new("plain");
        let (bundle, digest) = write_bundle(&s.0, &tar_of(&[OS, LD]));
        assert_eq!(
            import(&bundle, &digest, &s.0.join("root"), &mut |_| true),
            Err(RootfsError::UnknownFormat)
        );
    }

    #[test]
    fn trees_without_os_release_or_loader_are_rejected() {
        let s = Scratch::new("tree");
        let cases: [(Files<'_>, RootfsError); 2] = [
            (&[LD], RootfsError::UnknownFormat),
            (&[OS, ("./usr/lib/ld-linux-x86-64.so.2", b"x")], RootfsError::UnsupportedArch),
        ];
        for (i, (files, expected)) in cases.into_iter().enumerate() {
            let (bundle, digest) = write_bundle(&s.0, &zstd(&tar_of(files)));
            let dest = s.0.join(format!("root{i}"));
            assert_eq!(import(&bundle, &digest, &dest, &mut |_| true), Err(expected));
            assert!(!dest.exists());
            assert!(!staging_path(&dest).exists());
        }
    }

    #[test]
    fn foreign_destination_is_never_overwritten() {
        let s = Scratch::new("exists");
        let (bundle, digest) = write_bundle(&s.0, &zstd(&tar_of(&[OS, LD])));
        let dest = s.0.join("root");
        fs::create_dir(&dest).expect("dest");
        fs::write(dest.join(STAMP_NAME), hex(&Sha256Digest([1; 32]))).expect("stamp");
        assert_eq!(
            import(&bundle, &digest, &dest, &mut |_| true),
            Err(RootfsError::DestinationExists(dest.clone()))
        );
    }

    #[test]
    fn progress_covers_every_phase_and_cancel_leaves_nothing() {
        let s = Scratch::new("progress");
        let bytes = zstd(&tar_of(&[OS, LD, ("./usr/bin/true", b"x")]));
        let (bundle, digest) = write_bundle(&s.0, &bytes);
        let dest = s.0.join("root");
        let len = bytes.len() as u64;
        let mut seen = Vec::new();
        assert_eq!(
            import(&bundle, &digest, &dest, &mut |p| {
                seen.push(p);
                true
            }),
            Ok(ImportOutcome::Imported {
                entries: 3,
                compressed_bytes: len
            })
        );
        assert_eq!(
            seen.first(),
            Some(&Progress {
                phase: Phase::Verify,
                done: len,
                total: len
            })
        );
        assert_eq!(
            seen.last(),
            Some(&Progress {
                phase: Phase::Unpack,
                done: 3,
                total: 3
            })
        );
        fs::remove_dir_all(&dest).expect("reset");

        assert_eq!(
            import(&bundle, &digest, &dest, &mut |p| p.phase != Phase::Unpack || p.done < 2),
            Err(RootfsError::Cancelled)
        );
        assert!(!dest.exists());
        assert!(!staging_path(&dest).exists());
    }
}
