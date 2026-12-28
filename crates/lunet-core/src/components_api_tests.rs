use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::handle;
use lunet_components::tier::GpuTier;

fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-core-components-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

// SHA-256 of b"abc".
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn catalog() -> String {
    json!({"schema": 1, "components": [
        {"id": "turnip", "slot": "vulkanDriver", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "turnip.zst", "source": "main", "gpuTiers": ["adrenoA7xx"], "entry": "icd.json"},
    ]})
    .to_string()
}

fn call(req: Value, tier: GpuTier) -> Result<Value, String> {
    handle(&req.to_string(), || tier).map(|s| serde_json::from_str(&s).unwrap())
}

#[test]
fn settings_and_recommendation_resolve_the_same_installed_steam_game() {
    let root = scratch();
    let steam = root.join("card/steam");
    let apps = steam.join("steamapps");
    let sub = steam.join("library2/steamapps");
    let install = sub.join("common/My Game");
    fs::create_dir_all(&apps).unwrap();
    fs::create_dir_all(&install).unwrap();
    fs::write(apps.join("libraryfolders.vdf"), r#""libraryfolders" { "1" { "path" "/opt/steam/library2" } }"#).unwrap();
    fs::write(sub.join("appmanifest_77777.acf"),
        r#""AppState" { "appid" "77777" "StateFlags" "4" "installdir" "My Game" }"#).unwrap();
    fs::write(install.join("UnityPlayer.dll"), []).unwrap();
    let mut req = json!({
        "op": "suggestGameConfig", "profile": "steam", "game": "77777", "root": root.join("components"),
        "steamDirs": [root.join("missing"), steam],
    });
    assert_eq!(call(req.clone(), GpuTier::AdrenoA7xx).unwrap()["engine"], "unity");
    req["op"] = "gameConfig".into();
    let client = call(req.clone(), GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(client["automatic"], false);
    req["windowsLaunch"] = true.into();
    let direct = call(req.clone(), GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(direct["custom"], false);
    assert_eq!(direct["automatic"], true);
    assert_eq!(direct["config"]["fpsLimit"], 60);
    req["game"] = "88888".into();
    assert_eq!(call(req, GpuTier::AdrenoA7xx).unwrap()["automatic"], false);
}

#[test]
fn full_flow_through_the_bridge() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let base = json!({"root": root_s, "catalog": catalog(), "abi": "arm64-v8a",
        "sources": r#"{"sources":{"main":"https://mirror.invalid/c"}}"#, "id": "turnip"});
    let with = |op: &str, extra: Value| {
        let mut r = base.clone();
        r["op"] = op.into();
        for (k, v) in extra.as_object().unwrap() {
            r[k] = v.clone();
        }
        r
    };

    let status = call(with("status", json!({})), GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(status["readiness"], "needsComponents");
    assert_eq!(status["profiles"]["steam"], "needsComponents");
    assert_eq!(
        status["slots"][2]["candidates"][0]["sourceConfigured"],
        true
    );

    let offset = call(with("offset", json!({})), GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(offset["offset"], 0);
    assert_eq!(offset["url"], "https://mirror.invalid/c/turnip.zst");
    fs::write(offset["part"].as_str().unwrap(), b"ab").unwrap();
    assert_eq!(
        call(with("offset", json!({})), GpuTier::AdrenoA7xx).unwrap()["offset"],
        2
    );

    let decision = call(
        with(
            "decide",
            json!({"status": 206, "contentRange": "bytes 2-2/3", "requested": 2}),
        ),
        GpuTier::AdrenoA7xx,
    );
    assert_eq!(decision.unwrap()["decision"], "append");
    assert!(
        call(
            with(
                "decide",
                json!({"status": 206, "contentRange": "bytes 0-2/3", "requested": 2})
            ),
            GpuTier::AdrenoA7xx
        )
        .is_err()
    );
    // The mismatch discarded the part, so the download restarts.
    assert_eq!(
        call(with("offset", json!({})), GpuTier::AdrenoA7xx).unwrap()["offset"],
        0
    );

    let part = call(with("offset", json!({})), GpuTier::AdrenoA7xx).unwrap()["part"]
        .as_str()
        .unwrap()
        .to_owned();
    fs::write(&part, b"abX").unwrap();
    assert!(
        call(with("install", json!({})), GpuTier::AdrenoA7xx)
            .unwrap_err()
            .contains("SHA-256")
    );

    call(with("offset", json!({})), GpuTier::AdrenoA7xx).unwrap();
    fs::write(&part, b"abc").unwrap();
    call(with("install", json!({})), GpuTier::AdrenoA7xx).unwrap();
    let status = call(with("status", json!({})), GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(status["slots"][2]["active"], "turnip");
    // Still missing a rootfs.
    assert_eq!(status["readiness"], "needsComponents");
    assert_eq!(
        call(with("status", json!({})), GpuTier::AdrenoA6xx).unwrap()["readiness"],
        "needsComponents"
    );
    assert_eq!(
        call(with("status", json!({})), GpuTier::Other).unwrap()["readiness"],
        "unsupported"
    );
    assert!(
        call(
            with("select", json!({"slot": "vulkanDriver"})),
            GpuTier::Mali
        )
        .is_err()
    );
    assert_eq!(
        call(with("recover", json!({})), GpuTier::Other).unwrap()["recovery"],
        "clean"
    );
}

#[test]
fn missing_configuration_is_reported_not_invented() {
    let root = scratch();
    let req = json!({"op": "status", "root": root.to_string_lossy(), "abi": "arm64-v8a"});
    let status = call(req, GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(status["catalogConfigured"], false);
    assert_eq!(status["readiness"], "needsComponents");

    let req = json!({"op": "offset", "root": root.to_string_lossy(), "abi": "arm64-v8a", "catalog": catalog(), "id": "turnip"});
    assert_eq!(call(req, GpuTier::AdrenoA7xx).unwrap_err(), "未配置下载源");
    assert!(
        call(
            json!({"op": "nope", "root": root.to_string_lossy()}),
            GpuTier::Other
        )
        .is_err()
    );
}

#[test]
fn per_game_configuration_through_the_bridge() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let req = |op: &str, extra: Value| {
        let mut r = json!({"op": op, "root": root_s, "profile": "steam", "game": "570"});
        for (k, v) in extra.as_object().unwrap() {
            r[k] = v.clone();
        }
        call(r, GpuTier::AdrenoA7xx)
    };
    let got = req("gameConfig", json!({})).unwrap();
    assert_eq!(got["custom"], false);
    assert_eq!(got["config"], json!({}));

    let config = json!({"translator": "box64", "preset": "stable", "components": {"vulkanDriver": "turnip"},
        "vkd3d": false, "separatePrefix": true, "env": {"DXVK_HUD": "fps"}});
    req(
        "setGameConfig",
        json!({"config": config, "catalog": catalog(), "abi": "arm64-v8a"}),
    )
    .unwrap();
    let got = req("gameConfig", json!({})).unwrap();
    assert_eq!(got["custom"], true);
    assert_eq!(got["config"], config);
    let mut trial = json!({"game": "571", "driver": "mali|panvk", "config": {"fpsLimit": 40},
        "digests": {}, "versions": {}});
    let restore = |candidate: &Value| req(
        "restoreGameTrial", json!({"config": candidate, "catalog": catalog(), "abi": "arm64-v8a"}),
    );
    assert!(restore(&trial).is_err());
    trial["game"] = json!("570");
    trial["config"]["components"] = json!({"dxvk":"dxvk-1"});
    assert!(restore(&trial).is_err());
    assert_eq!(req("gameConfig", json!({})).unwrap()["config"], config);

    // Refused: reserved env, unknown fields, wrong slot, unknown component, bad ids, bad profile.
    for (bad, catalog_too) in [
        (json!({"env": {"WINEPREFIX": "/x"}}), false),
        (json!({"translator": "fex", "bogus": 1}), false),
        (json!({"components": {"dxvk": "turnip"}}), true),
        (json!({"components": {"vulkanDriver": "nope"}}), true),
    ] {
        let mut extra = json!({"config": bad});
        if catalog_too {
            extra["catalog"] = json!(catalog());
            extra["abi"] = json!("arm64-v8a");
        }
        assert!(req("setGameConfig", extra).is_err());
    }
    assert!(
        call(
            json!({"op": "gameConfig", "root": root_s, "profile": "steam", "game": "../570"}),
            GpuTier::AdrenoA7xx
        )
        .is_err()
    );
    assert!(
        call(
            json!({"op": "gameConfig", "root": root_s, "profile": "windows", "game": "570"}),
            GpuTier::AdrenoA7xx
        )
        .is_err()
    );
    assert!(
        call(
            json!({"op": "gameConfig", "root": root_s, "game": "570"}),
            GpuTier::AdrenoA7xx
        )
        .is_err()
    );
    assert!(req("setGameConfig", json!({})).is_err());
    // The refused saves left the stored configuration alone.
    assert_eq!(req("gameConfig", json!({})).unwrap()["config"], config);

    assert_eq!(
        req("removeGameConfig", json!({})).unwrap()["removed"],
        "570"
    );
    assert_eq!(req("gameConfig", json!({})).unwrap()["custom"], false);
}

#[test]
fn upkeep_ops_through_the_bridge() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let base = json!({"root": root_s, "catalog": catalog(), "abi": "arm64-v8a", "id": "turnip"});
    let op = |name: &str, extra: Value| {
        let mut r = base.clone();
        r["op"] = json!(name);
        for (k, v) in extra.as_object().unwrap() {
            r[k] = v.clone();
        }
        call(r, GpuTier::AdrenoA7xx)
    };
    assert!(op("hold", json!({})).unwrap_err().contains("未安装"));
    let plan = op(
        "offset",
        json!({"sources": r#"{"sources":{"main":"https://mirror.invalid"}}"#}),
    )
    .unwrap();
    fs::write(plan["part"].as_str().unwrap(), b"abc").unwrap();
    op("install", json!({})).unwrap();
    assert_eq!(op("hold", json!({})).unwrap()["held"], "turnip");
    let status = op("status", json!({})).unwrap();
    let candidate = &status["slots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slot"] == "vulkanDriver")
        .unwrap()["candidates"][0];
    assert_eq!(candidate["held"], true);
    assert_eq!(op("unhold", json!({})).unwrap()["unheld"], "turnip");
    // Keep the bridge contract complete, including directory-form FEX and smoke payloads.
    let slots: std::collections::BTreeSet<_> = status["slots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|slot| slot["slot"].as_str().unwrap())
        .collect();
    assert_eq!(
        slots,
        [
            "rootfs", "rootfsSteam", "vulkanDriver", "dxvk", "vkd3d",
            "x86Emulator", "fexRootfs", "fexRootfsDir", "smokeHello", "wine",
            "rootfsDesktop", "fexDll", "steamProton",
        ].into_iter().collect()
    );

    fs::create_dir_all(root.join("caches/mesa")).unwrap();
    fs::write(root.join("caches/mesa/test.bin"), vec![0u8; 512]).unwrap();
    let usage = op("usage", json!({})).unwrap();
    assert!(usage["payloads"].as_u64().unwrap() >= 3);
    assert_eq!(usage["caches"].as_u64().unwrap(), 512);
    assert_eq!(
        usage["total"],
        usage["payloads"].as_u64().unwrap()
            + usage["trees"].as_u64().unwrap()
            + usage["downloads"].as_u64().unwrap()
            + usage["prefixes"].as_u64().unwrap()
            + usage["caches"].as_u64().unwrap()
    );
    assert!(op("gc", json!({})).unwrap()["freed"].is_u64());
    assert_eq!(op("clearCaches", json!({})).unwrap()["freed"], 512);
    assert_eq!(op("usage", json!({})).unwrap()["caches"], 0);

    // Per-game cache stats & clear leave shared Mesa caches intact while removing game-<id>.
    fs::create_dir_all(root.join("caches/mesa")).unwrap();
    fs::write(root.join("caches/mesa/shared.bin"), vec![0u8; 64]).unwrap();
    fs::create_dir_all(root.join("caches/dxvk/game-570")).unwrap();
    fs::write(root.join("caches/dxvk/game-570/state.dxvk-cache"), vec![0u8; 128]).unwrap();
    fs::create_dir_all(root.join("caches/vkd3d/game-570")).unwrap();
    fs::write(root.join("caches/vkd3d/game-570/vkd3d.bin"), vec![0u8; 256]).unwrap();
    let gstats = op("gameCacheStats", json!({"game": "570"})).unwrap();
    assert_eq!(gstats["dxvkBytes"], 128);
    assert_eq!(gstats["vkd3dBytes"], 256);
    assert_eq!(gstats["mesaBytes"], 64);
    assert_eq!(gstats["gameBytes"], 384);
    assert_eq!(op("clearGameCache", json!({"game": "570"})).unwrap()["freed"], 384);
    assert!(root.join("caches/mesa/shared.bin").is_file());
    assert_eq!(op("gameCacheStats", json!({"game": "570"})).unwrap()["gameBytes"], 0);
    assert_eq!(op("clearCaches", json!({})).unwrap()["freed"], 64);

    fs::create_dir_all(root.join("prefixes/steam/drive_c")).unwrap();
    assert!(op("resetPrefix", json!({})).is_err(), "profile required");
    assert_eq!(
        op("resetPrefix", json!({"profile": "steam"})).unwrap()["reset"],
        true
    );
    assert!(!root.join("prefixes/steam").exists());
    assert_eq!(
        op("resetPrefix", json!({"profile": "steam", "game": "570"})).unwrap()["reset"],
        false
    );
    assert!(op("resetPrefix", json!({"profile": "steam", "game": "../x"})).is_err());
    // A running session blocks both.
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::write(root.join("sessions/s1.json"), b"{}").unwrap();
    assert!(op("gc", json!({})).unwrap_err().contains("会话"));
    assert!(
        op("resetPrefix", json!({"profile": "steam"}))
            .unwrap_err()
            .contains("会话")
    );
}

#[test]
fn update_signature_has_its_own_domain_and_requires_one_key() {
    use lunet_components::signature::ed25519_dalek::{Signer, SigningKey};
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let key = SigningKey::from_bytes(&[45; 32]);
    let public = hex(key.verifying_key().as_bytes());
    let manifest = "{\"notes\":\"驱动更新\"}\n";
    let verify = |text: &str, keys: Value, signature: String| {
        let req = json!({ "op":"verifyUpdate", "root":scratch(), "catalog":text,
                          "trustedKeys":keys.to_string(), "signature":signature });
        call(req, GpuTier::Other)
    };
    let signature = hex(&key.sign(format!("lunet-update-v1\0{manifest}").as_bytes()).to_bytes());
    assert_eq!(verify(manifest, json!([public]), signature.clone()).unwrap(), json!({"verified":true}));
    assert!(verify(manifest.trim(), json!([public]), signature.clone()).is_err());
    assert!(verify(manifest, json!([]), signature.clone()).is_err());
    assert!(verify(manifest, json!([public, public]), signature).is_err());
    let wrong_domain = key.sign(&lunet_components::signature::signed_message(manifest));
    assert!(verify(manifest, json!([public]), hex(&wrong_domain.to_bytes())).is_err());
}

#[test]
fn split_download_uses_local_ranges_and_a_whole_component_digest() {
    let root = scratch();
    let mut catalog: Value = serde_json::from_str(&catalog()).unwrap();
    catalog["components"][0]["partSize"] = json!(2);
    let mut req = json!({"root":root, "abi":"arm64-v8a", "id":"turnip", "catalog":catalog.to_string(),
        "sources":r#"{"sources":{"main":"https://mirror.invalid/c"}}"#});
    let mut run = |op: &str, extra: Value| {
        req["op"] = json!(op);
        let mut r = req.clone();
        r.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        call(r, GpuTier::AdrenoA7xx)
    };
    let offset = run("offset", json!({})).unwrap();
    assert_eq!(offset["suffix"], ".part0001");
    assert_eq!(offset["volumeSize"], 2);
    assert_eq!(offset["verified"], false);
    let part = offset["part"].as_str().unwrap();
    fs::write(part, b"a").unwrap();
    let decision = run("decide", json!({"status":206, "contentRange":"bytes 1-1/2", "requested":1})).unwrap();
    assert_eq!(decision["decision"], "append");
    fs::write(part, b"ab").unwrap();
    let offset = run("offset", json!({})).unwrap();
    assert_eq!(offset["suffix"], ".part0002");
    assert_eq!(offset["volumeSize"], 1);
    assert_eq!(offset["volumeStart"], 2);
    assert!(run("decide", json!({"status":206, "contentRange":"bytes 2-2/3", "requested":2})).is_err());
    assert_eq!(fs::read(part).unwrap(), b"ab");
    let decision = run("decide", json!({"status":206, "contentRange":"bytes 0-0/1", "requested":2})).unwrap();
    assert_eq!(decision["decision"], "append");
    fs::write(part, b"abX").unwrap();
    assert!(run("install", json!({})).unwrap_err().contains("SHA-256"));
    run("offset", json!({})).unwrap();
    fs::write(part, b"abc").unwrap();
    fs::create_dir(root.join("sessions")).unwrap();
    fs::write(root.join("sessions/running.json"), b"{}").unwrap();
    assert!(run("install", json!({})).unwrap_err().starts_with("session_active"));
    fs::remove_file(root.join("sessions/running.json")).unwrap();
    assert_eq!(run("install", json!({})).unwrap()["installed"], "turnip");
}

#[test]
fn catalog_signature_is_verified_with_ed25519_through_the_bridge() {
    use lunet_components::signature::ed25519_dalek::{Signer, SigningKey};
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let text = catalog();
    let req = |text: &str, extra: Value| {
        let mut r = json!({"op": "select", "root": root_s, "catalog": text, "abi": "arm64-v8a", "id": "turnip", "slot": "vulkanDriver"});
        for (k, v) in extra.as_object().unwrap() {
            r[k] = v.clone();
        }
        call(r, GpuTier::AdrenoA7xx)
    };
    let key = SigningKey::from_bytes(&[5; 32]);
    let keys = json!(format!("[\"{}\"]", hex(key.verifying_key().as_bytes())));
    let sig = hex(&key
        .sign(&lunet_components::signature::signed_message(&text))
        .to_bytes());
    // No keys: the old behaviour (here: not installed).
    assert!(req(&text, json!({})).unwrap_err().contains("未安装"));
    // Valid signature: the catalog is accepted and the op proceeds to the store.
    let err = req(&text, json!({"trustedKeys": keys, "signature": sig})).unwrap_err();
    assert!(err.contains("未安装"), "{err}");
    // Missing, tampered catalog, unknown key, garbage signature.
    assert!(
        req(&text, json!({"trustedKeys": keys}))
            .unwrap_err()
            .contains("没有签名")
    );
    let tampered = text.replacen("turnip", "turnjp", 1);
    assert!(
        req(&tampered, json!({"trustedKeys": keys, "signature": sig}))
            .unwrap_err()
            .contains("不匹配")
    );
    let stranger = json!(format!(
        "[\"{}\"]",
        hex(SigningKey::from_bytes(&[6; 32]).verifying_key().as_bytes())
    ));
    assert!(
        req(&text, json!({"trustedKeys": stranger, "signature": sig}))
            .unwrap_err()
            .contains("不匹配")
    );
    assert!(
        req(
            &text,
            json!({"trustedKeys": keys, "signature": "b".repeat(128)})
        )
        .unwrap_err()
        .contains("不匹配")
    );
    assert!(
        req(&text, json!({"trustedKeys": "[\"XYZ\"]"}))
            .unwrap_err()
            .contains("公钥")
    );
}

#[test]
fn selected_local_program_is_the_one_the_library_resolves() {
    let files = scratch();
    let games = files.join("games");
    let install = games.join("Hollow");
    fs::create_dir_all(install.join("Bin")).unwrap();
    let mut image = [0u8; 0x80];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c] = 0x40;
    image[0x40..0x46].copy_from_slice(b"PE\0\0\x64\x86");
    fs::write(install.join("Hollow.exe"), image).unwrap();
    fs::write(install.join("Bin/Game.exe"), image).unwrap();

    let root = files.join("components");
    let scan = || {
        let reply = call(json!({"op": "localLibrary", "root": root, "gamesDir": games}), GpuTier::Other).unwrap();
        reply["games"][0].clone()
    };
    let choose = |dir: &std::path::Path, exe: &str| call(
        json!({"op": "setLocalExe", "root": root, "gamesDir": dir, "id": "Hollow", "exe": exe}),
        GpuTier::Other,
    );
    assert_eq!(scan()["exe"], "Hollow.exe");
    assert!(choose(&games, "../Game.exe").is_err());
    let other = files.join("epic");
    fs::create_dir_all(other.join("Hollow")).unwrap();
    fs::write(other.join("Hollow/Game.exe"), image).unwrap();
    assert!(choose(&other, "Game.exe").is_err());
    assert!(!other.join(".lunet-launch").exists());
    choose(&games, r"Bin\Game.exe").unwrap();
    assert_eq!(scan()["exe"], "Bin/Game.exe");
    fs::remove_file(install.join("Bin/Game.exe")).unwrap();
    let missing = scan();
    assert_eq!(missing["launchable"], false);
    assert_eq!(missing["error"], "exe_not_found");
    choose(&games, "Hollow.exe").unwrap();
    assert_eq!(scan()["exe"], "Hollow.exe");
    fs::remove_dir_all(files).unwrap();
}

#[test]
fn library_input_profile_and_perf_ops() {
    let root = scratch();
    let steam = scratch();
    fs::create_dir_all(steam.join("steamapps/common/Game")).unwrap();
    fs::write(
        steam.join("steamapps/appmanifest_620.acf"),
        "\"AppState\"\n{\n\"appid\" \"620\"\n\"name\" \"Portal 2\"\n\"installdir\" \"Game\"\n\"StateFlags\" \"4\"\n}\n",
    )
    .unwrap();
    let root_s = root.to_string_lossy().into_owned();
    let lib = call(
        json!({"op": "library", "root": root_s, "steamDir": steam.to_string_lossy()}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(lib["games"][0]["id"], "620");
    assert_eq!(lib["games"][0]["launchUri"], "steam://rungameid/620");
    call(
        json!({"op": "recordLaunch", "root": root_s, "game": "620", "atMs": 5}),
        GpuTier::Other,
    )
    .unwrap();
    let lib = call(
        json!({"op": "library", "root": root_s, "steamDir": steam.to_string_lossy()}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(lib["games"][0]["lastLaunched"], 5);
    assert!(call(json!({"op": "library", "root": root_s}), GpuTier::Other).is_err());
    let games = scratch();
    fs::create_dir_all(games.join("Hollow")).unwrap();
    let mut image = vec![0u8; 0x80];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    image[0x40..0x44].copy_from_slice(b"PE\0\0");
    image[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
    fs::write(games.join("Hollow/Hollow.exe"), &image).unwrap();
    let direct_info = |game: &str| call(
        json!({"op": "steamDirectInfo", "root": root_s, "steamDir": steam.to_string_lossy(), "game": game}),
        GpuTier::Other,
    );
    assert!(direct_info("0").is_err());
    assert_eq!(direct_info("620").unwrap()["error"], "exe_not_found");
    fs::write(steam.join("steamapps/common/Game/Game.exe"), &image).unwrap();
    assert_eq!(direct_info("620").unwrap()["machine"], "x86_64");
    let mut native = image.clone();
    native[0x44..0x46].copy_from_slice(&0xaa64u16.to_le_bytes());
    fs::create_dir_all(steam.join("steamapps/common/Game/ARM64")).unwrap();
    fs::write(steam.join("steamapps/common/Game/ARM64/Game.exe"), native).unwrap();
    fs::write(steam.join("steamapps/common/Game/ARM64/steam_api64.dll"), b"").unwrap();
    let info = direct_info("620").unwrap();
    assert_eq!(info["machine"], "arm64");
    assert_eq!(info["steamApi"], true);
    let local = call(
        json!({"op": "localLibrary", "root": root_s, "gamesDir": games.to_string_lossy()}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(local["games"][0]["id"], "Hollow");
    assert_eq!(local["games"][0]["source"], "local");
    assert_eq!(local["games"][0]["launchable"], true);
    assert_eq!(local["games"][0]["exe"], "Hollow.exe");
    assert_eq!(local["games"][0]["machine"], "x86_64");
    let epic_dir = scratch();
    fs::create_dir_all(epic_dir.join("Manifests")).unwrap();
    fs::write(
        epic_dir.join("Manifests/a.item"),
        json!({"AppName": "Turaco", "DisplayName": "Nuclear Throne", "InstallLocation": "D:\\Epic\\NT",
               "bCanRunOffline": false}).to_string(),
    )
    .unwrap();
    fs::create_dir_all(epic_dir.join("NT")).unwrap();
    let epic = call(
        json!({"op": "epicLibrary", "root": root_s, "epicDir": epic_dir.to_string_lossy()}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(epic["games"][0]["id"], "Turaco");
    assert_eq!(epic["games"][0]["source"], "epic");
    assert_eq!(epic["games"][0]["launchable"], false);
    assert_eq!(epic["games"][0]["error"], "launcher_required");
    assert!(call(json!({"op": "localLibrary", "root": root_s}), GpuTier::Other).is_err());
    assert!(call(json!({"op": "epicLibrary", "root": root_s}), GpuTier::Other).is_err());
    let _ = fs::remove_dir_all(&games);
    let _ = fs::remove_dir_all(&epic_dir);

    let gog_dir = scratch();
    let _ = fs::remove_dir_all(&gog_dir);
    let mut gog_exe = vec![0u8; 0x80];
    gog_exe[..2].copy_from_slice(b"MZ");
    gog_exe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    gog_exe[0x40..0x44].copy_from_slice(b"PE\0\0");
    gog_exe[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
    fs::create_dir_all(gog_dir.join("Hollow")).unwrap();
    fs::write(gog_dir.join("Hollow/hollow.exe"), &gog_exe).unwrap();
    fs::write(
        gog_dir.join("Hollow/goggame-12345.info"),
        json!({
            "gameId": "12345",
            "name": "Hollow Knight",
            "playTasks": [{ "category": "game", "isPrimary": true, "path": "hollow.exe", "type": "FileTask" }]
        })
        .to_string(),
    )
    .unwrap();
    let gog = call(
        json!({"op": "gogLibrary", "root": root_s, "gogDir": gog_dir.to_string_lossy()}),
        GpuTier::Mali,
    )
    .unwrap();
    assert_eq!(gog["games"][0]["source"], "gog");
    assert_eq!(gog["games"][0]["id"], "12345");
    assert_eq!(gog["games"][0]["launchable"], true);
    let preset = call(
        json!({"op": "suggestGameConfig", "root": root_s, "game": "2881650"}),
        GpuTier::Mali,
    )
    .unwrap();
    assert_eq!(preset["matchedAppId"], "2881650");
    assert_eq!(preset["config"]["upscaleMode"], "fsr1");
    let _ = fs::remove_dir_all(&gog_dir);

    let p = call(
        json!({"op": "inputProfile", "root": root_s, "game": "620"}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(p["source"], "builtIn");
    assert!(!p["controls"].as_array().unwrap().is_empty());
    let mut profile = p["profile"].clone();
    profile["remap"] = json!({"A": "B"});
    call(
        json!({"op": "setInputProfile", "root": root_s, "game": "620", "config": profile}),
        GpuTier::Other,
    )
    .unwrap();
    let p = call(
        json!({"op": "inputProfile", "root": root_s, "game": "620"}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(p["source"], "game");
    assert_eq!(p["remapCodes"]["96"], 97);
    let mut bad = profile.clone();
    bad["remap"] = json!({"A": "NOPE"});
    assert!(
        call(
            json!({"op": "setInputProfile", "root": root_s, "game": "620", "config": bad}),
            GpuTier::Other
        )
        .is_err()
    );
    call(
        json!({"op": "removeInputProfile", "root": root_s, "game": "620"}),
        GpuTier::Other,
    )
    .unwrap();
    let p = call(
        json!({"op": "inputProfile", "root": root_s, "game": "620"}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(p["source"], "builtIn");

    let first = call(json!({"op": "perfSample", "root": root_s, "atMs": 1000, "statusLine": "state=running frames=10"}), GpuTier::Other).unwrap();
    assert_eq!(first["sample"]["frames"], 10);
    assert!(first["reading"]["fps"].is_null());
    let second = call(
        json!({"op": "perfSample", "root": root_s, "atMs": 2000, "cpus": 8,
        "statusLine": "state=running frames=70", "prev": first["sample"],
        "batteryTempC": 40.2, "thermalHeadroom": 0.86, "thermalStatus": 0}),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(second["reading"]["fps"], 60.0);
    assert!((second["reading"]["batteryTempC"].as_f64().unwrap() - 40.2).abs() < 0.05);
    assert!((second["reading"]["thermalHeadroom"].as_f64().unwrap() - 0.86).abs() < 0.01);
    assert_eq!(second["reading"]["thermalStatus"], 0);
    assert!(
        call(
            json!({"op": "perfSample", "root": root_s, "atMs": 1, "prev": {"bogus": 1}}),
            GpuTier::Other
        )
        .is_err()
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&steam);
}

#[test]
fn dev_source_tier_override_and_signature_state_through_the_bridge() {
    use lunet_components::signature::ed25519_dalek::{Signer, SigningKey};
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let root = scratch();
    let text = json!({"schema": 1, "components": [
        {"id": "turnip", "slot": "vulkanDriver", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "turnip.zst", "source": "dev", "entry": "icd.json"},
    ]})
    .to_string();
    let base = json!({"op": "status", "root": root.to_string_lossy(), "catalog": text, "abi": "arm64-v8a",
        "sources": r#"{"sources":{"dev":"http://10.0.2.2:8765"}}"#, "id": "turnip"});
    let with = |extra: Value| {
        let mut r = base.clone();
        for (k, v) in extra.as_object().unwrap() {
            r[k] = v.clone();
        }
        r
    };
    // Cleartext dev source: refused unless the (debug-only) flag is set.
    let status = call(with(json!({})), GpuTier::Other).unwrap();
    assert_eq!(
        status["slots"][2]["candidates"][0]["sourceConfigured"],
        false
    );
    assert_eq!(status["signature"], "unsigned");
    assert_eq!(status["tier"], "other");
    assert_eq!(status["devTier"], false);
    assert!(
        call(with(json!({"op": "offset"})), GpuTier::Other)
            .unwrap_err()
            .contains("https")
    );
    let dev = call(
        with(json!({"devHttp": true, "devTier": "mali"})),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(dev["slots"][2]["candidates"][0]["sourceConfigured"], true);
    assert_eq!(dev["tier"], "mali");
    assert_eq!(dev["devTier"], true);
    let offset = call(
        with(json!({"op": "offset", "devHttp": true})),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(offset["url"], "http://10.0.2.2:8765/turnip.zst");
    assert!(
        call(with(json!({"devTier": "adreno"})), GpuTier::Other)
            .unwrap_err()
            .contains("档位")
    );
    // A signed catalog reports `verified`.
    let key = SigningKey::from_bytes(&[7; 32]);
    let keys = format!("[\"{}\"]", hex(key.verifying_key().as_bytes()));
    let sig = hex(&key
        .sign(&lunet_components::signature::signed_message(&text))
        .to_bytes());
    let signed = call(
        with(json!({"trustedKeys": keys, "signature": sig})),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(signed["signature"], "verified");
    assert!(
        call(with(json!({"trustedKeys": keys})), GpuTier::Other)
            .unwrap_err()
            .contains("没有签名")
    );
}

#[test]
fn offline_assets_require_a_verified_debug_catalog_and_an_exclusive_source() {
    use lunet_components::signature::ed25519_dalek::{Signer, SigningKey};
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let root = scratch();
    let text = catalog().replace("\"main\"", "\"bundled\"");
    let key = SigningKey::from_bytes(&[7; 32]);
    let keys = format!("[\"{}\"]", hex(key.verifying_key().as_bytes()));
    let sig = hex(&key
        .sign(&lunet_components::signature::signed_message(&text))
        .to_bytes());
    let sources = json!({"sources":{"bundled":"apk://lunet-offline"}});
    let mut req = json!({"op":"offset", "root":root, "abi":"arm64-v8a", "id":"turnip",
        "catalog":text, "sources":sources.to_string(), "devHttp":true});
    let get = |r: &Value| call(r.clone(), GpuTier::AdrenoA7xx);
    assert!(get(&req).unwrap_err().contains("签名"));
    req["signature"] = json!(sig);
    req["trustedKeys"] = json!(keys);
    let reply = get(&req).unwrap();
    assert_eq!(reply["offlineSha256"], ABC);
    assert!(reply.get("url").is_none() && reply.get("urls").is_none());
    assert_eq!(reply["size"], 3);
    assert_eq!(reply["offset"], 0);
    let part = PathBuf::from(reply["part"].as_str().unwrap());
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(part, b"ab").unwrap();
    assert_eq!(get(&req).unwrap()["offset"], 2);
    req["devHttp"] = json!(false);
    assert!(get(&req).is_err());
    req["devHttp"] = json!(true);
    for (field, value) in [
        ("mirrors", json!({"bundled":["https://example.org"]})),
        ("proxy", json!("http://localhost:9000")),
        ("sources", json!({"bundled":"apk://lunet-offline/other"})),
    ] {
        let mut changed = sources.clone();
        changed[field] = value;
        req["sources"] = json!(changed.to_string());
        assert!(get(&req).is_err());
    }
}

#[test]
fn debug_tier_override_decides_local_route_support_only_when_given() {
    use super::route_local_support;
    use lunet_pc_runtime::gpu::LocalSupport;
    // Release builds never send a tier: detection stays authoritative.
    assert!(route_local_support(LocalSupport::Unsupported, None) == LocalSupport::Unsupported);
    assert!(route_local_support(LocalSupport::Tested, None) == LocalSupport::Tested);
    // Debug override: only tiers with a local driver plan open the local route.
    assert!(
        route_local_support(LocalSupport::Unsupported, Some(GpuTier::AdrenoA7xx))
            == LocalSupport::Tested
    );
    assert!(
        route_local_support(LocalSupport::Unsupported, Some(GpuTier::Mali)) == LocalSupport::Tested
    );
    assert!(
        route_local_support(LocalSupport::Unsupported, Some(GpuTier::AdrenoA6xx))
            == LocalSupport::Tested
    );
    assert!(
        route_local_support(LocalSupport::Unsupported, Some(GpuTier::AdrenoA8xx))
            == LocalSupport::Tested
    );
    assert!(
        route_local_support(LocalSupport::Tested, Some(GpuTier::Other))
            == LocalSupport::Unsupported
    );
    assert!(super::dev_tier(Some("adrenoA9xx")).is_err());
}

fn device_local_decision_with_probes(
    input: &lunet_pc_runtime::gpu::GpuProbeInput,
    panvk: Option<&lunet_pc_runtime::backend::PanVkProbe>,
    turnip: Option<&lunet_pc_runtime::backend::TurnipProbe>,
) -> super::LocalRouteDecision {
    let family = lunet_pc_runtime::gpu::classify(input);
    let decision = lunet_pc_runtime::backend::select_backend_with_turnip(&family, panvk, turnip);
    super::LocalRouteDecision::from_backend(input, decision)
}

#[test]
fn catalog_tiers_match_guest_drivers_at_generation_boundaries() {
    use super::component_tier;
    use lunet_pc_runtime::gpu::GpuFamily;
    for (model, tier) in [
        (599, GpuTier::Other),
        (600, GpuTier::AdrenoA6xx),
        (700, GpuTier::AdrenoA7xx),
        (800, GpuTier::AdrenoA8xx),
        (900, GpuTier::Other),
    ] {
        assert_eq!(component_tier(&GpuFamily::Adreno { model }), tier);
    }
    assert_eq!(component_tier(&GpuFamily::Mali { model: "G925".into() }), GpuTier::Mali);
}

#[test]
fn native_gpu_identity_alone_never_qualifies_a_guest_driver() {
    use lunet_pc_runtime::gpu::{GpuProbeInput, LocalSupport, VulkanIdentity};
    let device_local_support = |input: &GpuProbeInput| device_local_decision_with_probes(input, None, None).support;
    let vk = |vendor_id: u32, name: &str, driver_id: Option<u32>| GpuProbeInput {
        kgsl_present: false,
        vulkan: Some(VulkanIdentity {
            vendor_id,
            device_name: name.into(),
            driver_id,
            device_id: None,
        }),
        gl_renderer: None,
        kgsl: None,
    };
    // Proprietary host Vulkan no longer opens Local/Tested for Mali.
    assert!(
        device_local_support(&vk(0x13B5, "Mali-G710 MC10", Some(9))) == LocalSupport::Unsupported
    );
    for name in [
        "Mali-G715 MC11",
        "Mali-G720 MC12",
        "Mali-G610 MC6",
        "Mali-G78 MP24",
        "Mali-G76 MC4",
    ] {
        assert!(
            device_local_support(&vk(0x13B5, name, Some(9))) == LocalSupport::Unsupported,
            "{name}"
        );
    }
    let gl_only = GpuProbeInput {
        kgsl_present: false,
        vulkan: None,
        gl_renderer: Some("Mali-G710 MC10".into()),
        kgsl: None,
    };
    assert!(device_local_support(&gl_only) == LocalSupport::Unsupported);
    // Adreno 6xx/7xx/8xx stay Untested via gpu::local_support until real-device verified; older Adreno 5xx is Unsupported.
    assert!(
        device_local_support(&vk(0x5143, "Adreno (TM) 740", Some(8))) == LocalSupport::Untested
    );
    assert!(
        device_local_support(&vk(0x5143, "Adreno (TM) 650", Some(8))) == LocalSupport::Untested
    );
    assert!(
        device_local_support(&vk(0x5143, "Adreno (TM) 830", Some(8))) == LocalSupport::Untested
    );
    assert!(
        device_local_support(&vk(0x5143, "Adreno (TM) 540", Some(8))) == LocalSupport::Unsupported
    );
}

#[test]
fn mali_with_verified_panvk_probe_is_tested() {
    use lunet_pc_runtime::backend::{
        DXVK_REQUIRED_EXTENSIONS, DXVK_REQUIRED_FEATURES, MaliKernel, PanVkProbe, SmokeTest,
        VulkanCaps,
    };
    use lunet_pc_runtime::driver_plan::{VERIFIED_MALI_ANDROID_ICD_SHA256, VERIFIED_MALI_GPU_ID};
    use lunet_pc_runtime::gpu::{GpuProbeInput, LocalSupport, VulkanIdentity};

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }
    let caps = VulkanCaps {
        api_major: 1,
        api_minor: 4,
        max_push_constants_size: 256,
        extensions: strings(DXVK_REQUIRED_EXTENSIONS),
        supported_features: strings(DXVK_REQUIRED_FEATURES),
    };
    let probe = PanVkProbe {
        caps,
        kernel: MaliKernel::KbaseCsf { uapi: (1, 18) },
        smoke: SmokeTest::Passed,
        gpu_id: VERIFIED_MALI_GPU_ID,
        android_icd_sha256: VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned(),
    };
    let input = GpuProbeInput {
        kgsl_present: false,
        vulkan: Some(VulkanIdentity {
            vendor_id: 0x13B5,
            device_name: "Mali-G710 MC10".into(),
            driver_id: Some(9),
            device_id: None,
        }),
        gl_renderer: None,
        kgsl: None,
    };
    assert_eq!(
        device_local_decision_with_probes(&input, Some(&probe), None).support,
        LocalSupport::Tested
    );

    let mut bad = probe.clone();
    bad.gpu_id = 0xdead_beef;
    assert_eq!(
        device_local_decision_with_probes(&input, Some(&bad), None).support,
        LocalSupport::Unsupported
    );
}

#[test]
fn bridge_overlay_preserves_pinned_disabled_and_d3d12_dxvk() {
    use super::allow_sarek_overlay;
    use lunet_components::game_config::GameConfig;
    use lunet_components::manifest::Slot;
    let mut game = GameConfig::default();
    let dir = Some("/opt/lunet/dxvk");
    assert!(allow_sarek_overlay(Some(&game), dir, false));
    assert!(!allow_sarek_overlay(None, dir, true));
    assert!(!allow_sarek_overlay(None, None, false));
    game.dxvk = false;
    assert!(!allow_sarek_overlay(Some(&game), dir, false));
    game.dxvk = true;
    game.components.insert(Slot::Dxvk, "user-pinned".into());
    assert!(!allow_sarek_overlay(Some(&game), dir, false));
}

#[test]
fn incomplete_sarek_is_not_a_bridge_candidate() {
    let root = scratch();
    let ec = root.join("arm64ec");
    fs::create_dir_all(&ec).unwrap();
    for dll in ["d3d9.dll", "d3d10core.dll", "d3d11.dll"] {
        fs::write(ec.join(dll), b"dll").unwrap();
    }
    assert!(!super::complete_sarek_tree(&root));
    fs::write(ec.join("dxgi.dll"), []).unwrap();
    assert!(!super::complete_sarek_tree(&root));
    fs::write(ec.join("dxgi.dll"), b"dll").unwrap();
    assert!(super::complete_sarek_tree(&root));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_route_decision_preserves_support_and_exposes_failure_bounds() {
    use lunet_pc_runtime::backend::{
        DXVK_REQUIRED_EXTENSIONS, DXVK_REQUIRED_FEATURES, GpuBackend, MaliKernel, NoBackendReason,
        PanVkProbe, SmokeTest, TurnipAbi, TurnipProbe, VulkanCaps,
    };
    use lunet_pc_runtime::driver_plan::{
        TURNIP_MESA_PIN, VERIFIED_ADRENO_CHIP_ID, VERIFIED_ADRENO_ICD_SHA256,
        VERIFIED_MALI_ANDROID_ICD_SHA256, VERIFIED_MALI_GPU_ID,
    };
    use lunet_pc_runtime::gpu::{GpuProbeInput, LocalSupport, VulkanIdentity};

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }
    fn caps() -> VulkanCaps {
        VulkanCaps {
            api_major: 1,
            api_minor: 4,
            max_push_constants_size: 256,
            extensions: strings(DXVK_REQUIRED_EXTENSIONS),
            supported_features: strings(DXVK_REQUIRED_FEATURES),
        }
    }
    fn mali_input() -> GpuProbeInput {
        GpuProbeInput {
            kgsl_present: false,
            vulkan: Some(VulkanIdentity {
                vendor_id: 0x13B5,
                device_name: "Mali-G710 MC10".into(),
                driver_id: Some(9),
                device_id: None,
            }),
            gl_renderer: None,
            kgsl: None,
        }
    }
    fn adreno_input(name: &str) -> GpuProbeInput {
        GpuProbeInput {
            kgsl_present: true,
            vulkan: Some(VulkanIdentity {
                vendor_id: 0x5143,
                device_name: name.into(),
                driver_id: Some(8),
                device_id: None,
            }),
            gl_renderer: None,
            kgsl: None,
        }
    }
    fn panvk(smoke: SmokeTest, gpu_id: u32, kernel: MaliKernel) -> PanVkProbe {
        PanVkProbe {
            caps: caps(),
            kernel,
            smoke,
            gpu_id,
            android_icd_sha256: VERIFIED_MALI_ANDROID_ICD_SHA256.to_owned(),
        }
    }
    fn turnip_ok() -> TurnipProbe {
        TurnipProbe {
            installed: true,
            caps: caps(),
            smoke: SmokeTest::Passed,
            abi: TurnipAbi::GlibcIcd,
            elf_ok: true,
            mesa_commit: TURNIP_MESA_PIN.to_owned(),
            kgsl_open_ok: true,
            kgsl_ioctl_failed: false,
            chip_id: Some(0x4305_0a01),
            target_chip_ids: None,
            icd_sha256: None,
        }
    }

    let mali = mali_input();
    let bridge = lunet_pc_runtime::backend::VendorBridgeProbe {
        host_vk_api: (1, 1), bridge_shipped: true, dxvk_sarek_present: true, ahb_export_ok: true,
    };
    fn with_bridge(
        gpu: &GpuProbeInput,
        panvk: Option<&PanVkProbe>,
        bridge: &lunet_pc_runtime::backend::VendorBridgeProbe,
    ) -> super::LocalRouteDecision {
        let family = lunet_pc_runtime::gpu::classify(gpu);
        let decision = lunet_pc_runtime::backend::select_backend_with_vendor_bridge(
            &family, panvk, None, Some(bridge),
        );
        super::LocalRouteDecision::from_backend(gpu, decision)
    }
    let mut dimensity = mali_input();
    dimensity.vulkan.as_mut().unwrap().device_name = "Immortalis-G925 MC12".into();
    for gpu in [&dimensity, &adreno_input("Adreno (TM) 740")] {
        let result = with_bridge(gpu, None, &bridge);
        assert_eq!(result.backend, Some(GpuBackend::VendorBridge));
        assert_eq!(result.support, LocalSupport::Untested);
        let broken = lunet_pc_runtime::backend::VendorBridgeProbe {
            ahb_export_ok: false, ..bridge.clone()
        };
        assert_eq!(with_bridge(gpu, None, &broken).backend, None);
    }
    assert_eq!(
        with_bridge(
            &mali,
            Some(&panvk(SmokeTest::Passed, VERIFIED_MALI_GPU_ID, MaliKernel::KbaseCsf { uapi: (1, 18) })),
            &bridge,
        ).backend,
        Some(GpuBackend::PanVk { d3d12_limited: true }),
    );
    let missing = device_local_decision_with_probes(&mali, None, None);
    assert_eq!(missing.support, LocalSupport::Unsupported);
    assert_eq!(missing.backend, None);
    assert_eq!(missing.no_local, Some(NoBackendReason::PanVkMissing));
    assert_eq!(
        missing.explain_suffix(),
        "backend=none no_local=panvk_missing"
    );

    let mismatch = device_local_decision_with_probes(
        &mali,
        Some(&panvk(
            SmokeTest::Passed,
            0xdead_beef,
            MaliKernel::KbaseCsf { uapi: (1, 18) },
        )),
        None,
    );
    assert_eq!(mismatch.support, LocalSupport::Unsupported);
    assert_eq!(
        mismatch.no_local,
        Some(NoBackendReason::FingerprintMismatch)
    );
    assert_eq!(
        mismatch.explain_suffix(),
        "backend=none no_local=fingerprint_mismatch"
    );

    let kernel = device_local_decision_with_probes(
        &mali,
        Some(&panvk(
            SmokeTest::Passed,
            VERIFIED_MALI_GPU_ID,
            MaliKernel::KbaseCsf { uapi: (1, 21) },
        )),
        None,
    );
    assert_eq!(kernel.support, LocalSupport::Unsupported);
    assert_eq!(
        kernel.no_local,
        Some(NoBackendReason::KernelUntested(MaliKernel::KbaseCsf {
            uapi: (1, 21)
        }))
    );
    assert_eq!(
        kernel.explain_suffix(),
        "backend=none no_local=kernel_untested_kbase_csf_1_21"
    );

    let ok = device_local_decision_with_probes(
        &mali,
        Some(&panvk(
            SmokeTest::Passed,
            VERIFIED_MALI_GPU_ID,
            MaliKernel::KbaseCsf { uapi: (1, 18) },
        )),
        None,
    );
    assert_eq!(ok.support, LocalSupport::Tested);
    assert_eq!(
        ok.backend,
        Some(GpuBackend::PanVk {
            d3d12_limited: true
        })
    );
    assert_eq!(ok.no_local, None);
    assert_eq!(
        ok.explain_suffix(),
        "backend=panvk_d3d12_limited no_local=none"
    );

    // A Turnip probe must not open a Mali path or change the Mali refusal.
    let mali_ignores_turnip = device_local_decision_with_probes(&mali, None, Some(&turnip_ok()));
    assert_eq!(mali_ignores_turnip.support, LocalSupport::Unsupported);
    assert_eq!(
        mali_ignores_turnip.no_local,
        Some(NoBackendReason::PanVkMissing)
    );

    let a740 = adreno_input("Adreno (TM) 740");
    let no_turnip = device_local_decision_with_probes(&a740, None, None);
    assert_eq!(no_turnip.support, LocalSupport::Untested);
    assert_eq!(no_turnip.backend, None);
    assert_eq!(no_turnip.no_local, Some(NoBackendReason::TurnipMissing));
    assert_eq!(
        no_turnip.explain_suffix(),
        "backend=none no_local=turnip_missing"
    );

    let a740_ok = device_local_decision_with_probes(&a740, None, Some(&turnip_ok()));
    assert_eq!(a740_ok.support, LocalSupport::Untested);
    assert_eq!(a740_ok.backend, Some(GpuBackend::TurnipA7xx));
    assert_eq!(a740_ok.no_local, None);
    assert_eq!(
        a740_ok.explain_suffix(),
        "backend=turnip_a7xx no_local=none"
    );
    // Empty Verified slots must not be treated as a passing fingerprint.
    assert!(VERIFIED_ADRENO_CHIP_ID.is_none());
    assert!(VERIFIED_ADRENO_ICD_SHA256.is_empty());

    // A Mali probe must not grant Turnip on Adreno or elevate support.
    let adreno_ignores_panvk = device_local_decision_with_probes(
        &a740,
        Some(&panvk(
            SmokeTest::Passed,
            VERIFIED_MALI_GPU_ID,
            MaliKernel::KbaseCsf { uapi: (1, 18) },
        )),
        None,
    );
    assert_eq!(adreno_ignores_panvk.support, LocalSupport::Untested);
    assert_eq!(
        adreno_ignores_panvk.no_local,
        Some(NoBackendReason::TurnipMissing)
    );

    let a650 = device_local_decision_with_probes(
        &adreno_input("Adreno (TM) 650"),
        None,
        Some(&turnip_ok()),
    );
    assert_eq!(a650.support, LocalSupport::Untested);
    assert_eq!(a650.backend, Some(GpuBackend::TurnipA6xx));
    assert_eq!(a650.no_local, None);
    assert_eq!(
        a650.explain_suffix(),
        "backend=turnip_a6xx no_local=none"
    );

    let a540 = device_local_decision_with_probes(
        &adreno_input("Adreno (TM) 540"),
        None,
        Some(&turnip_ok()),
    );
    assert_eq!(a540.support, LocalSupport::Unsupported);
    assert_eq!(a540.no_local, Some(NoBackendReason::UnsupportedGpu));
    assert_eq!(
        a540.explain_suffix(),
        "backend=none no_local=unsupported_gpu"
    );

    let mut forbidden = turnip_ok();
    forbidden.abi = TurnipAbi::Forbidden;
    let bionic = device_local_decision_with_probes(&a740, None, Some(&forbidden));
    assert_eq!(bionic.support, LocalSupport::Untested);
    assert_eq!(bionic.backend, None);
    assert_eq!(bionic.no_local, Some(NoBackendReason::ForbiddenAbi));
    assert_eq!(
        bionic.explain_suffix(),
        "backend=none no_local=forbidden_abi"
    );

    let mut kgsl = turnip_ok();
    kgsl.kgsl_open_ok = false;
    let kgsl_fail = device_local_decision_with_probes(&a740, None, Some(&kgsl));
    assert_eq!(kgsl_fail.support, LocalSupport::Untested);
    assert_eq!(kgsl_fail.backend, None);
    assert_eq!(kgsl_fail.no_local, Some(NoBackendReason::KgslOpenFailed));
    assert_eq!(
        kgsl_fail.explain_suffix(),
        "backend=none no_local=kgsl_open_failed"
    );

    let a830_probe = turnip_ok();
    let a830 = device_local_decision_with_probes(
        &adreno_input("Adreno (TM) 830"),
        None,
        Some(&a830_probe),
    );
    assert_eq!(a830.support, LocalSupport::Untested);
    assert_eq!(a830.backend, Some(GpuBackend::TurnipA8xx));
    assert_eq!(a830.no_local, None);
    assert_eq!(a830.explain_suffix(), "backend=turnip_a8xx no_local=none");
}

#[test]
fn pinned_icd_env_keeps_loader_icd_keys() {
    let icd = "/opt/lunet/vulkan/icd.json".to_owned();
    let env = super::launcher_env(vec![
        ("VK_ICD_FILENAMES".into(), icd.clone()),
        ("VK_DRIVER_FILES".into(), icd.clone()),
        ("LUNET_DXVK_DIR".into(), "/opt/lunet/dxvk".into()),
        ("VK_ICD_FILENAMES".into(), icd.clone()), // dedup
    ]);
    assert_eq!(
        env,
        vec![
            ("VK_ICD_FILENAMES".to_owned(), icd.clone()),
            ("VK_DRIVER_FILES".to_owned(), icd),
            ("LUNET_DXVK_DIR".to_owned(), "/opt/lunet/dxvk".to_owned()),
        ]
    );
}

#[test]
fn d3d11_setup_plan_requires_wine_dxvk_and_fex() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let catalog = json!({"schema": 1, "components": [
        {"id": "rootfs", "slot": "rootfs", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "rootfs.zst", "source": "main"},
        {"id": "turnip", "slot": "vulkanDriver", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "turnip.zst", "source": "main", "gpuTiers": ["adrenoA7xx"], "entry": "icd.json"},
        {"id": "wine", "slot": "wine", "version": "1", "schema": 1, "abi": "x86_64-linux",
         "sha256": ABC, "size": 3, "file": "wine.zst", "source": "main", "entry": "bin/wine"},
        {"id": "dxvk", "slot": "dxvk", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "dxvk.zst", "source": "main"},
        {"id": "fex", "slot": "x86Emulator", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "fex.zst", "source": "main", "entry": "bin/FEXInterpreter"},
        {"id": "vkd3d", "slot": "vkd3d", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "vkd3d.zst", "source": "main"},
    ]}).to_string();
    let status = call(
        json!({"op": "status", "root": root_s, "catalog": catalog, "abi": "arm64-v8a",
            "sources": r#"{"sources":{"main":"https://mirror.invalid/c"}}"#}),
        GpuTier::AdrenoA7xx,
    )
    .unwrap();
    assert_eq!(status["profiles"]["vkcube"], "needsComponents");
    assert_eq!(status["profiles"]["steam"], "needsComponents");
    assert_eq!(status["profiles"]["d3d11"], "needsComponents");

    let slots = |profile: &str, key: &str| -> Vec<String> {
        status["setup"][profile][key]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["slot"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(slots("vkcube", "install"), vec!["rootfs", "vulkanDriver"]);
    assert!(slots("vkcube", "optional").contains(&"wine".to_owned()));
    assert!(slots("vkcube", "optional").contains(&"dxvk".to_owned()));
    assert!(slots("vkcube", "optional").contains(&"x86Emulator".to_owned()));
    assert_eq!(
        slots("d3d11", "install"),
        vec!["rootfs", "vulkanDriver", "wine", "dxvk", "x86Emulator"]
    );
    assert_eq!(slots("d3d11", "optional"), vec!["vkd3d"]);
    assert!(!slots("d3d11", "optional").contains(&"wine".to_owned()));
    assert_eq!(status["setup"]["d3d11"]["emulatorRequired"], true);
    let arm = call(
        json!({"op": "status", "root": root_s, "catalog": catalog.replace("x86_64-linux", "arm64ec-linux"),
            "abi": "arm64-v8a", "sources": r#"{"sources":{"main":"https://mirror.invalid/c"}}"#}),
        GpuTier::AdrenoA7xx,
    ).unwrap();
    let arm = &arm["setup"]["d3d11"];
    assert_eq!(arm["emulatorRequired"], false);
    let slots: Vec<_> = arm["install"].as_array().unwrap().iter().map(|c| c["slot"].as_str().unwrap()).collect();
    assert_eq!(slots, ["rootfs", "vulkanDriver", "wine", "dxvk"]);
    for (profile, list) in [("d3d11", "install"), ("steam", "optional")] {
        let wine = status["setup"][profile][list].as_array().unwrap().iter()
            .find(|item| item["slot"] == "wine").unwrap();
        assert_eq!(wine["abi"], "x86_64-linux");
    }
}


#[test]
fn desktop_discard_is_remembered_until_the_install_starts_again() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let catalog = json!({"schema": 1, "components": [
        {"id": "plasma", "slot": "rootfsDesktop", "version": "1", "schema": 1, "abi": "aarch64-rootfs",
         "sha256": ABC, "size": 3, "file": "plasma.tar.zst", "source": "main", "gpuTiers": ["adrenoA7xx"], "entry": "."},
    ]})
    .to_string();
    let base = json!({"root": root_s, "catalog": catalog, "abi": "arm64-v8a",
        "sources": r#"{"sources":{"main":"https://mirror.invalid/c"}}"#, "id": "plasma"});
    let op = |op: &str| {
        let mut r = base.clone();
        r["op"] = op.into();
        call(r, GpuTier::AdrenoA7xx)
    };
    let discarded = |op: &dyn Fn(&str) -> Result<Value, String>| op("status").unwrap()["desktopDiscarded"].clone();
    // Never started: not discarded.
    assert_eq!(discarded(&op), json!(false));
    assert_eq!(op("desktopDiscard").unwrap()["discarded"], true);
    assert_eq!(discarded(&op), json!(true));
    // The mark is a file: a new bridge call (as after an app restart) still sees it.
    assert!(root.join("desktop-discarded.marker").is_file());
    assert_eq!(discarded(&op), json!(true));
    // Starting the download again clears it.
    assert_eq!(op("offset").unwrap()["offset"], 0);
    assert_eq!(discarded(&op), json!(false));
    // `prepare` without an installed payload is refused before it would clear anything.
    assert_eq!(op("desktopDiscard").unwrap()["discarded"], true);
    assert!(op("prepare").is_err());
    assert_eq!(discarded(&op), json!(true));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn settings_reset_and_restore_through_the_bridge() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let base = json!({"root": root_s, "catalog": catalog(), "abi": "arm64-v8a"});
    let op = |op: &str| {
        let mut r = base.clone();
        r["op"] = op.into();
        call(r, GpuTier::AdrenoA7xx)
    };
    // Nothing reset yet: no backup, nothing to restore.
    assert_eq!(op("settingsBackup").unwrap(), json!({"backup": false}));
    assert_eq!(op("restoreSettings").unwrap(), json!({"restored": false}));

    let plain = br#"{"dxvk": false}"#;
    fs::create_dir_all(root.join("games/steam")).unwrap();
    fs::write(root.join("games/steam/570.json"), plain).unwrap();
    fs::write(root.join("games/steam/440.json"), br#"{"vkd3d": false}"#).unwrap();
    fs::create_dir_all(root.join("input")).unwrap();
    fs::write(root.join("input/default.json"), b"{}").unwrap();

    let report = op("resetSettings").unwrap();
    // camelCase wire shape, exactly these fields.
    let keys: Vec<&str> = report.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["gameConfigs", "inputProfiles", "keptPrefixes"]);
    assert_eq!(report["gameConfigs"], 2);
    assert_eq!(report["inputProfiles"], 1);
    assert_eq!(report["keptPrefixes"], 0);
    assert!(!root.join("games/steam/570.json").exists() && !root.join("input").exists());
    assert_eq!(op("settingsBackup").unwrap(), json!({"backup": true}));

    assert_eq!(op("restoreSettings").unwrap(), json!({"restored": true}));
    assert_eq!(fs::read(root.join("games/steam/570.json")).unwrap(), plain);
    assert!(root.join("input/default.json").is_file());
    assert_eq!(op("settingsBackup").unwrap(), json!({"backup": false}));
    assert_eq!(op("restoreSettings").unwrap(), json!({"restored": false}));

    // An identified Android snapshot follows the same undo as the game settings.
    let id = "a0".repeat(32);
    let mut identified = base.clone();
    identified["op"] = "resetSettings".into();
    identified["id"] = id.clone().into();
    call(identified, GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(op("settingsBackup").unwrap(), json!({"backup": true, "id": id}));
    fs::create_dir_all(root.join(".settings-reset/pending")).unwrap();
    assert_eq!(op("settingsBackup").unwrap(), json!({"backup": true, "interrupted": true}));
    assert_eq!(op("restoreSettings").unwrap(), json!({"restored": true}));
    assert_eq!(op("settingsBackup").unwrap(), json!({"backup": true, "id": id}));
    assert_eq!(op("restoreSettings").unwrap(), json!({"restored": true}));

    // A running session refuses reset and restore and leaves the settings alone.
    assert!(op("resetSettings").is_ok());
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::write(root.join("sessions/s1.json"), b"{}").unwrap();
    assert!(op("resetSettings").unwrap_err().contains("会话"));
    assert!(op("restoreSettings").unwrap_err().contains("会话"));
    assert_eq!(op("settingsBackup").unwrap(), json!({"backup": true}));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn reset_prefix_of_a_steam_app_id_clears_both_own_prefixes_through_the_bridge() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let base = json!({"root": root_s, "catalog": catalog(), "abi": "arm64-v8a"});
    let op = |profile: &str, game: Option<&str>| {
        let mut r = base.clone();
        r["op"] = "resetPrefix".into();
        r["profile"] = profile.into();
        if let Some(game) = game {
            r["game"] = game.into();
        }
        call(r, GpuTier::AdrenoA7xx)
    };
    let plant = |profile: &str, game: &str| {
        let dir = root.join("prefixes").join(format!("{profile}.games")).join(game);
        fs::create_dir_all(dir.join("drive_c")).unwrap();
        fs::write(dir.join("save.dat"), format!("{profile}-{game}").as_bytes()).unwrap();
        dir
    };

    let steam = plant("steam", "570");
    let direct = plant("vkcube", "570");
    let reply = op("steam", Some("570")).unwrap();
    assert_eq!(reply["reset"], true);
    assert_eq!(reply["profile"], "steam");
    assert_eq!(reply["game"], "570");
    assert_eq!(reply["cleared"], json!(["steam", "vkcube"]));
    assert_eq!(reply["skipped"], json!([]));
    assert!(!steam.exists() && !direct.exists());

    let steam = plant("steam", "440");
    let reply = op("vkcube", Some("440")).unwrap();
    assert_eq!(reply["reset"], true);
    assert_eq!(reply["cleared"], json!(["steam"]));
    assert_eq!(reply["skipped"], json!(["vkcube"]));
    assert!(!steam.exists());

    // Non-AppID: only the requested profile's directory.
    let steam = plant("steam", "g1");
    let direct = plant("vkcube", "g1");
    let reply = op("steam", Some("g1")).unwrap();
    assert_eq!(reply["reset"], true);
    assert_eq!(reply["cleared"], json!(["steam"]));
    assert_eq!(reply["skipped"], json!([]));
    assert!(!steam.exists());
    assert_eq!(fs::read(direct.join("save.dat")).unwrap(), b"vkcube-g1");

    let _ = fs::remove_dir_all(&root);
}
