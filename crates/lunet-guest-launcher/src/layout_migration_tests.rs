use super::*;
use crate::rootfs_layout::Layout;
use std::fs;

const OK: Preflight = Preflight {
    free_bytes: u64::MAX,
    wineserver_running: false,
};

/// Fresh fixture under the system temp dir; the fixed name is removed only by this test helper.
fn fixture(name: &str) -> (PathBuf, Layout, PathBuf) {
    let root =
        std::env::temp_dir().join(format!("lunet-layout-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let files = root.join("files");
    let tree = files.join("components/trees/base/abc");
    let w = |rel: &str, body: &str| {
        let p = tree.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    };
    w("opt/steam/config/config.vdf", "cfg");
    w("opt/steam/steamapps/appmanifest_1.acf", "m");
    w("opt/steam/steamapps/libraryfolders.vdf", "lf");
    w("opt/steam/steamapps/common/game/data.bin", "game");
    w("home/lunet/.fex-emu/Config.json", "{}");
    w("home/lunet/.wine/system.reg", "reg");
    w("home/lunet/notes", "n");
    w("usr/local/bin/lunet-steam", "#!/bin/bash\n");
    w("var/tmp/p26/steam_args", "-x");
    #[cfg(unix)]
    std::os::unix::fs::symlink("/opt/steam", tree.join("home/lunet/.steam-link")).unwrap();
    (root, Layout::new(&files), tree)
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap().map(Result::unwrap) {
        let (p, ft) = (e.path(), e.file_type().unwrap());
        if ft.is_dir() {
            out.extend(snapshot(&p));
        } else if ft.is_file() {
            out.push((p.clone(), fs::read(p).unwrap()));
        }
    }
    out.sort();
    out
}

#[test]
fn dry_run_lists_top_level_only_and_writes_nothing() {
    let (root, layout, tree) = fixture("dry");
    let p = plan(&layout, &tree, "20261102-2145").unwrap();
    let before = snapshot(layout.files_dir());
    let lines = p.describe(&layout);
    p.copy_size().unwrap();
    assert_eq!(snapshot(layout.files_dir()), before);
    assert!(lines.contains(&"copy opt/steam -> userdata/steam (present)".to_owned()));
    assert!(
        lines.contains(
            &"backup home/lunet/.steam -> layout-backup/20261102-2145/home/lunet/.steam (missing)"
                .to_owned()
        )
    );
    assert!(
        lines
            .iter()
            .all(|l| !l.contains("config.vdf") && !l.contains("appmanifest"))
    );
    assert!(!layout.userdata().exists() && !layout.marker().exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_backs_up_copies_and_never_touches_the_old_tree() {
    let (root, layout, tree) = fixture("apply");
    let before = snapshot(&tree);
    let r = plan(&layout, &tree, "b1")
        .unwrap()
        .apply(&layout, &OK)
        .unwrap();
    assert_eq!(snapshot(&tree), before, "old tree is read-only");
    assert!(tree.join(FEX_HOME).is_dir());
    assert!(
        !layout.home().join(".fex-emu").exists(),
        "new HOME never holds .fex-emu"
    );
    assert_eq!(r.verified, r.files_copied + r.files_skipped);
    assert!(r.files_copied > 0);
    let b = layout.backups().join("b1");
    assert_eq!(
        fs::read(b.join("opt/steam/config/config.vdf")).unwrap(),
        b"cfg"
    );
    assert!(b.join("opt/steam/steamapps/appmanifest_1.acf").is_file());
    assert!(b.join("opt/steam/steamapps/libraryfolders.vdf").is_file());
    assert!(
        !b.join("opt/steam/steamapps/common").exists(),
        "games are not backed up"
    );
    assert_eq!(fs::read(layout.fex().join("Config.json")).unwrap(), b"{}");
    assert!(layout.userdata().join("wine/legacy/system.reg").is_file());
    assert!(!layout.home().join(".wine").exists() && !layout.home().join(".fex-emu").exists());
    #[cfg(unix)]
    assert_eq!(
        fs::read_link(layout.home().join(".steam-link")).unwrap(),
        PathBuf::from("/opt/steam")
    );
    assert!(layout.runtime().join("bin/lunet-steam").is_file());
    assert!(
        !layout.files_dir().join("userdata/var").exists(),
        "dev config is not migrated"
    );
    assert_eq!(
        r.missing_sources,
        vec!["opt/steam/userdata", "home/lunet/.steam", "opt/p26/bin"]
    );
    assert_eq!(current_mode(&layout), LayoutMode::ThreeLayer);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_is_idempotent() {
    let (root, layout, tree) = fixture("idem");
    let p = plan(&layout, &tree, "b1").unwrap();
    let first = p.apply(&layout, &OK).unwrap();
    let after_first = snapshot(layout.files_dir());
    assert!(first.files_copied > 0);
    assert_eq!(first.verified, first.files_copied);
    let second = p.apply(&layout, &OK).unwrap();
    assert_eq!(second.files_copied, 0);
    assert_eq!(second.bytes_copied, 0);
    assert_eq!(second.files_skipped, first.files_copied);
    assert_eq!(second.verified, first.verified);
    assert_eq!(snapshot(layout.files_dir()), after_first);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn differing_destination_is_never_overwritten_and_marker_stays() {
    let (root, layout, tree) = fixture("conflict");
    fs::create_dir_all(layout.fex()).unwrap();
    fs::write(layout.fex().join("Config.json"), "user edited").unwrap();
    let err = plan(&layout, &tree, "b1")
        .unwrap()
        .apply(&layout, &OK)
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(
        fs::read(layout.fex().join("Config.json")).unwrap(),
        b"user edited"
    );
    assert_eq!(current_mode(&layout), LayoutMode::SingleTree);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rollback_restores_single_tree_and_keeps_everything() {
    let (root, layout, tree) = fixture("rollback");
    let before = snapshot(&tree);
    plan(&layout, &tree, "b1")
        .unwrap()
        .apply(&layout, &OK)
        .unwrap();
    let copies = snapshot(&layout.userdata());
    rollback(&layout).unwrap();
    rollback(&layout).unwrap();
    assert_eq!(current_mode(&layout), LayoutMode::SingleTree);
    assert_eq!(snapshot(&tree), before);
    assert_eq!(snapshot(&layout.userdata()), copies);
    plan(&layout, &tree, "b1")
        .unwrap()
        .apply(&layout, &OK)
        .unwrap();
    assert_eq!(current_mode(&layout), LayoutMode::ThreeLayer);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn space_and_wineserver_prechecks_abort_before_any_write() {
    let (root, layout, tree) = fixture("pre");
    let p = plan(&layout, &tree, "b1").unwrap();
    let need = required_free(p.copy_size().unwrap());
    assert_eq!(required_free(10 << 30), 13 << 30);
    let low = Preflight {
        free_bytes: need - 1,
        wineserver_running: false,
    };
    assert_eq!(
        p.apply(&layout, &low).unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    let busy = Preflight {
        free_bytes: u64::MAX,
        wineserver_running: true,
    };
    assert_eq!(
        p.apply(&layout, &busy).unwrap_err().kind(),
        io::ErrorKind::ResourceBusy
    );
    assert!(!layout.userdata().exists() && !layout.backups().exists());
    let ok = Preflight {
        free_bytes: need,
        wineserver_running: false,
    };
    p.apply(&layout, &ok).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_verification_keeps_the_old_layout() {
    let (root, layout, tree) = fixture("verify");
    let p = plan(&layout, &tree, "b1").unwrap();
    fs::create_dir_all(layout.fex()).unwrap();
    fs::write(layout.fex().join("Config.json"), "[]").unwrap();
    let err = p.apply(&layout, &OK).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(current_mode(&layout), LayoutMode::SingleTree);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn resume_rejects_a_late_mismatch_outside_the_previous_sample() {
    let (root, layout, tree) = fixture("resume");
    let source = tree.join("home/lunet/.fex-emu");
    let body = vec![0x44; 128 * 1024 + 1];
    for i in 0..16 {
        fs::write(source.join(format!("{i:02}.bin")), &body).unwrap();
    }
    let p = plan(&layout, &tree, "b1").unwrap();
    fs::create_dir_all(layout.fex()).unwrap();
    let conflict = layout.fex().join("13.bin");
    let mut other = body.clone();
    *other.last_mut().unwrap() = 0x45;
    fs::write(&conflict, &other).unwrap();
    let err = p.apply(&layout, &OK).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(fs::read(&conflict).unwrap(), other);
    assert_eq!(fs::read(source.join("13.bin")).unwrap(), body);
    assert!(!layout.marker().exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_tree_and_stale_temporary_files_do_not_publish_or_overwrite() {
    let (root, layout, tree) = fixture("staging");
    let empty = tree.join("missing");
    let missing = plan(&layout, &empty, "b1").unwrap();
    for create in [false, true] {
        if create {
            fs::create_dir(&empty).unwrap();
        }
        assert_eq!(
            missing.apply(&layout, &OK).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert!(!layout.marker().exists());
    }

    fs::create_dir_all(layout.fex()).unwrap();
    let old = layout.fex().join("Config.json.lunet-tmp");
    fs::write(&old, "recovery").unwrap();
    plan(&layout, &tree, "b1")
        .unwrap()
        .apply(&layout, &OK)
        .unwrap();
    assert_eq!(fs::read(&old).unwrap(), b"recovery");
    assert_eq!(fs::read(layout.fex().join("Config.json")).unwrap(), b"{}");
    fs::remove_dir_all(root).unwrap();
}
