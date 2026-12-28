use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::{AARCH64_LOADER, OS_RELEASE, hash_file};

const FILES: usize = 600;
/// Entry index (1-based) of `data/fNNNN`: two usr dirs, os-release, loader, `data/`, then files.
fn index_of(file: usize) -> u64 {
    6 + file as u64
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lunet-rootfs-resume-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = remove_tree(&self.0);
    }
}

fn content(i: usize) -> Vec<u8> {
    format!("file {i} ").repeat(i % 7 + 1).into_bytes()
}

fn header(kind: tar::EntryType, size: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(kind);
    header.set_size(size);
    header.set_mode(if kind == tar::EntryType::Directory { 0o755 } else { 0o644 });
    header.set_mtime(1_700_000_000);
    header
}

/// A bundle with directories, [`FILES`] files, a hard link and optionally one extra file.
fn bundle(dir: &Path, extra: Option<&str>) -> (PathBuf, Sha256Digest) {
    let mut builder = tar::Builder::new(Vec::new());
    let mut add = |kind: tar::EntryType, path: &str, data: &[u8]| {
        let mut h = header(kind, data.len() as u64);
        builder.append_data(&mut h, path, data).expect("append");
    };
    add(tar::EntryType::Directory, "./usr/", b"");
    add(tar::EntryType::Directory, "./usr/lib/", b"");
    add(tar::EntryType::Regular, &format!("./{OS_RELEASE}"), b"ID=lunet\n");
    add(tar::EntryType::Regular, &format!("./{AARCH64_LOADER}"), b"\x7fELF");
    add(tar::EntryType::Directory, "./data/", b"");
    for i in 0..FILES {
        add(tar::EntryType::Regular, &format!("./data/f{i:04}"), &content(i));
    }
    if let Some(name) = extra {
        add(tar::EntryType::Regular, name, b"x");
    }
    let mut link = header(tar::EntryType::Link, 0);
    builder
        .append_link(&mut link, "./data/link", "./data/f0001")
        .expect("link");
    let tar = builder.into_inner().expect("tar");
    let path = dir.join("bundle.tar.zst");
    fs::write(&path, zstd::encode_all(&tar[..], 3).expect("zstd")).expect("bundle");
    let (digest, _) = hash_file(&path).expect("hash");
    (path, digest)
}

