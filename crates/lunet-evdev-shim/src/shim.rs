#![allow(clippy::missing_safety_doc)]

use std::collections::BTreeMap;
use std::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_void};
use std::io::{Read, Write};
use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[allow(dead_code)]
#[path = "../../lunet-input-ring/src/evdev_model.rs"]
mod model;

use model::{
    AXES, BUS_VIRTUAL, DEVICE_VERSION, EV_VERSION, INPUT_FRAME_VERSION, INPUT_MAJOR, MODE_OPEN,
    MODE_QUERY, PadState, STATE_LEN, abs_bits, axis_index, bitmap_len, device_name, ev_bits,
    event_minor, key_bits, slot_of_node, slot_of_socket, socket_path,
};

const RTLD_NEXT: *mut c_void = -1isize as *mut c_void;
const AT_FDCWD: c_int = -100;
const AT_EMPTY_PATH: c_int = 0x1000;
const O_NONBLOCK: c_int = 0o4000;
const O_CLOEXEC: c_int = 0o2000000;
const O_CREAT: c_int = 0o100;
/// `__O_TMPFILE` (`O_TMPFILE` bits that make glibc read the `mode` argument).
#[cfg(target_arch = "aarch64")]
const O_TMPFILE_BITS: c_int = 0o20000000;
/// On x86_64 Linux, `__O_TMPFILE` is `0o20000000` and `O_TMPFILE` is `0o20200000` (includes `O_DIRECTORY`).
#[cfg(target_arch = "x86_64")]
const O_TMPFILE_BITS: c_int = 0o20200000;

/// Offsets of `st_mode` (`u32`) and `st_rdev` (`u64`) inside glibc `struct stat` / `struct stat64`.
#[cfg(target_arch = "aarch64")]
const STAT_MODE_OFFSET: usize = 16;
#[cfg(target_arch = "aarch64")]
const STAT_RDEV_OFFSET: usize = 32;
#[cfg(target_arch = "x86_64")]
const STAT_MODE_OFFSET: usize = 24;
#[cfg(target_arch = "x86_64")]
const STAT_RDEV_OFFSET: usize = 40;
const F_DUPFD: c_int = 0;
const F_SETFD: c_int = 2;
const F_DUPFD_CLOEXEC: c_int = 1030;
const CLOSE_RANGE_CLOEXEC: c_int = 4;
const AF_UNIX: u16 = 1;
const S_IFMT: u32 = 0o170000;
const S_IFCHR: u32 = 0o020000;
const S_IFSOCK: u32 = 0o140000;
const CLOCK_MONOTONIC: c_int = 1;

const ENOENT: c_int = 2;
const EFAULT: c_int = 14;
const ENODEV: c_int = 19;
const EINVAL: c_int = 22;
const ENOTTY: c_int = 25;
const ENOSYS: c_int = 38;

/// Per request round trip to `lunet-evdevd`.
const QUERY_TIMEOUT: Duration = Duration::from_millis(50);

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn __errno_location() -> *mut c_int;
    fn getpeername(fd: c_int, addr: *mut c_void, len: *mut u32) -> c_int;
}

fn set_errno(e: c_int) {
    // SAFETY: glibc returns this thread's errno slot.
    unsafe { *__errno_location() = e };
}

fn fail(e: c_int) -> c_int {
    set_errno(e);
    -1
}

/// The next definition of a libc symbol, resolved once.
macro_rules! real {
    ($name:literal as $ty:ty) => {{
        static PTR: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        let mut p = PTR.load(Ordering::Acquire);
        if p.is_null() {
            // SAFETY: NUL-terminated literal; RTLD_NEXT skips this library.
            p = unsafe { dlsym(RTLD_NEXT, concat!($name, "\0").as_ptr().cast()) };
            PTR.store(p, Ordering::Release);
        }
        // SAFETY: the symbol has the C signature `$ty` in glibc.
        (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, $ty>(p) })
    }};
}

// ------------------------------------------------------------------------------------------
// Virtual fd table
// ------------------------------------------------------------------------------------------

static TABLE: Mutex<BTreeMap<c_int, u8>> = Mutex::new(BTreeMap::new());
/// Entries in [`TABLE`]; zero lets `close`/`dup`/`fstat` skip the lock entirely.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Never do I/O while holding the guard: `close` re-enters this table.
fn table() -> MutexGuard<'static, BTreeMap<c_int, u8>> {
    TABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn lookup(fd: c_int) -> Option<u8> {
    if COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    table().get(&fd).copied()
}

