//! Compositor present boundary for guest sessions: runs on the compositor's present thread,
//! posts the newest frame to the Android Surface and reports the display refresh period.
//!
//! Refresh comes from `AChoreographer_registerRefreshRateCallback` (API 30), resolved at run
//! time so older devices still run with an unknown refresh. The callback is dispatched by this
//! thread's own `ALooper`, polled without blocking before every present. Frame done is sent on
//! present completion (`ANativeWindow_unlockAndPost` / GPU queue present returned), not on
//! scan-out: the NDK has no per-buffer present fence for CPU-locked windows.
//!
//! GPU import tries EGL then Vulkan unless the session requests Vulkan first.
//! A failed import falls back to mapping linear dma-bufs on the present thread.

use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lunet_pc_runtime::compositor::PresentCaps;
use lunet_pc_runtime::present_transfer::{
    FrameSource, PresentTransfer, SharedNoCopySticky, route_present,
};
use lunet_wl_compositor::server::{
    FramePresenter, PresentFrame, PresentOutcome, PresentPathTag, ShmFrame, dmabuf_frame,
    import_contract,
};

use super::{Frontend, Shared};
use crate::android_last_present::{self, CacheWrite};
use crate::android_wine_present::FrameView;

#[cfg(target_os = "android")]
use lunet_wl_compositor::android::{egl_present::EglGpuPresenter, vk_present::VkGpuPresenter};

#[cfg(target_os = "android")]
fn present_log(msg: &str) {
    lunet_wl_compositor::android::log::info(msg);
}

#[cfg(not(target_os = "android"))]
fn present_log(msg: &str) {
    eprintln!("{msg}");
}

// A counter is recorded on every post. Avoid formatting and submitting a
// logcat message for every frame on high-refresh displays.
fn sample_path_log(n: u64) -> bool {
    n <= 3 || n.is_multiple_of(300)
}

/// Pace commits while the Surface is detached.
const DETACHED_BACKOFF: Duration = Duration::from_millis(16);

static COPY_PATH_SHARED_NO_COPY: AtomicU64 = AtomicU64::new(0);
static COPY_PATH_GPU_IMPORT_BLIT: AtomicU64 = AtomicU64::new(0);
static COPY_PATH_CPU_MAP: AtomicU64 = AtomicU64::new(0);

enum GpuBackend {
    Unprobed,
    #[cfg(target_os = "android")]
    Vulkan(VkGpuPresenter),
    #[cfg(target_os = "android")]
    Egl(EglGpuPresenter),
    Disabled,
}

pub(super) struct GuestPresenter {
    shared: Arc<Shared>,
    frontend: Frontend,
    // Packed linear dma-buf rows stay on this thread, separate from the SHM pool.
    dmabuf_spare: Vec<u8>,
    last_cpu: Option<android_last_present::CachedCpuFrame>,
    refresh: Option<Choreographer>,
    tried_refresh: bool,
    gpu: GpuBackend,
    import_failure: SharedNoCopySticky,
    scanout_generation: Option<u64>,
    /// Both an active swapchain and a failed backend probe belong to one Surface.
    generation: u64,
}

/// Android sets the environment before starting a session. Surface replay
/// and the present thread must always agree on the window's producer.
pub(super) struct PresentOptions {
    pub(super) shm_gpu: bool,
    swap_cpu_frame: bool,
    #[cfg(target_os = "android")]
    direct_fixture: bool,
    #[cfg(target_os = "android")]
    import_dmabuf: bool,
}

impl PresentOptions {
    pub(super) fn from_env() -> Self {
        use crate::overlay_blit::enabled_by_default;
        #[cfg(target_os = "android")]
        let direct_fixture = lunet_wl_compositor::android::ahb_direct_layer::enabled();
        Self {
            #[cfg(target_os = "android")]
            shm_gpu: !direct_fixture && enabled_by_default("LUNET_SHM_GPU_PRESENT"),
            #[cfg(not(target_os = "android"))]
            shm_gpu: false,
            swap_cpu_frame: enabled_by_default("LUNET_CPU_LASTFRAME_OWNED"),
            #[cfg(target_os = "android")]
            direct_fixture,
            #[cfg(target_os = "android")]
            import_dmabuf: lunet_wl_compositor::vk_dmabuf_gpu_import::vk_dmabuf_gpu_import_enabled(
            ),
        }
    }
}

impl GuestPresenter {
    pub(super) fn new(shared: Arc<Shared>, frontend: Frontend) -> Self {
        Self {
            shared,
            frontend,
            dmabuf_spare: Vec::new(),
            refresh: None,
            tried_refresh: false,
            gpu: GpuBackend::Unprobed,
            import_failure: SharedNoCopySticky::new(),
            scanout_generation: None,
            generation: 0,
            last_cpu: None,
        }
    }

