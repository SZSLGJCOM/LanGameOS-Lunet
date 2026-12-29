//! smithay protocol server: one display, the globals a Mesa/Xwayland-free guest needs, and the
//! list of committed toplevels the presenter consumes.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static INPUT_LOG_COUNT: AtomicU32 = AtomicU32::new(0);
static FOCUS_LOG_COUNT: AtomicU32 = AtomicU32::new(0);

const MIN_PRIMARY_TOPLEVEL_WIDTH: i32 = 200;
const MIN_PRIMARY_TOPLEVEL_HEIGHT: i32 = 150;

use crate::guest_output::{
    guest_output_from_env, map_host_to_guest, parse_render_scale, scaled_size, GUEST_RENDER_SCALE_ENV,
    PointerMotion,
};
use crate::shm_damage::ShmTransparency;

use smithay::delegate_compositor;
use smithay::delegate_dmabuf;
use smithay::delegate_presentation;
use smithay::delegate_seat;
use smithay::delegate_shm;
use smithay::delegate_output;
use smithay::delegate_viewporter;
use smithay::delegate_xdg_shell;
use smithay::delegate_pointer_constraints;
use smithay::delegate_relative_pointer;
use smithay::backend::input::{Axis, AxisSource, ButtonState, KeyState};
use smithay::backend::renderer::utils::{
    Buffer as SurfaceBuffer, CommitCounter, RendererSurfaceStateUserData, on_commit_buffer_handler,
};
use smithay::input::keyboard::{FilterResult, Keycode, XkbConfig};
use smithay::input::pointer::{AxisFrame, ButtonEvent, CursorImageStatus, MotionEvent, RelativeMotionEvent};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason, ObjectId};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Display, ListeningSocket, Resource};
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::backend::allocator::Buffer as _;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::wayland::dmabuf::{
    DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier, get_dmabuf,
};
use smithay::utils::{SERIAL_COUNTER, Serial};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes, TraversalAction,
    get_children, get_parent, is_sync_subsurface, with_states, with_surface_tree_downward,
};
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
};
use smithay::wayland::shm::{BufferData, ShmHandler, ShmState, with_buffer_contents};
use smithay::output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel};
use smithay::wayland::output::{OutputHandler, OutputManagerState};
use smithay::wayland::viewporter::ViewporterState;
use smithay::input::pointer::PointerHandle;
use smithay::utils::{Logical, Point};
use smithay::wayland::pointer_constraints::{
    PointerConstraint, PointerConstraintsHandler, PointerConstraintsState, with_pointer_constraint,
};
use smithay::wayland::relative_pointer::RelativePointerManagerState;

/// Scroll distance of one wheel detent in surface pixels (the libinput convention).
const WHEEL_STEP_PIXELS: f64 = 15.0;

use crate::socket::SocketPlan;
pub use lunet_pc_runtime::present_transfer::PixelSwizzle;
use lunet_pc_runtime::present_transfer::pack_pixel_rows;

mod dmabuf;
#[cfg(target_os = "android")]
pub(crate) use dmabuf::{fourcc_raw, read_linear_plane};
pub use dmabuf::{dmabuf_frame, import_contract, wait_for_writer};
mod buffer_lease;
mod pacing;
mod present_thread;
mod present_pipe;
mod presentation;
mod wake;
pub use wake::CompositorWake;

use buffer_lease::BufferLeases;
pub use buffer_lease::{FrameRead, ScanoutRead};
use pacing::Pacer;
use presentation::Presentation;
pub use presentation::ScanoutPresentation;
use present_thread::{PresentReport, PresentThread};
pub use present_thread::{FramePresenter, PresentOutcome};
// PresentFrame / PresentPathTag are defined in this module.
use smithay::reexports::wayland_server::protocol::wl_callback::WlCallback;
use smithay::wayland::presentation::PresentationFeedbackCallback;

/// Per-client protocol state.
#[derive(Default)]
pub struct ClientState {
    compositor: CompositorClientState,
    /// `pid=<n> comm=<name>` of the connecting process (SO_PEERCRED + /proc), so a disconnect
    /// names which guest program it was; `peer=unknown` when the credentials are unavailable.
    peer: String,
    /// Peer PID from `SO_PEERCRED` when available, used to identify the active host-export owner.
    peer_pid: Option<i32>,
    connected: Option<Instant>,
}

impl ClientState {
    fn for_peer(stream: &std::os::unix::net::UnixStream) -> Self {
        let (peer, peer_pid) = match smithay::reexports::rustix::net::sockopt::socket_peercred(stream) {
            Ok(cred) => {
                let pid = cred.pid.as_raw_nonzero().get();
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
                    .map(|c| c.trim().to_owned())
                    .unwrap_or_default();
                let comm = if comm.is_empty() { "?".to_owned() } else { comm };
                (format!("pid={pid} comm={comm}"), Some(pid))
            }
            Err(_) => ("peer=unknown".to_owned(), None),
        };
        Self {
            compositor: CompositorClientState::default(),
            peer,
            peer_pid,
            connected: Some(Instant::now()),
        }
    }

    /// Disconnect detail: the historical `"{id:?}: {reason:?}"` prefix, then who and how long.
    fn disconnect_detail(&self, client_id: &ClientId, reason: &DisconnectReason) -> String {
        let peer = if self.peer.is_empty() { "peer=unknown" } else { self.peer.as_str() };
        let alive_ms = self.connected.map_or(0, |t| t.elapsed().as_millis());
        format!("{client_id:?}: {reason:?} {peer} alive_ms={alive_ms}")
    }
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, client_id: ClientId, reason: DisconnectReason) {
        let detail = self.disconnect_detail(&client_id, &reason);
        eprintln!("lunet-wl: client disconnected: {detail}");
        if let Ok(mut pending) = DISCONNECTS.lock()
            && pending.len() < MAX_PENDING_DISCONNECTS
        {
            pending.push(detail);
        }
    }
}

/// Client disconnects not yet handed to the embedding app's log (bounded; extras are dropped).
static DISCONNECTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
const MAX_PENDING_DISCONNECTS: usize = 32;

/// Drain the client disconnects (client id and reason) recorded since the last call.
pub fn take_disconnects() -> Vec<String> {
    DISCONNECTS.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default()
}

struct PendingSurface {
    root: ObjectId,
    surface: WlSurface,
    handoff: u64,
    redraw: bool,
}

struct SubmittedFrame {
    id: pacing::FrameId,
    copy_started: Duration,
    handoff: u64,
    redraw: bool,
}

/// Shared history length for the HUD graph and presentation percentiles.
pub const FRAME_WINDOW_LEN: usize = 240;

/// Compositor state handed to every protocol handler.
pub struct LunetCompositor {
    compositor: CompositorState,
    shm: ShmState,
    dmabuf: DmabufState,
    _dmabuf_global: DmabufGlobal,
    presentation: Presentation,
    /// `wp_viewporter`: required by Wine's winewayland.drv (it refuses to start without it).
    _viewporter: ViewporterState,
    /// `wl_output` + `zxdg_output_manager_v1`: without an output Wine cannot read a display
    /// configuration and sizes windows from garbage (observed 7274708x7274611 rects).
    _output_manager: OutputManagerState,
    /// `zwp_relative_pointer_manager_v1` + `zwp_pointer_constraints_v1`: gamescope's nested
    /// Wayland backend binds both and refuses to start without them ("Couldn't create Wayland
    /// objects"). Constraints are accepted but never activated (see the handler below).
    _relative_pointer: RelativePointerManagerState,
    _pointer_constraints: PointerConstraintsState,
    output: Output,
    xdg: XdgShellState,
    seat_state: SeatState<Self>,
    seat: Seat<Self>,
    cursor_hidden: bool,
    toplevels: Vec<ToplevelSurface>,
    last_committed_toplevel: Option<WlSurface>,
    commits: u64,
    started: Duration,
    output_size: Option<(i32, i32)>,
    /// Guest render size as a fraction of the guest logical size (1.0 = native; see [`GUEST_RENDER_SCALE_ENV`]).
    render_scale: f64,
    /// When set, xdg configure / wl_output use this size (then `render_scale`) instead of
    /// the Android window in `output_size`. Present still letterboxes onto the window.
    /// See [`GUEST_OUTPUT_WIDTH_ENV`] / [`GUEST_OUTPUT_HEIGHT_ENV`].
    guest_output_override: Option<(i32, i32)>,
    windowed_input: bool,
    /// Output refresh in mHz: the platform's reported rate once known.
    refresh_mhz: i32,
    pacer: Pacer<WlCallback, PresentationFeedbackCallback>,
    /// Newest pending commit and the HEXP handoff it was eligible to replace at commit time.
    dirty: Option<PendingSurface>,
    last_submitted_root: Option<ObjectId>,
    /// All Wayland surfaces share the same upload textures.
    last_shm: Option<(ObjectId, CommitCounter)>,
    presenter: Option<PresentThread>,
    /// Captured dma-buf `Buffer` clones keyed by submitted `FrameId` (Wayland thread only).
    buffer_leases: BufferLeases,
    /// Pixel buffers returned by the present thread, reused for the next copy.
    spare: Vec<Vec<u8>>,
    report_batch: Vec<PresentReport>,
    reports: VecDeque<PresentOutcome>,
    frames: u64,
    dmabuf_frames: u64,
    /// Last successful copy_surface duration (microseconds).
    last_copy_us: u64,
    /// Last successful present duration from PresentOutcome::Shown (microseconds).
    last_present_us: u64,
    /// Match a real present result to its original commit and monotonic copy start.
    submitted: std::collections::VecDeque<SubmittedFrame>,
    /// Last copy start -> presenter returned (post), same clock, one process (microseconds).
    last_copy_to_post_us: u64,
    /// Width/height of the last copied ShmFrame.
    last_fw: u32,
    last_fh: u32,
    /// Last present path tag (`B1-gpu` / `A-cpu`) from PresentOutcome::Shown.
    last_path: PresentPathTag,
    /// Last present reason code (ahb-egl / cpu / ...).
    last_why: &'static str,
    /// Presentable-surface buffer commits (not compositor present FPS).
    guest_commits: crate::windowed_rate::WindowedCountMeter,
    /// Rolling presented-frame interval statistics (p95, p99, 1% low FPS).
    frame_stats: lunet_pc_runtime::overlay::FrameStats,
    /// Frame callbacks from Wayland surfaces occluded behind an active `lunet-host-export`
    /// fullscreen scanout layer, paced gently so background Steam UI neither stalls nor wastes
    /// CPU/GPU uploading invisible `ShmCpuUpload` frames onto the parent `SurfaceView`.
    occluded_callbacks: Vec<WlCallback>,
    occluded_flush_at: Option<Instant>,
    was_host_export_active: bool,
    /// A direct-scanout client may have no visible wl_buffer at all.
    scanout_focus_pid: Option<i32>,
}

/// Which path produced a Shown frame (status probe `path=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentPathTag {
    /// CPU pack + ANativeWindow lock/blit (stage A / fallback).
    ACpu,
    /// Host GPU presentation by texture upload or dma-buf import and blit.
    B1Gpu,
    /// EGL AHB path that posted without a GPU blit (`ahb-alloc-cpu` and similar).
    EglAhbCpu,
    /// Host-allocated AHB scanout via ASurfaceTransaction_setBuffer (engineering path).
    HostAhbDirect,
    /// Android submission from the host-export socket or its frame-generation worker.
    HostExport,
    /// Guest dma-buf imported as AHB and scanned out with no CPU/GPU copy.
    SharedNoCopy,
}

impl PresentPathTag {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ACpu => "A-cpu",
            Self::B1Gpu => "B1-gpu",
            Self::EglAhbCpu => "egl-ahb-cpu",
            Self::HostAhbDirect => "host-ahb-direct",
            Self::HostExport => "host-export",
            Self::SharedNoCopy => "shared-no-copy",
        }
    }
}

impl Default for PresentPathTag {
    fn default() -> Self {
        Self::ACpu
    }
}

enum SurfaceContents {
    Cpu(ShmFrame),
    Dmabuf(Dmabuf, SurfaceBuffer),
}

/// Frame handed to the present thread after the pacer accepts the commit.
#[derive(Debug)]
pub enum PresentFrame {
    /// Tightly packed guest pixels; present applies `swizzle` while blitting.
    Cpu(ShmFrame),
    /// Register asynchronous reads before returning the present outcome.
    Dmabuf { buffer: Dmabuf, read: FrameRead },
}

impl PresentFrame {
    pub fn width(&self) -> u32 {
        match self {
            Self::Cpu(f) => f.width,
            Self::Dmabuf { buffer, .. } => buffer.width(),
        }
    }

    pub fn height(&self) -> u32 {
        match self {
            Self::Cpu(f) => f.height,
            Self::Dmabuf { buffer, .. } => buffer.height(),
        }
    }

    pub fn into_reuse_buffer(self) -> Vec<u8> {
        match self {
            Self::Cpu(f) => f.rgba,
            Self::Dmabuf { .. } => Vec::new(),
        }
    }
}

/// A first cache swap or a dma-buf report may have no storage to return.
/// Leave those slots available for actual buffers from in-flight SHM frames.
fn recycle_buffer(spare: &mut Vec<Vec<u8>>, buffer: Vec<u8>) {
    if buffer.capacity() > 0 && spare.len() < pacing::MAX_IN_FLIGHT {
        spare.push(buffer);
    }
}

/// One committed toplevel buffer (shm or dma-buf), tightly packed for the Android window.
/// Channel conversion to RGBA happens in the present blit (`swizzle`), not at copy time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShmFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub swizzle: PixelSwizzle,
    /// Bounding vertical row band damaged since the last copied commit (`None` = full frame).
    pub dirty_y: Option<crate::shm_damage::RowBand>,
}

