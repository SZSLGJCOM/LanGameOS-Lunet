use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use lunet_components::tier::GpuTier;
use serde_json::json;

use lunet_components::game_config::{
    CpuAffinityMode, GameConfig, PerfProfile, TranslatorChoice, TranslatorPreset,
};
use lunet_components::manifest::Slot;
use lunet_components::session::GuestProfile;
use lunet_components::store::Store;
use lunet_components::wine_fonts::FontSync;
use lunet_components::wine_prefix::DllSync;

use super::{
    GuestComponents, Lease, PrefixFonts, UNPACK_CANCELLED, X86Translator, apply_x86_environment,
    game_env_for_tier, prepare_for_title, sync_prefix, sync_prefix_fonts, unpack_status,
    vkcube_program, x86_translator,
};
use crate::components_api::handle;

fn prepare(
    spec: &GuestComponents, tier: GpuTier, profile: GuestProfile, session: &str,
) -> Result<super::PreparedGuest, String> {
    prepare_for_title(spec, tier, profile, session, None)
}

fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-guest-components-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// SHA-256 of the fixture payloads (precomputed; lunet-core does not link a hasher).
fn sha(bytes: &[u8]) -> String {
    match bytes {
        b"rootfs-bytes" => "64c87a3f366ec7a3ee30c5298c860e4f301a6e271381647c299a7c3eb6d38eb3",
        b"turnip-bytes" => "3f9019c2ed967fd19f1b2e6135828d88a55d90cc5bf6ccfae0eb6266e5844ee1",
        b"dxvk-bytes" => "ac42acc62a4b675e11dcd2f65e0a016e99dcb6cdc8dfb3e950eba17a3dbd8487",
        b"steam-rootfs" => "0c30016558d26159c7776ee4ab861c979b9cd38f29318c6dcae891fc7b83fcbb",
        b"fex-bytes" => "3e780daf7c2dafed062b034bb27099fd26a28404fcc00fcb9fb1df9cce4ffa1c",
        b"fexfs-bytes" => "dd4b58ab2a427a56219bc0238d09d4bf412298d7537809446c23dd31b022e948",
        b"wine-bytes" => "b60a1c99a7f728b9daa87fdd951afbf3e7a05138130e962f1a185f3b14d24564",
        other => panic!("no digest for {other:?}"),
    }
    .to_owned()
}

const PAYLOADS: [(&str, &str, &[u8], Option<&str>); 4] = [
    ("rootfs", "rootfs", b"rootfs-bytes", None),
    ("rootfs-steam", "rootfsSteam", b"steam-rootfs", None),
    (
        "turnip",
        "vulkanDriver",
        b"turnip-bytes",
        Some("share/vulkan/icd.d/freedreno_icd.json"),
    ),
    ("dxvk", "dxvk", b"dxvk-bytes", None),
];

/// In the catalog but installed only by the tests that need FEX.
const FEX_PAYLOADS: [(&str, &str, &[u8], Option<&str>); 2] = [
    (
        "fex",
        "x86Emulator",
        b"fex-bytes",
        Some("bin/FEXInterpreter"),
    ),
    ("fexfs", "fexRootfs", b"fexfs-bytes", None),
];

/// In the catalog but installed only by the test that needs a pinned Wine.
const WINE_PAYLOAD: (&str, &str, &[u8], Option<&str>) =
    ("wine", "wine", b"wine-bytes", Some("bin/wine"));

fn catalog() -> String {
    let components: Vec<_> = PAYLOADS
        .iter()
        .chain(FEX_PAYLOADS.iter())
        .chain(std::iter::once(&WINE_PAYLOAD))
        .map(|(id, slot, bytes, entry)| {
            let mut c = json!({"id": id, "slot": slot, "version": "1", "schema": 1, "abi": "arm64-v8a",
                "sha256": sha(bytes), "size": bytes.len(), "file": format!("{id}.tar.zst"), "source": "main"});
            if let Some(entry) = entry {
                c["entry"] = json!(entry);
            }
            c
        })
        .collect();
    json!({"schema": 1, "components": components}).to_string()
}

fn spec(root: &Path) -> GuestComponents {
    GuestComponents {
        root: root.to_string_lossy().into_owned(),
        catalog: catalog(),
        abi: "arm64-v8a".into(),
        game: None,
        epic_client: None,
        dev_tier: None,
        free_bytes: None,
        direct_runtime: None,
    }
}

/// Install a component through the bridge, as ComponentManager does after a download.
fn install(root: &Path, id: &str, bytes: &[u8]) {
    let base = json!({"root": root, "catalog": catalog(), "abi": "arm64-v8a", "id": id});
    let mut offset = base.clone();
    offset["op"] = json!("offset");
    offset["sources"] = json!(r#"{"sources":{"main":"https://mirror.invalid"}}"#);
    let plan: serde_json::Value =
        serde_json::from_str(&handle(&offset.to_string(), || GpuTier::AdrenoA7xx).unwrap())
            .unwrap();
    fs::write(plan["part"].as_str().unwrap(), bytes).unwrap();
    let mut req = base;
    req["op"] = json!("install");
    handle(&req.to_string(), || GpuTier::AdrenoA7xx).unwrap();
}

#[test]
fn input_base_requires_installed_payload_and_completed_import_of_its_digest() {
    let root = scratch();
    let spec = spec(&root);
    let tree = root.join("trees/rootfs").join(sha(b"rootfs-bytes"));
    let stamp = tree.join(".lunet-rootfs.sha256");
    let base = || super::input_base_tree(&spec, GpuTier::AdrenoA7xx).unwrap();
    fs::create_dir_all(&tree).unwrap();
    fs::write(&stamp, sha(b"rootfs-bytes")).unwrap();
    assert_eq!(base(), None);
    install(&root, "rootfs", b"rootfs-bytes");
    fs::create_dir_all(&tree).unwrap();
    fs::write(&stamp, sha(b"steam-rootfs")).unwrap();
    assert_eq!(base(), None);
    fs::write(&stamp, sha(b"rootfs-bytes")).unwrap();
    assert_eq!(base(), Some(tree));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn epic_uses_full_system_and_local_wine_prefix_without_a_steam_client() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS {
        if id != "rootfs" {
            install(&root, id, bytes);
        }
    }
    let epic = GuestComponents { epic_client: Some(super::EpicSession::Launcher), ..spec(&root) };
    let tier = GpuTier::AdrenoA7xx;
    let local = GuestProfile::Vkcube;
    let prepared = prepare(&epic, tier, local, "s1").unwrap();
    assert_eq!(prepared.rootfs_sha256, sha(b"steam-rootfs"));
    assert_eq!(prepared.prefix, root.join("prefixes/vkcube"));
    assert!(prepared.snapshot.get(Slot::Rootfs).is_none());
    assert_eq!(prepared.snapshot.rootfs().unwrap().slot, Slot::RootfsSteam);
    assert!(prepared.env.iter().any(|(k, v)| k == "LUNET_EPIC_LAUNCHER" && v == "1"));
    assert!(prepare(&spec(&root), tier, local, "s2").is_err());
    assert!(prepare(&epic, tier, GuestProfile::Steam, "s3").is_err());

    let id = "epic-test";
    let config = GameConfig { separate_prefix: true, ..GameConfig::default() };
    Store::open(&root).unwrap().save_game_config(local, id, &config).unwrap();
    let game = GuestComponents {
        game: Some(id.into()),
        epic_client: Some(super::EpicSession::Game),
        ..epic
    };
    let prepared = prepare(&game, tier, local, "s4").unwrap();
    assert_eq!(prepared.snapshot.rootfs().unwrap().slot, Slot::RootfsSteam);
    assert!(!prepared.env.iter().any(|(k, _)| k == "LUNET_EPIC_LAUNCHER"));
    assert_eq!(prepared.prefix, root.join("prefixes/vkcube.games/epic-test"));
    assert_eq!(prepared.game, Some(config));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn launch_parameters_come_from_the_component_store() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS {
        if id != "rootfs-steam" {
            install(&root, id, bytes);
        }
    }
    let prepared = prepare(
        &spec(&root),
        GpuTier::AdrenoA7xx,
        GuestProfile::Vkcube,
        "s1",
    )
    .unwrap();
    let rootfs_sha = sha(b"rootfs-bytes");
    assert_eq!(prepared.rootfs_sha256, rootfs_sha);
    assert_eq!(
        prepared.rootfs_payload,
        root.join(format!("store/rootfs/{rootfs_sha}.bin"))
    );
    assert_eq!(fs::read(&prepared.rootfs_payload).unwrap(), b"rootfs-bytes");
    assert_eq!(
        PathBuf::from(&prepared.rootfs_dir),
        root.join("trees/rootfs").join(&rootfs_sha)
    );
    let ids: Vec<&str> = prepared.unpack.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["turnip", "dxvk"]);
    let env = |k: &str| {
        prepared
            .env
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        env("VK_ICD_FILENAMES"),
        Some("/opt/lunet/vulkan/share/vulkan/icd.d/freedreno_icd.json")
    );
    assert!(env("WINEDLLOVERRIDES").unwrap().contains("d3d11"));
    assert!(prepared.binds.iter().any(|(_, g)| g == "/opt/lunet/dxvk"));
    // The session type's Wine prefix is bound and named.
    assert_eq!(env("WINEPREFIX"), Some("/opt/lunet/prefix"));
    let prefix_bind = prepared
        .binds
        .iter()
        .find(|(_, g)| g == "/opt/lunet/prefix")
        .unwrap();
    assert_eq!(PathBuf::from(&prefix_bind.0), root.join("prefixes/vkcube"));
    assert!(root.join("sessions/s1.json").exists());
    drop(Lease::new(&spec(&root), "s1"));
    assert!(!root.join("sessions/s1.json").exists());
}