fn insert(fd: c_int, slot: u8) {
    if table().insert(fd, slot).is_none() {
        COUNT.fetch_add(1, Ordering::AcqRel);
    }
}

fn remove(fd: c_int) {
    if COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    if table().remove(&fd).is_some() {
        COUNT.fetch_sub(1, Ordering::AcqRel);
    }
}

fn remove_range(first: c_uint, last: c_uint) {
    if COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut t = table();
    let before = t.len();
    t.retain(|&fd, _| !(fd >= 0 && (first..=last).contains(&(fd as c_uint))));
    COUNT.fetch_sub(before - t.len(), Ordering::AcqRel);
}

fn copy_entry(from: c_int, to: c_int) {
    remove(to);
    if let Some(slot) = lookup(from) {
        insert(to, slot);
    }
}

// ------------------------------------------------------------------------------------------
// Daemon protocol
// ------------------------------------------------------------------------------------------

fn connect(slot: u8, mode: u8) -> Option<(UnixStream, PadState)> {
    let mut stream = UnixStream::connect(socket_path(slot)).ok()?;
    stream.set_read_timeout(Some(QUERY_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(QUERY_TIMEOUT)).ok()?;
    stream.write_all(&[mode]).ok()?;
    let mut packet = [0u8; STATE_LEN];
    stream.read_exact(&mut packet).ok()?;
    let state = PadState::decode(&packet, INPUT_FRAME_VERSION)?;
    (state.slot == slot).then_some((stream, state))
}

/// Current state of a live slot; `None` once it is unplugged.
fn query(slot: u8) -> Option<PadState> {
    connect(slot, MODE_QUERY).map(|(_, state)| state)
}

fn open_slot(slot: u8, flags: c_int) -> c_int {
    let Some((stream, _)) = connect(slot, MODE_OPEN) else {
        // A node without a live daemon slot is an unplugged device.
        let node = format!("/dev/input/event{}", event_minor(slot));
        return fail(if std::path::Path::new(&node).exists() { ENODEV } else { ENOENT });
    };
    if stream.set_read_timeout(None).is_err()
        || stream.set_write_timeout(None).is_err()
        || stream.set_nonblocking(flags & O_NONBLOCK != 0).is_err()
    {
        return fail(ENODEV);
    }
    let fd = stream.into_raw_fd();
    if flags & O_CLOEXEC == 0 {
        // std always opens with CLOEXEC; honour an open without it.
        if let Some(fcntl) = real!("fcntl" as unsafe extern "C" fn(c_int, c_int, usize) -> c_int) {
            // SAFETY: plain fcntl on our own fd.
            unsafe { fcntl(fd, F_SETFD, 0) };
        }
    }
    insert(fd, slot);
    fd
}

/// Resolve a controller slot, adopting a socket inherited across `exec`.
fn slot_or_adopt(fd: c_int) -> Option<u8> {
    if let Some(slot) = lookup(fd) {
        return Some(slot);
    }
    let mut addr = [0u8; 110];
    let mut len = addr.len() as u32;
    // SAFETY: buffer and length describe a `sockaddr_un`-sized area.
    if unsafe { getpeername(fd, addr.as_mut_ptr().cast(), &mut len) } != 0 {
        return None;
    }
    let len = (len as usize).min(addr.len());
    if len <= 2 || u16::from_ne_bytes([addr[0], addr[1]]) != AF_UNIX {
        return None;
    }
    let path = &addr[2..len];
    let path = &path[..path.iter().position(|&b| b == 0).unwrap_or(path.len())];
    let slot = slot_of_socket(std::str::from_utf8(path).ok()?)?;
    query(slot)?;
    insert(fd, slot);
    Some(slot)
}

// ------------------------------------------------------------------------------------------
// Paths
// ------------------------------------------------------------------------------------------

fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Slot of a `/dev/input/event<64..72>` path, resolved against `dirfd` when relative.
fn node_slot(dirfd: c_int, path: *const c_char) -> Option<u8> {
    if path.is_null() {
        return None;
    }
    // SAFETY: callers pass a NUL-terminated path (the libc contract).
    let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
    if !bytes.windows(5).any(|w| w == b"event") {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let full = if text.starts_with('/') {
        text.to_owned()
    } else {
        let base = if dirfd == AT_FDCWD {
            std::env::current_dir().ok()?
        } else {
            std::fs::read_link(format!("/proc/self/fd/{dirfd}")).ok()?
        };
        format!("{}/{text}", base.to_str()?)
    };
    slot_of_node(&normalize(&full))
}

// ------------------------------------------------------------------------------------------
// open family
// ------------------------------------------------------------------------------------------

type OpenFn = unsafe extern "C" fn(*const c_char, c_int, ...) -> c_int;
type OpenAtFn = unsafe extern "C" fn(c_int, *const c_char, c_int, ...) -> c_int;

/// Whether `open`/`openat` with `flags` carries a third/fourth `mode` argument (glibc's
/// `__OPEN_NEEDS_MODE`). Reading it otherwise would read an argument the caller never passed.
const fn needs_mode(flags: c_int) -> bool {
    flags & O_CREAT != 0 || flags & O_TMPFILE_BITS == O_TMPFILE_BITS
}

/// A failed open of `/proc/net/tcp` (EACCES in the app sandbox) gets the rebuilt table on aarch64.
fn after_open(fd: c_int, path: *const c_char) -> c_int {
    #[cfg(target_arch = "aarch64")]
    {
        if fd >= 0 {
            return fd;
        }
        crate::compat::tcp_table_fallback(path).unwrap_or(fd)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let _ = path;
        fd
    }
}

type Open2Fn = unsafe extern "C" fn(*const c_char, c_int) -> c_int;
type OpenAt2Fn = unsafe extern "C" fn(c_int, *const c_char, c_int) -> c_int;

macro_rules! hook_open {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(path: *const c_char, flags: c_int, mut args: ...) -> c_int {
            let mode: c_uint = if needs_mode(flags) {
                // SAFETY: the C contract passes a `mode_t` exactly when `needs_mode` holds.
                unsafe { args.next_arg::<c_uint>() }
            } else {
                0
            };
            if let Some(slot) = node_slot(AT_FDCWD, path) {
                return open_slot(slot, flags);
            }
            match real!($sym as OpenFn) {
                // SAFETY: forwarded unchanged.
                Some(f) => after_open(unsafe { f(path, flags, mode) }, path),
                None => fail(ENOSYS),
            }
        }
    };
}
hook_open!(open, "open");
hook_open!(open64, "open64");

macro_rules! hook_openat {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(
            dirfd: c_int,
            path: *const c_char,
            flags: c_int,
            mut args: ...
        ) -> c_int {
            let mode: c_uint = if needs_mode(flags) {
                // SAFETY: the C contract passes a `mode_t` exactly when `needs_mode` holds.
                unsafe { args.next_arg::<c_uint>() }
            } else {
                0
            };
            if let Some(slot) = node_slot(dirfd, path) {
                return open_slot(slot, flags);
            }
            match real!($sym as OpenAtFn) {
                // SAFETY: forwarded unchanged.
                Some(f) => after_open(unsafe { f(dirfd, path, flags, mode) }, path),
                None => fail(ENOSYS),
            }
        }
    };
}
hook_openat!(openat, "openat");
hook_openat!(openat64, "openat64");