    fn retire_scanout(&mut self) {
        #[cfg(target_os = "android")]
        if let Some(generation) = self.scanout_generation
            && lunet_wl_compositor::android::guest_ahb_scanout::retire_wayland(generation)
        {
            self.scanout_generation = None;
        }
    }

    fn bind_surface(&mut self, generation: u64) {
        if generation != self.generation {
            self.retire_scanout();
            self.gpu = GpuBackend::Unprobed;
            self.import_failure.reset();
            self.generation = generation;
        }
    }

    fn surface_changed(&self) -> bool {
        self.shared.surface_generation.load(Ordering::Acquire) != self.generation
    }

    fn refresh(&mut self) -> Option<Duration> {
        if !self.tried_refresh {
            // First present: this is the present thread, which owns the looper.
            self.tried_refresh = true;
            self.refresh = Choreographer::register();
        }
        self.refresh.as_ref().and_then(Choreographer::period)
    }

    #[cfg(target_os = "android")]
    fn ensure_gpu(&mut self, window_ptr: *mut c_void) {
        if !matches!(self.gpu, GpuBackend::Unprobed) {
            return;
        }
        // Choose the GPU API before a CPU lock connects this window to the BufferQueue.
        lunet_wl_compositor::android::vk_import_probe::log_host_vk_import_caps();
        let vulkan_first = self.shared.present.import_dmabuf;
        for vulkan in [vulkan_first, !vulkan_first] {
            let name = if vulkan { "vulkan" } else { "egl" };
            // SAFETY: the current Surface is retained throughout initialization.
            let result = if vulkan {
                unsafe { VkGpuPresenter::try_new(window_ptr, vulkan_first) }.map(GpuBackend::Vulkan)
            } else {
                unsafe { EglGpuPresenter::try_new(window_ptr) }.map(GpuBackend::Egl)
            };
            match result {
                Ok(backend) => {
                    self.gpu = backend;
                    let why = self.gpu_probe_why();
                    let copy = match why {
                        "ahb-import-cfh" | "ahb-alloc-gpu" | "dmabuf-egl" | "dmabuf-vk" => "gpu",
                        _ => "cpu",
                    };
                    present_log(&format!(
                        "lunet-present: backend={name} ready why={why} copy={copy}"
                    ));
                    return;
                }
                Err(e) => present_log(&format!("lunet-present: backend={name} unavailable: {e}")),
            }
        }
        self.disable_gpu("no GPU backend available");
    }

    #[cfg(not(target_os = "android"))]
    fn ensure_gpu(&mut self, _window_ptr: *mut c_void) {
        self.gpu = GpuBackend::Disabled;
    }

    #[cfg(target_os = "android")]
    fn ensure_gpu_egl_for_shm(&mut self, window_ptr: *mut c_void) {
        if !matches!(self.gpu, GpuBackend::Unprobed) {
            return;
        }
        match unsafe { EglGpuPresenter::try_new(window_ptr) } {
            Ok(egl) => {
                present_log(
                    "lunet-present: SHM GPU path ready backend=egl why=shm-egl (GPU swizzle and scale)",
                );
                self.gpu = GpuBackend::Egl(egl);
            }
            Err(e) => {
                present_log(&format!(
                    "lunet-present: SHM GPU EGL init failed ({e}); fallback A-cpu"
                ));
                self.gpu = GpuBackend::Disabled;
            }
        }
    }