#[test]
fn missing_components_and_unsupported_devices_offer_distinct_remedies() {
    let root = scratch();
    let err = prepare(
        &spec(&root),
        GpuTier::AdrenoA7xx,
        GuestProfile::Vkcube,
        "s1",
    )
    .unwrap_err();
    assert!(
        err.contains("缺少必需组件") && err.contains("rootfs") && err.contains("vulkanDriver"),
        "{err}"
    );
    install(&root, "rootfs", b"rootfs-bytes");
    let err = prepare(
        &spec(&root),
        GpuTier::AdrenoA7xx,
        GuestProfile::Vkcube,
        "s1",
    )
    .unwrap_err();
    assert!(
        err.contains("vulkanDriver") && !err.contains("rootfs"),
        "{err}"
    );
    assert!(
        prepare(
            &spec(&root),
            GpuTier::AdrenoA6xx,
            GuestProfile::Vkcube,
            "s1"
        )
        .unwrap_err()
        .contains("vulkanDriver")
    );
    let unsupported = prepare(&spec(&root), GpuTier::Other, GuestProfile::Vkcube, "s1").unwrap_err();
    assert!(unsupported.contains("电脑串流"), "{unsupported}");
    assert!(!unsupported.contains("SOFA"), "{unsupported}");
    let mut unconfigured = spec(&root);
    unconfigured.catalog = String::new();
    assert!(
        prepare(
            &unconfigured,
            GpuTier::AdrenoA7xx,
            GuestProfile::Vkcube,
            "s1"
        )
        .is_err()
    );
}

#[test]
fn steam_sessions_boot_their_own_rootfs_variant() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS {
        if id != "rootfs-steam" {
            install(&root, id, bytes);
        }
    }
    let err = prepare(&spec(&root), GpuTier::AdrenoA7xx, GuestProfile::Steam, "s1").unwrap_err();
    assert!(err.contains("rootfsSteam"), "{err}");
    install(&root, "rootfs-steam", b"steam-rootfs");
    let steam = prepare(&spec(&root), GpuTier::AdrenoA7xx, GuestProfile::Steam, "s1").unwrap();
    assert_eq!(steam.rootfs_sha256, sha(b"steam-rootfs"));
    assert_eq!(
        PathBuf::from(&steam.rootfs_dir),
        root.join("trees/rootfs-steam").join(sha(b"steam-rootfs"))
    );
    assert_eq!(steam.prefix, root.join("prefixes/steam"));
    let vk = prepare(
        &spec(&root),
        GpuTier::AdrenoA7xx,
        GuestProfile::Vkcube,
        "s2",
    )
    .unwrap();
    assert_eq!(vk.rootfs_sha256, sha(b"rootfs-bytes"));
    assert_ne!(vk.prefix, steam.prefix);
}

#[test]
fn wine_prefix_gets_the_pinned_dxvk_dlls() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS {
        if id != "rootfs-steam" {
            install(&root, id, bytes);
        }
    }
    let prepared = prepare(
        &spec(&root),
        GpuTier::AdrenoA7xx,
        GuestProfile::Vkcube,
        "s1",
    )
    .unwrap();
    // Stand-in for the unpacked DXVK tree (the worker unpacks the real archive).
    let dxvk = prepared.unpack.iter().find(|c| c.id == "dxvk").unwrap();
    for (arch, bytes) in [("x64", &b"dxvk 64"[..]), ("x32", b"dxvk 32")] {
        fs::create_dir_all(dxvk.tree.join(arch)).unwrap();
        fs::write(dxvk.tree.join(arch).join("d3d11.dll"), bytes).unwrap();
    }
    assert_eq!(
        sync_prefix(&prepared).unwrap(),
        DllSync::Updated { placed: 2 }
    );
    assert_eq!(
        fs::read(prepared.prefix.join("drive_c/windows/system32/d3d11.dll")).unwrap(),
        b"dxvk 64"
    );
    assert_eq!(
        fs::read(prepared.prefix.join("drive_c/windows/syswow64/d3d11.dll")).unwrap(),
        b"dxvk 32"
    );
    assert_eq!(sync_prefix(&prepared).unwrap(), DllSync::Unchanged);
}

#[test]
fn x86_translator_follows_the_pinned_emulator() {
    let box64_env = || {
        vec![
            ("BOX64_LOG".to_owned(), "1".to_owned()),
            ("BOX64_PATH".into(), "/usr/lib/lunet-x86/bin".into()),
            ("LUNET_AUDIO_RATE".into(), "48000".into()),
        ]
    };

    // No x86Emulator pinned: box64 stays, unchanged.
    assert_eq!(x86_translator(&box64_env()), X86Translator::Box64);
    let mut env = box64_env();
    apply_x86_environment(&mut env, &X86Translator::Box64);
    assert!(env.contains(&("BOX64_LOG".into(), "1".into())));
    assert!(env.contains(&("LUNET_X86_TRANSLATOR".into(), "box64".into())));

    // FEX pinned: its child runtime environment excludes BOX64_* keys.
    let mut env = box64_env();
    env.push((
        "LUNET_X86_EMULATOR".into(),
        "/opt/lunet/x86/bin/FEXInterpreter".into(),
    ));
    let fex = x86_translator(&env);
    assert_eq!(
        fex,
        X86Translator::Fex {
            interpreter: "/opt/lunet/x86/bin/FEXInterpreter".into()
        }
    );
    apply_x86_environment(&mut env, &fex);
    assert!(env.iter().all(|(k, _)| !k.starts_with("BOX64_")));
    assert!(env.contains(&("LUNET_AUDIO_RATE".into(), "48000".into())));
    assert_eq!(
        env.iter()
            .filter(|(k, _)| k == "LUNET_X86_TRANSLATOR")
            .count(),
        1
    );
    assert!(env.contains(&("LUNET_X86_TRANSLATOR".into(), "fex".into())));

    // An explicit Box64 plan wins even if a stale FEX variable is present.
    env.push(("LUNET_X86_TRANSLATOR".into(), "box64".into()));
    assert_eq!(x86_translator(&env), X86Translator::Box64);
    apply_x86_environment(&mut env, &X86Translator::Box64);
    assert!(env.iter().all(|(k, _)| !k.starts_with("FEX_") && k != "LUNET_X86_EMULATOR"));
    // Missing explicit FEX remains a FEX plan that runtime validation refuses, not Box64.
    assert!(matches!(x86_translator(&[("LUNET_X86_TRANSLATOR".into(), "fex".into())]),
        X86Translator::Fex { interpreter } if interpreter.is_empty()));
    assert!(matches!(x86_translator(&[
        ("LUNET_X86_TRANSLATOR".into(), "fex".into()),
        ("LUNET_X86_EMULATOR".into(), "/stale/FEXInterpreter".into()),
        ("LUNET_X86_EMULATOR".into(), String::new()),
    ]), X86Translator::Fex { interpreter } if interpreter.is_empty()));
}

