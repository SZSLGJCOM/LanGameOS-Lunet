use super::*;

struct Temp(std::path::PathBuf);
impl Temp {
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (Temp, Store, CompatPaths) {
    let dir = Temp(std::env::temp_dir().join(format!("lunet-tool-{}", uuid::Uuid::new_v4())));
    let store = Store::open(dir.path().join("components")).unwrap();
    let steam = dir.path().join("steam");
    fs::create_dir_all(steam.join("config")).unwrap();
    let paths = CompatPaths::new(&steam, &dir.path().join("guest/steam-compat"));
    fs::write(&paths.config, r#""InstallConfigStore" { "Software" { "Valve" { "Steam" {
        "CompatToolMapping" { "0" { "name" "global" } "570" { "name" "other" "config" "" "priority" "250" } }
    } } } }"#).unwrap();
    (dir, store, paths)
}

#[test]
fn mobile_d3d9_requires_a_complete_verified_pair_only_for_affected_tools() {
    let (dir, _, _) = fixture();
    let guest = dir.path().join("guest");
    fs::create_dir_all(&guest).unwrap();
    assert!(mobile::d3d9_binds(dir.path(), "11.0-3.3").unwrap().is_empty());
    fs::write(guest.join("dxvk-d3d9-arm64x.dll"), b"truncated").unwrap();
    assert!(mobile::d3d9_binds(dir.path(), "11.0-3.3").is_err());
    fs::write(guest.join("dxvk-d3d9-x32.dll"), b"truncated").unwrap();
    assert!(mobile::d3d9_binds(dir.path(), "11.0-3.1").is_err());
    assert!(mobile::d3d9_binds(dir.path(), "11.0-3.4").unwrap().is_empty());
}

#[test]
#[ignore = "requires LUNET_MOBILE_D3D9 from mobile/export-d3d9.py"]
fn mobile_d3d9_maps_real_binaries_without_replacing_the_tool() {
    let (dir, _, _) = fixture();
    let guest = dir.path().join("guest");
    fs::create_dir_all(&guest).unwrap();
    let source = std::path::PathBuf::from(std::env::var_os("LUNET_MOBILE_D3D9").unwrap());
    let dlls = [("dxvk-d3d9-arm64x.dll", "aarch64-windows"), ("dxvk-d3d9-x32.dll", "i386-windows")];
    for (file, _) in dlls {
        fs::copy(source.join(file), guest.join(file)).unwrap();
    }
    let launch = |version: &str| SteamPlay {
        default_tool: mobile::TOOL,
        bridge: Some(std::array::from_fn(|_| ("library".into(), "bridge".into()))),
        version: version.to_owned(),
    }.mobile_binds(dir.path());
    for version in ["11.0-3.1", "11.0-3.2", "11.0-3.3"] {
        let binds = launch(version).unwrap().unwrap();
        assert_eq!(binds.len(), 5);
        for (file, arch) in dlls {
            let target = format!("compatibilitytools.d/proton-lunet-mobile-arm64/files/lib/wine/dxvk/{arch}/d3d9.dll");
            assert!(binds.contains(&(guest.join(file).to_string_lossy().into_owned(), target)));
        }
    }
    assert!(!dir.path().join("steam/compatibilitytools.d").exists());
    File::options().write(true).open(guest.join(dlls[1].0)).unwrap().write_all(b"bad").unwrap();
    assert!(launch("11.0-3.3").is_err());
}

#[test]
fn mobile_scripts_refresh_only_the_guest_copies() {
    let (dir, _store, _) = fixture();
    let runtime = dir.path().join("run");
    fs::create_dir(&runtime).unwrap();
    let scripts = mobile_scripts(&runtime).unwrap();
    assert_eq!(scripts.len(), 2);
    for name in ["lunet-proton", "lunet_bootstrap.py"] {
        let path = runtime.join(name);
        let target = format!("compatibilitytools.d/proton-lunet-mobile-arm64/{name}");
        assert!(scripts.contains(&(path.to_string_lossy().into_owned(), target)));
        let current = fs::read(&path).unwrap();
        assert!(!current.is_empty());
        fs::write(&path, b"obsolete").unwrap();
        mobile_scripts(&runtime).unwrap();
        assert_eq!(fs::read(&path).unwrap(), current);
    }
    assert!(!dir.path().join("steam/compatibilitytools.d").exists());
}

