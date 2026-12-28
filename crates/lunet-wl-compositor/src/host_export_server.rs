//! Host listener for `lunet-hexp-swapchain-v1`.
//!
//! The compositor binds `{runtime_dir}/host-export.sock` before the guest is
//! spawned. JSON `present` drives `ASurfaceTransaction_setBuffer`; wl_surface
//! / Xwayland commits of the same AHB are marked bypass so they do not scanout
//! a second time. `LUNET_HOST_EXPORT=0` leaves the socket unbound.

use std::sync::Mutex;
#[cfg(any(unix, test))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(any(target_os = "android", test))]
use std::time::Duration;

use lunet_pc_runtime::host_export_swapchain::host_export_enabled;
use crate::frame_transfer::TransferTracker;

/// Runtime-dir file advertising the host's Gralloc-verified allocatable fourccs (one per line,
/// e.g. `AB24`) for the guest Vulkan implicit format-filter layer.
pub const HOST_EXPORT_FOURCCS_FILE: &str = "host-export-fourccs";

static SOCKET_SESSION: AtomicBool = AtomicBool::new(false);
static CLEAR_STICKY: AtomicBool = AtomicBool::new(false);
static HOST_EXPORT_FPS_LIMIT: AtomicU32 = AtomicU32::new(0);

/// Recheck the FPS ceiling and shutdown during long pacing waits.
#[cfg(any(target_os = "android", test))]
const MAX_PACE_WAIT: Duration = Duration::from_millis(100);

#[cfg(any(target_os = "android", test))]
fn bounded_pace_wait(limiter_wait: Duration, remaining_budget: Duration) -> Duration {
    limiter_wait.min(remaining_budget).min(MAX_PACE_WAIT)
}

/// Update the live FPS ceiling for zero-copy `host-export` Vulkan/DXVK swapchains
/// (`None` = uncapped, `Some(15..=240)` = drift-compensated frame pacing cap).
pub fn set_fps_limit(fps: Option<u32>) {
    let encoded = fps
        .map(|f| {
            f.clamp(
                crate::frame_limiter::MIN_FPS_LIMIT,
                crate::frame_limiter::MAX_FPS_LIMIT,
            )
        })
        .unwrap_or(0);
    HOST_EXPORT_FPS_LIMIT.store(encoded, Ordering::Release);
}

/// Currently active `host-export` FPS ceiling (`None` when uncapped).
pub fn fps_limit() -> Option<u32> {
    let raw = HOST_EXPORT_FPS_LIMIT.load(Ordering::Acquire);
    (raw >= crate::frame_limiter::MIN_FPS_LIMIT).then_some(raw)
}

/// JSON present owns scanout; compositor commits must not setBuffer/blit the
/// same host-origin AHB (Wayland and pure X11/Xwayland alike).
pub fn skip_double_present(session_bypass: bool, is_host_origin_buffer: bool) -> bool {
    session_bypass && is_host_origin_buffer
}

pub fn socket_session_active() -> bool {
    SOCKET_SESSION.load(Ordering::SeqCst)
}

pub fn set_socket_session_active(active: bool) {
    SOCKET_SESSION.store(active, Ordering::SeqCst);
}

/// A parent frame may reveal the parent only if it was queued during the same
/// handoff. A second pool or a native-window detach invalidates in-flight posts.
#[cfg(any(target_os = "android", test))]
#[derive(Default)]
pub(crate) struct ScanoutHandoff {
    next: AtomicU64,
    retained: AtomicU64,
}

#[cfg(any(target_os = "android", test))]
impl ScanoutHandoff {
    pub(crate) fn hold(&self) -> u64 {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.retained.store(ticket, Ordering::Release);
        ticket
    }

    pub(crate) fn ticket(&self) -> u64 {
        self.retained.load(Ordering::Acquire)
    }

    pub(crate) fn guest_posted_or_detached(&self) -> u64 {
        if self.ticket() == 0 {
            return 0;
        }
        self.retained.swap(0, Ordering::AcqRel)
    }

    pub(crate) fn replace_with_parent(&self, ticket: u64) -> bool {
        ticket != 0 && self.retained
            .compare_exchange(ticket, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

#[cfg(target_os = "android")]
pub(crate) static SCANOUT_HANDOFF: ScanoutHandoff = ScanoutHandoff {
    next: AtomicU64::new(0),
    retained: AtomicU64::new(0),
};

#[cfg(any(target_os = "android", target_os = "linux"))]
pub(crate) fn retained_scanout_ticket() -> u64 {
    #[cfg(target_os = "android")]
    { SCANOUT_HANDOFF.ticket() }
    #[cfg(not(target_os = "android"))]
    { 0 }
}

#[cfg(target_os = "android")]
pub(crate) fn parent_posted(ticket: u64) {
    if ticket == 0 {
        return;
    }
    // Same lock ordering as HEXP present and pool retirement.
    let owner = POOL_OWNER.lock().unwrap_or_else(|e| e.into_inner());
    if owner.is_none() {
        crate::android::guest_ahb_scanout::release_after_parent_post(ticket);
    }
}

/// PID of the guest process currently owning the active `lunet-host-export` scanout pool,
/// if known via `SO_PEERCRED`. Used by the Wayland compositor to distinguish foreground
/// Wayland-native games (e.g. `winewayland` + Zink Kopper, whose `wl_surface.frame`
/// callbacks must never be delayed by the 100 ms occluded-background throttle) from occluded
/// background clients (e.g. Xwayland / Steam Big Picture).
pub fn active_owner_pid() -> Option<i32> {
    POOL_OWNER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .and_then(|o| o.peer_pid)
}

pub fn request_clear_sticky() {
    CLEAR_STICKY.store(true, Ordering::SeqCst);
}

/// Present path in lunet-core drains this and resets SharedNoCopy sticky.
pub fn take_clear_sticky() -> bool {
    CLEAR_STICKY.swap(false, Ordering::SeqCst)
}

pub struct HostExportListen {
    listening: bool,
    pub transfers: TransferTracker,
    #[cfg(unix)]
    shutdown: std::sync::Arc<unix::Shutdown>,
    #[cfg(unix)]
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(unix)]
    path: std::path::PathBuf,
}

impl HostExportListen {
    pub fn is_listening(&self) -> bool {
        self.listening
    }
}

impl Drop for HostExportListen {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            self.shutdown.request();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            let _ = std::fs::remove_file(&self.path);
            clear_format_hint(&self.path);
        }
        recycle_session();
    }
}

/// Bind and accept on `path` when host-export is enabled. Returns `None` when
/// `LUNET_HOST_EXPORT=0` or the bind fails (session continues on the old path).
pub fn start_if_enabled(path: &std::path::Path) -> Option<HostExportListen> {
    start_if_enabled_with_env(path, std::env::var("LUNET_HOST_EXPORT").ok().as_deref())
}

