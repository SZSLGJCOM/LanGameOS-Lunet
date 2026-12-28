//! Session pinning, guest injection and component unpack.

use std::fs;
use std::path::Path;

use crate::download;
use crate::error::ComponentError;
use crate::extract::{self, Unpacked};
use crate::manifest::{Catalog, ComponentManifest, Slot};
use crate::session::{DXVK_DLLS, GuestProfile, VKD3D_DLLS, guest_injection, verify_entry};
use crate::store::Store;
use crate::tests::{FakeServer, catalog, manifest, scratch, sha};
use crate::tier::GpuTier;

pub(crate) fn install(root: &Path, store: &Store, c: &ComponentManifest, payload: &[u8]) {
    download::download(root, c, &mut FakeServer::new(payload)).unwrap();
    store.install(c).unwrap();
}

/// zstd tar holding `files` (path, bytes) and `links` (path, target).
pub(crate) fn archive(files: &[(&str, &[u8])], links: &[(&str, &str)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        builder.append_data(&mut header, path, *bytes).unwrap();
    }
    for (path, target) in links {
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_entry_type(tar::EntryType::Symlink);
        builder.append_link(&mut header, path, target).unwrap();
    }
    zstd::encode_all(&builder.into_inner().unwrap()[..], 3).unwrap()
}

/// Store with rootfs, two Turnip builds (turnip-a selected), DXVK, VKD3D and FEX installed.
pub(crate) fn full_store() -> (std::path::PathBuf, Store, Catalog) {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let parts: [(&str, Slot, &[u8]); 6] = [
        ("rootfs", Slot::Rootfs, b"rootfs v1"),
        ("turnip-a", Slot::VulkanDriver, b"turnip a"),
        ("turnip-b", Slot::VulkanDriver, b"turnip b"),
        ("dxvk", Slot::Dxvk, b"dxvk"),
        ("vkd3d", Slot::Vkd3d, b"vkd3d"),
        ("fex", Slot::X86Emulator, b"fex"),
    ];
    let mut components = Vec::new();
    for (id, slot, payload) in parts {
        let c = manifest(id, slot, payload, vec![], 0);
        install(&root, &store, &c, payload);
        components.push(c);
    }
    (root, store, catalog(components))
}

#[test]
fn mali_requires_vulkan_driver_like_adreno_and_tier_filters_drivers() {
    use crate::session::SetupProfile;
    use crate::store::{GuestReadiness, resolve, setup_readiness};
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let rootfs = manifest("rootfs", Slot::Rootfs, b"r", vec![], 0);
    let turnip = manifest("turnip", Slot::VulkanDriver, b"t", vec![GpuTier::AdrenoA7xx], 0);
    let panvk = manifest("panvk", Slot::VulkanDriver, b"p", vec![GpuTier::Mali], 0);
    let cat = catalog(vec![rootfs.clone(), turnip.clone(), panvk.clone()]);
    install(&root, &store, &turnip, b"t");
    assert_eq!(
        GuestProfile::Vkcube.required_slots(),
        vec![Slot::Rootfs, Slot::VulkanDriver]
    );
    assert_eq!(
        GuestProfile::Steam.required_slots(),
        vec![Slot::RootfsSteam, Slot::VulkanDriver]
    );
    let state = store.state().unwrap();
    let adreno = resolve(&cat, &state, GpuTier::AdrenoA7xx);
    assert_eq!(setup_readiness(GpuTier::AdrenoA7xx, &adreno, SetupProfile::Vkcube), GuestReadiness::NeedsComponents);
    let slots = resolve(&cat, &state, GpuTier::Mali);
    // turnip filtered by tier; panvk not installed yet
    assert!(slots.iter().find(|s| s.slot == Slot::VulkanDriver).unwrap().active.is_none());
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::Vkcube), GuestReadiness::NeedsComponents);
    install(&root, &store, &rootfs, b"r");
    let slots = resolve(&cat, &store.state().unwrap(), GpuTier::Mali);
    // rootfs alone is no longer enough for Mali
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::Vkcube), GuestReadiness::NeedsComponents);
    install(&root, &store, &panvk, b"p");
    let slots = resolve(&cat, &store.state().unwrap(), GpuTier::Mali);
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::Vkcube), GuestReadiness::Ready);
    let adreno = resolve(&cat, &store.state().unwrap(), GpuTier::AdrenoA7xx);
    assert_eq!(setup_readiness(GpuTier::AdrenoA7xx, &adreno, SetupProfile::Vkcube), GuestReadiness::Ready);
    let snap = store.pin_session(&cat, GpuTier::Mali, GuestProfile::Vkcube, "m1").unwrap();
    assert_eq!(
        snap.components.iter().map(|c| c.slot).collect::<Vec<_>>(),
        vec![Slot::Rootfs, Slot::VulkanDriver]
    );
    assert_eq!(snap.get(Slot::VulkanDriver).unwrap().id, "panvk");
}

