//! Import supported guest dma-bufs or scan out the original host allocation.
//! The presenter owns the per-window import failure state. Host exports keep
//! their full vendor handle and do not depend on single-plane imports.

use std::ffi::{CString, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::Buffer as _;

use super::ahb::{AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY, AHardwareBuffer, AhbFns, ImportPlane};
use super::host_ahb_pool::{self, WindowTarget};
use super::log as present_log;
use crate::adaptive_scanout::Sample;
use crate::ahb_blit::RetainedAhb;
use crate::host_export_server::SCANOUT_HANDOFF;
use crate::server::{CompositorWake, FrameRead, ScanoutPresentation, ScanoutRead};

const VISIBILITY_SHOW: i8 = 1;
/// `ASURFACE_TRANSACTION_TRANSPARENCY_OPAQUE` from `<android/surface_control.h>`:
/// marks the fullscreen game buffer opaque so MediaTek MML / HWC can hardware-rotate
/// and scale it directly without rejecting alpha-rotation to GPU composition.
const BUFFER_TRANSPARENCY_OPAQUE: i8 = 2;
/// `ANATIVEWINDOW_FRAME_RATE_COMPATIBILITY_DEFAULT` / `CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS`.
const FRAME_RATE_COMPAT_DEFAULT: i8 = 0;
const CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS: i8 = 0;
const CHILD_SC_Z: i32 = 1_000_000;
const DMA_BUF_SYNC_READ: u32 = 1 << 0;
/// `_IOWR('b', 2, struct dma_buf_export_sync_file)` on Linux/Android.
const DMA_BUF_IOCTL_EXPORT_SYNC_FILE: libc::c_ulong = 0xC008_6202;

#[repr(C)]
struct ARect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct DmaBufExportSyncFile {
    flags: u32,
    fd: i32,
}

type CreateFromWindowFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type ReleaseScFn = unsafe extern "C" fn(*mut c_void);
type TxCreateFn = unsafe extern "C" fn() -> *mut c_void;
type TxVoidFn = unsafe extern "C" fn(*mut c_void);
type ReparentFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);
type SetBufferFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, c_int);
type SetZFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i32);
type SetVisFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i8);
type SetBufferTransparencyFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i8);
type SetFrameRateStrategyFn = unsafe extern "C" fn(*mut c_void, *mut c_void, f32, i8, i8);
type SetFrameRateFn = unsafe extern "C" fn(*mut c_void, *mut c_void, f32, i8);
type SetGeoFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *const ARect, *const ARect, i32);
type SetOnCompleteFn = unsafe extern "C" fn(*mut c_void, *mut c_void, OnCompleteFn);
type FenceFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type LatchTimeFn = unsafe extern "C" fn(*mut c_void) -> i64;
type PresentFenceFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type OnCompleteFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type WinDimFn = unsafe extern "C" fn(*mut c_void) -> i32;

#[derive(Clone, Copy)]
struct Api {
    create_from_window: CreateFromWindowFn,
    release_sc: ReleaseScFn,
    tx_create: TxCreateFn,
    tx_delete: TxVoidFn,
    tx_apply: TxVoidFn,
    set_buffer: SetBufferFn,
    reparent: ReparentFn,
    set_z: SetZFn,
    set_vis: SetVisFn,
    set_buffer_transparency: Option<SetBufferTransparencyFn>,
    set_frame_rate_strategy: Option<SetFrameRateStrategyFn>,
    set_frame_rate: Option<SetFrameRateFn>,
    set_geo: SetGeoFn,
    set_on_complete: SetOnCompleteFn,
    prev_release: FenceFn,
    latch_time: Option<LatchTimeFn>,
    present_fence: Option<PresentFenceFn>,
    win_width: Option<WinDimFn>,
    win_height: Option<WinDimFn>,
}

enum PresentedKind {
    Wayland(ScanoutPresentation),
    HostReal,
    HostSynth,
    Adaptive(crate::adaptive_scanout::Sample),
}

struct Slot {
    _buffer: RetainedAhb,
    release: Release,
}

enum Release {
    Pool(u32),
    FrameGen(u64),
    Wayland {
        read: ScanoutRead,
        export: Option<u32>,
    },
}

