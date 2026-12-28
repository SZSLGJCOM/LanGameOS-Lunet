use std::fs;
use std::path::Path;

use crate::game_config::{GameConfig, RESOLUTION_ENV, Translator, parse_resolution};
use crate::input_profile::{self, InputProfile, ProfileSource, VirtualControl, default_label};
use crate::library::{self, Vdf};
use crate::session::GuestProfile;
use crate::steam_compat;
use crate::store::Store;
use crate::test_fixtures::write;
use crate::tests::scratch;

fn acf(appid: u64, name: &str, dir: &str, flags: u64) -> String {
    format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{dir}\"\n\t\"UserConfig\"\n\t{{\n\t\t\"language\"\t\t\"schinese\"\n\t}}\n}}\n"
    )
}

#[test]
fn steam_tool_files_name_the_wine_shim_and_every_verb() {
    let vdf = library::parse_vdf(&steam_compat::compatibilitytool_vdf()).unwrap();
    let tool = vdf
        .get("compatibilitytools")
        .and_then(|t| t.get("compat_tools"))
        .and_then(|t| t.get(steam_compat::TOOL_NAME))
        .unwrap();
    assert_eq!(tool.str("display_name"), Some("Lunet Wine"));
    assert_eq!(tool.str("from_oslist"), Some("windows"));
    assert_eq!(tool.str("to_oslist"), Some("linux"));
    assert_eq!(tool.str("install_path"), Some("."));
    let manifest = library::parse_vdf(&steam_compat::toolmanifest_vdf()).unwrap();
    assert_eq!(
        manifest.get("manifest").and_then(|m| m.str("commandline")),
        Some("/lunet-proton %verb%")
    );
    let script = steam_compat::proton_script();
    assert!(script.starts_with("#!/bin/sh\n"));
    assert!(script.contains("shim=\"/opt/lunet/bin/lunet-wine\""));
    for verb in [
        "run|waitforexitandrun)",
        "runinprefix)",
        "destroyprefix)",
        "getcompatpath)",
        "getnativepath)",
    ] {
        assert!(script.contains(verb), "{verb}");
    }
    assert!(script.contains("LUNET_CLEAN_LD_LIBRARY_PATH"));
    assert!(script.contains("winemenubuilder.exe=d"));
    assert!(script.contains("mscoree,mshtml="));
    assert!(script.contains("skip-32bit-helper"));
    assert!(script.contains("lib/wine/i386-windows"));
    assert!(script.contains("gameoverlayrenderer.so"));
    assert!(script.contains("d3dquery-cache-hit"));
}

#[test]
fn steam_tool_install_is_idempotent_and_refuses_bad_dirs() {
    let steam = scratch();
    assert!(!steam_compat::is_current(&steam));
    let dir = steam_compat::install(&steam).unwrap();
    assert_eq!(dir, steam.join("compatibilitytools.d/lunet-wine"));
    assert!(steam_compat::is_current(&steam));
    fs::write(dir.join("toolmanifest.vdf"), "stale").unwrap();
    assert!(!steam_compat::is_current(&steam));
    steam_compat::install(&steam).unwrap();
    assert!(steam_compat::is_current(&steam));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join("lunet-proton"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }
    assert!(steam_compat::install(Path::new("relative/steam")).is_err());
    assert!(steam_compat::install(&steam.join("missing")).is_err());
}

