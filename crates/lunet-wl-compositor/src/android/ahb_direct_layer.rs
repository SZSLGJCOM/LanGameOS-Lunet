//! Show host-rendered test patterns through SurfaceControl. Guest scanout
//! is handled separately by the Host Export pool and guest_ahb_scanout.

use super::surface_control::{self, ARect, SurfaceControl, load_sym};
use crate::ahb_direct_contract::{
    usage_host_direct_cpu_write, usage_host_direct_gpu_write, DirectSlot, PickError, PresentTotals,
    SLOT_BOUND, pick_reusable, note_presented, note_release, invalidate_on_resize,
    is_dedicated_host_test_kind, is_gpu_host_test_kind, callback_is_current,
};
use crate::android::log;
use std::cell::Cell;
use std::ffi::{c_int, c_void, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const FORMAT_RGBA8888: u32 = 1;
const VISIBILITY_SHOW: i8 = 1;
const VISIBILITY_HIDE: i8 = 0;
/// Child SC z relative to the SurfaceView parent tree. 2 was not enough to
/// outrank the SurfaceView/BLAST buffer (ximecho near-white + apply_ok).
const CHILD_SC_Z: i32 = 1_000_000;
const ENV_NAME: &str = "LUNET_AHB_DIRECT_PRESENT";

#[repr(C)]
#[derive(Clone, Copy)]
struct AhbDesc {
    width: u32,
    height: u32,
    layers: u32,
    format: u32,
    usage: u64,
    stride: u32,
    rfu0: u32,
    rfu1: u64,
}

type AllocFn = unsafe extern "C" fn(*const AhbDesc, *mut *mut c_void) -> i32;
type DescribeFn = unsafe extern "C" fn(*const c_void, *mut AhbDesc);
type ReleaseAhbFn = unsafe extern "C" fn(*mut c_void);
type LockFn = unsafe extern "C" fn(*mut c_void, u64, i32, *const ARect, *mut *mut c_void) -> i32;
type UnlockFn = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
type SendHandleFn = unsafe extern "C" fn(*const c_void, c_int) -> i32;
type RecvHandleFn = unsafe extern "C" fn(c_int, *mut *mut c_void) -> i32;
#[derive(Clone, Copy)]
struct Api {
    alloc: AllocFn,
    describe: DescribeFn,
    release_ahb: ReleaseAhbFn,
    lock: LockFn,
    unlock: UnlockFn,
    send_handle: Option<SendHandleFn>,
    recv_handle: Option<RecvHandleFn>,
    surface: &'static SurfaceControl,
}

struct Slot {
    meta: DirectSlot,
    ahb: *mut c_void,
    release_fd: i32,
}

impl std::borrow::Borrow<DirectSlot> for Slot {
    fn borrow(&self) -> &DirectSlot {
        &self.meta
    }
}

impl std::borrow::BorrowMut<DirectSlot> for Slot {
    fn borrow_mut(&mut self) -> &mut DirectSlot {
        &mut self.meta
    }
}

struct Layer {
    sc: *mut c_void,
    win: *mut c_void,
    slots: Vec<Slot>,
    current_id: Option<u32>,
    next_id: u32,
    generation: u64,
    totals: PresentTotals,
    latch_of_unique: u64,
    present_signal_of_unique: u64,
    last_latch_ns: i64,
    last_present_signal_ns: i64,
    pending_present: Vec<OwnedFd>,
    handle_ipc: Option<&'static str>,
    last_stat_queued: u64,
}

unsafe impl Send for Layer {}

struct World {
    api: Option<Api>,
    api_err: Option<String>,
    layer: Layer,
}

static WORLD: OnceLock<Mutex<World>> = OnceLock::new();

fn world() -> &'static Mutex<World> {
    WORLD.get_or_init(|| {
        Mutex::new(World {
            api: None,
            api_err: None,
            layer: Layer {
                sc: std::ptr::null_mut(),
                win: std::ptr::null_mut(),
                slots: Vec::new(),
                current_id: None,
                next_id: 1,
                generation: 1,
                totals: PresentTotals::default(),
                latch_of_unique: 0,
                present_signal_of_unique: 0,
                last_latch_ns: 0,
                last_present_signal_ns: 0,
                pending_present: Vec::new(),
                handle_ipc: None,
                last_stat_queued: 0,
            },
        })
    })
}

