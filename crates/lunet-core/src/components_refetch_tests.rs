//! Bridge shape of `steamRefetchPlan` / `steamRefetch` (`SelfRepairPlan.steamRefetch`).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::handle;
use lunet_components::tier::GpuTier;

fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-core-refetch-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn call(req: Value) -> Result<Value, String> {
    handle(&req.to_string(), || GpuTier::AdrenoA7xx).map(|s| serde_json::from_str(&s).unwrap())
}

fn keys(v: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

#[test]
fn steam_refetch_plan_then_execute_through_the_bridge() {
    let root = scratch();
    let steam = root.join("steam");
    for (rel, bytes) in [
        ("steamrtarm64/steam", &b"updater"[..]),
        ("package/beta", b"publicbeta\n"),
        ("package/bins_linuxarm64.zip.vz.6f50_42", b"0123456789"),
        ("package/steam_client_publicbeta_linuxarm64.installed", b"inst"),
        ("steamapps/common/Game/Game.exe", b"MZ"),
        ("userdata/1/save.dat", b"save"),
    ] {
        let path = steam.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let store = root.join("store").to_string_lossy().into_owned();
    let steam_s = steam.to_string_lossy().into_owned();
    let req = |op: &str, scope: Option<&str>| {
        let mut r = json!({"op": op, "root": store, "steamDir": steam_s});
        if let Some(scope) = scope {
            r["scope"] = scope.into();
        }
        r
    };

    let plan = call(req("steamRefetchPlan", None)).unwrap();
    assert_eq!(keys(&plan), ["keep", "remove", "removeBytes", "scope", "updaterPresent"]);
    assert_eq!(plan["scope"], "package");
    assert_eq!(plan["updaterPresent"], true);
    assert_eq!(plan["removeBytes"], 14);
    assert_eq!(keys(&plan["remove"][0]), ["bytes", "kind", "path"]);
    assert_eq!(plan["remove"][0], json!({"path": "package/bins_linuxarm64.zip.vz.6f50_42", "kind": "file", "bytes": 10}));
    assert_eq!(keys(&plan["keep"][0]), ["path", "reason"]);
    let reason = |p: &str| plan["keep"].as_array().unwrap().iter().find(|k| k["path"] == p).map(|k| k["reason"].clone());
    assert_eq!(reason("steamapps"), Some(json!("games")));
    assert_eq!(reason("userdata"), Some(json!("userData")));
    assert_eq!(reason("package/beta"), Some(json!("updater")));
    assert_eq!(call(req("steamRefetchPlan", Some("client"))).unwrap()["scope"], "client");

    // A running session refuses the refetch, not the plan.
    fs::create_dir_all(root.join("store/sessions")).unwrap();
    fs::write(root.join("store/sessions/s1.json"), b"{}").unwrap();
    assert!(call(req("steamRefetch", None)).unwrap_err().contains("会话"));
    assert!(call(req("steamRefetchPlan", None)).is_ok());
    fs::remove_dir_all(root.join("store/sessions")).unwrap();

    let report = call(req("steamRefetch", Some("package"))).unwrap();
    assert_eq!(report, json!({"scope": "package", "removed": 2, "freed": 14}));
    assert!(steam.join("steamrtarm64/steam").is_file() && steam.join("package/beta").is_file());
    assert!(steam.join("steamapps/common/Game/Game.exe").is_file() && steam.join("userdata/1/save.dat").is_file());
    assert!(!steam.join("package/steam_client_publicbeta_linuxarm64.installed").exists());

    assert!(call(req("steamRefetch", Some("everything"))).unwrap_err().contains("范围"));
    assert!(call(json!({"op": "steamRefetchPlan", "root": store})).unwrap_err().contains("Steam 目录"));
    let _ = fs::remove_dir_all(&root);
}