#[test]
fn d3d11_setup_profile_needs_wine_dxvk_and_fex_on_the_vkcube_rootfs() {
    use crate::session::SetupProfile;
    use crate::store::{GuestReadiness, resolve, setup_readiness};

    assert_eq!(SetupProfile::D3d11.guest_profile(), GuestProfile::Vkcube);
    assert_eq!(SetupProfile::D3d11.name(), "d3d11");
    assert_eq!(
        SetupProfile::D3d11.required_slots(Some("x86_64-linux")),
        vec![Slot::Rootfs, Slot::VulkanDriver, Slot::Wine, Slot::Dxvk, Slot::X86Emulator]
    );
    assert_eq!(
        SetupProfile::Vkcube.required_slots(None),
        vec![Slot::Rootfs, Slot::VulkanDriver]
    );
    assert_eq!(
        SetupProfile::D3d11.optional_slots(),
        vec![Slot::Vkd3d, Slot::FexRootfs, Slot::FexRootfsDir, Slot::FexDll]
    );
    assert_eq!(
        SetupProfile::Vkcube.optional_slots(),
        vec![
            Slot::Wine,
            Slot::Dxvk,
            Slot::Vkd3d,
            Slot::X86Emulator,
            Slot::FexRootfs,
            Slot::FexRootfsDir,
            Slot::FexDll,
        ]
    );

    let root = scratch();
    let store = Store::open(&root).unwrap();
    let rootfs = manifest("rootfs", Slot::Rootfs, b"r", vec![], 0);
    let panvk = manifest("panvk", Slot::VulkanDriver, b"p", vec![GpuTier::Mali], 0);
    let wine = manifest("wine", Slot::Wine, b"w", vec![], 0);
    let dxvk = manifest("dxvk", Slot::Dxvk, b"d", vec![], 0);
    let fex = manifest("fex", Slot::X86Emulator, b"f", vec![], 0);
    let cat = catalog(vec![rootfs.clone(), panvk.clone(), wine.clone(), dxvk.clone(), fex.clone()]);

    install(&root, &store, &rootfs, b"r");
    install(&root, &store, &panvk, b"p");
    let slots = resolve(&cat, &store.state().unwrap(), GpuTier::Mali);
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::Vkcube), GuestReadiness::Ready);
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::D3d11), GuestReadiness::NeedsComponents);

    install(&root, &store, &wine, b"w");
    install(&root, &store, &dxvk, b"d");
    let slots = resolve(&cat, &store.state().unwrap(), GpuTier::Mali);
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::D3d11), GuestReadiness::NeedsComponents);
    let mut native = cat.clone();
    native.components.iter_mut().find(|c| c.slot == Slot::Wine).unwrap().abi = "arm64ec-linux".into();
    let slots = resolve(&native, &store.state().unwrap(), GpuTier::Mali);
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::D3d11), GuestReadiness::Ready);
    install(&root, &store, &fex, b"f");
    let slots = resolve(&cat, &store.state().unwrap(), GpuTier::Mali);
    assert_eq!(setup_readiness(GpuTier::Mali, &slots, SetupProfile::D3d11), GuestReadiness::Ready);
    let a6_slots = resolve(&cat, &store.state().unwrap(), GpuTier::AdrenoA6xx);
    assert_eq!(setup_readiness(GpuTier::AdrenoA6xx, &a6_slots, SetupProfile::D3d11), GuestReadiness::NeedsComponents);
    assert_eq!(setup_readiness(GpuTier::Other, &slots, SetupProfile::D3d11), GuestReadiness::Unsupported);
}