pub fn start_if_enabled_with_env(
    path: &std::path::Path,
    env: Option<&str>,
) -> Option<HostExportListen> {
    // EGL and Vulkan can read the hint before opening the socket. A process
    // killed during a previous session never ran HostExportListen::drop.
    #[cfg(any(unix, test))]
    clear_format_hint(path);
    if !host_export_enabled(env) {
        set_socket_session_active(false);
        return None;
    }
    #[cfg(unix)]
    {
        return unix::start(path);
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        // Product listen is Android/Linux only; the enablement contract is still testable.
        Some(HostExportListen { listening: false, transfers: TransferTracker::default() })
    }
}

/// Wire-level log fields for one host->guest message: the exact JSON that is sent
/// (type, buffers with plane offsets/strides, modifier, fourcc/vk format), the fd
/// count that JSON implies, and the SCM_RIGHTS fds actually attached to it.
/// The swapchain JSON carries geometry and format metadata only.
#[cfg(any(target_os = "android", test))]
fn describe_wire(json: &str, json_fd_count: usize, scm_rights_fds: usize) -> String {
    let mismatch = if json_fd_count == scm_rights_fds {
        ""
    } else {
        " FD_MISMATCH"
    };
    format!("json_fd_count={json_fd_count} scm_rights_fds={scm_rights_fds}{mismatch} json={json}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PoolOwner {
    conn_id: u64,
    peer_pid: Option<i32>,
}

impl PoolOwner {
    #[cfg(any(unix, test))]
    fn record_end(self, conn_id: u64, transfers: &TransferTracker, reason: &'static str) {
        if self.conn_id == conn_id {
            transfers.record_end(reason);
        }
    }
}

#[cfg(any(unix, test))]
fn receive_end_reason(kind: std::io::ErrorKind, partial_frame: bool) -> &'static str {
    match kind {
        std::io::ErrorKind::UnexpectedEof if partial_frame => "truncated_eof",
        std::io::ErrorKind::UnexpectedEof => "eof",
        _ => "socket_error",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(unix, test))]
enum PoolClaim {
    Claimed,
    Handover { previous_conn_id: u64 },
    Busy,
}

static POOL_OWNER: Mutex<Option<PoolOwner>> = Mutex::new(None);
#[cfg(unix)]
static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);

/// Check whether `pid` is known dead (`ESRCH`). Conservative: any other error assumes alive.
#[cfg(unix)]
fn pid_is_dead(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return false;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(all(not(unix), test))]
fn pid_is_dead(_pid: i32) -> bool {
    false
}

/// Claim ownership of the single live host-export AHB scanout pool for `conn_id`.
///
/// - Same `conn_id`: succeeds immediately.
/// - Same live `peer_pid`: performs an atomic swapchain handover (`vkCreateSwapchainKHR` with
///   `oldSwapchain != VK_NULL_HANDLE` opens a second socket before closing the old one). When the
///   old connection subsequently closes, [`release_pool_owner`] returns `false` so it never tears
///   down the new swapchain's pool or `ASurfaceControl`.
/// - Previous owner PID already dead: reclaims immediately so launcher -> game transitions do not
///   fail with `pool_busy`.
#[cfg(any(unix, test))]
fn try_claim_pool_owner_for(conn_id: u64, peer_pid: Option<i32>) -> PoolClaim {
    let mut owner = POOL_OWNER.lock().unwrap_or_else(|e| e.into_inner());
    match *owner {
        None => {
            *owner = Some(PoolOwner { conn_id, peer_pid });
            PoolClaim::Claimed
        }
        Some(current) if current.conn_id == conn_id => PoolClaim::Claimed,
        Some(current)
            if peer_pid.is_some() && current.peer_pid == peer_pid =>
        {
            *owner = Some(PoolOwner { conn_id, peer_pid });
            PoolClaim::Handover {
                previous_conn_id: current.conn_id,
            }
        }
        Some(current) if current.peer_pid.is_some_and(pid_is_dead) => {
            *owner = Some(PoolOwner { conn_id, peer_pid });
            PoolClaim::Handover {
                previous_conn_id: current.conn_id,
            }
        }
        Some(_) => PoolClaim::Busy,
    }
}

/// Release pool ownership only if `conn_id` currently owns it. Returns `true` iff `conn_id`
/// was the active pool owner and can retire that pool's buffers.
#[cfg(any(unix, test))]
fn release_pool_owner(conn_id: u64, retire: impl FnOnce()) -> bool {
    let mut owner = POOL_OWNER.lock().unwrap_or_else(|e| e.into_inner());
    if owner.is_some_and(|o| o.conn_id == conn_id) {
        retire();
        *owner = None;
        true
    } else {
        false
    }
}

/// Keep a handover from replacing the pool between checking its owner and posting a buffer.
#[cfg(any(unix, test))]
fn with_current_pool<T>(conn_id: u64, action: impl FnOnce() -> T) -> Option<T> {
    let owner = POOL_OWNER.lock().unwrap_or_else(|e| e.into_inner());
    owner.as_ref().filter(|owner| owner.conn_id == conn_id).map(|_| action())
}

fn clear_pool_owner() {
    *POOL_OWNER.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
fn recycle_connection() {
    clear_pool_owner();
    // Keep pool sticky and any already-failed session state across guest reconnects.
    set_socket_session_active(false);
    #[cfg(target_os = "android")]
    {
        crate::android::framegen::reset_session();
        crate::android::guest_ahb_scanout::retain_displayed_buffer();
        crate::android::host_ahb_pool::set_client_holds_pool(false);
    }
}

/// Retire allocations only for the current owner. The displayed buffer has its own
/// AHB reference and outlives the socket, including a close-before-create swapchain.
/// Caps-only probes (`hello -> caps -> bye`) and surface-gate refusals never claim ownership
/// and therefore never disturb a running game's `ASurfaceControl`.
#[cfg(any(unix, test))]
fn recycle_connection_if_owner(conn_id: u64) -> bool {
    release_pool_owner(conn_id, || {
        #[cfg(target_os = "android")]
        {
            crate::android::guest_ahb_scanout::retain_displayed_buffer();
            crate::android::guest_ahb_scanout::set_release_listener(None);
            crate::android::host_ahb_pool::set_client_holds_pool(false);
            crate::android::host_ahb_pool::shutdown();
        }
        set_socket_session_active(false);
    })
}

#[cfg(any(unix, test))]
fn export_log(msg: &str) {
    let line = format!("lunet-host-export: {msg}");
    eprintln!("{line}");
    #[cfg(target_os = "android")]
    crate::android::log::info(&line);
}

#[cfg(any(unix, test))]
fn clear_format_hint(socket: &std::path::Path) {
    let path = socket.with_file_name(HOST_EXPORT_FOURCCS_FILE);
    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        export_log(&format!("remove {}: {error}", path.display()));
    }
}