#[cfg(unix)]
#[test]
fn steam_tool_script_dispatches_verbs_through_the_shim() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    let steam = scratch();
    let dir = steam_compat::install(&steam).unwrap();
    // Same script with the shim pointed at a recorder instead of /opt/lunet/bin.
    let bin = scratch();
    let shim = bin.join("lunet-wine");
    fs::write(&shim, "#!/bin/sh\necho \"shim:$*\"\n").unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let script = fs::read_to_string(dir.join("lunet-proton"))
        .unwrap()
        .replace("/opt/lunet/bin/lunet-wine", shim.to_str().unwrap());
    let local = bin.join("lunet-proton");
    fs::write(&local, script).unwrap();
    let run = |args: &[&str]| Command::new("sh").arg(&local).args(args).output().unwrap();
    let out = run(&["waitforexitandrun", "/games/Game.exe", "-x"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "shim:/games/Game.exe -x\n"
    );
    let out = run(&["getcompatpath", "/games"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "shim:winepath -w /games\n"
    );
    assert_eq!(run(&["installscript"]).status.code(), Some(2));
    // 64-bit-only Wine tree skips 32-bit iscriptevaluator.exe cleanly; WoW64 tree executes it.
    let wine64 = bin.join("wine-x64-only");
    fs::create_dir_all(wine64.join("lib/wine/x86_64-windows")).unwrap();
    let out = Command::new("sh")
        .arg(&local)
        .env("LUNET_WINE_DIR", &wine64)
        .args([
            "run",
            "/steam/Steamworks Shared/iscriptevaluator.exe",
            "installscript.vdf",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stdout.is_empty(),
        "expected 32-bit helper skip on 64-bit-only wine, got {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    let wine_wow64 = bin.join("wine-arm64ec-wow64");
    fs::create_dir_all(wine_wow64.join("lib/wine/i386-windows")).unwrap();
    let out = Command::new("sh")
        .arg(&local)
        .env("LUNET_WINE_DIR", &wine_wow64)
        .args([
            "run",
            "/steam/Steamworks Shared/iscriptevaluator.exe",
            "installscript.vdf",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "shim:/steam/Steamworks Shared/iscriptevaluator.exe installscript.vdf\n"
    );
    fs::remove_file(&shim).unwrap();
    assert_eq!(run(&["run", "x.exe"]).status.code(), Some(127));
}

#[test]
fn vdf_parser_handles_nesting_escapes_comments_and_errors() {
    let v = library::parse_vdf("// c\n\"a\" { \"b\" \"x\\\"y\" bare value \"n\" { } }").unwrap();
    let a = v.get("A").unwrap();
    assert_eq!(a.str("b"), Some("x\"y"));
    assert_eq!(a.str("bare"), Some("value"));
    assert_eq!(a.get("n"), Some(&Vdf::Object(vec![])));
    for bad in ["\"a\" {", "\"a\" }", "\"a\"", "\"a\" \"unterminated", "/ x"] {
        assert!(library::parse_vdf(bad).is_err(), "{bad}");
    }
    let deep = "\"k\" {".repeat(40) + &"}".repeat(40);
    assert!(library::parse_vdf(&deep).is_err());
}

#[test]
fn library_scan_lists_installed_games_with_covers_and_skips_tools() {
    let steam = scratch();
    let store = scratch();
    let apps = steam.join("steamapps");
    write(
        &apps.join("appmanifest_570.acf"),
        &acf(570, "Dota 2", "dota 2 beta", 4),
    );
    write(
        &apps.join("appmanifest_440.acf"),
        &acf(440, "Team Fortress 2", "Team Fortress 2", 6),
    );
    write(
        &apps.join("appmanifest_10.acf"),
        &acf(10, "Downloading", "cs", 1026 & !4),
    );
    write(
        &apps.join("appmanifest_228980.acf"),
        &acf(
            228980,
            "Steamworks Common Redistributables",
            "Steamworks Shared",
            4,
        ),
    );
    write(
        &apps.join("appmanifest_99.acf"),
        &acf(99, "Proton 9.0", "Proton 9.0", 4),
    );
    write(&apps.join("appmanifest_7.acf"), &acf(7, "Escape", "..", 4));
    write(&apps.join("appmanifest_8.acf"), "garbage {");
    // Second library folder inside the Steam dir (guest path), one outside (skipped).
    write(
        &apps.join("libraryfolders.vdf"),
        "\"libraryfolders\" { \"0\" { \"path\" \"/mnt/steam\" } \"1\" { \"path\" \"/mnt/steam/extra\" } \"2\" { \"path\" \"/sdcard/Steam\" } \"3\" { \"path\" \"/mnt/steam/../x\" } }",
    );
    write(
        &steam.join("extra/steamapps/appmanifest_620.acf"),
        &acf(620, "Portal 2", "Portal 2", 4),
    );
    write(
        &steam.join("appcache/librarycache/570_library_600x900.jpg"),
        "jpg",
    );
    write(
        &steam.join("appcache/librarycache/620/abc123/library_600x900.jpg"),
        "jpg",
    );
    write(&steam.join("appcache/librarycache/440/header.jpg"), "jpg");

    let games = library::scan(&steam, &store).unwrap();
    let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["570", "620", "440"]);
    assert_eq!(games[0].title, "Dota 2");
    assert_eq!(games[0].launch_uri, "steam://rungameid/570");
    // Path equality compares components, so `/` and `\\` separators agree on Windows hosts too.
    assert_eq!(
        Path::new(&games[0].install_dir),
        apps.join("common/dota 2 beta")
    );
    assert_eq!(
        games[0].cover.as_deref().map(Path::new),
        Some(
            steam
                .join("appcache/librarycache/570_library_600x900.jpg")
                .as_path()
        )
    );
    assert_eq!(
        games[1].cover.as_deref().map(Path::new),
        Some(
            steam
                .join("appcache/librarycache/620/abc123/library_600x900.jpg")
                .as_path()
        )
    );
    assert_eq!(
        games[2].cover.as_deref().map(Path::new),
        Some(steam.join("appcache/librarycache/440/header.jpg").as_path())
    );
    assert!(games.iter().all(|g| g.last_launched.is_none()));

    // Quick launch order: most recent first, then by title.
    library::record_launch(&store, "440", 2_000).unwrap();
    library::record_launch(&store, "620", 1_000).unwrap();
    let ids: Vec<String> = library::scan(&steam, &store)
        .unwrap()
        .into_iter()
        .map(|g| g.id)
        .collect();
    assert_eq!(ids, ["440", "620", "570"]);
    assert!(library::record_launch(&store, "../x", 1).is_err());
    assert!(library::record_launch(&store, "", 1).is_err());
}

#[test]
fn library_scan_of_a_missing_steam_dir_is_empty_and_corrupt_recents_are_reported() {
    let store = scratch();
    assert!(
        library::scan(&store.join("no-steam"), &store)
            .unwrap()
            .is_empty()
    );
    write(&store.join("library/recent.json"), "{");
    assert!(library::scan(&store.join("no-steam"), &store).is_err());
}

#[test]
fn steam_launch_args_only_for_app_ids() {
    assert_eq!(
        library::steam_launch_args(Some("570")),
        ["steam://rungameid/570"]
    );
    assert!(library::steam_launch_args(Some("my-game")).is_empty());
    assert!(library::steam_launch_args(Some("0")).is_empty());
    assert!(library::steam_launch_args(None).is_empty());
}

#[test]
fn frame_gen_config_roundtrips_json_and_emits_env() {
    let default_json = serde_json::to_string(&GameConfig::default()).unwrap();
    assert!(
        !default_json.contains("frameGen"),
        "default Off must be omitted: {default_json}"
    );

    let cfg_2x = GameConfig {
        frame_gen: crate::game_config::FrameGenMode::X2,
        ..GameConfig::default()
    };
    let json = serde_json::to_string(&cfg_2x).unwrap();
    assert!(json.contains("\"frameGen\":\"2x\""), "got {json}");
    let parsed: GameConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.frame_gen, crate::game_config::FrameGenMode::X2);
    assert!(cfg_2x.env_for(Some(Translator::Fex)).contains(&(
        crate::game_config::FRAME_GEN_ENV.to_owned(),
        "2x".to_owned()
    )));

    let cfg_auto = GameConfig {
        frame_gen: crate::game_config::FrameGenMode::Adaptive,
        ..GameConfig::default()
    };
    let auto_json = serde_json::to_string(&cfg_auto).unwrap();
    assert!(
        auto_json.contains("\"frameGen\":\"auto\""),
        "got {auto_json}"
    );
    let parsed_auto: GameConfig = serde_json::from_str(&auto_json).unwrap();
    assert_eq!(
        parsed_auto.frame_gen,
        crate::game_config::FrameGenMode::Adaptive
    );
    assert!(cfg_auto.env_for(Some(Translator::Fex)).contains(&(
        crate::game_config::FRAME_GEN_ENV.to_owned(),
        "auto".to_owned()
    )));

    // Saved "3x" profiles select adaptive frame generation.
    let cfg_legacy_3x: GameConfig = serde_json::from_str(r#"{"frameGen":"3x"}"#).unwrap();
    assert_eq!(
        cfg_legacy_3x.frame_gen,
        crate::game_config::FrameGenMode::Adaptive
    );
    assert!(cfg_legacy_3x.env_for(Some(Translator::Fex)).contains(&(
        crate::game_config::FRAME_GEN_ENV.to_owned(),
        "auto".to_owned()
    )));
}

#[test]
fn resolution_is_validated_and_exported_to_the_wine_script() {
    assert_eq!(parse_resolution("1280x720"), Some((1280, 720)));
    for bad in [
        "1280X720",
        "0x0",
        "100x100",
        "08000x720",
        "1280x",
        "x720",
        "1280x720x1",
        "99999x720",
    ] {
        assert_eq!(parse_resolution(bad), None, "{bad}");
    }
    let config = GameConfig {
        resolution: Some("1600x900".into()),
        ..GameConfig::default()
    };
    config.validate(GuestProfile::Steam).unwrap();
    assert!(
        config
            .env_for(Some(Translator::Fex))
            .contains(&(RESOLUTION_ENV.to_owned(), "1600x900".to_owned()))
    );
    let bad = GameConfig {
        resolution: Some("huge".into()),
        ..GameConfig::default()
    };
    assert!(bad.validate(GuestProfile::Steam).is_err());
    let root = scratch();
    let store = Store::open(&root).unwrap();
    store
        .save_game_config(GuestProfile::Steam, "570", &config)
        .unwrap();
    assert_eq!(
        store.game_config(GuestProfile::Steam, "570").unwrap(),
        Some(config)
    );
    assert!(crate::guest_scripts::WINE_SHIM.contains("/desktop=lunet,$size"));
}

#[test]
fn default_input_profile_is_valid_and_resolves_codes() {
    let p = InputProfile::default();
    p.validate().unwrap();
    let controls = p.resolved_controls();
    let a = controls.iter().find(|c| c["id"] == "A").unwrap();
    assert_eq!(a["kind"], "button");
    assert_eq!(a["keyCode"], 96);
    let stick = controls.iter().find(|c| c["id"] == "RSTICK").unwrap();
    assert_eq!(
        (stick["axisX"].as_i64(), stick["axisY"].as_i64()),
        (Some(11), Some(14))
    );
}

#[test]
fn input_profile_remap_applies_to_pad_and_on_screen_buttons() {
    let mut p = InputProfile::default();
    p.remap.insert("A".into(), "B".into());
    p.remap.insert("X".into(), "X".into());
    p.validate().unwrap();
    assert_eq!(p.remap_codes(), [(96, 97)].into());
    let controls = p.resolved_controls();
    assert_eq!(
        controls.iter().find(|c| c["id"] == "A").unwrap()["keyCode"],
        97
    );
}

#[test]
fn input_profile_validation_rejects_bad_layouts() {
    let ok = InputProfile::default();
    let mut cases: Vec<InputProfile> = Vec::new();
    let mut p = ok.clone();
    p.remap.insert("A".into(), "TURBO".into());
    cases.push(p);
    let mut p = ok.clone();
    p.controls.push(VirtualControl {
        id: "A".into(),
        x: 0.5,
        y: 0.5,
        size: 0.1,
        label: None,
        ..VirtualControl::default()
    });
    cases.push(p);
    let mut p = ok.clone();
    p.controls[0].x = 1.5;
    cases.push(p);
    let mut p = ok.clone();
    p.controls[0].size = 0.9;
    cases.push(p);
    let mut p = ok.clone();
    p.controls[0].label = Some("a very long label".into());
    cases.push(p);
    let mut p = ok.clone();
    p.opacity = 0.0;
    cases.push(p);
    let mut p = ok.clone();
    p.version = 2;
    cases.push(p);
    let mut p = ok.clone();
    p.controls.push(VirtualControl {
        id: "MODE".into(),
        x: 0.5,
        y: 0.5,
        size: 0.1,
        label: None,
        ..VirtualControl::default()
    });
    cases.push(p);
    for (i, p) in cases.iter().enumerate() {
        assert!(p.validate().is_err(), "case {i}");
    }
}

#[test]
fn input_profiles_fall_back_from_game_to_default_to_built_in() {
    let root = scratch();
    let (p, source) = input_profile::load(&root, Some("570")).unwrap();
    assert_eq!(
        (p, source),
        (InputProfile::default(), ProfileSource::BuiltIn)
    );
    let default = InputProfile {
        opacity: 0.8,
        ..InputProfile::default()
    };
    input_profile::save(&root, None, &default).unwrap();
    assert_eq!(
        input_profile::load(&root, Some("570")).unwrap(),
        (default.clone(), ProfileSource::Default)
    );
    let game = InputProfile {
        show_controls: false,
        ..InputProfile::default()
    };
    input_profile::save(&root, Some("570"), &game).unwrap();
    assert_eq!(
        input_profile::load(&root, Some("570")).unwrap(),
        (game, ProfileSource::Game)
    );
    input_profile::remove(&root, Some("570")).unwrap();
    assert_eq!(
        input_profile::load(&root, Some("570")).unwrap().1,
        ProfileSource::Default
    );
    assert!(input_profile::save(&root, Some("../x"), &default).is_err());
    assert!(input_profile::save(&root, Some("default"), &default).is_err());
    let mut invalid = default.clone();
    invalid.opacity = 3.0;
    assert!(input_profile::save(&root, None, &invalid).is_err());
    fs::write(root.join("input/default.json"), "{").unwrap();
    assert!(input_profile::load(&root, None).is_err());
}

#[test]
fn dpad_controls_get_short_labels_that_fit() {
    assert_eq!(default_label("DPAD_UP"), "↑");
    assert_eq!(default_label("DPAD_LEFT"), "←");
    assert_eq!(default_label("SELECT"), "SEL");
    assert_eq!(default_label("A"), "A");
    let controls = InputProfile::default().resolved_controls();
    // Sticks draw no text; every button label is short enough for its circle.
    for c in controls.iter().filter(|c| c["kind"] == "button") {
        let label = c["label"].as_str().unwrap_or_default();
        assert!(label.chars().count() <= 5, "{c}");
    }
    let up = controls.iter().find(|c| c["id"] == "DPAD_UP").unwrap();
    assert_eq!(up["label"], "↑");
}