fn env_flag_on(name: &str) -> bool {
    matches!(
        std::env::var(name).ok().as_deref().map(str::trim),
        Some("1") | Some("true") | Some("TRUE") | Some("yes")
    )
}

/// Color-bar or GPU-clear SurfaceControl fixture. Requires both the engineering
/// extra and a dedicated session kind (`ximecho`, `ahb-direct-test`, o
/// `ahb-gpu-host-test`). Steam/vkcube stay on the real guest presenter even if
/// the extra is present.
pub fn enabled() -> bool {
    env_flag_on(ENV_NAME)
        && is_dedicated_host_test_kind(std::env::var("LUNET_SESSION_KIND").ok().as_deref())
}

fn session_kind() -> Option<String> {
    std::env::var("LUNET_SESSION_KIND").ok()
}

fn gpu_host_requested() -> bool {
    is_gpu_host_test_kind(session_kind().as_deref())
}

/// Keep presenting after ximecho stops committing so the child SC is not
/// replaced by the white SurfaceView/BLAST parent (shot2 near-white after
/// seven guest-driven GPU clears). Engineering `ahb-gpu-host-test` only.
const GPU_HOST_KEEPALIVE_MS: u64 = 400;
static GPU_HOST_KEEPALIVE_DISARMED: AtomicBool = AtomicBool::new(true);
static GPU_HOST_KEEPALIVE_STARTED: AtomicBool = AtomicBool::new(false);
static GPU_HOST_KEEPALIVE_WIN: AtomicUsize = AtomicUsize::new(0);
static GPU_HOST_KEEPALIVE_W: AtomicU32 = AtomicU32::new(0);
static GPU_HOST_KEEPALIVE_H: AtomicU32 = AtomicU32::new(0);
/// Bumped at the start of shutdown so an in-flight present cannot re-arm keepalive.
static GPU_HOST_PRESENT_GEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static FROM_GPU_HOST_KEEPALIVE: Cell<bool> = const { Cell::new(false) };
}

fn disarm_gpu_host_keepalive() {
    GPU_HOST_KEEPALIVE_DISARMED.store(true, Ordering::Release);
    GPU_HOST_KEEPALIVE_WIN.store(0, Ordering::Release);
}

fn arm_gpu_host_keepalive(window: *mut c_void, win_w: u32, win_h: u32) {
    if !gpu_host_requested() || window.is_null() || win_w == 0 || win_h == 0 {
        return;
    }
    GPU_HOST_KEEPALIVE_WIN.store(window as usize, Ordering::Release);
    GPU_HOST_KEEPALIVE_W.store(win_w, Ordering::Release);
    GPU_HOST_KEEPALIVE_H.store(win_h, Ordering::Release);
    GPU_HOST_KEEPALIVE_DISARMED.store(false, Ordering::Release);
    if GPU_HOST_KEEPALIVE_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("ahb-gpu-host-ka".into())
        .spawn(gpu_host_keepalive_loop);
}

fn gpu_host_keepalive_loop() {
    loop {
        std::thread::sleep(Duration::from_millis(GPU_HOST_KEEPALIVE_MS));
        if GPU_HOST_KEEPALIVE_DISARMED.load(Ordering::Acquire) {
            continue;
        }
        if !enabled() || !gpu_host_requested() {
            disarm_gpu_host_keepalive();
            continue;
        }
        let window = GPU_HOST_KEEPALIVE_WIN.load(Ordering::Acquire) as *mut c_void;
        let win_w = GPU_HOST_KEEPALIVE_W.load(Ordering::Acquire);
        let win_h = GPU_HOST_KEEPALIVE_H.load(Ordering::Acquire);
        if window.is_null() || win_w == 0 || win_h == 0 {
            continue;
        }
        FROM_GPU_HOST_KEEPALIVE.with(|c| c.set(true));
        let result = unsafe { present_test_frame(window, win_w, win_h) };
        FROM_GPU_HOST_KEEPALIVE.with(|c| c.set(false));
        if let Err(e) = result {
            log::warn(&format!("ahb-gpu-host: keepalive present failed: {e}"));
        }
    }
}

