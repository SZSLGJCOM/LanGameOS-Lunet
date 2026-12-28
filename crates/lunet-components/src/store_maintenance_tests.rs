use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;

use serde::Deserialize;

use crate::consistency::{prepare_bind_targets, remove_tree};
use crate::error::ComponentError;
use crate::extract::{self, Progress, STAMP_NAME, Unpacked};
use crate::manifest::Slot;
use crate::session::GuestProfile;
use crate::session_tests::{archive, full_store, install};
use crate::store::{self, STATE_SCHEMA, STATE_SCHEMA_V1, Store};
use crate::test_fixtures::store_with_fex_rootfs_and_wine;
use crate::tests::{manifest, scratch, sha};
use crate::tier::GpuTier;
use crate::wine_prefix::prefix_dir;

const T: GpuTier = GpuTier::AdrenoA7xx;

/// The layout-one reader rejects unknown fields and slots.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)]
struct OldState {
    schema: u32,
    installed: BTreeMap<String, OldInstalled>,
    selected: BTreeMap<OldSlot, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)]
struct OldInstalled {
    sha256: String,
    size: u64,
    slot: OldSlot,
    version: String,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
enum OldSlot {
    Rootfs,
    RootfsSteam,
    VulkanDriver,
    Dxvk,
    Vkd3d,
    X86Emulator,
}

fn on_disk(root: &std::path::Path) -> String {
    fs::read_to_string(root.join("state.json")).unwrap()
}

#[test]
fn holds_switch_the_store_layout_until_released() {
    let (root, store, _) = full_store();
    let text = on_disk(&root);
    assert!(
        text.contains(&format!("\"schema\": {STATE_SCHEMA_V1}")),
        "{text}"
    );
    serde_json::from_str::<OldState>(&text).expect("layout 1 parses with the old binary's State");

    // A hold needs layout 2; the old binary then fails to parse instead of misreading it.
    store.hold("dxvk").unwrap();
    let text = on_disk(&root);
    assert!(
        text.contains(&format!("\"schema\": {STATE_SCHEMA}")) && text.contains("held"),
        "{text}"
    );
    assert!(serde_json::from_str::<OldState>(&text).is_err());
    // Releasing it goes back to layout 1.
    store.unhold("dxvk").unwrap();
    serde_json::from_str::<OldState>(&on_disk(&root)).unwrap();
    assert_eq!(store.state().unwrap().schema, STATE_SCHEMA_V1);
}

#[test]
fn wine_and_fex_use_layout_two_and_layout_one_still_loads() {
    let (root, store, _) = store_with_fex_rootfs_and_wine();
    let text = on_disk(&root);
    assert!(
        text.contains(&format!("\"schema\": {STATE_SCHEMA}")),
        "{text}"
    );
    assert!(serde_json::from_str::<OldState>(&text).is_err());
    assert!(
        store
            .state()
            .unwrap()
            .installed
            .values()
            .any(|i| i.slot == Slot::Wine)
    );

    // Layout one omits the set of held builds.
    let other = scratch();
    let old = r#"{"schema":1,"installed":{},"selected":{"dxvk":"x"}}"#;
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("state.json"), old).unwrap();
    let reopened = Store::open(other.clone()).unwrap();
    let state = reopened.state().unwrap();
    assert!(state.held.is_empty() && state.selected[&Slot::Dxvk] == "x");
    assert_eq!(
        store::decode_state(&store::encode_state(&state).unwrap()).unwrap(),
        state
    );
}