macro_rules! hook_open2 {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(path: *const c_char, flags: c_int) -> c_int {
            if let Some(slot) = node_slot(AT_FDCWD, path) {
                return open_slot(slot, flags);
            }
            match real!($sym as Open2Fn) {
                // SAFETY: forwarded unchanged.
                Some(f) => after_open(unsafe { f(path, flags) }, path),
                None => fail(ENOSYS),
            }
        }
    };
}
hook_open2!(__open_2, "__open_2");
hook_open2!(__open64_2, "__open64_2");

macro_rules! hook_openat2 {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int {
            if let Some(slot) = node_slot(dirfd, path) {
                return open_slot(slot, flags);
            }
            match real!($sym as OpenAt2Fn) {
                // SAFETY: forwarded unchanged.
                Some(f) => after_open(unsafe { f(dirfd, path, flags) }, path),
                None => fail(ENOSYS),
            }
        }
    };
}
hook_openat2!(__openat_2, "__openat_2");
hook_openat2!(__openat64_2, "__openat64_2");

// ------------------------------------------------------------------------------------------
// fd duplication and close
// ------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dup(fd: c_int) -> c_int {
    let Some(f) = real!("dup" as unsafe extern "C" fn(c_int) -> c_int) else {
        return fail(ENOSYS);
    };
    // SAFETY: forwarded unchanged.
    let new = unsafe { f(fd) };
    if new >= 0 {
        copy_entry(fd, new);
    }
    new
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dup2(old: c_int, new: c_int) -> c_int {
    let Some(f) = real!("dup2" as unsafe extern "C" fn(c_int, c_int) -> c_int) else {
        return fail(ENOSYS);
    };
    // SAFETY: forwarded unchanged.
    let r = unsafe { f(old, new) };
    if r >= 0 && old != new {
        copy_entry(old, r);
    }
    r
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dup3(old: c_int, new: c_int, flags: c_int) -> c_int {
    let Some(f) = real!("dup3" as unsafe extern "C" fn(c_int, c_int, c_int) -> c_int) else {
        return fail(ENOSYS);
    };
    // SAFETY: forwarded unchanged.
    let r = unsafe { f(old, new, flags) };
    if r >= 0 {
        copy_entry(old, r);
    }
    r
}

type FcntlFn = unsafe extern "C" fn(c_int, c_int, ...) -> c_int;

/// The third `fcntl` argument, as the Linux uAPI defines it per `cmd` (aarch64 values).
#[derive(Clone, Copy)]
enum FcntlArg {
    /// No third argument is passed.
    None,
    /// An `int` third argument.
    Int(c_int),
    /// A pointer third argument (`struct flock *`, `struct f_owner_ex *`, `u64 *`, ...).
    Ptr(*mut c_void),
}

/// Which third argument `cmd` takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FcntlKind {
    None,
    Int,
    Ptr,
}

