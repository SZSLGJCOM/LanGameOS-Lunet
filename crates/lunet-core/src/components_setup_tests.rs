//! `status.setup`: the first-run install plan per session type.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::handle;
use lunet_components::tier::GpuTier;

fn scratch() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-core-setup-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

// SHA-256 of b"abc".
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// Steam rootfs plus two drivers: the preferred one uses a source that is not configured.
fn catalog() -> String {
    json!({"schema": 1, "components": [
        {"id": "steam-rootfs", "slot": "rootfsSteam", "version": "1", "schema": 1, "abi": "aarch64-rootfs",
         "sha256": ABC, "size": 3, "file": "steam.tar.zst", "source": "main"},
        {"id": "turnip-next", "slot": "vulkanDriver", "version": "2", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 5, "file": "next.zst", "source": "other", "gpuTiers": ["adrenoA7xx"],
         "priority": 9, "entry": "icd.json"},
        {"id": "turnip", "slot": "vulkanDriver", "version": "1", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 3, "file": "turnip.zst", "source": "main", "gpuTiers": ["adrenoA7xx"],
         "priority": 1, "entry": "icd.json"},
        {"id": "dxvk", "slot": "dxvk", "version": "2", "schema": 1, "abi": "arm64-v8a",
         "sha256": ABC, "size": 4, "file": "dxvk.zst", "source": "main"},
    ]})
    .to_string()
}

const MAIN_ONLY: &str = r#"{"sources":{"main":"https://mirror.invalid/c"}}"#;

fn request(root: &Path, op: &str, sources: Option<&str>) -> Value {
    let mut r =
        json!({"op": op, "root": root.to_string_lossy(), "abi": "arm64-v8a", "catalog": catalog()});
    if let Some(sources) = sources {
        r["sources"] = sources.into();
    }
    r
}

fn call(req: Value, tier: GpuTier) -> Result<Value, String> {
    handle(&req.to_string(), || tier).map(|s| serde_json::from_str(&s).unwrap())
}

#[test]
fn plan_picks_the_best_candidate_that_can_be_downloaded() {
    let root = scratch();
    let status = call(
        request(&root, "status", Some(MAIN_ONLY)),
        GpuTier::AdrenoA7xx,
    )
    .unwrap();
    let steam = &status["setup"]["steam"];
    assert_eq!(steam["blocked"], json!([]));
    assert_eq!(
        steam["install"],
        json!([
            {"slot": "rootfsSteam", "id": "steam-rootfs", "version": "1", "size": 3, "downloaded": 0},
            {"slot": "vulkanDriver", "id": "turnip", "version": "1", "size": 3, "downloaded": 0},
        ])
    );
    assert_eq!(steam["downloadBytes"], 6);
    // vkcube needs the base rootfs, which this catalog does not carry for any tier.
    assert_eq!(
        status["setup"]["vkcube"]["blocked"],
        json!([{"slot": "rootfs", "reason": "noCandidate"}])
    );
}

#[test]
fn unconfigured_sources_block_instead_of_inventing_a_location() {
    let root = scratch();
    let status = call(request(&root, "status", None), GpuTier::AdrenoA7xx).unwrap();
    let steam = &status["setup"]["steam"];
    assert_eq!(steam["install"], json!([]));
    assert_eq!(
        steam["blocked"],
        json!([
            {"slot": "rootfsSteam", "reason": "noSource"},
            {"slot": "vulkanDriver", "reason": "noSource"},
        ])
    );
}

#[test]
fn installed_slots_drop_out_of_the_plan() {
    let root = scratch();
    let mut install = request(&root, "offset", Some(MAIN_ONLY));
    install["id"] = "turnip".into();
    let part = call(install.clone(), GpuTier::AdrenoA7xx).unwrap()["part"]
        .as_str()
        .unwrap()
        .to_owned();
    fs::write(&part, b"abc").unwrap();
    install["op"] = "install".into();
    call(install, GpuTier::AdrenoA7xx).unwrap();

    let status = call(
        request(&root, "status", Some(MAIN_ONLY)),
        GpuTier::AdrenoA7xx,
    )
    .unwrap();
    assert_eq!(
        status["setup"]["steam"]["install"],
        json!([{"slot": "rootfsSteam", "id": "steam-rootfs", "version": "1", "size": 3, "downloaded": 0}])
    );
    assert_eq!(status["setup"]["steam"]["downloadBytes"], 3);
}