/// Convert a mapped `[A|X][RGB|BGR]8888` shm buffer into a presenter frame.
fn shm_frame(
    ptr: *const u8,
    len: usize,
    data: BufferData,
    out: Vec<u8>,
    dirty_y: Option<crate::shm_damage::RowBand>,
) -> Option<ShmFrame> {
    let swizzle = match data.format {
        wl_shm::Format::Xrgb8888 => PixelSwizzle::Bgrx,
        wl_shm::Format::Argb8888 => PixelSwizzle::Bgra,
        wl_shm::Format::Xbgr8888 => PixelSwizzle::Rgbx,
        wl_shm::Format::Abgr8888 => PixelSwizzle::Rgba,
        _ => return None,
    };
    let (Ok(w), Ok(h), Ok(stride), Ok(offset)) = (
        usize::try_from(data.width),
        usize::try_from(data.height),
        usize::try_from(data.stride),
        usize::try_from(data.offset),
    ) else {
        return None;
    };
    if offset > len {
        return None;
    }
    // SAFETY: smithay maps the client's shm pool for the duration of the `with_buffer_contents`
    // closure that calls this; `ptr..ptr+len` is that mapping and `offset <= len`.
    let pool = unsafe { std::slice::from_raw_parts(ptr, len) };
    pack_pixel_rows(&pool[offset..], w, h, stride, false, out).map(|rgba| {
        // Low-rate engineering sample: SHM layout seen by pack (not per-frame I/O).
        use std::sync::atomic::{AtomicU64, Ordering};
        static SHM_PACK_SAMPLES: AtomicU64 = AtomicU64::new(0);
        let n = SHM_PACK_SAMPLES.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        if n == 1 || n % 64 == 0 {
            crate::diag_log::info(&format!(
                "lunet-wl: shm-pack sample n={n} {}x{} stride={stride} format={:?}",
                w, h, data.format
            ));
        }
        ShmFrame {
            width: w as u32,
            height: h as u32,
            rgba,
            swizzle,
            dirty_y,
        }
    })
}

/// Gentle frame-callback cadence for Wayland surfaces fully occluded by `lunet-host-export`.
const OCCLUDED_CALLBACK_INTERVAL: Duration = Duration::from_millis(100);

/// Advertised output mode before the Android window reports its size (K50 landscape).
const DEFAULT_OUTPUT_SIZE: (i32, i32) = (2400, 1080);
/// Physical size advertised on `wl_output`, in millimetres: 96 DPI at [`DEFAULT_OUTPUT_SIZE`].
/// Wine derives monitor DPI from it; 0x0 produced garbage window rects (7274708x7274611).
const OUTPUT_PHYSICAL_MM: (i32, i32) = (635, 286);
/// Advertised refresh until the presenter reports the display's real one.
const DEFAULT_REFRESH_MHZ: i32 = 60_000;
const DISPLAY_REFRESH_HZ_ENV: &str = "LUNET_DISPLAY_REFRESH_HZ";

fn parse_initial_refresh_mhz(raw: Option<&str>) -> i32 {
    raw.and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&hz| (30..=240).contains(&hz))
        .map(|hz| hz * 1_000)
        .unwrap_or(DEFAULT_REFRESH_MHZ)
}

fn initial_refresh_mhz_from_env() -> i32 {
    parse_initial_refresh_mhz(std::env::var(DISPLAY_REFRESH_HZ_ENV).ok().as_deref())
}
/// Toplevels are configured at `output * scale` and the present path letterbox-upscales the
/// smaller frame (nearest). Software renderers (Steam CEF) cost scales with guest pixels.
/// Accepted range 0.25..=1.0; anything else (or unset) keeps 1.0.
fn env_flag_on(name: &str) -> bool {
    std::env::var(name).ok().is_some_and(|v| {
        let v = v.trim();
        v.eq_ignore_ascii_case("1")
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
            || v.eq_ignore_ascii_case("on")
    })
}

/// Engineering-only: host-generated XRGB8888 bytes packed by `pack_pixel_rows` and presented as
/// `PresentFrame::Cpu` + `PixelSwizzle::Bgrx` (present_cpu). Not host AHB bars, not dmabuf.
pub fn cpu_shm_fixture_enabled() -> bool {
    env_flag_on("LUNET_CPU_SHM_FIXTURE")
}

impl LunetCompositor {
    fn queue_surface(
        &mut self,
        root: &WlSurface,
        surface: WlSurface,
        callbacks: Option<Vec<WlCallback>>,
    ) {
        // A redraw reuses already committed content. It has no new guest feedback or callbacks.
        let redraw = callbacks.is_none();
        let feedback = if redraw {
            Vec::new()
        } else {
            Presentation::take_feedback(&surface)
        };
        let committed = self
            .pacer
            .committed(callbacks.unwrap_or_default(), feedback);
        Presentation::discarded(committed.discarded);
        self.dirty = Some(PendingSurface {
            root: root.id(),
            surface,
            handoff: crate::host_export_server::retained_scanout_ticket(),
            redraw,
        });
        self.submit_pending();
    }

    fn unmap_toplevel(&mut self, surface: &WlSurface) {
        let removed = surface.id();
        if self
            .dirty
            .as_ref()
            .is_some_and(|pending| pending.root == removed)
        {
            self.dirty = None;
            self.discard_pending();
        }
        if self.last_submitted_root.as_ref() != Some(&removed) {
            return;
        }
        self.last_submitted_root = None;
        if self.dirty.is_some() || crate::host_export_server::socket_session_active() {
            return;
        }
        if let Some(fallback) = self.focus_surface()
            && fallback != *surface
            && Self::toplevel_buffer_size(&fallback).is_some()
        {
            let target = Self::presentable_surface(&fallback);
            if !Self::is_all_transparent_shm(&target) {
                self.queue_surface(&fallback, target, None);
                return;
            }
        }
        self.last_shm = None;
        if let Some(presenter) = &self.presenter {
            presenter.clear_frame();
        }
    }

    fn discard_pending(&mut self) {
        let riders = self.pacer.abandon_pending();
        let time = self.now_ms();
        riders.callbacks.into_iter().for_each(|c| c.done(time));
        Presentation::discarded(riders.feedback);
    }

    /// Hand the newest pending toplevel content to the present thread if it has room.
    /// Copying here, not at commit time, means content replaced while both present slots were
    /// busy is never copied: only the latest commit is read out of the client buffer.
    fn submit_pending(&mut self) {
        // Engineering CPU SHM fixture owns the present mailbox while enabled.
        // Ordinary guest shm/dmabuf paths are unchanged when the extra is unset.
        if cpu_shm_fixture_enabled() {
            return;
        }
        let Some(presenter) = self.presenter.as_ref() else {
            return;
        };
        let Some(pending) = self.dirty.take() else {
            return;
        };
        let now_mono = present_thread::monotonic_now();
        if !self.pacer.can_submit_at(now_mono) {
            self.dirty = Some(pending);
            return;
        }
        let PendingSurface {
            root,
            surface,
            handoff,
            redraw,
        } = pending;
        let copy_started = Instant::now();
        let mut shm = self.last_shm.take();
        match Self::copy_surface(&surface, &mut self.spare, &mut shm) {
            Some(contents) => {
                self.last_copy_us = u64::try_from(copy_started.elapsed().as_micros()).unwrap_or(u64::MAX);
                if let Some(id) = self.pacer.submit_at(now_mono) {
                    self.last_submitted_root = Some(root);
                    self.last_shm = shm;
                    self.frames += u64::from(!redraw);
                    let frame = match contents {
                        SurfaceContents::Cpu(shm) => PresentFrame::Cpu(shm),
                        SurfaceContents::Dmabuf(buffer, lease) => {
                            self.dmabuf_frames += u64::from(!redraw);
                            let feedback = self.pacer.requests_feedback(id);
                            let read = self.buffer_leases.insert(id, lease, feedback);
                            PresentFrame::Dmabuf { buffer, read }
                        }
                    };
                    self.last_fw = frame.width();
                    self.last_fh = frame.height();
                    if self.submitted.len() >= pacing::MAX_IN_FLIGHT * 2 {
                        self.submitted.pop_front();
                    }
                    self.submitted.push_back(SubmittedFrame {
                        id,
                        copy_started: now_mono,
                        handoff,
                        redraw,
                    });
                    presenter.submit(id, frame, Some(self.last_copy_us));
                }
            }
            None => self.discard_pending(),
        }
    }