#[test]
fn unknown_future_layouts_are_refused_without_touching_the_file() {
    let root = scratch();
    fs::create_dir_all(&root).unwrap();
    for (schema, extra) in [(3u32, r#","futureField":true"#), (0, "")] {
        let text = format!(r#"{{"schema":{schema},"installed":{{}},"selected":{{}}{extra}}}"#);
        fs::write(root.join("state.json"), &text).unwrap();
        let store = Store::open(root.clone()).unwrap();
        assert!(matches!(store.state(), Err(ComponentError::UnsupportedSchema(s)) if s == schema));
        assert!(store.hold("dxvk").is_err());
        assert_eq!(on_disk(&root), text);
    }
}

#[test]
fn held_component_refuses_another_build_until_released() {
    let (root, store, cat) = full_store();
    let old = cat.get("dxvk").unwrap().clone();
    assert!(matches!(
        store.hold("missing"),
        Err(ComponentError::NotInstalled(_))
    ));
    store.hold("dxvk").unwrap();
    assert_eq!(store.state().unwrap().held.get("dxvk"), Some(&old.sha256));

    let mut newer = manifest("dxvk", Slot::Dxvk, b"dxvk v2", vec![], 0);
    newer.version = "2.0".into();
    crate::download::download(
        &root,
        &newer,
        &mut crate::tests::FakeServer::new(b"dxvk v2"),
    )
    .unwrap();
    assert!(matches!(store.install(&newer), Err(ComponentError::Held(id)) if id == "dxvk"));
    assert_eq!(store.state().unwrap().installed["dxvk"].sha256, old.sha256);
    // Re-installing the held build itself is fine.
    store.unhold("dxvk").unwrap();
    store.unhold("dxvk").unwrap();
    store.install(&newer).unwrap();
    assert_eq!(
        store.state().unwrap().installed["dxvk"].sha256,
        sha(b"dxvk v2")
    );
    // States without holds keep the old on-disk shape.
    assert!(
        !fs::read_to_string(root.join("state.json"))
            .unwrap()
            .contains("held")
    );
}

#[test]
fn reconcile_marks_component_with_missing_payload_as_not_installed() {
    let (root, store, _) = full_store();
    fs::remove_file(store.payload_path("dxvk").unwrap()).unwrap();
    let report = store.reconcile().unwrap();
    assert_eq!(report.uninstalled, vec!["dxvk".to_owned()]);
    let state = store.state().unwrap();
    assert!(!state.installed.contains_key("dxvk"));
    assert!(!state.selected.values().any(|id| id == "dxvk"));
    // A consistent store is left untouched.
    let before = fs::read(root.join("state.json")).unwrap();
    assert!(store.reconcile().unwrap().is_empty());
    assert_eq!(fs::read(root.join("state.json")).unwrap(), before);
}

#[test]
fn reconcile_treats_payload_of_wrong_size_as_missing() {
    let (_, store, _) = full_store();
    fs::write(
        store.payload_path("vkd3d").unwrap(),
        b"truncated-or-swapped-longer",
    )
    .unwrap();
    assert_eq!(
        store.reconcile().unwrap().uninstalled,
        vec!["vkd3d".to_owned()]
    );
}

/// A restored backup can still reference a payload collected during an upgrade.
#[test]
fn state_restored_from_backup_after_upgrade_is_repaired_on_pin_and_install() {
    let (root, store, cat) = full_store();
    let backup = fs::read(root.join("state.json")).unwrap();
    let upgraded = manifest("turnip-a", Slot::VulkanDriver, b"turnip a2", vec![], 0);
    install(&root, &store, &upgraded, b"turnip a2");
    assert!(
        !root
            .join(Store::payload_rel("turnip-a", &sha(b"turnip a")))
            .exists()
    );
    fs::write(root.join("state.json"), &backup).unwrap();

    let snapshot = store
        .pin_session(&cat, T, GuestProfile::Vkcube, "s1")
        .unwrap();
    assert_eq!(snapshot.get(Slot::VulkanDriver).unwrap().id, "turnip-b");
    assert!(!store.state().unwrap().installed.contains_key("turnip-a"));
    store.release_session("s1").unwrap();

    // Installing again is not skipped as "already installed".
    install(&root, &store, &upgraded, b"turnip a2");
    assert_eq!(
        store.state().unwrap().installed["turnip-a"].sha256,
        sha(b"turnip a2")
    );
    assert!(store.payload_path("turnip-a").unwrap().is_file());
}

#[test]
fn reconcile_deletes_tree_stamped_with_another_digest_and_unpack_replaces_it() {
    let (root, store, _) = full_store();
    let digest = sha(b"payload");
    let stale = root.join("trees/dxvk").join(&digest);
    fs::create_dir_all(stale.join("x64")).unwrap();
    fs::write(stale.join(STAMP_NAME), sha(b"other")).unwrap();
    let unstamped = root.join("trees/rootfs").join(sha(b"rootfs v1"));
    fs::create_dir_all(unstamped.join("usr")).unwrap();
    let report = store.reconcile().unwrap();
    assert_eq!(report.stale_trees, vec![stale.clone()]);
    assert!(!stale.exists());
    // Rootfs trees come from their own importer and carry no stamp: kept.
    assert!(unstamped.is_dir());

    // A partial or foreign tree at the destination is unpacked again, not refused.
    let good = archive(&[("icd.json", b"{}")], &[]);
    let payload = root.join("p.bin");
    fs::write(&payload, &good).unwrap();
    let dest = root.join("trees/drv").join(sha(&good));
    fs::create_dir_all(dest.join("junk")).unwrap();
    assert_eq!(
        extract::unpack(&payload, &sha(&good), &dest, &|| false).unwrap(),
        Unpacked::Fresh
    );
    assert!(!dest.join("junk").exists());
    assert_eq!(fs::read(dest.join("icd.json")).unwrap(), b"{}");
    // A wrong payload never deletes the existing tree.
    fs::write(dest.join("junk2"), b"").unwrap();
    fs::remove_file(dest.join(STAMP_NAME)).unwrap();
    assert!(extract::unpack(&payload, &sha(b"x"), &dest, &|| false).is_err());
    assert!(dest.join("junk2").exists());
}

#[test]
fn unpack_reports_progress_and_cancel_leaves_nothing() {
    let root = scratch();
    let files: Vec<(String, Vec<u8>)> = (0..5)
        .map(|i| (format!("f{i}"), vec![i as u8; 8]))
        .collect();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let payload = archive(&refs, &[]);
    let path = root.join("p.bin");
    fs::write(&path, &payload).unwrap();
    let digest = sha(&payload);

    let seen = RefCell::new(Vec::new());
    let dest = root.join("trees/x/ok");
    extract::unpack_with_progress(&path, &digest, &dest, &|| false, &|p| {
        seen.borrow_mut().push(p)
    })
    .unwrap();
    let seen = seen.into_inner();
    assert_eq!(seen.first(), Some(&Progress { done: 0, total: 5 }));
    assert_eq!(seen.last(), Some(&Progress { done: 5, total: 5 }));
    assert!(seen.windows(2).all(|w| w[0].done < w[1].done));

    // Cancel in the middle of writing: an error, no tree, no staging.
    let polls = Cell::new(0);
    let dest = root.join("trees/x/cancelled");
    let result = extract::unpack_with_progress(
        &path,
        &digest,
        &dest,
        &|| {
            polls.set(polls.get() + 1);
            polls.get() > 7
        },
        &|_| {},
    );
    assert!(matches!(result, Err(ComponentError::Cancelled)));
    assert!(!dest.exists() && !root.join("trees/x/.cancelled.staging").exists());
}

#[test]
fn prefix_reset_removes_only_the_chosen_prefix_and_waits_for_sessions() {
    let (root, store, cat) = full_store();
    let shared = prefix_dir(&root, GuestProfile::Steam);
    let own = root.join("prefixes/steam.games/g1");
    for dir in [&shared, &own] {
        fs::create_dir_all(dir.join("drive_c/windows")).unwrap();
        fs::write(dir.join("system.reg"), b"x").unwrap();
    }
    let session = store
        .pin_session(&cat, T, GuestProfile::Vkcube, "s1")
        .unwrap();
    assert!(matches!(
        store.reset_prefix(GuestProfile::Steam, None),
        Err(ComponentError::SessionActive)
    ));
    store.release_session(&session.session).unwrap();

    assert!(
        store
            .reset_prefix(GuestProfile::Steam, Some("g1"))
            .unwrap()
            .reset
    );
    assert!(!own.exists() && shared.join("system.reg").exists());
    assert!(store.reset_prefix(GuestProfile::Steam, None).unwrap().reset);
    assert!(!shared.exists());
    assert!(!store.reset_prefix(GuestProfile::Steam, None).unwrap().reset);
    assert!(
        store
            .reset_prefix(GuestProfile::Steam, Some("../x"))
            .is_err()
    );
    assert!(!root.join("prefixes/.trash").exists());

    // A reset interrupted after the rename is finished by recover.
    fs::create_dir_all(root.join("prefixes/.trash/steam-1/drive_c")).unwrap();
    store.recover().unwrap();
    assert!(!root.join("prefixes/.trash").exists());
}

#[test]
fn usage_and_gc_free_unreferenced_trees_but_respect_sessions() {
    let (root, store, cat) = full_store();
    let stale = root.join("trees/dxvk/0000");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("big"), vec![0u8; 4096]).unwrap();
    fs::create_dir_all(root.join("prefixes/vkcube")).unwrap();
    fs::write(root.join("prefixes/vkcube/user.reg"), b"abc").unwrap();
    let usage = store.usage();
    assert!(usage.trees >= 4096 && usage.prefixes == 3 && usage.payloads > 0);
    assert_eq!(
        usage.total,
        usage.payloads + usage.trees + usage.downloads + usage.prefixes
    );

    let session = store
        .pin_session(&cat, T, GuestProfile::Vkcube, "s1")
        .unwrap();
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("big"), vec![0u8; 4096]).unwrap();
    assert!(matches!(
        store.collect(),
        Err(ComponentError::SessionActive)
    ));
    store.release_session(&session.session).unwrap();
    let report = store.collect().unwrap();
    assert!(report.freed >= 4096);
    assert!(!stale.exists());
    // Installed payloads and prefixes are kept.
    assert!(store.payload_path("dxvk").unwrap().is_file());
    assert!(root.join("prefixes/vkcube/user.reg").is_file());
}

