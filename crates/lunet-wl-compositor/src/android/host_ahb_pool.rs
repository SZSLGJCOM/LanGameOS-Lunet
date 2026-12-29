//! Host AHB pool: allocate a complete AHardwareBuffer, dup a real plane fd
//! from getNativeHandle, and present the same AHB when the guest returns it.
//! Vendor native_handle ints are never invented.

use std::ffi::c_void;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd};
use std::sync::{Condvar, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_acquire(window: *mut c_void);
    fn ANativeWindow_release(window: *mut c_void);
}

/// A retained pointer can outlive its Surface binding, including a rebind of the same window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WindowTarget {
    pub(super) ptr: *mut c_void,
    pub(super) generation: u64,
}

pub(super) struct RetainedWindow {
    pub(super) target: WindowTarget,
}

unsafe impl Send for RetainedWindow {}
unsafe impl Sync for RetainedWindow {}

impl RetainedWindow {
    unsafe fn acquire(target: WindowTarget) -> Self {
        unsafe { ANativeWindow_acquire(target.ptr) };
        Self { target }
    }
}

impl Clone for RetainedWindow {
    fn clone(&self) -> Self {
        unsafe { Self::acquire(self.target) }
    }
}

impl Drop for RetainedWindow {
    fn drop(&mut self) {
        unsafe { ANativeWindow_release(self.target.ptr) };
    }
}

use smithay::backend::allocator::Buffer as _;
use smithay::backend::allocator::dmabuf::{Dmabuf, WeakDmabuf};

use lunet_pc_runtime::host_ahb_export::{
    DmaBufIdentity, ExportedHandleShape, HostAhbPool, HostExportPoolSticky, HostPoolError,
    MAX_POOL_BUFFERS, MIN_POOL_BUFFERS, PrewarmPlan, allocate_scanout, clamp_pool_count,
    prewarm_plan, reclaim_unsent_acquire, scanout_storage_height, usage_guest_render_scanout,
};
use lunet_pc_runtime::host_export_image::HostExportImage;
use lunet_pc_runtime::host_export_swapchain::Caps;

use crate::ahb_blit::RetainedAhb;
use crate::adaptive_scanout::{self, Work};
use super::gralloc_mapper;

use super::ahb::{AhbExportMeta, AhbFns};
use super::guest_ahb_scanout::{self, GuestRelease, ScanoutError, SlotOwner};
use super::log as present_log;

struct LiveSlot {
    buffer_id: u32,
    /// A guest render fence or the next acquire fence returned by SurfaceFlinger.
    pending_acquire: Option<OwnedFd>,
    identity_fd: OwnedFd,
    returned: Option<WeakDmabuf>,
    ahb: RetainedAhb,
}

impl LiveSlot {
    fn take_acquire(&mut self) -> i32 {
        self.pending_acquire
            .take()
            .map_or(-1, IntoRawFd::into_raw_fd)
    }
}

struct PoolState {
    fns: AhbFns,
    logical: HostAhbPool,
    live: Vec<LiveSlot>,
    releases: Vec<GuestRelease>,
    // When negotiation and the first real request use the same size, reuse this exact AHB.
    caps_probe: Option<ScanoutAllocation>,
    layouts: Vec<(GrallocShapeKey, HostExportImage)>,
}

// The pool mutex serializes access. Each unlocked submission first retains
// an independent NDK reference, which may be released on the presenting thread.
unsafe impl Send for PoolState {}

static POOL: Mutex<Option<PoolState>> = Mutex::new(None);
/// First buffer id for the next pool. Ids stay unique for the process, so an SF release
/// for a buffer of a dropped pool can never be credited to a new buffer.
static NEXT_BUFFER_ID: AtomicU32 = AtomicU32::new(1);
static LAST_WINDOW: Mutex<Option<RetainedWindow>> = Mutex::new(None);
static WINDOW_ATTACHED: Condvar = Condvar::new();
static POOL_STICKY: Mutex<HostExportPoolSticky> = Mutex::new(HostExportPoolSticky::new());
/// A host-export socket client is connected: the pool belongs to its swapchain.
static CLIENT_HOLDS_POOL: AtomicBool = AtomicBool::new(false);
/// Verified Gralloc4 image layout cache keyed by the exact AHB descriptor & handle shape
/// `(width, height, format, usage, stride_px, num_fds, num_ints)`. Avoids repeating ~160 ms
/// `fork+exec` Gralloc4 helper calls for identical buffers inside a multi-buffer swapchain pool
/// while never inventing any modifier, stride, offset, or alignment.
#[derive(Clone, Copy, PartialEq, Eq)]
struct GrallocShapeKey {
    width: u32,
    height: u32,
    format: u32,
    usage: u64,
    stride_px: u32,
    num_fds: u32,
    num_ints: u32,
}
/// Used when the session has not published an output size and the pool is still empty.
const FOURCC_PROBE_EXTENT: u32 = 256;