    #[cfg(target_os = "android")]
    fn try_present_shm_gpu(
        &mut self,
        frame: &mut ShmFrame,
        refresh: Option<Duration>,
        cache_frame: bool,
    ) -> Option<PresentOutcome> {
        if !self.shared.present.shm_gpu {
            return None;
        }
        let Ok(slot) = self.shared.window.lock() else {
            return Some(PresentOutcome::Failed(
                "guest window lock poisoned".to_owned(),
            ));
        };
        let Some(window) = slot.as_ref() else {
            drop(slot);
            if !matches!(self.gpu, GpuBackend::Unprobed | GpuBackend::Disabled) {
                self.gpu = GpuBackend::Unprobed;
            }
            std::thread::sleep(DETACHED_BACKOFF);
            return Some(PresentOutcome::Detached);
        };
        if self.surface_changed() {
            return Some(PresentOutcome::Detached);
        }
        // Retain an independent ANativeWindow reference across EGL setup & present so a
        // concurrent `set_surface(None)` on the UI thread cannot free `window_ptr` mid-frame.
        let window_guard = window.clone();
        let window_ptr = window_guard.as_native_ptr();
        drop(slot);

        self.ensure_gpu_egl_for_shm(window_ptr);
        if self.surface_changed() {
            return Some(PresentOutcome::Detached);
        }
        let present_started = Instant::now();
        let gpu_result = match &mut self.gpu {
            GpuBackend::Egl(egl) => unsafe {
                egl.present_shm(
                    &frame.rgba,
                    frame.width,
                    frame.height,
                    frame.swizzle,
                    frame.dirty_y,
                )
            },
            _ => return None,
        };
        match gpu_result {
            Ok(size) => {
                let present_us =
                    u64::try_from(present_started.elapsed().as_micros()).unwrap_or(u64::MAX);
                if cache_frame {
                    Self::cache_presented_frame(&mut self.last_cpu, &self.shared.present, frame);
                }
                Some(PresentOutcome::Shown {
                    window: size,
                    refresh,
                    present_us,
                    path: PresentPathTag::B1Gpu,
                    why: "shm-egl",
                })
            }
            Err(e) => {
                present_log(&format!(
                    "lunet-present: SHM GPU present failed ({e}); fallback A-cpu"
                ));
                // If the Surface was swapped mid-frame, allow re-probing on the new Surface;
                // otherwise disable GPU so we do not thrash EGL on every frame.
                if self.surface_changed() {
                    self.gpu = GpuBackend::Unprobed;
                    return Some(PresentOutcome::Detached);
                }
                self.disable_gpu(&e);
                None
            }
        }
    }

    fn present_packed(
        &mut self,
        frame: &mut ShmFrame,
        refresh: Option<Duration>,
        cache_frame: bool,
    ) -> PresentOutcome {
        #[cfg(target_os = "android")]
        if let Some(outcome) = self.try_present_shm_gpu(frame, refresh, cache_frame) {
            return outcome;
        }
        self.present_cpu(frame, refresh, 0, cache_frame)
    }

    fn present_cpu(
        &mut self,
        frame: &mut ShmFrame,
        refresh: Option<Duration>,
        map_us: u64,
        cache_frame: bool,
    ) -> PresentOutcome {
        // ANativeWindow_lock cannot share the window with an active GPU swapchain.
        // Drop GPU resources but leave Unprobed so a later dma-buf can select a GPU backend.
        if !matches!(self.gpu, GpuBackend::Disabled | GpuBackend::Unprobed) {
            present_log("lunet-present: drop GPU before ANativeWindow_lock");
            self.gpu = GpuBackend::Unprobed;
        }
        let Ok(mut slot) = self.shared.window.lock() else {
            return PresentOutcome::Failed("guest window lock poisoned".to_owned());
        };
        if self.surface_changed() {
            return PresentOutcome::Detached;
        }
        let Some(window) = slot.as_mut() else {
            drop(slot);
            #[cfg(target_os = "android")]
            lunet_wl_compositor::android::ahb_direct_layer::shutdown();
            std::thread::sleep(DETACHED_BACKOFF);
            return PresentOutcome::Detached;
        };
        #[cfg(target_os = "android")]
        if self.shared.present.direct_fixture
            && !lunet_wl_compositor::host_export_server::socket_session_active()
        {
            let window_guard = window.clone();
            let window_ptr = window_guard.as_native_ptr();
            let (w, h) = window_guard.native_size();
            drop(slot);
            return present_ahb_fixture(window_ptr, w, h, refresh);
        }
        let view = FrameView {
            rgba: &frame.rgba,
            width: frame.width,
            height: frame.height,
            swizzle: frame.swizzle,
        };
        let present_started = Instant::now();
        match window.present_frame(Some(view), |_, _, _| {}) {
            Ok(mut sample) => {
                let start = Instant::now();
                let stored = if cache_frame {
                    Self::cache_presented_frame(&mut self.last_cpu, &self.shared.present, frame)
                } else {
                    None
                };
                drop(slot);
                let store_us = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
                sample.dmabuf_map_us = map_us;
                sample.lastframe_store_us = store_us;
                match stored {
                    Some(CacheWrite::Swapped) => {
                        sample.lastframe_owned_used = 1;
                        sample.lastframe_owned_us = store_us;
                    }
                    Some(CacheWrite::Copied) => {
                        sample.lastframe_copy_us = store_us;
                        sample.lastframe_copy_bytes = sample.src_bytes;
                    }
                    None => {}
                }
                lunet_wl_compositor::present_cpu_stats::record_success(sample);
                PresentOutcome::Shown {
                    window: (sample.width, sample.height),
                    refresh,
                    present_us: u64::try_from(present_started.elapsed().as_micros())
                        .unwrap_or(u64::MAX),
                    path: PresentPathTag::ACpu,
                    why: "cpu",
                }
            }
            Err(e) if self.frontend == Frontend::NativeBridge => PresentOutcome::Failed(e),
            Err(e) => {
                lunet_wl_compositor::android::host_ahb_pool::clear_present_window();
                *slot = None;
                self.shared
                    .surface_generation
                    .fetch_add(1, Ordering::AcqRel);
                drop(slot);
                self.shared
                    .set_status(format!("present error, waiting for Surface: {e}"));
                PresentOutcome::Detached
            }
        }
    }

