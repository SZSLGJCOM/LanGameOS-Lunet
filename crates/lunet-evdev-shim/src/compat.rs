//! Linux behaviour the Android app sandbox removes and the Steam client needs, restored inside
//! the guest process. PRoot covers what it can see at the system-call level (`--sysvipc`,
//! `--link2symlink`, the `/dev/shm` bind; see `lunet-guest-launcher`); these three are what is
//! left, because they depend on the sandbox's answers rather than on paths:
//!
//! - `set_robust_list`/`get_robust_list` fail with ENOSYS in the app session. glibc ignores the
//!   failed registration, but the Steam client asks `get_robust_list` for its own list and aborts
//!   ("robust_list is corrupt") when that fails. The `syscall()` wrapper keeps a per-thread head.
//!   The kernel never sees it, so robust futexes are not released when a thread dies.
//! - `set*id` calls that change nothing are answered locally (see `ids.rs`).
//! - `/proc/net/tcp` is EACCES; a denied open returns a memfd built from the guest's own
//!   connected IPv4 sockets (see `tcp_table.rs`), found through `pidfd_getfd`.

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_void};
use std::sync::atomic::{AtomicPtr, Ordering};

use crate::ids;
use crate::tcp_table::{self, TcpRow};

const ENOSYS: c_int = 38;
const EPERM: c_int = 1;
const EINVAL: c_int = 22;
const EACCES: c_int = 13;
#[cfg(target_arch = "aarch64")]
const SYS_SET_ROBUST_LIST: c_long = 99;
#[cfg(target_arch = "aarch64")]
const SYS_GET_ROBUST_LIST: c_long = 100;
#[cfg(target_arch = "x86_64")]
const SYS_SET_ROBUST_LIST: c_long = 273;
#[cfg(target_arch = "x86_64")]
const SYS_GET_ROBUST_LIST: c_long = 274;
const SYS_PIDFD_OPEN: c_long = 434;
const SYS_PIDFD_GETFD: c_long = 438;
const MFD_CLOEXEC: c_uint = 1;
const AF_INET: u16 = 2;
/// `sizeof(struct robust_list_head)` on 64-bit.
const ROBUST_HEAD_LEN: usize = 24;
/// glibc's `offsetof(struct pthread, robust_head) - offsetof(..., lock)` equivalent for an empty
/// list; any value works because the list is empty, glibc itself uses a negative offset.
const EMPTY_FUTEX_OFFSET: isize = -32;

unsafe extern "C" {
    fn __errno_location() -> *mut c_int;
    fn gettid() -> c_int;
    fn getresuid(r: *mut u32, e: *mut u32, s: *mut u32) -> c_int;
    fn getresgid(r: *mut u32, e: *mut u32, s: *mut u32) -> c_int;
    fn getuid() -> u32;
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
    fn write(fd: c_int, buf: *const c_void, len: usize) -> isize;
    fn lseek(fd: c_int, off: i64, whence: c_int) -> i64;
    fn close(fd: c_int) -> c_int;
    fn fdopen(fd: c_int, mode: *const c_char) -> *mut c_void;
    fn getsockname(fd: c_int, addr: *mut c_void, len: *mut u32) -> c_int;
    fn getpeername(fd: c_int, addr: *mut c_void, len: *mut u32) -> c_int;
}

const RTLD_NEXT: *mut c_void = -1isize as *mut c_void;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// The next definition of a libc symbol, resolved once into `cache`.
fn next_symbol(cache: &AtomicPtr<c_void>, name: &CStr) -> Option<*mut c_void> {
    let mut p = cache.load(Ordering::Acquire);
    if p.is_null() {
        // SAFETY: NUL-terminated name; RTLD_NEXT skips this library.
        p = unsafe { dlsym(RTLD_NEXT, name.as_ptr()) };
        cache.store(p, Ordering::Release);
    }
    (!p.is_null()).then_some(p)
}

/// `next_symbol` with a per-call-site cache, transmuted to the C signature `$ty`.
macro_rules! next {
    ($name:literal as $ty:ty) => {{
        static CACHE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        // SAFETY: the glibc symbol has the C signature `$ty`.
        next_symbol(&CACHE, $name).map(|p| unsafe { std::mem::transmute::<*mut c_void, $ty>(p) })
    }};
}

fn fail(e: c_int) -> c_int {
    set_errno(e);
    -1
}

fn errno() -> c_int {
    // SAFETY: glibc returns this thread's errno slot.
    unsafe { *__errno_location() }
}

fn set_errno(e: c_int) {
    // SAFETY: as above.
    unsafe { *__errno_location() = e };
}

// ------------------------------------------------------------------------------------------
// robust_list
// ------------------------------------------------------------------------------------------

/// `[prev, next, futex_offset, pending]`: glibc keeps a pointer to the head in the word just
/// before it, and the Steam client checks that word, so the empty head carries it too.
#[repr(C)]
struct EmptyHead([usize; 4]);

