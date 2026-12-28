//! DXVK / VKD3D-Proton DLL placement in the Wine prefix.

use std::fs;
use std::path::{Path, PathBuf};

use super::{
    DllSync, PlaceFault, WineBusSync, Wow64FexSync, prepare_winebus, prepare_wow64_fex, restore,
    sync_dlls, sync_dlls_with, wine_tree_is_arm64ec,
};
use crate::manifest::Slot;
use crate::session::{GuestProfile, Pinned, SessionSnapshot};
use crate::tests::scratch;

const S32: &str = "drive_c/windows/system32";
const W64: &str = "drive_c/windows/syswow64";

fn tree(root: &Path, name: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let dir = root.join("trees").join(name);
    for (rel, bytes) in files {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    dir
}

fn pinned(id: &str, slot: Slot, sha: &str, tree: PathBuf) -> Pinned {
    Pinned {
        id: id.into(),
        slot,
        version: "1".into(),
        sha256: sha.into(),
        entry: None,
        payload: tree.with_extension("bin"),
        tree,
    }
}

fn snapshot(components: Vec<Pinned>) -> SessionSnapshot {
    SessionSnapshot { session: "s".into(), profile: GuestProfile::Steam, game: None, components }
}

/// Prefix with Wine's own d3d11.dll in both directories.
fn prefix(root: &Path) -> PathBuf {
    let prefix = root.join("prefix");
    for dir in [S32, W64] {
        fs::create_dir_all(prefix.join(dir)).unwrap();
        fs::write(prefix.join(dir).join("d3d11.dll"), b"wine builtin").unwrap();
    }
    prefix
}

fn read(prefix: &Path, rel: &str) -> Option<Vec<u8>> {
    fs::read(prefix.join(rel)).ok()
}

fn dxvk_v1(root: &Path) -> Pinned {
    let t = tree(root, "dxvk-1", &[("x64/d3d11.dll", b"dxvk1 d3d11 64"), ("x64/dxgi.dll", b"dxvk1 dxgi 64"), ("x32/d3d11.dll", b"dxvk1 d3d11 32")]);
    pinned("dxvk", Slot::Dxvk, "aa", t)
}

fn elf(machine: u16) -> [u8; 20] {
    let mut header = [0; 20];
    header[..4].copy_from_slice(b"\x7fELF");
    header[4] = if machine == 3 { 1 } else { 2 };
    header[5] = 1;
    header[18..20].copy_from_slice(&machine.to_le_bytes());
    header
}

#[test]
fn only_the_exact_proton_arm64_entry_is_a_cold_start_hint() {
    let root = scratch();
    let mut wine = pinned("wine-arm64ec", Slot::Wine, "w1", root.join("unpacked"));
    for entry in ["bin/wine", "files/bin/wine", "other/files/bin-arm64/wine"] {
        wine.entry = Some(entry.into());
        assert!(!wine_tree_is_arm64ec(&wine), "{entry}");
    }
    wine.entry = Some("files/bin-arm64/wine".into());
    assert!(wine_tree_is_arm64ec(&wine));

    // Once unpacked, the selected ELF wins even over the cold hint or a sibling PE tree.
    wine.tree = tree(&root, "wine", &[
        ("files/bin-arm64/wine", &elf(62)),
        ("bin/wine", &elf(183)),
        ("bin/wine32", &elf(3)),
        ("bin/wrapper", b"#!/bin/sh\n"),
    ]);
    assert!(!wine_tree_is_arm64ec(&wine));
    wine.entry = Some("bin/wine".into());
    assert!(wine_tree_is_arm64ec(&wine));
    fs::create_dir_all(wine.tree.join("lib/wine/aarch64-windows")).unwrap();
    wine.entry = Some("bin/wine32".into());
    assert!(!wine_tree_is_arm64ec(&wine));
    wine.entry = Some("bin/wrapper".into());
    assert!(wine_tree_is_arm64ec(&wine));
}

#[test]
fn dual_arch_proton_switches_dlls_with_the_selected_elf_and_restores_originals() {
    let root = scratch();
    let prefix = prefix(&root);
    let mut wine = pinned("wine", Slot::Wine, "w1", tree(&root, "wine", &[
        ("files/bin-arm64/wine", &elf(183)),
        ("files/bin/wine", &elf(62)),
        ("files/lib/wine/aarch64-windows/ntdll.dll", b"nt"),
    ]));
    let dxvk = pinned("dxvk", Slot::Dxvk, "d1", tree(&root, "dxvk", &[
        ("x64/d3d11.dll", b"x64"),
        ("arm64ec/d3d11.dll", b"arm"),
        ("arm64ec/dxgi.dll", b"only arm"),
        ("x32/d3d11.dll", b"x32"),
    ]));
    let vkd3d = pinned("vkd3d", Slot::Vkd3d, "v1", tree(&root, "vkd3d", &[
        ("x64/d3d12.dll", b"x64"),
        ("arm64x/d3d12.dll", b"arm"),
        ("arm64x/d3d12core.dll", b"only arm"),
        ("x86/d3d12.dll", b"x32"),
    ]));
    let fex = pinned("fex", Slot::FexDll, "f1", tree(&root, "fex", &[
        ("arm64ec/libarm64ecfex.dll", b"fex"),
    ]));
    wine.entry = Some("files/bin-arm64/wine".into());
    let arm = snapshot(vec![wine.clone(), dxvk.clone(), vkd3d.clone(), fex.clone()]);
    wine.entry = Some("files/bin/wine".into());
    let x86 = snapshot(vec![wine, dxvk, vkd3d, fex]);
    let system32 = prefix.join(S32);
    fs::write(system32.join("dxgi.dll"), b"original dxgi").unwrap();
    assert_eq!(sync_dlls(&prefix, &arm).unwrap(), DllSync::Updated { placed: 7 });
    assert_eq!(fs::read(system32.join("libarm64ecfex.dll")).unwrap(), b"fex");
    assert_eq!(sync_dlls(&prefix, &x86).unwrap(), DllSync::Updated { placed: 4 });
    assert_eq!(prepare_wow64_fex(&prefix, &x86).unwrap(), Wow64FexSync::Skipped);
    assert_eq!(fs::read(system32.join("dxgi.dll")).unwrap(), b"original dxgi");
    assert!(!system32.join("d3d12core.dll").exists());
    assert!(!system32.join("libarm64ecfex.dll").exists());
    for dll in ["d3d11.dll", "d3d12.dll"] {
        assert_eq!(fs::read(system32.join(dll)).unwrap(), b"x64");
        assert_eq!(fs::read(prefix.join(W64).join(dll)).unwrap(), b"x32");
    }
    assert_eq!(sync_dlls(&prefix, &x86).unwrap(), DllSync::Unchanged);
    assert_eq!(sync_dlls(&prefix, &arm).unwrap(), DllSync::Updated { placed: 7 });
    for dll in ["d3d11.dll", "d3d12.dll"] {
        assert_eq!(fs::read(system32.join(dll)).unwrap(), b"arm");
    }
    restore(&prefix).unwrap();
    assert_eq!(fs::read(system32.join("d3d11.dll")).unwrap(), b"wine builtin");
    assert_eq!(fs::read(system32.join("dxgi.dll")).unwrap(), b"original dxgi");
}

#[test]
fn dlls_follow_the_snapshot_idempotently_and_restore_originals() {
    let root = scratch();
    let prefix = prefix(&root);
    let vkd3d = pinned("vkd3d", Slot::Vkd3d, "cc", tree(&root, "vkd3d", &[("x64/d3d12.dll", b"vkd3d 64"), ("x86/d3d12.dll", b"vkd3d 32")]));
    let v1 = snapshot(vec![dxvk_v1(&root), vkd3d.clone()]);

    assert_eq!(sync_dlls(&prefix, &v1).unwrap(), DllSync::Updated { placed: 5 });
    assert_eq!(read(&prefix, &format!("{S32}/d3d11.dll")).unwrap(), b"dxvk1 d3d11 64");
    assert_eq!(read(&prefix, &format!("{W64}/d3d11.dll")).unwrap(), b"dxvk1 d3d11 32");
    assert_eq!(read(&prefix, &format!("{S32}/d3d12.dll")).unwrap(), b"vkd3d 64");
    assert_eq!(read(&prefix, &format!("{W64}/d3d12.dll")).unwrap(), b"vkd3d 32");
    // Idempotent: the second start of the same snapshot writes nothing.
    assert_eq!(sync_dlls(&prefix, &v1).unwrap(), DllSync::Unchanged);
    // A file changed behind lunet's back is put right again.
    fs::write(prefix.join(S32).join("dxgi.dll"), b"tampered").unwrap();
    assert!(matches!(sync_dlls(&prefix, &v1).unwrap(), DllSync::Updated { .. }));
    assert_eq!(read(&prefix, &format!("{S32}/dxgi.dll")).unwrap(), b"dxvk1 dxgi 64");

    // A new pinned DXVK (other digest) replaces the DLLs; dxgi is gone from it, so it is removed.
    let t2 = tree(&root, "dxvk-2", &[("x64/d3d11.dll", b"dxvk2 d3d11 64")]);
    let v2 = snapshot(vec![pinned("dxvk", Slot::Dxvk, "bb", t2), vkd3d]);
    assert_eq!(sync_dlls(&prefix, &v2).unwrap(), DllSync::Updated { placed: 3 });
    assert_eq!(read(&prefix, &format!("{S32}/d3d11.dll")).unwrap(), b"dxvk2 d3d11 64");
    assert_eq!(read(&prefix, &format!("{W64}/d3d11.dll")).unwrap(), b"wine builtin");
    assert!(read(&prefix, &format!("{S32}/dxgi.dll")).is_none());

    // A snapshot without DXVK/VKD3D gives the prefix its own files back.
    assert_eq!(sync_dlls(&prefix, &snapshot(vec![])).unwrap(), DllSync::Updated { placed: 0 });
    for dir in [S32, W64] {
        assert_eq!(read(&prefix, &format!("{dir}/d3d11.dll")).unwrap(), b"wine builtin");
        assert!(read(&prefix, &format!("{dir}/d3d12.dll")).is_none());
    }
    assert_eq!(sync_dlls(&prefix, &snapshot(vec![])).unwrap(), DllSync::Unchanged);
}

#[test]
fn failed_or_crashed_placement_rolls_back() {
    let root = scratch();
    let v1 = snapshot(vec![dxvk_v1(&root)]);
    for n in 0..3 {
        for crash in [false, true] {
            let prefix = prefix(&root.join(format!("{n}-{crash}")));
            let fault = |i: usize| match (i == n, crash) {
                (false, _) => PlaceFault::None,
                (true, false) => PlaceFault::Fail,
                (true, true) => PlaceFault::Crash,
            };
            assert!(sync_dlls_with(&prefix, &v1, &fault).is_err());
            if crash {
                // A later start (or an explicit restore) undoes the interrupted attempt first.
                restore(&prefix).unwrap();
            }
            for dir in [S32, W64] {
                assert_eq!(read(&prefix, &format!("{dir}/d3d11.dll")).unwrap(), b"wine builtin", "fault at {n}, crash {crash}");
            }
            assert!(read(&prefix, &format!("{S32}/dxgi.dll")).is_none());
            assert!(!prefix.join(".lunet-dlls.pending").exists());
            // And the next sync completes from the clean state.
            assert_eq!(sync_dlls(&prefix, &v1).unwrap(), DllSync::Updated { placed: 3 });
            assert_eq!(read(&prefix, &format!("{S32}/d3d11.dll")).unwrap(), b"dxvk1 d3d11 64");
        }
    }
    // A crash on a prefix that already held an older placement also returns to the originals.
    let prefix = prefix(&root.join("upgrade"));
    sync_dlls(&prefix, &v1).unwrap();
    let t2 = tree(&root, "dxvk-3", &[("x64/d3d11.dll", b"dxvk3"), ("x32/d3d11.dll", b"dxvk3 32")]);
    let v2 = snapshot(vec![pinned("dxvk", Slot::Dxvk, "dd", t2)]);
    assert!(sync_dlls_with(&prefix, &v2, &|i| if i == 1 { PlaceFault::Crash } else { PlaceFault::None }).is_err());
    assert_eq!(sync_dlls(&prefix, &v2).unwrap(), DllSync::Updated { placed: 2 });
    assert_eq!(read(&prefix, &format!("{W64}/d3d11.dll")).unwrap(), b"dxvk3 32");
    restore(&prefix).unwrap();
    assert_eq!(read(&prefix, &format!("{S32}/d3d11.dll")).unwrap(), b"wine builtin");
    assert_eq!(read(&prefix, &format!("{W64}/d3d11.dll")).unwrap(), b"wine builtin");
}

#[test]
fn component_without_dlls_is_an_honest_error() {
    let root = scratch();
    let prefix = prefix(&root);
    let empty = pinned("dxvk", Slot::Dxvk, "ee", tree(&root, "dxvk-empty", &[("README", b"x")]));
    let err = sync_dlls(&prefix, &snapshot(vec![empty])).unwrap_err();
    assert!(err.to_string().contains("x64/"), "{err}");
    assert_eq!(read(&prefix, &format!("{S32}/d3d11.dll")).unwrap(), b"wine builtin");
}

#[test]
fn arm64ec_fex_dll_and_arm64x_dxvk_sync_and_restore_cleanly() {
    let root = scratch();
    let prefix = prefix(&root);
    let fex_dll = pinned(
        "fex-arm64ec",
        Slot::FexDll,
        "f1",
        tree(
            &root,
            "fex-dll",
            &[
                ("arm64ec/libarm64ecfex.dll", b"fex-ec"),
                ("arm64ec/libwow64fex.dll", b"fex-wow64"),
            ],
        ),
    );
    let dxvk_hybrid = pinned(
        "dxvk-hybrid",
        Slot::Dxvk,
        "d1",
        tree(
            &root,
            "dxvk-hybrid",
            &[
                ("x64/d3d11.dll", b"x64-d3d11"),
                ("arm64ec/d3d11.dll", b"arm64ec-d3d11"),
                ("x32/d3d11.dll", b"x32-d3d11"),
            ],
        ),
    );
    let snap = snapshot(vec![fex_dll, dxvk_hybrid]);
    assert_eq!(sync_dlls(&prefix, &snap).unwrap(), DllSync::Updated { placed: 4 });
    // With Slot::FexDll pinned, arm64ec DLL wins over x64 in system32.
    assert_eq!(read(&prefix, &format!("{S32}/d3d11.dll")).unwrap(), b"arm64ec-d3d11");
    assert_eq!(read(&prefix, &format!("{S32}/libarm64ecfex.dll")).unwrap(), b"fex-ec");
    assert_eq!(read(&prefix, &format!("{S32}/libwow64fex.dll")).unwrap(), b"fex-wow64");
    assert_eq!(read(&prefix, &format!("{W64}/d3d11.dll")).unwrap(), b"x32-d3d11");

    // Restoring removes FEX DLLs and puts Wine's builtin d3d11 back.
    restore(&prefix).unwrap();
    assert!(read(&prefix, &format!("{S32}/libarm64ecfex.dll")).is_none());
    assert!(read(&prefix, &format!("{S32}/libwow64fex.dll")).is_none());
    assert_eq!(read(&prefix, &format!("{S32}/d3d11.dll")).unwrap(), b"wine builtin");
}

#[test]
fn prepare_winebus_repairs_incomplete_prefixes_and_configures_udevd_idempotently() {
    let root = scratch();
    let prefix = root.join("p");
    fs::create_dir_all(&prefix).unwrap();

    // 1. Fresh prefix with no system.reg yet is left alone.
    assert_eq!(prepare_winebus(&prefix).unwrap(), WineBusSync::Absent);

    // 2. Incomplete prefix (only MountMgr, missing PlugPlay/winebus) clears .update-timestamp
    //    without touching system.reg so Wine runs wineboot -u on next launch.
    let incomplete = "WINE REGISTRY Version 2\n\n[System\\\\ControlSet001\\\\Services\\\\MountMgr] 1\n\"Start\"=dword:00000002\n";
    fs::write(prefix.join("system.reg"), incomplete).unwrap();
    fs::write(prefix.join(".update-timestamp"), b"1794223595\n").unwrap();
    assert_eq!(prepare_winebus(&prefix).unwrap(), WineBusSync::MarkedForRepair);
    assert!(!prefix.join(".update-timestamp").exists());
    assert_eq!(fs::read_to_string(prefix.join("system.reg")).unwrap(), incomplete);

    // 3. Complete prefix gets DisableHidraw=1 and DisableUdevd=1 under Services\winebus.
    let complete = concat!(
        "WINE REGISTRY Version 2\n\n",
        "[System\\\\ControlSet001\\\\Services\\\\PlugPlay] 1\n",
        "\"Start\"=dword:00000002\n\n",
        "[System\\\\ControlSet001\\\\Services\\\\winebus] 2\n",
        "\"ImagePath\"=str(2):\"C:\\\\windows\\\\system32\\\\drivers\\\\winebus.sys\"\n",
        "\"DisableUdevd\"=dword:00000000\n\n",
        "[System\\\\ControlSet001\\\\Services\\\\winehid] 3\n",
        "\"Start\"=dword:00000003\n",
    );
    fs::write(prefix.join("system.reg"), complete).unwrap();
    assert_eq!(prepare_winebus(&prefix).unwrap(), WineBusSync::Configured);
    let updated = fs::read_to_string(prefix.join("system.reg")).unwrap();
    assert!(updated.contains("\"DisableHidraw\"=dword:00000001\n"), "{updated}");
    assert!(updated.contains("\"DisableUdevd\"=dword:00000001\n"), "{updated}");
    assert!(!updated.contains("\"DisableUdevd\"=dword:00000000"), "{updated}");
    assert!(updated.contains("[System\\\\ControlSet001\\\\Services\\\\winehid] 3"), "{updated}");

    // 4. Second run is a pure no-op (idempotent).
    assert_eq!(prepare_winebus(&prefix).unwrap(), WineBusSync::Unchanged);
}

#[test]
fn wine_arch_governs_arm64ec_selection_and_wow64_registry_is_idempotent() {
    let root = scratch();
    let p_x64 = prefix(&root.join("x64"));
    let p_ec = prefix(&root.join("ec"));

    let dxvk_hybrid = pinned(
        "dxvk-hybrid",
        Slot::Dxvk,
        "d1",
        tree(
            &root,
            "dxvk-h",
            &[
                ("x64/d3d11.dll", b"x64-d3d11"),
                ("arm64ec/d3d11.dll", b"arm64ec-d3d11"),
                ("x32/d3d11.dll", b"x32-d3d11"),
            ],
        ),
    );
    let fex_dll = pinned(
        "fex-dll",
        Slot::FexDll,
        "f1",
        tree(
            &root,
            "fex-dll-ec",
            &[
                ("aarch64-windows/libarm64ecfex.dll", b"ec-fex"),
                ("aarch64-windows/libwow64fex.dll", b"wow-fex"),
            ],
        ),
    );

    // x86_64 Wine + FexDll installed: must keep x64 DXVK and NEVER copy ARM64EC FEX DLLs.
    let wine_x64 = pinned(
        "wine-x64",
        Slot::Wine,
        "w1",
        tree(&root, "wine-x64", &[("lib/wine/x86_64-windows/ntdll.dll", b"nt")]),
    );
    let snap_x64 = snapshot(vec![wine_x64, dxvk_hybrid.clone(), fex_dll.clone()]);
    assert_eq!(sync_dlls(&p_x64, &snap_x64).unwrap(), DllSync::Updated { placed: 2 });
    assert_eq!(read(&p_x64, &format!("{S32}/d3d11.dll")).unwrap(), b"x64-d3d11");
    assert!(read(&p_x64, &format!("{S32}/libarm64ecfex.dll")).is_none());
    assert_eq!(prepare_wow64_fex(&p_x64, &snap_x64).unwrap(), Wow64FexSync::Skipped);

    // ARM64EC Wine with bundled libarm64ecfex.dll (no separate Slot::FexDll): prefers arm64ec DXVK
    // and patches system.reg with Wine 11's [Software\\Microsoft\\Wow64\\amd64] key.
    let wine_ec = pinned(
        "wine-ec",
        Slot::Wine,
        "w2",
        tree(
            &root,
            "wine-ec",
            &[
                ("lib/wine/aarch64-windows/libarm64ecfex.dll", b"bundled-ec"),
                ("lib/wine/aarch64-windows/libwow64fex.dll", b"bundled-wow"),
            ],
        ),
    );
    let snap_ec = snapshot(vec![wine_ec, dxvk_hybrid]);
    assert_eq!(sync_dlls(&p_ec, &snap_ec).unwrap(), DllSync::Updated { placed: 2 });
    assert_eq!(read(&p_ec, &format!("{S32}/d3d11.dll")).unwrap(), b"arm64ec-d3d11");

    // Absent before system.reg exists.
    assert_eq!(prepare_wow64_fex(&p_ec, &snap_ec).unwrap(), Wow64FexSync::Absent);

    let base_reg = concat!(
        "WINE REGISTRY Version 2\n\n",
        "[Software\\\\Microsoft\\\\Wow64\\\\amd64] 1\n",
        "@=\"libxtajit64.dll\"\n\n",
        "[System\\\\CurrentControlSet\\\\Services\\\\winebus] 2\n",
        "\"Start\"=dword:00000003\n",
    );
    fs::write(p_ec.join("system.reg"), base_reg).unwrap();
    assert_eq!(prepare_wow64_fex(&p_ec, &snap_ec).unwrap(), Wow64FexSync::Configured);
    let reg = fs::read_to_string(p_ec.join("system.reg")).unwrap();
    assert!(reg.contains("[Software\\\\Microsoft\\\\Wow64\\\\amd64] 1\n@=\"libarm64ecfex.dll\"\n"), "{reg}");
    assert!(reg.contains("[Software\\\\Microsoft\\\\Wow64\\\\x86] 1\n@=\"libwow64fex.dll\"\n"), "{reg}");
    assert!(reg.contains("[System\\\\CurrentControlSet\\\\Services\\\\winebus] 2"), "{reg}");
    assert!(!reg.contains("libxtajit64.dll"), "{reg}");

    // Second run is a no-op (idempotent).
    assert_eq!(prepare_wow64_fex(&p_ec, &snap_ec).unwrap(), Wow64FexSync::Unchanged);
}