    fn disable_gpu(&mut self, reason: &str) {
        present_log(&format!(
            "lunet-present: GPU disabled ({reason}), using CPU presentation"
        ));
        self.gpu = GpuBackend::Disabled;
    }

    /// After a swap, SHM returns the replaced Vec in the present report.
    /// Mapped dma-buf frames take it back as this presenter's local spare.
    fn cache_presented_frame(
        cache: &mut Option<android_last_present::CachedCpuFrame>,
        options: &PresentOptions,
        frame: &mut ShmFrame,
    ) -> Option<CacheWrite> {
        let stored = android_last_present::store_last_cpu(
            cache,
            frame.width,
            frame.height,
            frame.swizzle,
            &mut frame.rgba,
            options.swap_cpu_frame,
        );
        if stored.is_none() {
            // A larger frame replaced the old picture but exceeds the replay budget.
            android_last_present::clear_last_cpu(cache);
        }
        stored
    }

    fn gpu_presenter_ready(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            matches!(self.gpu, GpuBackend::Vulkan(_) | GpuBackend::Egl(_))
        }
        #[cfg(not(target_os = "android"))]
        {
            false
        }
    }

    fn gpu_probe_why(&self) -> &'static str {
        match &self.gpu {
            #[cfg(target_os = "android")]
            GpuBackend::Vulkan(vk) => vk.why(),
            #[cfg(target_os = "android")]
            GpuBackend::Egl(egl) => egl.why(),
            GpuBackend::Unprobed | GpuBackend::Disabled => "cpu",
        }
    }
}

impl Drop for GuestPresenter {
    fn drop(&mut self) {
        self.shared.present_tid.store(0, Ordering::Release);
        lunet_wl_compositor::android::host_ahb_pool::clear_present_window();
        #[cfg(target_os = "android")]
        {
            lunet_wl_compositor::android::ahb_direct_layer::shutdown();
            lunet_wl_compositor::android::guest_ahb_scanout::shutdown();
            lunet_wl_compositor::android::host_ahb_pool::shutdown();
        }
    }
}

#[cfg(target_os = "android")]
fn present_ahb_fixture(
    window_ptr: *mut c_void,
    win_w: u32,
    win_h: u32,
    refresh: Option<Duration>,
) -> PresentOutcome {
    let present_started = Instant::now();
    match unsafe {
        lunet_wl_compositor::android::ahb_direct_layer::present_test_frame(window_ptr, win_w, win_h)
    } {
        Ok(size) => PresentOutcome::Shown {
            window: size,
            refresh,
            present_us: u64::try_from(present_started.elapsed().as_micros()).unwrap_or(u64::MAX),
            path: PresentPathTag::HostAhbDirect,
            why: "ahb-direct-host-test",
        },
        Err(e) => PresentOutcome::Failed(e),
    }
}

fn present_path_for_gpu_why(why: &'static str) -> PresentPathTag {
    match why {
        "ahb-dmabuf-scanout" => PresentPathTag::SharedNoCopy,
        "ahb-import-cfh" | "ahb-alloc-gpu" | "dmabuf-egl" | "dmabuf-vk" | "ahb-vk" => {
            PresentPathTag::B1Gpu
        }
        "cpu" => PresentPathTag::ACpu,
        _ => PresentPathTag::EglAhbCpu,
    }
}

impl FramePresenter for GuestPresenter {
    fn on_thread_start(&mut self) {
        self.shared
            .present_tid
            .store(super::current_linux_tid(), Ordering::Release);
        #[cfg(target_os = "android")]
        {
            unsafe extern "C" {
                fn setpriority(which: c_int, who: u32, prio: c_int) -> c_int;
            }
            const PRIO_PROCESS: c_int = 0;
            // Keep the dedicated present thread ahead of background CEF helpers (`nice -10`)
            // even on ROMs where ADPF `PerformanceHintManager.createHintSession` returns null.
            unsafe {
                let _ = setpriority(PRIO_PROCESS, 0, -14);
            }
        }
    }