    fn engineering_maybe_submit_cpu_shm_fixture(&mut self) {
        if !cpu_shm_fixture_enabled() {
            return;
        }
        let Some(presenter) = self.presenter.as_ref() else {
            return;
        };
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let size = match crate::cpu_shm_fixture::size_from_env() {
            Ok(size) => size,
            Err(reason) => {
                static REJECTS: AtomicU64 = AtomicU64::new(0);
                let n = REJECTS.fetch_add(1, Ordering::Relaxed).saturating_add(1);
                if n == 1 || n % 64 == 0 {
                    crate::diag_log::info(&format!(
                        "lunet-wl: shm-fixture size-rejected reason={reason:?}"
                    ));
                }
                return;
            }
        };
        let hold = crate::cpu_shm_fixture::hold_from_env();
        static LAST: Mutex<Option<(u32, u32)>> = Mutex::new(None);
        static ANY: AtomicBool = AtomicBool::new(false);
        let last = LAST.lock().ok().and_then(|g| *g);
        if !crate::cpu_shm_fixture::should_submit(
            hold,
            ANY.load(Ordering::Relaxed),
            last,
            (size.width, size.height),
        ) {
            static HELD: AtomicU64 = AtomicU64::new(0);
            let n = HELD.fetch_add(1, Ordering::Relaxed).saturating_add(1);
            if n == 1 || n % 64 == 0 {
                crate::diag_log::info(&format!(
                    "lunet-wl: shm-fixture hold=1 skip-submit {}x{}",
                    size.width, size.height
                ));
            }
            return;
        }
        let w = size.width as usize;
        let h = size.height as usize;
        let stride = w * 4;
        let needed = stride * h;
        static TICK: AtomicU64 = AtomicU64::new(0);
        static SRC: Mutex<Vec<u8>> = Mutex::new(Vec::new());
        let tick = TICK.fetch_add(1, Ordering::Relaxed);
        let mut guard = match SRC.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if guard.len() != needed {
            guard.resize(needed, 0);
        }
        crate::cpu_shm_fixture::paint_xrgb8888(guard.as_mut_slice(), size.width, size.height, tick as u8);
        let copy_started = Instant::now();
        let out = self.spare.pop().unwrap_or_default();
        let Some(packed) = pack_pixel_rows(guard.as_slice(), w, h, stride, false, out) else {
            return;
        };
        self.last_copy_us = u64::try_from(copy_started.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.last_fw = size.width;
        self.last_fh = size.height;
        self.pacer.committed(Vec::new(), Vec::new());
        let Some(id) = self.pacer.submit() else {
            recycle_buffer(&mut self.spare, packed);
            return;
        };
        self.frames += 1;
        ANY.store(true, Ordering::Relaxed);
        if let Ok(mut slot) = LAST.lock() {
            *slot = Some((size.width, size.height));
        }
        static PACK_SAMPLES: AtomicU64 = AtomicU64::new(0);
        let n = PACK_SAMPLES.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        if n == 1 || n % 64 == 0 {
            crate::diag_log::info(&format!(
                "lunet-wl: shm-pack sample n={n} {}x{} stride={stride} format=Xrgb8888 path=cpu-shm-fixture hold={hold}",
                size.width, size.height
            ));
        }
        presenter.submit(
            id,
            PresentFrame::Cpu(ShmFrame {
                width: size.width,
                height: size.height,
                rgba: packed,
                swizzle: PixelSwizzle::Bgrx,
                dirty_y: None,
            }),
            Some(self.last_copy_us),
        );
    }

    /// Frame callbacks unblock the next commit as soon as posting finishes.
    /// Transaction feedback can arrive later, independently of buffer release.
    fn collect_presents(&mut self) {
        let Some(presenter) = self.presenter.as_mut() else {
            self.buffer_leases.wake().acknowledge();
            self.buffer_leases.collect();
            return;
        };
        let mut batch = std::mem::take(&mut self.report_batch);
        presenter.take_reports(&mut batch);
        for PresentReport {
            id,
            outcome,
            at,
            buffer,
            scanout,
        } in batch.drain(..)
        {
            self.buffer_leases.reported(id);
            // Drop the copy-start entry for every outcome (and unknown ids) so Detached/Failed
            // frames do not linger in the deque.
            let submitted = self
                .submitted
                .iter()
                .position(|frame| frame.id == id)
                .and_then(|pos| self.submitted.remove(pos));
            let redraw = submitted.as_ref().is_some_and(|frame| frame.redraw);
            recycle_buffer(&mut self.spare, buffer);
            let Some(riders) = self.pacer.completed(id) else {
                eprintln!("lunet-wl: present report for unknown frame {id}");
                continue;
            };
            let time = self.now_ms();
            riders.callbacks.into_iter().for_each(|c| c.done(time));
            match &outcome {
                PresentOutcome::Shown { refresh, present_us, path, why, .. } => {
                    self.last_present_us = *present_us;
                    if let Some(frame) = submitted {
                        self.last_copy_to_post_us =
                            u64::try_from(at.saturating_sub(frame.copy_started).as_micros()).unwrap_or(u64::MAX);
                        if frame.handoff != 0 && *path != PresentPathTag::SharedNoCopy {
                            #[cfg(target_os = "android")]
                            crate::host_export_server::parent_posted(frame.handoff);
                        }
                    }
                    if !redraw {
                        self.frame_stats
                            .record_present(u64::try_from(at.as_nanos()).unwrap_or(u64::MAX));
                    }
                    self.last_path = *path;
                    self.last_why = why;
                    if let Some(period) = refresh {
                        self.set_refresh(*period);
                    }
                    self.presentation
                        .reported(riders.feedback, at, *refresh, scanout);
                }
                PresentOutcome::Skipped | PresentOutcome::Detached | PresentOutcome::Failed(_) => {
                    Presentation::discarded(riders.feedback);
                }
            }
            if !redraw || matches!(outcome, PresentOutcome::Failed(_)) {
                self.reports.push_back(outcome);
            }
        }
        self.report_batch = batch;
        self.presentation.collect();
        self.buffer_leases.collect();
        self.submit_pending();
    }

    /// Consume outcomes in submission order while retaining the queue's storage.
    pub fn next_present_outcome(&mut self) -> Option<PresentOutcome> {
        self.reports.pop_front()
    }

    /// Commits whose content was replaced before it was copied (mailbox-style clients only).
    pub fn replaced_frames(&self) -> u64 {
        self.pacer.replaced()
    }

    fn set_refresh(&mut self, period: Duration) {
        let mhz = i32::try_from(1_000_000_000_000u128 / period.as_nanos().max(1)).unwrap_or(60_000);
        if mhz == self.refresh_mhz || mhz <= 0 {
            return;
        }
        self.refresh_mhz = mhz;
        // Preserve guest_output_override + render_scale when updating refresh rate (e.g. 60Hz ->
        // 120Hz on first frame), otherwise winewayland.drv / Xwayland sees a mode change to the
        // raw Android display size and recreates every game swapchain at full panel resolution.
        let size = self.guest_logical_size().unwrap_or(DEFAULT_OUTPUT_SIZE);
        self.advertise_output_mode(size);
    }

    /// How many of [`LunetCompositor::frames`] came from dma-buf buffers.
    pub fn dmabuf_frames(&self) -> u64 {
        self.dmabuf_frames
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Advertised `wl_output` refresh in mHz (defaults to 60_000 until the presenter reports).
    pub fn refresh_mhz(&self) -> i32 {
        self.refresh_mhz
    }

    /// Last copy_surface duration in microseconds (0 before the first successful copy).
    pub fn last_copy_us(&self) -> u64 {
        self.last_copy_us
    }

    /// Last presenter duration in microseconds (0 before the first Shown report).
    pub fn last_present_us(&self) -> u64 {
        self.last_present_us
    }

    /// Last frame's compositor copy start -> presenter returned (`ANativeWindow_unlockAndPost` /
    /// GPU queue present), microseconds, both `CLOCK_MONOTONIC` in this process; 0 before the
    /// first Shown report. Includes the copy, the wait in the present queue and the present itself;
    /// not the time a commit waited for `pacer.can_submit()` before the copy.
    pub fn last_copy_to_post_us(&self) -> u64 {
        self.last_copy_to_post_us
    }

    /// Number of dma-bufs still queued, being presented, or read by a device.
    pub fn buffer_lease_count(&self) -> usize {
        self.buffer_leases.len()
    }

    /// Width of the last copied frame (0 before the first successful copy).
    pub fn last_fw(&self) -> u32 {
        self.last_fw
    }

    /// Height of the last copied frame (0 before the first successful copy).
    pub fn last_fh(&self) -> u32 {
        self.last_fh
    }

    /// Last present path tag (`A-cpu` / `B1-gpu`).
    pub fn last_path(&self) -> PresentPathTag {
        self.last_path
    }

    /// Last present reason code (ahb-egl / dmabuf-egl / ahb-vk / dmabuf-vk / cpu).
    pub fn last_why(&self) -> &'static str {
        self.last_why
    }

    pub fn take_guest_commit_windows(&mut self) -> Vec<crate::windowed_rate::WindowSample> {
        let now = self.elapsed_ms(present_thread::monotonic_now());
        self.guest_commits.take_windows(now)
    }

    pub fn guest_commit_fps_p50_p90(&self) -> Option<(f64, f64)> {
        Some((
            self.guest_commits.fps_percentile(50.0)?,
            self.guest_commits.fps_percentile(90.0)?,
        ))
    }

    pub fn guest_content_commits(&self) -> u64 {
        self.guest_commits.total()
    }

    /// Presentation intervals from both Wayland and host-export, including synthesized posts.
    pub fn frame_stats(&self) -> &lunet_pc_runtime::overlay::FrameStats {
        &self.frame_stats
    }

    pub fn reset_frame_stats(&mut self) {
        self.frame_stats.reset();
    }

    /// Keep the actual post times. Processing a batch after a busy dispatch
    /// must not turn multiple guest frames into a burst at the drain time.
    pub fn record_host_export_presents(&mut self, posts: &crate::frame_transfer::HostPresents) {
        self.frames = self.frames.saturating_add(posts.count);
        self.dmabuf_frames = self.dmabuf_frames.saturating_add(posts.count);
        (self.last_fw, self.last_fh) = posts.extent;
        self.last_present_us = posts.present_us;
        self.last_path = PresentPathTag::HostExport;
        self.last_why = "host-export-submit";
        for sample in &posts.samples {
            self.frame_stats
                .record_present(u64::try_from(sample.at.as_nanos()).unwrap_or(u64::MAX));
            if sample.guest_commit {
                self.guest_commits.record(self.elapsed_ms(sample.at));
            }
        }
    }

    /// Active compositor FPS ceiling (`None` = uncapped).
    pub fn fps_limit(&self) -> Option<u32> {
        self.pacer.fps_limit()
    }

    /// Update the compositor FPS ceiling (`None` = uncapped).
    pub fn set_fps_limit(&mut self, fps: Option<u32>) {
        self.pacer.set_fps_limit(fps);
    }

    /// When a pending frame is only waiting on the FPS limiter deadline, returns how long until
    /// it becomes due (`Some(Duration::ZERO)` if the deadline already passed). Also bounds wait
    /// time for occluded background callbacks while `lunet-host-export` owns scanout.
    pub(super) fn pending_pace_wait(&self) -> Option<Duration> {
        let mut wait = if self.presenter.is_some() && self.dirty.is_some() && self.pacer.can_submit() {
            Some(self.pacer.wait_duration(present_thread::monotonic_now()))
        } else {
            None
        };
        if !self.occluded_callbacks.is_empty() {
            let occ_wait = if !crate::host_export_server::socket_session_active() {
                Duration::ZERO
            } else {
                self.occluded_flush_at
                    .map(|deadline| deadline.saturating_duration_since(Instant::now()))
                    .unwrap_or(Duration::ZERO)
            };
            wait = Some(wait.map_or(occ_wait, |w| w.min(occ_wait)));
        }
        wait
    }

    fn flush_occluded_callbacks(&mut self) {
        let active = crate::host_export_server::socket_session_active();
        self.update_scanout_focus(if active { crate::host_export_server::active_owner_pid() } else { None });
        if !active {
            if !self.occluded_callbacks.is_empty() {
                let time = self.now_ms();
                for cb in self.occluded_callbacks.drain(..) {
                    cb.done(time);
                }
            }
            self.occluded_flush_at = None;
            if self.was_host_export_active {
                self.was_host_export_active = false;
                // last_cpu may be the backing window underneath a just-retired swapchain.
                if crate::host_export_server::retained_scanout_ticket() == 0
                    && let Some(presenter) = &self.presenter
                {
                    presenter.request_replay();
                }
            }
            return;
        }
        if !self.occluded_callbacks.is_empty()
            && self.occluded_flush_at.is_none_or(|deadline| Instant::now() >= deadline)
        {
            let time = self.now_ms();
            for cb in self.occluded_callbacks.drain(..) {
                cb.done(time);
            }
            self.occluded_flush_at = None;
        }
    }

    fn elapsed_ms(&self, at: Duration) -> u64 {
        u64::try_from(at.saturating_sub(self.started).as_millis()).unwrap_or(u64::MAX)
    }

    fn now_ms(&self) -> u32 {
        (self.elapsed_ms(present_thread::monotonic_now()) % u64::from(u32::MAX)) as u32
    }

    pub fn guest_logical_size(&self) -> Option<(i32, i32)> {
        let base = self.guest_output_override.or(self.output_size)?;
        Some(scaled_size(base, self.render_scale))
    }

    /// A standalone dialog can be letterboxed from a much smaller buffer than wl_output.
    /// Use the same source extent for the host cursor bounds and Wayland pointer events.
    pub fn set_windowed_input(&mut self, enabled: bool) {
        self.windowed_input = enabled;
    }

    pub fn pointer_logical_size(&self) -> Option<(i32, i32)> {
        if self.windowed_input && self.last_fw > 0 && self.last_fh > 0 {
            Some((self.last_fw as i32, self.last_fh as i32))
        } else {
            self.guest_logical_size()
        }
    }

    fn configure_toplevel(&self, surface: &ToplevelSurface) {
        if let Some((w, h)) = self.guest_logical_size() {
            surface.with_pending_state(|state| state.size = Some((w, h).into()));
        }
        surface.send_configure();
    }

    fn toplevel_buffer_size(root: &WlSurface) -> Option<(i32, i32)> {
        let surface = Self::presentable_surface(root);
        with_states(&surface, |states| {
            let state = states.data_map.get::<RendererSurfaceStateUserData>()?.lock().ok()?;
            let buffer = state.buffer()?;
            if let Ok(imported) = get_dmabuf(buffer) {
                return Some((imported.width() as i32, imported.height() as i32));
            }
            with_buffer_contents(buffer, |_, _, data| (data.width, data.height)).ok()
        })
    }

    fn surface_peer(surface: &WlSurface) -> String {
        surface
            .client()
            .and_then(|c| c.get_data::<ClientState>().map(|d| d.peer.clone()))
            .unwrap_or_else(|| "peer=unknown".to_owned())
    }

    fn is_all_transparent_shm(surface: &WlSurface) -> bool {
        with_states(surface, |states| {
            let Some(state) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                return false;
            };
            let Ok(state) = state.lock() else {
                return false;
            };
            let Some(buffer) = state.buffer() else {
                return false;
            };
            if get_dmabuf(buffer).is_ok() {
                return false;
            }
            let alpha = states.data_map.get_or_insert(ShmTransparency::default);
            alpha.get_or_scan(|| Self::scan_shm_alpha(buffer))
        })
    }

    fn scan_shm_alpha(buffer: &WlBuffer) -> bool {
        with_buffer_contents(buffer, |ptr, len, data| {
            if data.format != wl_shm::Format::Argb8888 {
                return false;
            }
            let (Ok(w), Ok(h), Ok(stride), Ok(offset)) = (
                usize::try_from(data.width),
                usize::try_from(data.height),
                usize::try_from(data.stride),
                usize::try_from(data.offset),
            ) else {
                return false;
            };
            if offset > len {
                return false;
            }
            // SAFETY: Smithay keeps the client's pool mapped during this call and `offset <= len`.
            let pool = unsafe { std::slice::from_raw_parts(ptr, len) };
            crate::shm_damage::argb8888_is_all_transparent(&pool[offset..], w, h, stride)
        })
        .unwrap_or(false)
    }

    fn has_visible_primary_buffer(root: &WlSurface) -> bool {
        let Some((w, h)) = Self::toplevel_buffer_size(root) else {
            return false;
        };
        if w < MIN_PRIMARY_TOPLEVEL_WIDTH || h < MIN_PRIMARY_TOPLEVEL_HEIGHT {
            return false;
        }
        !Self::is_all_transparent_shm(&Self::presentable_surface(root))
    }

    fn is_occluded_by_newer_toplevel(&self, root: &WlSurface) -> bool {
        let Some(idx) = self.toplevels.iter().position(|t| t.wl_surface() == root) else {
            return false;
        };
        let root_client = root.client().map(|c| c.id());
        self.toplevels[idx + 1..].iter().any(|t| {
            let other = t.wl_surface();
            other.client().map(|c| c.id()) != root_client
                && Self::has_visible_primary_buffer(other)
        })
    }

    fn update_scanout_focus(&mut self, owner: Option<i32>) {
        if self.scanout_focus_pid == owner {
            return;
        }
        self.scanout_focus_pid = owner;
        let serial = SERIAL_COUNTER.next_serial();
        self.sync_keyboard_focus(serial);
        self.sync_pointer_focus_if_unset(serial);
    }

    fn focus_surface(&self) -> Option<WlSurface> {
        // Host export bypasses wl_surface.attach. A Steam/Xwayland buffer
        // underneath the fullscreen game can be the only opaque wl_buffer.
        // Match both sockets by kernel credentials. If the PID has several
        // windows, let the normal window selection disambiguate them.
        if let Some(pid) = self.scanout_focus_pid {
            let mut owned = self.toplevels.iter().filter(|t| {
                t.wl_surface().client()
                    .and_then(|c| c.get_data::<ClientState>().and_then(|d| d.peer_pid)) == Some(pid)
            });
            if let Some(top) = owned.next() && owned.next().is_none() {
                return Some(top.wl_surface().clone());
            }
        }
        if let Some(ref active) = self.last_committed_toplevel
            && self.toplevels.iter().any(|t| t.wl_surface() == active)
            && Self::has_visible_primary_buffer(active)
            && !self.is_occluded_by_newer_toplevel(active)
        {
            return Some(active.clone());
        }
        if let Some(newest_visible) = self
            .toplevels
            .iter()
            .rev()
            .find(|t| Self::has_visible_primary_buffer(t.wl_surface()))
        {
            return Some(newest_visible.wl_surface().clone());
        }
        let primary = self
            .toplevels
            .iter()
            .filter_map(|t| {
                let (w, h) = Self::toplevel_buffer_size(t.wl_surface())?;
                (w >= MIN_PRIMARY_TOPLEVEL_WIDTH && h >= MIN_PRIMARY_TOPLEVEL_HEIGHT)
                    .then(|| (i64::from(w) * i64::from(h), t))
            })
            .max_by_key(|(area, _)| *area)
            .map(|(_, t)| t);
        let fallback_committed = || {
            self.toplevels
                .iter()
                .rev()
                .find(|t| Self::toplevel_buffer_size(t.wl_surface()).is_some())
        };
        primary
            .or_else(fallback_committed)
            .or_else(|| self.toplevels.last())
            .map(|t| t.wl_surface().clone())
    }

