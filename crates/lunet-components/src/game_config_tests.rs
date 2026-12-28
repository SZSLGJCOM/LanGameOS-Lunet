//! Per-game overrides: storage, validation, pinning and translator presets.

use std::collections::BTreeMap;

use crate::error::ComponentError;
use crate::game_config::{
    DisplayMode, GameConfig, Translator, TranslatorChoice, TranslatorPreset, merge_dxvk_config,
    session_prefix_dir,
};
use crate::manifest::Slot;
use crate::session::{GuestProfile, guest_injection};
use crate::session_tests::full_store;
use crate::store::Store;
use crate::tests::scratch;
use crate::tier::GpuTier;

fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

#[test]
fn merge_dxvk_config_preserves_user_overrides_and_adds_defaults() {
    let defaults = [
        ("dxvk.numCompilerThreads", "4"),
        ("dxvk.allowFse", "False"),
        ("dxvk.enableGraphicsPipelineLibrary", "Auto"),
    ];
    assert_eq!(
        merge_dxvk_config(None, &defaults),
        "dxvk.numCompilerThreads = 4; dxvk.allowFse = False; dxvk.enableGraphicsPipelineLibrary = Auto"
    );
    let merged = merge_dxvk_config(
        Some("dxvk.numCompilerThreads = 2; dxgi.maxFrameRate = 60"),
        &defaults,
    );
    assert!(merged.contains("dxvk.numCompilerThreads = 2"));
    assert!(!merged.contains("dxvk.numCompilerThreads = 4"));
    assert!(merged.contains("dxgi.maxFrameRate = 60"));
    assert!(merged.contains("dxvk.allowFse = False"));
    assert!(merged.contains("dxvk.enableGraphicsPipelineLibrary = Auto"));
}

#[test]
fn dxvk_defaults_are_case_insensitive_and_idempotent_across_launch_layers() {
    let user = " ; DXGI.MaxFrameRate=60; custom option; dxgi.MaxFrameRate = 45;  ";
    let defaults = [
        ("dxgi.maxFrameRate", "30"),
        ("dxvk.allowFse", "False"),
        ("DXVK.ALLOWFSE", "True"),
    ];
    let merged = merge_dxvk_config(Some(user), &defaults);
    assert_eq!(
        merged,
        "DXGI.MaxFrameRate=60; custom option; dxgi.MaxFrameRate = 45; dxvk.allowFse = False"
    );
    assert_eq!(merge_dxvk_config(Some(&merged), &defaults), merged);
}