#[cfg(any(target_os = "android", test))]
fn publish_format_hint(socket: &std::path::Path, fourccs: &[String]) -> std::io::Result<()> {
    let path = socket.with_file_name(HOST_EXPORT_FOURCCS_FILE);
    let tmp = socket.with_file_name(format!(".{HOST_EXPORT_FOURCCS_FILE}.tmp"));
    std::fs::write(&tmp, format!("{}\n", fourccs.join("\n")))?;
    std::fs::rename(tmp, path)
}

fn recycle_session() {
    clear_pool_owner();
    set_socket_session_active(false);
    set_fps_limit(None);
    request_clear_sticky();
    #[cfg(target_os = "android")]
    {
        crate::android::guest_ahb_scanout::set_release_listener(None);
        crate::android::guest_ahb_scanout::shutdown();
        crate::android::host_ahb_pool::set_client_holds_pool(false);
        crate::android::host_ahb_pool::shutdown();
        crate::android::host_ahb_pool::clear_pool_sticky();
    }
}

#[cfg(unix)]
mod wire;

#[cfg(unix)]
mod unix {
    use super::*;
    use std::collections::VecDeque;
    use std::io::{self, ErrorKind};
    #[cfg(target_os = "android")]
    use std::os::fd::AsFd;
    use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::thread;
    use std::time::Duration;
    #[cfg(target_os = "android")]
    use std::time::Instant;

    use lunet_pc_runtime::host_export_frame::{FrameDecoder, check_fd_count};
    use lunet_pc_runtime::host_export_session::{HostAction, Incoming, SessionMachine};
    use lunet_pc_runtime::host_export_swapchain::{Caps, ErrorMsg, Message, decode_json};

    #[cfg(target_os = "android")]
    use lunet_pc_runtime::host_export_swapchain::{Bye, OfferedBuffer};

    /// Steady-state present/acquire counters; logged sparsely so logcat shows flow, not spam.
    #[cfg(target_os = "android")]
    static PRESENTS_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    #[cfg(target_os = "android")]
    static ACQUIRES_SENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[cfg(target_os = "android")]
    fn sampled_log(n: u64) -> bool {
        n <= 8 || n.is_multiple_of(240)
    }

    fn peer_of(stream: &UnixStream) -> String {
        format!("peer_fd={}", stream.as_raw_fd())
    }