fn live_image(state: &PoolState, width: u32, height: u32) -> Option<(&HostExportImage, &LiveSlot)> {
    state.live.iter().find_map(|live| {
        let image = &state.logical.lookup_by_buffer_id(live.buffer_id)?.image;
        (image.width == width && image.height == height).then_some((image, live))
    })
}

/// Advertise the measured host-export layout at the guest output size, if known.
/// Both this probe and the first real slot use the same format-selection policy.
///
/// # Safety
/// Requires the Android NDK hardware buffer allocator on this device.
pub unsafe fn allocatable_caps() -> Result<Caps, HostPoolError> {
    let mut g = guard();
    let state = ensure_state(&mut g)?;
    let extent = lunet_pc_runtime::host_export_session::published_guest_output()
        .or_else(|| state.live.first().and_then(|live| state.logical.lookup_by_buffer_id(live.buffer_id))
            .map(|slot| (slot.image.width, slot.image.height)))
        .unwrap_or((FOURCC_PROBE_EXTENT, FOURCC_PROBE_EXTENT));
    let image = if let Some((image, _)) = live_image(state, extent.0, extent.1) {
        image
    } else {
        if state.caps_probe.as_ref().map(|p| (p.image.width, p.image.height)) != Some(extent) {
            state.caps_probe = None;
            let probe = unsafe { select_for_extent(state, extent.0, extent.1) }?;
            present_log::info(&format!(
                "lunet-present: host-export fourcc probe {}x{} ahb_format={} -> fourcc=0x{:08x} modifier=0x{:016x} (Gralloc4)",
                extent.0, extent.1, probe.image.ahb_format, probe.image.drm_fourcc, probe.image.modifier
            ));
            state.caps_probe = Some(probe);
        }
        &state.caps_probe.as_ref().unwrap().image
    };
    Ok(Caps::for_layout(
        &[image.drm_fourcc],
        image.modifier,
        image.header_align,
    ))
}

/// Set by the host-export listener while a guest client is connected.
pub fn set_client_holds_pool(held: bool) {
    CLIENT_HOLDS_POOL.store(held, Ordering::SeqCst);
}

pub fn client_holds_pool() -> bool {
    CLIENT_HOLDS_POOL.load(Ordering::SeqCst)
}

fn sticky_guard() -> std::sync::MutexGuard<'static, HostExportPoolSticky> {
    POOL_STICKY.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn pool_sticky_reason() -> Option<String> {
    sticky_guard().reason().map(str::to_owned)
}

pub fn host_export_pool_should_try() -> bool {
    sticky_guard().should_try()
}

fn note_pool_failure(err: HostPoolError) -> HostPoolError {
    if sticky_guard().record_failure(format!("{err:?}")) {
        present_log::warn(&format!(
            "lunet-present: host-export pool sticky fallback after {err:?} (no further retries; normal present continues)"
        ));
    }
    err
}

pub fn clear_pool_sticky() {
    sticky_guard().reset();
}

fn guard() -> std::sync::MutexGuard<'static, Option<PoolState>> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

fn identity_of_fd(fd: i32) -> Option<DmaBufIdentity> {
    if fd < 0 {
        return None;
    }
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::fstat(fd, &mut st) };
    if rc != 0 {
        return None;
    }
    Some(DmaBufIdentity {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
    })
}

fn ensure_state(g: &mut Option<PoolState>) -> Result<&mut PoolState, HostPoolError> {
    if g.is_none() {
        let Some(fns) = AhbFns::load() else {
            return Err(HostPoolError::AllocFailed);
        };
        *g = Some(PoolState {
            fns,
            logical: HostAhbPool::starting_at(NEXT_BUFFER_ID.load(Ordering::SeqCst)),
            live: Vec::new(),
            releases: Vec::new(),
            caps_probe: None,
            layouts: Vec::new(),
        });
    }
    Ok(g.as_mut().unwrap())
}

struct ScanoutAllocation {
    // Own the allocator's reference, including while comparing or rejecting candidate buffers.
    ahb: RetainedAhb,
    meta: AhbExportMeta,
    image: HostExportImage,
}