#[test]
fn missing_components_are_reported_honestly() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let rootfs = manifest("rootfs", Slot::Rootfs, b"r", vec![], 0);
    let turnip = manifest("turnip", Slot::VulkanDriver, b"t", vec![GpuTier::AdrenoA7xx], 0);
    let cat = catalog(vec![rootfs.clone(), turnip]);

    match store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "s1") {
        Err(ComponentError::MissingComponents(slots)) => assert_eq!(slots, vec![Slot::Rootfs, Slot::VulkanDriver]),
        other => panic!("expected MissingComponents, got {other:?}"),
    }
    install(&root, &store, &rootfs, b"r");
    let err = store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "s1").unwrap_err();
    assert!(matches!(&err, ComponentError::MissingComponents(s) if s == &vec![Slot::VulkanDriver]));
    assert!(err.to_string().contains("vulkanDriver"));
    // Mali: Turnip is filtered by tier and system Vulkan is no longer used, so rootfs alone
    // honestly reports MissingComponents(vulkanDriver) instead of spawning without an ICD.
    let mali_err = store.pin_session(&cat, GpuTier::Mali, GuestProfile::Vkcube, "m0").unwrap_err();
    assert!(matches!(&mali_err, ComponentError::MissingComponents(s) if s == &vec![Slot::VulkanDriver]));
    assert!(mali_err.to_string().contains("vulkanDriver"));
    assert!(matches!(store.pin_session(&cat, GpuTier::AdrenoA6xx, GuestProfile::Vkcube, "s1"), Err(ComponentError::MissingComponents(_))));
    assert!(matches!(store.pin_session(&cat, GpuTier::Other, GuestProfile::Vkcube, "s1"), Err(ComponentError::GuestUnsupported)));
    assert!(store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "../x").is_err());
    assert!(!root.join("sessions").join("s1.json").exists());
    assert!(!root.join("sessions").join("m0.json").exists());
}

#[test]
fn launch_injection_binds_trees_and_sets_icd_and_dxvk_env() {
    let (_root, store, cat) = full_store();
    let snapshot = store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "s1").unwrap();
    assert_eq!(snapshot.rootfs().unwrap().id, "rootfs");
    let inj = guest_injection(&snapshot).unwrap();
    let env = |k: &str| inj.env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    assert_eq!(env("VK_ICD_FILENAMES").unwrap(), "/opt/lunet/vulkan/icd.json");
    assert_eq!(env("VK_DRIVER_FILES").unwrap(), "/opt/lunet/vulkan/icd.json");
    assert_eq!(env("WINEDLLOVERRIDES").unwrap(), format!("{DXVK_DLLS};{VKD3D_DLLS}"));
    assert_eq!(env("LUNET_DXVK_DIR").unwrap(), "/opt/lunet/dxvk");
    assert_eq!(env("LUNET_VKD3D_DIR").unwrap(), "/opt/lunet/vkd3d");
    assert_eq!(env("LUNET_X86_EMULATOR").unwrap(), "/opt/lunet/x86/bin/FEXInterpreter");
    assert!(env("LUNET_COMPONENTS").unwrap().contains("vulkanDriver=turnip-a@1.0"));
    let guests: Vec<&str> = inj.binds.iter().map(|(_, g)| g.as_str()).collect();
    assert_eq!(guests, ["/opt/lunet/vulkan", "/opt/lunet/dxvk", "/opt/lunet/vkd3d", "/opt/lunet/x86"]);
    let turnip = snapshot.get(Slot::VulkanDriver).unwrap();
    assert_eq!(inj.binds[0].0, store.tree_path("turnip-a", &turnip.sha256).to_string_lossy());

    // Optional slots absent: no DXVK/VKD3D overrides, no emulator, still a valid launch.
    let minimal = catalog(cat.components.iter().filter(|c| matches!(c.slot, Slot::Rootfs | Slot::VulkanDriver)).cloned().collect());
    let inj = guest_injection(&store.pin_session(&minimal, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "s2").unwrap()).unwrap();
    assert!(inj.env.iter().all(|(k, _)| k != "WINEDLLOVERRIDES" && k != "LUNET_X86_EMULATOR"));
    assert_eq!(inj.binds.len(), 1);
}