impl Release {
    fn finish(self, fence: Option<OwnedFd>) {
        match self {
            Self::Pool(id) => push_composer_release(id, fence.map_or(-1, IntoRawFd::into_raw_fd)),
            Self::FrameGen(tag) => super::framegen::slot_releases()
                .release(tag, fence.map_or(-1, IntoRawFd::into_raw_fd)),
            Self::Wayland { read, export } => {
                // A host allocation submitted back through Wayland has two
                // consumers of the same fence. Never lend one fd to both.
                if let Some(id) = export {
                    match fence.as_ref().map(OwnedFd::try_clone).transpose() {
                        Ok(copy) => {
                            push_composer_release(id, copy.map_or(-1, IntoRawFd::into_raw_fd))
                        }
                        Err(error) => present_log::warn(&format!(
                            "lunet-present: keeping pool buffer {id} busy after fence duplication failed: {error}"
                        )),
                    }
                }
                read.finish(fence);
            }
        }
    }
}

struct Layer {
    sc: *mut c_void,
    generation: u64,
    api: Api,
}

impl Layer {
    fn create(api: Api, window: *mut c_void) -> Result<Arc<Self>, String> {
        let sc = unsafe { (api.create_from_window)(window, c"lunet-guest-scanout".as_ptr()) };
        if sc.is_null() {
            return Err("ASurfaceControl_createFromWindow failed".into());
        }
        Ok(Arc::new(Self {
            sc,
            generation: NEXT_SC_GEN.fetch_add(1, Ordering::Relaxed),
            api,
        }))
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe { (self.api.release_sc)(self.sc) };
    }
}

// The immutable NDK control is refcounted; callbacks can drop the final reference.
unsafe impl Send for Layer {}
unsafe impl Sync for Layer {}

struct State {
    api: Api,
    ahb_fns: AhbFns,
    layer: Arc<Layer>,
    target: WindowTarget,
    current: Option<Slot>,
    last_frame_rate_hz: f32,
}

// NDK handles are used only while STATE is locked (present thread / onComplete).
unsafe impl Send for State {}
unsafe impl Sync for State {}

// Presented on the compositor present thread; Mutex so onComplete can run elsewhere.
static STATE: Mutex<Option<State>> = Mutex::new(None);
static NEXT_SC_GEN: AtomicU64 = AtomicU64::new(1);
pub(crate) struct GuestRelease {
    pub id: u32,
    pub fence: Option<OwnedFd>,
}

struct ReleaseQueue {
    first_live_id: u32,
    pending: Vec<GuestRelease>,
    listener: Option<CompositorWake>,
}

impl ReleaseQueue {
    fn push(&mut self, release: GuestRelease) -> bool {
        if release.id < self.first_live_id {
            return false;
        }
        self.pending.push(release);
        if self.pending.len() == 1
            && let Some(wake) = &self.listener
        {
            wake.notify();
        }
        true
    }

    fn retire(&mut self, first_live_id: u32) {
        self.first_live_id = first_live_id;
        self.pending.retain(|release| release.id >= first_live_id);
    }
}

// SurfaceFlinger can complete a transaction after the socket and its AHB pool
// were destroyed. Drop both queued and late fences from the retired pool.
static COMPOSER_RELEASES: Mutex<ReleaseQueue> = Mutex::new(ReleaseQueue {
    first_live_id: 1,
    pending: Vec::new(),
    listener: None,
});

/// A retired connection needs its own final wake. New clients must never
/// drain that notification while waiting on the replacement swapchain.
pub(crate) fn set_release_listener(listener: Option<CompositorWake>) {
    let mut queue = COMPOSER_RELEASES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(previous) = std::mem::replace(&mut queue.listener, listener) {
        previous.notify();
    }
}

pub(super) fn take_composer_releases(batch: &mut Vec<GuestRelease>) {
    let mut queue = COMPOSER_RELEASES.lock().unwrap_or_else(|e| e.into_inner());
    debug_assert!(batch.is_empty());
    if !queue.pending.is_empty() {
        std::mem::swap(&mut queue.pending, batch);
    }
}

pub(super) fn retire_composer_releases(first_live_id: u32) {
    COMPOSER_RELEASES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retire(first_live_id);
}

/// Takes ownership of the producer or SurfaceFlinger fence. -1 means no fence.
pub(crate) fn push_composer_release(buffer_id: u32, fd: i32) {
    let release = GuestRelease {
        id: buffer_id,
        fence: (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) }),
    };
    COMPOSER_RELEASES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(release);
}