#[test]
fn pending_setup_requires_an_unmodified_per_game_selection() {
    let (dir, store, paths) = fixture();
    let steam = dir.path().join("steam");
    let pending = || handle(&store, steam.to_str().unwrap(), Some("42"), "pending",
        || panic!("no catalog needed"), || panic!("no GPU probe needed")).unwrap()["pending"] == true;
    assert!(!pending());
    change(&paths, 42, Tool::Mobile, "setup", &|| false).unwrap();
    let managed = fs::read_to_string(&paths.config).unwrap();
    assert!(pending());
    let edited = managed.replace(VALVE_TOOL, "custom");
    fs::write(&paths.config, &edited).unwrap();
    assert!(!pending());
    assert_eq!(fs::read_to_string(&paths.config).unwrap(), edited);
    fs::write(&paths.config, &managed).unwrap();
    change(&paths, 42, Tool::Mobile, "auto", &|| false).unwrap();
    assert!(!pending());
    assert_eq!(launch_tool(dir.path(), &steam, 42), Some(mobile::TOOL));
}

#[test]
fn steam_play_does_not_resume_with_an_incomplete_installation() {
    let (dir, store, paths) = fixture();
    let steam = dir.path().join("steam");
    let apps = steam.join("steamapps");
    let resume = || handle(&store, steam.to_str().unwrap(), Some("42"), "resume", || Ok(None), || GpuTier::Other).unwrap();
    fs::create_dir_all(apps.join("common/TinyGame")).unwrap();
    fs::write(apps.join("appmanifest_42.acf"),
        r#""AppState" { "appid" "42" "StateFlags" "4" "installdir" "TinyGame" }"#).unwrap();
    let original = fs::read(&paths.config).unwrap();
    prepare_config(&steam).unwrap();
    assert_eq!(fs::read(&paths.config).unwrap(), original);
    fs::remove_file(&paths.config).unwrap();
    fs::remove_dir(steam.join("config")).unwrap();
    prepare_config(&steam).unwrap();
    crate::guest_components::ensure_steam_compat_mapping(
        &steam, dir.path(), &dir.path().join("guest/steam-compat"), VALVE_TOOL,
    ).unwrap();
    assert!(mapping::inherits_managed_default(&paths, 42, VALVE_TOOL).unwrap());
    assert_eq!(resume()["ready"], false);
    assert_eq!(launch_tool(dir.path(), &steam, 42), None);
}

#[test]
fn manual_rollback_is_per_game() {
    let (_dir, _, paths) = fixture();
    let original = fs::read(&paths.config).unwrap();
    assert_eq!(
        change(&paths, 570, Tool::Overlay, "auto", &|| false).unwrap()["selected"],
        false
    );
    assert_eq!(
        change(&paths, 1384160, Tool::Overlay, "auto", &|| false).unwrap()["selected"],
        true
    );
    assert_eq!(selection(&paths, 1384160, Tool::Overlay).unwrap(), "managed");
    assert_eq!(selection(&paths, 570, Tool::Overlay).unwrap(), "other");
    change(&paths, 570, Tool::Overlay, "enable", &|| false).unwrap();
    change(&paths, 570, Tool::Overlay, "restore", &|| false).unwrap();
    assert_eq!(selection(&paths, 570, Tool::Overlay).unwrap(), "other");
    change(&paths, 1384160, Tool::Overlay, "restore", &|| false).unwrap();
    assert_eq!(fs::read(paths.config).unwrap(), original);
}

#[test]
fn runtime_setup_preserves_the_original_selection_and_respects_later_edits() {
    for tool in [Tool::Overlay, Tool::Mobile] {
        let (_dir, _, paths) = fixture();
        let original = fs::read(&paths.config).unwrap();
        let game = 987654;
        assert_eq!(
            change(&paths, game, tool, "setup", &|| false).unwrap()["setup"],
            true
        );
        assert_eq!(selection(&paths, game, tool).unwrap(), "setup");
        assert_eq!(
            mapping::game_mappings(&paths, game, [VALVE_TOOL]).unwrap()[0],
            GameMapping::Managed
        );
        assert_eq!(
            change(&paths, game, tool, "auto", &|| false).unwrap()["selected"],
            true
        );
        assert_eq!(selection(&paths, game, tool).unwrap(), "managed");
        change(&paths, game, tool, "restore", &|| false).unwrap();
        assert_eq!(fs::read(&paths.config).unwrap(), original);

        change(&paths, game, tool, "setup", &|| false).unwrap();
        let edited = fs::read_to_string(&paths.config)
            .unwrap()
            .replace(VALVE_TOOL, "user-tool");
        fs::write(&paths.config, &edited).unwrap();
        assert_eq!(selection(&paths, game, tool).unwrap(), "changed");
        assert_eq!(
            change(&paths, game, tool, "auto", &|| false).unwrap()["selected"],
            false
        );
        change(&paths, game, tool, "restore", &|| false).unwrap();
        assert_eq!(fs::read_to_string(&paths.config).unwrap(), edited);
    }
}

#[test]
fn only_missing_dependencies_for_an_eligible_game_trigger_setup() {
    let runtime = payload::RUNTIME;
    let proton = 4628740;
    for state in ["missing", "managed", "selected"] {
        assert!(needs_valve_setup(state, &[proton, runtime]));
        assert!(needs_valve_setup(state, &[runtime]));
        assert!(needs_valve_setup(state, &[proton]));
        assert!(!needs_valve_setup(state, &[]));
    }
    assert!(needs_valve_setup("setup", &[proton]));
    assert!(!needs_valve_setup("setup", &[]));
    for state in ["other", "changed"] {
        assert!(!needs_valve_setup(state, &[runtime]));
    }
}

#[test]
fn completing_setup_returns_a_steam_owned_tool_with_its_original_options() {
    let (_dir, _, paths) = fixture();
    let original = fs::read_to_string(&paths.config)
        .unwrap()
        .replace("other", payload::TOOL)
        .replace(r#""config" """#, r#""config" "custom""#)
        .replace("250", "300");
    fs::write(&paths.config, &original).unwrap();
    assert_eq!(selection(&paths, 570, Tool::Overlay).unwrap(), "selected");
    change(&paths, 570, Tool::Overlay, "setup", &|| false).unwrap();
    assert_eq!(selection(&paths, 570, Tool::Overlay).unwrap(), "setup");
    change(&paths, 570, Tool::Overlay, "auto", &|| false).unwrap();
    assert_eq!(selection(&paths, 570, Tool::Overlay).unwrap(), "selected");
    assert_eq!(fs::read_to_string(&paths.config).unwrap(), original);
}

#[test]
fn startup_tracks_the_selected_tool_independently_of_rollback_ownership() {
    let (dir, _, paths) = fixture();
    let steam = dir.path().join("steam");
    let selected = |game| launch_tool(dir.path(), &steam, game) == Some(payload::TOOL);
    let game = 42;
    assert!(!selected(game));
    assert!(!selected(570));
    change(&paths, game, Tool::Overlay, "auto", &|| false).unwrap();
    assert!(selected(game));
    change(&paths, game, Tool::Overlay, "setup", &|| false).unwrap();
    assert!(!selected(game));
    let edited = fs::read_to_string(&paths.config)
        .unwrap()
        .replace(VALVE_TOOL, payload::TOOL);
    fs::write(&paths.config, &edited).unwrap();
    assert_eq!(selection(&paths, game, Tool::Overlay).unwrap(), "changed");
    assert!(selected(game));
    assert_eq!(launch_tool(dir.path(), dir.path(), game), None);
    change(&paths, game, Tool::Overlay, "restore", &|| false).unwrap();
    assert_eq!(selection(&paths, game, Tool::Overlay).unwrap(), "selected");
    assert!(selected(game));
    assert_eq!(fs::read_to_string(&paths.config).unwrap(), edited);
}

#[test]
fn an_untrusted_cache_or_steam_tree_cannot_replace_a_guest_driver() {
    let (dir, store, _) = fixture();
    let steam = dir.path().join("steam");
    let guest = dir.path().join("guest");
    fs::create_dir_all(&guest).unwrap();
    fs::write(guest.join("proton-lunet-arm64.tar.zst"), b"bogus").unwrap();
    assert!(local_tree(dir.path()).is_err());
    let tree = store.root().join("proton-local").join(LOCAL_SHA);
    assert!(!tree.exists());
    let lib = "files/lib/wine/aarch64-unix/winewayland.so";
    fs::create_dir_all(tree.join(lib).parent().unwrap()).unwrap();
    fs::write(tree.join(lib), vec![0u8; 172112]).unwrap();
    assert!(payload::tool_overlay(&tree).is_none());
    assert!(tool_overlay(dir.path(), &steam).is_none());
    let other = dir.path().join("external");
    assert!(tool_overlay(dir.path(), &other).is_none());
    assert!(steam_play(dir.path(), &other).is_none());
    assert!(steam_play(dir.path(), &steam).is_none());
    assert!(!steam.join("compatibilitytools.d").exists());
}

#[test]
fn bridge_checks_steam_root_session_and_tool_before_writing() {
    let (dir, store, paths) = fixture();
    let original = fs::read(&paths.config).unwrap();
    let call = |name: &str, game: &str, mode: &str| {
        handle(
            &store,
            dir.path().join(name).to_str().unwrap(),
            Some(game),
            mode,
            || Ok(None),
            || GpuTier::Other,
        )
    };
    assert!(call("other", "570", "enable").is_err());
    assert!(call("steam", "0", "auto").is_err());
    assert!(call("steam", "570", "enable").is_err());
    let status = call("steam", "570", "status").unwrap();
    assert_eq!(status["missing"], json!([4628740, 4185400]));
    assert_eq!(status["mapping"], "other");
    assert_eq!(status["setup"], false);
    assert_eq!(call("steam", "570", "route").unwrap()["setup"], false);
    for game in ["42", "1384160"] {
        assert_eq!(call("steam", game, "route").unwrap()["setup"], true);
        assert_eq!(call("steam", game, "status").unwrap()["setup"], false);
    }
    let guard = lock(dir.path()).unwrap();
    assert_eq!(call("steam", "570", "restore").unwrap_err(), BUSY);
    drop(guard);
    assert_eq!(fs::read(paths.config).unwrap(), original);
}

#[test]
fn mobile_needs_only_the_steam_bridge_and_preserves_the_players_choice() {
    let (dir, store, paths) = fixture();
    let steam = dir.path().join("steam");
    let call = |mode: &str| {
        handle(&store, steam.to_str().unwrap(), Some("42"), mode, || Ok(None), || GpuTier::Other)
    };
    let original = fs::read(&paths.config).unwrap();
    let route = call("mobile-route").unwrap();
    assert_eq!(route["mapping"], "missing");
    assert_eq!(route["missing"], json!([4628740]));
    assert_eq!(route["installed"], false);
    assert_eq!(route["setup"], true);
    assert!(call("mobile-auto").is_err());
    assert!(call("mobile-setup").is_err());
    assert!(call("mobile-install").is_err());
    assert!(call("mobile-status-extra").is_err());
    assert_eq!(fs::read(&paths.config).unwrap(), original);

    let game = 570;
    assert_eq!(change(&paths, game, Tool::Mobile, "auto", &|| false).unwrap()["selected"], false);
    change(&paths, game, Tool::Overlay, "enable", &|| false).unwrap();
    assert_eq!(launch_tool(dir.path(), &steam, game), Some(payload::TOOL));
    change(&paths, game, Tool::Mobile, "enable", &|| false).unwrap();
    assert_eq!(launch_tool(dir.path(), &steam, game), Some(mobile::TOOL));
    assert_eq!(selection(&paths, game, Tool::Mobile).unwrap(), "managed");
    assert_eq!(selection(&paths, game, Tool::Overlay).unwrap(), "other");
    assert_eq!(change(&paths, game, Tool::Overlay, "restore", &|| false).unwrap()["restored"], true);
    assert_eq!(fs::read(&paths.config).unwrap(), original);

    change(&paths, game, Tool::Mobile, "enable", &|| false).unwrap();
    let edited = fs::read_to_string(&paths.config).unwrap().replace(mobile::TOOL, "proton-lunet-mobile-arm64-custom");
    fs::write(&paths.config, &edited).unwrap();
    assert_eq!(launch_tool(dir.path(), &steam, game), None);
    assert_eq!(change(&paths, game, Tool::Overlay, "restore", &|| false).unwrap()["restored"], false);
    assert_eq!(fs::read_to_string(&paths.config).unwrap(), edited);
}

#[test]
fn mobile_rejects_an_unpinned_archive_and_leaves_no_partial_tool() {
    let (dir, _, _) = fixture();
    let steam = dir.path().join("steam");
    let archive = dir.path().join("wrong.tar.zst");
    fs::write(&archive, b"truncated").unwrap();
    assert!(mobile::install(&steam, &archive).is_err());
    assert!(!mobile::status(&steam, true).unwrap());
    assert_eq!(fs::read_dir(steam.join("compatibilitytools.d")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&steam).unwrap().count(), 2);
}

#[test]
#[ignore = "requires a previously installed LUNET_PROTON_PREVIOUS_ARCHIVE and 2 GiB free"]
fn mobile_update_preserves_an_intact_tree_without_reinstalling_the_old_archive() {
    let (dir, _, paths) = fixture();
    let steam = dir.path().join("steam");
    let original = fs::read(&paths.config).unwrap();
    let archive = std::env::var_os("LUNET_PROTON_PREVIOUS_ARCHIVE").expect("previous .tar.zst");
    let archive = Path::new(&archive);
    let tools = steam.join("compatibilitytools.d");
    let root = tools.join(mobile::TOOL);
    assert!(mobile::install(&steam, archive).is_err());
    assert!(!root.exists());

    // Recreate the previous install in the isolated Steam tree.
    let pins: Value = serde_json::from_str(include_str!("mobile-receipt.json")).unwrap();
    let sha = pins["installedOnly"][0]["archiveSha256"].as_str().unwrap();
    fs::create_dir_all(&tools).unwrap();
    extract::unpack(archive, sha, &root, &|| false).unwrap();
    fs::remove_file(root.join(extract::STAMP_NAME)).unwrap();
    assert!(mobile::status(&steam, false).unwrap());
    assert!(mobile::status(&steam, true).unwrap());
    fs::remove_file(root.join("lunet-proton")).unwrap();
    assert!(mobile::status(&steam, true).is_err());
    assert_eq!(fs::read(paths.config).unwrap(), original);
}

#[test]
#[ignore = "requires the locally built LUNET_PROTON_MOBILE_ARCHIVE and 2 GiB free"]
fn steam_play_resumes_once_without_creating_a_title_override() {
    let (dir, store, paths) = fixture();
    let steam = dir.path().join("steam");
    let guest = dir.path().join("guest");
    fs::create_dir_all(&guest).unwrap();
    let archive = std::env::var_os("LUNET_PROTON_MOBILE_ARCHIVE").unwrap();
    fs::copy(archive, guest.join(format!("{}.tar.zst", mobile::TOOL))).unwrap();
    let call = |op| handle(&store, steam.to_str().unwrap(), Some("42"), op, || Ok(None), || GpuTier::Other);
    assert_eq!(call("mobile-install").unwrap()["installed"], true);
    assert_eq!(steam_play(dir.path(), &steam).unwrap().default_tool, VALVE_TOOL);
    // Simulate the two Steam sessions with the real signed Mobile installation.
    let apps = steam.join("steamapps");
    fs::create_dir_all(apps.join("common/Example")).unwrap();
    fs::write(apps.join("appmanifest_42.acf"),
        r#""AppState" { "appid" "42" "StateFlags" "4" "installdir" "Example" }"#).unwrap();
    let state = guest.join("steam-compat");
    let launch = || {
        let plan = steam_play(dir.path(), &steam).unwrap();
        crate::guest_components::ensure_steam_compat_mapping(
            &steam, dir.path(), &state, plan.default_tool,
        ).unwrap();
        plan
    };
    fs::remove_file(&paths.config).unwrap();
    prepare_config(&steam).unwrap();
    assert!(launch().bridge.is_none());
    assert_eq!(call("resume").unwrap()["ready"], false);
    let valve = apps.join("common/Proton 11.0 (ARM64)");
    fs::create_dir_all(&valve).unwrap();
    fs::write(apps.join("appmanifest_4628740.acf"),
        r#""AppState" { "appid" "4628740" "StateFlags" "4" "installdir" "Proton 11.0 (ARM64)" }"#).unwrap();
    fs::write(valve.join("version"), "1795447101 proton-11.0-3-arm64").unwrap();
    for file in ["aarch64-unix/lsteamclient.so", "aarch64-windows/lsteamclient.dll", "i386-windows/lsteamclient.dll"] {
        let path = valve.join("files/lib/wine").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture").unwrap();
    }
    assert_eq!(call("resume").unwrap()["ready"], true);
    assert_eq!(launch().bridge.unwrap().len(), 3);
    assert_eq!(call("resume").unwrap()["ready"], false);
    assert_eq!(launch_tool(dir.path(), &steam, 42), Some(mobile::TOOL));
    assert_eq!(selection(&paths, 42, Tool::Mobile).unwrap(), "missing");
}

#[test]
#[ignore = "requires the locally built LUNET_PROTON_MOBILE_ARCHIVE and 2 GiB free"]
fn install_mobile_component_and_reject_a_modified_dll() {
    let (dir, store, paths) = fixture();
    let steam = dir.path().join("steam");
    let original = fs::read(&paths.config).unwrap();
    let guest = dir.path().join("guest");
    fs::create_dir_all(&guest).unwrap();
    let archive = std::env::var_os("LUNET_PROTON_MOBILE_ARCHIVE").expect("path to the .tar.zst");
    fs::copy(archive, guest.join(format!("{}.tar.zst", mobile::TOOL))).unwrap();
    let call = |op| {
        handle(
            &store,
            steam.to_str().unwrap(),
            Some("42"),
            op,
            || Ok(None),
            || GpuTier::Other,
        )
    };
    assert_eq!(call("mobile-install").unwrap()["installed"], true);
    assert!(!store.root().join("trees").join(mobile::TOOL).exists());
    assert_eq!(call("mobile-route").unwrap()["installed"], true);
    assert_eq!(call("mobile-route").unwrap()["setup"], true);
    assert!(call("mobile-auto").is_err());
    assert_eq!(call("mobile-setup").unwrap()["selected"], true);
    assert_eq!(selection(&paths, 42, Tool::Mobile).unwrap(), "setup");
    assert_eq!(call("mobile-enable").unwrap()["selected"], true);
    assert_eq!(launch_tool(dir.path(), &steam, 42), Some(mobile::TOOL));
    assert_eq!(call("mobile-route").unwrap()["missing"], json!([4628740]));
    assert_eq!(call("restore").unwrap()["restored"], true);
    assert_eq!(fs::read(&paths.config).unwrap(), original);
    let root = steam.join("compatibilitytools.d").join(mobile::TOOL);
    fs::write(root.join("user_settings.py"), "modified").unwrap();
    assert!(call("mobile-enable").is_err());
    fs::remove_file(root.join("user_settings.py")).unwrap();
    let dll = root.join("files/lib/wine/aarch64-windows/libarm64ecfex.dll");
    let mut data = fs::read(&dll).unwrap();
    data[0] ^= 1;
    fs::write(&dll, &data).unwrap();
    assert!(call("mobile-enable").is_err());
    assert!(call("mobile-install").is_err());
    assert_eq!(fs::read(dll).unwrap(), data);
    assert_eq!(fs::read(paths.config).unwrap(), original);
}