    fn clear_frame(&mut self) {
        self.last_cpu = None;
        self.retire_scanout();
    }

    fn replay_last_frame(&mut self) {
        let Ok(slot) = self.shared.window.lock() else {
            return;
        };
        let generation = self.shared.surface_generation.load(Ordering::Acquire);
        let attached = slot.is_some();
        drop(slot);
        self.bind_surface(generation);
        let Some(cached) = android_last_present::take_replay(&mut self.last_cpu, attached) else {
            return;
        };
        let content =
            android_last_present::sample_nonblack(&cached.rgba, cached.width, cached.height)
                .unwrap_or(false);
        let mut frame = ShmFrame {
            rgba: cached.rgba,
            width: cached.width,
            height: cached.height,
            swizzle: cached.swizzle,
            dirty_y: None,
        };
        let refresh = self.refresh();
        let result = self.present_packed(&mut frame, refresh, false);
        let shown = matches!(result, PresentOutcome::Shown { .. }) && !self.surface_changed();
        if shown {
            self.shared.surface_present.record(generation, content);
        }
        let markers = android_last_present::sample_corners(&frame.rgba, frame.width, frame.height)
            .map(android_last_present::format_corner_samples);
        crate::android_diagnostics::record_application(serde_json::json!({
            "event": "guest_surface_replay",
            "generation": generation,
            "handle": self.shared.session_id,
            "shown": shown,
            "cached_w": frame.width,
            "cached_h": frame.height,
            "cached_bytes": frame.rgba.len(),
            "cached_swizzle": frame.swizzle as u8,
            "markers": markers,
        }));
        self.last_cpu = Some(android_last_present::CachedCpuFrame {
            rgba: frame.rgba,
            ..cached
        });
    }

    fn present(&mut self, frame: &mut PresentFrame) -> PresentOutcome {
        // `present_latency_ms=` start: native has the compositor's frame (launch_status docs).
        let received = Instant::now();
        // Reconnect tokens (`surface_present=` / `content_present=`): credit a shown frame to a
        // Surface generation only when no `set_surface` ran during this present.
        let generation = self.shared.surface_generation.load(Ordering::Acquire);
        self.bind_surface(generation);
        let content = match frame {
            PresentFrame::Cpu(shm)
                if self.shared.surface_present.needs_content_probe(generation) =>
            {
                crate::android_last_present::sample_nonblack(&shm.rgba, shm.width, shm.height)
                    .unwrap_or(false)
            }
            // Already non-black on this Surface, or a GPU frame with no CPU pixels to probe.
            _ => true,
        };
        let outcome = self.present_routed(frame);
        if let PresentOutcome::Shown { path, .. } = &outcome {
            if *path == PresentPathTag::SharedNoCopy {
                self.scanout_generation = Some(generation);
            } else {
                self.retire_scanout();
            }
        }
        if self.surface_changed() {
            return PresentOutcome::Detached;
        }
        if matches!(outcome, PresentOutcome::Shown { .. }) {
            self.shared.surface_present.record(generation, content);
        }
        // `present_latency_ms=` end: the Android Surface submit returned (Shown frames only).
        if let PresentOutcome::Shown { why, .. } = &outcome
            && let Ok(mut latency) = self.shared.present_latency.lock()
        {
            latency.record_route(why, received.elapsed());
        }
        outcome
    }
}

