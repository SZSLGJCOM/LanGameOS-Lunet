//! Bridge shape of `inputProfile` controls, `setInputLayout` and `resetInputLayout`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::handle;
use lunet_components::tier::GpuTier;

fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-core-input-layout-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn call(req: Value) -> Result<Value, String> {
    handle(&req.to_string(), || GpuTier::Other).map(|s| serde_json::from_str(&s).unwrap())
}

fn sorted_keys(v: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

fn control<'a>(reply: &'a Value, id: &str) -> &'a Value {
    reply["controls"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()
}

fn near(v: &Value, want: f64) -> bool {
    (v.as_f64().unwrap() - want).abs() < 1e-6
}

#[test]
fn input_layout_write_back_through_the_bridge() {
    let root = scratch();
    let root_s = root.to_string_lossy().into_owned();
    let p = call(json!({"op": "inputProfile", "root": root_s, "game": "620"})).unwrap();
    assert_eq!(sorted_keys(&p), ["controls", "game", "profile", "remapCodes", "source"]);
    assert_eq!(sorted_keys(control(&p, "A")), ["bind", "id", "keyCode", "kind", "label", "size", "x", "y"]);
    assert_eq!(sorted_keys(control(&p, "LSTICK")), ["axisX", "axisY", "bind", "id", "kind", "label", "size", "x", "y"]);
    assert_eq!(sorted_keys(control(&p, "lunet_menu")), ["id", "kind", "size", "x", "y"]);
    assert_eq!(control(&p, "lunet_menu")["kind"], "menu");
    assert_eq!(control(&p, "DPAD_UP")["group"], "dpad");
    assert_eq!(control(&p, "DPAD_UP")["keyCode"], 19);

    let layout = json!({"placements": {"A": {"x": 0.6, "y": 0.5, "size": 0.2},
                                       "lunet_menu": {"x": 0.5, "y": 0.1, "size": 0.1}},
                        "opacity": 0.8});
    let saved = call(json!({"op": "setInputLayout", "root": root_s, "game": "620", "layout": layout})).unwrap();
    assert_eq!(sorted_keys(&saved), ["controls", "game", "profile", "remapCodes", "source"]);
    assert_eq!((saved["source"].clone(), saved["game"].clone()), (json!("game"), json!("620")));
    assert!(near(&control(&saved, "A")["x"], 0.6) && near(&control(&saved, "A")["size"], 0.2));
    assert!(near(&saved["profile"]["opacity"], 0.8));
    let again = call(json!({"op": "inputProfile", "root": root_s, "game": "620"})).unwrap();
    assert_eq!(again["source"], "game");
    assert_eq!(again["controls"], saved["controls"]);
    assert!(near(&control(&again, "lunet_menu")["y"], 0.1));

    let bad = |layout: Value| call(json!({"op": "setInputLayout", "root": root_s, "game": "620", "layout": layout}));
    assert!(bad(json!({"placements": {"TURBO": {"x": 0.5, "y": 0.5, "size": 0.1}}})).unwrap_err().contains("TURBO"));
    assert!(bad(json!({"placements": {"A": {"x": 1.5, "y": 0.5, "size": 0.1}}})).unwrap_err().contains("超出范围"));
    assert!(bad(json!({"placements": {"A": {"x": 0.5, "y": 0.5, "size": -0.2}}})).is_err());
    assert!(bad(json!({"placements": {"A": {"x": 0.5}}})).unwrap_err().contains("按键布局无效"));
    assert!(call(json!({"op": "setInputLayout", "root": root_s, "game": "620"})).unwrap_err().contains("缺少按键布局"));
    // A refused layout left the stored one alone.
    let kept = call(json!({"op": "inputProfile", "root": root_s, "game": "620"})).unwrap();
    assert!(near(&control(&kept, "A")["x"], 0.6));

    let reset = call(json!({"op": "resetInputLayout", "root": root_s, "game": "620"})).unwrap();
    assert_eq!(reset["source"], "game");
    assert!(near(&control(&reset, "A")["x"], 0.88));
    assert!(near(&reset["profile"]["opacity"], 0.5));
    // The default profile (no game).
    let d = call(json!({"op": "setInputLayout", "root": root_s, "layout": {"placements": {"B": {"x": 0.9, "y": 0.5, "size": 0.15}}}})).unwrap();
    assert_eq!((d["source"].clone(), d["game"].clone()), (json!("default"), Value::Null));
    let _ = fs::remove_dir_all(&root);
}
