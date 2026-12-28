use std::collections::BTreeMap;
use std::fs;

use crate::error::ComponentError;
use crate::extract;
use crate::fex_config::{self, FEX_CONFIG_ENV, GUEST_FEX_CONFIG_DIR};
use crate::game_config::{GameConfig, TranslatorChoice};
use crate::guest_scripts::{self, GUEST_SCRIPT_DIR, WINE_SHIM, WINE_SHIM_ENV};
use crate::manifest::Slot;
use crate::session::{GuestProfile, guest_dir, guest_injection};
use crate::session_tests::{archive, install};
use crate::test_fixtures::store_with_fex_rootfs_and_wine;
#[cfg(unix)]
use crate::test_fixtures::write;
use crate::tests::{catalog, manifest, scratch};
use crate::tier::GpuTier;

const T: GpuTier = GpuTier::AdrenoA7xx;

#[test]
fn named_steam_tool_never_falls_back_to_another_installed_tool() {
    let (root, store, mut cat) = store_with_fex_rootfs_and_wine();
    for (id, priority) in [("overlay", 10), ("mobile", 0)] {
        let payload = archive(&[("lunet-proton", id.as_bytes())], &[]);
        let mut tool = manifest(id, Slot::SteamProton, &payload, vec![T], priority);
        tool.abi = "aarch64-linux".into();
        tool.entry = Some("lunet-proton".into());
        cat.components.push(tool.clone());
        assert!(store.steam_proton_named(&cat, T, id).unwrap().is_none());
        install(&root, &store, &tool, &payload);
    }
    let original = store.state().unwrap().selected;
    for id in ["overlay", "mobile"] {
        assert_eq!(store.steam_proton_named(&cat, T, id).unwrap().unwrap().id, id);
        assert!(store.steam_proton_named(&cat, GpuTier::Mali, id).unwrap().is_none());
    }
    assert_eq!(store.state().unwrap().selected, original);
    assert!(store.steam_proton_named(&cat, T, "wine-a").unwrap().is_none());
    cat.components.last_mut().unwrap().sha256 = "0".repeat(64);
    assert!(store.steam_proton_named(&cat, T, "mobile").unwrap().is_none());
}

#[test]
fn steam_proton_installs_alongside_wine_and_stays_out_of_guest_sessions() {
    let (root, store, mut cat) = store_with_fex_rootfs_and_wine();
    let steam = manifest("steam", Slot::RootfsSteam, b"steam", vec![], 0);
    install(&root, &store, &steam, b"steam");
    cat.components.push(steam);
    let payload = archive(&[("lunet-proton", b"launcher")], &[]);
    let mut tool = manifest("p11", Slot::SteamProton, &payload, vec![T], 0);
    tool.abi = "aarch64-linux".into();
    tool.entry = Some("lunet-proton".into());
    cat.components.push(tool.clone());
    assert!(store.steam_proton_named(&cat, T, "p11").unwrap().is_none());
    install(&root, &store, &tool, &payload);
    let pin = store.steam_proton_named(&cat, T, "p11").unwrap().unwrap();
    assert_eq!(pin.payload, store.payload_path("p11").unwrap());
    extract::unpack(&pin.payload, &pin.sha256, &pin.tree, &|| false).unwrap();
    crate::session::verify_entry(&pin).unwrap();
    assert_eq!(
        fs::read(pin.tree.join("lunet-proton")).unwrap(),
        b"launcher"
    );
    assert!(store.steam_proton_named(&cat, GpuTier::Mali, "p11").unwrap().is_none());
    assert_eq!(guest_dir(Slot::SteamProton), None);
    let mut config = GameConfig::default();
    config.components.insert(Slot::SteamProton, "p11".into());
    for profile in GuestProfile::ALL {
        assert!(!profile.pins(Slot::SteamProton));
        assert!(config.validate(profile).is_err());
    }
    for profile in [GuestProfile::Steam, GuestProfile::Vkcube] {
        let snapshot = store.pin_session(&cat, T, profile, "p11-test").unwrap();
        assert!(snapshot.get(Slot::SteamProton).is_none());
        assert_eq!(snapshot.get(Slot::Wine).unwrap().id, "wine-a");
    }
    // Same identifier and digest in a changed catalog cannot turn a tool into Wine.
    cat.components.last_mut().unwrap().slot = Slot::Wine;
    config.components.clear();
    config.components.insert(Slot::Wine, "p11".into());
    assert!(matches!(
        store.pin_session_for(
            &cat,
            T,
            GuestProfile::Steam,
            "p11-wine",
            Some(("620", &config))
        ),
        Err(ComponentError::NotInstalled(_))
    ));
}