unsafe fn load_sym<T>(lib: *mut c_void, name: &str) -> Option<T> {
    let c = CString::new(name).ok()?;
    let p = unsafe { libc::dlsym(lib, c.as_ptr()) };
    if p.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy(&p) })
    }
}

fn load_api() -> Result<Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(load_symbols).clone()
}

fn load_symbols() -> Result<Api, String> {
    unsafe {
        let c = CString::new("libandroid.so").unwrap();
        let mut andr = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if andr.is_null() {
            andr = libc::dlopen(c.as_ptr(), libc::RTLD_NOW);
        }
        if andr.is_null() {
            return Err("dlopen(libandroid.so) failed".into());
        }
        let miss = |n: &str| format!("symbol {n} missing");
        Ok(Api {
            create_from_window: load_sym(andr, "ASurfaceControl_createFromWindow")
                .ok_or_else(|| miss("ASurfaceControl_createFromWindow"))?,
            release_sc: load_sym(andr, "ASurfaceControl_release")
                .ok_or_else(|| miss("ASurfaceControl_release"))?,
            tx_create: load_sym(andr, "ASurfaceTransaction_create")
                .ok_or_else(|| miss("ASurfaceTransaction_create"))?,
            tx_delete: load_sym(andr, "ASurfaceTransaction_delete")
                .ok_or_else(|| miss("ASurfaceTransaction_delete"))?,
            tx_apply: load_sym(andr, "ASurfaceTransaction_apply")
                .ok_or_else(|| miss("ASurfaceTransaction_apply"))?,
            set_buffer: load_sym(andr, "ASurfaceTransaction_setBuffer")
                .ok_or_else(|| miss("ASurfaceTransaction_setBuffer"))?,
            reparent: load_sym(andr, "ASurfaceTransaction_reparent")
                .ok_or_else(|| miss("ASurfaceTransaction_reparent"))?,
            set_z: load_sym(andr, "ASurfaceTransaction_setZOrder")
                .ok_or_else(|| miss("ASurfaceTransaction_setZOrder"))?,
            set_vis: load_sym(andr, "ASurfaceTransaction_setVisibility")
                .ok_or_else(|| miss("ASurfaceTransaction_setVisibility"))?,
            set_buffer_transparency: load_sym(andr, "ASurfaceTransaction_setBufferTransparency"),
            set_frame_rate_strategy: load_sym(
                andr,
                "ASurfaceTransaction_setFrameRateWithChangeStrategy",
            ),
            set_frame_rate: load_sym(andr, "ASurfaceTransaction_setFrameRate"),
            set_geo: load_sym(andr, "ASurfaceTransaction_setGeometry")
                .ok_or_else(|| miss("ASurfaceTransaction_setGeometry"))?,
            set_on_complete: load_sym(andr, "ASurfaceTransaction_setOnComplete")
                .ok_or_else(|| miss("ASurfaceTransaction_setOnComplete"))?,
            prev_release: load_sym(andr, "ASurfaceTransactionStats_getPreviousReleaseFenceFd")
                .ok_or_else(|| miss("ASurfaceTransactionStats_getPreviousReleaseFenceFd"))?,
            latch_time: load_sym(andr, "ASurfaceTransactionStats_getLatchTime"),
            present_fence: load_sym(andr, "ASurfaceTransactionStats_getPresentFenceFd"),
            win_width: load_sym(andr, "ANativeWindow_getWidth"),
            win_height: load_sym(andr, "ANativeWindow_getHeight"),
        })
    }
}

fn surface_rect(rect: lunet_pc_runtime::compositor::DstRect) -> ARect {
    ARect {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w as i32,
        bottom: rect.y + rect.h as i32,
    }
}

fn export_acquire_sync_file(dmabuf_fd: i32) -> Option<i32> {
    let mut arg = DmaBufExportSyncFile {
        flags: DMA_BUF_SYNC_READ,
        fd: -1,
    };
    let rc = unsafe { libc::ioctl(dmabuf_fd, DMA_BUF_IOCTL_EXPORT_SYNC_FILE as _, &mut arg) };
    if rc == 0 && arg.fd >= 0 {
        Some(arg.fd)
    } else {
        None
    }
}