impl GuestPresenter {
    fn present_routed(&mut self, frame: &mut PresentFrame) -> PresentOutcome {
        let refresh = self.refresh();
        match frame {
            PresentFrame::Cpu(shm) => self.present_packed(shm, refresh, true),
            PresentFrame::Dmabuf { buffer: dmabuf, read } => {
                let Ok(slot) = self.shared.window.lock() else {
                    return PresentOutcome::Failed("guest window lock poisoned".to_owned());
                };
                let Some(window) = slot.as_ref() else {
                    drop(slot);
                    #[cfg(target_os = "android")]
                    lunet_wl_compositor::android::ahb_direct_layer::shutdown();
                    #[cfg(target_os = "android")]
                    lunet_wl_compositor::android::guest_ahb_scanout::shutdown();
                    lunet_wl_compositor::android::host_ahb_pool::shutdown();
                    self.import_failure.reset();
                    std::thread::sleep(DETACHED_BACKOFF);
                    return PresentOutcome::Detached;
                };
                // Pair the retained pointer with its generation under the same
                // lock as set_surface, before any pool or driver work can block.
                let generation = self.shared.surface_generation.load(Ordering::Acquire);
                if generation != self.generation {
                    return PresentOutcome::Detached;
                }
                #[cfg(target_os = "android")]
                let _window_guard = window.clone();
                #[cfg(target_os = "android")]
                let window_ptr = _window_guard.as_native_ptr();
                #[cfg(not(target_os = "android"))]
                let window_ptr = std::ptr::null_mut();
                #[cfg(target_os = "android")]
                let (direct_w, direct_h) = _window_guard.native_size();
                drop(slot);
                #[cfg(target_os = "android")]
                {
                    if lunet_wl_compositor::host_export_server::take_clear_sticky() {
                        self.import_failure.reset();
                        lunet_wl_compositor::android::host_ahb_pool::clear_pool_sticky();
                    }
                    // A connected host-export client owns the pool (its pool_request sets size
                    // and count); the pre-warm only runs before any client is there.
                    if !lunet_wl_compositor::host_export_server::socket_session_active()
                        && !lunet_wl_compositor::android::host_ahb_pool::client_holds_pool()
                        && lunet_wl_compositor::android::host_ahb_pool::host_export_pool_should_try(
                        )
                    {
                        if let Err(e) = unsafe {
                            lunet_wl_compositor::android::host_ahb_pool::ensure_window_pool(
                                direct_w, direct_h,
                            )
                        } {
                            present_log(&format!(
                                "lunet-present: host-export pool {direct_w}x{direct_h} not ready: {e:?}; continuing on the existing present path"
                            ));
                        }
                    }
                }
                #[cfg(target_os = "android")]
                if self.shared.present.direct_fixture
                    && !lunet_wl_compositor::host_export_server::socket_session_active()
                {
                    return present_ahb_fixture(window_ptr, direct_w, direct_h, refresh);
                }
                #[cfg(target_os = "android")]
                if self.shared.present.import_dmabuf {
                    let present_started = Instant::now();
                    // Host-origin AHB (complete handle we allocated) is Preferred SharedNoCopy.
                    // This does not go through createFromHandle and is not covered by CFH sticky.
                    use lunet_wl_compositor::android::host_ahb_pool::HostOriginPresent;
                    match unsafe {
                        lunet_wl_compositor::android::host_ahb_pool::present_if_host_origin(
                            window_ptr, generation, dmabuf, read,
                        )
                    } {
                        HostOriginPresent::Skipped => return PresentOutcome::Detached,
                        HostOriginPresent::Fallback => {}
                        HostOriginPresent::Posted(size) => {
                            let present_us = u64::try_from(present_started.elapsed().as_micros())
                                .unwrap_or(u64::MAX);
                            let n = COPY_PATH_SHARED_NO_COPY.fetch_add(1, Ordering::Relaxed) + 1;
                            if sample_path_log(n) {
                                present_log(&format!(
                                    "lunet-present: copy-path=SharedNoCopy n={n} present_us={present_us} window={}x{} transfer=SharedNoCopy why=ahb-host-export-scanout",
                                    size.0, size.1
                                ));
                            }
                            return PresentOutcome::Shown {
                                window: size,
                                refresh,
                                present_us,
                                path: PresentPathTag::SharedNoCopy,
                                why: "ahb-host-export-scanout",
                            };
                        }
                    }
                    if self.import_failure.should_try() {
                        match unsafe {
                            lunet_wl_compositor::android::guest_ahb_scanout::present_guest_dmabuf(
                                window_ptr, generation, dmabuf, read,
                            )
                        } {
                            Ok(Some(size)) => {
                                let present_us =
                                    u64::try_from(present_started.elapsed().as_micros())
                                        .unwrap_or(u64::MAX);
                                let n =
                                    COPY_PATH_SHARED_NO_COPY.fetch_add(1, Ordering::Relaxed) + 1;
                                if sample_path_log(n) {
                                    present_log(&format!(
                                        "lunet-present: copy-path=SharedNoCopy n={n} present_us={present_us} window={}x{} transfer=SharedNoCopy why=ahb-dmabuf-scanout",
                                        size.0, size.1
                                    ));
                                }
                                return PresentOutcome::Shown {
                                    window: size,
                                    refresh,
                                    present_us,
                                    path: PresentPathTag::SharedNoCopy,
                                    why: "ahb-dmabuf-scanout",
                                };
                            }
                            Ok(None) => {}
                            Err(_) if self.surface_changed() => return PresentOutcome::Detached,
                            Err(error) => {
                                present_log(&format!(
                                    "lunet-present: falling back to GPU import for this window ({error})"
                                ));
                                self.import_failure.record_failure(error);
                            }
                        }
                    }
                }
                if self.surface_changed() {
                    return PresentOutcome::Detached;
                }
                // A GPU import failure can immediately route this same buffer to
                // the CPU. Check once before either backend touches its pixels.
                let budget = refresh.unwrap_or(Duration::from_millis(17));
                match lunet_wl_compositor::server::wait_for_writer(dmabuf, budget) {
                    Ok(true) => {}
                    Ok(false) => return PresentOutcome::Skipped,
                    Err(error) => return PresentOutcome::Failed(error.to_string()),
                }
                self.ensure_gpu(window_ptr);
                if self.surface_changed() {
                    return PresentOutcome::Detached;
                }
                let contract = import_contract(dmabuf);
                let why_probe = self.gpu_probe_why();
                let caps = PresentCaps {
                    dmabuf_export: true,
                    ahb_import: self.gpu_presenter_ready(),
                    format_compatible:
                        lunet_pc_runtime::present_transfer::validate_import_contract(&contract)
                            .is_ok(),
                };
                // Existing EGL/VK presenters reject non-LINEAR; do not invent a modifier import.
                let route = route_present(
                    &caps,
                    why_probe,
                    FrameSource::Dmabuf,
                    &contract,
                    /* gpu_imports_modifier */ false,
                );
                if route.used_cpu_fallback
                    && sample_path_log(COPY_PATH_CPU_MAP.load(Ordering::Relaxed) + 1)
                {
                    present_log(&format!(
                        "lunet-present: route A-cpu fallback transfer={:?} why_probe={why_probe} modifier={} fourcc={}",
                        route.transfer, contract.modifier, contract.fourcc
                    ));
                }

                let present_started = Instant::now();
                #[cfg(target_os = "android")]
                if !route.used_cpu_fallback {
                    let gpu_result = match &mut self.gpu {
                        GpuBackend::Vulkan(vk) => match unsafe { vk.present_dmabuf(dmabuf, read, budget) } {
                            Ok(None) => return PresentOutcome::Skipped,
                            Ok(Some(size)) => Ok(size),
                            Err(e) => Err(e),
                        },
                        GpuBackend::Egl(egl) => unsafe { egl.present_dmabuf(dmabuf, read) },
                        GpuBackend::Unprobed | GpuBackend::Disabled => Err("gpu disabled".into()),
                    };
                    if self.surface_changed() {
                        return PresentOutcome::Detached;
                    }
                    if let Ok(size) = gpu_result {
                        android_last_present::clear_last_cpu(&mut self.last_cpu);
                        let why = match &self.gpu {
                            GpuBackend::Vulkan(vk) => vk.why(),
                            GpuBackend::Egl(egl) => egl.why(),
                            _ => "cpu",
                        };
                        if route.transfer == PresentTransfer::SharedNoCopy {
                            present_log(
                                "lunet-present: refusing SharedNoCopy claim; presenter is a GPU or CPU copy",
                            );
                        }
                        let present_us = u64::try_from(present_started.elapsed().as_micros())
                            .unwrap_or(u64::MAX);
                        if why == "dmabuf-vk" {
                            let n = COPY_PATH_GPU_IMPORT_BLIT.fetch_add(1, Ordering::Relaxed) + 1;
                            if sample_path_log(n) {
                                present_log(&format!(
                                    "lunet-present: copy-path=GpuImportBlit n={n} present_us={present_us} window={}x{} transfer=GpuBlitImport why=dmabuf-vk (not SharedNoCopy)",
                                    size.0, size.1
                                ));
                            }
                        }
                        return PresentOutcome::Shown {
                            window: size,
                            refresh,
                            present_us,
                            path: present_path_for_gpu_why(why),
                            why,
                        };
                    }
                    if let Err(e) = gpu_result {
                        present_log(&format!(
                            "lunet-present: GPU presenter failed ({e}); switching to CPU presentation"
                        ));
                        // Drop GPU resources before ANativeWindow_lock.
                        if !matches!(self.gpu, GpuBackend::Disabled | GpuBackend::Unprobed) {
                            self.disable_gpu(&e);
                        }
                    }
                }
                #[cfg(not(target_os = "android"))]
                {
                    let _ = (window_ptr, present_started, route);
                    self.gpu = GpuBackend::Disabled;
                }

                // A-cpu fallback: CPU-read dmabuf then lock/blit.
                let t_map = Instant::now();
                match dmabuf_frame(dmabuf, std::mem::take(&mut self.dmabuf_spare)) {
                    Ok(mut shm) => {
                        let map_us = u64::try_from(t_map.elapsed().as_micros()).unwrap_or(u64::MAX);
                        let out = self.present_cpu(&mut shm, refresh, map_us, true);
                        self.dmabuf_spare = shm.rgba;
                        if let PresentOutcome::Shown {
                            present_us, window, ..
                        } = &out
                        {
                            let n = COPY_PATH_CPU_MAP.fetch_add(1, Ordering::Relaxed) + 1;
                            if sample_path_log(n) {
                                present_log(&format!(
                                    "lunet-present: copy-path=DmabufCpuMapCopy n={n} present_us={present_us} window={}x{} transfer=DmabufCpuMapCopy",
                                    window.0, window.1
                                ));
                            }
                        }
                        out
                    }
                    Err(e) => {
                        present_log(&format!("lunet-present: A-cpu dmabuf fallback failed: {e}"));
                        // Detach rather than hard-fail for PlaySession; NativeBridge still fails.
                        if self.frontend == Frontend::NativeBridge {
                            PresentOutcome::Failed(e)
                        } else {
                            PresentOutcome::Detached
                        }
                    }
                }
            }
        }
    }
}

