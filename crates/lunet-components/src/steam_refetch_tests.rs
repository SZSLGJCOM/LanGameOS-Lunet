//! Steam client refetch: only allow-listed client files go, games and user data stay, symlinks
//! are never followed out of the Steam root, a running session refuses.

use std::fs;
use std::path::{Path, PathBuf};

use super::{EntryKind, KeepReason, REFETCH_TRASH, STEAM_UPDATER, SteamRefetchScope};
use crate::error::ComponentError;
use crate::store::Store;
use crate::tests::scratch;

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A client tree with the updater, Linux ARM64 runtime, installed games and user data.
fn steam_tree(root: &Path) -> PathBuf {
    let steam = root.join("steam");
    for (rel, bytes) in [
        (STEAM_UPDATER, &b"updater"[..]),
        ("steamrtarm64/steamclient.so", b"client-so"),
        ("steamrtarm64/libs/libSDL3.so.0", b"sdl"),
        ("linuxarm64/steamclient.so", b"sdk-so"),
        ("clientui/index.html", b"ui"),
        ("package/beta", b"publicbeta\n"),
        ("package/bins_linuxarm64.zip.vz.6f50_42", b"0123456789"),
        ("package/webkit_steamrt_linuxarm64.zip.vz.ddf0_89", b"01234"),
        ("package/steam_client_publicbeta_linuxarm64.installed", b"inst"),
        ("package/steam_client_publicbeta_linuxarm64.manifest", b"mani"),
        ("package/steam_client_metrics.bin", b"m"),
        ("steamapps/appmanifest_1055540.acf", b"\"AppState\" {}"),
        ("steamapps/libraryfolders.vdf", b"lf"),
        ("steamapps/common/A Short Hike/AShortHike.exe", b"MZ"),
        ("userdata/1/remote/save.dat", b"save"),
        ("config/config.vdf", b"cfg"),
        ("local.vdf", b"local"),
        ("ssfn0000", b"s"),
        ("logs/bootstrap_log.txt", b"log"),
        ("appcache/appinfo.vdf", b"ai"),
        ("compatibilitytools.d/lunet-wine/compatibilitytool.vdf", b"tool"),
        ("resource/crl-set", b"crl"),
    ] {
        put(&steam, rel, bytes);
    }
    steam
}

fn kept_after(steam: &Path) {
    for rel in [
        STEAM_UPDATER,
        "package/beta",
        "steamapps/appmanifest_1055540.acf",
        "steamapps/libraryfolders.vdf",
        "steamapps/common/A Short Hike/AShortHike.exe",
        "userdata/1/remote/save.dat",
        "config/config.vdf",
        "local.vdf",
        "ssfn0000",
        "logs/bootstrap_log.txt",
        "appcache/appinfo.vdf",
        "compatibilitytools.d/lunet-wine/compatibilitytool.vdf",
        "resource/crl-set",
    ] {
        assert!(steam.join(rel).is_file(), "{rel} must stay");
    }
    assert!(!steam.join(REFETCH_TRASH).exists());
}