unsafe fn allocate_measured(
    state: &mut PoolState,
    width: u32,
    height: u32,
    format: u32,
    reuse_layout: bool,
) -> Result<ScanoutAllocation, HostPoolError> {
    let (ptr, desc) = unsafe { state.fns.allocate_guest_scanout_format(width, height, format) }
        .map_err(|e| {
            present_log::warn(&format!("lunet-present: host-export allocate failed: {e}"));
            HostPoolError::AllocFailed
        })?;
    let ahb = unsafe { state.fns.take_owned(ptr) };
    if desc.width != width || desc.height != height || desc.format != format
        || desc.usage & usage_guest_render_scanout() != usage_guest_render_scanout()
    {
        present_log::warn(&format!(
            "lunet-present: host-export incompatible describe={}x{} format={} usage=0x{:x} for {width}x{height} format={format}",
            desc.width, desc.height, desc.format, desc.usage
        ));
        return Err(HostPoolError::AllocFailed);
    }
    let meta = unsafe { state.fns.export_plane(ptr) }.map_err(|e| {
        present_log::warn(&format!("lunet-present: host-export getNativeHandle/export failed: {}", e.probe_tag()));
        HostPoolError::ExportFailed
    })?;
    let shape_key = GrallocShapeKey {
        width: desc.width,
        height: desc.height,
        format: desc.format,
        usage: desc.usage,
        stride_px: desc.stride,
        num_fds: meta.num_fds,
        num_ints: meta.num_ints,
    };
    let cached = state.layouts.iter().find(|(key, _)| reuse_layout && *key == shape_key);
    let image = if let Some((_, image)) = cached {
        image.clone()
    } else {
        let image = gralloc_mapper::query_host_export_image(&ahb, &desc)?;
        state.layouts.retain(|(key, _)| *key != shape_key);
        if state.layouts.len() >= 16 {
            state.layouts.remove(0);
        }
        state.layouts.push((shape_key, image.clone()));
        image
    };
    Ok(ScanoutAllocation { ahb, meta, image })
}

unsafe fn select_for_extent(
    state: &mut PoolState,
    width: u32,
    height: u32,
) -> Result<ScanoutAllocation, HostPoolError> {
    let mut selected = allocate_scanout(
        |format| {
            unsafe { allocate_measured(state, width, height, format, false) }.inspect_err(|error| {
                present_log::warn(&format!(
                    "lunet-present: host-export candidate {width}x{height} format={format} failed: {error:?}"
                ));
            })
        },
        |slot| &slot.image,
    )?;
    let storage_height = scanout_storage_height(&selected.image)?;
    if storage_height != height {
        let format = selected.image.ahb_format;
        let fourcc = selected.image.drm_fourcc;
        drop(selected);
        selected = unsafe { allocate_measured(state, width, storage_height, format, false) }?;
        if selected.image.drm_fourcc != fourcc
            || selected.image.modifier != lunet_pc_runtime::present_transfer::DRM_FORMAT_MOD_LINEAR
        {
            return Err(HostPoolError::UnknownFormat);
        }
        // Recheck the *new* pitch and capacity. Keep Gralloc's physical layout in
        // the cache. Only the exported view and SurfaceControl crop are shorter.
        scanout_storage_height(&selected.image)?;
        selected.image.height = height;
    }
    present_log::info(&format!(
        "lunet-present: host-export scanout selection {width}x{height} storage_height={storage_height} ahb_format={} fourcc=0x{:08x} modifier=0x{:016x}",
        selected.image.ahb_format, selected.image.drm_fourcc, selected.image.modifier
    ));
    Ok(selected)
}

unsafe fn allocate_export_in(
    state: &mut PoolState,
    width: u32,
    height: u32,
) -> Result<(), HostPoolError> {
    // Pin the actual Android format as well as the dma-buf layout for all live slots at
    // this extent. Re-evaluate at a new size: a small capability probe can allocate differently.
    let slot = if let Some((first, live)) = live_image(state, width, height) {
        // The guest WSI uses a single image create info for the entire pool.
        let layout = |i: &HostExportImage| {
            (i.drm_fourcc, i.modifier, i.planes[0], i.alloc_size, i.header_align, i.body_offset)
        };
        let (format, expected) = (first.ahb_format, layout(first));
        let storage = unsafe { state.fns.description(live.ahb.as_ptr()) };
        let mut next = unsafe { allocate_measured(state, width, storage.height, format, true) }?;
        if layout(&next.image) != expected {
            return Err(HostPoolError::UnknownFormat);
        }
        if scanout_storage_height(&next.image)? != storage.height {
            return Err(HostPoolError::BadSize);
        }
        next.image.height = height;
        next
    } else {
        match state.caps_probe.take() {
            Some(probe) if (probe.image.width, probe.image.height) == (width, height) => probe,
            _ => unsafe { select_for_extent(state, width, height) }?,
        }
    };
    let ScanoutAllocation { ahb, meta, image } = slot;
    // The fd is borrowed from this AHB's complete native handle. The pool owns one dup.
    let identity = identity_of_fd(meta.fd).ok_or(HostPoolError::ExportFailed)?;
    let identity_fd = unsafe { BorrowedFd::borrow_raw(meta.fd) }
        .try_clone_to_owned()
        .map_err(|_| HostPoolError::ExportFailed)?;
    let shape = ExportedHandleShape::from_allocator(meta.num_fds, meta.num_ints);
    let buffer_id = state.logical.register(image.clone(), shape, identity)?;
    NEXT_BUFFER_ID.fetch_max(buffer_id.saturating_add(1), Ordering::SeqCst);
    state.live.push(LiveSlot {
        buffer_id,
        ahb,
        identity_fd,
        returned: None,
        pending_acquire: None,
    });
    present_log::info(&format!(
        "lunet-present: host-export id={buffer_id} {}x{} fourcc={:#010x} modifier={:#018x} stride={} bytes={} ahb_format={}",
        image.width,
        image.height,
        image.drm_fourcc,
        image.modifier,
        image.planes[0].stride,
        image.alloc_size,
        image.ahb_format
    ));
    Ok(())
}

