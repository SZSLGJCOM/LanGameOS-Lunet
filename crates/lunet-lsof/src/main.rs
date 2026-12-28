//! `lunet-lsof`: a Steam-facing subset of `lsof(8)` for `GetIPCConnectionDetails`.
//!
//! Observed argv: `lsof -P -F upnR -i TCP@127.0.0.1:<port>`.
//! This binary is meant to run inside the Linux guest; host builds only compile
//! the argument/table parsers so the contract can be tested on Windows.

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(linux::run(std::env::args().skip(1)));
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("lunet-lsof runs only inside the Linux guest");
    std::process::exit(2);
}
