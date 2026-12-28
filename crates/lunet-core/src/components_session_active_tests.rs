//! Bridge shape of a refusal while a Linux session runs: `session_active <原文>`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::{SESSION_ACTIVE_CODE, handle};
use lunet_components::tier::GpuTier;

/// The message every session refusal carried before the code was added.
const MESSAGE: &str = "Linux 会话正在运行，请先结束会话";

fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-core-session-active-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn call(root: &Path, op: &str, extra: Value) -> Result<Value, String> {
    let mut req = json!({ "op": op, "root": root.to_string_lossy() });
    for (k, v) in extra.as_object().unwrap() {
        req[k] = v.clone();
    }
    handle(&req.to_string(), || GpuTier::Other).map(|s| serde_json::from_str(&s).unwrap())
}

/// Every op the store refuses while a lease exists, with the fields it needs.
fn refused_ops(steam: &Path) -> Vec<(&'static str, Value)> {
    vec![
        ("resetPrefix", json!({ "profile": "steam" })),
        ("resetPrefix", json!({ "profile": "vkcube", "game": "570" })),
        ("resetSettings", json!({})),
        ("restoreSettings", json!({})),
        ("steamRefetch", json!({ "steamDir": steam.to_string_lossy(), "scope": "package" })),
        ("steamRefetch", json!({ "steamDir": steam.to_string_lossy(), "scope": "client" })),
        ("gc", json!({})),
    ]
}

#[test]
fn session_refusals_carry_the_code_and_the_unchanged_message() {
    let root = scratch();
    let store = root.join("store");
    let steam = root.join("steam");
    fs::create_dir_all(steam.join("steamrtarm64")).unwrap();
    fs::write(steam.join("steamrtarm64/steam"), b"updater").unwrap();
    // Opening the store once creates it; then a session takes a lease.
    call(&store, "usage", json!({})).unwrap();
    fs::create_dir_all(store.join("sessions")).unwrap();
    fs::write(store.join("sessions/s1.json"), b"{}").unwrap();

    assert_eq!(SESSION_ACTIVE_CODE, "session_active");
    for (op, extra) in refused_ops(&steam) {
        let error = call(&store, op, extra.clone()).unwrap_err();
        assert_eq!(error, format!("session_active {MESSAGE}"), "{op} {extra}");
        let (code, message) = error.split_once(' ').unwrap();
        assert_eq!((code, message), (SESSION_ACTIVE_CODE, MESSAGE));
    }
    // Read-only ops still answer during a session.
    assert!(call(&store, "settingsBackup", json!({})).is_ok());
    assert!(call(&store, "usage", json!({})).is_ok());
    let plan = call(&store, "steamRefetchPlan", json!({ "steamDir": steam.to_string_lossy(), "scope": "package" }));
    assert!(!plan.is_err_and(|e| e.starts_with(SESSION_ACTIVE_CODE)));
    // Other refusals keep their plain message, also during a session.
    let bad = call(&store, "resetPrefix", json!({ "profile": "steam", "game": "../x" })).unwrap_err();
    assert!(!bad.starts_with(SESSION_ACTIVE_CODE), "{bad}");
    assert!(!call(&store, "resetPrefix", json!({})).unwrap_err().starts_with(SESSION_ACTIVE_CODE));

    // Session over: the same ops go through.
    fs::remove_dir_all(store.join("sessions")).unwrap();
    assert!(call(&store, "resetSettings", json!({})).is_ok());
    assert!(call(&store, "gc", json!({})).is_ok());
    assert!(call(&store, "resetPrefix", json!({ "profile": "steam" })).is_ok());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_unreadable_lease_still_counts_as_a_running_session() {
    let root = scratch();
    let store = root.join("store");
    call(&store, "usage", json!({})).unwrap();
    fs::create_dir_all(store.join("sessions")).unwrap();
    fs::write(store.join("sessions/broken.json"), b"not json").unwrap();
    assert_eq!(call(&store, "resetSettings", json!({})).unwrap_err(), format!("{SESSION_ACTIVE_CODE} {MESSAGE}"));
    let _ = fs::remove_dir_all(&root);
}