impl PoolState {
    /// The descriptor number alone can be reused. Resolve its backing object
    /// once and remember only the exact, immutable Smithay buffer for this slot.
    fn returned_slot(&mut self, dmabuf: &Dmabuf) -> Result<Option<usize>, HostPoolError> {
        if self.live.is_empty() {
            return Ok(None);
        }
        let key = dmabuf.weak();
        if let Some(index) = self
            .live
            .iter()
            .position(|live| live.returned.as_ref() == Some(&key))
        {
            return Ok(Some(index));
        }
        let Some(slot) = dmabuf
            .handles()
            .next()
            .and_then(|fd| identity_of_fd(fd.as_raw_fd()))
            .and_then(|id| self.logical.lookup_by_identity(id))
        else {
            return Ok(None);
        };
        let image = &slot.image;
        let plane = &image.planes[0];
        let format = dmabuf.format();
        if dmabuf.width() != image.width
            || dmabuf.height() != image.height
            || dmabuf.num_planes() != 1
            || dmabuf.y_inverted()
            || format.code as u32 != image.drm_fourcc
            || u64::from(format.modifier) != image.modifier
            || dmabuf.offsets().next().map(u64::from) != Some(plane.offset)
            || dmabuf.strides().next().map(u64::from) != Some(plane.stride)
        {
            return Err(HostPoolError::UnknownFormat);
        }
        let index = self
            .live
            .iter()
            .position(|live| live.buffer_id == slot.buffer_id)
            .ok_or(HostPoolError::UnknownBuffer)?;
        self.live[index].returned = Some(key);
        Ok(Some(index))
    }

    /// Slot and layout order follow registration order. Resize under one lock
    /// so an offer never pairs a retired slot with a newly allocated image.
    unsafe fn resize(
        &mut self,
        width: u32,
        height: u32,
        target: usize,
        rebuild: bool,
    ) -> Result<(), HostPoolError> {
        let keep = if rebuild {
            0
        } else {
            target.min(self.live.len())
        };
        for slot in self.live.drain(keep..) {
            self.logical.remove(slot.buffer_id);
        }
        while self.live.len() < target {
            unsafe { allocate_export_in(self, width, height) }.map_err(note_pool_failure)?;
        }
        Ok(())
    }
}

/// Pre-warm path used by the present thread before a pool_request arrives.
/// Only tops the pool up to [`MIN_POOL_BUFFERS`] window-sized overlay AHBs; it never
/// shrinks a pool a `pool_request` sized larger, and while a host-export client holds
/// the pool it changes nothing (see [`prewarm_plan`]). A window resize rebuilds the ring
/// only when no client holds it.
pub unsafe fn ensure_window_pool(width: u32, height: u32) -> Result<(), HostPoolError> {
    if width == 0 || height == 0 {
        return Err(HostPoolError::BadSize);
    }
    if !host_export_pool_should_try() {
        return Err(HostPoolError::StickyFailed);
    }
    let mut g = guard();
    let state = ensure_state(&mut g)?;
    let plan = prewarm_plan(
        state.logical.len(),
        state.logical.extent_differs(width, height),
        client_holds_pool(),
    );
    let target = match plan {
        PrewarmPlan::Keep => return Ok(()),
        PrewarmPlan::Rebuild => MIN_POOL_BUFFERS,
        PrewarmPlan::GrowTo(n) => n,
    };
    unsafe { state.resize(width, height, target, plan == PrewarmPlan::Rebuild) }
}