unsafe fn open_lib(name: &str) -> *mut c_void {
    let c = CString::new(name).unwrap_or_default();
    let mut h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD) };
    if h.is_null() {
        h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW) };
    }
    h
}

fn load_api() -> Result<Api, String> {
    unsafe {
        let nw = open_lib("libnativewindow.so");
        if nw.is_null() {
            return Err("dlopen(libnativewindow.so) failed".into());
        }
        let missing = |n: &str| format!("symbol {n} missing");
        Ok(Api {
            alloc: load_sym(nw, "AHardwareBuffer_allocate").ok_or_else(|| missing("AHardwareBuffer_allocate"))?,
            describe: load_sym(nw, "AHardwareBuffer_describe").ok_or_else(|| missing("AHardwareBuffer_describe"))?,
            release_ahb: load_sym(nw, "AHardwareBuffer_release").ok_or_else(|| missing("AHardwareBuffer_release"))?,
            lock: load_sym(nw, "AHardwareBuffer_lock").ok_or_else(|| missing("AHardwareBuffer_lock"))?,
            unlock: load_sym(nw, "AHardwareBuffer_unlock").ok_or_else(|| missing("AHardwareBuffer_unlock"))?,
            send_handle: load_sym(nw, "AHardwareBuffer_sendHandleToUnixSocket"),
            recv_handle: load_sym(nw, "AHardwareBuffer_recvHandleFromUnixSocket"),
            surface: surface_control::load()?,
        })
    }
}

fn fence_signaled(fd: i32) -> bool {
    if fd < 0 {
        return true;
    }
    let mut p = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let r = unsafe { libc::poll(&mut p, 1, 0) };
        if r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return r > 0;
    }
}

fn close_fd(fd: &mut i32) {
    if *fd >= 0 {
        unsafe { libc::close(*fd) };
        *fd = -1;
    }
}

struct CompleteCtx {
    prev_id: Option<u32>,
    generation: u64,
}

fn monotonic_ns() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if rc != 0 {
        return 0;
    }
    ts.tv_sec.saturating_mul(1_000_000_000) + ts.tv_nsec as i64
}

fn poll_pending_presents(layer: &mut Layer) {
    // The queue owns each fence until it signals or the layer is torn down.
    layer.pending_present.retain(|fd| {
        if !fence_signaled(fd.as_raw_fd()) {
            return true;
        }
        layer.last_present_signal_ns = monotonic_ns();
        layer.present_signal_of_unique = layer.present_signal_of_unique.saturating_add(1);
        false
    });
}

extern "C" fn on_complete(ctx: *mut c_void, stats: *mut c_void) {
    let boxed = unsafe { Box::from_raw(ctx.cast::<CompleteCtx>()) };
    let Ok(mut g) = world().lock() else {
        return;
    };
    let Some(api) = g.api else {
        return;
    };
    if !callback_is_current(boxed.generation, g.layer.generation) {
        g.layer.totals.note_stale_callback();
        // The replacement SurfaceControl does not belong to this transaction.
        return;
    }
    g.layer.totals.note_complete();
    if !stats.is_null() && !g.layer.sc.is_null() {
        if let Some(latch) = api.surface.latch_time {
            let ns = unsafe { latch(stats) };
            if ns > 0 {
                g.layer.latch_of_unique = g.layer.latch_of_unique.saturating_add(1);
                g.layer.last_latch_ns = ns;
            }
        }
        if let Some(pf) = api.surface.present_fence {
            let fd = unsafe { pf(stats) };
            if fd >= 0 {
                // ASurfaceTransactionStats_getPresentFenceFd transfers ownership to the caller.
                g.layer.pending_present.push(unsafe { OwnedFd::from_raw_fd(fd) });
            }
        }
        poll_pending_presents(&mut g.layer);
        if let Some(id) = boxed.prev_id {
            let fd = unsafe { (api.surface.prev_release)(stats, g.layer.sc) };
            if let Some(slot) = g.layer.slots.iter_mut().find(|s| s.meta.id == id) {
                close_fd(&mut slot.release_fd);
                slot.release_fd = fd;
                if fd < 0 {
                    note_release(std::slice::from_mut(&mut slot.meta), id);
                }
            } else if fd >= 0 {
                unsafe { libc::close(fd) };
            }
        }
    } else if let Some(id) = boxed.prev_id {
        if let Some(slot) = g.layer.slots.iter_mut().find(|s| s.meta.id == id) {
            note_release(std::slice::from_mut(&mut slot.meta), id);
        }
    }
}