fn apply_scanout_frame_rate(api: Api, tx: *mut c_void, state: &mut State) {
    let target_hz = crate::framegen_policy::effective_output_fps_target(
        crate::host_export_server::fps_limit(),
        crate::session_effects::current_generation(),
        crate::framegen_policy::display_max_hz(),
    )
    .map(|f| f as f32)
    .unwrap_or(0.0);
    if (state.last_frame_rate_hz - target_hz).abs() < 0.01 {
        return;
    }
    unsafe {
        if let Some(set_fr) = api.set_frame_rate_strategy {
            set_fr(
                tx,
                state.layer.sc,
                target_hz,
                FRAME_RATE_COMPAT_DEFAULT,
                CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS,
            );
        } else if let Some(set_fr) = api.set_frame_rate {
            set_fr(tx, state.layer.sc, target_hz, FRAME_RATE_COMPAT_DEFAULT);
        }
    }
    state.last_frame_rate_hz = target_hz;
}

/// # Safety
/// The caller retains the native window for the duration of this call.
pub unsafe fn present_guest_dmabuf(
    window: *mut c_void,
    generation: u64,
    dmabuf: &Dmabuf,
    read: &FrameRead,
) -> Result<Option<(u32, u32)>, String> {
    // A different format on the next frame may still be directly importable.
    let Some(plane) = ImportPlane::from_dmabuf(dmabuf) else {
        return Ok(None);
    };
    if window.is_null() {
        return Err("null ANativeWindow".into());
    }
    let width = dmabuf.width();
    let height = dmabuf.height();
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let target = WindowTarget {
        ptr: window,
        generation,
    };
    let state = scanout_state(&mut guard, target, None).map_err(|error| match error {
        ScanoutError::Retired => "retired scanout".to_owned(),
        ScanoutError::Failed(reason) => reason,
    })?;
    let ahb = unsafe {
        state
            .ahb_fns
            .import_plane(&plane, AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY)
    }
    .map_err(|error| format!("AHB scanout import: {error:?}"))?;
    let buffer = unsafe { state.ahb_fns.take_owned(ahb) };
    let acquire = match export_acquire_sync_file(plane.fd.as_raw_fd()) {
        Some(fd) => fd,
        None if matches!(
            crate::server::wait_for_writer(dmabuf, std::time::Duration::ZERO),
            Ok(true)
        ) =>
        {
            -1
        }
        None => return Ok(None),
    };
    let owner = SlotOwner::Wayland { read, export: None };
    if let Err(e) = submit_buffer(state, target, buffer, owner, (width, height), acquire, None) {
        if acquire >= 0 {
            unsafe { libc::close(acquire) };
        }
        return Err(e);
    }
    Ok(Some((width, height)))
}

#[derive(Debug)]
pub(super) enum ScanoutError {
    Retired,
    Failed(String),
}

fn accepts_target(
    active: Option<WindowTarget>,
    target: WindowTarget,
    sample: Option<Sample>,
) -> bool {
    active == Some(target) && sample.is_none_or(Sample::current)
}

fn scanout_state(
    guard: &mut Option<State>,
    target: WindowTarget,
    sample: Option<Sample>,
) -> Result<&mut State, ScanoutError> {
    // Validate under STATE, before a late worker could create or replace a child layer.
    // Every route has a window generation, even when adaptive measurement is off.
    if !accepts_target(host_ahb_pool::present_window(), target, sample) {
        return Err(ScanoutError::Retired);
    }
    if guard.is_none() {
        let api = load_api().map_err(|e| {
            present_log::warn(&format!("lunet-present: scanout API load failed: {e}"));
            ScanoutError::Failed(e)
        })?;
        let ahb_fns = AhbFns::load()
            .ok_or_else(|| ScanoutError::Failed("AHardwareBuffer symbols missing".into()))?;
        let layer = Layer::create(api, target.ptr).map_err(ScanoutError::Failed)?;
        *guard = Some(State {
            api,
            ahb_fns,
            layer,
            target,
            current: None,
            last_frame_rate_hz: -1.0,
        });
    }
    Ok(guard.as_mut().unwrap())
}