#[test]
fn game_launch_applies_its_configuration() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS {
        install(&root, id, bytes);
    }
    let game_spec = |game: &str| GuestComponents {
        game: Some(game.into()),
        ..spec(&root)
    };
    // A game without stored overrides launches exactly like the defaults.
    let plain = prepare(
        &game_spec("730"),
        GpuTier::AdrenoA7xx,
        GuestProfile::Steam,
        "s1",
    )
    .unwrap();
    assert_eq!(plain.snapshot.game.as_deref(), Some("730"));
    assert_eq!(plain.prefix, root.join("prefixes/steam"));
    assert_eq!(plain.game, Some(GameConfig::default()));
    assert!(plain.unpack.iter().any(|c| c.id == "dxvk"));

    let store = Store::open(&root).unwrap();
    let config = GameConfig {
        translator: TranslatorChoice::Box64,
        preset: TranslatorPreset::Performance,
        dxvk: false,
        separate_prefix: true,
        env: [
            ("DXVK_HUD".to_owned(), "fps".to_owned()),
            ("FEX_TSOENABLED".to_owned(), "0".to_owned()),
        ]
        .into(),
        ..GameConfig::default()
    };
    store
        .save_game_config(GuestProfile::Steam, "570", &config)
        .unwrap();
    let game = prepare(
        &game_spec("570"),
        GpuTier::AdrenoA7xx,
        GuestProfile::Steam,
        "s2",
    )
    .unwrap();
    assert_eq!(game.prefix, root.join("prefixes/steam.games/570"));
    assert!(game.binds.iter().any(
        |(host, guest)| host == &game.prefix.to_string_lossy() && guest == "/opt/lunet/prefix"
    ));
    assert!(
        game.unpack.iter().all(|c| c.id != "dxvk"),
        "DXVK switched off for this game"
    );
    assert!(game.env.iter().all(|(k, _)| k != "WINEDLLOVERRIDES"));
    let translator = x86_translator(&game.env);
    assert_eq!(translator, X86Translator::Box64);

    // The actual prepared plan already carries the preset; Android must not reconstruct it.
    let env = game.env.clone();
    let get = |k: &str| {
        env.iter()
            .filter(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        get("BOX64_DYNAREC_BIGBLOCK"),
        ["2"],
        "preset replaces the profile default, once"
    );
    assert_eq!(get("DXVK_HUD"), ["fps"]);
    assert!(
        get("FEX_TSOENABLED").is_empty(),
        "FEX keys do not reach a box64 session"
    );
    assert_eq!(get("WINEPREFIX"), ["/opt/lunet/prefix"]);
    assert_eq!(get("LUNET_X86_TRANSLATOR"), ["box64"]);
    assert_eq!(get("BOX64_BASH"), [lunet_x86_runtime::X86_BASH]);
    // Without an x86 program (vkcube) only the game's own variables apply.
    assert_eq!(
        game_env_for_tier(game.game.as_ref(), None, GpuTier::Other).len(),
        2
    );
    assert!(game_env_for_tier(None, Some(&translator), GpuTier::Other).is_empty());

    // Missing explicit FEX stays selected for x86 children without blocking native Steam.
    store
        .save_game_config(
            GuestProfile::Steam,
            "440",
            &GameConfig {
                translator: TranslatorChoice::Fex,
                ..GameConfig::default()
            },
        )
        .unwrap();
    let fex = prepare(
        &game_spec("440"),
        GpuTier::AdrenoA7xx,
        GuestProfile::Steam,
        "s-fex",
    )
    .unwrap();
    assert_eq!(x86_translator(&fex.env), X86Translator::Fex { interpreter: String::new() });
    assert!(fex.snapshot.get(Slot::X86Emulator).is_none());
    // Broken overrides stop the launch with the reason, and no lease remains.
    let err = prepare(
        &game_spec("../x"),
        GpuTier::AdrenoA7xx,
        GuestProfile::Steam,
        "s3",
    )
    .unwrap_err();
    assert!(err.contains("游戏"), "{err}");
    assert!(!root.join("sessions/s3.json").exists());
}

#[test]
fn ordinary_windows_launch_uses_real_install_but_keeps_explicit_and_unknown_defaults() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS { install(&root, id, bytes); }
    let spec = GuestComponents { game: Some("local-bay".into()), ..spec(&root) };
    let dir = root.join("imported");
    fs::create_dir_all(&dir).unwrap();
    let launch = |session| prepare_for_title(&spec, GpuTier::AdrenoA7xx, GuestProfile::Vkcube,
        session, Some((&dir, None))).unwrap();
    assert_eq!(launch("plain").game, Some(GameConfig::default()));
    fs::write(dir.join("UnityPlayer.dll"), b"fixture").unwrap();
    let auto = launch("unity");
    assert_eq!(auto.game.as_ref().unwrap().fps_limit, Some(60));
    assert_eq!(auto.prefix, root.join("prefixes/vkcube"));
    let store = Store::open(&root).unwrap();
    assert!(store.game_config(GuestProfile::Vkcube, "local-bay").unwrap().is_none());
    let custom = GameConfig { fps_limit: Some(42), ..GameConfig::default() };
    store.save_game_config(GuestProfile::Vkcube, "local-bay", &custom).unwrap();
    assert_eq!(launch("manual").game, Some(custom));
}

#[test]
fn fex_session_gets_its_rootfs_and_generated_config() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS.iter().chain(FEX_PAYLOADS.iter()) {
        install(&root, id, bytes);
    }
    let store = Store::open(&root).unwrap();
    let config = GameConfig {
        preset: TranslatorPreset::Stable,
        ..GameConfig::default()
    };
    store
        .save_game_config(GuestProfile::Steam, "570", &config)
        .unwrap();
    let game = GuestComponents {
        game: Some("570".into()),
        ..spec(&root)
    };
    let prepared = prepare(&game, GpuTier::AdrenoA7xx, GuestProfile::Steam, "s1").unwrap();
    let env = |k: &str| {
        prepared
            .env
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(env("FEX_ROOTFS"), Some("/opt/lunet/fex-rootfs"));
    assert_eq!(
        env("FEX_APP_CONFIG_LOCATION"),
        Some("/opt/lunet/fex-config/")
    );
    let (host, _) = prepared
        .binds
        .iter()
        .find(|(_, g)| g == "/opt/lunet/fex-config")
        .unwrap();
    assert_eq!(PathBuf::from(host), root.join("fex-config/steam.games/570"));
    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(PathBuf::from(host).join("Config.json")).unwrap())
            .unwrap();
    assert_eq!(written["Config"]["RootFS"], "/opt/lunet/fex-rootfs");
    assert_eq!(written["Config"]["Multiblock"], "0", "stable preset");
    assert!(prepared.unpack.iter().any(|c| c.id == "fexfs"));
    drop(Lease::new(&game, "s1"));

    // box64 for this game: no FEX rootfs, no config, and the worker drops the FEX keys.
    store
        .save_game_config(
            GuestProfile::Steam,
            "570",
            &GameConfig {
                translator: TranslatorChoice::Box64,
                ..GameConfig::default()
            },
        )
        .unwrap();
    let prepared = prepare(&game, GpuTier::AdrenoA7xx, GuestProfile::Steam, "s2").unwrap();
    assert!(prepared.env.iter().all(|(k, _)| !k.starts_with("FEX_")));
    assert!(
        prepared
            .unpack
            .iter()
            .all(|c| c.id != "fexfs" && c.id != "fex")
    );
}

#[test]
fn pinned_wine_gets_the_lunet_wine_script() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS.iter() {
        install(&root, id, bytes);
    }
    // Without a pinned Wine there is no script and no LUNET_WINE*.
    let prepared = prepare(&spec(&root), GpuTier::AdrenoA7xx, GuestProfile::Steam, "s1").unwrap();
    assert!(
        prepared
            .env
            .iter()
            .all(|(k, _)| !k.starts_with("LUNET_WINE"))
    );
    assert!(prepared.binds.iter().all(|(_, g)| g != "/opt/lunet/bin"));

    drop(Lease::new(&spec(&root), "s1"));
    let (id, _, bytes, _) = WINE_PAYLOAD;
    install(&root, id, bytes);
    let prepared = prepare(&spec(&root), GpuTier::AdrenoA7xx, GuestProfile::Steam, "s2").unwrap();
    let env = |k: &str| {
        prepared
            .env
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(env("LUNET_WINE"), Some("/opt/lunet/wine/bin/wine"));
    assert_eq!(env("LUNET_WINE_DIR"), Some("/opt/lunet/wine"));
    assert_eq!(env("LUNET_WINE_SHIM"), Some("/opt/lunet/bin/lunet-wine"));
    let (host, _) = prepared
        .binds
        .iter()
        .find(|(_, g)| g == "/opt/lunet/bin")
        .unwrap();
    let script = fs::read_to_string(PathBuf::from(host).join("lunet-wine")).unwrap();
    assert!(script.contains("LUNET_WINE_DIR") && script.starts_with("#!/bin/sh"));
}