#[test]
fn display_mode_preserves_legacy_sizes_and_round_trips_per_game() {
    let mut config: GameConfig = serde_json::from_str(r#"{"resolution":"1024x768"}"#).unwrap();
    assert_eq!(config.effective_display_mode(), DisplayMode::Fit);
    assert_eq!(GameConfig::default().effective_display_mode(), DisplayMode::Smart);
    assert!(serde_json::from_str::<GameConfig>(r#"{"displayMode":"zoom"}"#).is_err());

    let root = scratch();
    let store = Store::open(&root).unwrap();
    for (name, mode) in [
        ("smart", DisplayMode::Smart),
        ("fit", DisplayMode::Fit),
        ("crop", DisplayMode::Crop),
        ("stretch", DisplayMode::Stretch),
    ] {
        config.display_mode = Some(mode);
        store.save_game_config(GuestProfile::Steam, "570", &config).unwrap();
        let loaded = store.game_config(GuestProfile::Steam, "570").unwrap().unwrap();
        assert_eq!(loaded, config);
        assert_eq!(serde_json::to_value(&loaded).unwrap()["displayMode"], name);
        assert_eq!(store.game_config(GuestProfile::Steam, "571").unwrap(), None);
    }
}

#[test]
fn warmup_requires_a_per_game_opt_in() {
    let normal = GameConfig::default();
    assert!(!normal.env_for(None).iter().any(|(k, _)| k == "LUNET_SHADER_WARMUP"));
    assert!(serde_json::to_value(&normal).unwrap().get("shaderWarmup").is_none());
    let warm: GameConfig = serde_json::from_str(r#"{"shaderWarmup":true}"#).unwrap();
    assert!(warm.env_for(None).contains(&("LUNET_SHADER_WARMUP".to_owned(), "1".to_owned())));
}

#[test]
fn game_config_is_stored_validated_and_removed() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), None);

    let config = GameConfig {
        translator: TranslatorChoice::Fex,
        preset: TranslatorPreset::Performance,
        components: [(Slot::VulkanDriver, "turnip-b".to_owned())].into(),
        vkd3d: false,
        separate_prefix: true,
        env: env(&[("DXVK_HUD", "fps"), ("FEX_TSOENABLED", "1")]),
        ..GameConfig::default()
    };
    store.save_game_config(GuestProfile::Steam, "570", &config).unwrap();
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), Some(config.clone()));
    // A Steam AppID has one record for the Steam client and the direct launch (vkcube session);
    // other ids stay per session type (steam_app_config_tests).
    assert_eq!(store.game_config(GuestProfile::Vkcube, "570").unwrap(), Some(config));
    // Defaults are not written, so an empty config is `{}` and parses back to the defaults.
    store.save_game_config(GuestProfile::Steam, "730", &GameConfig::default()).unwrap();
    assert_eq!(std::fs::read_to_string(root.join("games/steam/730.json")).unwrap().trim(), "{}");

    let rejected = |config: GameConfig, profile: GuestProfile| {
        let err = store.save_game_config(profile, "570", &config).unwrap_err();
        assert!(matches!(err, ComponentError::InvalidGameConfig(_)), "{err:?}");
        assert!(err.to_string().starts_with("游戏配置无效"));
    };
    for key in ["WINEPREFIX", "WINEDLLOVERRIDES", "VK_ICD_FILENAMES", "LD_PRELOAD", "LUNET_X86_EMULATOR", "PROOT_NO_SECCOMP", "1ABC", "A-B", ""] {
        rejected(GameConfig { env: env(&[(key, "1")]), ..GameConfig::default() }, GuestProfile::Steam);
    }
    for value in ["a\nb", "a\0b", &"x".repeat(1025)] {
        rejected(GameConfig { env: env(&[("DXVK_HUD", value)]), ..GameConfig::default() }, GuestProfile::Steam);
    }
    let many: BTreeMap<String, String> = (0..65).map(|i| (format!("V{i}"), "1".to_owned())).collect();
    rejected(GameConfig { env: many, ..GameConfig::default() }, GuestProfile::Steam);
    // The other session type's rootfs variant, and contradicting choices.
    rejected(GameConfig { components: [(Slot::RootfsSteam, "steam-rootfs".to_owned())].into(), ..GameConfig::default() }, GuestProfile::Vkcube);
    rejected(GameConfig { components: [(Slot::Rootfs, "rootfs".to_owned())].into(), ..GameConfig::default() }, GuestProfile::Steam);
    rejected(
        GameConfig { translator: TranslatorChoice::Box64, components: [(Slot::X86Emulator, "fex".to_owned())].into(), ..GameConfig::default() },
        GuestProfile::Steam,
    );
    rejected(GameConfig { dxvk: false, components: [(Slot::Dxvk, "dxvk".to_owned())].into(), ..GameConfig::default() }, GuestProfile::Steam);
    rejected(GameConfig { components: [(Slot::VulkanDriver, "../x".to_owned())].into(), ..GameConfig::default() }, GuestProfile::Steam);
    // A failed save keeps the previous file.
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap().unwrap().preset, TranslatorPreset::Performance);

    for bad in ["../570", ".hidden", "a/b", ""] {
        assert!(store.game_config(GuestProfile::Steam, bad).is_err());
        assert!(store.save_game_config(GuestProfile::Steam, bad, &GameConfig::default()).is_err());
    }
    // A hand-edited file with unknown or reserved fields is refused, not half-applied.
    std::fs::write(root.join("games/steam/730.json"), r#"{"translator":"fex","bogus":1}"#).unwrap();
    assert!(store.game_config(GuestProfile::Steam, "730").is_err());
    std::fs::write(root.join("games/steam/730.json"), r#"{"env":{"WINEPREFIX":"/x"}}"#).unwrap();
    assert!(store.game_config(GuestProfile::Steam, "730").is_err());

    store.remove_game_config(GuestProfile::Steam, "570").unwrap();
    store.remove_game_config(GuestProfile::Steam, "570").unwrap();
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), None);
}

