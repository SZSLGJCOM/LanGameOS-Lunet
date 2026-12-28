//! The guest GNU target uses rust-lld directly, so there is no compiler driver
//! to add the glibc startup object. Match lunet-gpu-probe's existing convention:
//! resolve Scrt1.o through the selected sysroot library path.
fn main() {
    if std::env::var("TARGET").unwrap_or_default() == "aarch64-unknown-linux-gnu" {
        println!("cargo:rustc-link-arg-bins=-l:Scrt1.o");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