#[test]
fn wine_fonts_are_synced_only_for_a_pinned_wine() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS.iter() {
        install(&root, id, bytes);
    }
    let written = |prefix: &Path| {
        (
            prefix.join("user.reg").exists(),
            prefix.join(".lunet-fonts.json").exists(),
        )
    };
    // No Wine pinned: nothing is written into the prefix.
    let prepared = prepare(&spec(&root), GpuTier::AdrenoA7xx, GuestProfile::Steam, "s1").unwrap();
    assert_eq!(sync_prefix_fonts(&prepared), PrefixFonts::NoWine);
    assert_eq!(written(&prepared.prefix), (false, false));

    // The gate reads the prepared env (injected here), never the process env.
    let mut injected = prepared;
    injected.env.push((
        "LUNET_WINE".to_owned(),
        "/opt/lunet/wine/bin/wine".to_owned(),
    ));
    assert!(matches!(
        sync_prefix_fonts(&injected),
        PrefixFonts::Synced(FontSync::Updated { added }) if added > 0
    ));
    assert_eq!(written(&injected.prefix), (true, true));
    assert_eq!(
        sync_prefix_fonts(&injected),
        PrefixFonts::Synced(FontSync::Unchanged)
    );

    // A really pinned Wine takes the same path (same shared Steam prefix, already done).
    drop(Lease::new(&spec(&root), "s1"));
    let (id, _, bytes, _) = WINE_PAYLOAD;
    install(&root, id, bytes);
    let wine = prepare(&spec(&root), GpuTier::AdrenoA7xx, GuestProfile::Steam, "s2").unwrap();
    assert_eq!(wine.prefix, injected.prefix);
    assert_eq!(
        sync_prefix_fonts(&wine),
        PrefixFonts::Synced(FontSync::Unchanged)
    );
}

#[test]
fn wine_fonts_failure_is_a_short_reason_without_paths() {
    let root = scratch();
    for (id, _, bytes, _) in PAYLOADS.iter() {
        install(&root, id, bytes);
    }
    let mut prepared =
        prepare(&spec(&root), GpuTier::AdrenoA7xx, GuestProfile::Steam, "s1").unwrap();
    prepared.env.push((
        "LUNET_WINE".to_owned(),
        "/opt/lunet/wine/bin/wine".to_owned(),
    ));
    // A file where the prefix directory should be: the font step fails, the launch goes on.
    fs::create_dir_all(prepared.prefix.parent().unwrap()).unwrap();
    let _ = fs::remove_dir_all(&prepared.prefix);
    fs::write(&prepared.prefix, b"not a directory").unwrap();
    let PrefixFonts::Failed(reason) = sync_prefix_fonts(&prepared) else {
        panic!("expected a font sync failure");
    };
    assert!(reason.starts_with("io:"), "{reason}");
    assert!(
        !reason.contains('/')
            && !reason.contains('\\')
            && !reason.contains("lunet-guest-components"),
        "{reason}"
    );
}

#[test]
fn unpack_status_reports_whole_percent_changes_only() {
    use lunet_components::extract::Progress;
    let last = std::cell::Cell::new(None);
    let line = |done, total| unpack_status("dxvk", "2.4", Progress { done, total }, &last);
    assert_eq!(line(0, 400).as_deref(), Some("unpacking dxvk 2.4 0/400 0%"));
    assert_eq!(line(1, 400), None, "still 0 %");
    assert_eq!(line(4, 400).as_deref(), Some("unpacking dxvk 2.4 4/400 1%"));
    assert_eq!(
        line(400, 400).as_deref(),
        Some("unpacking dxvk 2.4 400/400 100%")
    );
    assert_eq!(line(400, 400), None);
    let fresh = std::cell::Cell::new(None);
    assert_eq!(
        unpack_status("e", "1", Progress { done: 0, total: 0 }, &fresh).as_deref(),
        Some("unpacking e 1 0/0 100%")
    );
    assert!(UNPACK_CANCELLED.contains("cancelled"));
}