#[test]
fn fex_rootfs_is_bound_with_fex_rootfs_env_only_alongside_fex() {
    let (_root, store, cat) = store_with_fex_rootfs_and_wine();
    let snapshot = store.pin_session(&cat, T, GuestProfile::Steam, "s1");
    // The Steam profile requires its own rootfs.
    assert!(matches!(
        snapshot,
        Err(ComponentError::MissingComponents(_))
    ));

    let snapshot = store
        .pin_session(&cat, T, GuestProfile::Vkcube, "s1")
        .unwrap();
    assert!(snapshot.get(Slot::FexRootfs).is_some());
    let inj = guest_injection(&snapshot).unwrap();
    let env = |k: &str| {
        inj.env
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(env("FEX_ROOTFS").unwrap(), "/opt/lunet/fex-rootfs");
    assert_eq!(env("LUNET_WINE").unwrap(), "/opt/lunet/wine/bin/wine");
    assert_eq!(env("LUNET_WINE_DIR").unwrap(), "/opt/lunet/wine");
    assert!(env("LUNET_COMPONENTS").unwrap().contains("wine=wine-a@1.0"));

    // Box64 for a game: neither FEX nor its rootfs is pinned.
    let box64 = GameConfig {
        translator: TranslatorChoice::Box64,
        ..GameConfig::default()
    };
    let snapshot = store
        .pin_session_for(&cat, T, GuestProfile::Vkcube, "s2", Some(("g1", &box64)))
        .unwrap();
    assert!(snapshot.get(Slot::FexRootfs).is_none() && snapshot.get(Slot::X86Emulator).is_none());

    // Without any FEX component the FEX rootfs is dropped too.
    let no_fex = catalog(
        cat.components
            .iter()
            .filter(|c| c.slot != Slot::X86Emulator)
            .cloned()
            .collect(),
    );
    let snapshot = store
        .pin_session(&no_fex, T, GuestProfile::Vkcube, "s3")
        .unwrap();
    assert!(snapshot.get(Slot::FexRootfs).is_none());
    let inj = guest_injection(&snapshot).unwrap();
    assert!(inj.env.iter().all(|(k, _)| k != "FEX_ROOTFS"));
}

#[test]
fn box64_game_may_not_pin_fex_rootfs_and_reserved_fex_keys_are_refused() {
    let mut config = GameConfig {
        translator: TranslatorChoice::Box64,
        ..GameConfig::default()
    };
    config.components.insert(Slot::FexRootfs, "fexfs".into());
    assert!(config.validate(GuestProfile::Steam).is_err());
    for key in ["FEX_ROOTFS", "FEX_APP_CONFIG_LOCATION"] {
        let config = GameConfig {
            env: BTreeMap::from([(key.to_owned(), "/x".to_owned())]),
            ..GameConfig::default()
        };
        assert!(config.validate(GuestProfile::Steam).is_err(), "{key}");
    }
}

#[test]
fn game_picks_wine_or_proton_build_per_game() {
    let (_root, store, cat) = store_with_fex_rootfs_and_wine();
    let mut config = GameConfig::default();
    config.components.insert(Slot::Wine, "proton-b".into());
    let snapshot = store
        .pin_session_for(&cat, T, GuestProfile::Vkcube, "s1", Some(("g1", &config)))
        .unwrap();
    assert_eq!(snapshot.get(Slot::Wine).unwrap().id, "proton-b");
    // Store-wide switch.
    store.select(&cat, T, Slot::Wine, "proton-b").unwrap();
    assert_eq!(
        store
            .pin_session(&cat, T, GuestProfile::Vkcube, "s2")
            .unwrap()
            .get(Slot::Wine)
            .unwrap()
            .id,
        "proton-b"
    );
    // A pin to a build in another slot fails instead of falling back.
    config.components.insert(Slot::Wine, "fexfs".into());
    assert!(
        store
            .pin_session_for(&cat, T, GuestProfile::Vkcube, "s3", Some(("g1", &config)))
            .is_err()
    );
}

#[test]
fn fex_config_carries_rootfs_and_preset_options() {
    let (root, store, cat) = store_with_fex_rootfs_and_wine();
    let snapshot = store
        .pin_session(&cat, T, GuestProfile::Vkcube, "s1")
        .unwrap();
    let env = vec![
        ("FEX_TSOENABLED".to_owned(), "0".to_owned()),
        ("FEX_MULTIBLOCK".to_owned(), "1".to_owned()),
        ("FEX_VOLATILEMETADATA".to_owned(), "1".to_owned()),
        ("FEX_MONOHACKS".to_owned(), "1".to_owned()),
        ("FEX_DYNAMICL1CACHE".to_owned(), "1".to_owned()),
        ("FEX_DISABLETELEMETRY".to_owned(), "1".to_owned()),
        (
            "LUNET_FEX_CACHE_DIR".to_owned(),
            "/opt/lunet/cache/fex/steam".to_owned(),
        ),
        ("FEX_SOMETHINGELSE".to_owned(), "1".to_owned()),
    ];
    let dir = fex_config::fex_config_dir(&root, GuestProfile::Vkcube, None);
    let (bind, var) = fex_config::write_config(&dir, &snapshot, &env)
        .unwrap()
        .unwrap();
    assert_eq!(bind.1, GUEST_FEX_CONFIG_DIR);
    assert_eq!(
        var,
        (
            FEX_CONFIG_ENV.to_owned(),
            format!("{GUEST_FEX_CONFIG_DIR}/")
        )
    );
    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("Config.json")).unwrap()).unwrap();
    assert_eq!(written["Config"]["RootFS"], "/opt/lunet/fex-rootfs");
    assert_eq!(written["Config"]["TSOEnabled"], "0");
    assert_eq!(written["Config"]["Multiblock"], "1");
    assert_eq!(written["Config"]["DiskCache"], "0");
    assert_eq!(
        written["Config"]["DiskCachePath"],
        "/opt/lunet/cache/fex/steam/"
    );
    assert_eq!(written["Config"]["DiskCachePruneStaleEntries"], "1");
    // Explicit opt-in still enables DiskCache.
    let mut opt_in_env = env.clone();
    opt_in_env.push(("FEX_DISKCACHE".to_owned(), "1".to_owned()));
    let opt_in = fex_config::config_json(&snapshot, &opt_in_env);
    assert_eq!(opt_in["Config"]["DiskCache"], "1");
    assert_eq!(written["Config"]["VolatileMetadata"], "1");
    assert_eq!(written["Config"]["MonoHacks"], "1");
    assert_eq!(written["Config"]["DynamicL1Cache"], "1");
    assert_eq!(written["Config"]["DisableTelemetry"], "1");
    assert!(
        written["Config"]
            .get("CacheObjectCodeCompilation")
            .is_none()
    );
    assert!(written["Config"].get("SOMETHINGELSE").is_none());
    assert_eq!(
        fex_config::fex_config_dir(&root, GuestProfile::Steam, Some("g1")),
        root.join("fex-config/steam.games/g1")
    );

    // No FEX pinned: nothing is written.
    let box64 = GameConfig {
        translator: TranslatorChoice::Box64,
        ..GameConfig::default()
    };
    let snapshot = store
        .pin_session_for(&cat, T, GuestProfile::Vkcube, "s2", Some(("g1", &box64)))
        .unwrap();
    let other = scratch();
    assert!(
        fex_config::write_config(&other, &snapshot, &env)
            .unwrap()
            .is_none()
    );
    assert!(!other.join("Config.json").exists());
}

