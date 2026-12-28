use super::*;
use serde_json::{Value, json};

fn stream_spec() -> Value {
    json!({
        "kind": "pcStream",
        "endpoint": "192.168.1.20:47990",
        "hostFingerprint": "sha256:00",
        "subscriberId": "lunet-phone",
        "mime": "video/avc",
        "mediaProfile": "sdr8_bt709_limited_420",
        "videoSessionId": u64::MAX.to_string(),
        "audioSessionId": "7",
        "width": 1920,
        "height": 1080,
        "fpsNumerator": 60,
        "fpsDenominator": 1,
        "downloadLimitBps": 0,
        "decoderKind": 1,
        "inputCapabilities": {
            "version": 1,
            "allowGamepadInput": true,
            "allowKeyboardMouseInput": false
        }
    })
}

fn resolve(spec: Value) -> Result<StreamLaunch, String> {
    match LaunchSpec::parse(&spec.to_string())? {
        LaunchSpec::PcStream(spec) => (*spec).resolve(),
        LaunchSpec::LinuxGuest(spec) => Err(format!("expected a PC streaming spec, got {spec:?}")),
    }
}

#[test]
fn stream_spec_resolves_full_width_session_identities_and_exact_target() {
    let launch = resolve(stream_spec()).unwrap();
    assert_eq!(
        (
            launch.server_addr,
            launch.video_session.get(),
            launch.audio_session.map(NonZeroU64::get),
            launch.download_limit_bps,
            launch.capabilities.target(),
            launch.rendered_outcome,
            launch.input_capabilities.is_some(),
        ),
        (
            "192.168.1.20:47990".parse().unwrap(),
            u64::MAX,
            Some(7),
            None,
            LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap(),
            LunetDecoderProbeOutcome::HardwareSurfaceReady,
            true,
        )
    );
}

#[test]
fn stream_spec_rejects_values_the_receiver_cannot_honor() {
    let cases = [
        ("mime", json!("video/x-pyrowave")),
        ("mediaProfile", json!("sdr8_bt709_full_444")),
        ("videoSessionId", json!("0")),
        ("videoSessionId", json!("-1")),
        ("decoderKind", json!(0)),
        ("width", json!(0)),
        ("endpoint", json!("not-an-endpoint")),
    ];
    for (field, value) in cases {
        let mut spec = stream_spec();
        spec[field] = value;
        assert!(resolve(spec).is_err(), "{field} should be rejected");
    }
}

