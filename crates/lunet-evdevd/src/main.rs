//! `lunet-evdevd`: the only reader of the input ring inside the guest.
//!
//! Usage: `lunet-evdevd -- <program> [args...]`. The daemon attaches the ring named by
//! `LUNET_INPUT_RING`, checks the frame-version handshake once, serves every frame already
//! queued (the app attaches its pads before the guest starts, so their sockets exist before the
//! program runs), then starts the program and serves until it exits, exiting with its status.
//!
//! Per attached slot it listens on `/run/lunet/evdev/<slot>.sock`. A client's first byte picks
//! the mode: `O` (open: a 64-byte state packet, then 24-byte `struct input_event`s for as long as
//! it stays connected) or `Q` (query: the state packet, then close). Bytes a client writes later
//! (force feedback, LEDs) are read and dropped. On DETACH every connection of the slot is closed
//! and its socket removed, so later `open`s fail with `ENODEV` in the shim.

#[cfg(target_os = "linux")]
mod daemon;

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(daemon::run(std::env::args().skip(1).collect()));
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("lunet-evdevd runs only inside the Linux guest");
    std::process::exit(2);
}