/// All fallible operations precede changes to the visible control or ownership of acquire_fd.
fn submit_buffer(
    state: &mut State,
    target: WindowTarget,
    buffer: RetainedAhb,
    owner: SlotOwner<'_>,
    (width, height): (u32, u32),
    acquire_fd: i32,
    presented_kind: Option<PresentedKind>,
) -> Result<(), String> {
    let api = state.api;
    let window = target.ptr;
    let replacement = if state.target != target {
        Some(Layer::create(api, window)?)
    } else {
        None
    };
    let tx = unsafe { (api.tx_create)() };
    if tx.is_null() {
        return Err("ASurfaceTransaction_create failed".into());
    }
    let old_layer = replacement.map(|layer| {
        let old = std::mem::replace(&mut state.layer, layer);
        state.target = target;
        state.last_frame_rate_hz = -1.0;
        // A live native-window replacement changes both child layers in one SF transaction.
        if state.current.is_some() {
            detach_buffer(api, tx, old.sc);
        }
        old
    });
    let window_size = api.win_width.zip(api.win_height)
        .map(|(get_w, get_h)| unsafe { (get_w(window), get_h(window)) })
        .filter(|&(w, h)| w > 0 && h > 0)
        .map(|(w, h)| (w as u32, h as u32))
        .unwrap_or((width, height));
    let (src, dst) = crate::guest_output::present_blit_rects((width, height), window_size);
    let (src_rect, dst_rect) = (surface_rect(src), surface_rect(dst));
    let sc = state.layer.sc;
    unsafe {
        (api.set_buffer)(tx, sc, buffer.as_ptr(), acquire_fd);
        (api.set_geo)(tx, sc, &src_rect, &dst_rect, 0);
        (api.set_z)(tx, sc, CHILD_SC_Z);
        (api.set_vis)(tx, sc, VISIBILITY_SHOW);
        if let Some(set_transparency) = api.set_buffer_transparency {
            set_transparency(tx, sc, BUFFER_TRANSPARENCY_OPAQUE);
        }
    }
    apply_scanout_frame_rate(api, tx, state);
    let previous = state.current.take();
    let presented_kind = match &owner {
        SlotOwner::Wayland { read, .. } => read.track_presentation().map(PresentedKind::Wayland),
        _ => presented_kind,
    };
    if previous.is_some() || presented_kind.is_some() {
        release_on_complete(
            tx,
            old_layer.as_ref().unwrap_or(&state.layer),
            previous,
            presented_kind,
        );
    }
    // From this point there is no fallible submission step. Keep the read
    // alive until a later transaction releases this specific layer's buffer.
    let release = match owner {
        SlotOwner::Guest(id) => Release::Pool(id),
        SlotOwner::Host { tag, .. } => Release::FrameGen(tag),
        SlotOwner::Wayland { read, export } => Release::Wayland {
            read: read.retain(),
            export,
        },
    };
    state.current = Some(Slot {
        _buffer: buffer,
        release,
    });
    unsafe {
        (api.tx_apply)(tx);
        (api.tx_delete)(tx);
    }
    SCANOUT_HANDOFF.guest_posted_or_detached();
    Ok(())
}

struct CompleteCtx {
    layer: Arc<Layer>,
    previous: Option<Slot>,
    presented_kind: Option<PresentedKind>,
}

fn release_on_complete(
    tx: *mut c_void,
    layer: &Arc<Layer>,
    previous: Option<Slot>,
    presented_kind: Option<PresentedKind>,
) {
    let ctx = Box::into_raw(Box::new(CompleteCtx {
        layer: Arc::clone(layer),
        previous,
        presented_kind,
    }));
    unsafe { (layer.api.set_on_complete)(tx, ctx.cast(), on_complete) };
}

fn monotonic_time_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0
        && ts.tv_sec >= 0
        && ts.tv_nsec >= 0
    {
        (ts.tv_sec as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(ts.tv_nsec as u64)
    } else {
        0
    }
}

fn observe_present_time_ns(api: Api, stats: *mut c_void) -> u64 {
    if !stats.is_null() {
        if let Some(get_pf) = api.present_fence {
            let pf = unsafe { get_pf(stats) };
            if pf >= 0 {
                let ts = crate::sync_file::read_sync_file_signal_timestamp_ns(pf);
                unsafe { libc::close(pf) };
                if let Some(ns) = ts.filter(|&v| v > 0) {
                    return ns;
                }
            }
        }
        if let Some(get_latch) = api.latch_time {
            let latch = unsafe { get_latch(stats) };
            if latch > 0 {
                return latch as u64;
            }
        }
    }
    monotonic_time_ns()
}