#[test]
fn unsupported_tier_and_missing_catalog_plan_nothing() {
    let root = scratch();
    let status = call(
        request(&root, "status", Some(MAIN_ONLY)),
        GpuTier::Other,
    )
    .unwrap();
    assert_eq!(status["profiles"]["steam"], "unsupported");
    assert_eq!(
        status["setup"]["steam"],
        json!({"install": [], "blocked": [], "optional": [], "downloadBytes": 0})
    );

    let bare = json!({"op": "status", "root": root.to_string_lossy(), "abi": "arm64-v8a"});
    let status = call(bare, GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(status["catalogConfigured"], false);
    assert_eq!(status["setup"], json!({}));
}

#[test]
fn partial_downloads_are_subtracted_and_optional_slots_are_sized() {
    let root = scratch();
    let mut offset = request(&root, "offset", Some(MAIN_ONLY));
    offset["id"] = "steam-rootfs".into();
    let part = call(offset, GpuTier::AdrenoA7xx).unwrap()["part"]
        .as_str()
        .unwrap()
        .to_owned();
    fs::write(&part, b"ab").unwrap();

    let status = call(
        request(&root, "status", Some(MAIN_ONLY)),
        GpuTier::AdrenoA7xx,
    )
    .unwrap();
    let steam = &status["setup"]["steam"];
    assert_eq!(
        steam["install"],
        json!([
            {"slot": "rootfsSteam", "id": "steam-rootfs", "version": "1", "size": 3, "downloaded": 2},
            {"slot": "vulkanDriver", "id": "turnip", "version": "1", "size": 3, "downloaded": 0},
        ])
    );
    assert_eq!(steam["downloadBytes"], 4);
    assert_eq!(
        steam["optional"],
        json!([{"slot": "dxvk", "id": "dxvk", "version": "2", "size": 4, "downloaded": 0}])
    );
    // Reading the plan neither creates nor drops parts.
    assert_eq!(fs::read(&part).unwrap(), b"ab");
}

#[test]
fn offset_lists_mirrors_after_the_primary_and_resumes_after_a_restart() {
    let root = scratch();
    let mut offset = request(&root, "offset", Some(MAIN_ONLY));
    offset["id"] = "steam-rootfs".into();
    // Without mirrors or a proxy the reply is the single configured URL, as before.
    let plain = call(offset.clone(), GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(plain["url"], "https://mirror.invalid/c/steam.tar.zst");
    assert_eq!(plain["urls"], json!(["https://mirror.invalid/c/steam.tar.zst"]));
    assert_eq!(plain["proxy"], Value::Null);
    assert_eq!(plain["offset"], 0);
    fs::write(plain["part"].as_str().unwrap(), b"ab").unwrap();

    // A new request (as after an app restart) resumes from the bytes already on disk.
    offset["sources"] = json!({
        "sources": {"main": "https://mirror.invalid/c"},
        "mirrors": {"main": ["https://mirror.invalid/c/", "https://backup.invalid/c"]},
        "proxy": "http://proxy.invalid:3128"
    })
    .to_string()
    .into();
    let mirrored = call(offset.clone(), GpuTier::AdrenoA7xx).unwrap();
    assert_eq!(mirrored["offset"], 2);
    assert_eq!(mirrored["url"], "https://mirror.invalid/c/steam.tar.zst");
    assert_eq!(
        mirrored["urls"],
        json!(["https://mirror.invalid/c/steam.tar.zst", "https://backup.invalid/c/steam.tar.zst"])
    );
    assert_eq!(mirrored["proxy"], json!({"host": "proxy.invalid", "port": 3128}));

    // A malformed proxy is reported, not silently ignored.
    offset["sources"] = r#"{"sources":{"main":"https://mirror.invalid/c"},"proxy":"socks5://p.invalid:1"}"#.into();
    assert!(call(offset, GpuTier::AdrenoA7xx).unwrap_err().contains("下载代理"));
}