/// How `cmd` passes its third argument; `None` for commands this table does not know.
const fn fcntl_arg_kind(cmd: c_int) -> Option<FcntlKind> {
    match cmd {
        // F_GETFD, F_GETFL, F_GETOWN, F_GETSIG, F_GETLEASE, F_GETPIPE_SZ, F_GET_SEALS
        1 | 3 | 9 | 11 | 1025 | 1032 | 1034 => Some(FcntlKind::None),
        // F_DUPFD, F_SETFD, F_SETFL, F_SETOWN, F_SETSIG, F_SETLEASE, F_NOTIFY,
        // F_DUPFD_CLOEXEC, F_SETPIPE_SZ, F_ADD_SEALS
        0 | 2 | 4 | 8 | 10 | 1024 | 1026 | 1030 | 1031 | 1033 => Some(FcntlKind::Int),
        // F_GETLK, F_SETLK, F_SETLKW (= the *64 forms on aarch64), F_SETOWN_EX, F_GETOWN_EX,
        // F_GETOWNER_UIDS, F_OFD_GETLK, F_OFD_SETLK, F_OFD_SETLKW, F_GET/SET_RW_HINT,
        // F_GET/SET_FILE_RW_HINT
        5 | 6 | 7 | 15 | 16 | 17 | 36 | 37 | 38 | 1035 | 1036 | 1037 | 1038 => Some(FcntlKind::Ptr),
        _ => None,
    }
}

macro_rules! hook_fcntl {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(fd: c_int, cmd: c_int, mut args: ...) -> c_int {
            let arg = match fcntl_arg_kind(cmd) {
                Some(FcntlKind::None) => FcntlArg::None,
                // SAFETY: the uAPI passes an `int` for this `cmd`.
                Some(FcntlKind::Int) => FcntlArg::Int(unsafe { args.next_arg::<c_int>() }),
                // SAFETY: the uAPI passes a pointer for this `cmd`. Unknown commands are read
                // as one pointer-sized argument as well, exactly as glibc's own `fcntl` does,
                // so new kernel commands keep working when forwarded.
                Some(FcntlKind::Ptr) | None => {
                    FcntlArg::Ptr(unsafe { args.next_arg::<*mut c_void>() })
                }
            };
            let Some(f) = real!($sym as FcntlFn) else {
                return fail(ENOSYS);
            };
            // SAFETY: forwarded with the same argument the caller passed.
            let r = unsafe {
                match arg {
                    FcntlArg::None => f(fd, cmd),
                    FcntlArg::Int(i) => f(fd, cmd, i),
                    FcntlArg::Ptr(p) => f(fd, cmd, p),
                }
            };
            if r >= 0 && (cmd == F_DUPFD || cmd == F_DUPFD_CLOEXEC) {
                copy_entry(fd, r);
            }
            r
        }
    };
}
hook_fcntl!(fcntl, "fcntl");
hook_fcntl!(fcntl64, "fcntl64");