    /// smithay 0.7 buffer management for every commit, toplevel or not:
    /// `on_commit_buffer_handler` moves the committed buffer into the surface's
    /// `RendererSurfaceState`, which sends `wl_buffer.release` for the buffer it replaces (and for
    /// the current one when the surface is destroyed). New toplevel content goes to the
    /// [`Pacer`] with the tree's frame callbacks, which complete once the frame was presented;
    /// other trees (and every tree while no presenter is attached) complete them right away.
    fn consume_commit(&mut self, surface: &WlSurface) {
        // Smithay applies a synchronized child's buffer with its parent. Keep its
        // callbacks with that same frame instead of examining the previous image.
        if is_sync_subsurface(surface) {
            return;
        }
        let mut callbacks = Vec::new();
        with_surface_tree_downward(
            surface,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |_, states, _| {
                let mut attrs = states.cached_state.get::<SurfaceAttributes>();
                let attrs = attrs.current();
                // Smithay consumes attachments below, even when no damage was sent.
                if (attrs.buffer.is_some() || !attrs.damage.is_empty())
                    && let Some(alpha) = states.data_map.get::<ShmTransparency>()
                {
                    alpha.invalidate();
                }
                callbacks.extend(std::mem::take(&mut attrs.frame_callbacks));
            },
            |_, _, _| true,
        );
        on_commit_buffer_handler::<Self>(surface);
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let is_toplevel = self.toplevels.iter().any(|t| t.wl_surface() == &root);
        let presentable = is_toplevel.then(|| Self::presentable_surface(&root));
        let is_transparent = presentable.as_ref().is_some_and(Self::is_all_transparent_shm);
        let occluded = is_toplevel && !is_transparent && self.is_occluded_by_newer_toplevel(&root);
        let target = (!is_transparent && !occluded)
            .then_some(presentable)
            .flatten()
            .filter(Self::has_new_content);
        if is_toplevel {
            if is_transparent && self.last_committed_toplevel.as_ref() == Some(&root) {
                self.last_committed_toplevel = None;
            } else if target.is_some() && !occluded && Self::has_visible_primary_buffer(&root) {
                self.last_committed_toplevel = Some(root.clone());
            }
            let serial = SERIAL_COUNTER.next_serial();
            self.sync_keyboard_focus(serial);
            if self.seat.get_pointer().is_some_and(|p| p.current_focus().is_some()) {
                self.sync_pointer_focus_if_unset(serial);
            }
        }
        if crate::host_export_server::socket_session_active() {
            // A fullscreen game owns `lunet-guest-scanout` (Z = 1_000_000) directly above the
            // parent SurfaceView. Skip copying/uploading occluded background Xwayland/Steam SHM
            // frames onto the parent SurfaceView; release buffers cleanly via Smithay's handler
            // above. Crucially, if the committing surface belongs to the foreground host-export
            // owner itself (Wayland-native games such as `winewayland` + Mesa Zink Kopper or
            // `VK_KHR_wayland_surface` FIFO), complete its `wl_surface.frame` callbacks right
            // away so SurfaceFlinger release fences + `host_export_server` drive full 60+ FPS
            // pacing instead of the 100 ms (10 FPS) occluded-background throttle!
            self.was_host_export_active = true;
            if let Some(target) = target {
                Presentation::discarded(Presentation::take_feedback(&target));
            }
            if !callbacks.is_empty() {
                let owner_pid = crate::host_export_server::active_owner_pid();
                let surface_pid = surface
                    .client()
                    .and_then(|c| c.get_data::<ClientState>().and_then(|d| d.peer_pid));
                if owner_pid.is_some() && surface_pid == owner_pid {
                    let time = self.now_ms();
                    callbacks.into_iter().for_each(|c| c.done(time));
                } else {
                    self.occluded_callbacks.extend(callbacks);
                    self.occluded_flush_at
                        .get_or_insert_with(|| Instant::now() + OCCLUDED_CALLBACK_INTERVAL);
                }
            }
            return;
        }
        if is_toplevel
            && target.is_none()
            && (is_transparent || Self::toplevel_buffer_size(&root).is_none())
        {
            self.unmap_toplevel(&root);
        }
        match target {
            Some(target) if self.presenter.is_some() => {
                self.guest_commits
                    .record(self.elapsed_ms(present_thread::monotonic_now()));
                self.queue_surface(&root, target, Some(callbacks));
            }
            _ => {
                let time = self.now_ms();
                callbacks.into_iter().for_each(|c| c.done(time));
            }
        }
    }

    /// The surface whose buffer represents a toplevel: its first direct subsurface holding a
    /// buffer, else the toplevel itself. Wine's winewayland renders Vulkan/D3D swapchains into a
    /// client-area subsurface while the toplevel only carries a GDI backing buffer, so presenting
    /// the root alone shows a black window. This is not general composition (no offsets or
    /// blending); it covers single-client-area windows.
    fn presentable_surface(root: &WlSurface) -> WlSurface {
        get_children(root)
            .into_iter()
            .find(|child| {
                with_states(child, |states| {
                    states
                        .data_map
                        .get::<RendererSurfaceStateUserData>()
                        .and_then(|s| s.lock().ok().map(|s| s.buffer().is_some()))
                        .unwrap_or(false)
                })
            })
            .unwrap_or_else(|| root.clone())
    }

    /// Smithay advances the damage counter only for nonempty damage. A newly
    /// attached buffer can still change the visible window without a damage
    /// rectangle. Keep its ID, never a lease that would delay wl_buffer.release.
    fn has_new_content(surface: &WlSurface) -> bool {
        with_states(surface, |states| {
            let Some(state) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                return false;
            };
            let Ok(state) = state.lock() else {
                return false;
            };
            let seen = states
                .data_map
                .get_or_insert(|| Cell::new(None::<(ObjectId, CommitCounter)>));
            let Some(buffer) = state.buffer() else {
                seen.set(None);
                return false;
            };
            let current = (buffer.id(), state.current_commit());
            let changed = seen.take().as_ref() != Some(&current);
            seen.set(Some(current));
            changed
        })
    }

    /// Retain the Wayland buffer through dma-buf presentation. Only SHM needs
    /// packing on the protocol thread, where its mapping is valid.
    fn copy_surface(
        surface: &WlSurface,
        spare: &mut Vec<Vec<u8>>,
        last_shm: &mut Option<(ObjectId, CommitCounter)>,
    ) -> Option<SurfaceContents> {
        with_states(surface, |states| {
            let state = states.data_map.get::<RendererSurfaceStateUserData>()?.lock().ok()?;
            let buffer = state.buffer()?;
            if let Ok(imported) = get_dmabuf(buffer) {
                *last_shm = None;
                if !dmabuf::accepts_import(imported) {
                    eprintln!("lunet-wl: unsupported dma-buf {:?}", imported.format());
                    return None;
                }
                return Some(SurfaceContents::Dmabuf(imported.clone(), buffer.clone()));
            }
            // Only the previous submitted SHM image can be a damage baseline. Skipped
            // mailbox commits stay in Smithay's damage history until the next submission.
            let id = surface.id();
            let damage = last_shm
                .as_ref()
                .filter(|(previous, _)| *previous == id)
                .map(|(_, commit)| state.damage_since(Some(*commit)));
            let frame = with_buffer_contents(buffer, |ptr, len, data| {
                let dirty_y = damage.as_ref().and_then(|rects| {
                    crate::shm_damage::bounding_row_band(
                        rects.iter().map(|r| (r.loc.x, r.loc.y, r.size.w, r.size.h)),
                        u32::try_from(data.width).ok()?,
                        u32::try_from(data.height).ok()?,
                    )
                });
                shm_frame(ptr, len, data, spare.pop().unwrap_or_default(), dirty_y)
            })
            .ok()
            .flatten()?;
            *last_shm = Some((id, state.current_commit()));
            Some(SurfaceContents::Cpu(frame))
        })
    }

    fn advertise_output_mode(&mut self, size: (i32, i32)) {
        let mode = OutputMode { size: size.into(), refresh: self.refresh_mhz };
        self.output.change_current_state(Some(mode), None, None, None);
        self.output.set_preferred(mode);
    }

    /// Hand the guest output (the extent toplevels are configured to) to the host-export
    /// surface gate, which only lets an X11 window of exactly this extent scan out.
    fn publish_guest_output(&self) {
        let size = self
            .guest_logical_size()
            .and_then(|(w, h)| Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)));
        lunet_pc_runtime::host_export_session::publish_guest_output(size);
    }

    fn reconfigure_outputs(&mut self) {
        // Advertise the effective guest logical size (guest_output_override or Android window,
        // scaled by render_scale) so winewayland.drv / Xwayland / Steam stay locked to the
        // guest viewport instead of resizing to the full Android window.
        if let Some(size) = self.guest_logical_size() {
            self.advertise_output_mode(size);
        }
        self.publish_guest_output();
        for toplevel in &self.toplevels {
            self.configure_toplevel(toplevel);
        }
    }

    fn set_output_size(&mut self, width: i32, height: i32) {
        if self.output_size == Some((width, height)) {
            return;
        }
        self.output_size = Some((width, height));
        self.reconfigure_outputs();
    }

    fn set_guest_output_override(&mut self, size: Option<(i32, i32)>) {
        if self.guest_output_override == size {
            return;
        }
        self.guest_output_override = size;
        self.reconfigure_outputs();
    }

    fn sync_keyboard_focus(&mut self, serial: Serial) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let focus = self.focus_surface();
        if keyboard.current_focus() != focus {
            if FOCUS_LOG_COUNT.fetch_add(1, Ordering::Relaxed) < 24 {
                let info = focus
                    .as_ref()
                    .and_then(|s| {
                        let idx = self.toplevels.iter().position(|t| t.wl_surface() == s)?;
                        let size = Self::toplevel_buffer_size(s)
                            .map(|(w, h)| format!("{w}x{h}"))
                            .unwrap_or_else(|| "uncommitted".to_owned());
                        let peer = Self::surface_peer(s);
                        Some(format!("idx={idx}/{} size={size} {peer}", self.toplevels.len()))
                    })
                    .unwrap_or_else(|| "none".to_owned());
                crate::diag_log::info(&format!("lunet-wl: focus -> toplevel {info}"));
            }
            keyboard.set_focus(self, focus, serial);
        }
    }

    fn sync_pointer_focus_if_unset(&mut self, serial: Serial) {
        let Some(focus) = self.focus_surface() else {
            return;
        };
        let (gw, gh) = self.pointer_logical_size().unwrap_or((1280, 720));
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pointer.current_focus().as_ref() != Some(&focus) {
            let loc = pointer.current_location();
            let location = if loc.x == 0.0 && loc.y == 0.0 {
                (f64::from(gw) * 0.5, f64::from(gh) * 0.5).into()
            } else {
                loc
            };
            let event = MotionEvent {
                location,
                serial,
                time: self.now_ms(),
            };
            pointer.motion(self, Some((focus, (0.0, 0.0).into())), &event);
            pointer.frame(self);
        }
    }

    fn key(&mut self, evdev_code: u32, pressed: bool) {
        let serial = SERIAL_COUNTER.next_serial();
        self.sync_keyboard_focus(serial);
        self.sync_pointer_focus_if_unset(serial);
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        if INPUT_LOG_COUNT.fetch_add(1, Ordering::Relaxed) < 24 {
            crate::diag_log::info(&format!(
                "lunet-wl: input key pressed={pressed} kbd_focus={} toplevels={}",
                keyboard.current_focus().is_some(),
                self.toplevels.len(),
            ));
        }
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        let time = self.now_ms();
        // evdev scan codes are offset by 8 in the xkb keycode space.
        keyboard.input::<(), _>(self, Keycode::new(evdev_code + 8), state, serial, time, |_, _, _| {
            FilterResult::Forward
        });
    }

    pub fn cursor_hidden(&self) -> bool {
        self.cursor_hidden
    }

    fn pointer_motion(&mut self, x: f64, y: f64, motion: PointerMotion) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let (gx, gy) = map_host_to_guest(self.output_size, self.pointer_logical_size(), x, y);
        let new_loc: Point<f64, Logical> = (gx, gy).into();
        let prev_loc = pointer.current_location();
        let target = self.focus_surface();
        let same_focus = target.is_some() && target == pointer.current_focus();
        let time = self.now_ms();
        // Wine can enter relative mode as soon as it requests a pointer lock.
        // It then ignores wl_pointer.motion, but uses enter as an absolute
        // position. Start a new direct contact at the requested pixel before
        // its button press. Never break an existing drag or rebase a stick.
        let reenter = same_focus && motion == PointerMotion::Absolute && !pointer.is_grabbed()
            && target.as_ref().is_some_and(|surface| {
                with_pointer_constraint(surface, &pointer, |constraint| {
                    matches!(constraint.as_deref(), Some(PointerConstraint::Locked(_)))
                })
            });
        if reenter {
            let hidden = self.cursor_hidden;
            pointer.motion(self, None, &MotionEvent {
                location: new_loc,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            });
            // The transient leave resets Smithay's image to its default.
            self.cursor_hidden = hidden;
        }
        let focus = target.map(|s| (s, (0.0, 0.0).into()));
        let event = MotionEvent {
            location: new_loc,
            serial: SERIAL_COUNTER.next_serial(),
            time,
        };
        if INPUT_LOG_COUNT.fetch_add(1, Ordering::Relaxed) < 24 {
            crate::diag_log::info(&format!(
                "lunet-wl: input pointer host=({x:.1},{y:.1}) guest=({gx:.1},{gy:.1}) focus={} toplevels={}",
                focus.is_some(),
                self.toplevels.len(),
            ));
        }
        pointer.motion(self, focus.clone(), &event);
        // An enter already carries the full position. Replaying the jump as
        // relative motion would apply it twice in a locked client.
        if same_focus && !reenter {
            let dx = new_loc.x - prev_loc.x;
            let dy = new_loc.y - prev_loc.y;
            if dx != 0.0 || dy != 0.0 {
                pointer.relative_motion(
                    self,
                    focus,
                    &RelativeMotionEvent {
                        delta: (dx, dy).into(),
                        delta_unaccel: (dx, dy).into(),
                        utime: u64::from(time) * 1000,
                    },
                );
            }
        }
        pointer.frame(self);
    }

    fn pointer_button(&mut self, button: u32, pressed: bool) {
        let serial = SERIAL_COUNTER.next_serial();
        if pressed {
            self.sync_keyboard_focus(serial);
            self.sync_pointer_focus_if_unset(serial);
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let event = ButtonEvent {
            serial,
            time: self.now_ms(),
            button,
            state: if pressed { ButtonState::Pressed } else { ButtonState::Released },
        };
        pointer.button(self, &event);
        pointer.frame(self);
    }

    /// Wheel scroll in detents; positive y scrolls down, positive x scrolls right.
    fn pointer_axis(&mut self, steps_x: i32, steps_y: i32) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let mut frame = AxisFrame::new(self.now_ms()).source(AxisSource::Wheel);
        for (axis, steps) in [(Axis::Horizontal, steps_x), (Axis::Vertical, steps_y)] {
            if steps != 0 {
                frame = frame
                    .value(axis, f64::from(steps) * WHEEL_STEP_PIXELS)
                    .v120(axis, steps.saturating_mul(120));
            }
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }
    pub fn toplevels(&self) -> &[ToplevelSurface] {
        &self.toplevels
    }

    /// Only classify a window when its content is unambiguous. Keep client-supplied
    /// titles inside the compositor, out of session status and diagnostic logs.
    pub fn sole_toplevel_title_is(&self, expected: &str) -> bool {
        let [window] = self.toplevels.as_slice() else { return false };
        let root = window.wl_surface();
        Self::toplevel_buffer_size(root).is_some() && with_states(root, |states| {
            states.data_map.get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.title.as_deref() == Some(expected))
        })
    }

    pub fn commits(&self) -> u64 {
        self.commits
    }

    pub fn seat(&self) -> &Seat<Self> {
        &self.seat
    }
}