type RefreshCallback = unsafe extern "C" fn(vsync_period_ns: i64, data: *mut c_void);

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Display refresh period from the Choreographer, updated on refresh-rate changes.
struct Choreographer {
    period_ns: Arc<AtomicI64>,
    choreographer: *mut c_void,
    unregister: unsafe extern "C" fn(*mut c_void, RefreshCallback, *mut c_void),
    poll_once: unsafe extern "C" fn(c_int, *mut c_int, *mut c_int, *mut *mut c_void) -> c_int,
}

// SAFETY: created, polled and dropped on the present thread only (the presenter never leaves it
// after its first present); `Send` is needed because the presenter is moved into that thread.
unsafe impl Send for Choreographer {}

unsafe extern "C" fn on_refresh(vsync_period_ns: i64, data: *mut c_void) {
    // SAFETY: `data` is the `AtomicI64` kept alive by `Choreographer` until it unregisters.
    let period = unsafe { &*data.cast::<AtomicI64>() };
    period.store(vsync_period_ns, Ordering::Relaxed);
}

impl Choreographer {
    fn register() -> Option<Self> {
        // SAFETY: dlopen/dlsym with NUL-terminated names; symbols are cast to their NDK
        // signatures (choreographer.h, looper.h).
        unsafe {
            let lib = dlopen(c"libandroid.so".as_ptr(), 0x1 /* RTLD_LAZY */);
            if lib.is_null() {
                return None;
            }
            let sym = |name: &std::ffi::CStr| {
                let p = dlsym(lib, name.as_ptr());
                (!p.is_null()).then_some(p)
            };
            let prepare: unsafe extern "C" fn(c_int) -> *mut c_void =
                std::mem::transmute(sym(c"ALooper_prepare")?);
            let poll_once = std::mem::transmute(sym(c"ALooper_pollOnce")?);
            let get_instance: unsafe extern "C" fn() -> *mut c_void =
                std::mem::transmute(sym(c"AChoreographer_getInstance")?);
            let register: unsafe extern "C" fn(*mut c_void, RefreshCallback, *mut c_void) =
                std::mem::transmute(sym(c"AChoreographer_registerRefreshRateCallback")?);
            let unregister =
                std::mem::transmute(sym(c"AChoreographer_unregisterRefreshRateCallback")?);
            prepare(0);
            let choreographer = get_instance();
            if choreographer.is_null() {
                return None;
            }
            let period_ns = Arc::new(AtomicI64::new(0));
            register(
                choreographer,
                on_refresh,
                Arc::as_ptr(&period_ns).cast_mut().cast(),
            );
            let this = Self {
                period_ns,
                choreographer,
                unregister,
                poll_once,
            };
            // Registration delivers the current rate through the looper.
            this.dispatch();
            Some(this)
        }
    }

    fn dispatch(&self) {
        // SAFETY: non-blocking poll of this thread's looper (prepared in `register`).
        unsafe {
            (self.poll_once)(
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
    }

    fn period(&self) -> Option<Duration> {
        self.dispatch();
        let ns = self.period_ns.load(Ordering::Relaxed);
        (ns > 0).then(|| Duration::from_nanos(ns as u64))
    }
}

impl Drop for Choreographer {
    fn drop(&mut self) {
        // SAFETY: same choreographer, callback and data pointer as registered.
        unsafe {
            (self.unregister)(
                self.choreographer,
                on_refresh,
                Arc::as_ptr(&self.period_ns).cast_mut().cast(),
            )
        };
    }
}