#[test]
fn steam_compat_tool_only_with_pinned_wine_and_game_argv() {
    let steam = std::env::temp_dir().join(format!("lunet-core-steamcompat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&steam);
    std::fs::create_dir_all(&steam).unwrap();
    let none: Vec<(String, String)> = vec![("LUNET_WINE".into(), "relative/wine".into())];
    assert!(!super::install_steam_compat(&none, &steam).unwrap());
    assert!(!steam.join("compatibilitytools.d").exists());
    let pinned: Vec<(String, String)> =
        vec![("LUNET_WINE".into(), "/opt/lunet/wine/bin/wine".into())];
    assert_eq!(
        super::pinned_wine(&pinned),
        Some("/opt/lunet/wine/bin/wine")
    );
    assert!(super::install_steam_compat(&pinned, &steam).unwrap());
    assert!(lunet_components::steam_compat::is_current(&steam));
    let cloud = steam.join("compatibilitytools.d/proton-lunet/lunet-proton");
    assert_eq!(
        std::fs::read_to_string(&cloud).unwrap(),
        lunet_components::steam_compat::cloud_proton_script()
    );
    std::fs::write(&cloud, "other tool").unwrap();
    assert!(super::install_steam_compat(&pinned, &steam).unwrap());
    assert_eq!(std::fs::read_to_string(cloud).unwrap(), "other tool");
    assert!(lunet_components::steam_compat::is_current(&steam));

    assert_eq!(
        super::steam_game_args(Some("620")),
        vec!["steam://rungameid/620".to_owned()]
    );
    assert!(super::steam_game_args(Some("not-an-app")).is_empty());
    assert!(super::steam_game_args(None).is_empty());
    let _ = std::fs::remove_dir_all(&steam);
}

#[test]
fn steam_compat_mapping_first_launch_preserves_steam_choices_and_pending_intents() {
    use lunet_pc_runtime::steam_library::compat_mapping::{
        ApplyOutcome, CompatIntent, CompatPaths, backups, load_intents, record_intent,
    };

    let root = scratch();
    let steam = root.join("steam");
    let state = root.join("steam-compat");
    let paths = CompatPaths::new(&steam, &state);
    fs::create_dir_all(steam.join("config")).unwrap();
    let launch = || super::ensure_steam_compat_mapping(&steam, &root.join("rootfs"), &state, "lunet-wine");
    let game = r#""570" { "name" "proton_9" "priority" "250" }"#;
    let default = r#""0" { "name" "proton_experimental" "priority" "75" }"#;
    let config = format!(
        r#""InstallConfigStore" {{ "Software" {{ "Valve" {{ "Steam" {{
            "CompatToolMapping" {{
                {default}
                {game}
            }}
        }} }} }} }}"#
    );

    // A failed first attempt must not leave an automatic override for the next launch.
    fs::write(&paths.config, "invalid").unwrap();
    assert!(launch().is_err());
    assert!(load_intents(&paths).unwrap().is_empty());
    assert!(!state.join("default-compat-seeded").exists());
    fs::write(&paths.config, &config).unwrap();
    assert!(launch().unwrap().is_empty());
    assert_eq!(fs::read_to_string(&paths.config).unwrap(), config);
    assert!(backups(&paths).unwrap().is_empty());
    assert!(load_intents(&paths).unwrap().is_empty());
    assert!(state.join("default-compat-seeded").is_file());

    // A pending explicit choice has priority over automatic seeding.
    let pending = root.join("pending");
    let paths = CompatPaths::new(&steam, &pending);
    let intent = CompatIntent { app_id: 0, tool: "proton_11".into(), priority: 250 };
    record_intent(&paths, &intent).unwrap();
    fs::write(&paths.config, config.replace(default, "")).unwrap();
    let applied = super::ensure_steam_compat_mapping(&steam, &root.join("rootfs"), &pending, "lunet-wine").unwrap();
    assert_eq!(applied, vec![(0, ApplyOutcome::Written)]);
    assert_eq!(load_intents(&paths).unwrap(), vec![intent]);
    let after = fs::read_to_string(&paths.config).unwrap();
    assert!(after.contains("proton_11") && after.contains(game));
    assert!(!after.contains("lunet-wine"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn steam_compat_mapping_seeds_once_and_respects_user_changes() {
    use lunet_pc_runtime::steam_library::compat_mapping::ApplyOutcome;

    let root = scratch();
    let steam = root.join("steam");
    let rootfs = root.join("rootfs");
    let state = root.join("steam-compat");
    fs::create_dir_all(steam.join("config")).unwrap();
    fs::create_dir_all(&rootfs).unwrap();

    // Missing config.vdf: no-op and does not write seed marker yet.
    assert!(
        super::ensure_steam_compat_mapping(&steam, &rootfs, &state, "lunet-wine")
            .unwrap()
            .is_empty()
    );
    assert!(!state.join("default-compat-seeded").exists());

    // Once Steam creates config.vdf without CompatToolMapping, Lunet seeds 0 -> lunet-wine.
    let initial = "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"AutoUpdateWindowEnabled\"\t\t\"0\"\n\t\t\t}\n\t\t}\n\t}\n}\n";
    let cfg = steam.join("config/config.vdf");
    fs::write(&cfg, initial).unwrap();
    let first = super::ensure_steam_compat_mapping(&steam, &rootfs, &state, "lunet-wine").unwrap();
    assert_eq!(first, vec![(0, ApplyOutcome::Written)]);
    assert!(state.join("default-compat-seeded").is_file());
    let after = fs::read_to_string(&cfg).unwrap();
    assert!(after.contains("\"CompatToolMapping\""));
    assert!(after.contains("\"lunet-wine\""));

    // Second launch sees AlreadyApplied and touches nothing.
    let second = super::ensure_steam_compat_mapping(&steam, &rootfs, &state, "lunet-wine").unwrap();
    assert_eq!(second, vec![(0, ApplyOutcome::AlreadyApplied)]);

    // User manually switches default tool in Steam: Lunet detects UserChanged and stops
    // overwriting on subsequent launches.
    let user_edited = after.replace("\"lunet-wine\"", "\"proton_9\"");
    fs::write(&cfg, &user_edited).unwrap();
    let third = super::ensure_steam_compat_mapping(&steam, &rootfs, &state, "lunet-wine").unwrap();
    assert_eq!(third, vec![(0, ApplyOutcome::UserChanged)]);
    assert!(fs::read_to_string(&cfg).unwrap().contains("\"proton_9\""));

    let fourth = super::ensure_steam_compat_mapping(&steam, &rootfs, &state, "lunet-wine").unwrap();
    assert!(fourth.is_empty());
    assert!(fs::read_to_string(&cfg).unwrap().contains("\"proton_9\""));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn steam_play_upgrades_only_its_own_default_and_restores_the_original_config() {
    use lunet_pc_runtime::steam_library::compat_mapping::{
        ApplyOutcome, CompatPaths, FsWriter, effective_tool, inherits_managed_default, restore,
    };
    let root = scratch();
    let steam = root.join("steam");
    let state = root.join("steam-compat");
    let paths = CompatPaths::new(&steam, &state);
    fs::create_dir_all(steam.join("config")).unwrap();
    let config = r#""InstallConfigStore" { "Software" { "Valve" { "Steam" {
        "CompatToolMapping" { "666" { "name" "custom" "config" "test" "priority" "250" } }
    } } } }"#;
    fs::write(&paths.config, config).unwrap();
    let launch = |tool| super::ensure_steam_compat_mapping(&steam, &root, &state, tool).unwrap();
    let mobile = "proton-lunet-mobile-arm64";
    let valve = "proton_11-arm64";
    launch("lunet-wine");
    fs::write(state.join("default-compat-seeded"), "1\n").unwrap();
    assert_eq!(launch(valve), [(0, ApplyOutcome::Written)]);
    assert!(inherits_managed_default(&paths, 42, valve).unwrap());
    assert!(!inherits_managed_default(&paths, 666, valve).unwrap());
    assert_eq!(launch(mobile), [(0, ApplyOutcome::Written)]);
    for app in [0, 42, 12345678] {
        assert_eq!(effective_tool(&paths, app).unwrap().as_deref(), Some(mobile));
    }
    assert_eq!(effective_tool(&paths, 666).unwrap().as_deref(), Some("custom"));
    assert_eq!(launch(mobile), [(0, ApplyOutcome::AlreadyApplied)]);
    restore(&paths, Some(&[0]), 100, &|| false, &FsWriter).unwrap();
    assert_eq!(fs::read_to_string(&paths.config).unwrap(), config);
    assert!(launch(mobile).is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn vkcube_program_follows_the_rootfs_wsi_build() {
    let default = || {
        vec![
            "/usr/bin/vkcube".to_owned(),
            "--wsi".into(),
            "wayland".into(),
        ]
    };
    let m1 = scratch();
    fs::create_dir_all(m1.join("usr/bin")).unwrap();
    fs::write(m1.join("usr/bin/vkcube"), b"").unwrap();
    assert_eq!(vkcube_program(&m1, default()), default());

    let ubuntu = scratch();
    fs::create_dir_all(ubuntu.join("usr/bin")).unwrap();
    fs::write(ubuntu.join("usr/bin/vkcube"), b"").unwrap();
    fs::write(ubuntu.join("usr/bin/vkcube-wayland"), b"").unwrap();
    assert_eq!(
        vkcube_program(&ubuntu, default()),
        vec!["/usr/bin/vkcube-wayland".to_owned()]
    );

    let custom = vec!["/usr/bin/vkcube".to_owned(), "--c".into(), "3".into()];
    assert_eq!(vkcube_program(&ubuntu, custom.clone()), custom);
    let _ = fs::remove_dir_all(m1);
    let _ = fs::remove_dir_all(ubuntu);
}

#[test]
fn panvk_bc_auto_is_only_set_for_a_lunet_default() {
    for explicit in [None, Some("lowmem"), Some("exact"), Some("")] {
        let mut env = vec![("LUNET_WINE".into(), "/opt/lunet/wine/bin/wine".into())];
        if let Some(value) = explicit {
            env.push(("PANVK_BC_MODE".into(), value.into()));
        }
        super::tuning::apply(
            &mut env,
            GpuTier::Mali,
            &X86Translator::Box64,
            None,
            &[],
            None,
            |_| false,
        );
        let get = |name| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("PANVK_BC_MODE"), Some(explicit.unwrap_or("lowmem")));
        assert_eq!(get("LUNET_PANVK_BC_AUTO"), explicit.is_none().then_some("1"));
    }
}

const PHONE_CPUS: [(u32, u64); 8] = [
    (0, 1_800_000),
    (1, 1_800_000),
    (2, 1_800_000),
    (3, 1_800_000),
    (4, 2_850_000),
    (5, 2_850_000),
    (6, 2_850_000),
    (7, 3_050_000),
];

fn fex_translator() -> X86Translator {
    X86Translator::Fex {
        interpreter: "/opt/lunet/x86/bin/FEXInterpreter".to_owned(),
    }
}

fn get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

#[test]
fn automatic_wine_affinity_obeys_the_game_profile_and_explicit_overrides() {
    let launch = |affinity, mask: Option<&str>| {
        let game = GameConfig {
            perf_profile: PerfProfile::Battery,
            cpu_affinity: affinity,
            ..GameConfig::default()
        };
        let mut env = vec![("LUNET_WINE".to_owned(), "/opt/wine".to_owned())];
        if let Some(mask) = mask {
            env.push(("LUNET_WINE_CPU_MASK".into(), mask.into()));
        }
        super::tuning::apply(
            &mut env,
            GpuTier::AdrenoA8xx,
            &fex_translator(),
            Some(&game),
            &PHONE_CPUS,
            None,
            |_| false,
        );
        env
    };
    let battery = launch(CpuAffinityMode::Auto, None);
    assert_eq!(get(&battery, "WINE_CPU_TOPOLOGY"), Some("3:4,5,6"));
    assert_eq!(get(&battery, "LUNET_WINE_CPU_MASK"), Some("0x70"));
    let performance = launch(CpuAffinityMode::PerformanceCores, None);
    assert_eq!(get(&performance, "WINE_CPU_TOPOLOGY"), Some("4:4,5,6,7"));
    assert_eq!(get(&performance, "LUNET_WINE_CPU_MASK"), Some("0xf0"));
    assert_eq!(get(&performance, "LUNET_WINE_AUTO_TOPOLOGY"), None);
    let manual = launch(CpuAffinityMode::Auto, Some("0x83"));
    assert_eq!(get(&manual, "LUNET_WINE_CPU_MASK"), Some("0x83"));
    assert_eq!(get(&manual, "WINE_CPU_TOPOLOGY"), None);
    assert_eq!(get(&manual, "LUNET_WINE_AUTO_TOPOLOGY"), None);
}