fn detach_buffer(api: Api, tx: *mut c_void, sc: *mut c_void) {
    // Removing the layer releases its previous buffer on completion. The NDK
    // requires a non-null AHardwareBuffer for setBuffer.
    unsafe { (api.reparent)(tx, sc, std::ptr::null_mut()) };
}

unsafe extern "C" fn on_complete(ctx: *mut c_void, stats: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let CompleteCtx {
        layer,
        previous,
        presented_kind,
    } = *unsafe { Box::from_raw(ctx.cast::<CompleteCtx>()) };
    match presented_kind {
        Some(PresentedKind::Wayland(presentation)) => {
            if !stats.is_null() {
                let observed = crate::server::monotonic_now();
                let fence = layer.api.present_fence.and_then(|get| {
                    let fd = unsafe { get(stats) };
                    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
                });
                presentation.presented(fence, observed);
            }
        }
        Some(PresentedKind::Adaptive(sample)) => {
            if !stats.is_null()
                && let Some(latch) = layer.api.latch_time
            {
                let ns = unsafe { latch(stats) };
                if ns > 0 {
                    sample.latched(ns as u64);
                }
            }
        }
        Some(kind) => {
            let ts_ns = observe_present_time_ns(layer.api, stats);
            crate::framegen_policy::record_host_present_timing(
                matches!(kind, PresentedKind::HostSynth),
                ts_ns,
            );
        }
        None => {}
    }
    if let Some(previous) = previous {
        if stats.is_null() {
            present_log::warn("lunet-present: missing transaction stats, buffer remains in use");
            return;
        }
        let fd = unsafe { (layer.api.prev_release)(stats, layer.sc) };
        let fence = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) });
        previous.release.finish(fence);
    }
}


/// `present_owned_ahb` failed before `setBuffer`; the caller still owns `acquire_fd`.
#[derive(Debug)]
pub(super) struct UnsentPresent {
    pub(super) error: ScanoutError,
    pub(super) acquire_fd: i32,
}

pub(super) enum SlotOwner<'a> {
    Guest(u32),
    Wayland {
        read: &'a FrameRead,
        export: Option<u32>,
    },
    Host {
        tag: u64,
        is_synth: bool,
    },
}

/// A successful submission gives SurfaceFlinger the acquire fence. Otherwise the
/// caller receives it back for the same guest image or host history/synth slot.
///
/// # Safety
/// The caller retains the native window and AHB through submission. The layer
/// takes its own reference to the AHB until SurfaceFlinger releases it.
pub(super) unsafe fn present_owned_ahb(
    target: WindowTarget,
    ahb: *mut AHardwareBuffer,
    width: u32,
    height: u32,
    acquire_fd: i32,
    owner: SlotOwner<'_>,
    sample: Option<Sample>,
) -> Result<(u32, u32), UnsentPresent> {
    let unsent = |error| UnsentPresent { error, acquire_fd };
    if target.ptr.is_null() {
        return Err(unsent(ScanoutError::Failed("null ANativeWindow".into())));
    }
    if ahb.is_null() {
        return Err(unsent(ScanoutError::Failed("null AHardwareBuffer".into())));
    }
    if width == 0 || height == 0 {
        return Err(unsent(ScanoutError::Failed("empty AHB".into())));
    }

    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = scanout_state(&mut guard, target, sample).map_err(unsent)?;
    let kind = sample.map(PresentedKind::Adaptive).or(match owner {
        SlotOwner::Host { is_synth: true, .. } => Some(PresentedKind::HostSynth),
        SlotOwner::Host {
            is_synth: false, ..
        } => Some(PresentedKind::HostReal),
        _ => None,
    });
    let buffer = unsafe { state.ahb_fns.retain(ahb) };
    submit_buffer(
        state,
        target,
        buffer,
        owner,
        (width, height),
        acquire_fd,
        kind,
    )
    .map_err(|e| unsent(ScanoutError::Failed(e)))?;
    Ok((width, height))
}