#[unsafe(no_mangle)]
pub unsafe extern "C" fn close(fd: c_int) -> c_int {
    // Forget first: once closed, the number can be reused by another thread.
    remove(fd);
    match real!("close" as unsafe extern "C" fn(c_int) -> c_int) {
        // SAFETY: forwarded unchanged.
        Some(f) => unsafe { f(fd) },
        None => fail(ENOSYS),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn close_range(first: c_uint, last: c_uint, flags: c_int) -> c_int {
    let Some(f) = real!("close_range" as unsafe extern "C" fn(c_uint, c_uint, c_int) -> c_int)
    else {
        return fail(ENOSYS);
    };
    // SAFETY: forwarded unchanged.
    let r = unsafe { f(first, last, flags) };
    // With CLOSE_RANGE_CLOEXEC the fds stay open until exec, where the table is lost anyway.
    if r == 0 && flags & CLOSE_RANGE_CLOEXEC == 0 {
        remove_range(first, last);
    }
    r
}

// ------------------------------------------------------------------------------------------
// stat family
// ------------------------------------------------------------------------------------------

/// glibc's `makedev`.
fn makedev(major: u32, minor: u32) -> u64 {
    let (major, minor) = (u64::from(major), u64::from(minor));
    ((major & 0xffff_f000) << 32)
        | ((major & 0x0fff) << 8)
        | ((minor & 0xffff_ff00) << 12)
        | (minor & 0xff)
}

/// glibc `struct stat`/`stat64`: `st_mode` at [`STAT_MODE_OFFSET`] (u32), `st_rdev` at [`STAT_RDEV_OFFSET`] (u64).
unsafe fn rewrite_stat(buf: *mut c_void, slot: u8) {
    let base = buf.cast::<u8>();
    // SAFETY: the caller's buffer is a `struct stat` the real call just filled.
    unsafe {
        let mode = base.add(STAT_MODE_OFFSET).cast::<u32>();
        mode.write_unaligned((mode.read_unaligned() & !S_IFMT & !0o777) | S_IFCHR | 0o660);
        base.add(STAT_RDEV_OFFSET)
            .cast::<u64>()
            .write_unaligned(makedev(INPUT_MAJOR, event_minor(slot)));
    }
}

/// `struct statx`: `stx_mode` at 28 (u16), `stx_rdev_major`/`minor` at 128/132 (u32).
unsafe fn rewrite_statx(buf: *mut c_void, slot: u8) {
    let base = buf.cast::<u8>();
    // SAFETY: the caller's buffer is a `struct statx` the real call just filled.
    unsafe {
        let mode = base.add(28).cast::<u16>();
        let old = u32::from(mode.read_unaligned());
        mode.write_unaligned(((old & !S_IFMT & !0o777) | S_IFCHR | 0o660) as u16);
        base.add(128).cast::<u32>().write_unaligned(INPUT_MAJOR);
        base.add(132).cast::<u32>().write_unaligned(event_minor(slot));
    }
}

/// Slot behind an fd that a real `fstat` reported as `mode`.
fn fd_slot(fd: c_int, mode: u32) -> Option<u8> {
    if mode & S_IFMT == S_IFSOCK {
        slot_or_adopt(fd)
    } else {
        lookup(fd)
    }
}

unsafe fn stat_mode(buf: *mut c_void) -> u32 {
    // SAFETY: see `rewrite_stat`.
    unsafe { buf.cast::<u8>().add(STAT_MODE_OFFSET).cast::<u32>().read_unaligned() }
}

type StatFn = unsafe extern "C" fn(*const c_char, *mut c_void) -> c_int;
type FstatFn = unsafe extern "C" fn(c_int, *mut c_void) -> c_int;
type FstatatFn = unsafe extern "C" fn(c_int, *const c_char, *mut c_void, c_int) -> c_int;

fn path_stat(sym: Option<StatFn>, path: *const c_char, buf: *mut c_void) -> c_int {
    let Some(f) = sym else { return fail(ENOSYS) };
    // SAFETY: forwarded unchanged.
    let r = unsafe { f(path, buf) };
    if r == 0
        && let Some(slot) = node_slot(AT_FDCWD, path)
    {
        // SAFETY: filled by the successful call.
        unsafe { rewrite_stat(buf, slot) };
    }
    r
}

fn fd_stat(sym: Option<FstatFn>, fd: c_int, buf: *mut c_void) -> c_int {
    let Some(f) = sym else { return fail(ENOSYS) };
    // SAFETY: forwarded unchanged.
    let r = unsafe { f(fd, buf) };
    // SAFETY: filled by the successful call.
    if r == 0
        && let Some(slot) = fd_slot(fd, unsafe { stat_mode(buf) })
    {
        // SAFETY: as above.
        unsafe { rewrite_stat(buf, slot) };
    }
    r
}

fn at_stat(
    sym: Option<FstatatFn>,
    dirfd: c_int,
    path: *const c_char,
    buf: *mut c_void,
    flags: c_int,
) -> c_int {
    let Some(f) = sym else { return fail(ENOSYS) };
    // SAFETY: forwarded unchanged.
    let r = unsafe { f(dirfd, path, buf, flags) };
    if r != 0 {
        return r;
    }
    // SAFETY: `path` is NUL-terminated per the libc contract.
    let empty = !path.is_null() && unsafe { *path } == 0;
    let slot = if empty && flags & AT_EMPTY_PATH != 0 {
        // SAFETY: filled by the successful call.
        fd_slot(dirfd, unsafe { stat_mode(buf) })
    } else {
        node_slot(dirfd, path)
    };
    if let Some(slot) = slot {
        // SAFETY: filled by the successful call.
        unsafe { rewrite_stat(buf, slot) };
    }
    r
}

macro_rules! hook_stat {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(path: *const c_char, buf: *mut c_void) -> c_int {
            path_stat(real!($sym as StatFn), path, buf)
        }
    };
}
hook_stat!(stat, "stat");
hook_stat!(stat64, "stat64");
hook_stat!(lstat, "lstat");
hook_stat!(lstat64, "lstat64");

macro_rules! hook_fstat {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(fd: c_int, buf: *mut c_void) -> c_int {
            fd_stat(real!($sym as FstatFn), fd, buf)
        }
    };
}
hook_fstat!(fstat, "fstat");
hook_fstat!(fstat64, "fstat64");