#[test]
fn package_refetch_drops_only_downloads_and_the_install_record() {
    let root = scratch();
    let store = Store::open(root.join("store")).unwrap();
    let steam = steam_tree(&root);

    let plan = store.steam_refetch_plan(&steam, SteamRefetchScope::Package).unwrap();
    let removed: Vec<&str> = plan.remove.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(
        removed,
        [
            "package/bins_linuxarm64.zip.vz.6f50_42",
            "package/steam_client_metrics.bin",
            "package/steam_client_publicbeta_linuxarm64.installed",
            "package/steam_client_publicbeta_linuxarm64.manifest",
            "package/webkit_steamrt_linuxarm64.zip.vz.ddf0_89",
        ]
    );
    assert_eq!(plan.remove_bytes, 10 + 1 + 4 + 4 + 5);
    assert!(plan.updater_present);
    let reason = |p: &str| plan.keep.iter().find(|k| k.path == p).map(|k| k.reason);
    assert_eq!(reason("steamapps"), Some(KeepReason::Games));
    assert_eq!(reason("userdata"), Some(KeepReason::UserData));
    assert_eq!(reason("config"), Some(KeepReason::UserData));
    assert_eq!(reason("ssfn0000"), Some(KeepReason::UserData));
    assert_eq!(reason("compatibilitytools.d"), Some(KeepReason::Lunet));
    assert_eq!(reason("package/beta"), Some(KeepReason::Updater));
    assert_eq!(reason("resource"), Some(KeepReason::Unknown));
    // The plan changes nothing.
    assert!(steam.join("package/steam_client_publicbeta_linuxarm64.installed").is_file());

    let report = store.steam_refetch(&steam, SteamRefetchScope::Package).unwrap();
    assert_eq!((report.removed, report.freed), (5, plan.remove_bytes));
    kept_after(&steam);
    assert!(steam.join("steamrtarm64/steamclient.so").is_file() && steam.join("linuxarm64").is_dir());
    assert!(!steam.join("package/steam_client_publicbeta_linuxarm64.installed").exists());
    // Nothing left to do.
    assert!(store.steam_refetch_plan(&steam, SteamRefetchScope::Package).unwrap().remove.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn client_refetch_also_drops_client_trees_but_keeps_the_updater() {
    let root = scratch();
    let store = Store::open(root.join("store")).unwrap();
    let steam = steam_tree(&root);
    let plan = store.steam_refetch_plan(&steam, SteamRefetchScope::Client).unwrap();
    for rel in ["clientui", "linuxarm64", "steamrtarm64/libs", "steamrtarm64/steamclient.so"] {
        assert!(plan.remove.iter().any(|e| e.path == rel), "{rel} planned");
    }
    assert!(!plan.remove.iter().any(|e| e.path == STEAM_UPDATER || e.path.starts_with("steamapps")));
    store.steam_refetch(&steam, SteamRefetchScope::Client).unwrap();
    kept_after(&steam);
    assert!(!steam.join("linuxarm64").exists() && !steam.join("clientui").exists());
    assert!(!steam.join("steamrtarm64/libs").exists() && !steam.join("steamrtarm64/steamclient.so").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn running_session_missing_updater_and_bad_input_are_refused() {
    let root = scratch();
    let store = Store::open(root.join("store")).unwrap();
    let steam = steam_tree(&root);
    fs::create_dir_all(root.join("store/sessions")).unwrap();
    fs::write(root.join("store/sessions/s1.json"), b"{}").unwrap();
    assert!(matches!(store.steam_refetch(&steam, SteamRefetchScope::Package), Err(ComponentError::SessionActive)));
    // The plan is read-only, so it is still available.
    assert!(!store.steam_refetch_plan(&steam, SteamRefetchScope::Package).unwrap().remove.is_empty());
    assert!(steam.join("package/steam_client_publicbeta_linuxarm64.installed").is_file());
    fs::remove_dir_all(root.join("store/sessions")).unwrap();

    // Not a Steam directory (no updater): nothing is touched.
    let other = root.join("other");
    put(&other, "package/keep.zip", b"z");
    assert!(!store.steam_refetch_plan(&other, SteamRefetchScope::Package).unwrap().updater_present);
    assert!(matches!(store.steam_refetch(&other, SteamRefetchScope::Package), Err(ComponentError::InvalidInput(_))));
    assert!(other.join("package/keep.zip").is_file());

    assert!(store.steam_refetch_plan(Path::new("relative/steam"), SteamRefetchScope::Package).is_err());
    assert!(store.steam_refetch_plan(&root.join("absent"), SteamRefetchScope::Package).is_err());
    assert!(SteamRefetchScope::parse(Some("all")).is_err());
    assert_eq!(SteamRefetchScope::parse(None).unwrap(), SteamRefetchScope::Package);
    assert_eq!(SteamRefetchScope::parse(Some("client")).unwrap(), SteamRefetchScope::Client);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn leftover_trash_from_a_cut_short_refetch_is_finished() {
    let root = scratch();
    let store = Store::open(root.join("store")).unwrap();
    let steam = steam_tree(&root);
    put(&steam, &format!("{REFETCH_TRASH}/old.zip-1-0"), b"123");
    let plan = store.steam_refetch_plan(&steam, SteamRefetchScope::Package).unwrap();
    let trash = plan.remove.iter().find(|e| e.path == REFETCH_TRASH).unwrap();
    assert_eq!((trash.kind, trash.bytes), (EntryKind::Dir, 3));
    let report = store.steam_refetch(&steam, SteamRefetchScope::Package).unwrap();
    assert_eq!(report.removed, 5);
    assert_eq!(report.freed, plan.remove_bytes);
    kept_after(&steam);
    let _ = fs::remove_dir_all(&root);
}

/// Creates `link` -> `target`; false where the platform refuses (Windows without the privilege).
fn symlink(target: &Path, link: &Path, dir: bool) -> bool {
    #[cfg(unix)]
    let made = {
        let _ = dir;
        std::os::unix::fs::symlink(target, link)
    };
    #[cfg(windows)]
    let made = if dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    match made {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported
            || (cfg!(windows) && e.raw_os_error() == Some(1314)) =>
        {
            eprintln!("symlink checks unavailable: {e}");
            false
        }
        Err(e) => panic!("cannot create test link {}: {e}", link.display()),
    }
}

#[test]
fn symlinks_are_removed_as_links_and_never_followed_out_of_the_root() {
    let root = scratch();
    let store = Store::open(root.join("store")).unwrap();
    let steam = steam_tree(&root);
    let outside = root.join("outside");
    put(&outside, "precious.zip", b"precious");
    put(&outside, "dir/inner.so", b"inner");
    if !symlink(&outside.join("precious.zip"), &steam.join("package/linked.zip"), false)
        || !symlink(&outside.join("dir"), &steam.join("steamrtarm64/linkdir"), true)
    {
        fs::remove_dir_all(&root).unwrap();
        return;
    }
    let plan = store.steam_refetch_plan(&steam, SteamRefetchScope::Client).unwrap();
    let link = plan.remove.iter().find(|e| e.path == "package/linked.zip").unwrap();
    assert_eq!(link.kind, EntryKind::Symlink);
    assert_eq!(plan.remove.iter().find(|e| e.path == "steamrtarm64/linkdir").unwrap().kind, EntryKind::Symlink);
    store.steam_refetch(&steam, SteamRefetchScope::Client).unwrap();
    assert!(fs::symlink_metadata(steam.join("package/linked.zip")).is_err());
    assert!(fs::symlink_metadata(steam.join("steamrtarm64/linkdir")).is_err());
    assert_eq!(fs::read(outside.join("precious.zip")).unwrap(), b"precious");
    assert_eq!(fs::read(outside.join("dir/inner.so")).unwrap(), b"inner");
    kept_after(&steam);

    // A symlinked area is kept whole and not entered; a symlinked Steam root is refused.
    let steam2 = root.join("steam2");
    put(&steam2, STEAM_UPDATER, b"updater");
    put(&outside, "pkg/steam_client_publicbeta_linuxarm64.installed", b"x");
    if symlink(&outside.join("pkg"), &steam2.join("package"), true) {
        let plan = store.steam_refetch_plan(&steam2, SteamRefetchScope::Package).unwrap();
        assert!(plan.remove.is_empty());
        assert!(plan.keep.iter().any(|k| k.path == "package" && k.reason == KeepReason::Symlink));
        store.steam_refetch(&steam2, SteamRefetchScope::Package).unwrap();
        assert!(outside.join("pkg/steam_client_publicbeta_linuxarm64.installed").is_file());
    }
    if symlink(&steam, &root.join("steam-link"), true) {
        assert!(store.steam_refetch_plan(&root.join("steam-link"), SteamRefetchScope::Package).is_err());
    }
    let _ = fs::remove_dir_all(&root);
}