fn probe_handle_ipc(api: &Api, ahb: *mut c_void) -> &'static str {
    let (Some(send), Some(recv)) = (api.send_handle, api.recv_handle) else {
        return "send/recvHandleToUnixSocket ABSENT";
    };
    let mut sv = [0 as c_int; 2];
    let rc = unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, sv.as_mut_ptr()) };
    if rc != 0 {
        return "socketpair failed";
    }
    let sent = unsafe { send(ahb, sv[0]) };
    if sent != 0 {
        unsafe {
            libc::close(sv[0]);
            libc::close(sv[1]);
        }
        return "sendHandleToUnixSocket failed";
    }
    let mut got = std::ptr::null_mut();
    let recvd = unsafe { recv(sv[1], &mut got) };
    unsafe {
        libc::close(sv[0]);
        libc::close(sv[1]);
    }
    if recvd != 0 || got.is_null() {
        return "recvHandleFromUnixSocket failed";
    }
    let mut a = AhbDesc {
        width: 0,
        height: 0,
        layers: 0,
        format: 0,
        usage: 0,
        stride: 0,
        rfu0: 0,
        rfu1: 0,
    };
    let mut b = a;
    unsafe {
        (api.describe)(ahb, &mut a);
        (api.describe)(got, &mut b);
        (api.release_ahb)(got);
    }
    if a.width == b.width && a.height == b.height && a.format == b.format && a.stride == b.stride {
        "same-process API smoke only, not IPC / not guest WSI"
    } else {
        "recv handle desc mismatch"
    }
}

fn alloc_slot(api: &Api, id: u32, w: u32, h: u32, gpu_write: bool) -> Result<Slot, String> {
    let usage = if gpu_write {
        usage_host_direct_gpu_write()
    } else {
        usage_host_direct_cpu_write()
    };
    let desc = AhbDesc {
        width: w,
        height: h,
        layers: 1,
        format: FORMAT_RGBA8888,
        usage,
        stride: 0,
        rfu0: 0,
        rfu1: 0,
    };
    let mut ahb = std::ptr::null_mut();
    let rc = unsafe { (api.alloc)(&desc, &mut ahb) };
    if rc != 0 || ahb.is_null() {
        return Err(format!("AHardwareBuffer_allocate {w}x{h} usage=0x{usage:x} rc={rc}"));
    }
    let mut got = desc;
    unsafe { (api.describe)(ahb, &mut got) };
    Ok(Slot {
        meta: DirectSlot {
            id,
            width: got.width,
            height: got.height,
            stride_px: got.stride,
            format: got.format,
            usage: got.usage,
            fd_count: 0,
            int_count: 0,
            complete_handle: true,
            busy: false,
            release_signaled: true,
        },
        ahb,
        release_fd: -1,
    })
}

fn paint(api: &Api, slot: &Slot, frame: u64) -> Result<i32, String> {
    let mut pixels: *mut c_void = std::ptr::null_mut();
    // lock() accepts only CPU_* usage bits.
    let rc = unsafe { (api.lock)(slot.ahb, crate::ahb_direct_contract::CPU_WRITE_OFTEN, -1, std::ptr::null(), &mut pixels) };
    if rc != 0 || pixels.is_null() {
        return Err(format!("AHardwareBuffer_lock rc={rc}"));
    }
    let w = slot.meta.width as usize;
    let h = slot.meta.height as usize;
    let stride = slot.meta.stride_px.max(slot.meta.width) as usize;
    let base = pixels as *mut u8;
    let third = (w / 3).max(1);
    let pulse = (frame.wrapping_mul(17) % 200) as u8;
    unsafe {
        for y in 0..h {
            let row = base.add(y * stride * 4);
            for x in 0..w {
                let (r, g, b) = if y < 48 && x < 48 {
                    let v = (frame & 0xff) as u8;
                    (v, 32, 255u8.saturating_sub(v))
                } else if x < third {
                    (220u8.saturating_sub(pulse / 2), 24, 24)
                } else if x < third * 2 {
                    (24, 220u8.saturating_sub(pulse / 2), 24)
                } else {
                    (24, 24, 220u8.saturating_sub(pulse / 2))
                };
                *row.add(x * 4) = r;
                *row.add(x * 4 + 1) = g;
                *row.add(x * 4 + 2) = b;
                *row.add(x * 4 + 3) = 255;
            }
        }
    }
    let mut fence = -1i32;
    let urc = unsafe { (api.unlock)(slot.ahb, &mut fence) };
    if urc != 0 {
        if fence >= 0 {
            unsafe { libc::close(fence) };
        }
        return Err(format!("AHardwareBuffer_unlock rc={urc}"));
    }
    Ok(fence)
}