#[test]
fn cache_usage_and_cleanup_respect_session_leases() {
    let (root, store, cat) = full_store();
    let inj =
        crate::session::prepare_guest_caches(&root, GuestProfile::Steam, Some("570")).unwrap();
    assert_eq!(inj.binds.len(), 1);
    assert_eq!(inj.binds[0].1, crate::session::GUEST_CACHE_ROOT);
    let env = |k: &str| {
        inj.env
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(env("MESA_SHADER_CACHE_DIR"), Some("/opt/lunet/cache/mesa"));
    assert_eq!(
        env("DXVK_STATE_CACHE_PATH"),
        Some("/opt/lunet/cache/dxvk/game-570")
    );
    assert_eq!(
        env("VKD3D_SHADER_CACHE_PATH"),
        Some("/opt/lunet/cache/vkd3d/game-570")
    );
    assert_eq!(
        env("LUNET_FEX_CACHE_DIR"),
        Some("/opt/lunet/cache/fex/game-570")
    );

    fs::write(root.join("caches/mesa/shader.bin"), vec![1u8; 2048]).unwrap();
    let usage = store.usage();
    assert_eq!(usage.caches, 2048);
    assert_eq!(
        usage.total,
        usage.payloads + usage.trees + usage.downloads + usage.prefixes + usage.caches
    );

    // Refused while a session holds a lease.
    let snap = store
        .pin_session(&cat, T, GuestProfile::Vkcube, "s1")
        .unwrap();
    assert!(matches!(
        store.clear_caches(),
        Err(ComponentError::SessionActive)
    ));
    store.release_session(&snap.session).unwrap();

    let report = store.clear_caches().unwrap();
    assert_eq!(report.freed, 2048);
    assert_eq!(store.usage().caches, 0);
}

#[test]
fn remove_tree_handles_missing_files_and_nested_dirs() {
    let root = scratch();
    remove_tree(&root.join("absent")).unwrap();
    fs::create_dir_all(root.join("t/a/b")).unwrap();
    fs::write(root.join("t/a/b/f"), b"1").unwrap();
    remove_tree(&root.join("t")).unwrap();
    assert!(!root.join("t").exists());
    fs::write(root.join("file"), b"1").unwrap();
    remove_tree(&root.join("file")).unwrap();
    assert!(!root.join("file").exists());
}

/// PRoot can leave bind targets without owner read or execute permission.
#[cfg(unix)]
#[test]
fn gc_removes_old_rootfs_tree_with_proot_style_unwritable_dirs() {
    use std::os::unix::fs::PermissionsExt;
    let (root, store, _) = full_store();
    let old = root.join("trees/rootfs/0000");
    for (dir, mode) in [
        ("run/host", 0o200),
        ("run/udev", 0o000),
        ("opt/lunet/bin", 0o200),
    ] {
        let path = old.join(dir);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("inner"), b"x").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }
    fs::set_permissions(old.join("opt/lunet"), fs::Permissions::from_mode(0o500)).unwrap();
    store.collect().unwrap();
    assert!(!old.exists());
    assert!(store.payload_path("rootfs").unwrap().is_file());
}

#[test]
fn bind_targets_are_created_inside_rootfs_and_unsafe_paths_skipped() {
    let rootfs = scratch().join("rootfs");
    fs::create_dir_all(rootfs.join("run")).unwrap();
    fs::write(rootfs.join("run/file"), b"").unwrap();
    prepare_bind_targets(
        &rootfs,
        [
            "/run/host",
            "/opt/lunet/vulkan",
            "relative/x",
            "/run/file/sub",
            "/a/../escape",
        ],
    )
    .unwrap();
    assert!(rootfs.join("run/host").is_dir());
    assert!(rootfs.join("opt/lunet/vulkan").is_dir());
    assert!(!rootfs.join("relative").exists());
    assert!(rootfs.join("run/file").is_file());
    assert!(!rootfs.parent().unwrap().join("escape").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &str| fs::metadata(rootfs.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode("run/host"), 0o755);
        assert_eq!(mode("opt/lunet/vulkan"), 0o755);
        fs::set_permissions(rootfs.join("run/host"), fs::Permissions::from_mode(0o200)).unwrap();
        prepare_bind_targets(&rootfs, ["/run/host"]).unwrap();
        assert_eq!(mode("run/host") & 0o700, 0o700);
    }
}