thread_local! {
    /// What this thread registered (0 = nothing yet), and its length.
    static ROBUST: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static EMPTY: std::cell::UnsafeCell<EmptyHead> = const { std::cell::UnsafeCell::new(EmptyHead([0; 4])) };
}

/// Only reached after the kernel answered ENOSYS.
fn robust_list(nr: c_long, a0: c_long, a1: c_long, a2: c_long) -> c_long {
    if nr == SYS_SET_ROBUST_LIST {
        if a1 as usize != ROBUST_HEAD_LEN {
            set_errno(EINVAL);
            return -1;
        }
        ROBUST.with(|r| r.set((a0 as usize, a1 as usize)));
        return 0;
    }
    // SAFETY: plain query of this thread's id.
    if a0 != 0 && a0 != c_long::from(unsafe { gettid() }) {
        set_errno(EPERM);
        return -1;
    }
    let (mut head, mut len) = ROBUST.with(Cell::get);
    if head == 0 {
        head = EMPTY.with(|cell| {
            let words = cell.get().cast::<usize>();
            // SAFETY: thread-local storage, alive for this thread; only this thread writes it.
            unsafe {
                let head = words.add(1);
                *words = head as usize;
                *head = head as usize;
                *words.add(2) = EMPTY_FUTEX_OFFSET as usize;
                *words.add(3) = 0;
                head as usize
            }
        });
        len = ROBUST_HEAD_LEN;
        ROBUST.with(|r| r.set((head, len)));
    }
    // SAFETY: the caller passes writable `struct robust_list_head **` and `size_t *` (or NULL).
    unsafe {
        if a1 != 0 {
            *(a1 as *mut usize) = head;
        }
        if a2 != 0 {
            *(a2 as *mut usize) = len;
        }
    }
    0
}

type SyscallFn = unsafe extern "C" fn(c_long, ...) -> c_long;

fn real_syscall() -> Option<SyscallFn> {
    next!(c"syscall" as SyscallFn)
}

/// glibc `syscall()`: forwarded unchanged, except the robust-list fallback above.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn syscall(nr: c_long, mut args: ...) -> c_long {
    let mut a = [0 as c_long; 6];
    for slot in &mut a {
        // SAFETY: AAPCS64 variadic slots are register/stack words; unused ones are ignored by
        // the kernel, exactly as glibc's own wrapper reads all six.
        *slot = unsafe { args.next_arg::<c_long>() };
    }
    let Some(real) = real_syscall() else {
        set_errno(ENOSYS);
        return -1;
    };
    // SAFETY: forwarded unchanged.
    let r = unsafe { real(nr, a[0], a[1], a[2], a[3], a[4], a[5]) };
    if r == -1 && errno() == ENOSYS && (nr == SYS_SET_ROBUST_LIST || nr == SYS_GET_ROBUST_LIST) {
        return robust_list(nr, a[0], a[1], a[2]);
    }
    r
}

// ------------------------------------------------------------------------------------------
// set*id that change nothing
// ------------------------------------------------------------------------------------------

fn uids() -> [u32; 3] {
    let mut v = [0u32; 3];
    // SAFETY: three valid out-pointers.
    unsafe { getresuid(&mut v[0], &mut v[1], &mut v[2]) };
    v
}

fn gids() -> [u32; 3] {
    let mut v = [0u32; 3];
    // SAFETY: three valid out-pointers.
    unsafe { getresgid(&mut v[0], &mut v[1], &mut v[2]) };
    v
}

macro_rules! hook_id1 {
    ($name:ident, $sym:literal, $cur:ident) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(id: u32) -> c_int {
            if ids::single_is_noop($cur(), id) {
                return 0;
            }
            match next!($sym as unsafe extern "C" fn(u32) -> c_int) {
                // SAFETY: forwarded unchanged.
                Some(f) => unsafe { f(id) },
                None => fail(EPERM),
            }
        }
    };
}
hook_id1!(setuid, c"setuid", uids);
hook_id1!(seteuid, c"seteuid", uids);
hook_id1!(setgid, c"setgid", gids);
hook_id1!(setegid, c"setegid", gids);

macro_rules! hook_id2 {
    ($name:ident, $sym:literal, $cur:ident) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(r: u32, e: u32) -> c_int {
            if ids::re_is_noop($cur(), r, e) {
                return 0;
            }
            match next!($sym as unsafe extern "C" fn(u32, u32) -> c_int) {
                // SAFETY: forwarded unchanged.
                Some(f) => unsafe { f(r, e) },
                None => fail(EPERM),
            }
        }
    };
}
hook_id2!(setreuid, c"setreuid", uids);
hook_id2!(setregid, c"setregid", gids);

macro_rules! hook_id3 {
    ($name:ident, $sym:literal, $cur:ident) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(r: u32, e: u32, s: u32) -> c_int {
            if ids::res_is_noop($cur(), [r, e, s]) {
                return 0;
            }
            match next!($sym as unsafe extern "C" fn(u32, u32, u32) -> c_int) {
                // SAFETY: forwarded unchanged.
                Some(f) => unsafe { f(r, e, s) },
                None => fail(EPERM),
            }
        }
    };
}
hook_id3!(setresuid, c"setresuid", uids);
hook_id3!(setresgid, c"setresgid", gids);