fn retire_locked(g: &mut World) {
    let Some(api) = g.api else {
        return;
    };
    g.layer.generation = g.layer.generation.saturating_add(1);
    g.layer.pending_present.clear();
    if !g.layer.sc.is_null() {
        let tx = unsafe { (api.surface.tx_create)() };
        if !tx.is_null() {
            unsafe { (api.surface.set_vis)(tx, g.layer.sc, VISIBILITY_HIDE) };
            unsafe { (api.surface.reparent)(tx, g.layer.sc, std::ptr::null_mut()) };
            unsafe {
                (api.surface.tx_apply)(tx);
                (api.surface.tx_delete)(tx);
            }
        }
        unsafe { (api.surface.release_sc)(g.layer.sc) };
        g.layer.sc = std::ptr::null_mut();
    }
    for slot in &mut g.layer.slots {
        if slot.release_fd >= 0 {
            let mut p = libc::pollfd {
                fd: slot.release_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut p, 1, 50) };
            close_fd(&mut slot.release_fd);
        }
        if !slot.ahb.is_null() {
            unsafe { (api.release_ahb)(slot.ahb) };
            slot.ahb = std::ptr::null_mut();
        }
        slot.meta.complete_handle = false;
    }
    g.layer.slots.clear();
    g.layer.win = std::ptr::null_mut();
    g.layer.current_id = None;
}

pub fn shutdown() {
    GPU_HOST_PRESENT_GEN.fetch_add(1, Ordering::AcqRel);
    disarm_gpu_host_keepalive();
    if let Ok(mut g) = world().lock() {
        retire_locked(&mut g);
    }
    crate::android::ahb_gpu_host::shutdown();
}