#[test]
fn fex_rootfs_is_the_root_the_entry_names_inside_the_bound_tree() {
    // The directory takes precedence over the image. FEX sees the nested sysroot
    // through FEX_ROOTFS and Config.json while the entire tree stays mounted.
    let (root, store, cat) = store_with_fex_rootfs_and_wine();
    let mut dir = manifest("fexdir", Slot::FexRootfsDir, b"fex rootfs dir", vec![], 0);
    dir.abi = "x86_64-rootfs-dir".into();
    dir.entry = Some("Ubuntu_24_04".into());
    install(&root, &store, &dir, b"fex rootfs dir");
    let mut components = cat.components.clone();
    components.push(dir);
    let snapshot = store
        .pin_session(&catalog(components), T, GuestProfile::Vkcube, "s1")
        .unwrap();
    let rootfs_of = |snapshot: &crate::session::SessionSnapshot| {
        let inj = guest_injection(snapshot).unwrap();
        assert!(
            inj.binds
                .iter()
                .any(|(_, guest)| guest == "/opt/lunet/fex-rootfs-dir")
        );
        let env: Vec<String> = inj
            .env
            .into_iter()
            .filter(|(k, _)| k == "FEX_ROOTFS")
            .map(|(_, v)| v)
            .collect();
        let cfg = scratch();
        fex_config::write_config(&cfg, snapshot, &[])
            .unwrap()
            .unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(cfg.join("Config.json")).unwrap()).unwrap();
        (env, written["Config"]["RootFS"].as_str().map(str::to_owned))
    };
    let sysroot = "/opt/lunet/fex-rootfs-dir/Ubuntu_24_04".to_owned();
    assert_eq!(rootfs_of(&snapshot), (vec![sysroot.clone()], Some(sysroot)));

    // No entry, "" or "." name the bound tree itself.
    for entry in [None, Some(""), Some(".")] {
        let mut flat = snapshot.clone();
        flat.components
            .iter_mut()
            .find(|c| c.slot == Slot::FexRootfsDir)
            .unwrap()
            .entry = entry.map(str::to_owned);
        let tree = "/opt/lunet/fex-rootfs-dir".to_owned();
        assert_eq!(
            rootfs_of(&flat),
            (vec![tree.clone()], Some(tree)),
            "{entry:?}"
        );
    }

    // Image form alone: its entry names the image inside its tree.
    let mut image = snapshot.clone();
    image.components.retain(|c| c.slot != Slot::FexRootfsDir);
    image
        .components
        .iter_mut()
        .find(|c| c.slot == Slot::FexRootfs)
        .unwrap()
        .entry = Some("Ubuntu_24_04.sqsh".into());
    let path = "/opt/lunet/fex-rootfs/Ubuntu_24_04.sqsh".to_owned();
    let inj = guest_injection(&image).unwrap();
    let env: Vec<&str> = inj
        .env
        .iter()
        .filter(|(k, _)| k == "FEX_ROOTFS")
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(env, [path.as_str()]);
}