#[test]
fn snapshot_is_pinned_against_switch_and_upgrade() {
    let (root, store, mut cat) = full_store();
    let snapshot = store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "s1").unwrap();
    let old_rootfs = snapshot.rootfs().unwrap().clone();

    // While the session runs: switch the driver and upgrade the rootfs.
    store.select(&cat, GpuTier::AdrenoA7xx, Slot::VulkanDriver, "turnip-b").unwrap();
    let mut v2 = manifest("rootfs", Slot::Rootfs, b"rootfs v2", vec![], 0);
    v2.version = "2.0".into();
    install(&root, &store, &v2, b"rootfs v2");
    cat.components[0] = v2.clone();

    // The running session's pin is unchanged and its payload survived garbage collection.
    let lease: crate::session::SessionSnapshot =
        serde_json::from_slice(&fs::read(root.join("sessions/s1.json")).unwrap()).unwrap();
    assert_eq!(lease, snapshot);
    assert_eq!(fs::read(&old_rootfs.payload).unwrap(), b"rootfs v1");
    assert_eq!(guest_injection(&snapshot).unwrap(), guest_injection(&lease).unwrap());

    // The next session picks up the new choices; the stale pin is released and pruned.
    store.release_session("s1").unwrap();
    let next = store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "s2").unwrap();
    assert_eq!(next.get(Slot::VulkanDriver).unwrap().id, "turnip-b");
    assert_eq!(next.rootfs().unwrap().sha256, sha(b"rootfs v2"));
    assert!(!old_rootfs.payload.exists());
    assert!(!root.join("sessions/s1.json").exists());
}

#[test]
fn rootfs_variants_follow_the_session_type() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let base = manifest("rootfs-base", Slot::Rootfs, b"base", vec![], 0);
    let steam = manifest("rootfs-steam", Slot::RootfsSteam, b"steam", vec![], 0);
    let turnip = manifest("turnip", Slot::VulkanDriver, b"t", vec![], 0);
    let cat = catalog(vec![base.clone(), steam.clone(), turnip.clone()]);
    install(&root, &store, &base, b"base");
    install(&root, &store, &turnip, b"t");

    // The base variant does not stand in for the Steam variant.
    match store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Steam, "s1") {
        Err(ComponentError::MissingComponents(slots)) => assert_eq!(slots, vec![Slot::RootfsSteam]),
        other => panic!("expected MissingComponents, got {other:?}"),
    }
    let vk = store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Vkcube, "s1").unwrap();
    assert_eq!(vk.rootfs().unwrap().id, "rootfs-base");
    assert!(vk.get(Slot::RootfsSteam).is_none());

    install(&root, &store, &steam, b"steam");
    let st = store.pin_session(&cat, GpuTier::AdrenoA7xx, GuestProfile::Steam, "s2").unwrap();
    assert_eq!(st.profile, GuestProfile::Steam);
    assert_eq!(st.rootfs().unwrap().id, "rootfs-steam");
    assert!(st.get(Slot::Rootfs).is_none(), "a Steam session pins only its own variant");
    assert_ne!(st.rootfs().unwrap().tree, vk.rootfs().unwrap().tree);
    // The other variant is still installed and survives the prune of the Steam pin.
    assert!(store.payload_path("rootfs-base").unwrap().is_file());
    let lease: crate::session::SessionSnapshot =
        serde_json::from_slice(&fs::read(root.join("sessions/s2.json")).unwrap()).unwrap();
    assert_eq!(lease, st);
}

