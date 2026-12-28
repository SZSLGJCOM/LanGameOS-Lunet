//! A bin on `aarch64-unknown-linux-gnu` links with rust-lld straight against the rootfs glibc
//! sysroot (see `.cargo/config.toml`), which has no GCC driver to add the C start file. glibc's
//! `Scrt1.o` provides `_start` (glibc >= 2.34 passes no init/fini, so crti/crtn are not needed);
//! `-l:` finds it on the sysroot `-L` path the target rustflags already give.
fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if target == "aarch64-unknown-linux-gnu" {
        println!("cargo:rustc-link-arg-bins=-l:Scrt1.o");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
