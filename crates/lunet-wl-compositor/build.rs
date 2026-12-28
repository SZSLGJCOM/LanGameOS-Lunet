//! Android links smithay's keyboard support against the cross-compiled libxkbcommon that ships in
//! the APK next to the other native libraries. Its directory comes from the build environment.

fn main() {
    // The guest cross build links with rust-lld directly. A native compiler
    // driver already supplies the startup object for its own examples.
    if std::env::var("TARGET").as_deref() == Ok("aarch64-unknown-linux-gnu")
        && std::env::var_os("LUNET_GLIBC_SYSROOT").is_some()
    {
        println!("cargo:rustc-link-arg-examples=-l:Scrt1.o");
    }
    println!("cargo:rerun-if-env-changed=LUNET_GLIBC_SYSROOT");
    println!("cargo:rerun-if-env-changed=LUNET_XKBCOMMON_LIB_DIR");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
        return;
    }
    // Present-path diagnostics (`android::log` -> __android_log_print).
    println!("cargo:rustc-link-lib=log");
    match std::env::var("LUNET_XKBCOMMON_LIB_DIR") {
        Ok(dir) if !dir.trim().is_empty() => {
            println!("cargo:rustc-link-search=native={dir}");
        }
        _ => panic!(
            "LUNET_XKBCOMMON_LIB_DIR must point at the directory holding the target ABI's \
             libxkbcommon.so packaged with Lunet"
        ),
    }
    compile_gralloc4_helper();
}

fn compile_gralloc4_helper() {
    println!("cargo:rerun-if-changed=native/lunet_gralloc4_helper.cpp");
    println!("cargo:rerun-if-changed=native/gralloc4_query.cpp");
    println!("cargo:rerun-if-changed=native/gralloc4_query.h");
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let target = std::env::var("TARGET").unwrap_or_default();
    let underscored = target.replace('-', "_");
    println!("cargo:rerun-if-env-changed=CXX_{underscored}");
    println!("cargo:rerun-if-env-changed=CXX_{target}");
    println!("cargo:rerun-if-env-changed=CXX");
    let cxx = std::env::var(format!("CXX_{underscored}"))
        .or_else(|_| std::env::var(format!("CXX_{target}")))
        .or_else(|_| std::env::var("CXX"))
        .unwrap_or_default();
    if cxx.is_empty() {
        panic!("CXX is required to compile lunet_gralloc4_helper.cpp for Android");
    }
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let helper_src = manifest.join("native/lunet_gralloc4_helper.cpp");
    let query_src = manifest.join("native/gralloc4_query.cpp");
    let profile_dir = std::path::Path::new(&out)
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from(&out));
    let dest = profile_dir.join("liblunet_gralloc4_helper.so");
    // The snapshot exporter removes selected final outputs before each build.
    // Cargo must rerun this producer when the helper disappears from a warm target.
    println!("cargo:rerun-if-changed={}", dest.display());
    let status = std::process::Command::new(&cxx)
        .args(["-fPIE", "-pie", "-O2", "-std=c++17"])
        .arg(&helper_src)
        .arg(&query_src)
        .args(["-landroid", "-llog", "-ldl", "-Wl,-rpath,$ORIGIN"])
        .arg("-o")
        .arg(&dest)
        .status()
        .unwrap_or_else(|e| panic!("failed to spawn {cxx}: {e}"));
    if !status.success() {
        panic!("lunet_gralloc4_helper.cpp link failed");
    }
}
