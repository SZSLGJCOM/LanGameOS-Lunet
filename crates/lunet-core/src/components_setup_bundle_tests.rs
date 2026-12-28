//! First-run import exercises the same validation and session refusal as component operations.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use lunet_components::tier::GpuTier;
use serde_json::{Value, json};

use super::handle;

fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!(
        "lunet-core-setup-bundle-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn bundle() -> String {
    json!({"schema": 1,
        "catalog": json!({"schema": 1, "components": [{"schema": 1,
            "id": "root", "slot": "rootfs", "version": "1", "abi": "arm64-v8a",
            "sha256": "0".repeat(64), "size": 3, "file": "root.tar.zst", "source": "main"}]}).to_string(),
        "sources": json!({"sources": {"main": "https://downloads.example"}}).to_string()
    }).to_string()
}

fn call(root: &Path, op: &str, raw: &str) -> Result<Value, String> {
    let req =
        json!({"op": op, "root": root.to_string_lossy(), "abi": "arm64-v8a", "setupBundle": raw});
    handle(&req.to_string(), || GpuTier::Mali).map(|r| serde_json::from_str(&r).unwrap())
}

#[test]
#[ignore = "requires an external, signed arm64 Steam kit for both GPU families"]
fn offline_steam_kit_on_empty_stores() {
    let assets = PathBuf::from(std::env::var_os("LUNET_OFFLINE_ASSETS").unwrap());
    let raw = fs::read_to_string(assets.join("lunet-setup/default-setup.json")).unwrap();
    let public = fs::read_to_string(assets.join("lunet-offline/public-key.hex")).unwrap();
    let keys = json!([public]).to_string();
    let mut drivers = Vec::new();
    for tier in [GpuTier::AdrenoA8xx, GpuTier::Mali] {
        let root = scratch();
        fs::create_dir(&root).unwrap();
        let invoke = |v: &Value| {
            let response = handle(&v.to_string(), || tier).unwrap();
            serde_json::from_str::<Value>(&response).unwrap()
        };
        let mut req = json!({"root":root, "abi":"arm64-v8a", "setupBundle":raw, "op":"previewSetup",
            "trustedKeys":keys, "devHttp":true});
        let preview = invoke(&req);
        assert_eq!(preview["signature"], "verified");
        assert_eq!(preview["hosts"], json!(["lunet-offline"]));
        assert!(!root.join("setup.json").exists());
        req["op"] = json!("importSetup");
        assert_eq!(invoke(&req)["imported"], true);
        let saved = fs::read_to_string(root.join("setup.json")).unwrap();
        assert_eq!(saved, raw);
        let saved: Value = serde_json::from_str(&saved).unwrap();
        let status = json!({"root":root, "op":"status", "abi":"arm64-v8a", "devHttp":true,
            "catalog":saved["catalog"], "signature":saved["signature"],
            "sources":saved["sources"], "trustedKeys":keys});
        let initial = invoke(&status);
        let plan = &initial["setup"]["steam"];
        assert_eq!(plan["blocked"], json!([]));
        assert_eq!(initial["profiles"]["steam"], "needsComponents");
        for action in ["install", "optional"] {
            for item in plan[action].as_array().unwrap() {
                let mut op = status.clone();
                op["op"] = json!("offset");
                op["id"] = item["id"].clone();
                let part = invoke(&op);
                assert_eq!(part["offset"], 0);
                let sha = part["offlineSha256"].as_str().unwrap();
                let payload = assets.join(format!("lunet-offline/{sha}.bin"));
                if item["slot"] == "vulkanDriver" {
                    drivers.push(sha.to_owned());
                }
                let bytes = fs::copy(payload, part["part"].as_str().unwrap()).unwrap();
                assert_eq!(part["size"], bytes);
                op["op"] = json!("install");
                invoke(&op);
            }
        }
        let ready = invoke(&status);
        assert_eq!(ready["profiles"]["steam"], "ready");
        assert_eq!(ready["setup"]["steam"]["install"], json!([]));
        assert_eq!(ready["setup"]["steam"]["optional"], json!([]));
        eprintln!("{}: verified, installed and reopened Steam plan", tier.name());
        fs::remove_dir_all(root).unwrap();
    }
    assert_eq!(drivers.len(), 2);
    assert_ne!(drivers[0], drivers[1]);
}

#[test]
fn preview_import_and_launch_catalog_bytes_are_consistent() {
    let root = scratch();
    let raw = bundle();
    let preview = call(&root, "previewSetup", &raw).unwrap();
    assert_eq!(
        preview,
        json!({"componentCount": 1, "downloadBytes": 3, "hosts": ["downloads.example"],
        "signature": "unsigned", "imported": false})
    );
    assert!(!root.join("setup.json").exists());
    let imported = call(&root, "importSetup", &raw).unwrap();
    assert_eq!(imported["imported"], true);
    let saved: Value = serde_json::from_slice(&fs::read(root.join("setup.json")).unwrap()).unwrap();
    let status_req = json!({"op": "status", "root": root.to_string_lossy(), "abi": "arm64-v8a",
        "catalog": saved["catalog"], "sources": saved["sources"]});
    let status: Value =
        serde_json::from_str(&handle(&status_req.to_string(), || GpuTier::Mali).unwrap()).unwrap();
    assert_eq!(status["catalogConfigured"], true);
    assert_eq!(status["signature"], "unsigned");
}