    fn peer_pid_of(stream: &UnixStream) -> Option<i32> {
        #[cfg(any(target_os = "android", target_os = "linux"))]
        {
            let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            let rc = unsafe {
                libc::getsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut cred as *mut libc::ucred).cast(),
                    &mut len,
                )
            };
            if rc == 0 && cred.pid > 0 {
                return Some(cred.pid);
            }
        }
        let _ = stream;
        None
    }

    fn describe_send(msg: &Message) -> String {
        match msg {
            Message::Hello(h) => format!(
                "hello surface_kind={:?} wanted_caps={}",
                h.surface_kind,
                h.wanted_caps.len()
            ),
            Message::Caps(c) => format!(
                "caps available={} max_buffers={} usage=0x{:x} modifiers={} fourccs=[{}]",
                if c.max_buffers > 0 && !c.features.is_empty() { 1 } else { 0 },
                c.max_buffers,
                c.usage,
                c.modifiers.len(),
                c.fourccs.join(","),
            ),
            Message::Error(e) => format!(
                "error code={} message={} buffer_id={:?} pool_generation={:?}",
                e.code, e.message, e.buffer_id, e.pool_generation
            ),
            Message::Bye(b) => format!("bye reason={}", b.reason),
            Message::PoolRequest(r) => format!(
                "pool_request {}x{} count={} format={}",
                r.width, r.height, r.count, r.format
            ),
            Message::PoolOffered(o) => format!(
                "pool_offered generation={} count={}",
                o.pool_generation,
                o.buffers.len()
            ),
            other => format!("{}", other.type_name()),
        }
    }

    /// Closing one write end wakes the listener and every idle client.
    /// No waiter consumes the notification or needs a periodic timeout.
    pub(super) struct Shutdown {
        requested: AtomicBool,
        read: UnixStream,
        write: UnixStream,
    }

    impl Shutdown {
        fn new() -> io::Result<Self> {
            let (read, write) = UnixStream::pair()?;
            Ok(Self {
                requested: AtomicBool::new(false),
                read,
                write,
            })
        }

        pub(super) fn request(&self) {
            self.requested.store(true, Ordering::Release);
            let _ = self.write.shutdown(std::net::Shutdown::Write);
        }

        fn requested(&self) -> bool {
            self.requested.load(Ordering::Acquire)
        }

        fn wait(&self, socket: &impl AsRawFd, release: i32) -> io::Result<()> {
            let mut fds =
                [socket.as_raw_fd(), self.read.as_raw_fd(), release].map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
            // Interrupted waits return to the caller to recheck all queues.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            Ok(())
        }
    }

    pub(super) fn start(path: &Path) -> Option<HostExportListen> {
        let shutdown = Arc::new(
            Shutdown::new()
                .map_err(|error| {
                    export_log(&format!("create shutdown signal: {error}"));
                })
                .ok()?,
        );
        let _ = std::fs::remove_file(path);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let listener = match UnixListener::bind(path) {
            Ok(l) => l,
            Err(e) => {
                export_log(&format!(
                    "bind failed path={} errno={} error={e}",
                    path.display(),
                    e.raw_os_error().unwrap_or(0)
                ));
                return None;
            }
        };
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o770));
        }
        #[cfg(target_os = "android")]
        match unsafe { crate::android::host_ahb_pool::allocatable_caps() } {
            Ok(Caps { fourccs, .. }) if !fourccs.is_empty() => {
                match publish_format_hint(path, &fourccs) {
                    Ok(()) => export_log(&format!(
                        "published fourccs=[{}] path={}",
                        fourccs.join(","),
                        path.with_file_name(HOST_EXPORT_FOURCCS_FILE).display()
                    )),
                    Err(error) => export_log(&format!("publish fourccs: {error}")),
                }
            }
            Ok(_) => {}
            Err(e) => {
                export_log(&format!("startup fourcc probe failed error={e:?}"));
            }
        }
        let mut server = HostExportListen {
            listening: true,
            transfers: TransferTracker::default(),
            shutdown: Arc::clone(&shutdown),
            thread: None,
            path: path.to_owned(),
        };
        if let Err(error) = listener.set_nonblocking(true) {
            export_log(&format!("set nonblocking listener: {error}"));
            return None;
        }
        let log_path = server.path.clone();
        let transfers = server.transfers.clone();
        server.thread = Some(
            thread::Builder::new()
                .name("lunet-host-export".into())
                .spawn(move || accept_loop(listener, shutdown, log_path, transfers))
                .map_err(|error| export_log(&format!("start listener: {error}")))
                .ok()?,
        );
        export_log(&format!("listen path={}", path.display()));
        Some(server)
    }

    const MAX_CONCURRENT_CLIENTS: usize = 16;

    fn accept_loop(
        listener: UnixListener,
        shutdown: Arc<Shutdown>,
        path: PathBuf,
        transfers: TransferTracker,
    ) {
        #[cfg(target_os = "android")]
        unsafe {
            // Keep zero-copy Vulkan game presentation ahead of background CEF helpers (`nice -10`)
            // on MediaTek/HyperOS devices where ADPF `createHintSession` is unsupported.
            let _ = libc::setpriority(libc::PRIO_PROCESS, 0, -14);
        }
        export_log(&format!("accept_loop start path={}", path.display()));
        let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
        while !shutdown.requested() {
            workers.retain(|h| !h.is_finished());
            match listener.accept() {
                Ok((stream, _)) => {
                    if shutdown.requested() {
                        break;
                    }
                    let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
                    export_log(&format!(
                        "accept path={} conn_id={conn_id} {}",
                        path.display(),
                        peer_of(&stream)
                    ));
                    if workers.len() >= MAX_CONCURRENT_CLIENTS {
                        export_log(&format!(
                            "reject conn_id={conn_id} reason=too_many_clients limit={MAX_CONCURRENT_CLIENTS}"
                        ));
                        drop(stream);
                        continue;
                    }
                    let flag = Arc::clone(&shutdown);
                    #[cfg(target_os = "android")]
                    let release = match crate::server::CompositorWake::new() {
                        Ok(wake) => wake,
                        Err(error) => {
                            export_log(&format!(
                                "create release signal conn_id={conn_id} error={error}"
                            ));
                            continue;
                        }
                    };
                    let mut client = Client {
                        #[cfg(target_os = "android")]
                        release,
                        id: conn_id,
                        transfers: transfers.clone(),
                        json: String::new(),
                        #[cfg(target_os = "android")]
                        limiter: crate::frame_limiter::FrameLimiter::new(fps_limit()),
                    };
                    match thread::Builder::new()
                        .name(format!("lunet-hexp-{conn_id}"))
                        .spawn(move || {
                            #[cfg(target_os = "android")]
                            unsafe {
                                let _ = libc::setpriority(libc::PRIO_PROCESS, 0, -14);
                            }
                            handle_client(&mut client, stream, &flag);
                            recycle_connection_if_owner(conn_id);
                        }) {
                        Ok(handle) => workers.push(handle),
                        Err(e) => {
                            export_log(&format!(
                                "worker spawn failed conn_id={conn_id} error={e}; closing client"
                            ));
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if let Err(error) = shutdown.wait(&listener, -1) {
                        export_log(&format!("wait for connection: {error}"));
                        break;
                    }
                }
                Err(e) => {
                    if let Some(errno) = e.raw_os_error() {
                        export_log(&format!(
                            "accept error errno={errno} error={e} path={}",
                            path.display()
                        ));
                    }
                    thread::sleep(Duration::from_millis(32));
                }
            }
        }
        // Also wake active clients if the listening socket itself failed.
        shutdown.request();
        for handle in workers {
            let _ = handle.join();
        }
        export_log(&format!("accept_loop stop path={}", path.display()));
    }

    struct Client {
        #[cfg(target_os = "android")]
        release: crate::server::CompositorWake,
        id: u64,
        json: String,
        #[cfg(target_os = "android")]
        limiter: crate::frame_limiter::FrameLimiter,
        transfers: TransferTracker,
    }

    impl Client {
        fn wait(&self, stream: &UnixStream, shutdown: &Shutdown) -> io::Result<()> {
            #[cfg(target_os = "android")]
            let release = self.release.fd().as_raw_fd();
            #[cfg(not(target_os = "android"))]
            let release = -1;
            shutdown.wait(stream, release)
        }

        fn send(
            &mut self,
            stream: &UnixStream,
            msg: &Message,
            fds: &[BorrowedFd<'_>],
        ) -> io::Result<()> {
            msg.encode_json_into(&mut self.json);
            let result = check_fd_count(msg, fds.len())
                .map_err(io::Error::other)
                .and_then(|()| wire::send(stream, &self.json, fds));
            if let Err(error) = &result {
                self.note_end("send_error");
                export_log(&format!(
                    "send {} failed {} error={error} {}",
                    msg.type_name(),
                    peer_of(stream),
                    describe_send(msg)
                ));
            } else if matches!(msg, Message::Caps(_) | Message::Error(_) | Message::Bye(_)) {
                export_log(&format!(
                    "send {} {} {}",
                    msg.type_name(),
                    peer_of(stream),
                    describe_send(msg)
                ));
            }
            result
        }

        fn note_end(&self, reason: &'static str) {
            // A caps-only probe or an older socket closing after handover cannot end the live path.
            let owner = POOL_OWNER.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(owner) = *owner {
                owner.record_end(self.id, &self.transfers, reason);
            }
        }
    }

    #[cfg(target_os = "android")]
    fn notify_retired(client: &mut Client, stream: &UnixStream) {
        let msg = Message::Bye(Bye { reason: "swapchain_retired".into() });
        let _ = client.send(stream, &msg, &[]);
    }

    fn handle_client(client: &mut Client, stream: UnixStream, shutdown: &Shutdown) {
        let conn_id = client.id;
        // Reads use MSG_DONTWAIT. Bound writes so a peer that stops receiving
        // cannot keep the scanout pool or the shutdown join alive indefinitely.
        if let Err(error) = stream.set_write_timeout(Some(Duration::from_secs(1))) {
            export_log(&format!(
                "set write timeout conn_id={conn_id} error={error}"
            ));
            return;
        }
        // An idle peer has not asked for capabilities. Do not start a Gralloc
        // probe, allocate a scanout buffer or hold up shutdown on its behalf.
        if let Err(error) = client.wait(&stream, shutdown) {
            export_log(&format!("wait conn_id={conn_id} error={error}"));
            return;
        }
        if shutdown.requested() {
            return;
        }
        let blocked = {
            #[cfg(target_os = "android")]
            {
                !crate::android::host_ahb_pool::host_export_pool_should_try()
            }
            #[cfg(not(target_os = "android"))]
            {
                false
            }
        };
        #[cfg(target_os = "android")]
        let caps = if blocked {
            Caps::unavailable()
        } else {
            match unsafe { crate::android::host_ahb_pool::allocatable_caps() } {
                Ok(caps) => caps,
                Err(e) => {
                    export_log(&format!("caps probe failed error={e:?}"));
                    Caps::unavailable()
                }
            }
        };
        #[cfg(not(target_os = "android"))]
        let caps = Caps::unavailable();
        let mut machine = SessionMachine::new(true, caps);
        let peer = peer_of(&stream);
        export_log(&format!(
            "client start conn_id={conn_id} {peer} session_pool_blocked={blocked}"
        ));
        let mut decoder = FrameDecoder::new();
        let mut pending_fds = VecDeque::with_capacity(8);
        let mut recv_buf = vec![0u8; 65536];
        loop {
            if shutdown.requested() {
                client.note_end("shutdown");
                finish(client, &stream, &mut machine, Incoming::Disconnect);
                return;
            }
            if drain_sf_acquires(client, &stream, &machine).is_err() {
                return;
            }
            match wire::receive(&stream, &mut recv_buf, &mut pending_fds) {
                Ok(None) => {
                    if let Err(error) = client.wait(&stream, shutdown) {
                        export_log(&format!("wait conn_id={conn_id} error={error}"));
                        return;
                    }
                    continue;
                }
                Ok(Some(n)) => {
                    let frames = match decoder.push(&recv_buf[..n]) {
                        Ok(f) => f,
                        Err(e) => {
                            protocol_fail(client, &stream, &mut machine, e.to_string());
                            return;
                        }
                    };
                    for json in frames {
                        let msg = match decode_json(&json) {
                            Ok(m) => m,
                            Err(e) => {
                                protocol_fail(client, &stream, &mut machine, e);
                                return;
                            }
                        };
                        // A stream read may include rights for the next frame.
                        // Only Present can carry a descriptor from the guest.
                        let count = msg.fd_count().min(pending_fds.len());
                        if let Err(e) = check_fd_count(&msg, count) {
                            protocol_fail(client, &stream, &mut machine, e.to_string());
                            return;
                        }
                        let present_fd = pending_fds.drain(..count).next();
                        let ev = match Incoming::from_message(msg) {
                            Ok(ev) => ev,
                            Err(e) => {
                                protocol_fail(client, &stream, &mut machine, e);
                                return;
                            }
                        };
                        match &ev {
                            Incoming::Hello(h) => export_log(&format!(
                                "recv hello conn_id={conn_id} {peer} surface_kind={:?} wanted_caps={}",
                                h.surface_kind,
                                h.wanted_caps.len()
                            )),
                            Incoming::Error(e) => {
                                client.note_end("peer_error");
                                export_log(&format!("recv error conn_id={conn_id} {peer} code={} message={}", e.code, e.message))
                            }
                            Incoming::Bye(b) => {
                                client.note_end("bye");
                                export_log(&format!("recv bye conn_id={conn_id} {peer} reason={}", b.reason))
                            }
                            Incoming::Disconnect => {
                                export_log(&format!("recv disconnect conn_id={conn_id} {peer}"))
                            }
                            Incoming::PoolRequest(r) => export_log(&format!(
                                "recv pool_request conn_id={conn_id} {peer} {}x{} count={} format={}",
                                r.width, r.height, r.count, r.format
                            )),
                            _ => {}
                        }
                        // Surface gate: X11 windows are compared against the guest output.
                        if matches!(ev, Incoming::PoolRequest(_)) {
                            machine.set_guest_output(
                                lunet_pc_runtime::host_export_session::published_guest_output(),
                            );
                        }
                        let actions = machine.handle(ev);
                        if let Some(reject) = machine.take_surface_gate_rejection() {
                            static SURFACE_GATE_REJECTS: std::sync::atomic::AtomicU64 =
                                std::sync::atomic::AtomicU64::new(0);
                            let n = SURFACE_GATE_REJECTS.fetch_add(1, Ordering::Relaxed) + 1;
                            #[cfg(target_os = "android")]
                            let log_it = sampled_log(n);
                            // sampled_log is Android-only; host (wire-test) builds use the same throttle inline.
                            #[cfg(not(target_os = "android"))]
                            let log_it = n <= 8 || n.is_multiple_of(240);
                            if log_it {
                                export_log(&format!(
                                    "pool_request refused conn_id={conn_id} {peer} n={n} {} -> guest uses existing WSI",
                                    reject.describe()
                                ));
                            }
                        }
                        let closed =
                            apply_actions(client, &stream, &mut machine, actions, present_fd);
                        if closed {
                            return;
                        }
                    }
                    if decoder.is_empty() && !pending_fds.is_empty() {
                        protocol_fail(
                            client,
                            &stream,
                            &mut machine,
                            "fd_count mismatch: leftover fds without a frame".into(),
                        );
                        return;
                    }
                }
                Err(e) => {
                    let reason = receive_end_reason(e.kind(), !decoder.is_empty() || !pending_fds.is_empty());
                    client.note_end(reason);
                    export_log(&format!("recv end conn_id={conn_id} {peer} reason={reason} phase={:?}", machine.phase()));
                    finish(client, &stream, &mut machine, Incoming::Disconnect);
                    return;
                }
            }
        }
    }

    fn protocol_fail(
        client: &mut Client,
        stream: &UnixStream,
        machine: &mut SessionMachine,
        message: String,
    ) {
        let conn_id = client.id;
        client.note_end("protocol");
        export_log(&format!(
            "protocol_fail conn_id={conn_id} {} reason=protocol message={message} phase={:?}",
            peer_of(stream),
            machine.phase()
        ));
        finish(
            client,
            stream,
            machine,
            Incoming::Error(ErrorMsg {
                code: "protocol".into(),
                message,
                buffer_id: None,
                pool_generation: None,
            }),
        );
    }

    fn finish(
        client: &mut Client,
        stream: &UnixStream,
        machine: &mut SessionMachine,
        event: Incoming,
    ) {
        let actions = machine.handle(event);
        apply_actions(client, stream, machine, actions, None);
    }

    fn apply_actions(
        client: &mut Client,
        stream: &UnixStream,
        machine: &mut SessionMachine,
        actions: Vec<HostAction>,
        mut present_fd: Option<OwnedFd>,
    ) -> bool {
        let conn_id = client.id;
        let mut closed = false;
        for action in actions {
            match action {
                HostAction::Send(msg) => {
                    // A peer can disappear before its error reply. Still run
                    // the remaining pool and session cleanup actions.
                    closed |= client.send(stream, &msg, &[]).is_err();
                }
                HostAction::AllocPool {
                    width,
                    height,
                    count,
                    generation: _,
                } => {
                    let pid = peer_pid_of(stream);
                    let mut claim = try_claim_pool_owner_for(conn_id, pid);
                    // Wait briefly for a departing process/swapchain socket to finish closing
                    // (e.g. launcher -> game handoff) before refusing with `pool_busy`.
                    if claim == PoolClaim::Busy {
                        for _ in 0..15 {
                            thread::sleep(Duration::from_millis(10));
                            claim = try_claim_pool_owner_for(conn_id, pid);
                            if claim != PoolClaim::Busy {
                                break;
                            }
                        }
                    }
                    match claim {
                        PoolClaim::Busy => {
                            export_log(&format!(
                                "pool_request refused conn_id={conn_id} {} pid={pid:?} reason=pool_busy {width}x{height} -> guest uses existing WSI",
                                peer_of(stream)
                            ));
                            let busy = Message::Error(ErrorMsg {
                                code: lunet_pc_runtime::host_export_session::SURFACE_GATE_ERROR_CODE
                                    .into(),
                                message: "another swapchain already owns host-export pool".into(),
                                buffer_id: None,
                                pool_generation: None,
                            });
                            let _ = client.send(stream, &busy, &[]);
                            closed = true;
                            continue;
                        }
                        PoolClaim::Handover { previous_conn_id } => {
                            export_log(&format!(
                                "pool_request handover conn_id={conn_id} from_conn_id={previous_conn_id} {} pid={pid:?} {width}x{height}",
                                peer_of(stream)
                            ));
                        }
                        PoolClaim::Claimed => {}
                    }
                    #[cfg(target_os = "android")]
                    {
                        export_log(&format!(
                            "alloc_pool conn_id={conn_id} {} {width}x{height} count={count}",
                            peer_of(stream)
                        ));
                        let Some(result) = with_current_pool(conn_id, || {
                            crate::android::guest_ahb_scanout::set_release_listener(Some(
                                client.release.clone(),
                            ));
                            crate::android::host_ahb_pool::set_client_holds_pool(true);
                            if matches!(claim, PoolClaim::Handover { .. }) {
                                // The previous offer may still be rendering or scanned out. Its
                                // Vulkan images, SF transaction and completion callbacks retain
                                // their AHB references. A fresh ring has disjoint buffer IDs.
                                crate::android::host_ahb_pool::shutdown();
                            }
                            unsafe { crate::android::host_ahb_pool::ensure_window_pool_with_count(
                                width, height, count,
                            ) }
                        }) else {
                            notify_retired(client, stream);
                            closed = true;
                            continue;
                        };
                        match result {
                            Ok(ids) => {
                                let mut buffers = Vec::with_capacity(ids.len());
                                let mut fds = Vec::with_capacity(ids.len());
                                for id in ids {
                                    if let Some((image, fd)) =
                                        crate::android::host_ahb_pool::export_buffer(id)
                                    {
                                        buffers.push(OfferedBuffer::from_image(id, &image));
                                        fds.push(fd);
                                    } else {
                                        export_log(&format!(
                                            "pool_offered skip buffer_id={id} reason=export"
                                        ));
                                    }
                                }
                                let follow = machine.complete_offer(buffers);
                                if !machine.bypass_active() {
                                    return apply_actions(client, stream, machine, follow, None);
                                }
                                // The offer owns the plane descriptors. Initial acquires
                                // describe writable slots and never carry a fence.
                                let rights: Vec<_> = fds.iter().map(AsFd::as_fd).collect();
                                for action in follow {
                                    let HostAction::Send(msg) = action else {
                                        continue;
                                    };
                                    let offer = matches!(msg, Message::PoolOffered(_));
                                    let attached = if offer { &rights[..] } else { &[] };
                                    if client.send(stream, &msg, attached).is_err() {
                                        return true;
                                    }
                                    if offer {
                                        export_log(&format!(
                                            "send pool_offered {} {} {}",
                                            peer_of(stream),
                                            describe_send(&msg),
                                            describe_wire(
                                                &client.json,
                                                msg.fd_count(),
                                                attached.len()
                                            )
                                        ));
                                    }
                                }
                                let _ = with_current_pool(conn_id, || {
                                    set_socket_session_active(machine.bypass_active())
                                });
                            }
                            Err(e) => {
                                export_log(&format!(
                                    "pool_request rejected {} reason=allocate {width}x{height} count={count} error={e:?}",
                                    peer_of(stream)
                                ));
                                // Do not go through Incoming::Error / fail(), which ClearSticky
                                // and would let the present thread keep reallocating.
                                let follow = machine.abandon_pool(&format!("allocate pool: {e:?}"));
                                if apply_actions(client, stream, machine, follow, None) {
                                    closed = true;
                                }
                            }
                        }
                    }
                    #[cfg(not(target_os = "android"))]
                    {
                        let _ = (width, height, count, &*machine);
                    }
                }
                HostAction::Present {
                    buffer_id,
                    generation: _,
                    producer_copy,
                } => {
                    #[cfg(target_os = "android")]
                    {
                        // Give a replacement Surface one pacing interval. Holding each slot
                        // for a second here can exhaust the guest swapchain during a resize.
                        crate::android::host_ahb_pool::wait_for_window(MAX_PACE_WAIT);
                        if pace_wait_draining_acquires(client, stream, machine).is_err() {
                            return true;
                        }
                        let present_started = Instant::now();
                        let Some(submission) = with_current_pool(conn_id, || {
                            crate::android::host_ahb_pool::stash_guest_release(
                                buffer_id,
                                present_fd.take(),
                            )
                            .map_err(|e| format!("stash release: {e:?}"))?;
                            unsafe {
                                crate::android::host_ahb_pool::present_by_buffer_id(
                                    buffer_id,
                                    producer_copy,
                                    &client.transfers,
                                )
                            }
                        }) else {
                            notify_retired(client, stream);
                            closed = true;
                            continue;
                        };
                        match submission {
                            Ok(crate::android::host_ahb_pool::HostExportSubmission::Detached) => {}
                            Ok(submission) => {
                                let present_us = u64::try_from(present_started.elapsed().as_micros())
                                    .unwrap_or(u64::MAX);
                                let now = crate::server::monotonic_now();
                                client.limiter.note_submitted(now);
                                if let crate::android::host_ahb_pool::HostExportSubmission::Posted(
                                    width,
                                    height,
                                    generation,
                                ) = submission
                                {
                                    client.transfers.record_host_post(
                                        Some(producer_copy),
                                        generation,
                                        (width, height),
                                        present_us,
                                        now,
                                    );
                                }
                                let n = PRESENTS_SEEN.fetch_add(1, Ordering::Relaxed) + 1;
                                if sampled_log(n) {
                                    export_log(&format!(
                                        "present {} {} buffer_id={buffer_id} n={n} present_us={present_us} producer_copy={} producer_copy_reason={}",
                                        submission.log_label(), peer_of(stream), producer_copy.as_str(), producer_copy.reason().unwrap_or("none")
                                    ));
                                }
                            }
                            Err(e) => export_log(&format!(
                                "setBuffer failed {} buffer_id={buffer_id} error={e}",
                                peer_of(stream)
                            )),
                        }
                        if drain_sf_acquires(client, stream, machine).is_err() {
                            return true;
                        }
                    }
                    #[cfg(not(target_os = "android"))]
                    {
                        let _ = (buffer_id, producer_copy);
                        drop(present_fd.take());
                    }
                }
                HostAction::DropPool => {
                    recycle_connection_if_owner(conn_id);
                }
                HostAction::ClearSticky => {
                    request_clear_sticky();
                    #[cfg(target_os = "android")]
                    {
                        crate::android::host_ahb_pool::clear_pool_sticky();
                    }
                }
                HostAction::Close => {
                    closed = true;
                }
            }
        }
        closed
    }

    fn drain_sf_acquires(
        client: &mut Client,
        stream: &UnixStream,
        machine: &SessionMachine,
    ) -> io::Result<()> {
        #[cfg(target_os = "android")]
        {
            if !machine.bypass_active() {
                return Ok(());
            }
            // A probing connection must not acknowledge the active swapchain's
            // release. Handover replaces the listener under this same owner lock.
            let Some(releases) = with_current_pool(client.id, || {
                client.release.acknowledge();
                crate::android::host_ahb_pool::take_guest_releases(machine.buffer_ids())
            }) else {
                notify_retired(client, stream);
                return Err(ErrorKind::NotConnected.into());
            };
            for release in releases {
                let Some(HostAction::Send(Message::Acquire(mut acquire))) =
                    machine.complete_sf_release(release.id)
                else {
                    continue;
                };
                let fence = release.fence.as_ref().map(AsFd::as_fd);
                acquire.has_acquire = fence.is_some();
                client.send(stream, &Message::Acquire(acquire), fence.as_slice())?;
                let n = ACQUIRES_SENT.fetch_add(1, Ordering::Relaxed) + 1;
                if sampled_log(n) {
                    export_log(&format!(
                        "send acquire {} buffer_id={} has_acquire={} n={n}",
                        peer_of(stream),
                        release.id,
                        fence.is_some()
                    ));
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = (client, stream, machine);
        Ok(())
    }

    #[cfg(target_os = "android")]
    fn wait_composer_release(client: &Client, timeout: Duration) {
        if timeout.is_zero() {
            return;
        }
        let mut pfd = libc::pollfd {
            fd: client.release.fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ts = libc::timespec {
            tv_sec: timeout.as_secs() as libc::time_t,
            tv_nsec: timeout.subsec_nanos() as libc::c_long,
        };
        unsafe {
            let _ = libc::ppoll(&mut pfd, 1, &ts, std::ptr::null());
        }
    }

    #[cfg(target_os = "android")]
    fn pace_wait_draining_acquires(
        client: &mut Client,
        stream: &UnixStream,
        machine: &SessionMachine,
    ) -> io::Result<()> {
        client.limiter.set_fps(fps_limit());
        let start = crate::server::monotonic_now();
        let initial_wait = bounded_pace_wait(client.limiter.wait_duration(start), MAX_PACE_WAIT);
        if initial_wait.is_zero() {
            return Ok(());
        }
        let max_deadline = start + initial_wait;
        loop {
            drain_sf_acquires(client, stream, machine)?;
            let now = crate::server::monotonic_now();
            client.limiter.set_fps(fps_limit());
            let remain = bounded_pace_wait(
                client.limiter.wait_duration(now),
                max_deadline.saturating_sub(now),
            );
            if remain.is_zero() {
                break;
            }
            wait_composer_release(client, remain);
        }
        drain_sf_acquires(client, stream, machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_pc_runtime::host_export_session::{Incoming, SessionMachine};
    use lunet_pc_runtime::host_export_swapchain::{Hello, SurfaceKind};

    #[test]
    fn close_before_create_holds_until_a_new_buffer_posts() {
        let handoff = ScanoutHandoff::default();
        clear_pool_owner();
        assert_eq!(try_claim_pool_owner_for(41, None), PoolClaim::Claimed);
        let pending_before_close = handoff.ticket();
        assert!(release_pool_owner(41, || { handoff.hold(); }));
        let retained = handoff.ticket();
        assert_ne!(retained, 0);
        assert!(!handoff.replace_with_parent(pending_before_close));

        assert_eq!(try_claim_pool_owner_for(42, None), PoolClaim::Claimed);
        assert_eq!(handoff.ticket(), retained, "allocating the next ring cannot uncover the parent");
        assert!(with_current_pool(41, || handoff.guest_posted_or_detached()).is_none());
        assert_eq!(with_current_pool(42, || handoff.guest_posted_or_detached()), Some(retained));
        assert!(!handoff.replace_with_parent(retained), "late parent post cannot hide the new guest");
        clear_pool_owner();
    }

    #[test]
    fn fallback_posts_and_window_teardown_invalidate_stale_handoffs() {
        let handoff = ScanoutHandoff::default();
        let first = handoff.hold();
        let second = handoff.hold();
        assert!(!handoff.replace_with_parent(first), "a second empty ring supersedes pending posts");
        assert!(handoff.replace_with_parent(second));
        assert!(!handoff.replace_with_parent(second));
        let before_detach = handoff.hold();
        assert_eq!(handoff.guest_posted_or_detached(), before_detach);
        let after_reattach = handoff.hold();
        assert!(!handoff.replace_with_parent(before_detach), "previous session must not clear the new layer");
        assert_eq!(handoff.ticket(), after_reattach);
    }

    #[test]
    fn only_owner_eof_updates_diagnostics_and_never_counts_a_source_frame() {
        use std::io::ErrorKind::{ConnectionReset, UnexpectedEof};
        let owner = PoolOwner { conn_id: 2, peer_pid: Some(17) };
        let tracker = TransferTracker::default();
        owner.record_end(1, &tracker, receive_end_reason(UnexpectedEof, false));
        assert_eq!(tracker.snapshot().host_export_end, None);
        owner.record_end(2, &tracker, receive_end_reason(UnexpectedEof, true));
        assert_eq!(tracker.snapshot().host_export_end, Some("truncated_eof"));
        assert_eq!(receive_end_reason(UnexpectedEof, false), "eof");
        assert_eq!(receive_end_reason(ConnectionReset, false), "socket_error");
        assert_eq!(tracker.snapshot().total(), 0);
    }

    #[test]
    fn disabled_session_discards_the_previous_format_hint_without_listening() {
        let dir = std::env::temp_dir().join(format!("lunet-disabled-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let socket = dir.join("host-export.sock");
        let hint = dir.join(HOST_EXPORT_FOURCCS_FILE);
        publish_format_hint(&socket, &["AR24".into(), "AB24".into()]).unwrap();
        assert_eq!(std::fs::read_to_string(&hint).unwrap(), "AR24\nAB24\n");

        assert!(start_if_enabled_with_env(&socket, Some("0")).is_none());
        assert!(!socket_session_active());
        assert!(!socket.exists());
        assert!(!hint.exists());
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn double_present_mutex_for_wayland_and_x11() {
        assert!(skip_double_present(true, true));
        assert!(!skip_double_present(true, false));
        assert!(!skip_double_present(false, true));
        let hello = Incoming::Hello(Hello {
            client: "test".into(),
            surface_kind: SurfaceKind::X11,
            wanted_caps: vec!["header_align_explicit".into(), "body_offset_explicit".into()],
        });
        let caps = lunet_pc_runtime::host_export_swapchain::Caps::for_layout(
            &[lunet_pc_runtime::host_export_image::FOURCC_AB24],
            0,
            0,
        );
        let mut m = SessionMachine::new(true, caps);
        m.handle(hello);
        // Not live yet: no bypass, compositor scanout still allowed.
        assert!(!skip_double_present(m.bypass_active(), true));
    }

    #[test]
    fn recycle_connection_keeps_session_sticky_flag() {
        let _ = take_clear_sticky();
        set_socket_session_active(true);
        recycle_connection();
        assert!(!socket_session_active());
        assert!(!take_clear_sticky());
    }

    #[test]
    fn describe_wire_logs_exact_json_and_fd_counts() {
        use lunet_pc_runtime::host_export_swapchain::{
            Message, OfferedBuffer, PoolOffered, encode_json,
        };
        let buffer = OfferedBuffer {
            buffer_id: 1,
            width: 1280,
            height: 800,
            layers: 1,
            drm_fourcc: "AB24".into(),
            modifier: "0x0800000000000072".into(),
            alloc_size: 4_198_400,
            num_planes: 1,
            offsets: vec![0],
            strides: vec![5120],
            sizes: vec![4_198_400],
            vk_format: "VK_FORMAT_R8G8B8A8_UNORM".into(),
            ahb_format: 1,
            usage: 0xb00,
            header_align: 1024,
            body_offset: 65536,
        };
        let msg = Message::PoolOffered(PoolOffered {
            pool_generation: 3,
            buffers: vec![buffer.clone(), OfferedBuffer { buffer_id: 2, ..buffer }],
        });
        let body = encode_json(&msg).unwrap();
        let line = describe_wire(&body, msg.fd_count(), 2);
        assert!(line.starts_with("json_fd_count=2 scm_rights_fds=2 json={"), "{line}");
        assert!(line.ends_with(&body), "full JSON must be logged verbatim: {line}");
        assert!(line.contains("\"type\":\"pool_offered\""), "{line}");
        assert!(!line.contains("FD_MISMATCH"));
        let short = describe_wire(&body, msg.fd_count(), 1);
        assert!(short.starts_with("json_fd_count=2 scm_rights_fds=1 FD_MISMATCH json="), "{short}");
    }

    #[test]
    fn recycle_session_clears_sticky_flag() {
        set_socket_session_active(true);
        recycle_connection();
        assert!(!take_clear_sticky());
        recycle_session();
        assert!(take_clear_sticky());
        assert!(!socket_session_active());
    }

    #[test]
    fn host_export_fps_limit_clamps_and_clears() {
        set_fps_limit(None);
        assert_eq!(fps_limit(), None);
        set_fps_limit(Some(40));
        assert_eq!(fps_limit(), Some(40));
        set_fps_limit(Some(5));
        assert_eq!(fps_limit(), Some(crate::frame_limiter::MIN_FPS_LIMIT));
        set_fps_limit(Some(500));
        assert_eq!(fps_limit(), Some(crate::frame_limiter::MAX_FPS_LIMIT));
        set_fps_limit(None);
        assert_eq!(fps_limit(), None);
    }

    #[test]
    fn pool_owner_arbiter_isolates_caps_probes_from_live_owner() {
        clear_pool_owner();
        set_socket_session_active(false);

        // Connection 1 claims the live AHB pool.
        assert_eq!(try_claim_pool_owner_for(1, None), PoolClaim::Claimed);
        assert_eq!(try_claim_pool_owner_for(1, None), PoolClaim::Claimed, "re-claiming by same owner succeeds");
        set_socket_session_active(true);

        // Connection 2 (caps-only probe or second swapchain) cannot steal ownership, and its
        // disconnect must NOT tear down connection 1's active scanout session.
        assert_eq!(try_claim_pool_owner_for(2, None), PoolClaim::Busy);
        assert!(!recycle_connection_if_owner(2));
        assert!(socket_session_active(), "live owner bypass must survive probe disconnect");

        // When connection 1 itself disconnects, ownership releases and scanout recycles cleanly.
        assert!(recycle_connection_if_owner(1));
        assert!(!socket_session_active());
        assert_eq!(try_claim_pool_owner_for(3, None), PoolClaim::Claimed, "next game can claim pool after owner exits");
        clear_pool_owner();
    }

    #[test]
    fn same_pid_swapchain_recreation_hands_over_pool_without_teardown() {
        clear_pool_owner();
        set_socket_session_active(false);

        assert_eq!(try_claim_pool_owner_for(10, Some(4242)), PoolClaim::Claimed);
        set_socket_session_active(true);

        // Vulkan vkCreateSwapchainKHR(oldSwapchain) from the same PID opens conn 11 before
        // closing conn 10: handover succeeds and conn 10's later disconnect must NOT tear down
        // conn 11's active bypass/scanout.
        assert_eq!(
            try_claim_pool_owner_for(11, Some(4242)),
            PoolClaim::Handover { previous_conn_id: 10 }
        );
        assert!(with_current_pool(10, || panic!("retired connection posted a frame")).is_none());
        assert_eq!(with_current_pool(11, || 11), Some(11));
        assert!(!recycle_connection_if_owner(10));
        assert!(socket_session_active(), "new swapchain bypass must survive old swapchain close");

        // A different live PID (self) is still rejected while conn 11 owns the pool.
        let other_pid = std::process::id() as i32;
        assert_ne!(other_pid, 4242);
        // Only assert Busy when 4242 is not detected dead; use self PID as owner to guarantee live.
        clear_pool_owner();
        assert_eq!(try_claim_pool_owner_for(20, Some(other_pid)), PoolClaim::Claimed);
        assert_eq!(active_owner_pid(), Some(other_pid));
        assert_eq!(try_claim_pool_owner_for(21, Some(other_pid + 100_000)), PoolClaim::Busy);
        assert_eq!(active_owner_pid(), Some(other_pid));
        assert!(recycle_connection_if_owner(20));
        assert_eq!(active_owner_pid(), None);
        clear_pool_owner();
    }

    #[test]
    fn bounded_pace_wait_clamps_to_budget_and_max() {
        assert_eq!(
            bounded_pace_wait(Duration::ZERO, Duration::from_millis(50)),
            Duration::ZERO
        );
        assert_eq!(
            bounded_pace_wait(Duration::from_millis(16), Duration::ZERO),
            Duration::ZERO
        );
        assert_eq!(
            bounded_pace_wait(Duration::from_millis(12), Duration::from_millis(20)),
            Duration::from_millis(12)
        );
        assert_eq!(
            bounded_pace_wait(Duration::from_millis(25), Duration::from_millis(8)),
            Duration::from_millis(8)
        );
        assert_eq!(
            bounded_pace_wait(Duration::from_millis(250), Duration::from_millis(250)),
            MAX_PACE_WAIT
        );
    }
}