// ------------------------------------------------------------------------------------------
// /proc/net/tcp
// ------------------------------------------------------------------------------------------

#[repr(C)]
#[derive(Default)]
struct SockaddrIn {
    family: u16,
    port_be: u16,
    addr: u32,
    zero: [u8; 8],
}

fn inet_name(fd: c_int, peer: bool) -> Option<SockaddrIn> {
    let mut sa = SockaddrIn::default();
    let mut len = size_of::<SockaddrIn>() as u32;
    let p = (&raw mut sa).cast::<c_void>();
    // SAFETY: `sa` is a writable sockaddr_in of `len` bytes.
    let r = unsafe { if peer { getpeername(fd, p, &mut len) } else { getsockname(fd, p, &mut len) } };
    (r == 0 && sa.family == AF_INET).then_some(sa)
}

/// Connected IPv4 sockets of every guest process this uid can reach.
fn guest_rows() -> Vec<TcpRow> {
    let Some(real) = real_syscall() else { return Vec::new() };
    // SAFETY: plain query.
    let uid = unsafe { getuid() };
    let mut rows = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else { return rows };
    for pid in procs.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok()) {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        let mut pidfd: c_int = -1;
        for entry in fds.flatten() {
            let Some(target) = entry.file_name().to_str().and_then(|n| n.parse::<c_long>().ok()) else { continue };
            let Some(inode) = std::fs::read_link(entry.path()).ok().and_then(|l| tcp_table::socket_inode(l.to_str()?)) else { continue };
            if pidfd < 0 {
                // SAFETY: pidfd_open(pid, 0).
                pidfd = unsafe { real(SYS_PIDFD_OPEN, c_long::from(pid), 0 as c_long) } as c_int;
                if pidfd < 0 {
                    break;
                }
            }
            // SAFETY: pidfd_getfd(pidfd, fd, 0) returns a new fd we own.
            let fd = unsafe { real(SYS_PIDFD_GETFD, c_long::from(pidfd), target, 0 as c_long) } as c_int;
            if fd < 0 {
                continue;
            }
            if let (Some(me), Some(peer)) = (inet_name(fd, false), inet_name(fd, true)) {
                rows.push(TcpRow {
                    local_addr: me.addr,
                    local_port: u16::from_be(me.port_be),
                    remote_addr: peer.addr,
                    remote_port: u16::from_be(peer.port_be),
                    uid,
                    inode,
                });
            }
            // SAFETY: our own duplicate.
            unsafe { close(fd) };
        }
        if pidfd >= 0 {
            // SAFETY: our own pidfd.
            unsafe { close(pidfd) };
        }
    }
    rows.sort_by_key(|r| (r.local_port, r.inode));
    rows.dedup_by_key(|r| r.inode);
    rows
}

/// After a failed open: a readable memfd with the rebuilt table when `path` is the TCP table
/// and the sandbox denied it; otherwise `None` (errno untouched).
pub(crate) fn tcp_table_fallback(path: *const c_char) -> Option<c_int> {
    if path.is_null() || errno() != EACCES {
        return None;
    }
    // SAFETY: the caller's NUL-terminated path.
    if !tcp_table::is_tcp_table(unsafe { CStr::from_ptr(path) }.to_bytes()) {
        return None;
    }
    let text = tcp_table::render(&guest_rows());
    // SAFETY: NUL-terminated name.
    let fd = unsafe { memfd_create(c"lunet-net-tcp".as_ptr(), MFD_CLOEXEC) };
    if fd < 0 {
        set_errno(EACCES);
        return None;
    }
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        // SAFETY: valid buffer of `rest.len()` bytes.
        let n = unsafe { write(fd, rest.as_ptr().cast(), rest.len()) };
        if n <= 0 {
            break;
        }
        rest = &rest[n as usize..];
    }
    // SAFETY: rewind our own memfd.
    unsafe { lseek(fd, 0, 0) };
    Some(fd)
}

type FopenFn = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void;

macro_rules! hook_fopen {
    ($name:ident, $sym:literal) => {
        /// glibc's `fopen` opens through an internal call the `open` hooks never see.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(path: *const c_char, mode: *const c_char) -> *mut c_void {
            let Some(real) = next!($sym as FopenFn) else {
                set_errno(ENOSYS);
                return std::ptr::null_mut();
            };
            // SAFETY: forwarded unchanged.
            let file = unsafe { real(path, mode) };
            if !file.is_null() {
                return file;
            }
            match tcp_table_fallback(path) {
                Some(fd) => {
                    // SAFETY: our own memfd; "r" matches its use.
                    let file = unsafe { fdopen(fd, c"r".as_ptr()) };
                    if file.is_null() {
                        // SAFETY: still ours when fdopen failed.
                        unsafe { close(fd) };
                    }
                    file
                }
                None => file,
            }
        }
    };
}
hook_fopen!(fopen, c"fopen");
hook_fopen!(fopen64, c"fopen64");