#[derive(Debug)]
pub enum ServerError {
    Display(String),
    Bind(String),
    Keyboard(String),
    Io(std::io::Error),
}

#[cfg(target_os = "android")]
pub(crate) fn monotonic_now() -> Duration {
    present_thread::monotonic_now()
}

/// A bound display plus its listening socket.
pub struct Server {
    display: Display<LunetCompositor>,
    socket: ListeningSocket,
    state: LunetCompositor,
}

impl Server {
    pub fn bind(plan: &SocketPlan) -> Result<Self, ServerError> {
        INPUT_LOG_COUNT.store(0, Ordering::Relaxed);
        FOCUS_LOG_COUNT.store(0, Ordering::Relaxed);
        let display = Display::<LunetCompositor>::new().map_err(|e| ServerError::Display(e.to_string()))?;
        let dh = display.handle();
        let compositor = CompositorState::new::<LunetCompositor>(&dh);
        // Advertise RGBA8/RGBX8 (`Abgr8888`/`Xbgr8888`) alongside the Wayland-mandatory
        // `Argb8888`/`Xrgb8888` so Mesa Wayland EGL (Zink + Kopper) can expose `AB24` configs
        // matching Android Gralloc4 zero-copy `lunet-host-export` scanout surfaces.
        let shm = ShmState::new::<LunetCompositor>(
            &dh,
            vec![wl_shm::Format::Abgr8888, wl_shm::Format::Xbgr8888],
        );
        let mut dmabuf_state = DmabufState::new();
        // Version 5 + zwp_linux_dmabuf_feedback_v1. v3 binders still work.
        let main_dev = dmabuf::GUEST_MAIN_DEVICE as _;
        // Mesa may select the first matching format regardless of tranche flags.
        // Keep the general Wayland path linear and negotiate host layouts on the socket.
        let dmabuf_feedback = DmabufFeedbackBuilder::new(main_dev, dmabuf::formats())
            .build()
            .expect("default linux-dmabuf feedback");
        let dmabuf_global = dmabuf_state
            .create_global_with_default_feedback::<LunetCompositor>(&dh, &dmabuf_feedback);
        let presentation = Presentation::new(&dh);
        let viewporter = ViewporterState::new::<LunetCompositor>(&dh);
        let output_manager = OutputManagerState::new_with_xdg_output::<LunetCompositor>(&dh);
        let relative_pointer = RelativePointerManagerState::new::<LunetCompositor>(&dh);
        let pointer_constraints = PointerConstraintsState::new::<LunetCompositor>(&dh);
        let render_scale = parse_render_scale(std::env::var(GUEST_RENDER_SCALE_ENV).ok().as_deref());
        let guest_output_override = guest_output_from_env();
        let initial_size = guest_output_override
            .map(|base| scaled_size(base, render_scale))
            .unwrap_or(DEFAULT_OUTPUT_SIZE);
        let output = Output::new(
            "lunet-0".to_owned(),
            PhysicalProperties { size: OUTPUT_PHYSICAL_MM.into(), subpixel: Subpixel::Unknown, make: "Lunet".to_owned(), model: "Android window".to_owned() },
        );
        let initial_refresh_mhz = initial_refresh_mhz_from_env();
        let default_mode = OutputMode { size: initial_size.into(), refresh: initial_refresh_mhz };
        output.change_current_state(Some(default_mode), None, None, Some((0, 0).into()));
        output.set_preferred(default_mode);
        let _output_global = output.create_global::<LunetCompositor>(&dh);
        let xdg = XdgShellState::new::<LunetCompositor>(&dh);
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "lunet");
        seat.add_keyboard(XkbConfig::default(), 200, 25)
            .map_err(|e| ServerError::Keyboard(e.to_string()))?;
        seat.add_pointer();
        let socket = ListeningSocket::bind_absolute(plan.socket_path())
            .map_err(|e| ServerError::Bind(e.to_string()))?;
        Ok(Self {
            display,
            socket,
            state: LunetCompositor {
                compositor,
                shm,
                dmabuf: dmabuf_state,
                _dmabuf_global: dmabuf_global,
                presentation,
                _viewporter: viewporter,
                _output_manager: output_manager,
                _relative_pointer: relative_pointer,
                _pointer_constraints: pointer_constraints,
                output,
                xdg,
                seat_state,
                seat,
                cursor_hidden: false,
                toplevels: Vec::new(),
                last_committed_toplevel: None,
                commits: 0,
                started: present_thread::monotonic_now(),
                output_size: None,
                render_scale,
                guest_output_override,
                windowed_input: false,
                refresh_mhz: initial_refresh_mhz,
                pacer: Pacer::with_fps_limit(crate::frame_limiter::fps_limit_from_env()),
                dirty: None,
                last_submitted_root: None,
                last_shm: None,
                presenter: None,
                buffer_leases: BufferLeases::new().map_err(ServerError::Io)?,
                spare: Vec::new(),
                report_batch: Vec::new(),
                reports: VecDeque::new(),
                frames: 0,
                dmabuf_frames: 0,
                last_copy_us: 0,
                last_present_us: 0,
                submitted: std::collections::VecDeque::new(),
                last_copy_to_post_us: 0,
                last_fw: 0,
                last_fh: 0,
                last_path: PresentPathTag::ACpu,
                last_why: "cpu",
                guest_commits: crate::windowed_rate::WindowedCountMeter::with_default_warmup(),
                frame_stats: lunet_pc_runtime::overlay::FrameStats::new(FRAME_WINDOW_LEN),
                occluded_callbacks: Vec::new(),
                occluded_flush_at: None,
                was_host_export_active: false,
                scanout_focus_pid: None,
            },
        })
        .inspect(|server| server.state.publish_guest_output())
    }

    /// Accept pending clients, dispatch their requests and flush replies once.
    pub fn dispatch(&mut self) -> Result<(), ServerError> {
        self.dispatch_with_input(|_| ())
    }

    /// Deliver host input to the current focus after processing client requests
    /// and before flushing events, without waiting for another client round trip.
    pub fn dispatch_with_input(
        &mut self,
        deliver: impl FnOnce(&mut Self),
    ) -> Result<(), ServerError> {
        while let Some(stream) = self.socket.accept().map_err(ServerError::Io)? {
            let data = Arc::new(ClientState::for_peer(&stream));
            self.display
                .handle()
                .insert_client(stream, data)
                .map_err(ServerError::Io)?;
        }
        self.display
            .dispatch_clients(&mut self.state)
            .map_err(ServerError::Io)?;
        self.state.collect_presents();
        self.state.flush_occluded_callbacks();
        self.state.engineering_maybe_submit_cpu_shm_fixture();
        deliver(self);
        self.display.flush_clients().map_err(ServerError::Io)?;
        Ok(())
    }

    /// Dispatch on activity or after at most `tick` until `keep_running` returns false.
    pub fn run(&mut self, tick: Duration, mut keep_running: impl FnMut(&LunetCompositor) -> bool) -> Result<(), ServerError> {
        while keep_running(&self.state) {
            self.dispatch()?;
            self.wait_for_activity(tick);
        }
        Ok(())
    }

    /// Start the present thread. Toplevel frames are copied for it and their frame callbacks
    /// complete after it presented them; replacing a presenter joins the previous thread first.
    /// The returned handle can also wake the loop for host input and Surface changes.
    pub fn attach_presenter(
        &mut self,
        presenter: impl FramePresenter,
    ) -> Result<CompositorWake, ServerError> {
        self.detach_presenter();
        let wake = self.state.buffer_leases.wake().clone();
        let thread = PresentThread::spawn(presenter, wake.clone()).map_err(ServerError::Io)?;
        self.state.presenter = Some(thread);
        Ok(wake)
    }

    /// Stop and join the present thread; frames still in flight complete without being shown
    /// so no client waits on a frame callback that would never fire.
    pub fn detach_presenter(&mut self) {
        let state = &mut self.state;
        let Some(thread) = state.presenter.take() else {
            return;
        };
        // Join before cancelling queued frames. SurfaceControl may still be
        // reading a previously submitted buffer after this worker exits.
        drop(thread);
        let leftover = state.buffer_leases.len();
        let max = state.buffer_leases.max();
        let avg_milli = state.buffer_leases.avg_milli();
        let samples = state.buffer_leases.samples();
        state.buffer_leases.presenter_stopped();
        state.presentation.stop();
        state.submitted.clear();
        let n = state.buffer_leases.len();
        crate::diag_log::info(&format!(
            "lunet-wl: buffer-lease stop n={n} end_before_drain={leftover} max={max} avg_milli={avg_milli} samples={samples}"
        ));
        let time = state.now_ms();
        state.pacer.reset_limiter();
        let pending = state.pacer.abandon_pending();
        for riders in state.pacer.drain_in_flight().into_iter().chain([pending]) {
            riders.callbacks.into_iter().for_each(|c| c.done(time));
            Presentation::discarded(riders.feedback);
        }
        for cb in state.occluded_callbacks.drain(..) {
            cb.done(time);
        }
        state.occluded_flush_at = None;
        state.was_host_export_active = false;
        state.dirty = None;
        state.last_submitted_root = None;
        state.last_shm = None;
        let _ = self.display.flush_clients();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Join the present thread before field drop tears down Display / lease maps.
        // detach_presenter is idempotent (presenter.take()).
        self.detach_presenter();
    }
}

impl Server {
    pub fn state(&self) -> &LunetCompositor {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut LunetCompositor {
        &mut self.state
    }

    /// Size new and existing toplevels to the Android window (xdg configure follows the Surface).
    pub fn set_output_size(&mut self, width: i32, height: i32) {
        self.state.set_output_size(width, height);
    }

    /// Override the guest render scale (same range as [`GUEST_RENDER_SCALE_ENV`]) and reconfigure.
    pub fn set_render_scale(&mut self, scale: f64) {
        self.state.render_scale = parse_render_scale(Some(&scale.to_string()));
        self.state.reconfigure_outputs();
    }

    /// Set or clear the compositor FPS ceiling (`None` = uncapped).
    pub fn set_fps_limit(&mut self, fps: Option<u32>) {
        self.state.set_fps_limit(fps);
    }

    /// Ask the present thread to invoke `FramePresenter::replay_last_frame` (used on Android
    /// Surface swaps so EGL replays without touching `ANativeWindow_lock` on the UI thread).
    pub fn request_present_replay(&self) {
        if let Some(thread) = &self.state.presenter {
            thread.request_replay();
        }
    }

    /// Override the guest logical size used for `wl_output` and xdg configure.
    /// `None` returns to "follow the Android window". Present still letterboxes
    /// onto the window reported by the presenter.
    pub fn set_guest_output_override(&mut self, size: Option<(i32, i32)>) {
        self.state.set_guest_output_override(size);
    }

    /// The same target that the next injected key would select.
    pub fn keyboard_target(&self) -> Option<ObjectId> {
        self.state.focus_surface().map(|surface| surface.id())
    }

    /// Deliver an evdev key (`KEY_*` code) to the focused toplevel.
    pub fn inject_key(&mut self, evdev_code: u32, pressed: bool) {
        self.state.key(evdev_code, pressed);
    }

    /// Acknowledged Android window pixels and the input that produced them.
    pub fn inject_pointer_motion(&mut self, x: f64, y: f64, motion: PointerMotion) {
        self.state.pointer_motion(x, y, motion);
    }

    /// Linux `BTN_*` button code.
    pub fn inject_pointer_button(&mut self, button: u32, pressed: bool) {
        self.state.pointer_button(button, pressed);
    }

    /// Wheel scroll in detents (positive = down / right).
    pub fn inject_pointer_axis(&mut self, steps_x: i32, steps_y: i32) {
        if steps_x != 0 || steps_y != 0 {
            self.state.pointer_axis(steps_x, steps_y);
        }
    }

    /// Install an XKB text-v1 keymap and send a fresh keymap fd to clients.
    pub fn set_keyboard_keymap(&mut self, keymap: String) -> Result<(), ServerError> {
        let Some(keyboard) = self.state.seat.get_keyboard() else {
            return Err(ServerError::Keyboard("no keyboard".into()));
        };
        keyboard
            .set_keymap_from_string(&mut self.state, keymap)
            .map_err(|_| ServerError::Keyboard("bad keymap".into()))
    }

    /// Currently pressed keys as XKB keycodes (evdev + 8).
    pub fn pressed_xkb_codes(&self) -> Vec<u32> {
        let Some(keyboard) = self.state.seat.get_keyboard() else {
            return Vec::new();
        };
        keyboard
            .pressed_keys()
            .into_iter()
            .map(|code| u32::from(code))
            .collect()
    }
}

impl CompositorHandler for LunetCompositor {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ClientState>()
            .expect("every client is inserted with ClientState")
            .compositor
    }

    fn commit(&mut self, surface: &WlSurface) {
        self.commits += 1;
        self.consume_commit(surface);
    }
}

impl BufferHandler for LunetCompositor {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for LunetCompositor {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}

impl DmabufHandler for LunetCompositor {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }

    /// Accept the buffers the CPU copy can read; anything else fails the import so the client
    /// falls back to another format or modifier.
    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, buffer: Dmabuf, notifier: ImportNotifier) {
        match dmabuf::import_reject(&buffer) {
            None => {
                let _ = notifier.successful::<Self>();
            }
            Some(kind) => {
                // smithay 0.7 create_dmabuf only checks that the fourcc is in the advertised
                // map; it does not reject an unadvertised modifier, and there is no handler
                // hook on params.add. ImportNotifier::invalid_format still posts code 4 on
                // the params object during create/create_immed, so clients do not get code 7.
                crate::diag_log::info(&dmabuf::describe_dmabuf_reject(&buffer));
                match kind {
                    dmabuf::ImportReject::InvalidFormat => notifier.invalid_format(),
                    dmabuf::ImportReject::Unsupported => notifier.failed(),
                }
            }
        }
    }
}

impl XdgShellHandler for LunetCompositor {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.configure_toplevel(&surface);
        let peer = Self::surface_peer(surface.wl_surface());
        self.toplevels.push(surface);
        crate::diag_log::info(&format!(
            "lunet-wl: toplevel new count={} {peer}",
            self.toplevels.len()
        ));
        let serial = SERIAL_COUNTER.next_serial();
        self.sync_keyboard_focus(serial);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        let _ = surface.send_configure();
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: WlSeat, _serial: Serial) {}

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        surface.send_repositioned(token);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if self.last_committed_toplevel.as_ref() == Some(surface.wl_surface()) {
            self.last_committed_toplevel = None;
        }
        self.toplevels.retain(|t| t != &surface);
        crate::diag_log::info(&format!(
            "lunet-wl: toplevel destroyed count={}",
            self.toplevels.len()
        ));
        let serial = SERIAL_COUNTER.next_serial();
        self.sync_keyboard_focus(serial);
        self.unmap_toplevel(surface.wl_surface());
    }
}