/// Allocate (or shrink) the window-sized overlay pool to `count` buffers,
/// clamped to `[MIN_POOL_BUFFERS, MAX_POOL_BUFFERS]`. Size changes rebuild
/// the ring; count-only changes grow or shrink in place.
pub unsafe fn ensure_window_pool_with_count(
    width: u32,
    height: u32,
    count: u32,
) -> Result<Vec<u32>, HostPoolError> {
    if width == 0 || height == 0 {
        return Err(HostPoolError::BadSize);
    }
    if !host_export_pool_should_try() {
        return Err(HostPoolError::StickyFailed);
    }
    let target = clamp_pool_count(count) as usize;
    adaptive_scanout::reset();
    let mut g = guard();
    let state = ensure_state(&mut g)?;
    let rebuild = state.logical.needs_rebuild(width, height);
    unsafe { state.resize(width, height, target, rebuild)? };
    Ok(state.logical.buffer_ids())
}

/// Match the descriptor to its image under one pool lock. Only duplicate
/// a handle after the metadata is available, and own it until sendmsg returns.
pub(crate) fn export_buffer(buffer_id: u32) -> Option<(HostExportImage, OwnedFd)> {
    let g = guard();
    let state = g.as_ref()?;
    let slot = state.logical.lookup_by_buffer_id(buffer_id)?;
    let live = state.live.iter().find(|s| s.buffer_id == buffer_id)?;
    Some((slot.image.clone(), live.identity_fd.try_clone().ok()?))
}

/// Store the GPU release fence until the next scanout. Failed lookups drop it here.
pub(crate) fn stash_guest_release(
    buffer_id: u32,
    fence: Option<OwnedFd>,
) -> Result<(), HostPoolError> {
    let mut g = guard();
    let live = g
        .as_mut()
        .and_then(|state| state.live.iter_mut().find(|s| s.buffer_id == buffer_id))
        .ok_or(HostPoolError::UnknownBuffer)?;
    live.pending_acquire = fence;
    Ok(())
}

fn drain_composer_releases_locked(state: &mut PoolState) {
    guest_ahb_scanout::take_composer_releases(&mut state.releases);
    for GuestRelease { id, fence } in state.releases.drain(..) {
        if state.logical.note_sf_release(id)
            && let Some(slot) = state.live.iter_mut().find(|s| s.buffer_id == id)
        {
            slot.pending_acquire = fence;
        }
    }
}

/// Collect all ready slots in one pass. Socket writes happen after both the
/// pool and the SurfaceFlinger release queue have been unlocked.
pub(crate) fn take_guest_releases(ids: &[u32]) -> impl Iterator<Item = GuestRelease> + use<> {
    let mut ready = [const { None }; MAX_POOL_BUFFERS];
    if !ids.is_empty()
        && let Some(state) = guard().as_mut()
    {
        drain_composer_releases_locked(state);
        for (&id, entry) in ids.iter().zip(&mut ready) {
            if state.logical.take_guest_owed(id)
                && let Some(slot) = state.live.iter_mut().find(|slot| slot.buffer_id == id)
            {
                *entry = Some(GuestRelease {
                    id,
                    fence: slot.pending_acquire.take(),
                });
            }
        }
    }
    ready.into_iter().flatten()
}

/// A present handed `acquire_fd` back unsent (see [`guest_ahb_scanout::UnsentPresent`]).
/// It goes back to the slot as the pending acquire; closed if the slot is gone.
fn reclaim_unsent_acquire_for(buffer_id: u32, acquire_fd: i32) {
    if acquire_fd < 0 {
        return;
    }
    let mut g = guard();
    let live = g
        .as_mut()
        .and_then(|state| state.live.iter_mut().find(|s| s.buffer_id == buffer_id));
    let Some(live) = live else {
        unsafe { libc::close(acquire_fd) };
        return;
    };
    let r = reclaim_unsent_acquire(live.take_acquire(), acquire_fd);
    // The unsent fence is valid. A newer pending fence, if any, takes precedence.
    live.pending_acquire = Some(unsafe { OwnedFd::from_raw_fd(r.keep) });
    if let Some(fd) = r.close {
        unsafe { libc::close(fd) };
    }
}

/// A JSON present did not reach setBuffer: owe the buffer back to the guest (with any
/// fence still stashed for it) so its ring does not shrink.
fn return_failed_present(buffer_id: u32) {
    let mut g = guard();
    if let Some(state) = g.as_mut() {
        state.logical.note_present_failed(buffer_id);
    }
}