#[test]
fn unpack_verifies_digest_and_layout_and_reuses_trees() {
    let root = scratch();
    // Creating symlinks needs privileges on Windows hosts; the device (Linux) always has them.
    let links: &[(&str, &str)] = if cfg!(unix) { &[("lib/alias.so", "libvulkan_freedreno.so")] } else { &[] };
    let good = archive(&[("icd.json", b"{}"), ("lib/libvulkan_freedreno.so", b"elf")], links);
    let payload = root.join("p.bin");
    fs::write(&payload, &good).unwrap();
    let digest = sha(&good);
    let dest = root.join("trees/turnip/").join(&digest);
    let never = || false;

    assert!(matches!(extract::unpack(&payload, &sha(b"other"), &dest, &never), Err(ComponentError::DigestMismatch)));
    assert!(!dest.exists());
    assert_eq!(extract::unpack(&payload, &digest, &dest, &never).unwrap(), Unpacked::Fresh);
    assert_eq!(fs::read(dest.join("lib/libvulkan_freedreno.so")).unwrap(), b"elf");
    assert_eq!(extract::unpack(&payload, &digest, &dest, &never).unwrap(), Unpacked::AlreadyPresent);
    let pinned = crate::session::Pinned {
        id: "turnip".into(),
        slot: Slot::VulkanDriver,
        version: "1".into(),
        sha256: digest.clone(),
        entry: Some("icd.json".into()),
        payload: payload.clone(),
        tree: dest.clone(),
    };
    verify_entry(&pinned).unwrap();
    assert!(verify_entry(&crate::session::Pinned { entry: Some("missing.json".into()), ..pinned }).is_err());

    for bad in [
        archive(&[], &[("escape", "../../etc/passwd")]),
        archive(&[], &[("abs", "/etc/passwd")]),
    ] {
        let path = root.join("bad.bin");
        fs::write(&path, &bad).unwrap();
        let target = root.join("trees/bad").join(sha(&bad));
        assert!(matches!(extract::unpack(&path, &sha(&bad), &target, &never), Err(ComponentError::Archive(_))));
        assert!(!target.exists());
    }
    // Cancel leaves no staging behind.
    let cancelled = root.join("trees/turnip/cancelled");
    assert!(extract::unpack(&payload, &digest, &cancelled, &|| true).is_err());
    assert_eq!(fs::read_dir(root.join("trees/turnip")).unwrap().count(), 1);
}

#[test]
fn fex_rootfs_dir_entry_accepts_directory() {
    let root = scratch();
    let tree = root.join("trees/fexdir/digest");
    fs::create_dir_all(tree.join("Ubuntu_24_04")).unwrap();
    let pinned = crate::session::Pinned {
        id: "lunet-fex-rootfs-ubuntu-24.04-dir".into(),
        slot: Slot::FexRootfsDir,
        version: "1".into(),
        sha256: "a".repeat(64),
        entry: Some("Ubuntu_24_04".into()),
        payload: root.join("p.bin"),
        tree: tree.clone(),
    };
    verify_entry(&pinned).unwrap();
    // missing dir still errs
    assert!(verify_entry(&crate::session::Pinned {
        entry: Some("MissingDir".into()),
        ..pinned.clone()
    })
    .is_err());
    // RootfsSteam entry="." → tree itself
    fs::create_dir_all(root.join("trees/steam/digest")).unwrap();
    let steam = crate::session::Pinned {
        id: "lunet-rootfs-steamos-aarch64".into(),
        slot: Slot::RootfsSteam,
        version: "1".into(),
        sha256: "b".repeat(64),
        entry: Some(".".into()),
        payload: root.join("p.bin"),
        tree: root.join("trees/steam/digest"),
    };
    verify_entry(&steam).unwrap();
    // binary slots still require a file
    let vk = crate::session::Pinned {
        id: "turnip".into(),
        slot: Slot::VulkanDriver,
        version: "1".into(),
        sha256: "c".repeat(64),
        entry: Some("Ubuntu_24_04".into()), // dir name must NOT pass as file
        payload: root.join("p.bin"),
        tree: tree.clone(),
    };
    assert!(verify_entry(&vk).is_err());
}