#[test]
fn launch_spec_rejects_unknown_fields_kinds_and_oversized_text() {
    let mut extra = stream_spec();
    extra["clientPrivateKeyPkcs8Der"] = json!("AAAA");
    assert!(LaunchSpec::parse(&extra.to_string()).is_err());
    assert!(LaunchSpec::parse(r#"{"kind":"linuxLocal"}"#).is_err());
    let oversized = " ".repeat(MAX_LAUNCH_SPEC_BYTES + 1);
    assert!(LaunchSpec::parse(&oversized).is_err());
}

fn linux_spec() -> Value {
    json!({
        "kind": "linuxGuest",
        "nativeLibDir": "/data/app/lunet/lib/arm64",
        "runtimeDir": "/data/user/0/com.langame.lunet/files/run",
        "tmpDir": "/data/user/0/com.langame.lunet/cache/tmp",
        "components": {
            "root": "/data/user/0/com.langame.lunet/files/components",
            "catalog": "{\"schema\":1,\"components\":[]}",
            "abi": "arm64-v8a"
        },
        "guest": { "vkcube": { "program": ["/usr/bin/vkcube", "--wsi", "wayland"] } }
    })
}

fn linux(spec: Value) -> Result<LinuxGuestLaunchSpec, String> {
    match LaunchSpec::parse(&spec.to_string())? {
        LaunchSpec::LinuxGuest(spec) => spec.validate().map(|()| *spec),
        _ => Err("not a linux guest spec".to_owned()),
    }
}

#[test]
fn linux_guest_spec_parses_vkcube_and_steam() {
    let spec = linux(linux_spec()).expect("vkcube");
    assert_eq!(
        spec.guest,
        LinuxGuestProgram::Vkcube {
            program: vec!["/usr/bin/vkcube".into(), "--wsi".into(), "wayland".into()]
        }
    );
    let mut steam = linux_spec();
    steam["guest"] = json!({ "steam": { "hostSteamDir": "/storage/emulated/0/Steam" } });
    assert_eq!(
        linux(steam).expect("steam").guest,
        LinuxGuestProgram::Steam {
            host_steam_dir: "/storage/emulated/0/Steam".into(),
            game: None,
            action: None,
            proton_install: None,
        }
    );
}

#[test]
fn linux_guest_spec_stream_available_defaults_false_and_can_be_set() {
    assert!(!linux(linux_spec()).expect("default").stream_available);
    let mut mapped = linux_spec();
    mapped["streamAvailable"] = serde_json::json!(true);
    assert!(linux(mapped).expect("mapped host").stream_available);
}

#[test]
fn linux_guest_spec_rejects_bad_input() {
    let mut relative = linux_spec();
    relative["components"]["root"] = json!("files/components");
    assert!(linux(relative).unwrap_err().contains("components.root"));
    let mut no_catalog = linux_spec();
    no_catalog["components"]["catalog"] = json!("");
    assert!(linux(no_catalog).unwrap_err().contains("catalog.json"));
    // The LocalGuestPlaybackSource bundle fields are gone from this path.
    let mut legacy = linux_spec();
    legacy["bundle"] = json!("/data/rootfs.tar.zst");
    assert!(linux(legacy).is_err());
    let mut empty = linux_spec();
    empty["guest"] = json!({ "vkcube": { "program": [] } });
    assert!(linux(empty).unwrap_err().contains("empty"));
    let mut steam = linux_spec();
    steam["guest"] = json!({ "steam": { "hostSteamDir": "Steam" } });
    assert!(linux(steam).is_err());
    let mut unknown = linux_spec();
    unknown["extra"] = json!(1);
    assert!(linux(unknown).is_err());
    let mut wine = linux_spec();
    wine["guest"] = json!({ "wine": {} });
    assert!(linux(wine).is_err());
}

#[test]
fn linux_guest_spec_rejects_obsolete_gpu_override() {
    assert!(linux(linux_spec()).is_ok());
    for value in [json!(true), json!(false), json!("true")] {
        let mut legacy = linux_spec();
        legacy["localGpuTrial"] = value;
        assert!(linux(legacy).is_err());
    }
}

#[test]
fn linux_guest_spec_parses_optional_engineering_guest_env() {
    assert!(linux(linux_spec()).expect("default").engineering_guest_env.is_none());
    let mut with_env = linux_spec();
    with_env["engineeringGuestEnv"] = json!("LUNET_WSI_DMABUF_DEBUG=1\n");
    assert_eq!(
        linux(with_env).expect("with env").engineering_guest_env.as_deref(),
        Some("LUNET_WSI_DMABUF_DEBUG=1\n")
    );
}

fn bundle_steam_spec(game: Option<&str>) -> Value {
    let mut spec = linux_spec();
    spec.as_object_mut().unwrap().remove("components");
    spec["rootfsBundle"] = json!("/data/user/0/com.langame.lunet/files/lunet-rootfs-steamos-aarch64.tar.zst");
    spec["rootfsSha256"] = json!("a".repeat(64));
    spec["rootfsDir"] = json!("/data/user/0/com.langame.lunet/files/guest/rootfs-steamos");
    let mut steam = json!({ "hostSteamDir": "/data/user/0/com.langame.lunet/files/steam" });
    if let Some(game) = game {
        steam["game"] = json!(game);
    }
    spec["guest"] = json!({ "steam": steam });
    spec
}

/// Silent drop 1: bundle mode has no `components`, so `components.game` never reached Steam.
#[test]
fn bundle_mode_steam_launch_keeps_the_app_id() {
    let spec = linux(bundle_steam_spec(Some("570"))).expect("bundle steam");
    assert!(spec.components.is_none());
    let game = spec.guest.steam_game(None);
    assert_eq!(game, Some("570"));
    assert_eq!(
        spec.guest.steam_client_args(None),
        vec!["steam://rungameid/570".to_owned()]
    );
    let plain = linux(bundle_steam_spec(None)).expect("no game");
    assert_eq!(plain.guest.steam_game(None), None);
    assert!(plain.guest.steam_client_args(None).is_empty());
    // Component mode without program game still honours components.game (older Kotlin).
    assert_eq!(plain.guest.steam_game(Some("440")), Some("440"));
    assert_eq!(plain.guest.steam_client_args(Some("440")), ["steam://rungameid/440"]);
}

#[test]
fn steam_proton_setup_keeps_game_pins_and_is_limited_to_two_official_tools() {
    let mut raw = linux_spec();
    raw["guest"] = json!({"steam":{"hostSteamDir":"/files/steam", "game":"1384160"}});
    raw["components"]["game"] = json!("1384160");
    for id in ["4628740","4185400"] {
        raw["guest"]["steam"]["protonInstall"] = json!(id);
        let launch = linux(raw.clone()).unwrap();
        assert_eq!(launch.guest.steam_game(None), Some("1384160"));
        assert_eq!(launch.guest.steam_client_args(None), [format!("steam://install/{id}")]);
    }
    for id in ["570", "04628740", "4185400/1", "4185400 -dev"] {
        raw["guest"]["steam"]["protonInstall"] = json!(id);
        assert!(linux(raw.clone()).is_err());
    }
    raw["guest"]["steam"]["protonInstall"] = json!("4185400");
    raw["guest"]["steam"]["game"] = json!("570");
    assert!(linux(raw.clone()).is_err());
    raw["guest"]["steam"]["game"] = Value::Null;
    assert!(linux(raw).is_err());
}

#[test]
fn steam_actions_target_the_client_without_a_game_pin() {
    for (action, uri) in [
        (json!({"kind": "install", "appId": "1"}), "steam://install/1"),
        (json!({"kind": "install", "appId": "4294967295"}), "steam://install/4294967295"),
        (json!({"kind": "downloads"}), "steam://open/downloads"),
        (
            json!({"kind": "controllerConfig", "appId": "620", "layoutId": "18446744073709551615"}),
            "steam://controllerconfig/620/18446744073709551615",
        ),
    ] {
        let components = local_spec("steam", json!({"hostSteamDir": "/steam"}));
        for mut raw in [components, bundle_steam_spec(None)] {
            raw["guest"]["steam"]["action"] = action.clone();
            let spec = linux(raw.clone()).expect("client request");
            assert_eq!(spec.guest.steam_game(None), None);
            assert_eq!(spec.guest.steam_client_args(None), [uri]);
            raw["guest"]["steam"]["game"] = json!("620");
            assert!(linux(raw).is_err(), "action must not start a game");
        }
        let mut pinned = local_spec("steam", json!({"hostSteamDir": "/steam", "action": action}));
        pinned["components"]["game"] = json!("620");
        assert!(linux(pinned).is_err(), "action must not use a component game pin");
    }
}

#[test]
fn steam_actions_reject_noncanonical_app_ids_and_extra_commands() {
    let rejected = |action: Value| {
        let raw = local_spec("steam", json!({"hostSteamDir": "/steam", "action": action}));
        assert!(linux(raw).is_err(), "unexpectedly accepted {action}");
    };
    for id in ["", "0", "+1", "-1", "01", " 1", "1\n", "4294967296", "1/2", "１", "1 -dev"] {
        rejected(json!({"kind": "install", "appId": id}));
    }
    for id in ["", "0", "01", "+1", "2/3", "4 -dev", "18446744073709551616"] {
        rejected(json!({"kind": "controllerConfig", "appId": "620", "layoutId": id}));
    }
    rejected(json!({"kind": "controllerConfig", "appId": "0", "layoutId": "2"}));
    rejected(json!({"kind": "install"}));
    rejected(json!({"kind": "install", "appId": 620}));
    rejected(json!({"kind": "install", "appId": "620", "args": ["-dev"]}));
    rejected(json!({"kind": "downloads", "appId": "620"}));
    rejected(json!({"kind": "downloads", "uri": "steam://open/console"}));
    rejected(json!({"kind": "open", "uri": "steam://open/downloads"}));
    rejected(json!("steam://install/620"));
}

fn local_spec(kind: &str, local: Value) -> Value {
    let mut spec = linux_spec();
    spec["runtimeDir"] = json!("/data/user/0/com.langame.lunet/files/guest/run");
    spec["guest"] = json!({ kind: local });
    spec
}

#[test]
fn local_app_specs_parse_and_keep_the_bind_whitelist() {
    let host = "/data/user/0/com.langame.lunet/files/library/local/0123456789abcdef";
    let wine = linux(local_spec(
        "wineApp",
        json!({ "gameId": "0123456789abcdef", "hostDir": host, "exe": "Game/Game.exe" }),
    ))
    .expect("wineApp");
    assert!(matches!(wine.guest, LinuxGuestProgram::WineApp(ref a) if a.exe == "Game/Game.exe"));
    let linux_app = linux(local_spec(
        "linuxApp",
        json!({ "gameId": "0123456789abcdef", "hostDir": host, "exe": "game.x86_64", "arch": "x86_64" }),
    ))
    .expect("linuxApp");
    assert!(matches!(linux_app.guest, LinuxGuestProgram::LinuxApp(_)));
    assert!(
        linux(local_spec(
            "wineApp",
            json!({ "gameId": "0123456789abcdef", "hostDir": "/storage/emulated/0/Games", "exe": "G.exe" }),
        ))
        .is_err()
    );
    let mut bundle = bundle_steam_spec(None);
    bundle["runtimeDir"] = json!("/data/user/0/com.langame.lunet/files/guest/run");
    bundle["guest"] = json!({ "wineApp": { "gameId": "0123456789abcdef", "hostDir": host, "exe": "G.exe" } });
    assert!(linux(bundle).is_err(), "imported games need the component store");
}

#[test]
fn desktop_spec_needs_the_component_store() {
    let ok = linux(local_spec("desktop", json!({}))).expect("desktop");
    assert_eq!(ok.guest, LinuxGuestProgram::Desktop {});
    assert!(linux(local_spec("desktop", json!({ "epicLauncher": true }))).is_err());
    assert!(linux(local_spec("desktop", json!({ "epicLauncher": "/bin/sh" }))).is_err());
    assert!(linux(local_spec("desktop", json!({ "program": ["/x"] }))).is_err());
    let mut bundle = local_spec("desktop", json!({}));
    bundle["rootfsBundle"] = json!("/data/x.tar.zst");
    bundle["rootfsSha256"] = json!("0".repeat(64));
    bundle["rootfsDir"] = json!("/data/rootfs");
    assert!(linux(bundle).is_err());
}

#[test]
fn steam_direct_spec_needs_components_an_absolute_steam_dir_and_an_app_id() {
    let steam = "/data/user/0/com.langame.lunet/files/steam";
    let ok = linux(local_spec("steamDirect", json!({ "hostSteamDir": steam, "game": "620" })))
        .expect("steamDirect");
    assert!(matches!(ok.guest, LinuxGuestProgram::SteamDirect { ref game, .. } if game == "620"));
    assert_eq!(ok.guest.steam_game(None), None, "no Steam client argv for a direct launch");
    assert!(ok.guest.steam_client_args(Some("620")).is_empty());
    for bad in [
        json!({ "hostSteamDir": "steam", "game": "620" }),
        json!({ "hostSteamDir": steam, "game": "0620" }),
        json!({ "hostSteamDir": steam, "game": "abc" }),
        json!({ "hostSteamDir": steam }),
    ] {
        assert!(linux(local_spec("steamDirect", bad.clone())).is_err(), "{bad}");
    }
    let mut bundle = local_spec("steamDirect", json!({ "hostSteamDir": steam, "game": "620" }));
    bundle["rootfsBundle"] = json!("/data/x.tar.zst");
    bundle["rootfsSha256"] = json!("0".repeat(64));
    bundle["rootfsDir"] = json!("/data/rootfs");
    assert!(linux(bundle).is_err());
}
#[test]
fn local_and_epic_direct_specs_need_components_an_absolute_dir_and_a_single_part_id() {
    let games = "/storage/emulated/0/Android/data/com.langame.lunet/files/games";
    let local = linux(local_spec("localDirect", json!({ "hostGamesDir": games, "game": "Hollow Knight" })))
        .expect("localDirect");
    assert!(matches!(local.guest, LinuxGuestProgram::LocalDirect { ref game, .. } if game == "Hollow Knight"));
    assert_eq!(local.guest.steam_game(Some("620")), None, "never a Steam client argv");
    let epic = linux(local_spec("epicDirect", json!({ "hostEpicDir": "/data/epic", "game": "Turaco" })))
        .expect("epicDirect");
    assert!(matches!(epic.guest, LinuxGuestProgram::EpicDirect { ref game, .. } if game == "Turaco"));
    for (kind, bad) in [
        ("localDirect", json!({ "hostGamesDir": "games", "game": "G" })),
        ("localDirect", json!({ "hostGamesDir": games, "game": "" })),
        ("localDirect", json!({ "hostGamesDir": games, "game": "../x" })),
        ("localDirect", json!({ "hostGamesDir": games, "game": ".." })),
        ("epicDirect", json!({ "hostEpicDir": "/data/epic", "game": "a\\b" })),
        ("epicDirect", json!({ "hostEpicDir": "/data/epic" })),
        ("epicDirect", json!({ "hostEpicDir": "/data/epic", "game": "G", "args": ["-x"] })),
    ] {
        assert!(linux(local_spec(kind, bad.clone())).is_err(), "{kind} {bad}");
    }
    let mut bundle = local_spec("epicDirect", json!({ "hostEpicDir": "/data/epic", "game": "Turaco" }));
    bundle["rootfsBundle"] = json!("/data/x.tar.zst");
    bundle["rootfsSha256"] = json!("0".repeat(64));
    bundle["rootfsDir"] = json!("/data/rootfs");
    assert!(linux(bundle).is_err());
}
