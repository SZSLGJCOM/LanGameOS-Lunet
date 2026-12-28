//! Runs tauri-build for Windows targets and decides whether the frontend can be embedded.
//!
//! `ui/dist` is generated (`npm ci && npm run build` in `ui/`) and not checked in. Without it:
//! * a release build stops with an explicit error (no blank shell is ever produced);
//! * other builds (`cargo test --workspace`, `cargo check`) compile a stub entry point
//!   (`cfg(lunet_ui_missing_dist)`) that only reports the missing frontend, so machines without
//!   Node keep building and testing the rest of the workspace. The bridge tests still run.

use std::path::Path;

#[path = "src/command_list.rs"]
mod command_list;
#[path = "src/update_config.rs"]
mod update_config;
use command_list::host_commands;

fn embed_updates() {
    println!("cargo:rerun-if-env-changed=LUNET_HOST_UPDATE_CONFIG");
    println!("cargo:rerun-if-changed=src/update_config.rs");
    let mut bytes = Vec::new();
    if let Some(path) = std::env::var_os("LUNET_HOST_UPDATE_CONFIG") {
        assert!(
            std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
                && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
                && std::env::var_os("CARGO_FEATURE_CUSTOM_PROTOCOL").is_some(),
            "Host updates require the embedded Windows x64 frontend"
        );
        let path = Path::new(&path).canonicalize().expect("cannot find LUNET_HOST_UPDATE_CONFIG");
        println!("cargo:rerun-if-changed={}", path.display());
        assert!(path.metadata().unwrap().len() <= update_config::MAX_DOCUMENT);
        bytes = std::fs::read(path).expect("cannot read LUNET_HOST_UPDATE_CONFIG");
        update_config::Config::parse(&bytes).expect("invalid LUNET_HOST_UPDATE_CONFIG");
    }
    let out = std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR");
    std::fs::write(Path::new(&out).join("host-update.json"), bytes).expect("cannot embed update config");
}

fn main() {
    embed_updates();
    println!("cargo:rustc-check-cfg=cfg(lunet_ui_missing_dist)");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/command_list.rs");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=capabilities");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        // The window is Windows-only; other targets build the stub without Tauri.
        println!("cargo:rustc-cfg=lunet_ui_missing_dist");
        return;
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR");
    // Match the Tauri CLI's frontend override when building from a source snapshot.
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    let config = std::env::var("TAURI_CONFIG")
        .ok()
        .map(|json| serde_json::from_str::<serde_json::Value>(&json).expect("invalid TAURI_CONFIG"));
    let dist = config
        .as_ref()
        .and_then(|cfg| cfg.pointer("/build/frontendDist"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("ui/dist");
    let frontend = Path::new(&manifest).join(dist);
    println!("cargo:rerun-if-changed={}", frontend.display());
    let index = frontend.join("index.html");
    let embedding = std::env::var_os("CARGO_FEATURE_CUSTOM_PROTOCOL").is_some();
    if embedding && !index.is_file() {
        if config.is_some() || std::env::var("PROFILE").as_deref() == Ok("release") {
            panic!(
                "lunet-host-ui: 缺少前端产物 {}。请先在 crates/lunet-host-ui/ui 执行 \
                 `npm ci` 和 `npm run build`，再构建 release。",
                index.display()
            );
        }
        println!(
            "cargo:warning=lunet-host-ui: ui/dist 不存在，本次只编译占位入口（不含界面）；\
             需要界面时先在 ui/ 执行 npm ci && npm run build"
        );
        println!("cargo:rustc-cfg=lunet_ui_missing_dist");
        // Do not run tauri-build: workspace tests must not require Node or a frontend dist.
        return;
    }
    let mut attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(host_commands!(names)));
    if std::env::var("PROFILE").as_deref() == Ok("debug") {
        // Tauri's static CRT shim supplies its own msvcrt.lib. Cargo also passes
        // that search path to other workspace crates' doctests on MSVC.
        attributes = attributes.windows_attributes(
            tauri_build::WindowsAttributes::new().static_vc_runtime(false),
        );
    }
    tauri_build::try_build(attributes).expect("failed to run the Tauri build script");
}