#[test]
fn game_overrides_pin_components_and_inherit_the_rest() {
    let (_root, store, cat) = full_store();
    let tier = GpuTier::AdrenoA7xx;
    let base = store.pin_session(&cat, tier, GuestProfile::Vkcube, "s0").unwrap();
    assert_eq!(base.game, None);

    // Another Turnip build for this game only; the store selection stays turnip-a.
    let config = GameConfig { components: [(Slot::VulkanDriver, "turnip-b".to_owned())].into(), ..GameConfig::default() };
    let snap = store.pin_session_for(&cat, tier, GuestProfile::Vkcube, "s1", Some(("g1", &config))).unwrap();
    assert_eq!(snap.game.as_deref(), Some("g1"));
    assert_eq!(snap.get(Slot::VulkanDriver).unwrap().id, "turnip-b");
    for slot in [Slot::Rootfs, Slot::Dxvk, Slot::Vkd3d, Slot::X86Emulator] {
        assert_eq!(snap.get(slot), base.get(slot), "{slot:?} is inherited");
    }
    let game_payload = snap.get(Slot::VulkanDriver).unwrap().payload.clone();
    let next = store.pin_session(&cat, tier, GuestProfile::Vkcube, "s2").unwrap();
    assert_eq!(next.get(Slot::VulkanDriver).unwrap().id, "turnip-a");
    // The non-selected build pinned by a game survives pruning (it is installed).
    assert!(game_payload.is_file());

    // Box64 and both translation layers off: emulator, DXVK and VKD3D leave the injection.
    let off = GameConfig { translator: TranslatorChoice::Box64, dxvk: false, vkd3d: false, ..GameConfig::default() };
    let snap = store.pin_session_for(&cat, tier, GuestProfile::Vkcube, "s3", Some(("g2", &off))).unwrap();
    let slots: Vec<Slot> = snap.components.iter().map(|p| p.slot).collect();
    assert_eq!(slots, vec![Slot::Rootfs, Slot::VulkanDriver]);
    let inj = guest_injection(&snap).unwrap();
    assert!(inj.env.iter().all(|(k, _)| k != "WINEDLLOVERRIDES" && k != "LUNET_X86_EMULATOR" && k != "LUNET_DXVK_DIR"));
    // Only DXVK off: VKD3D-Proton keeps its overrides.
    let d3d12 = GameConfig { dxvk: false, ..GameConfig::default() };
    let inj = guest_injection(&store.pin_session_for(&cat, tier, GuestProfile::Vkcube, "s4", Some(("g3", &d3d12))).unwrap()).unwrap();
    assert!(inj.env.iter().any(|(k, v)| k == "WINEDLLOVERRIDES" && v == crate::session::VKD3D_DLLS));
}

