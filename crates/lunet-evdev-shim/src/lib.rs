//! `liblunet-evdev.so`: presents `lunet-evdevd` slots as `/dev/input/event<64+N>`.
//!
//! Intercepted glibc symbols, and only these: the `open` family, `ioctl`, `dup`/`dup2`/`dup3`/
//! `fcntl(F_DUPFD*)`/`close`/`close_range`, and the `stat` family. An `open` of a slot node
//! returns a connected `AF_UNIX` stream to the slot's socket; `read`, `readv`, `__read_chk`,
//! `write`, `poll`, `select` and `epoll` then work on that real socket without help, because the
//! daemon writes whole 24-byte `input_event`s. `ioctl` answers the evdev requests from a fresh
//! state query; `stat` reports a character device `c13:(64+N)` so callers that de-duplicate by
//! `st_rdev` (SDL) see distinct devices. After `exec` the fd table is empty; an inherited socket
//! is recognised lazily through `getpeername` the first time it gets an evdev `ioctl` or an fd
//! `stat`.
//!
//! Only aarch64 and x86_64 Linux glibc are supported: the hooks use C variadics (`open`/`openat`/
//! `fcntl`/`ioctl`) matching AAPCS64 and SysV AMD64 calling conventions on Linux. Programs that
//! issue raw system calls are not covered.
//!
//! The same library carries the guest compatibility hooks the Android app sandbox makes necessary
//! (`compat`: `syscall` for the robust-list fallback, `set*id` that change nothing, `fopen`
//! and a denied `open` of `/proc/net/tcp`), so every guest process keeps exactly one preload.

#[cfg(all(
    target_os = "linux",
    target_env = "gnu",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
mod shim;
#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "aarch64"))]
mod compat;
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu", target_arch = "aarch64")),
    allow(dead_code)
)]
mod ids;
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu", target_arch = "aarch64")),
    allow(dead_code)
)]
mod tcp_table;