/// Publish only while the guest session lock protects the matching Surface.
/// Workers retain the generation together with the native window reference.
pub fn note_present_window(window: *mut c_void, generation: u64) {
    if window.is_null() {
        return;
    }
    let prev = {
        let mut slot = LAST_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let target = WindowTarget {
            ptr: window,
            generation,
        };
        if slot.as_ref().is_some_and(|w| w.target == target) {
            return;
        }
        let next = unsafe { RetainedWindow::acquire(target) };
        adaptive_scanout::reset();
        slot.replace(next)
    };
    WINDOW_ATTACHED.notify_all();
    drop(prev);
}

/// Keep a detached producer from spinning without holding the pool during
/// reattachment. The submission rechecks the generation after frame pacing.
pub(crate) fn wait_for_window(timeout: std::time::Duration) {
    let slot = LAST_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        drop(WINDOW_ATTACHED.wait_timeout_while(slot, timeout, |s| s.is_none()));
    }
}

pub(super) fn present_window() -> Option<WindowTarget> {
    LAST_WINDOW
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|window| window.target)
}

fn acquire_present_window() -> Option<RetainedWindow> {
    LAST_WINDOW
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Forget the window when the session's Surface goes away, so JSON present cannot
/// setBuffer onto a released ANativeWindow.
pub fn clear_present_window() {
    let prev = LAST_WINDOW.lock().unwrap_or_else(|e| e.into_inner()).take();
    adaptive_scanout::reset();
    drop(prev);
}

pub enum HostOriginPresent {
    Posted((u32, u32)),
    /// The socket owns presentation or the target retired. Do not submit or count a second frame.
    Skipped,
    Fallback,
}

pub(crate) fn owns_scanout(dmabuf: &Dmabuf) -> bool {
    guard()
        .as_mut()
        .is_some_and(|state| matches!(state.returned_slot(dmabuf), Ok(Some(_))))
}

/// Present the original AHB when a Wayland client returns a plane we exported.
///
/// # Safety
/// The caller retains the native window for the duration of this call.
pub unsafe fn present_if_host_origin(
    window: *mut c_void,
    generation: u64,
    dmabuf: &Dmabuf,
    read: &crate::server::FrameRead,
) -> HostOriginPresent {
    use HostOriginPresent::{Fallback, Posted, Skipped};

    let mut g = guard();
    let Some(state) = g.as_mut() else {
        return Fallback;
    };
    let index = match state.returned_slot(dmabuf) {
        Ok(Some(index)) => index,
        Ok(None) => return Fallback,
        Err(_) => return Skipped,
    };
    if crate::host_export_server::skip_double_present(
        crate::host_export_server::socket_session_active(),
        true,
    ) {
        return Skipped;
    }
    let live = &mut state.live[index];
    let buffer_id = live.buffer_id;
    let (width, height) = (dmabuf.width(), dmabuf.height());
    let ahb_guard = unsafe { state.fns.retain(live.ahb.as_ptr()) };
    let acquire = live.take_acquire();
    let _ = state.logical.note_commit(buffer_id);
    drop(g);
    match unsafe {
        guest_ahb_scanout::present_owned_ahb(
            WindowTarget {
                ptr: window,
                generation,
            },
            ahb_guard.as_ptr(),
            width,
            height,
            acquire,
            SlotOwner::Wayland {
                read,
                export: Some(buffer_id),
            },
            None,
        )
    } {
        Ok(size) => Posted(size),
        Err(unsent) => {
            reclaim_unsent_acquire_for(buffer_id, unsent.acquire_fd);
            if let Some(state) = guard().as_mut() {
                state.logical.note_release(buffer_id);
            }
            match unsent.error {
                ScanoutError::Retired => Skipped,
                ScanoutError::Failed(error) => {
                    present_log::warn(&format!(
                        "lunet-present: host-export setBuffer failed buffer_id={buffer_id}: {error}"
                    ));
                    Fallback
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum HostExportSubmission {
    Posted(u32, u32, u64),
    QueuedForFrameGen,
    QueuedForCopy,
    Detached,
}

impl HostExportSubmission {
    pub(crate) fn log_label(self) -> &'static str {
        match self {
            Self::Posted(..) => "setBuffer ok",
            Self::QueuedForFrameGen => "queued for framegen",
            Self::QueuedForCopy => "queued for adaptive copy",
            Self::Detached => "detached",
        }
    }
}

/// JSON `present` posts the pooled AHB or hands it to the Vulkan worker.
pub(crate) unsafe fn present_by_buffer_id(
    buffer_id: u32,
    producer_copy: lunet_pc_runtime::host_export_swapchain::FrameCopy,
    transfers: &crate::frame_transfer::TransferTracker,
) -> Result<HostExportSubmission, String> {
    let Some(window_guard) = acquire_present_window() else {
        return_failed_present(buffer_id);
        return Ok(HostExportSubmission::Detached);
    };
    let mut g = guard();
    let state = g.as_mut().ok_or_else(|| "host-export pool empty".to_string())?;
    let slot = state
        .logical
        .lookup_by_buffer_id(buffer_id)
        .ok_or_else(|| format!("unknown buffer_id {buffer_id}"))?;
    let width = slot.image.width;
    let height = slot.image.height;
    let ahb_fns = state.fns;
    let live = state
        .live
        .iter_mut()
        .find(|s| s.buffer_id == buffer_id)
        .ok_or_else(|| format!("no live AHB for buffer_id {buffer_id}"))?;
    let ahb_guard = unsafe { ahb_fns.retain(live.ahb.as_ptr()) };
    let acquire = live.take_acquire();
    let _ = state.logical.note_commit(buffer_id);
    let pressure = state.logical.free_slots() == 0;
    drop(g);
    let panel = crate::framegen_policy::display_max_hz();
    let hz = crate::host_export_server::fps_limit().unwrap_or(panel).min(panel);
    let route = adaptive_scanout::choose(
        adaptive_scanout::Config { extent: (width, height), hz },
        producer_copy,
        pressure,
    );
    route.dispatch(
        acquire,
        |work, fd| {
            unsafe {
                super::framegen::try_submit_guest_frame(
                    &window_guard,
                    ahb_fns,
                    ahb_guard.as_ptr(),
                    width,
                    height,
                    fd,
                    buffer_id,
                    producer_copy,
                    transfers,
                    work,
                )
            }?;
            Ok(match work {
                Work::Interpolate => HostExportSubmission::QueuedForFrameGen,
                Work::Copy(_) => HostExportSubmission::QueuedForCopy,
            })
        },
        |sample, fd| match unsafe {
            guest_ahb_scanout::present_owned_ahb(
                window_guard.target,
                ahb_guard.as_ptr(),
                width,
                height,
                fd,
                SlotOwner::Guest(buffer_id),
                sample,
            )
        } {
            Ok((w, h)) => Ok(HostExportSubmission::Posted(
                w,
                h,
                window_guard.target.generation,
            )),
            Err(unsent) => {
                reclaim_unsent_acquire_for(buffer_id, unsent.acquire_fd);
                return_failed_present(buffer_id);
                match unsent.error {
                    ScanoutError::Retired => Ok(HostExportSubmission::Detached),
                    ScanoutError::Failed(error) => Err(error),
                }
            }
        },
    )
}

pub fn shutdown() {
    super::framegen::reset_session();
    let old = {
        let mut pool = guard();
        guest_ahb_scanout::retire_composer_releases(NEXT_BUFFER_ID.load(Ordering::SeqCst));
        pool.take()
    };
    drop(old);
}

/// Run on a device with the matching Gralloc helper beside the test executable.
/// No Android Surface, player library or system display is used.
#[cfg(test)]
#[test]
#[ignore = "requires Android hardware buffer allocation and Gralloc plane metadata"]
fn exported_planes_survive_pool_resize() {
    use smithay::reexports::rustix::io::{FdFlags, fcntl_getfd};

    let exe = std::env::current_exe().unwrap();
    super::gralloc_helper::set_native_library_dir(exe.parent().unwrap().to_owned());
    let allocate = |width, height, count| {
        unsafe { ensure_window_pool_with_count(width, height, count) }.expect("allocate AHB pool")
    };
    let ids = allocate(1280, 720, 4);
    assert_eq!(ids.len(), 4);
    let (image, plane) = export_buffer(ids[0]).unwrap();
    assert_eq!((image.width, image.height), (1280, 720));
    assert!(image.reserved_layout_ok());
    use smithay::backend::allocator::{Fourcc, Modifier, dmabuf::DmabufFlags};
    let code = Fourcc::try_from(image.drm_fourcc).unwrap();
    let stride = u32::try_from(image.planes[0].stride).unwrap();
    let submitted = |fd, modifier, pitch| {
        let mut builder = Dmabuf::builder(
            (1280, 720),
            code,
            Modifier::from(modifier),
            DmabufFlags::empty(),
        );
        assert!(builder.add_plane(fd, 0, 0, pitch));
        builder.build().unwrap()
    };
    let matching = submitted(plane.try_clone().unwrap(), image.modifier, stride);
    assert!(owns_scanout(&matching));
    assert!(owns_scanout(&matching.clone()));
    assert!(!owns_scanout(&submitted(
        plane.try_clone().unwrap(),
        image.modifier,
        stride + 4
    )));
    assert!(!owns_scanout(&submitted(
        plane.try_clone().unwrap(),
        image.modifier ^ 1,
        stride
    )));
    assert!(!owns_scanout(&submitted(
        std::fs::File::open("/dev/null").unwrap().into(),
        image.modifier,
        stride
    )));
    let identity = identity_of_fd(plane.as_raw_fd()).unwrap();
    assert!(fcntl_getfd(&plane).unwrap().contains(FdFlags::CLOEXEC));
    let (second, other_fd) = export_buffer(ids[0]).unwrap();
    assert_eq!(image, second);
    assert_ne!(plane.as_raw_fd(), other_fd.as_raw_fd());
    assert_eq!(identity_of_fd(other_fd.as_raw_fd()), Some(identity));
    let (_, different) = export_buffer(ids[1]).unwrap();
    assert_ne!(identity_of_fd(different.as_raw_fd()).unwrap(), identity);
    println!(
        "AHB {}x{} fourcc={:#010x} modifier={:#018x} planes={} bytes={}",
        image.width,
        image.height,
        image.drm_fourcc,
        image.modifier,
        image.planes.len(),
        image.alloc_size
    );

    unsafe { ensure_window_pool(1280, 720) }.unwrap();
    assert!(
        export_buffer(ids[3]).is_some(),
        "prewarm must not shrink a live ring"
    );
    assert_eq!(allocate(1280, 720, 3), ids[..3]);
    assert!(export_buffer(ids[3]).is_none());
    let resized = allocate(640, 360, 3);
    assert!(!owns_scanout(&matching));
    assert!(ids.iter().all(|&id| export_buffer(id).is_none()));
    let (new_image, _) = export_buffer(resized[0]).unwrap();
    assert_eq!((new_image.width, new_image.height), (640, 360));
    shutdown();
    assert!(resized.iter().all(|&id| export_buffer(id).is_none()));
    assert_eq!(identity_of_fd(plane.as_raw_fd()), Some(identity));
}

/// Exercise the real allocator, including reuse of a padded allocation for
/// a different visible height. No Surface or game process is needed.
#[cfg(test)]
#[test]
#[ignore = "requires Android hardware buffer allocation and Gralloc plane metadata"]
fn exported_linear_pool_covers_last_gpu_tile() {
    use lunet_pc_runtime::present_transfer::DRM_FORMAT_MOD_LINEAR;

    let exe = std::env::current_exe().unwrap();
    super::gralloc_helper::set_native_library_dir(exe.parent().unwrap().to_owned());
    for (height, rows) in [(698, 700), (700, 700), (697, 700), (699, 700), (720, 720)] {
        let ids = unsafe { ensure_window_pool_with_count(1280, height, 5) }.unwrap();
        assert_eq!(ids.len(), 5);
        for id in ids {
            let (image, _fd) = export_buffer(id).unwrap();
            assert_eq!((image.width, image.height), (1280, height));
            if image.modifier == DRM_FORMAT_MOD_LINEAR {
                let required = image.planes[0].stride * rows;
                println!("id={id} 1280x{height} required={required} actual={}", image.alloc_size);
                assert!(image.alloc_size >= required);
            }
        }
    }
    shutdown();
}

/// Exercise the production C bridge and Rust listener with a detached Surface.
#[cfg(test)]
#[test]
#[ignore = "requires Gralloc and the NDK build of test_hexp_client beside this executable"]
fn native_client_recycles_windowless_pool() {
    use crate::host_export_server::start_if_enabled_with_env;
    use std::process::Command;

    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    super::gralloc_helper::set_native_library_dir(dir.to_owned());
    let socket = dir.join(format!("pool-{}.sock", std::process::id()));
    assert!(!socket.try_exists().unwrap());
    let server = start_if_enabled_with_env(&socket, Some("1")).unwrap();
    let result = Command::new(dir.join("test_hexp_client"))
        .arg(&socket)
        .status()
        .unwrap();
    let stats = server.transfers.snapshot();
    // Half-open connections send nothing. Stopping the listener must wake all
    // readers without a synthetic connection or a client request.
    let mut idle = [(); 2].map(|_| std::os::unix::net::UnixStream::connect(&socket).unwrap());
    let started = std::time::Instant::now();
    drop(server);
    eprintln!(
        "Host Export stopped with idle connections in {:?}",
        started.elapsed()
    );
    for peer in &mut idle {
        use std::io::Read;
        let closed = peer.read(&mut [0]);
        assert!(
            matches!(closed, Ok(0))
                || closed.is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset)
        );
    }
    assert!(result.success(), "C bridge failed: {result}");
    assert_eq!(stats.total(), 0, "no frame can be posted without a Surface");
    assert_eq!(stats.synth, 0);
}