#[test]
fn unusable_game_pins_fail_honestly() {
    let (root, store, mut cat) = full_store();
    let tier = GpuTier::AdrenoA7xx;
    let pin = |cat: &crate::manifest::Catalog, config: &GameConfig| {
        store.pin_session_for(cat, tier, GuestProfile::Vkcube, "s1", Some(("g", config)))
    };
    let with = |slot: Slot, id: &str| GameConfig { components: [(slot, id.to_owned())].into(), ..GameConfig::default() };
    assert!(matches!(pin(&cat, &with(Slot::VulkanDriver, "nope")), Err(ComponentError::UnknownComponent(_))));
    assert!(matches!(pin(&cat, &with(Slot::VulkanDriver, "dxvk")), Err(ComponentError::InvalidGameConfig(_))));
    // In the catalog but not installed (a newer build that was never downloaded).
    let mut newer = crate::tests::manifest("turnip-c", Slot::VulkanDriver, b"turnip c", vec![], 0);
    newer.version = "2.0".into();
    cat.components.push(newer);
    assert!(matches!(pin(&cat, &with(Slot::VulkanDriver, "turnip-c")), Err(ComponentError::NotInstalled(_))));
    // Restricted to another GPU tier.
    cat.components.iter_mut().find(|c| c.id == "turnip-b").unwrap().gpu_tiers = vec![GpuTier::Mali];
    assert!(matches!(pin(&cat, &with(Slot::VulkanDriver, "turnip-b")), Err(ComponentError::IncompatibleTier(_))));
    assert!(matches!(
        store.pin_session_for(&cat, tier, GuestProfile::Vkcube, "s1", Some(("../g", &GameConfig::default()))),
        Err(ComponentError::InvalidGameConfig(_))
    ));
    // Pinning cannot infer the payload's architecture. Native clients may start without FEX;
    // the selected translator is checked before an actual x86 launch.
    let no_fex = crate::tests::catalog(cat.components.iter().filter(|c| c.slot != Slot::X86Emulator).cloned().collect());
    let fex = GameConfig { translator: TranslatorChoice::Fex, ..GameConfig::default() };
    assert!(pin(&no_fex, &fex).unwrap().get(Slot::X86Emulator).is_none());
    assert!(pin(&cat, &fex).unwrap().get(Slot::X86Emulator).is_some());
    // No lease is left behind by a failed pin.
    assert!(!root.join("sessions/s0.json").exists());
}

#[test]
fn presets_and_game_env_follow_the_running_translator() {
    let get = |v: &[(String, String)], k: &str| v.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    let config = GameConfig {
        preset: TranslatorPreset::Performance,
        env: env(&[("FEX_TSOENABLED", "1"), ("BOX64_DYNAREC_CALLRET", "1"), ("DXVK_HUD", "fps")]),
        ..GameConfig::default()
    };
    let fex = config.env_for(Some(Translator::Fex));
    assert_eq!(get(&fex, "FEX_TSOENABLED").as_deref(), Some("1"), "the game's own value wins over the preset");
    assert_eq!(get(&fex, "FEX_MULTIBLOCK").as_deref(), Some("1"));
    assert_eq!(get(&fex, "DXVK_HUD").as_deref(), Some("fps"));
    assert!(fex.iter().all(|(k, _)| !k.starts_with("BOX64_")));
    let box64 = config.env_for(Some(Translator::Box64));
    assert_eq!(get(&box64, "BOX64_DYNAREC_BIGBLOCK").as_deref(), Some("2"));
    assert_eq!(get(&box64, "BOX64_DYNAREC_CALLRET").as_deref(), Some("1"));
    assert!(box64.iter().all(|(k, _)| !k.starts_with("FEX_")));
    // No x86 translator (vkcube): only the game's variables, no preset.
    let native = config.env_for(None);
    assert_eq!(native.len(), 3);
    assert_eq!(GameConfig::default().env_for(Some(Translator::Fex)), vec![]);
    for preset in [TranslatorPreset::Compatibility, TranslatorPreset::Stable] {
        let c = GameConfig { preset, ..GameConfig::default() };
        assert_eq!(get(&c.env_for(Some(Translator::Fex)), "FEX_TSOENABLED").as_deref(), Some("1"));
        assert_eq!(get(&c.env_for(Some(Translator::Box64)), "BOX64_DYNAREC_FASTNAN").as_deref(), Some("0"));
    }
}