#[test]
fn import_session_refusal_preserves_config_and_has_typed_code() {
    let root = scratch();
    let raw = bundle();
    call(&root, "importSetup", &raw).unwrap();
    fs::create_dir(root.join("sessions")).unwrap();
    fs::write(root.join("sessions/live.json"), b"{}").unwrap();
    assert!(call(&root, "previewSetup", &raw).is_ok());
    let error = call(&root, "importSetup", &raw).unwrap_err();
    assert_eq!(error, "session_active Linux 会话正在运行，请先结束会话");
    assert_eq!(fs::read_to_string(root.join("setup.json")).unwrap(), raw);
}

#[test]
#[ignore = "requires a signed debug kit with paired old and WSI guest drivers"]
fn offline_driver_promotion_is_additive_and_reversible() {
    let assets = PathBuf::from(std::env::var_os("LUNET_OFFLINE_ASSETS").unwrap());
    let kit: Value = serde_json::from_slice(&fs::read(assets.join("lunet-setup/default-setup.json")).unwrap()).unwrap();
    let key = fs::read_to_string(assets.join("lunet-offline/public-key.hex")).unwrap();
    let catalog: Value = serde_json::from_str(kit["catalog"].as_str().unwrap()).unwrap();
    for tier in [GpuTier::AdrenoA8xx, GpuTier::Mali] {
        let root = scratch();
        fs::create_dir(&root).unwrap();
        let mut op = json!({"root":root, "abi":"arm64-v8a", "devHttp":true,
            "catalog":kit["catalog"], "signature":kit["signature"], "sources":kit["sources"],
            "trustedKeys":json!([key]).to_string()});
        let call = |v: &Value| handle(&v.to_string(), || tier)
            .map(|s| serde_json::from_str::<Value>(&s).unwrap());
        let mut drivers: Vec<_> = catalog["components"].as_array().unwrap().iter()
            .filter(|v| v["slot"] == "vulkanDriver" && v["gpuTiers"].as_array().unwrap().contains(&json!(tier.name())))
            .collect();
        drivers.sort_by_key(|v| v["priority"].as_u64().unwrap());
        let [old, new] = drivers.as_slice() else { panic!("expected one pair per platform") };
        for driver in [old, new] {
            op["id"] = driver["id"].clone();
            op["op"] = json!("offset");
            let plan = call(&op).unwrap();
            let sha = plan["offlineSha256"].as_str().unwrap();
            fs::copy(assets.join(format!("lunet-offline/{sha}.bin")), plan["part"].as_str().unwrap()).unwrap();
            op["op"] = json!("install");
            call(&op).unwrap();
        }
        let read_state = || serde_json::from_slice::<Value>(&fs::read(root.join("state.json")).unwrap()).unwrap();
        let before = read_state();
        assert_eq!(before["selected"]["vulkanDriver"], old["id"]);
        op["op"] = json!("promoteOfflineDriver");
        op["config"] = json!({"previous":old["id"], "sha256":new["sha256"],
            "tier":tier.name(), "frames":50, "pixels":614400, "mismatches":0});
        for (pointer, bad) in [
            ("/config/mismatches", json!(1)), ("/config/frames", json!(49)),
            ("/config/pixels", json!(0)), ("/config/previous", new["id"].clone()),
            ("/config/sha256", old["sha256"].clone()), ("/config/tier", json!("other")),
            ("/signature", Value::Null), ("/devHttp", json!(false)),
            ("/sources", json!(r#"{"sources":{"bundled":"https://downloads.example"}}"#)),
        ] {
            let mut denied = op.clone();
            *denied.pointer_mut(pointer).unwrap() = bad;
            assert!(call(&denied).is_err(), "{pointer}");
            assert_eq!(read_state(), before);
        }
        let mut denied = op.clone();
        denied["devTier"] = json!(tier.name());
        assert!(call(&denied).is_err());
        for driver in [old, new] {
            let mut hold = op.clone();
            hold["id"] = driver["id"].clone();
            hold["op"] = json!("hold");
            call(&hold).unwrap();
            assert!(call(&op).is_err());
            hold["op"] = json!("unhold");
            call(&hold).unwrap();
        }
        assert_eq!(call(&op).unwrap()["selected"], new["id"]);
        assert!(call(&op).is_err(), "stale promotion must fail");
        let mut back = op.clone();
        back["op"] = json!("select");
        back["slot"] = json!("vulkanDriver");
        back["id"] = old["id"].clone();
        call(&back).unwrap();
        assert_eq!(before, read_state());
        let payload = root.join(lunet_components::store::Store::payload_rel(
            new["id"].as_str().unwrap(), new["sha256"].as_str().unwrap()));
        fs::write(payload, b"broken").unwrap();
        assert!(call(&op).is_err());
        assert_eq!(before, read_state());
        assert!(!root.join("setup.json").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