/// The HEXP socket owns pool allocations; its last displayed AHB belongs to the session.
pub(crate) fn retain_displayed_buffer() {
    let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = guard.as_ref()
        && let Some(slot) = &state.current
        && !matches!(slot.release, Release::Wayland { .. })
    {
        let ticket = SCANOUT_HANDOFF.hold();
        present_log::info(&format!(
            "lunet-present: retained scanout ticket={ticket} layer={}",
            state.layer.generation,
        ));
    }
}

fn hide_displayed_buffer(state: &mut State) -> bool {
    let api = state.api;
    let tx = unsafe { (api.tx_create)() };
    if tx.is_null() {
        return false;
    }
    detach_buffer(api, tx, state.layer.sc);
    if let Some(previous) = state.current.take() {
        release_on_complete(tx, &state.layer, Some(previous), None);
    }
    unsafe {
        (api.tx_apply)(tx);
        (api.tx_delete)(tx);
    }
    true
}

/// Only the Wayland present thread submits or retires these slots. A host
/// socket may have replaced the layer in the meantime and must keep its frame.
pub fn retire_wayland(generation: u64) -> bool {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = guard.as_mut()
        && state.target.generation == generation
        && state
            .current
            .as_ref()
            .is_some_and(|s| matches!(s.release, Release::Wayland { .. }))
    {
        if !hide_displayed_buffer(state) {
            return false;
        }
        *guard = None;
    }
    true
}

pub(crate) fn release_after_parent_post(ticket: u64) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if SCANOUT_HANDOFF.ticket() == ticket
        && let Some(state) = guard.as_mut()
        && hide_displayed_buffer(state)
    {
        SCANOUT_HANDOFF.replace_with_parent(ticket);
        present_log::info(&format!(
            "lunet-present: scanout handoff parent ticket={ticket} layer={}", state.layer.generation,
        ));
        *guard = None;
    }
}

/// The guest session ends or the Android window is explicitly detached.
pub fn shutdown() {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    crate::adaptive_scanout::reset();
    SCANOUT_HANDOFF.guest_posted_or_detached();
    if let Some(state) = guard.as_mut()
        && !hide_displayed_buffer(state)
    {
        // A failed allocation is not a release signal. Leave the slot live so
        // the next replacement or shutdown can still remove it.
        present_log::warn("lunet-present: could not detach scanout before window shutdown");
        return;
    }
    *guard = None;
}

#[cfg(test)]
mod tests {
    use super::{GuestRelease, ReleaseQueue, WindowTarget, accepts_target};
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    #[test]
    fn unmeasured_posts_must_match_the_published_surface_binding() {
        let mut a = 0_u8;
        let mut b = 0_u8;
        let target = WindowTarget {
            ptr: std::ptr::from_mut(&mut a).cast(),
            generation: 7,
        };
        let replacement = WindowTarget {
            ptr: std::ptr::from_mut(&mut b).cast(),
            generation: 7,
        };
        let rebound = WindowTarget {
            generation: 8,
            ..target
        };
        assert!(accepts_target(Some(target), target, None));
        assert!(!accepts_target(None, target, None));
        assert!(!accepts_target(Some(replacement), target, None));
        assert!(!accepts_target(Some(rebound), target, None));
        assert!(accepts_target(Some(rebound), rebound, None));
    }

    #[test]
    fn shutdown_closes_pending_and_late_fences_but_retains_the_new_pool() {
        let mut queue = ReleaseQueue {
            first_live_id: 1,
            pending: Vec::new(),
            listener: None,
        };
        let mut peers = Vec::new();
        for id in [1, 3, 2] {
            let (peer, fence) = UnixStream::pair().unwrap();
            peer.set_nonblocking(true).unwrap();
            peers.push(peer);
            if id == 2 {
                queue.retire(3);
            }
            assert_eq!(
                queue.push(GuestRelease {
                    id,
                    fence: Some(fence.into())
                }),
                id != 2
            );
        }
        assert_eq!(queue.pending.len(), 1);
        assert_eq!(queue.pending[0].id, 3);
        let mut byte = [0];
        assert_eq!(peers[0].read(&mut byte).unwrap(), 0);
        assert_eq!(peers[2].read(&mut byte).unwrap(), 0);
        assert_eq!(
            peers[1].read(&mut byte).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        drop(queue);
        assert_eq!(peers[1].read(&mut byte).unwrap(), 0);
    }
}