#[test]
fn wine_shim_reads_the_pinned_wine_and_is_exposed_read_only() {
    for needle in [
        "${LUNET_WINE:-}",
        "${LUNET_WINE_DIR:-}",
        "WINELOADER=",
        "WINESERVER=",
        "exec \"$wine\" \"$@\"",
    ] {
        assert!(WINE_SHIM.contains(needle), "{needle}");
    }
    let dir = scratch().join("guest-bin");
    let (bind, env) = guest_scripts::write_wine_shim(&dir).unwrap();
    assert_eq!(
        bind,
        (
            dir.to_string_lossy().into_owned(),
            GUEST_SCRIPT_DIR.to_owned()
        )
    );
    assert_eq!(
        env,
        (
            WINE_SHIM_ENV.to_owned(),
            format!("{GUEST_SCRIPT_DIR}/lunet-wine")
        )
    );
    assert_eq!(
        fs::read_to_string(dir.join("lunet-wine")).unwrap(),
        WINE_SHIM
    );
    // Rewriting is idempotent.
    guest_scripts::write_wine_shim(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn wine_shim_execs_the_pinned_launcher_with_its_environment() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let root = scratch();
    let scripts = root.join("bin");
    guest_scripts::write_wine_shim(&scripts).unwrap();
    let shim = scripts.join("lunet-wine");
    let tree = root.join("wine");
    fs::create_dir_all(tree.join("bin")).unwrap();
    let exe = |path: &std::path::Path, body: &str| {
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    exe(
        &tree.join("bin/wine"),
        "#!/bin/sh\necho \"args=$* loader=$WINELOADER server=$WINESERVER\"\n",
    );
    exe(&tree.join("bin/wineserver"), "#!/bin/sh\n");
    let wine = tree.join("bin/wine");
    let run = |vars: &[(&str, &std::path::Path)]| {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg(&shim)
            .args(["game.exe", "-x"])
            .env_remove("LUNET_WINE")
            .env_remove("LUNET_WINE_DIR");
        for (k, v) in vars {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    };
    let out = run(&[("LUNET_WINE", &wine), ("LUNET_WINE_DIR", &tree)]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("args=game.exe -x"), "{stdout}");
    assert!(
        stdout.contains(&format!("loader={}", wine.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("server={}", tree.join("bin/wineserver").display())),
        "{stdout}"
    );
    // Not pinned → 127; launcher outside the tree → 126.
    assert_eq!(run(&[]).status.code(), Some(127));
    assert_eq!(
        run(&[("LUNET_WINE", &shim), ("LUNET_WINE_DIR", &tree)])
            .status
            .code(),
        Some(126)
    );
}

#[cfg(unix)]
#[test]
fn wine_script_uses_a_virtual_desktop_only_for_programs() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    let dir = scratch();
    crate::guest_scripts::write_wine_shim(&dir).unwrap();
    let tree = scratch();
    let wine = tree.join("bin/wine");
    write(&wine, "#!/bin/sh\necho \"wine:$*\"\n");
    fs::set_permissions(&wine, fs::Permissions::from_mode(0o755)).unwrap();
    let run = |size: Option<&str>, args: &[&str]| {
        let mut cmd = Command::new("sh");
        cmd.arg(dir.join("lunet-wine"))
            .args(args)
            .env("LUNET_WINE", &wine)
            .env("LUNET_WINE_DIR", &tree);
        match size {
            Some(s) => cmd.env("LUNET_RESOLUTION", s),
            None => cmd.env_remove("LUNET_RESOLUTION"),
        };
        String::from_utf8(cmd.output().unwrap().stdout).unwrap()
    };
    assert_eq!(
        run(Some("1280x720"), &["Game.exe", "-x"]),
        "wine:explorer /desktop=lunet,1280x720 Game.exe -x\n"
    );
    assert_eq!(
        run(Some("1280x720"), &["winepath", "-w", "/"]),
        "wine:winepath -w /\n"
    );
    assert_eq!(run(None, &["Game.exe"]), "wine:Game.exe\n");
    assert_eq!(run(Some("bogus"), &["Game.exe"]), "wine:Game.exe\n");
}

#[cfg(unix)]
fn x86_wine_launcher(tree: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    // The Wine shim checks the ELF class, byte order and x86-64 e_machine field.
    let mut elf = [0u8; 64];
    elf[..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[18] = 0x3e;
    let wine = tree.join("bin/wine");
    fs::create_dir_all(wine.parent().unwrap()).unwrap();
    fs::write(&wine, elf).unwrap();
    fs::set_permissions(&wine, fs::Permissions::from_mode(0o755)).unwrap();
    wine
}

#[cfg(unix)]
#[test]
fn wine_script_reports_the_x86_vulkan_thunk_and_keeps_a_session_choice() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    let dir = scratch();
    crate::guest_scripts::write_wine_shim(&dir).unwrap();
    let tree = scratch();
    let wine = x86_wine_launcher(&tree);
    let fex_tree = scratch();
    let fex = fex_tree.join("bin/FEXInterpreter");
    write(
        &fex,
        "#!/bin/sh\necho \"vk=${LUNET_X86_VK:-unset} cfg=${FEX_THUNKCONFIG:-}\"\n",
    );
    fs::set_permissions(&fex, fs::Permissions::from_mode(0o755)).unwrap();
    write(
        &fex_tree.join("lib/fex-emu/HostThunks/libvulkan-host.so"),
        "x",
    );
    write(
        &fex_tree.join("share/fex-emu/GuestThunks/libvulkan-guest.so"),
        "x",
    );
    let run = |preset: Option<&str>| {
        let mut cmd = Command::new("sh");
        cmd.arg(dir.join("lunet-wine"))
            .arg("Game.exe")
            .env("LUNET_WINE", &wine)
            .env("LUNET_WINE_DIR", &tree)
            .env("LUNET_X86_EMULATOR", &fex)
            .env("FEX_ROOTFS", &tree)
            .env("XDG_RUNTIME_DIR", &tree)
            .env_remove("LUNET_RESOLUTION");
        match preset {
            Some(c) => cmd.env("FEX_THUNKCONFIG", c),
            None => cmd.env_remove("FEX_THUNKCONFIG"),
        };
        let out = cmd.output().unwrap();
        (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    // A session script's choice is kept as is.
    assert_eq!(
        run(Some("/run/lunet/fex-thunks.json")).0,
        "vk=unset cfg=/run/lunet/fex-thunks.json\n"
    );
    let (out, err) = run(None);
    if std::path::Path::new("/usr/share/fex-emu/ThunksDB.json").is_file() {
        assert_eq!(
            out,
            format!(
                "vk=thunk cfg={}\n",
                tree.join("lunet-wine-thunks.json").display()
            )
        );
    } else {
        // Without FEX's ThunksDB.json the thunk cannot work: reported, nothing exported.
        assert_eq!(out, "vk=none cfg=\n");
        assert!(err.contains("lunet-wine: x86 vulkan=none"), "{err}");
    }
}

#[cfg(unix)]
#[test]
fn wine_script_exports_the_game_wsi_debug_only_with_the_vulkan_thunk_and_a_display() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    let dir = scratch();
    crate::guest_scripts::write_wine_shim(&dir).unwrap();
    let tree = scratch();
    let x86 = x86_wine_launcher(&tree);
    // An arm64 Wine (no emulator, so no x86 Vulkan thunk) prints the same line itself.
    let arm = tree.join("bin/wine-arm");
    write(&arm, "#!/bin/sh\necho \"wsi=${MESA_VK_WSI_DEBUG-unset}\"\n");
    fs::set_permissions(&arm, fs::Permissions::from_mode(0o755)).unwrap();
    let fex_tree = scratch();
    let fex = fex_tree.join("bin/FEXInterpreter");
    write(&fex, "#!/bin/sh\necho \"wsi=${MESA_VK_WSI_DEBUG-unset}\"\n");
    fs::set_permissions(&fex, fs::Permissions::from_mode(0o755)).unwrap();
    let vk_conf = tree.join("thunks-vk.json");
    write(&vk_conf, "{\"ThunksDB\":{\"GL\":1,\"Vulkan\":1}}\n");
    let gl_conf = tree.join("thunks-gl.json");
    write(&gl_conf, "{\"ThunksDB\":{\"GL\":1}}\n");
    let run = |wine: &Path,
               conf: &Path,
               display: Option<&str>,
               game: Option<&str>,
               steam: Option<&str>| {
        let mut cmd = Command::new("sh");
        cmd.arg(dir.join("lunet-wine"))
            .arg("Game.exe")
            .env("LUNET_WINE", wine)
            .env("LUNET_WINE_DIR", &tree)
            .env("LUNET_X86_EMULATOR", &fex)
            .env("FEX_ROOTFS", &tree)
            .env("XDG_RUNTIME_DIR", &tree)
            .env("FEX_THUNKCONFIG", conf)
            .env_remove("LUNET_RESOLUTION")
            .env_remove("LUNET_X86_VK");
        for (key, value) in [
            ("DISPLAY", display),
            ("LUNET_GAME_MESA_VK_WSI_DEBUG", game),
            ("MESA_VK_WSI_DEBUG", steam),
        ] {
            match value {
                Some(v) => cmd.env(key, v),
                None => cmd.env_remove(key),
            };
        }
        let out = cmd.output().unwrap();
        (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    // Thunk on (session config enables Vulkan) + DISPLAY + a valid value: exported and logged,
    // replacing Steam's own value.
    let (out, err) = run(&x86, &vk_conf, Some(":0"), Some("sw"), None);
    assert_eq!(out, "wsi=sw\n");
    assert!(err.contains("lunet-wine: wsi_debug=sw\n"), "{err}");
    let (out, err) = run(&x86, &vk_conf, Some(":0"), Some("noshm,sw"), Some("sw"));
    assert_eq!(out, "wsi=noshm,sw\n");
    assert!(err.contains("lunet-wine: wsi_debug=noshm,sw\n"), "{err}");
    // Refused values never reach Mesa and are not echoed back.
    for bad in ["SW", "sw;reboot", "sw $(id)", "sw\nx", "s-w", "sw "] {
        let (out, err) = run(&x86, &vk_conf, Some(":0"), Some(bad), Some("keep"));
        assert_eq!(out, "wsi=keep\n", "{bad:?}");
        assert!(
            err.contains("lunet-wine: wsi_debug refused"),
            "{bad:?}: {err}"
        );
        assert!(!err.contains("wsi_debug="), "{bad:?}: {err}");
    }
    // Any missing condition: nothing exported, nothing logged.
    for (wine, conf, display, game) in [
        (&x86, &gl_conf, Some(":0"), Some("sw")),
        (&x86, &vk_conf, None, Some("sw")),
        (&x86, &vk_conf, Some(""), Some("sw")),
        (&x86, &vk_conf, Some(":0"), Some("")),
        (&x86, &vk_conf, Some(":0"), None),
        (&arm, &vk_conf, Some(":0"), Some("sw")),
    ] {
        let (out, err) = run(wine, conf, display, game, None);
        assert_eq!(out, "wsi=unset\n", "{wine:?} {conf:?} {display:?} {game:?}");
        assert!(!err.contains("wsi_debug"), "{err}");
    }
    // A session config that is missing on disk does not count as the Vulkan thunk.
    let (out, _) = run(
        &x86,
        &tree.join("absent.json"),
        Some(":0"),
        Some("sw"),
        None,
    );
    assert_eq!(out, "wsi=unset\n");
}