/// Present one host-written known-pixel AHB via SurfaceControl.
///
/// Not guest zero-copy. `ximecho` / `ahb-direct-test` CPU-fill color bars;
/// `ahb-gpu-host-test` imports the same AHB with the public Android Vulkan
/// extension and GPU-clears it before `ASurfaceTransaction_setBuffer`.
pub unsafe fn present_test_frame(window: *mut c_void, win_w: u32, win_h: u32) -> Result<(u32, u32), String> {
    if window.is_null() || win_w == 0 || win_h == 0 {
        return Err("no window for ahb-direct".into());
    }
    let mut g = world().lock().map_err(|_| "ahb-direct lock poisoned".to_string())?;
    let present_gen = GPU_HOST_PRESENT_GEN.load(Ordering::Acquire);
    if FROM_GPU_HOST_KEEPALIVE.with(Cell::get)
        && (GPU_HOST_KEEPALIVE_DISARMED.load(Ordering::Acquire)
            || g.layer.sc.is_null()
            || g.layer.win != window)
    {
        return Ok((win_w, win_h));
    }
    // After the first GPU-host frame, keepalive is the only present source so
    // guest commits and the timer cannot race the same AHB slots / window.
    if !FROM_GPU_HOST_KEEPALIVE.with(Cell::get)
        && gpu_host_requested()
        && !GPU_HOST_KEEPALIVE_DISARMED.load(Ordering::Acquire)
        && GPU_HOST_KEEPALIVE_WIN.load(Ordering::Acquire) == window as usize
    {
        return Ok((win_w, win_h));
    }
    g.layer.totals.note_attempt();
    poll_pending_presents(&mut g.layer);
    if g.api.is_none() && g.api_err.is_none() {
        match load_api() {
            Ok(api) => {
                log::info(&format!(
                    "ahb-direct: SurfaceControl API loaded sendHandle={} recvHandle={} latchTime={} presentFenceFd={}",
                    if api.send_handle.is_some() { "yes" } else { "ABSENT" },
                    if api.recv_handle.is_some() { "yes" } else { "ABSENT" },
                    if api.surface.latch_time.is_some() { "yes" } else { "ABSENT" },
                    if api.surface.present_fence.is_some() { "yes" } else { "ABSENT" },
                ));
                g.api = Some(api);
            }
            Err(e) => {
                log::error(&format!("ahb-direct: {e}"));
                g.api_err = Some(e.clone());
                return Err(e);
            }
        }
    }
    if let Some(e) = g.api_err.clone() {
        return Err(e);
    }
    if g.layer.win != window && !g.layer.win.is_null() {
        log::warn("ahb-direct: window changed; retiring previous SurfaceControl");
        retire_locked(&mut g);
    }
    if invalidate_on_resize(&mut g.layer.slots, win_w, win_h) {
        g.layer.generation = g.layer.generation.saturating_add(1);
        log::info(&format!("ahb-direct: resize to {win_w}x{win_h}; reallocating pool"));
        // Keep SC; free buffers after short fence wait.
        if let Some(api) = g.api {
            for slot in &mut g.layer.slots {
                if slot.release_fd >= 0 {
                    let mut p = libc::pollfd {
                        fd: slot.release_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    unsafe { libc::poll(&mut p, 1, 80) };
                    close_fd(&mut slot.release_fd);
                }
                if !slot.ahb.is_null() {
                    unsafe { (api.release_ahb)(slot.ahb) };
                    slot.ahb = std::ptr::null_mut();
                }
            }
        }
        g.layer.slots.clear();
        g.layer.current_id = None;
    }
    if g.layer.sc.is_null() {
        let api = g.api.unwrap();
        let name = CString::new("lunet_ahb_direct").unwrap_or_default();
        let sc = unsafe { (api.surface.create_from_window)(window, name.as_ptr()) };
        if sc.is_null() {
            return Err("ASurfaceControl_createFromWindow failed".into());
        }
        g.layer.sc = sc;
        g.layer.win = window;
        log::info(&format!("ahb-direct: host test layer {win_w}x{win_h} z={CHILD_SC_Z}"));
    }
    while g.layer.slots.len() < SLOT_BOUND {
        let api = g.api.unwrap();
        let id = g.layer.next_id;
        g.layer.next_id += 1;
        let slot = alloc_slot(&api, id, win_w, win_h, gpu_host_requested())?;
        let requested = if gpu_host_requested() {
            usage_host_direct_gpu_write()
        } else {
            usage_host_direct_cpu_write()
        };
        log::info(&format!(
            "ahb-direct: pool slot id={} size={}x{} format={} stride={} requested_usage=0x{:x} described_usage=0x{:x} complete_handle=yes gpu_write={} (allocator-owned AHB, not a raw fd)",
            slot.meta.id, slot.meta.width, slot.meta.height, slot.meta.format, slot.meta.stride_px, requested, slot.meta.usage, gpu_host_requested()
        ));
        if gpu_host_requested() && (slot.meta.usage & crate::ahb_direct_contract::CPU_WRITE_MASK) != 0 {
            let described = slot.meta.usage;
            unsafe { (api.release_ahb)(slot.ahb) };
            return Err(format!(
                "ahb-gpu-host: allocator described usage 0x{described:x} after requesting 0x{requested:x}; CPU_WRITE present so this is not a GPU-only buffer"
            ));
        }
        if g.layer.handle_ipc.is_none() {
            let msg = probe_handle_ipc(&api, slot.ahb);
            g.layer.handle_ipc = Some(msg);
            log::info(&format!("ahb-direct: handle IPC probe: {msg}"));
        }
        g.layer.slots.push(slot);
    }
    // Refresh signaled flags from fds before pick.
    for slot in &mut g.layer.slots {
        if slot.meta.busy && slot.release_fd >= 0 && fence_signaled(slot.release_fd) {
            close_fd(&mut slot.release_fd);
            let id = slot.meta.id;
            note_release(std::slice::from_mut(&mut slot.meta), id);
        }
    }
    let idx = match pick_reusable(&g.layer.slots, g.layer.current_id) {
        Ok(i) => i,
        Err(PickError::NoneReady) => {
            g.layer.totals.note_drop();
            if g.layer.totals.drop == 1 || g.layer.totals.drop % 30 == 0 {
                log::warn(&format!(
                    "ahb-direct: drop frame, no free slot (attempt={} apply_ok={} complete={} drop={} cumulative)",
                    g.layer.totals.attempt, g.layer.totals.apply_ok, g.layer.totals.complete, g.layer.totals.drop
                ));
            }
            return Ok((win_w, win_h));
        }
        Err(PickError::IncompleteHandle) => return Err("ahb-direct incomplete handle".into()),
    };
    let frame_n = g.layer.totals.apply_ok.saturating_add(1);
    let acquire = {
        let api = g.api.unwrap();
        if gpu_host_requested() {
            let slot = &g.layer.slots[idx];
            unsafe {
                super::ahb_gpu_host::clear_ahb(
                    slot.ahb,
                    slot.meta.width,
                    slot.meta.height,
                    slot.meta.usage,
                    frame_n,
                )?
            }
        } else {
            paint(&api, &g.layer.slots[idx], frame_n)?
        }
    };
    let prev_id = g.layer.current_id;
    let api = g.api.unwrap();
    let tx = unsafe { (api.surface.tx_create)() };
    if tx.is_null() {
        if acquire >= 0 {
            unsafe { libc::close(acquire) };
        }
        return Err("ASurfaceTransaction_create failed".into());
    }
    let src = ARect {
        left: 0,
        top: 0,
        right: g.layer.slots[idx].meta.width as i32,
        bottom: g.layer.slots[idx].meta.height as i32,
    };
    let dst = ARect {
        left: 0,
        top: 0,
        right: win_w as i32,
        bottom: win_h as i32,
    };
    unsafe {
        (api.surface.set_buffer)(tx, g.layer.sc, g.layer.slots[idx].ahb, acquire);
        (api.surface.set_geo)(tx, g.layer.sc, &src, &dst, 0);
        (api.surface.set_z)(tx, g.layer.sc, CHILD_SC_Z);
        (api.surface.set_vis)(tx, g.layer.sc, VISIBILITY_SHOW);
    }
    let ctx = Box::into_raw(Box::new(CompleteCtx {
        prev_id,
        generation: g.layer.generation,
    }));
    unsafe { (api.surface.set_on_complete)(tx, ctx.cast(), on_complete) };
    unsafe {
        (api.surface.tx_apply)(tx);
        (api.surface.tx_delete)(tx);
    }
    note_presented(std::slice::from_mut(&mut g.layer.slots[idx].meta), 0);
    g.layer.current_id = Some(g.layer.slots[idx].meta.id);
    g.layer.totals.note_apply_ok();
    if g.layer.totals.apply_ok == 1 || g.layer.totals.apply_ok.saturating_sub(g.layer.last_stat_queued) >= 15 {
        g.layer.last_stat_queued = g.layer.totals.apply_ok;
        log::info(&format!(
            "ahb-direct: totals attempt={} apply_ok={} complete={} drop={} stale_cb={} latch_of_unique={} last_latch_ns={} present_signal_of_unique={} last_present_signal_ns={} slot={} handle_ipc={}",
            g.layer.totals.attempt,
            g.layer.totals.apply_ok,
            g.layer.totals.complete,
            g.layer.totals.drop,
            g.layer.totals.stale_callback,
            g.layer.latch_of_unique,
            g.layer.last_latch_ns,
            g.layer.present_signal_of_unique,
            g.layer.last_present_signal_ns,
            g.layer.slots[idx].meta.id,
            g.layer.handle_ipc.unwrap_or("pending"),
        ));
    }
    if gpu_host_requested()
        && present_gen == GPU_HOST_PRESENT_GEN.load(Ordering::Acquire)
    {
        arm_gpu_host_keepalive(window, win_w, win_h);
    }
    Ok((win_w, win_h))
}