/// Relative path → file contents (`None` for directories).
fn listing(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                out.insert(rel, None);
                walk(root, &path, out);
            } else {
                out.insert(rel, Some(fs::read(&path).expect("read")));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn reference(s: &Scratch, bundle: &Path, digest: &Sha256Digest) -> BTreeMap<String, Option<Vec<u8>>> {
    let dest = s.0.join("reference");
    crate::import(bundle, digest, &dest, &mut |_| true).expect("plain import");
    listing(&dest)
}

/// Cancel at the first report of `phase` (or at entry `at` of the unpack).
fn stop_at(phase: Phase, at: u64) -> impl FnMut(Progress) -> bool {
    move |p| !(p.phase == phase && (phase != Phase::Unpack || p.done == at))
}

fn staged(dest: &Path) -> PathBuf {
    staging_path(dest)
}

fn file_in(root: &Path, i: usize) -> PathBuf {
    root.join("data").join(format!("f{i:04}"))
}

#[test]
fn fresh_import_matches_the_plain_import_and_leaves_no_journal() {
    let s = Scratch::new();
    let (bundle, digest) = bundle(&s.0, None);
    let expected = reference(&s, &bundle, &digest);
    let dest = s.0.join("tree");
    let outcome = import(&bundle, &digest, &dest, &mut |_| true).expect("import");
    assert!(matches!(outcome, ImportOutcome::Imported { .. }));
    assert_eq!(listing(&dest), expected);
    assert!(!dest.join(JOURNAL_NAME).exists());
    assert!(!staged(&dest).exists());
    assert_eq!(checkpoint(&dest), None);
    assert_eq!(
        import(&bundle, &digest, &dest, &mut |_| true).expect("again"),
        ImportOutcome::AlreadyPresent
    );
}

#[test]
fn pause_in_every_phase_then_resume_gives_the_same_tree() {
    let s = Scratch::new();
    let (bundle, digest) = bundle(&s.0, None);
    let expected = reference(&s, &bundle, &digest);
    let dest = s.0.join("tree");

    // Verify and dry pass of a fresh import: nothing is written yet.
    for phase in [Phase::Verify, Phase::Scan] {
        let result = import(&bundle, &digest, &dest, &mut stop_at(phase, 0));
        assert_eq!(result, Err(RootfsError::Cancelled), "{phase:?}");
        assert!(!dest.exists() && !staged(&dest).exists(), "{phase:?}");
    }

    // Unpack: the staging tree and its checkpoint stay, and it is not a usable tree.
    let at = index_of(300);
    let result = import(&bundle, &digest, &dest, &mut stop_at(Phase::Unpack, at));
    assert_eq!(result, Err(RootfsError::Cancelled));
    assert!(!dest.exists(), "a cut-off unpack is never renamed into place");
    assert!(!staged(&dest).join(STAMP_NAME).exists(), "and never stamped");
    let cp = checkpoint(&dest).expect("checkpoint");
    assert_eq!(cp.done, at - 1);
    // The hard link is the last entry, right after the last file.
    assert_eq!(cp.entries, index_of(FILES));
    let bytes: u64 = 9 + 4 + (0..300).map(|i| content(i).len() as u64).sum::<u64>();
    assert_eq!(cp.bytes, bytes);

    // Verify phase of the resumed import: cancelling keeps the staging tree and its checkpoint.
    let result = import(&bundle, &digest, &dest, &mut stop_at(Phase::Verify, 0));
    assert_eq!(result, Err(RootfsError::Cancelled));
    assert_eq!(checkpoint(&dest), Some(cp));

    let mut scanned = false;
    import(&bundle, &digest, &dest, &mut |p| {
        scanned |= p.phase == Phase::Scan;
        true
    })
    .expect("resume");
    assert!(!scanned, "a resumed import skips the dry pass");
    assert_eq!(listing(&dest), expected);
    assert!(!staged(&dest).exists());
}

#[test]
fn resume_keeps_complete_entries_and_rewrites_the_rest() {
    let s = Scratch::new();
    let (bundle, digest) = bundle(&s.0, None);
    let expected = reference(&s, &bundle, &digest);
    let dest = s.0.join("tree");
    let _ = import(&bundle, &digest, &dest, &mut stop_at(Phase::Unpack, index_of(300)));
    let staging = staged(&dest);
    let cp = checkpoint(&dest).expect("checkpoint");

    // A process kill: the journal lags behind (last checkpoint at entry 256), the entry being
    // written when it died is half there.
    let lagging = Checkpoint { done: CHECKPOINT_EVERY, ..cp };
    write_journal(&staging, &hex(&digest), lagging).expect("journal");
    fs::write(file_in(&staging, 280), b"fi").expect("half-written");
    // A complete entry before the checkpoint, changed in place with the same size: if it is
    // kept, the resume did not unpack it again.
    let kept = 10;
    let mut marked = content(kept);
    marked[0] = b'F';
    fs::write(file_in(&staging, kept), &marked).expect("mark");

    import(&bundle, &digest, &dest, &mut |_| true).expect("resume");
    assert_eq!(fs::read(file_in(&dest, kept)).unwrap(), marked, "complete entries are not rewritten");
    assert_eq!(fs::read(file_in(&dest, 280)).unwrap(), content(280), "the cut entry is rewritten");
    let mut tree = listing(&dest);
    tree.insert(format!("data/f{kept:04}"), Some(content(kept)));
    assert_eq!(tree, expected);
}

#[test]
fn discarding_the_staging_tree_starts_over_from_zero() {
    let s = Scratch::new();
    let (bundle, digest) = bundle(&s.0, None);
    let expected = reference(&s, &bundle, &digest);
    let dest = s.0.join("tree");
    let _ = import(&bundle, &digest, &dest, &mut stop_at(Phase::Unpack, index_of(300)));
    let staging = staged(&dest);
    fs::write(file_in(&staging, 10), b"X").expect("mark");
    remove_tree(&staging).expect("discard");
    assert_eq!(checkpoint(&dest), None);

    let mut scanned = false;
    import(&bundle, &digest, &dest, &mut |p| {
        scanned |= p.phase == Phase::Scan;
        true
    })
    .expect("import");
    assert!(scanned, "a discarded import runs the dry pass again");
    assert_eq!(listing(&dest), expected);
}

#[test]
fn staging_without_a_journal_of_this_bundle_is_started_over() {
    let s = Scratch::new();
    let (bundle, digest) = bundle(&s.0, None);
    let expected = reference(&s, &bundle, &digest);
    let dest = s.0.join("tree");
    let staging = staged(&dest);

    // Left by the plain import (no journal).
    fs::create_dir_all(staging.join("data")).unwrap();
    fs::write(staging.join("junk"), b"junk").unwrap();
    import(&bundle, &digest, &dest, &mut |_| true).expect("import");
    assert_eq!(listing(&dest), expected);

    // Journal of another bundle.
    let other = s.0.join("other");
    fs::create_dir_all(staged(&other)).unwrap();
    fs::write(staged(&other).join("junk"), b"junk").unwrap();
    let cp = Checkpoint { entries: 9999, done: 9000, bytes: 1 };
    write_journal(&staged(&other), &"0".repeat(64), cp).unwrap();
    let bad = s.0.join("incomplete.tar.zst");
    fs::write(&bad, b"incomplete").unwrap();
    assert_eq!(import(&bad, &digest, &other, &mut |_| true), Err(RootfsError::DigestMismatch));
    assert_eq!(checkpoint(&other), Some(cp));
    assert_eq!(fs::read(staged(&other).join("junk")).unwrap(), b"junk");
    import(&bundle, &digest, &other, &mut |_| true).expect("import");
    assert_eq!(listing(&other), expected);
}

#[test]
fn a_mismatch_found_before_the_rename_rewinds_and_is_written_next_time() {
    let s = Scratch::new();
    let (bundle, digest) = bundle(&s.0, None);
    let expected = reference(&s, &bundle, &digest);
    let dest = s.0.join("tree");
    let _ = import(&bundle, &digest, &dest, &mut stop_at(Phase::Unpack, index_of(300)));
    // A complete entry lost behind the journal's back (e.g. power loss before writeback).
    fs::remove_file(file_in(&staged(&dest), 10)).unwrap();

    let result = import(&bundle, &digest, &dest, &mut |_| true);
    assert!(
        matches!(&result, Err(RootfsError::Unpack { entry, kind: io::ErrorKind::InvalidData }) if entry.ends_with("f0010")),
        "{result:?}"
    );
    assert!(!dest.exists(), "a tree failing the check is not renamed into place");
    assert_eq!(checkpoint(&dest).map(|cp| cp.done), Some(index_of(10) - 1));

    import(&bundle, &digest, &dest, &mut |_| true).expect("resume");
    assert_eq!(listing(&dest), expected);
}

#[test]
fn an_entry_named_like_the_journal_is_refused() {
    let s = Scratch::new();
    let (bundle, digest) = bundle(&s.0, Some("./.lunet-import-journal"));
    let dest = s.0.join("tree");
    let result = import(&bundle, &digest, &dest, &mut |_| true);
    assert_eq!(result, Err(RootfsError::ForbiddenEntry(JOURNAL_NAME.into())));
    assert!(!dest.exists());
}

#[test]
fn journal_round_trips_and_rejects_garbage() {
    let s = Scratch::new();
    let cp = Checkpoint { entries: 10, done: 4, bytes: 99 };
    write_journal(&s.0, "ab", cp).unwrap();
    assert_eq!(read_journal(&s.0), Some(("ab".into(), cp)));
    fs::write(s.0.join(JOURNAL_NAME), "lunet-import 1\nsha256 ab\nentries 1\ndone 4\nbytes 0\n").unwrap();
    assert_eq!(read_journal(&s.0), None, "done beyond the entry count");
    fs::write(s.0.join(JOURNAL_NAME), "something else").unwrap();
    assert_eq!(read_journal(&s.0), None);
}