#[test]
fn mali_wine_and_fex_defaults_follow_the_selected_cores() {
    let mut mali_env = vec![(
        "LUNET_WINE".to_owned(),
        "/opt/lunet/wine/bin/wine".to_owned(),
    )];
    super::tuning::apply(
        &mut mali_env,
        GpuTier::Mali,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        None,
        |_| false,
    );
    assert_eq!(get(&mali_env, "MESA_SHADER_CACHE_MAX_SIZE"), Some("2G"));
    assert_eq!(get(&mali_env, "PANVK_KBASE_DMA_HEAP"), None);
    assert_eq!(get(&mali_env, "TU_DEBUG"), None, "Mali must not receive TU_DEBUG");
    assert_eq!(get(&mali_env, "WINE_CPU_TOPOLOGY"), Some("4:4,5,6,7"));
    assert_eq!(get(&mali_env, "LUNET_WINE_AUTO_TOPOLOGY"), Some("4:4,5,6,7"));
    let mut manual = vec![
        ("LUNET_WINE".to_owned(), "/opt/lunet/wine/bin/wine".to_owned()),
        ("WINE_CPU_TOPOLOGY".to_owned(), "4:4,5,6,7".to_owned()),
    ];
    super::tuning::apply(
        &mut manual,
        GpuTier::Mali,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        None,
        |_| false,
    );
    assert_eq!(get(&manual, "LUNET_WINE_AUTO_TOPOLOGY"), None);
    assert_eq!(get(&manual, "LUNET_WINE_CPU_MASK"), None);
    assert_eq!(get(&manual, "WINE_CPU_TOPOLOGY"), Some("4:4,5,6,7"));
    assert_eq!(get(&mali_env, "LUNET_WINE_CPU_MASK"), Some("0xf0"));
    assert_eq!(get(&mali_env, "WINEDEBUG"), Some("-all"));
    assert_eq!(get(&mali_env, "WINE_LARGE_ADDRESS_AWARE"), Some("1"));
    assert_eq!(get(&mali_env, "LUNET_EAC_OFFLINE"), Some("1"));
    assert_eq!(get(&mali_env, "VKD3D_SHADER_DEBUG"), Some("none"));
    assert_eq!(get(&mali_env, "VKD3D_FEATURE_LEVEL"), Some("12_0"));
    assert_eq!(get(&mali_env, "PANVK_KBASE_EVICTABLE"), Some("1"));
    assert_eq!(get(&mali_env, "FEX_MULTIBLOCK"), Some("1"));
    assert_eq!(get(&mali_env, "FEX_MAXINST"), Some("5000"));
    assert_eq!(get(&mali_env, "FEX_VECTORTSOENABLED"), Some("0"));
    assert_eq!(get(&mali_env, "FEX_MEMCPYSETTSOENABLED"), Some("0"));
    assert_eq!(get(&mali_env, "FEX_HALFBARRIERTSOENABLED"), Some("0"));
    assert_eq!(get(&mali_env, "FEX_VOLATILEMETADATA"), Some("1"));
    assert_eq!(get(&mali_env, "FEX_MONOHACKS"), Some("1"));
    assert_eq!(get(&mali_env, "FEX_DYNAMICL1CACHE"), Some("0"));
    assert_eq!(get(&mali_env, "FEX_HIDEHYBRID"), Some("1"));
    assert_eq!(get(&mali_env, "FEX_DISABLETELEMETRY"), Some("1"));
    assert_eq!(get(&mali_env, "DXVK_LOG_PATH"), Some("none"));
    let dxvk_cfg = get(&mali_env, "DXVK_CONFIG").expect("DXVK_CONFIG must be injected");
    assert!(dxvk_cfg.contains("dxvk.numCompilerThreads = 2"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxvk.numShaderCompilerThreads = 2"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxvk.allowFse = False"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxvk.enableGraphicsPipelineLibrary = Auto"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxgi.maxFrameLatency = 3"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("d3d11.relaxedBarriers = True"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("d3d11.relaxedGraphicsBarriers = True"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxgi.syncInterval = 0"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxvk.enableImplicitResolves = True"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxvk.enableUnifiedImageLayouts = True"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxvk.latencySleep = False"), "{dxvk_cfg}");
    assert!(
        !dxvk_cfg.contains("d3d11.cachedDynamicResources"),
        "cachedDynamicResources must not be injected by default: {dxvk_cfg}"
    );
    assert!(
        !dxvk_cfg.contains("dxvk.tilerMode"),
        "dxvk.tilerMode must stay on DXVK Auto default: {dxvk_cfg}"
    );
}

#[test]
fn dxvk_defaults_preserve_custom_keys_and_skip_mobile_flags_on_other_gpus() {
    let mut custom_dxvk = vec![
        ("LUNET_DXVK_DIR".to_owned(), "/opt/lunet/dxvk".to_owned()),
        (
            "DXVK_CONFIG".to_owned(),
            "dxvk.numCompilerThreads = 3; dxgi.maxFrameLatency = 1; d3d11.relaxedBarriers = False; dxgi.syncInterval = 1"
                .to_owned(),
        ),
    ];
    super::tuning::apply(
        &mut custom_dxvk,
        GpuTier::Mali,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        None,
        |_| false,
    );
    let merged = get(&custom_dxvk, "DXVK_CONFIG").unwrap();
    assert!(merged.contains("dxvk.numCompilerThreads = 3"), "{merged}");
    assert!(!merged.contains("dxvk.numCompilerThreads = 2"), "{merged}");
    assert!(merged.contains("dxgi.maxFrameLatency = 1"), "{merged}");
    assert!(!merged.contains("dxgi.maxFrameLatency = 3"), "{merged}");
    assert!(merged.contains("d3d11.relaxedBarriers = False"), "{merged}");
    assert!(!merged.contains("d3d11.relaxedBarriers = True"), "{merged}");
    assert!(merged.contains("dxgi.syncInterval = 1"), "{merged}");
    assert!(!merged.contains("dxgi.syncInterval = 0"), "{merged}");
    assert!(merged.contains("dxvk.allowFse = False"), "{merged}");
    assert!(merged.contains("dxvk.enableImplicitResolves = True"), "{merged}");
    assert!(merged.contains("dxvk.enableUnifiedImageLayouts = True"), "{merged}");
    assert!(merged.contains("dxvk.latencySleep = False"), "{merged}");

    // Non-mobile GPU tiers keep maxFrameLatency = 3 without injecting mobile TBDR-only knobs.
    let mut other_dxvk = vec![("LUNET_DXVK_DIR".to_owned(), "/opt/lunet/dxvk".to_owned())];
    super::tuning::apply(
        &mut other_dxvk,
        GpuTier::Other,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        None,
        |_| false,
    );
    let other_cfg = get(&other_dxvk, "DXVK_CONFIG").unwrap();
    assert!(other_cfg.contains("dxgi.maxFrameLatency = 3"), "{other_cfg}");
    assert!(!other_cfg.contains("d3d11.relaxedBarriers"), "{other_cfg}");
    assert!(!other_cfg.contains("dxgi.syncInterval"), "{other_cfg}");
}

#[test]
fn turnip_sysmem_and_cache_size_follow_the_gpu_tier_and_overrides() {
    for (tier, cache, debug) in [
        (GpuTier::AdrenoA6xx, "1G", Some("sysmem")),
        (GpuTier::AdrenoA7xx, "2G", Some("sysmem")),
        (GpuTier::AdrenoA8xx, "2G", None),
        (GpuTier::Other, "1G", None),
    ] {
        let mut env = vec![];
        super::tuning::apply(
            &mut env,
            tier,
            &X86Translator::Box64,
            None,
            &PHONE_CPUS,
            None,
            |_| false,
        );
        assert_eq!(get(&env, "TU_DEBUG"), debug);
        assert_eq!(get(&env, "MESA_SHADER_CACHE_MAX_SIZE"), Some(cache));
        assert!(!env.iter().any(|(key, _)| key.starts_with("FEX_")));
        let mut custom = vec![
            ("TU_DEBUG".to_owned(), "gmem".to_owned()),
            ("MESA_SHADER_CACHE_MAX_SIZE".to_owned(), "512M".to_owned()),
        ];
        super::tuning::apply(
            &mut custom,
            tier,
            &X86Translator::Box64,
            None,
            &PHONE_CPUS,
            None,
            |_| false,
        );
        assert_eq!(get(&custom, "TU_DEBUG"), Some("gmem"));
        assert_eq!(get(&custom, "MESA_SHADER_CACHE_MAX_SIZE"), Some("512M"));
    }
}

#[test]
fn per_game_turnip_and_translator_settings_override_defaults() {
    let opt_out = GameConfig {
        turnip_sysmem: Some(false),
        cpu_affinity: CpuAffinityMode::AllCores,
        preset: TranslatorPreset::Stable,
        ..GameConfig::default()
    };
    let mut a7_opt_out = vec![
        ("LUNET_WINE".to_owned(), "/opt/lunet/wine/bin/wine".to_owned()),
        ("WINEDEBUG".to_owned(), "+loaddll".to_owned()),
    ];
    super::tuning::apply(
        &mut a7_opt_out,
        GpuTier::AdrenoA7xx,
        &fex_translator(),
        Some(&opt_out),
        &PHONE_CPUS,
        None,
        |_| false,
    );
    assert_eq!(get(&a7_opt_out, "TU_DEBUG"), None);
    assert_eq!(get(&a7_opt_out, "WINE_CPU_TOPOLOGY"), None, "AllCores skips pinning");
    assert_eq!(get(&a7_opt_out, "LUNET_WINE_AUTO_TOPOLOGY"), None);
    assert_eq!(get(&a7_opt_out, "WINEDEBUG"), Some("+loaddll"), "user WINEDEBUG must win");
    assert_eq!(get(&a7_opt_out, "FEX_MULTIBLOCK"), None, "Stable preset skips Default FEX defaults");
}

#[test]
fn homogeneous_cores_do_not_request_fex_hybrid_masking() {
    let homogeneous: Vec<(u32, u64)> = (0..8).map(|cpu| (cpu, 3_000_000)).collect();
    let mut homo_env = vec![];
    super::tuning::apply(
        &mut homo_env,
        GpuTier::Mali,
        &fex_translator(),
        None,
        &homogeneous,
        None,
        |_| false,
    );
    assert_eq!(get(&homo_env, "FEX_HIDEHYBRID"), None);
}

#[test]
fn mali_memory_defaults_scope_driver_limits_to_the_selected_runtime() {
    let mut ram_env = vec![
        ("LUNET_WINE".to_owned(), "/opt/lunet/wine/bin/wine".to_owned()),
        ("DXVK_CONFIG".to_owned(), "dxgi.maxDeviceMemory = 3072".to_owned()),
    ];
    super::tuning::apply(
        &mut ram_env,
        GpuTier::Mali,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        Some(12_288),
        |path| path == "/dev/dma_heap/system-uncached",
    );
    let ram_dxvk = get(&ram_env, "DXVK_CONFIG").unwrap();
    assert!(ram_dxvk.contains("dxgi.maxDeviceMemory = 3072"), "{ram_dxvk}");
    assert!(!ram_dxvk.contains("dxgi.maxDeviceMemory = 4096"), "{ram_dxvk}");
    assert!(ram_dxvk.contains("dxgi.maxSharedMemory = 4096"), "{ram_dxvk}");
    assert!(ram_dxvk.contains("d3d9.maxAvailableMemory = 4096"), "{ram_dxvk}");
    assert_eq!(
        get(&ram_env, "VKD3D_CONFIG"),
        Some("no_upload_hvv,no_gpu_upload_heap,recycle_command_pools,small_vram_rebar,nodxr")
    );
    assert_eq!(get(&ram_env, "VKD3D_FEATURE_LEVEL"), Some("12_0"));
    assert_eq!(get(&ram_env, "VKD3D_WORKER_THREAD_COUNT"), Some("2"));
    assert_eq!(get(&ram_env, "MALLOC_ARENA_MAX"), Some("2"));
    assert_eq!(get(&ram_env, "MALLOC_MMAP_THRESHOLD_"), Some("131072"));
    assert_eq!(get(&ram_env, "MALLOC_TRIM_THRESHOLD_"), Some("131072"));
    assert_eq!(get(&ram_env, "PANVK_WSI_SW_CACHED"), Some("1"));
    assert_eq!(get(&ram_env, "PANVK_KBASE_EVICTABLE"), Some("1"));
    assert_eq!(
        get(&ram_env, "PANVK_KBASE_DMA_HEAP"),
        Some("/dev/dma_heap/system-uncached")
    );
    assert_eq!(get(&ram_env, "PANVK_BC_MODE"), Some("lowmem"));
    assert_eq!(get(&ram_env, "PANVK_BC_AFRC"), Some("16"));
    assert_eq!(get(&ram_env, "PANVK_BC_BC6H"), Some("astc_sf"));
    assert_eq!(get(&ram_env, "LUNET_VK_BC_LOWMEM_ALIAS"), Some("2"));
    // Leave the growth ceiling to kbase: the RACCOIN title screen exhausts 48 chunks.
    assert_eq!(get(&ram_env, "PANVK_KBASE_HEAP_CHUNKS"), Some("2"));
    assert_eq!(get(&ram_env, "PANVK_KBASE_HEAP_SLOTS"), Some("3"));
    assert_eq!(get(&ram_env, "PANVK_KBASE_HEAP_TERM_MAX"), Some("0"));
    assert_eq!(get(&ram_env, "PANVK_CMD_POOL_AUTOTRIM"), Some("1"));
    assert_eq!(get(&ram_env, "PANVK_CMD_POOL_AUTOTRIM_WINDOW"), Some("0"));
    assert_eq!(get(&ram_env, "PANVK_TLS_SPARSE"), Some("1"));
    assert_eq!(get(&ram_env, "PANVK_MEM_BUDGET"), Some("honest"));
    assert_eq!(get(&ram_env, "PANVK_MEM_BUDGET_PRESSURE"), Some("1"));
    assert_eq!(get(&ram_env, "PANVK_MEM_BUDGET_RESERVE_MB"), Some("4608"));
    assert_eq!(get(&ram_env, "PANVK_MEM_BUDGET_HEADROOM_MB"), Some("0"));
    assert_eq!(get(&ram_env, "LUNET_VK_DMAHEAP_MIN_MB"), Some("16"));
    assert_eq!(get(&ram_env, "LUNET_VK_DMAHEAP_MAX_MB"), Some("2250"));
    // Steam supplies its own Proton. Only the driver defaults apply at session start.
    let mut steam_mali_env = vec![];
    super::tuning::apply(
        &mut steam_mali_env,
        GpuTier::Mali,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        Some(12_288),
        |path| path == "/dev/dma_heap/system-uncached",
    );
    assert_eq!(get(&steam_mali_env, "PANVK_WSI_SW_CACHED"), Some("1"));
    assert_eq!(
        get(&steam_mali_env, "PANVK_KBASE_DMA_HEAP"),
        Some("/dev/dma_heap/system-uncached")
    );
    assert_eq!(get(&steam_mali_env, "VKD3D_CONFIG"), None);
    assert_eq!(get(&steam_mali_env, "PANVK_KBASE_HEAP_CHUNKS"), None);
    // Limit DXGI reporting while leaving the physical Vulkan heap intact.
    assert_eq!(get(&ram_env, "LUNET_VK_MAX_VRAM_MB"), None);

    // Explicit opt-in LUNET_VK_MAX_VRAM_MB is preserved without clobbering.
    let mut custom_vk_vram_env = vec![
        ("LUNET_WINE".to_owned(), "/opt/lunet/wine/bin/wine".to_owned()),
        ("LUNET_VK_MAX_VRAM_MB".to_owned(), "1536".to_owned()),
        ("PANVK_KBASE_HEAP_CHUNKS".to_owned(), "2,48".to_owned()),
        ("PANVK_KBASE_DMA_HEAP".to_owned(), "/dev/dma_heap/system".to_owned()),
    ];
    super::tuning::apply(
        &mut custom_vk_vram_env,
        GpuTier::Mali,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        Some(12_288),
        |_| panic!("unexpected DMA heap probe"),
    );
    assert_eq!(get(&custom_vk_vram_env, "LUNET_VK_MAX_VRAM_MB"), Some("1536"));
    assert_eq!(get(&custom_vk_vram_env, "PANVK_KBASE_HEAP_CHUNKS"), Some("2,48"));
    assert_eq!(get(&custom_vk_vram_env, "PANVK_KBASE_DMA_HEAP"), Some("/dev/dma_heap/system"));

    let mut adreno_ram_env = vec![("LUNET_WINE".to_owned(), "/opt/lunet/wine/bin/wine".to_owned())];
    super::tuning::apply(
        &mut adreno_ram_env,
        GpuTier::AdrenoA7xx,
        &fex_translator(),
        None,
        &PHONE_CPUS,
        Some(12_288),
        |_| panic!("unexpected DMA heap probe"),
    );
    assert_eq!(get(&adreno_ram_env, "LUNET_VK_MAX_VRAM_MB"), None);
    assert_eq!(get(&adreno_ram_env, "VKD3D_CONFIG"), Some("no_upload_hvv"));
    assert_eq!(get(&adreno_ram_env, "VKD3D_WORKER_THREAD_COUNT"), Some("2"));
    assert_eq!(get(&adreno_ram_env, "PANVK_KBASE_EVICTABLE"), None);
    assert_eq!(get(&adreno_ram_env, "PANVK_KBASE_DMA_HEAP"), None);
    assert_eq!(get(&adreno_ram_env, "PANVK_KBASE_HEAP_CHUNKS"), None);
}

#[test]
fn dxgi_tightening_respects_explicit_and_already_lower_budgets() {
    let mut vb_env = vec![(
        "DXVK_CONFIG".to_owned(),
        "d3d11.relaxedBarriers = True; dxgi.maxDeviceMemory = 3840; dxgi.maxSharedMemory = 3840; dxvk.shaderCompilationMethod = dyasync".to_owned(),
    )];
    super::tighten_dxvk_vram_for_vk_bridge(&mut vb_env, 11_444, false);
    let vb_dxvk = get(&vb_env, "DXVK_CONFIG").unwrap();
    assert!(vb_dxvk.contains("d3d11.relaxedBarriers = True"), "{vb_dxvk}");
    assert!(vb_dxvk.contains("dxvk.shaderCompilationMethod = dyasync"), "{vb_dxvk}");
    assert!(vb_dxvk.contains("dxgi.maxDeviceMemory = 768"), "{vb_dxvk}");
    assert!(vb_dxvk.contains("dxgi.maxSharedMemory = 512"), "{vb_dxvk}");
    assert!(vb_dxvk.contains("d3d9.maxAvailableMemory = 768"), "{vb_dxvk}");

    let mut explicit_env = vec![(
        "DXVK_CONFIG".to_owned(),
        "dxgi.maxDeviceMemory = 4096".to_owned(),
    )];
    super::tighten_dxvk_vram_for_vk_bridge(&mut explicit_env, 11_444, true);
    assert_eq!(get(&explicit_env, "DXVK_CONFIG"), Some("dxgi.maxDeviceMemory = 4096"));

    let mut lower_env = vec![(
        "DXVK_CONFIG".to_owned(),
        "dxgi.maxDeviceMemory = 512; dxgi.maxSharedMemory = 256".to_owned(),
    )];
    super::tighten_dxvk_vram_for_vk_bridge(&mut lower_env, 11_444, false);
    let lower_dxvk = get(&lower_env, "DXVK_CONFIG").unwrap();
    assert!(lower_dxvk.contains("dxgi.maxDeviceMemory = 512"), "{lower_dxvk}");
    assert!(lower_dxvk.contains("dxgi.maxSharedMemory = 256"), "{lower_dxvk}");

    let mut panvk_env = vec![(
        "DXVK_CONFIG".to_owned(),
        "dxgi.maxDeviceMemory = 3840; dxgi.maxSharedMemory = 3840".to_owned(),
    )];
    super::tighten_dxvk_vram_for_mali_panvk(&mut panvk_env, 11_444, false);
    let panvk_dxvk = get(&panvk_env, "DXVK_CONFIG").unwrap();
    assert!(panvk_dxvk.contains("dxgi.maxDeviceMemory = 1536"), "{panvk_dxvk}");
    assert!(panvk_dxvk.contains("dxgi.maxSharedMemory = 1024"), "{panvk_dxvk}");
    assert!(panvk_dxvk.contains("d3d9.maxAvailableMemory = 1536"), "{panvk_dxvk}");
}

fn native_dxgi_env() -> Vec<(String, String)> {
    let mut env = vec![
        ("LUNET_DXVK_DIR".into(), "/opt/lunet/dxvk".into()),
        ("LUNET_VKD3D_DIR".into(), "/opt/lunet/vkd3d".into()),
    ];
    super::tuning::apply(
        &mut env, GpuTier::Mali, &X86Translator::Box64, None, &[], Some(11_444),
        |_| false,
    );
    env
}

#[test]
fn native_panvk_direct_budget_follows_the_executable_and_api_choice() {
    use super::{DxgiTarget, apply_native_panvk_dxgi_budget};
    use crate::local_app::{LocalApp, LocalRoot};

    let root = scratch();
    // A PE32+ .idata section at RVA 0x1000, file offset 0x200, with one DLL import.
    let mut pe = [0u8; 0x400];
    pe[..2].copy_from_slice(b"MZ");
    pe[0x3c] = 0x80;
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x86] = 1;
    pe[0x94] = 240;
    pe[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    pe[0x104] = 16;
    pe[0x110..0x114].copy_from_slice(&0x1000u32.to_le_bytes());
    pe[0x194..0x198].copy_from_slice(&0x1000u32.to_le_bytes());
    pe[0x198..0x19c].copy_from_slice(&0x200u32.to_le_bytes());
    pe[0x19c..0x1a0].copy_from_slice(&0x200u32.to_le_bytes());
    pe[0x20c..0x210].copy_from_slice(&0x1040u32.to_le_bytes());
    for dll in ["d3d12", "d3d11"] {
        pe[0x240..0x249].copy_from_slice(format!("{dll}.dll").as_bytes());
        fs::write(root.join(format!("{dll}.exe")), pe).unwrap();
    }
    let mut app = LocalApp {
        game_id: "2622380".into(),
        host_dir: root.to_string_lossy().into_owned(),
        exe: "d3d12.exe".into(),
        args: vec![],
        arch: None,
        root: LocalRoot::SteamLibrary,
    };
    let defaults = native_dxgi_env();
    let run = |app: &LocalApp| {
        let mut env = defaults.clone();
        apply_native_panvk_dxgi_budget(&mut env, GpuTier::Mali, DxgiTarget::Wine(app), false, 11_444);
        env
    };
    let narrowed = run(&app);
    let config = &narrowed.iter().find(|(k, _)| k == "DXVK_CONFIG").unwrap().1;
    assert!(config.contains("dxgi.maxDeviceMemory = 1536"), "{config}");
    assert!(config.contains("dxgi.maxSharedMemory = 1024"), "{config}");
    assert!(config.contains("dxgi.maxFrameLatency = 3"), "{config}");
    let releases = |env: &[(String, String)]| env.iter().any(|(key, value)| {
        key == "LUNET_VK_RELEASE_COMMAND_POOLS" && value == "1"
    });
    assert!(releases(&narrowed));
    app.root = LocalRoot::Imported;
    assert!(!releases(&run(&app)));
    app.root = LocalRoot::SteamLibrary;
    let mut manual = defaults.clone();
    manual.push(("PANVK_CMD_POOL_TRIM".into(), "0".into()));
    assert!(apply_native_panvk_dxgi_budget(&mut manual, GpuTier::Mali, DxgiTarget::Wine(&app), true, 11_444));
    assert!(!releases(&manual));
    app.args.push("-DX11".into());
    assert_eq!(run(&app), defaults);
    app.args.clear();
    app.exe = "d3d11.exe".into();
    assert_eq!(run(&app), defaults);
    app.args.push("-dx12".into());
    assert_eq!(run(&app), narrowed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_panvk_steam_budget_is_scoped_to_the_requested_game_and_automatic_settings() {
    use super::{DxgiTarget, apply_native_panvk_dxgi_budget};
    let root = scratch();
    let apps = root.join("steamapps");
    for id in ["101", "102"] {
        fs::create_dir_all(apps.join("common").join(id)).unwrap();
        fs::write(
            apps.join(format!("appmanifest_{id}.acf")),
            format!(r#""AppState" {{ "appid" "{id}" "installdir" "{id}" "StateFlags" "4" }}"#),
        ).unwrap();
    }
    fs::write(apps.join("common/101/D3D12Core.dll"), b"").unwrap();
    let run = |mut env: Vec<(String, String)>, tier, app_id, explicit| {
        let target = DxgiTarget::Steam { root: &root, app_id };
        let detected = apply_native_panvk_dxgi_budget(&mut env, tier, target, explicit, 11_444);
        (detected, env)
    };
    let defaults = native_dxgi_env();
    let (detected, tuned) = run(defaults.clone(), GpuTier::Mali, "101", false);
    assert!(detected);
    assert_ne!(tuned, defaults);
    assert_eq!(run(defaults.clone(), GpuTier::Mali, "102", false), (false, defaults.clone()));
    assert_eq!(run(defaults.clone(), GpuTier::AdrenoA7xx, "101", false), (false, defaults.clone()));
    assert_eq!(run(defaults.clone(), GpuTier::Mali, "101", true), (true, defaults.clone()));
    for (key, value) in [("LUNET_VK_BRIDGE", "1"), ("LUNET_DXVK_DIR", ""), ("LUNET_VKD3D_DIR", "")] {
        let mut env = defaults.clone();
        env.push((key.into(), value.into()));
        assert_eq!(run(env.clone(), GpuTier::Mali, "101", false), (false, env));
    }
    fs::remove_dir_all(root).unwrap();
}