impl SeatHandler for LunetCompositor {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_hidden = matches!(image, CursorImageStatus::Hidden);
    }
}

#[cfg(test)]
mod frame_pacing_tests;

#[cfg(test)]
mod tests {
    use std::io::{IoSlice, Read, Write};
    use std::mem::MaybeUninit;
    use std::os::fd::{AsFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    use smithay::reexports::rustix;
    use smithay::reexports::rustix::net::{
        SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg,
    };

    use super::{DEFAULT_REFRESH_MHZ, PixelSwizzle, Server, pack_pixel_rows, parse_initial_refresh_mhz};
    use crate::socket::SocketPlan;

    /// One decoded server event: object id, opcode, argument bytes.
    pub(super) type Event = (u32, u16, Vec<u8>);

    /// Encode one request; `args` are 32-bit words (strings already padded by `string_arg`).
    pub(super) fn request(object: u32, opcode: u16, args: &[u32]) -> Vec<u8> {
        let size = 8 + args.len() * 4;
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&object.to_ne_bytes());
        out.extend_from_slice(&(((size as u32) << 16) | u32::from(opcode)).to_ne_bytes());
        for arg in args {
            out.extend_from_slice(&arg.to_ne_bytes());
        }
        out
    }

    fn string_arg(value: &str) -> Vec<u32> {
        let mut bytes = value.as_bytes().to_vec();
        bytes.push(0);
        let mut words = vec![bytes.len() as u32];
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        words.extend(
            bytes
                .chunks(4)
                .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])),
        );
        words
    }

    /// Minimal raw Wayland client: the crate has no client library and the lock stays unchanged.
    pub(super) struct WireClient {
        stream: UnixStream,
        inbox: Vec<u8>,
        next_id: u32,
    }

    impl WireClient {
        pub(super) fn new_id(&mut self) -> u32 {
            self.next_id += 1;
            self.next_id
        }

        pub(super) fn send(&mut self, bytes: &[u8]) {
            self.stream.write_all(bytes).expect("send request");
        }

        pub(super) fn send_with_fd(&mut self, bytes: &[u8], fd: &OwnedFd) {
            let fds = [fd.as_fd()];
            let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = SendAncillaryBuffer::new(&mut space);
            assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
            let sent = sendmsg(
                &self.stream,
                &[IoSlice::new(bytes)],
                &mut control,
                SendFlags::empty(),
            )
            .expect("sendmsg with fd");
            assert_eq!(sent, bytes.len());
        }

        /// Read a complete event already on the wire without pumping the server.
        fn next_event(&mut self) -> Option<Event> {
            loop {
                if self.inbox.len() >= 8 {
                    let object = u32::from_ne_bytes(self.inbox[0..4].try_into().unwrap());
                    let word = u32::from_ne_bytes(self.inbox[4..8].try_into().unwrap());
                    let size = (word >> 16) as usize;
                    assert!(size >= 8 && size.is_multiple_of(4));
                    if self.inbox.len() >= size {
                        let event = (object, word as u16, self.inbox[8..size].to_vec());
                        self.inbox.drain(..size);
                        assert!(
                            event.0 != 1 || event.1 != 0,
                            "wl_display.error: {:?}",
                            event.2
                        );
                        return Some(event);
                    }
                }
                let mut buf = [0u8; 4096];
                match self.stream.read(&mut buf) {
                    Ok(0) => panic!("server closed the connection"),
                    Ok(n) => self.inbox.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return None,
                    Err(e) => panic!("read: {e}"),
                }
            }
        }

        fn roundtrip(&mut self, server: &mut Server) -> Vec<Event> {
            let sync = self.new_id();
            self.send(&request(1, 0, &[sync]));
            let mut events = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                server.dispatch().expect("dispatch");
                while let Some(event) = self.next_event() {
                    let done = event.0 == sync && event.1 == 0;
                    events.push(event);
                    if done {
                        return events;
                    }
                }
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                assert!(!remaining.is_zero(), "roundtrip timed out: {events:?}");
                server.wait_for_activity(remaining.min(Duration::from_millis(5)));
            }
        }
    }

    pub(super) fn has(events: &[Event], object: u32, opcode: u16) -> bool {
        events.iter().any(|e| e.0 == object && e.1 == opcode)
    }

    mod buffer_lease_wire_tests;
    mod keyboard_wire_tests;
    mod pointer_wire_tests;

    #[test]
    fn delayed_drain_preserves_real_frame_intervals_across_rendered_windows() {
        use crate::frame_transfer::{HostPresents, TransferTracker};
        use lunet_pc_runtime::host_export_swapchain::FrameCopy;

        let mut harness = Harness::new("host-cadence");
        let state = harness.server.state_mut();
        let tracker = TransferTracker::default();
        let real = Some(FrameCopy::Direct);
        for (ms, source) in [(0, real), (16, real), (24, None), (48, real), (1024, real)] {
            tracker.record_host_post(
                source,
                1,
                (1280, 720),
                20,
                state.started + Duration::from_millis(ms),
            );
        }
        let mut batch = HostPresents::default();
        assert!(tracker.take_host_presents(&mut batch));
        state.record_host_export_presents(&batch);
        assert_eq!(state.frames, 5);
        assert_eq!(state.guest_content_commits(), 3);
        let windows = state.guest_commits.take_windows(2016);
        assert_eq!(windows.len(), 2);
        assert_eq!((windows[0].count, windows[0].max_gap_ms), (2, 32));
        assert_eq!((windows[1].count, windows[1].max_gap_ms), (1, 976));
    }

    /// A plain (role-less, non-toplevel) surface must still get `wl_callback.done` for every
    /// commit and `wl_buffer.release` for the buffer a later commit replaces.
    #[test]
    fn commit_completes_frame_callbacks_and_releases_replaced_buffer() {
        let dir = std::env::temp_dir().join(format!("lunet-wl-commit-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("runtime dir");
        let plan = SocketPlan::new(&dir).expect("socket plan");
        let _ = std::fs::remove_file(plan.socket_path());
        let mut server = Server::bind(&plan).expect("bind");
        let stream = UnixStream::connect(plan.socket_path()).expect("connect");
        stream.set_nonblocking(true).expect("nonblocking");
        let mut client = WireClient {
            stream,
            inbox: Vec::new(),
            next_id: 1,
        };

        let registry = client.new_id();
        client.send(&request(1, 1, &[registry]));
        let events = client.roundtrip(&mut server);
        let mut globals = Vec::new();
        for (object, opcode, args) in &events {
            if *object == registry && *opcode == 0 {
                let name = u32::from_ne_bytes(args[0..4].try_into().unwrap());
                let len = u32::from_ne_bytes(args[4..8].try_into().unwrap()) as usize;
                let interface = String::from_utf8_lossy(&args[8..8 + len - 1]).into_owned();
                globals.push((name, interface));
            }
        }
        let global = |interface: &str| {
            globals
                .iter()
                .find(|(_, i)| i == interface)
                .map(|(n, _)| *n)
                .unwrap_or_else(|| panic!("{interface} not advertised: {globals:?}"))
        };
        let bind = |client: &mut WireClient, interface: &str, version: u32| {
            let id = client.new_id();
            let mut args = vec![global(interface)];
            args.extend(string_arg(interface));
            args.extend([version, id]);
            client.send(&request(registry, 0, &args));
            id
        };
        // The standard linux-dmabuf (v3) and presentation-time globals are advertised.
        global("zwp_linux_dmabuf_v1");
        global("wp_presentation");
        global("wp_viewporter");
        global("wl_output");
        global("zxdg_output_manager_v1");
        let compositor = bind(&mut client, "wl_compositor", 4);
        let shm = bind(&mut client, "wl_shm", 1);

        // Two 2x2 XRGB8888 buffers in one pool.
        let memfd =
            rustix::fs::memfd_create("lunet-wl-commit-test", rustix::fs::MemfdFlags::CLOEXEC)
                .expect("memfd");
        rustix::fs::ftruncate(&memfd, 32).expect("ftruncate");
        let pool = client.new_id();
        client.send_with_fd(&request(shm, 0, &[pool, 32]), &memfd);
        let first = client.new_id();
        client.send(&request(pool, 0, &[first, 0, 2, 2, 8, 1]));
        let second = client.new_id();
        client.send(&request(pool, 0, &[second, 16, 2, 2, 8, 1]));
        let surface = client.new_id();
        client.send(&request(compositor, 0, &[surface]));

        let frame1 = client.new_id();
        client.send(&request(surface, 1, &[first, 0, 0]));
        client.send(&request(surface, 3, &[frame1]));
        client.send(&request(surface, 6, &[]));
        let events = client.roundtrip(&mut server);
        assert!(
            has(&events, frame1, 0),
            "first commit: no frame done in {events:?}"
        );

        let frame2 = client.new_id();
        client.send(&request(surface, 1, &[second, 0, 0]));
        client.send(&request(surface, 3, &[frame2]));
        client.send(&request(surface, 6, &[]));
        let events = client.roundtrip(&mut server);
        assert!(
            has(&events, frame2, 0),
            "second commit: no frame done in {events:?}"
        );
        assert!(
            has(&events, first, 0),
            "replaced buffer not released in {events:?}"
        );
        assert!(
            !has(&events, second, 0),
            "current buffer released while still attached"
        );
        assert_eq!(server.state().commits(), 2);
        let _ = std::fs::remove_file(plan.socket_path());
        let _ = std::fs::remove_dir(&dir);
    }

    /// A connected raw client with its registry globals (`name`, `interface`).
    pub(super) struct Harness {
        pub(super) server: Server,
        pub(super) client: WireClient,
        registry: u32,
        globals: Vec<(u32, String)>,
        dir: std::path::PathBuf,
        socket: std::path::PathBuf,
    }

    impl Harness {
        pub(super) fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("lunet-wl-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("runtime dir");
            let plan = SocketPlan::new(&dir).expect("socket plan");
            let socket = plan.socket_path().to_path_buf();
            let _ = std::fs::remove_file(&socket);
            let mut server = Server::bind(&plan).expect("bind");
            let stream = UnixStream::connect(&socket).expect("connect");
            stream.set_nonblocking(true).expect("nonblocking");
            let mut client = WireClient { stream, inbox: Vec::new(), next_id: 1 };
            let registry = client.new_id();
            client.send(&request(1, 1, &[registry]));
            let mut globals = Vec::new();
            for (object, opcode, args) in client.roundtrip(&mut server) {
                if object == registry && opcode == 0 {
                    let name = u32::from_ne_bytes(args[0..4].try_into().unwrap());
                    let len = u32::from_ne_bytes(args[4..8].try_into().unwrap()) as usize;
                    globals.push((name, String::from_utf8_lossy(&args[8..8 + len - 1]).into_owned()));
                }
            }
            Self { server, client, registry, globals, dir, socket }
        }

        pub(super) fn bind(&mut self, interface: &str, version: u32) -> u32 {
            let name = self
                .globals
                .iter()
                .find(|(_, i)| i == interface)
                .map(|(n, _)| *n)
                .unwrap_or_else(|| panic!("{interface} not advertised"));
            let id = self.client.new_id();
            let mut args = vec![name];
            args.extend(string_arg(interface));
            args.extend([version, id]);
            self.client.send(&request(self.registry, 0, &args));
            id
        }

        pub(super) fn roundtrip(&mut self) -> Vec<Event> {
            self.client.roundtrip(&mut self.server)
        }

        fn configured_toplevel(&mut self, compositor: u32, wm_base: u32) -> u32 {
            let root = self.client.new_id();
            self.client.send(&request(compositor, 0, &[root]));
            let xdg_surface = self.client.new_id();
            self.client.send(&request(wm_base, 2, &[xdg_surface, root]));
            let toplevel = self.client.new_id();
            self.client.send(&request(xdg_surface, 1, &[toplevel]));
            self.client.send(&request(root, 6, &[]));
            let serial = self
                .roundtrip()
                .iter()
                .find(|e| e.0 == xdg_surface && e.1 == 0)
                .map(|e| u32_at(&e.2, 0))
                .expect("xdg_surface.configure");
            self.client.send(&request(xdg_surface, 4, &[serial]));
            root
        }

        /// Keep driving the protocol while the presenter completes work asynchronously.
        pub(super) fn dispatch_until(&mut self, ready: impl Fn(&[Event]) -> bool) -> Vec<Event> {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut events = Vec::new();
            loop {
                events.extend(self.roundtrip());
                if ready(&events) {
                    return events;
                }
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                assert!(
                    !remaining.is_zero(),
                    "timed out waiting for events: {events:?}"
                );
                self.server
                    .wait_for_activity(remaining.min(Duration::from_millis(5)));
            }
        }

        /// Attach a presenter that shows every frame at once and reports its size.
        pub(super) fn attach_recorder(&mut self) -> std::sync::mpsc::Receiver<(u32, u32)> {
            struct Recorder(std::sync::mpsc::Sender<(u32, u32)>);
            impl super::FramePresenter for Recorder {
                fn present(&mut self, frame: &mut super::PresentFrame) -> super::PresentOutcome {
                    let _ = self.0.send((frame.width(), frame.height()));
                    super::PresentOutcome::Shown {
                        window: (frame.width(), frame.height()),
                        refresh: None,
                        present_us: 0,
                        path: super::PresentPathTag::ACpu,
                        why: "cpu",
                    }
                }
            }
            let (tx, rx) = std::sync::mpsc::channel();
            self.server.attach_presenter(Recorder(tx)).expect("present thread");
            rx
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket);
            let _ = std::fs::remove_dir(&self.dir);
        }
    }

    pub(super) fn u32_at(args: &[u8], word: usize) -> u32 {
        u32::from_ne_bytes(args[word * 4..word * 4 + 4].try_into().unwrap())
    }

    /// Wine's layout: an xdg toplevel carrying a GDI shm buffer with a desync subsurface that
    /// holds the swapchain image. The presented frame must be the subsurface's buffer; a toplevel
    /// without a buffer-holding child presents its own buffer.
    #[test]
    fn toplevel_presents_its_buffer_holding_subsurface() {
        let mut h = Harness::new("subsurface-test");
        let presented = h.attach_recorder();
        let compositor = h.bind("wl_compositor", 4);
        let subcompositor = h.bind("wl_subcompositor", 1);
        let shm = h.bind("wl_shm", 1);
        let wm_base = h.bind("xdg_wm_base", 2);

        // Pool: two 4x2 root buffers (32 bytes each) then a 2x1 child buffer (8 bytes), XRGB8888.
        let memfd = rustix::fs::memfd_create("lunet-wl-subsurface-test", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd");
        rustix::fs::ftruncate(&memfd, 72).expect("ftruncate");
        let pool = h.client.new_id();
        h.client.send_with_fd(&request(shm, 0, &[pool, 72]), &memfd);
        let root_buffer = h.client.new_id();
        h.client.send(&request(pool, 0, &[root_buffer, 0, 4, 2, 16, 1]));
        let root_buffer2 = h.client.new_id();
        h.client.send(&request(pool, 0, &[root_buffer2, 32, 4, 2, 16, 1]));
        let child_buffer = h.client.new_id();
        h.client.send(&request(pool, 0, &[child_buffer, 64, 2, 1, 8, 1]));

        let root = h.configured_toplevel(compositor, wm_base);

        // Root alone: its own buffer is presented.
        h.client.send(&request(root, 1, &[root_buffer, 0, 0]));
        h.client.send(&request(root, 6, &[]));
        h.roundtrip();
        h.client.send(&request(root, 1, &[root_buffer2, 0, 0]));
        h.client.send(&request(root, 2, &[0, 0, 4, 2]));
        h.client.send(&request(root, 6, &[]));
        h.roundtrip();
        assert_eq!(presented.recv_timeout(Duration::from_secs(5)), Ok((4, 2)), "root frame");
        let display = h.server.state().guest_logical_size();
        assert_eq!(h.server.state().pointer_logical_size(), display);
        h.server.state_mut().set_windowed_input(true);
        assert_eq!(h.server.state().pointer_logical_size(), Some((4, 2)));

        // Desync subsurface with a buffer: it becomes the presented surface.
        let child = h.client.new_id();
        h.client.send(&request(compositor, 0, &[child]));
        let subsurface = h.client.new_id();
        h.client.send(&request(subcompositor, 1, &[subsurface, child, root]));
        h.client.send(&request(subsurface, 5, &[]));
        let callback = h.client.new_id();
        h.client.send(&request(child, 1, &[child_buffer, 0, 0]));
        h.client.send(&request(child, 3, &[callback]));
        h.client.send(&request(child, 6, &[]));
        h.dispatch_until(|events| has(events, callback, 0));
        let children: Vec<_> = presented
            .try_iter()
            .filter(|size| *size != (4, 2))
            .collect();
        assert_eq!(children, [(2, 1)], "subsurface frame");
        assert_eq!(h.server.state().pointer_logical_size(), Some((2, 1)));
        assert_eq!(h.server.state().guest_logical_size(), display);
        h.server.state_mut().set_windowed_input(false);
        assert_eq!(h.server.state().pointer_logical_size(), display);
        h.roundtrip();
        assert!(presented.recv_timeout(Duration::from_millis(50)).is_err(), "frame presented twice");
    }

    #[test]
    fn synchronized_child_visibility_changes_only_with_the_parent_commit() {
        use super::LunetCompositor;

        let mut h = Harness::new("sync-child-alpha");
        let compositor = h.bind("wl_compositor", 4);
        let subcompositor = h.bind("wl_subcompositor", 1);
        let shm = h.bind("wl_shm", 1);
        let wm_base = h.bind("xdg_wm_base", 2);
        let root = h.configured_toplevel(compositor, wm_base);
        let window = h.server.state().toplevels()[0].wl_surface().clone();
        let child = h.client.new_id();
        let subsurface = h.client.new_id();
        h.client.send(&request(compositor, 0, &[child]));
        h.client.send(&request(subcompositor, 1, &[subsurface, child, root]));

        // Two ARGB8888 images differing only in the final pixel's alpha.
        let bytes: u32 = 320 * 200 * 4;
        let fd = rustix::fs::memfd_create("lunet-alpha", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, u64::from(2 * bytes)).unwrap();
        assert_eq!(rustix::io::pwrite(&fd, &[255], u64::from(2 * bytes - 1)).unwrap(), 1);
        let pool = h.client.new_id();
        let clear = h.client.new_id();
        let drawn = h.client.new_id();
        h.client.send_with_fd(&request(shm, 0, &[pool, 2 * bytes]), &fd);
        h.client.send(&request(pool, 0, &[clear, 0, 320, 200, 320 * 4, 0]));
        h.client.send(&request(pool, 0, &[drawn, bytes, 320, 200, 320 * 4, 0]));

        let mut previous = false;
        for (buffer, visible) in [(clear, false), (drawn, true), (clear, false)] {
            let callback = h.client.new_id();
            h.client.send(&request(child, 1, &[buffer, 0, 0]));
            h.client.send(&request(child, 3, &[callback]));
            h.client.send(&request(child, 6, &[]));
            assert!(!has(&h.roundtrip(), callback, 0));
            assert_eq!(LunetCompositor::has_visible_primary_buffer(&window), previous);

            // An attachment without damage must also replace the cached alpha result.
            h.client.send(&request(root, 6, &[]));
            assert!(has(&h.roundtrip(), callback, 0));
            let active = LunetCompositor::presentable_surface(&window);
            super::with_states(&active, |states| {
                let alpha = states.data_map.get::<super::ShmTransparency>().unwrap();
                assert_eq!(alpha.get_or_scan(|| panic!("alpha was not cached")), !visible);
            });
            assert_eq!(LunetCompositor::has_visible_primary_buffer(&window), visible);
            previous = visible;
        }
    }

    /// `wl_output` advertises the default mode on bind and the Android window size after
    /// `set_output_size`; `zxdg_output_v1` reports the logical size.
    #[test]
    fn output_mode_follows_set_output_size() {
        let mut h = Harness::new("output-test");
        let output = h.bind("wl_output", 4);
        let xdg_output_manager = h.bind("zxdg_output_manager_v1", 3);
        let xdg_output = h.client.new_id();
        h.client.send(&request(xdg_output_manager, 1, &[xdg_output, output]));
        let events = h.roundtrip();
        let current_mode = |events: &[Event]| {
            events
                .iter()
                .filter(|e| e.0 == output && e.1 == 1 && u32_at(&e.2, 0) & 1 == 1)
                .map(|e| (u32_at(&e.2, 1) as i32, u32_at(&e.2, 2) as i32))
                .last()
        };
        assert_eq!(current_mode(&events), Some(super::DEFAULT_OUTPUT_SIZE));
        assert!(has(&events, output, 2), "no wl_output.done in {events:?}");

        h.server.set_output_size(1280, 720);
        let events = h.roundtrip();
        assert_eq!(current_mode(&events), Some((1280, 720)));
        let logical = events
            .iter()
            .filter(|e| e.0 == xdg_output && e.1 == 1)
            .map(|e| (u32_at(&e.2, 0) as i32, u32_at(&e.2, 1) as i32))
            .last();
        assert_eq!(logical, Some((1280, 720)));

        // Unchanged size: no new mode event.
        h.server.set_output_size(1280, 720);
        let events = h.roundtrip();
        assert_eq!(current_mode(&events), None);
    }

    #[test]
    fn render_scale_parses_clamps_and_maps_pointer() {
        use crate::guest_output::{guest_point, map_host_to_guest, parse_guest_output, parse_render_scale, scaled_size};
        assert_eq!(parse_render_scale(None), 1.0);
        assert_eq!(parse_render_scale(Some(" 0.5 ")), 0.5);
        for bad in ["", "x", "0", "0.1", "1.5", "NaN", "inf"] {
            assert_eq!(parse_render_scale(Some(bad)), 1.0, "{bad}");
        }
        assert_eq!(scaled_size((2322, 1038), 1.0), (2322, 1038));
        assert_eq!(scaled_size((2322, 1038), 0.5), (1161, 519));
        assert_eq!(guest_point(Some((2322, 1038)), 0.5, 2322.0, 1038.0), (1161.0, 519.0));
        assert_eq!(guest_point(Some((2322, 1038)), 1.0, 10.0, 20.0), (10.0, 20.0));
        assert_eq!(guest_point(None, 0.5, 10.0, 20.0), (10.0, 20.0));
        assert_eq!(parse_guest_output(None, Some("800")), None);
        assert_eq!(parse_guest_output(Some("1280"), Some("800")), Some((1280, 800)));
        assert_eq!(parse_guest_output(Some(" 1280 "), Some("800")), Some((1280, 800)));
        assert_eq!(parse_guest_output(Some("32"), Some("800")), None);
        assert_eq!(parse_guest_output(Some("1280"), Some("x")), None);
        assert_eq!(
            map_host_to_guest(Some((2322, 1038)), Some((1280, 800)), 2322.0, 1038.0),
            (1280.0, 800.0)
        );
    }

    /// Toplevels are configured at the scaled output size and follow scale changes.
    #[test]
    fn toplevel_configure_uses_render_scale() {
        let mut h = Harness::new("render-scale-test");
        let compositor = h.bind("wl_compositor", 4);
        let wm_base = h.bind("xdg_wm_base", 2);
        let root = h.client.new_id();
        h.client.send(&request(compositor, 0, &[root]));
        let xdg_surface = h.client.new_id();
        h.client.send(&request(wm_base, 2, &[xdg_surface, root]));
        let toplevel = h.client.new_id();
        h.client.send(&request(xdg_surface, 1, &[toplevel]));
        h.client.send(&request(root, 6, &[]));
        h.roundtrip();
        let configured = |events: &[Event]| {
            events
                .iter()
                .filter(|e| e.0 == toplevel && e.1 == 0)
                .map(|e| (u32_at(&e.2, 0) as i32, u32_at(&e.2, 1) as i32))
                .last()
        };
        h.server.set_render_scale(0.5);
        h.server.set_output_size(2322, 1038);
        assert_eq!(configured(&h.roundtrip()), Some((1161, 519)));
        h.server.set_render_scale(1.0);
        assert_eq!(configured(&h.roundtrip()), Some((2322, 1038)));
    }

    /// A guest logical size (1280x800) must win over the Android window (2322x1038)
    /// for both `wl_output` and xdg configure, so Steam/Xwayland stay at the viewport
    /// instead of being resized after configure.
    #[test]
    fn guest_output_override_configures_viewport_not_window() {
        let mut h = Harness::new("guest-output-override");
        let compositor = h.bind("wl_compositor", 4);
        let wm_base = h.bind("xdg_wm_base", 2);
        let output = h.bind("wl_output", 4);
        let root = h.client.new_id();
        h.client.send(&request(compositor, 0, &[root]));
        let xdg_surface = h.client.new_id();
        h.client.send(&request(wm_base, 2, &[xdg_surface, root]));
        let toplevel = h.client.new_id();
        h.client.send(&request(xdg_surface, 1, &[toplevel]));
        h.client.send(&request(root, 6, &[]));
        h.roundtrip();
        let current_mode = |events: &[Event]| {
            events
                .iter()
                .filter(|e| e.0 == output && e.1 == 1 && u32_at(&e.2, 0) & 1 == 1)
                .map(|e| (u32_at(&e.2, 1) as i32, u32_at(&e.2, 2) as i32))
                .last()
        };
        let configured = |events: &[Event]| {
            events
                .iter()
                .filter(|e| e.0 == toplevel && e.1 == 0)
                .map(|e| (u32_at(&e.2, 0) as i32, u32_at(&e.2, 1) as i32))
                .last()
        };
        h.server.set_guest_output_override(Some((1280, 800)));
        h.server.set_output_size(2322, 1038);
        let events = h.roundtrip();
        assert_eq!(current_mode(&events), Some((1280, 800)));
        assert_eq!(configured(&events), Some((1280, 800)));

        // Display reporting 120 Hz on the first presented frame must keep the guest override
        // (1280x800) rather than reverting wl_output to the raw Android window (2322x1038).
        h.server.state_mut().set_refresh(Duration::from_nanos(8_333_333));
        let events = h.roundtrip();
        assert_eq!(current_mode(&events), Some((1280, 800)));
        assert!(
            events.iter().any(|e| e.0 == output && e.1 == 1 && u32_at(&e.2, 3) >= 119_000),
            "expected ~120Hz wl_output.mode event, got {events:?}"
        );

        // Render scale also applies to wl_output mode and survives subsequent refresh updates.
        h.server.set_render_scale(0.5);
        let events = h.roundtrip();
        assert_eq!(current_mode(&events), Some((640, 400)));
        assert_eq!(configured(&events), Some((640, 400)));
        h.server.state_mut().set_refresh(Duration::from_nanos(11_111_111));
        let events = h.roundtrip();
        assert_eq!(current_mode(&events), Some((640, 400)));

        h.server.set_render_scale(1.0);
        h.server.set_guest_output_override(None);
        let events = h.roundtrip();
        assert_eq!(current_mode(&events), Some((2322, 1038)));
        assert_eq!(configured(&events), Some((2322, 1038)));
    }

    #[test]
    fn empty_reports_leave_space_for_the_in_flight_shm_pool() {
        let mut spare = Vec::new();
        super::recycle_buffer(&mut spare, Vec::new());
        assert!(spare.is_empty());
        for i in 0..=super::pacing::MAX_IN_FLIGHT {
            super::recycle_buffer(&mut spare, vec![i as u8; 4]);
        }
        assert_eq!(spare.len(), super::pacing::MAX_IN_FLIGHT);
        for (i, buffer) in spare.iter().enumerate() {
            assert_eq!(buffer, &[i as u8; 4]);
        }
    }

    #[test]
    fn xrgb_rows_pack_tight_without_swizzle_and_skip_stride_padding() {
        // Two pixels per row, stride padded to 12 bytes; pack keeps B,G,R,X bytes.
        let src = [
            1, 2, 3, 0, 4, 5, 6, 0, 9, 9, 9, 9, //
            7, 8, 9, 0, 10, 11, 12, 0,
        ];
        let packed = pack_pixel_rows(&src, 2, 2, 12, false, Vec::new()).expect("pack");
        assert_eq!(
            packed,
            vec![1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0, 10, 11, 12, 0]
        );
        assert_eq!(
            PixelSwizzle::Bgrx.to_rgba([1, 2, 3, 0]),
            [3, 2, 1, 0xFF]
        );
        assert!(pack_pixel_rows(&src, 2, 3, 12, false, Vec::new()).is_none());
    }

    /// Globals gamescope 3.17's nested Wayland backend binds in `CWaylandBackend::Init` before
    /// anything else, with the minimum version it accepts. Any one missing is the K50 failure
    /// "xdg_backend: Couldn't create Wayland objects" (gamescope exits rc=1).
    const GAMESCOPE_REQUIRED_GLOBALS: [(&str, u32); 9] = [
        ("wl_compositor", 4),
        ("wl_subcompositor", 1),
        ("xdg_wm_base", 1),
        ("zwp_linux_dmabuf_v1", 3),
        ("wp_viewporter", 1),
        ("wp_presentation", 1),
        ("zwp_relative_pointer_manager_v1", 1),
        ("zwp_pointer_constraints_v1", 1),
        ("wl_shm", 1),
    ];

    /// `(name, interface, version)` of every `wl_registry.global` event for `registry`.
    fn registry_globals(events: &[Event], registry: u32) -> Vec<(u32, String, u32)> {
        let mut out = Vec::new();
        for (object, opcode, args) in events {
            if *object == registry && *opcode == 0 {
                let name = u32::from_ne_bytes(args[0..4].try_into().unwrap());
                let len = u32::from_ne_bytes(args[4..8].try_into().unwrap()) as usize;
                let interface = String::from_utf8_lossy(&args[8..8 + len - 1]).into_owned();
                let at = 8 + len.next_multiple_of(4);
                let version = u32::from_ne_bytes(args[at..at + 4].try_into().unwrap());
                out.push((name, interface, version));
            }
        }
        out
    }

    #[test]
    fn dmabuf_feedback_keeps_host_layouts_out_of_the_guest_registry() {
        let mut h = Harness::new("dmabuf-feedback");
        // v3 clients get a list of explicit format/modifier pairs.
        let legacy = h.bind("zwp_linux_dmabuf_v1", 3);
        let mut pairs: Vec<_> = h
            .roundtrip()
            .into_iter()
            .filter(|(object, opcode, _)| *object == legacy && *opcode == 1)
            .map(|(_, _, args)| {
                let code: [u8; 4] = args[..4].try_into().unwrap();
                assert_eq!(&args[4..], &[0; 8]);
                code
            })
            .collect();
        pairs.sort();
        assert_eq!(pairs, [*b"AB24", *b"AR24", *b"XB24", *b"XR24"]);

        let linux = h.bind("zwp_linux_dmabuf_v1", 5);
        let feedback = h.client.new_id();
        h.client.send(&request(linux, 2, &[feedback])); // get_default_feedback
        let events: Vec<_> = h
            .roundtrip()
            .into_iter()
            .filter(|(object, _, _)| *object == feedback)
            .collect();
        let fields = |opcode: u16| {
            events
                .iter()
                .filter(move |(_, op, _)| *op == opcode)
                .map(|(_, _, args)| args.as_slice())
        };
        let device = [
            8_u32.to_ne_bytes().as_slice(),
            &0x1ff0_0001_u64.to_ne_bytes(),
        ]
        .concat();
        assert!(fields(2).eq([device.as_slice()])); // main_device
        assert!(fields(4).eq([device.as_slice()])); // tranche_target_device
        assert!(fields(6).eq([0_u32.to_ne_bytes().as_slice()])); // no SCANOUT
        assert!(fields(1).eq([64_u32.to_ne_bytes().as_slice()])); // four 16-byte entries
        assert_eq!(fields(3).count(), 1); // tranche_done
        assert_eq!(events.last().map(|e| e.1), Some(0)); // done
    }

    #[test]
    fn advertises_every_global_gamescope_nested_backend_requires() {
        let mut h = Harness::new("gamescope-globals");
        let registry = h.client.new_id();
        h.client.send(&request(1, 1, &[registry]));
        let globals = registry_globals(&h.roundtrip(), registry);
        for (interface, min_version) in GAMESCOPE_REQUIRED_GLOBALS {
            let version = globals
                .iter()
                .find(|(_, i, _)| i == interface)
                .map(|(_, _, v)| *v)
                .unwrap_or_else(|| panic!("{interface} not advertised: {globals:?}"));
            assert!(
                version >= min_version,
                "{interface} v{version} < gamescope minimum v{min_version}"
            );
        }
        // Binding both new globals at the version gamescope asks for is not a protocol error.
        h.bind("zwp_relative_pointer_manager_v1", 1);
        h.bind("zwp_pointer_constraints_v1", 1);
        let events = h.roundtrip();
        assert!(!has(&events, 1, 0), "wl_display.error after binding: {events:?}");
    }

    #[test]
    fn disconnect_detail_names_the_connecting_process() {
        let (ours, _theirs) = UnixStream::pair().expect("socketpair");
        let state = super::ClientState::for_peer(&ours);
        assert!(
            state.peer.starts_with(&format!("pid={} comm=", std::process::id())),
            "peer label: {}",
            state.peer
        );
        assert!(!state.peer.ends_with("comm="), "empty comm: {}", state.peer);
    }

    #[test]
    fn sole_toplevel_title_requires_exact_match_and_visible_content() {
        let mut h = Harness::new("window-title");
        let compositor = h.bind("wl_compositor", 4);
        let shm = h.bind("wl_shm", 1);
        let wm_base = h.bind("xdg_wm_base", 2);
        let dialog = |h: &mut Harness| {
            let root = h.client.new_id();
            let xdg = h.client.new_id();
            let top = h.client.new_id();
            h.client.send(&request(compositor, 0, &[root]));
            h.client.send(&request(wm_base, 2, &[xdg, root]));
            h.client.send(&request(xdg, 1, &[top]));
            h.client.send(&request(top, 2, &string_arg("Steam Error")));
            h.client.send(&request(root, 6, &[]));
            let serial = h.roundtrip().into_iter()
                .find(|e| e.0 == xdg && e.1 == 0)
                .map(|e| u32_at(&e.2, 0))
                .expect("xdg_surface.configure");
            h.client.send(&request(xdg, 4, &[serial]));
            root
        };
        let root = dialog(&mut h);
        assert!(!h.server.state().sole_toplevel_title_is("Steam Error"));
        let fd = rustix::fs::memfd_create("title-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, 4).unwrap();
        let pool = h.client.new_id();
        let buffer = h.client.new_id();
        h.client.send_with_fd(&request(shm, 0, &[pool, 4]), &fd);
        h.client.send(&request(pool, 0, &[buffer, 0, 1, 1, 4, 1]));
        h.client.send(&request(root, 1, &[buffer, 0, 0]));
        h.client.send(&request(root, 6, &[]));
        h.roundtrip();
        assert!(h.server.state().sole_toplevel_title_is("Steam Error"));
        assert!(!h.server.state().sole_toplevel_title_is("Steam"));
        dialog(&mut h);
        assert!(!h.server.state().sole_toplevel_title_is("Steam Error"));
    }

    #[test]
    fn focus_prefers_large_toplevel_over_later_small_or_uncommitted_toplevel() {
        let mut h = Harness::new("focus-primary-toplevel");
        let compositor = h.bind("wl_compositor", 4);
        let shm = h.bind("wl_shm", 1);
        let wm_base = h.bind("xdg_wm_base", 2);
        let _seat = h.bind("wl_seat", 5);

        let pool_len = (320 * 200 + 32 * 32 + 400 * 240) * 4;
        let memfd = rustix::fs::memfd_create("lunet-wl-focus-test", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd");
        rustix::fs::ftruncate(&memfd, pool_len as u64).expect("ftruncate");
        let pool = h.client.new_id();
        h.client.send_with_fd(&request(shm, 0, &[pool, pool_len as u32]), &memfd);

        let buf_large1 = h.client.new_id();
        h.client.send(&request(pool, 0, &[buf_large1, 0, 320, 200, 320 * 4, 1]));
        let buf_large1_b = h.client.new_id();
        h.client.send(&request(pool, 0, &[buf_large1_b, 0, 320, 200, 320 * 4, 1]));
        let off_small = (320 * 200 * 4) as u32;
        let buf_small = h.client.new_id();
        h.client.send(&request(pool, 0, &[buf_small, off_small, 32, 32, 32 * 4, 1]));
        let off_large2 = off_small + (32 * 32 * 4) as u32;
        let buf_large2 = h.client.new_id();
        h.client.send(&request(pool, 0, &[buf_large2, off_large2, 400, 240, 400 * 4, 1]));

        // Toplevel 1: 320x200 primary buffer receives keyboard focus.
        let root1 = h.configured_toplevel(compositor, wm_base);
        h.client.send(&request(root1, 1, &[buf_large1, 0, 0]));
        h.client.send(&request(root1, 6, &[]));
        h.roundtrip();
        assert_eq!(h.server.state().toplevels().len(), 1);
        let focus = h.server.state().seat().get_keyboard().unwrap().current_focus();
        assert_eq!(focus.as_ref(), Some(h.server.state().toplevels()[0].wl_surface()));

        // Toplevel 2: uncommitted toplevel must not steal focus from toplevel 1.
        let root2 = h.configured_toplevel(compositor, wm_base);
        assert_eq!(h.server.state().toplevels().len(), 2);
        let focus = h.server.state().seat().get_keyboard().unwrap().current_focus();
        assert_eq!(focus.as_ref(), Some(h.server.state().toplevels()[0].wl_surface()));

        // Toplevel 2 with a 32x32 auxiliary buffer (<200x150) must still not steal focus.
        h.client.send(&request(root2, 1, &[buf_small, 0, 0]));
        h.client.send(&request(root2, 6, &[]));
        h.roundtrip();
        let focus = h.server.state().seat().get_keyboard().unwrap().current_focus();
        assert_eq!(focus.as_ref(), Some(h.server.state().toplevels()[0].wl_surface()));

        // Toplevel 3 with a 400x240 buffer becomes the actively committing primary toplevel.
        let root3 = h.configured_toplevel(compositor, wm_base);
        h.client.send(&request(root3, 1, &[buf_large2, 0, 0]));
        h.client.send(&request(root3, 6, &[]));
        h.roundtrip();
        assert_eq!(h.server.state().toplevels().len(), 3);
        let focus = h.server.state().seat().get_keyboard().unwrap().current_focus();
        assert_eq!(focus.as_ref(), Some(h.server.state().toplevels()[2].wl_surface()));

        // When toplevel 1 (320x200) actively commits a fresh buffer later, focus switches to it.
        h.client.send(&request(root1, 1, &[buf_large1_b, 0, 0]));
        h.client.send(&request(root1, 6, &[]));
        h.roundtrip();
        let focus = h.server.state().seat().get_keyboard().unwrap().current_focus();
        assert_eq!(focus.as_ref(), Some(h.server.state().toplevels()[0].wl_surface()));

        // A second client renders straight to Android. Its top-level has no
        // wl_buffer. Only the authenticated scanout owner can take focus.
        let (server, stream) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut data = super::ClientState::for_peer(&server);
        let owner = std::process::id() as i32 + 1;
        data.peer_pid = Some(owner);
        h.server.display.handle().insert_client(server, std::sync::Arc::new(data)).unwrap();
        let mut game = WireClient { stream, inbox: Vec::new(), next_id: 1 };
        let registry = game.new_id();
        game.send(&request(1, 1, &[registry]));
        let mut bind = |iface: &str, version: u32| {
            let name = h.globals.iter().find(|(_, i)| i == iface).unwrap().0;
            let id = game.new_id();
            let mut args = vec![name];
            args.extend(string_arg(iface));
            args.extend([version, id]);
            game.send(&request(registry, 0, &args));
            id
        };
        let comp = bind("wl_compositor", 4);
        let shell = bind("xdg_wm_base", 2);
        let root = game.new_id();
        let xdg = game.new_id();
        let top = game.new_id();
        game.send(&request(comp, 0, &[root]));
        game.send(&request(shell, 2, &[xdg, root]));
        game.send(&request(xdg, 1, &[top]));
        game.send(&request(root, 6, &[]));
        game.roundtrip(&mut h.server);
        let state = h.server.state_mut();
        for (pid, expected) in [(Some(owner + 1), 0), (Some(owner), 3), (None, 0)] {
            state.update_scanout_focus(pid);
            let target = state.toplevels()[expected].wl_surface();
            assert_eq!(state.seat().get_keyboard().unwrap().current_focus().as_ref(), Some(target));
            assert_eq!(state.seat().get_pointer().unwrap().current_focus().as_ref(), Some(target));
        }
    }

    #[test]
    fn initial_refresh_mhz_parses_display_hz_and_falls_back_to_60hz() {
        assert_eq!(parse_initial_refresh_mhz(Some("120")), 120_000);
        assert_eq!(parse_initial_refresh_mhz(Some(" 90\n")), 90_000);
        assert_eq!(parse_initial_refresh_mhz(Some("144")), 144_000);
        assert_eq!(parse_initial_refresh_mhz(None), DEFAULT_REFRESH_MHZ);
        assert_eq!(parse_initial_refresh_mhz(Some("")), DEFAULT_REFRESH_MHZ);
        assert_eq!(parse_initial_refresh_mhz(Some("15")), DEFAULT_REFRESH_MHZ);
        assert_eq!(parse_initial_refresh_mhz(Some("480")), DEFAULT_REFRESH_MHZ);
        assert_eq!(parse_initial_refresh_mhz(Some("abc")), DEFAULT_REFRESH_MHZ);
    }
}

delegate_compositor!(LunetCompositor);
delegate_shm!(LunetCompositor);
delegate_dmabuf!(LunetCompositor);
delegate_presentation!(LunetCompositor);
delegate_viewporter!(LunetCompositor);
delegate_output!(LunetCompositor);

impl OutputHandler for LunetCompositor {}
delegate_xdg_shell!(LunetCompositor);
delegate_seat!(LunetCompositor);
delegate_relative_pointer!(LunetCompositor);
delegate_pointer_constraints!(LunetCompositor);

/// Pointer constraints are accepted but never activated: the Android window has no pointer
/// lock to offer, and an inactive constraint is valid protocol (the client simply never gets
/// `locked` / `confined`). The global exists so gamescope's nested backend can start.
impl PointerConstraintsHandler for LunetCompositor {
    fn new_constraint(&mut self, _surface: &WlSurface, _pointer: &PointerHandle<Self>) {}

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _location: Point<f64, Logical>,
    ) {
    }
}