#[test]
fn separate_prefix_lives_beside_the_shared_one() {
    let root = scratch();
    let shared = crate::wine_prefix::prefix_dir(&root, GuestProfile::Steam);
    assert_eq!(session_prefix_dir(&root, GuestProfile::Steam, None), shared);
    assert_eq!(session_prefix_dir(&root, GuestProfile::Steam, Some(("570", &GameConfig::default()))), shared);
    let own = GameConfig { separate_prefix: true, ..GameConfig::default() };
    let dir = session_prefix_dir(&root, GuestProfile::Steam, Some(("570", &own)));
    assert_eq!(dir, root.join("prefixes/steam.games/570"));
    assert!(!dir.starts_with(&shared));
    assert_ne!(dir, session_prefix_dir(&root, GuestProfile::Steam, Some(("730", &own))));
}

#[test]
fn tuning_fields_validate_and_scope_gpu_vars_by_tier() {
    use crate::game_config::{CpuAffinityMode, PerfProfile, WineSyncMode};

    let config = GameConfig {
        fps_limit: Some(60),
        perf_profile: PerfProfile::Performance,
        sync_mode: WineSyncMode::Ntsync,
        render_scale: Some(75),
        turnip_sysmem: Some(true),
        panvk_noafbc: Some(true),
        cpu_affinity: CpuAffinityMode::PerformanceCores,
        ..GameConfig::default()
    };
    config.validate(GuestProfile::Steam).unwrap();

    // Round-trip through JSON cleanly.
    let json = serde_json::to_string(&config).unwrap();
    let parsed: GameConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, config);

    fn get<'a>(v: &'a [(String, String)], k: &str) -> Option<&'a str> {
        v.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }
    let adreno = config.env_for_tier(Some(Translator::Fex), GpuTier::AdrenoA7xx);
    assert_eq!(get(&adreno, "LUNET_FPS_LIMIT"), Some("60"));
    assert_eq!(get(&adreno, "DXVK_FRAME_RATE"), Some("60"));
    assert_eq!(get(&adreno, "VKD3D_FRAME_RATE"), Some("60"));
    assert_eq!(get(&adreno, "LUNET_GUEST_RENDER_SCALE"), Some("0.75"));
    assert_eq!(get(&adreno, "LUNET_PERF_PROFILE"), Some("performance"));
    assert_eq!(get(&adreno, "PROTON_USE_NTSYNC"), Some("1"));
    assert_eq!(get(&adreno, "WINEFSYNC"), Some("0"));
    assert_eq!(get(&adreno, "LUNET_CPU_AFFINITY"), Some("performanceCores"));
    assert_eq!(get(&adreno, "FEX_SMALLTSCSCALE"), Some("1"));
    assert_eq!(get(&adreno, "FEX_HALFBARRIERTSOENABLED"), Some("0"));
    assert_eq!(get(&adreno, "TU_DEBUG"), Some("sysmem"));
    assert_eq!(get(&adreno, "PANVK_DEBUG"), None, "Mali flag must not leak onto Adreno");

    let mali = config.env_for_tier(Some(Translator::Fex), GpuTier::Mali);
    assert_eq!(get(&mali, "PANVK_DEBUG"), Some("noafbc"));
    assert_eq!(get(&mali, "PAN_MESA_DEBUG"), None);
    assert_eq!(get(&mali, "TU_DEBUG"), None, "Adreno flag must not leak onto Mali");

    let mut mali_custom = config.clone();
    mali_custom.env.insert("PANVK_DEBUG".into(), "sync,noafbc".into());
    let mali_custom_env = mali_custom.env_for_tier(Some(Translator::Fex), GpuTier::Mali);
    assert_eq!(
        get(&mali_custom_env, "PANVK_DEBUG"),
        Some("sync,noafbc"),
        "explicit user PANVK_DEBUG must win over panvk_noafbc toggle"
    );

    let adreno8 = config.env_for_tier(Some(Translator::Fex), GpuTier::AdrenoA8xx);
    assert_eq!(get(&adreno8, "TU_DEBUG"), Some("sysmem"), "Adreno A8xx honors explicit turnip_sysmem");
    assert_eq!(get(&adreno8, "PANVK_DEBUG"), None);

    let mut reading = crate::perf::Reading::default();
    reading.apply_android_thermals(Some(40.2), Some(0.86), Some(0));
    assert_eq!(reading.battery_temp_c, Some(40.2));
    assert_eq!(reading.thermal_headroom, Some(0.86));
    assert_eq!(reading.thermal_status, Some(0));
    // Existing sysfs battery_temp_c is preserved over SDK fallback.
    reading.apply_android_thermals(Some(35.0), Some(99.0), Some(99));
    assert_eq!(reading.battery_temp_c, Some(40.2));
    assert_eq!(reading.thermal_headroom, Some(0.86));
    assert_eq!(reading.thermal_status, Some(0));

    // Out-of-range FPS limit / render scale are rejected.
    assert!(GameConfig { fps_limit: Some(10), ..GameConfig::default() }.validate(GuestProfile::Steam).is_err());
    assert!(GameConfig { fps_limit: Some(300), ..GameConfig::default() }.validate(GuestProfile::Steam).is_err());
    assert!(GameConfig { render_scale: Some(40), ..GameConfig::default() }.validate(GuestProfile::Steam).is_err());
    assert!(GameConfig { render_scale: Some(110), ..GameConfig::default() }.validate(GuestProfile::Steam).is_err());

    // GPU spoof, DXVK HUD/Async and Windows version inject expected environment variables.
    use crate::game_config::{DxvkHudMode, GpuSpoofProfile, WINE_WINVER_ENV, WineWindowsVersion};
    let adv = GameConfig {
        gpu_spoof: GpuSpoofProfile::NvidiaRtx3060,
        dxvk_hud: DxvkHudMode::Compact,
        windows_version: WineWindowsVersion::Win7,
        dxvk_async: Some(true),
        env: env(&[("DXVK_CONFIG", "dxgi.customVendorId = 9999; dxgi.maxFrameLatency = 1")]),
        ..GameConfig::default()
    };
    let adv_env = adv.env_for(Some(Translator::Fex));
    assert_eq!(get(&adv_env, "DXVK_HUD"), Some("fps,frametimes,gpuload,memory"));
    assert_eq!(get(&adv_env, "DXVK_ASYNC"), Some("1"));
    assert_eq!(get(&adv_env, WINE_WINVER_ENV), Some("win7"));
    let dxvk_cfg = get(&adv_env, "DXVK_CONFIG").unwrap();
    assert!(dxvk_cfg.contains("dxgi.customVendorId = 9999"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("dxgi.customDeviceId = 2504"), "{dxvk_cfg}");
    assert!(dxvk_cfg.contains("NVIDIA GeForce RTX 3060"), "{dxvk_cfg}");
    assert_eq!(get(&adv_env, "LUNET_VK_SPOOF_VENDOR_ID"), Some("0x10de"));
    assert_eq!(get(&adv_env, "LUNET_VK_SPOOF_DEVICE_ID"), Some("0x2504"));
    assert_eq!(get(&adv_env, "LUNET_VK_SPOOF_DEVICE_NAME"), Some("NVIDIA GeForce RTX 3060"));

    let native_env = GameConfig::default().env_for(Some(Translator::Fex));
    assert_eq!(get(&native_env, "LUNET_VK_SPOOF_VENDOR_ID"), None);
    assert_eq!(get(&native_env, crate::game_config::EAC_OFFLINE_ENV), None);

    // Default eac_offline is omitted in JSON and only emits LUNET_EAC_OFFLINE=0 when turned off.
    let default_json = serde_json::to_string(&GameConfig::default()).unwrap();
    assert!(!default_json.contains("eacOffline"), "{default_json}");
    let eac_off = GameConfig { eac_offline: false, ..GameConfig::default() };
    let eac_off_json = serde_json::to_string(&eac_off).unwrap();
    assert!(eac_off_json.contains("\"eacOffline\":false"), "{eac_off_json}");
    assert_eq!(
        get(&eac_off.env_for(Some(Translator::Fex)), crate::game_config::EAC_OFFLINE_ENV),
        Some("0")
    );
}