macro_rules! hook_fstatat {
    ($name:ident, $sym:literal) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(
            dirfd: c_int,
            path: *const c_char,
            buf: *mut c_void,
            flags: c_int,
        ) -> c_int {
            at_stat(real!($sym as FstatatFn), dirfd, path, buf, flags)
        }
    };
}
hook_fstatat!(fstatat, "fstatat");
hook_fstatat!(fstatat64, "fstatat64");

// Pre-2.33 binaries call the versioned `__xstat` family. `dlsym` cannot reach those compat-only
// symbols in glibc 2.43, so they are served by the current functions (on aarch64 the `ver`
// argument is always 0 and the structure is the same).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __xstat(_ver: c_int, path: *const c_char, buf: *mut c_void) -> c_int {
    path_stat(real!("stat" as StatFn), path, buf)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __xstat64(_ver: c_int, path: *const c_char, buf: *mut c_void) -> c_int {
    path_stat(real!("stat64" as StatFn), path, buf)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __lxstat(_ver: c_int, path: *const c_char, buf: *mut c_void) -> c_int {
    path_stat(real!("lstat" as StatFn), path, buf)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __lxstat64(_ver: c_int, path: *const c_char, buf: *mut c_void) -> c_int {
    path_stat(real!("lstat64" as StatFn), path, buf)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __fxstat(_ver: c_int, fd: c_int, buf: *mut c_void) -> c_int {
    fd_stat(real!("fstat" as FstatFn), fd, buf)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __fxstat64(_ver: c_int, fd: c_int, buf: *mut c_void) -> c_int {
    fd_stat(real!("fstat64" as FstatFn), fd, buf)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __fxstatat(
    _ver: c_int,
    dirfd: c_int,
    path: *const c_char,
    buf: *mut c_void,
    flags: c_int,
) -> c_int {
    at_stat(real!("fstatat" as FstatatFn), dirfd, path, buf, flags)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __fxstatat64(
    _ver: c_int,
    dirfd: c_int,
    path: *const c_char,
    buf: *mut c_void,
    flags: c_int,
) -> c_int {
    at_stat(real!("fstatat64" as FstatatFn), dirfd, path, buf, flags)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn statx(
    dirfd: c_int,
    path: *const c_char,
    flags: c_int,
    mask: c_uint,
    buf: *mut c_void,
) -> c_int {
    let Some(f) = real!(
        "statx" as unsafe extern "C" fn(c_int, *const c_char, c_int, c_uint, *mut c_void) -> c_int
    ) else {
        return fail(ENOSYS);
    };
    // SAFETY: forwarded unchanged.
    let r = unsafe { f(dirfd, path, flags, mask, buf) };
    if r != 0 {
        return r;
    }
    // SAFETY: `path` is NUL-terminated per the libc contract.
    let empty = !path.is_null() && unsafe { *path } == 0;
    let slot = if empty && flags & AT_EMPTY_PATH != 0 {
        // SAFETY: `stx_mode` at 28 was filled by the successful call.
        let mode = u32::from(unsafe { buf.cast::<u8>().add(28).cast::<u16>().read_unaligned() });
        fd_slot(dirfd, mode)
    } else {
        node_slot(dirfd, path)
    };
    if let Some(slot) = slot {
        // SAFETY: filled by the successful call.
        unsafe { rewrite_statx(buf, slot) };
    }
    r
}

// ------------------------------------------------------------------------------------------
// ioctl
// ------------------------------------------------------------------------------------------

const IOC_WRITE: c_ulong = 1;
const IOC_READ: c_ulong = 2;

/// Copy `data` into the caller's `size`-byte buffer; returns the bytes copied.
unsafe fn copy_out(arg: *mut c_void, size: usize, data: &[u8]) -> c_int {
    if arg.is_null() {
        return fail(EFAULT);
    }
    let n = size.min(data.len());
    // SAFETY: the request encodes `size` as the caller's buffer length.
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), arg.cast::<u8>(), n) };
    n as c_int
}

unsafe fn put_int(arg: *mut c_void, value: c_int) -> c_int {
    if arg.is_null() {
        return fail(EFAULT);
    }
    // SAFETY: int-sized out parameter of the request.
    unsafe { arg.cast::<c_int>().write_unaligned(value) };
    0
}

/// `EVIOCGBIT` length of each event type's code space (kernel `*_MAX`).
fn type_bitmap(ev: u16) -> Option<Vec<u8>> {
    Some(match ev {
        0 => ev_bits(),
        1 => key_bits(),
        3 => abs_bits(),
        0x02 | 0x11 => vec![0; bitmap_len(0x0f)], // REL, LED
        0x04 | 0x12 => vec![0; bitmap_len(0x07)], // MSC, SND
        0x05 => vec![0; bitmap_len(0x10)],        // SW
        0x14 => vec![0; bitmap_len(0x01)],        // REP
        0x15 => vec![0; bitmap_len(0x7f)],        // FF
        _ => return None,
    })
}

unsafe fn evdev_ioctl(fd: c_int, slot: u8, request: c_ulong, arg: *mut c_void) -> c_int {
    let dir = (request >> 30) & 3;
    let size = ((request >> 16) & 0x3fff) as usize;
    let nr = (request & 0xff) as u8;
    // The kernel answers every request on a removed device with ENODEV.
    let Some(state) = query(slot) else { return fail(ENODEV) };
    // SAFETY (whole match): `arg` is the caller's out/in parameter for this request.
    unsafe {
        match (dir, nr) {
            (IOC_READ, 0x01) => put_int(arg, EV_VERSION),
            (IOC_READ, 0x02) => {
                let mut id = [0u8; 8];
                id[0..2].copy_from_slice(&BUS_VIRTUAL.to_ne_bytes());
                id[2..4].copy_from_slice(&state.vendor.to_ne_bytes());
                id[4..6].copy_from_slice(&state.product.to_ne_bytes());
                id[6..8].copy_from_slice(&DEVICE_VERSION.to_ne_bytes());
                let r = copy_out(arg, size, &id);
                if r < 0 { r } else { 0 }
            }
            (IOC_READ, 0x06) => {
                let mut name = device_name(slot).into_bytes();
                name.push(0);
                copy_out(arg, size, &name)
            }
            (IOC_READ, 0x07) => {
                let mut phys = format!("lunet/input{}", event_minor(slot)).into_bytes();
                phys.push(0);
                copy_out(arg, size, &phys)
            }
            (IOC_READ, 0x08) => fail(ENOENT), // EVIOCGUNIQ: no unique id
            (IOC_READ, 0x09) => copy_out(arg, size, &[0; 8]), // EVIOCGPROP
            (IOC_READ, 0x18) => copy_out(arg, size, &state.key_state_bits()), // EVIOCGKEY
            (IOC_READ, 0x19..=0x1b) => copy_out(arg, size, &[0; 8]), // LED / SND / SW
            (IOC_READ, 0x20..=0x3f) => match type_bitmap(u16::from(nr - 0x20)) {
                Some(bits) => copy_out(arg, size, &bits),
                None => fail(EINVAL),
            },
            (IOC_READ, 0x40..=0x7f) => match axis_index(u16::from(nr - 0x40)) {
                Some(i) => {
                    let info = AXES[i];
                    let mut abs = [0u8; 24];
                    for (k, v) in [state.abs[i], info.min, info.max, info.fuzz, info.flat, 0]
                        .into_iter()
                        .enumerate()
                    {
                        abs[k * 4..k * 4 + 4].copy_from_slice(&v.to_ne_bytes());
                    }
                    let r = copy_out(arg, size, &abs);
                    if r < 0 { r } else { 0 }
                }
                None => fail(EINVAL),
            },
            (IOC_READ, 0x84) => put_int(arg, 0), // EVIOCGEFFECTS: no force feedback
            // EVIOCGRAB is accepted for compatibility. The daemon sends events per connection.
            (IOC_WRITE, 0x90) => 0,
            (IOC_WRITE, 0x91) => 0, // EVIOCREVOKE
            (IOC_WRITE, 0xa0) => {
                if arg.is_null() {
                    return fail(EFAULT);
                }
                // EVIOCSCLOCKID validates the clock ID. The daemon timestamps events in CLOCK_MONOTONIC.
                let clock = arg.cast::<c_int>().read_unaligned();
                if cfg!(debug_assertions) && clock != CLOCK_MONOTONIC {
                    eprintln!(
                        "lunet-evdev: fd {fd} EVIOCSCLOCKID requested clock {clock}; \
                         events stay CLOCK_MONOTONIC"
                    );
                }
                if matches!(clock, 0 | CLOCK_MONOTONIC | 7) {
                    0
                } else {
                    fail(EINVAL)
                }
            }
            _ => fail(EINVAL), // includes EVIOCSFF / EVIOCRMFF / EVIOCSABS
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ioctl(fd: c_int, request: c_ulong, mut args: ...) -> c_int {
    // SAFETY: every ioctl this shim handles or forwards takes one pointer-sized argument; glibc's
    // own `ioctl` reads it the same way for all requests.
    let arg = unsafe { args.next_arg::<*mut c_void>() };
    let kind = ((request >> 8) & 0xff) as u8;
    if (kind == b'E' || kind == b'j')
        && let Some(slot) = slot_or_adopt(fd)
    {
        if kind == b'j' {
            // No joydev interface: callers fall back to evdev.
            return fail(ENOTTY);
        }
        // SAFETY: `arg` belongs to this request.
        return unsafe { evdev_ioctl(fd, slot, request, arg) };
    }
    match real!("ioctl" as unsafe extern "C" fn(c_int, c_ulong, ...) -> c_int) {
        // SAFETY: forwarded unchanged.
        Some(f) => unsafe { f(fd, request, arg) },
        None => fail(ENOSYS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_normalize_to_slot_nodes() {
        assert_eq!(slot_of_node(&normalize("/dev/input/../input/./event65")), Some(1));
        assert_eq!(slot_of_node(&normalize("/dev/input/event63")), None);
        assert_eq!(slot_of_node(&normalize("/dev/input/event072")), None);
    }

    #[test]
    fn makedev_matches_glibc_for_input_minors() {
        assert_eq!(makedev(13, 64), (13 << 8) | 64);
    }

    #[test]
    fn table_tracks_dup_and_close_range() {
        insert(900, 2);
        copy_entry(900, 901);
        assert_eq!(lookup(901), Some(2));
        remove_range(900, 901);
        assert!(lookup(900).is_none() && lookup(901).is_none());
    }
}
