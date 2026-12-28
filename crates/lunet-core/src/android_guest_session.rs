//! The session worker owns the guest process, Wayland display and Android surface.
//! Kotlin observes state, frame timing and audio through the session handle.
//! A local failure only offers streaming when a paired host can run the title.

mod audio;
mod config;
mod diagnostics;
mod gamepad;
mod graphics;
mod input;
mod prepare;
mod program;
mod rootfs;
mod shims;
mod sidecars;
mod vulkan;

pub(crate) use gamepad::{gamepad_axis, gamepad_axis_pair, gamepad_button};
pub(crate) use graphics::gpu_probe_input;
pub(crate) use input::{
    begin_text_batch, commit_text, delete_surrounding, editor_enter, end_text_batch,
    finish_composing, key, move_text_cursor, pointer_axis, pointer_button, pointer_move,
    pointer_move_absolute, set_preedit,
};

use crate::android_jni::{native_entry, throw_state};
use crate::android_wine_present::native::Window;
use crate::guest_components::{self, GuestComponents};
use crate::launch_status::{self, LaunchError, LaunchMarks};
use crate::linux_guest::{PadEvent, SuspendClock};
use crate::local_app::LocalApp;
use crate::session_recovery::{SessionGeneration, SessionRecoveryMachine};
use audio::AUDIO_FORMAT;
use diagnostics::{
    GuestStderrRecorder, StageProbe, emit_stop_stage, format_wine_midgame_crash_detail,
    install_android_panic_hook, panic_payload_message,
};
use gamepad::{GuestPad, PlaytestInputGuard, reset_gamepad_feed, start_gamepad};
use graphics::{ROUTE_NONE, route_code};
use input::{GuestInput, InputDelivery, poll_xim_focus, unique_xim_identity};
use jni::EnvUnowned;
use jni::objects::{JByteArray, JClass, JObject, JObjectArray, JString};
use jni::sys::{jboolean, jint, jlong};
use lunet_audio_relay::DevicePump;
use lunet_audio_relay::mixer::AUDIO_RING_NAME;
use lunet_components::ComponentError;
use lunet_components::desktop::{self as desktop_session, EndMark, SessionEnd, Stopped};
use lunet_components::session::GuestProfile;
use lunet_guest_launcher::steam_session;
use lunet_guest_launcher::{GuestExit, GuestProcess, INPUT_RING_NAME, SessionDirs, build};
use lunet_ipc_ring::Consumer;
use lunet_pc_runtime::manifest::Sha256Digest;
use lunet_pc_runtime::present_watchdog_policy::{CONTENT_STALL_MS, STEAM_USABLE_PRESENT_MS};
use lunet_pc_runtime::route::RouteDecision;
use lunet_pc_runtime::session::{
    FailureKind, SessionEvent, SessionRecord, SessionState, SteamUpdateWatch, SteamWatchStep,
    steam_note_present, steam_update_sample, steam_watch_step,
    write_steam_present_unavailable_marker_with_update,
};
use lunet_wl_compositor::frame_status::FrameStatus;
use lunet_wl_compositor::guest_output::{PointerMotion, pointer_rect};
use lunet_wl_compositor::server::{CompositorWake, FRAME_WINDOW_LEN, PresentOutcome, Server};
use lunet_wl_compositor::socket::{DISPLAY_NAME, SocketPlan};
use sidecars::EvdevdHostGuard;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Guest handles live in their own range so input hooks can tell them from stream handles.
const HANDLE_BASE: u64 = crate::android_input_route::GUEST_HANDLE_BASE;

/// How often the Steam watchdog samples updater progress (bootstrap log tail + package/ bytes)
/// while no usable present has arrived; see `lunet_pc_runtime::session::steam_watch_step`.
const STEAM_UPDATE_POLL_MS: u64 = 2_000;

// Client traffic, input, frame completion and pacing deadlines all wake poll.
// The bound is for housekeeping such as guest process exit and volume removal.
const IDLE_WAIT: Duration = Duration::from_millis(40);
const INPUT_RETRY: Duration = Duration::from_millis(8);

static NEXT_ID: AtomicU64 = AtomicU64::new(HANDLE_BASE);
/// Lock order (never invert; never join a live worker while holding these):
/// 1. `reap_finished_stop` takes a finished stop handle then joins *after* dropping `START_STOP`.
/// 2. `start_session` may hold `START_STOP` then briefly take `GUEST`; a busy start returns
///    immediately (`session stopping`) and must not wait on the caller/main thread.
/// 3. `stop_handle` takes `GUEST` first (releases it) then stores a stop thread in `START_STOP`
///    without joining an unfinished worker.
/// 4. JNI `set_surface`/`with_shared` holds `GUEST` then `window`.
/// 5. The worker never takes `GUEST` or `START_STOP`; it takes `window` then `guest.poll`.
static GUEST: Mutex<Option<GuestSession>> = Mutex::new(None);
static START_STOP: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

fn reap_finished_stop() {
    let pending = START_STOP.lock().ok().and_then(|mut slot| {
        if slot.as_ref().is_some_and(|handle| handle.is_finished()) {
            slot.take()
        } else {
            None
        }
    });
    if let Some(pending) = pending {
        let _ = pending.join();
    }
}

fn stop_in_progress() -> bool {
    START_STOP
        .lock()
        .ok()
        .is_some_and(|slot| slot.as_ref().is_some_and(|handle| !handle.is_finished()))
}

fn worker_finished(session: &GuestSession) -> bool {
    session
        .worker
        .as_ref()
        .map(JoinHandle::is_finished)
        .unwrap_or(true)
}

#[cfg(any(target_os = "android", target_os = "linux"))]
mod memguard;
#[path = "android_guest_present.rs"]
mod present;

// Status is also read after stop. Keep its counters and time samples together
// even when a Surface change clears the live HUD graph.
#[derive(Clone)]
struct GuestStatus {
    record: SessionRecord,
    message: String,
    frame: Option<FrameStatus>,
    intervals_us: Vec<u32>,
}

impl GuestStatus {
    fn set_message(&mut self, message: String) {
        self.message = message;
        self.frame = None;
        self.intervals_us.clear();
    }
}

struct HudFrameTimes {
    values_us: Vec<u32>,
    reset_pending: bool,
    last_post: Option<Instant>,
}

struct Shared {
    present: present::PresentOptions,
    request_time: Instant,
    session_id: u64,
    stop: AtomicBool,
    suspend_on_detach: AtomicBool,
    suspended: AtomicBool,
    /// Handle-owned recovery state, independent of Surface and XIM generations.
    recovery: Mutex<SessionRecoveryMachine>,
    status: Mutex<GuestStatus>,
    /// Bounded snapshot for HUD readers. The compositor never waits for a reader.
    frame_times: Mutex<HudFrameTimes>,
    /// Effective pins for this live Wine launch only, after the content/present gate.
    game_trial: std::sync::OnceLock<Arc<lunet_components::game_trial::GameTrial>>,
    wake: std::sync::OnceLock<CompositorWake>,
    input: Mutex<VecDeque<GuestInput>>,
    audio: Mutex<Option<(DevicePump, Consumer)>>,
    gamepad: Mutex<Option<GuestPad>>,
    /// Present target. `NativeBridge` sessions keep the start Surface for their lifetime;
    /// `PlaySession` sessions swap it (or detach it with `None`) through [`set_surface`].
    window: Mutex<Option<Window>>,
    /// Increments on attach, detach, and rebinding the same native window.
    surface_generation: std::sync::atomic::AtomicU64,
    /// Generation that last showed a client frame plus its non-black probe: the
    /// `surface_present=` / `content_present=` tokens of [`status_line`].
    surface_present: crate::android_last_present::SurfacePresent,
    pointer: Mutex<crate::guest_pointer::GuestSeat>,
    cursor_hidden: AtomicBool,
    /// Local IME preedit / commit / delete / enter contract for this session.
    text: Mutex<crate::guest_text::GuestTextEngine>,
    /// Persistent unique-symbol Unicode slots for this guest session.
    unicode_slots: Mutex<crate::guest_text::UnicodeSlotTable>,
    /// Only ximecho owns a session mailbox. All other guests use the keymap.
    xim_control: Option<XimHostGate>,
    /// `first_present=` / `launch_error=` tokens of [`status_line`] ([`launch_status`]).
    launch: Mutex<LaunchMarks>,
    /// Desktop sessions: the host runtime dir (guest `/run/lunet`) of the `plasma-*` files.
    desktop_runtime: Option<PathBuf>,
    /// The app asked the desktop to log out ([`request_logout`]).
    logout_requested: AtomicBool,
    /// `usable_present=` of [`status_line`]: the worker's Steam watchdog flag
    /// ([`lunet_pc_runtime::session::steam_present_usable`] on the actual presented buffer), published as it becomes true.
    usable_present: AtomicBool,
    /// `present_latency_ms=` of [`status_line`]: written by `present::GuestPresenter::present`
    /// on the present thread for every shown frame ([`launch_status::PresentLatency`]).
    present_latency: Mutex<launch_status::PresentLatency>,
    frame_budget: crate::guest_display::PendingFrameBudget,
    /// Current physical mode, independent of the requested base FPS and guest desktop.
    display_refresh_mhz: AtomicU32,
    /// Linux kernel TIDs of the hot compositor and present threads for Android ADPF binding.
    compositor_tid: std::sync::atomic::AtomicI32,
    present_tid: std::sync::atomic::AtomicI32,
}

pub(super) fn current_linux_tid() -> i32 {
    #[cfg(target_os = "android")]
    {
        unsafe extern "C" {
            fn gettid() -> i32;
        }
        // SAFETY: `gettid` takes no arguments and returns the calling thread's kernel TID.
        unsafe { gettid() }
    }
    #[cfg(not(target_os = "android"))]
    {
        0
    }
}

struct XimHostGate {
    runtime_dir: std::path::PathBuf,
    session: u64,
    generation: u64,
    focus_last_seq: AtomicU64,
    commits: Mutex<lunet_xim_bridge::CommitQueue>,
    // Commit and shutdown share a single request/reply slot. The UI queue
    // remains independent while a guest is processing an exchange.
    mailbox: Mutex<()>,
}

unsafe extern "C" {
    fn clock_gettime(clock: i32, ts: *mut [i64; 2]) -> i32;
}

/// `CLOCK_MONOTONIC`, the clock `lunet-evdevd` stamps events with.
fn monotonic_ns() -> u64 {
    let mut ts = [0i64; 2];
    // SAFETY: `timespec` on 64-bit Android is two `i64`s.
    if unsafe { clock_gettime(1, &mut ts) } != 0 {
        return 0;
    }
    u64::try_from(ts[0]).unwrap_or(0) * 1_000_000_000 + u64::try_from(ts[1]).unwrap_or(0)
}

impl Shared {
    fn set_status(&self, message: impl Into<String>) {
        if let Ok(mut status) = self.status.lock() {
            status.set_message(message.into());
        }
    }

    fn record(&self) -> Option<SessionRecord> {
        self.status.lock().ok().map(|status| status.record)
    }

    fn status_parts(&self) -> (String, String) {
        let Ok(snapshot) = self.status.lock().map(|status| status.clone()) else {
            return Default::default();
        };
        // Sort and format after releasing the lock. The session route and its
        // fallback detail must come from the same publication.
        let r = snapshot.record;
        let prefix = format!(
            "id={} route={:?} state={:?} fallback={:?} ",
            r.id, r.route, r.state, r.fallback
        );
        let detail = match snapshot.frame {
            Some(frame) => frame.into_line(snapshot.intervals_us),
            None => snapshot.message,
        };
        (prefix, detail)
    }

    fn apply(&self, event: SessionEvent) {
        if let Ok(mut status) = self.status.lock() {
            let _ = status.record.apply(event);
        }
    }

    /// Records why the launch failed; the first (most specific) cause is kept.
    fn launch_failed(&self, error: LaunchError) {
        if let Ok(mut marks) = self.launch.lock() {
            marks.fail(error);
        }
    }

    /// `launch_error=steam_client_crashed exit_signal=<n>`; an earlier cause is kept.
    fn launch_crashed(&self, signal: u8) {
        if let Ok(mut marks) = self.launch.lock() {
            marks.crashed(signal);
        }
    }

    fn mark_first_present(&self, ms: u64) {
        if let Ok(mut marks) = self.launch.lock() {
            marks.mark_first_present(ms);
        }
    }

    /// `session_end=` of a desktop session; the first classification is kept.
    fn session_ended(&self, end: SessionEnd) {
        if let Ok(mut marks) = self.launch.lock() {
            marks.end(end);
        }
    }

    /// Monotonic time from native start, independent of watchdog resets on PRoot fallback.
    /// Only coarse milestones are sent to the existing local diagnostics worker.
    fn milestone(&self, name: &'static str) {
        crate::android_diagnostics::record_application(serde_json::json!({
            "event": "guest_milestone",
            "session": self.session_id,
            "stage": name,
            "elapsed_us": self.request_time.elapsed().as_micros() as u64,
        }));
    }

    fn fall_back(&self, kind: FailureKind, detail: &str) {
        let message = format!("fallback {kind:?}: {detail}");
        if let Ok(mut status) = self.status.lock() {
            let _ = status.record.apply(SessionEvent::FallbackToStream(kind));
            status.set_message(message);
        }
    }

    fn notify_worker(&self) {
        if let Some(wake) = self.wake.get() {
            wake.notify();
        }
    }

    fn push_input(&self, input: GuestInput) -> bool {
        let Ok(mut queue) = self.input.lock() else {
            return false;
        };
        let first = queue.is_empty();
        queue.push_back(input);
        drop(queue);
        if first {
            self.notify_worker();
        }
        true
    }

    fn enqueue_pointer(&self, motion: PointerMotion, x: f64, y: f64) -> i64 {
        let Ok(mut seat) = self.pointer.lock() else {
            return crate::guest_pointer::SEAT_NONE;
        };
        let next = match motion {
            PointerMotion::Absolute => seat.place(x, y),
            PointerMotion::Relative => seat.move_by(x, y),
        };
        let Some((x, y)) = next else {
            return crate::guest_pointer::SEAT_NONE;
        };
        self.push_input(GuestInput::PointerPosition { x, y, motion });
        crate::guest_pointer::pack_seat(x, y)
    }

    fn set_pointer_bounds(&self, window: (i32, i32), guest: Option<(i32, i32)>) {
        let rect = pointer_rect(window, guest);
        if let Ok(mut seat) = self.pointer.lock()
            && let Some((x, y)) = seat.set_bounds(rect.x, rect.y, rect.w as i32, rect.h as i32)
        {
            self.push_input(GuestInput::PointerPosition {
                x,
                y,
                motion: PointerMotion::Absolute,
            });
        }
    }
}

struct GuestSession {
    id: u64,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl GuestSession {
    fn stop(mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.notify_worker();
        // Disarm GPU-host keepalive and retire the child SC immediately.
        // Waiting until a later present observes a detached window left the
        // keepalive thread presenting for seconds after official session-stop.
        #[cfg(target_os = "android")]
        lunet_wl_compositor::android::ahb_direct_layer::shutdown();
        let gate = self.shared.xim_control.as_ref();
        let worker_done = worker_finished(&self);
        if let Some(gate) = gate {
            gate.commits.lock().unwrap().cancel();
            let _mailbox = gate.mailbox.lock().unwrap();
            emit_stop_stage(
                &gate.runtime_dir,
                "stop_begin",
                self.id,
                gate.session,
                gate.generation,
                &format!("worker_done={worker_done}"),
            );
            if !worker_done {
                if lunet_xim_bridge::xim_ready_matches(
                    &gate.runtime_dir,
                    gate.session,
                    gate.generation,
                ) {
                    let request = lunet_xim_bridge::ControlRequest {
                        op: lunet_xim_bridge::ControlOp::Shutdown,
                        session: gate.session,
                        generation: gate.generation,
                        text: String::new(),
                    };
                    let _ = lunet_xim_bridge::exchange(
                        &gate.runtime_dir,
                        &request,
                        std::time::Duration::from_secs(2),
                    );
                }
                let _ = std::fs::write(gate.runtime_dir.join("x11-quit"), b"quit\n");
            }
            lunet_xim_bridge::close_xim_handshake(
                &gate.runtime_dir,
                gate.session,
                gate.generation,
                "host-stop",
            );
            emit_stop_stage(
                &gate.runtime_dir,
                "stop_join_enter",
                self.id,
                gate.session,
                gate.generation,
                &format!("worker_done={worker_done}"),
            );
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(gate) = gate {
            emit_stop_stage(
                &gate.runtime_dir,
                "stop_join_exit",
                self.id,
                gate.session,
                gate.generation,
                "",
            );
            lunet_xim_bridge::finalize_xim_runtime(
                &gate.runtime_dir,
                gate.session,
                gate.generation,
                "host-stop",
            );
            emit_stop_stage(
                &gate.runtime_dir,
                "stop_finalize",
                self.id,
                gate.session,
                gate.generation,
                "writer=host-stop",
            );
        }
    }
}

/// What the guest runs.
#[derive(Debug, PartialEq, Eq)]
enum GuestKind {
    /// A native aarch64 Wayland client from the rootfs, such as the vkcube probe.
    Vkcube { program: Vec<String> },
    /// A Wine + DXVK D3D11 runner from the rootfs (pinned wine/dxvk components); vkcube rootfs.
    D3d11 { program: Vec<String> },
    /// Native ARM64 Steam via `lunet-steam` (host dir bound at `/opt/steam`).
    Steam { host_steam_dir: String },
    /// Independent X11 echo guest on the SteamOS rootfs + sidecar Xwayland. Not Steam.
    X11Echo { echo_host_path: Option<String> },
    /// Session-scoped XIM bridge for text input.
    XimEcho { bridge_host_path: Option<String> },
    /// Imported Windows game: `lunet-wine <exe>` on the vkcube rootfs (D3D11 Wine/DXVK gates).
    WineApp(LocalApp),
    /// Imported Linux game on the SteamOS rootfs: arm64 native, x86 under the pinned FEX.
    LinuxApp(LocalApp),
    /// KDE Plasma (`lunet-plasma`) on the component store's desktop rootfs. First present waits
    /// for the shell (`plasma-ready`); the end is classified as `session_end=`.
    Desktop,
}

/// Signal that ended the guest's launcher child, from its shell-style `128 + n` exit code. A
/// guest without an exit code (killed by the host, or PRoot itself signalled) gives `None`.
fn exit_code_signal(exit: GuestExit) -> Option<u8> {
    match exit {
        GuestExit::Failed { code: Some(code) } => launch_status::signal_of_exit_code(code),
        GuestExit::Failed { code: None } | GuestExit::Clean => None,
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn dispatch_memguard(runtime: &Path, action: &crate::memory_guard::MemGuardAction) -> bool {
    use crate::memory_guard::{MEMGUARD_SIGNAL, catches_memguard_signal, write_cmd_file};
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let Ok(cmd) = write_cmd_file(runtime, action) else {
        return false;
    };
    // An exec between the scan and command publication resets caught signals.
    let armed = std::fs::read_to_string(format!("/proc/{}/status", action.pid))
        .is_ok_and(|status| catches_memguard_signal(&status));
    // SAFETY: the scanner selects positive, same-UID Steam PIDs with the VFS mapped.
    if armed
        && crate::memory_guard::start_ticks(action.pid) == Some(action.start_ticks)
        && unsafe { kill(action.pid, MEMGUARD_SIGNAL) } == 0
    {
        return true;
    }
    let _ = std::fs::remove_file(cmd);
    false
}

/// Everything the worker needs, decoded from the JNI arguments.
pub(crate) struct SessionConfig {
    /// `rootfs` is filled from the pinned component for [`RootfsSource::Components`].
    dirs: SessionDirs,
    source: RootfsSource,
    kind: GuestKind,
    frontend: Frontend,
    /// A paired host is available for this title.
    stream_available: bool,
    /// One-shot engineering LUNET_* payload from the launch spec. Consumed at spawn.
    engineering_guest_env: Option<String>,
    /// At most one validated run, install or downloads request for lunet-steam.
    steam_args: Vec<String>,
    /// Host Steam directory for `SteamDirect` so `/opt/steam` is bound for the clean-room
    /// Steamworks bridge (delegating to the user's own `/opt/steam/linuxarm64/steamclient.so`).
    direct_steam_dir: Option<String>,
    /// Direct-launch facts the status line reports ([`launch_status`]).
    launch: LaunchMarks,
}

/// Where the guest rootfs (and, for components, the injected drivers) come from.
enum RootfsSource {
    /// A bundled rootfs, including Steam launches without a component catalog.
    Bundle {
        bundle: PathBuf,
        sha: Sha256Digest,
        steam_game: Option<String>,
    },
    /// `PlaySession`: the component store, pinned per session.
    Components(GuestComponents),
}

/// Which app surface drives the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frontend {
    /// `LocalGuestPlaybackSource` uses a fixed Surface. Kotlin
    /// pulls PCM through `pollPcmFrame`.
    NativeBridge,
    /// `LinuxSessionActivity`/`LinuxSessionService` via `PlaySession`: hot-swappable Surface,
    /// the session clock pauses without one, and audio plays through AAudio.
    PlaySession,
}

/// Starts the guest worker, replacing any live guest session. `window` may be `None` only for
/// `Frontend::PlaySession` (the session then waits for `set_surface`).
pub(crate) fn start_session(window: Option<Window>, config: SessionConfig) -> Result<u64, String> {
    let request_time = Instant::now();
    if window.is_none() && config.frontend == Frontend::NativeBridge {
        return Err("present Surface is null".into());
    }
    reap_finished_stop();
    if stop_in_progress() {
        return Err("session stopping".into());
    }
    let _start_stop = START_STOP.lock().map_err(|_| "start/stop lock poisoned")?;
    if _start_stop
        .as_ref()
        .is_some_and(|handle| !handle.is_finished())
    {
        return Err("session stopping".into());
    }
    let prev = GUEST.lock().ok().and_then(|mut slot| slot.take());
    if let Some(prev) = prev {
        if !worker_finished(&prev) {
            if let Ok(mut slot) = GUEST.lock() {
                if slot.is_none() {
                    *slot = Some(prev);
                } else {
                    let _ = std::thread::spawn(move || prev.stop());
                }
            } else {
                let _ = std::thread::spawn(move || prev.stop());
            }
            return Err("session stopping".into());
        }
        prev.stop();
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let xim_control = if matches!(config.kind, GuestKind::XimEcho { .. }) {
        let runtime_dir = std::path::PathBuf::from(&config.dirs.runtime_dir);
        lunet_xim_bridge::cleanup_stale_xim(&runtime_dir);
        let (session, generation) = unique_xim_identity(id);
        Some(XimHostGate {
            commits: Mutex::default(),
            mailbox: Mutex::new(()),
            focus_last_seq: AtomicU64::new(0),
            runtime_dir,
            session,
            generation,
        })
    } else {
        None
    };
    // FileChannel.tryLock in the app process and fcntl here cover the same file.
    // Native stop returns before the guest has exited. Keep the lock in the worker.
    let data_lease = if config.frontend == Frontend::PlaySession {
        let files = crate::local_app::library_bind::files_dir_of(&config.dirs.runtime_dir)
            .ok_or("无法确定游戏数据目录")?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(Path::new(files).join("lunet-game-data.lock"))
            .map_err(|e| format!("无法锁定游戏数据：{e}"))?;
        rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|e| format!("存档传输或游戏正在运行：{e}"))?;
        Some(file)
    } else {
        None
    };
    let shared = Arc::new(Shared {
        present: present::PresentOptions::from_env(),
        request_time,
        session_id: id,
        stop: AtomicBool::new(false),
        suspend_on_detach: AtomicBool::new(false),
        suspended: AtomicBool::new(false),
        recovery: Mutex::new(SessionRecoveryMachine::for_session(SessionGeneration(id))),
        status: Mutex::new(GuestStatus {
            record: SessionRecord::new(id, RouteDecision::Local, config.stream_available),
            message: "starting".into(),
            frame: None,
            intervals_us: Vec::with_capacity(FRAME_WINDOW_LEN),
        }),
        frame_times: Mutex::new(HudFrameTimes {
            values_us: Vec::with_capacity(FRAME_WINDOW_LEN),
            reset_pending: false,
            last_post: None,
        }),
        game_trial: std::sync::OnceLock::new(),
        wake: std::sync::OnceLock::new(),
        input: Mutex::new(VecDeque::new()),
        audio: Mutex::new(None),
        gamepad: Mutex::new(None),
        window: Mutex::new(window),
        surface_generation: std::sync::atomic::AtomicU64::new(0),
        surface_present: crate::android_last_present::SurfacePresent::new(),
        pointer: Mutex::default(),
        cursor_hidden: AtomicBool::new(false),
        text: Mutex::new(crate::guest_text::GuestTextEngine::new()),
        unicode_slots: Mutex::new(crate::guest_text::UnicodeSlotTable::new()),
        xim_control,
        launch: Mutex::new(config.launch.with_kind(config.kind.name())),
        desktop_runtime: matches!(config.kind, GuestKind::Desktop)
            .then(|| PathBuf::from(&config.dirs.runtime_dir)),
        logout_requested: AtomicBool::new(false),
        usable_present: AtomicBool::new(false),
        present_latency: Mutex::new(launch_status::PresentLatency::new()),
        frame_budget: crate::guest_display::PendingFrameBudget::new(),
        display_refresh_mhz: AtomicU32::new(0),
        compositor_tid: std::sync::atomic::AtomicI32::new(0),
        present_tid: std::sync::atomic::AtomicI32::new(0),
    });
    shared.apply(SessionEvent::Start);
    let worker_shared = Arc::clone(&shared);
    let worker = std::thread::Builder::new()
        .name("lunet-guest".into())
        .spawn(move || {
            let _data_lease = data_lease;
            run(config, &worker_shared)
        })
        .map_err(|e| e.to_string())?;
    *GUEST.lock().map_err(|_| "guest lock poisoned")? = Some(GuestSession {
        id,
        shared,
        worker: Some(worker),
    });
    Ok(id)
}

/// True while `handle` is the live guest session.
pub(crate) fn is_live(handle: u64) -> bool {
    GUEST.lock().ok().is_some_and(|slot| {
        slot.as_ref().is_some_and(|session| {
            session.id == handle
                && lunet_xim_bridge::session_is_reusable(true, worker_finished(session))
        })
    })
}

/// Swaps (or with `None` detaches) the present target of a `PlaySession` guest.
pub(crate) fn set_surface(handle: u64, window: Option<Window>) -> Result<(), String> {
    let mut result = Err("Linux guest session is closed".to_owned());
    with_shared(handle as jlong, |s| {
        result = (|| {
            let mut slot = s
                .window
                .lock()
                .map_err(|_| "guest window lock poisoned".to_owned())?;
            // Host-export JSON present reads the published window from its listener thread:
            // forget the old one before it is released, publish the new one after. On detach
            // (`None`), tear down any child ASurfaceControl attached to the old ANativeWindow.
            lunet_wl_compositor::android::host_ahb_pool::clear_present_window();
            if window.is_none() {
                s.push_input(GuestInput::Detach);
                lunet_wl_compositor::android::guest_ahb_scanout::shutdown();
            }
            // Rebinding the same Surface also increments surface_generation. Only an actual
            // window change starts a fresh graph, even on a fast detach/reattach between ticks.
            if slot.as_ref().map(Window::as_native_ptr)
                != window.as_ref().map(Window::as_native_ptr)
                && let Ok(mut history) = s.frame_times.lock()
            {
                history.values_us.clear();
                history.reset_pending = true;
                history.last_post = None;
            }
            *slot = window;
            let generation = s.surface_generation.fetch_add(1, Ordering::AcqRel) + 1;
            if let Some(window) = slot.as_ref() {
                s.suspend_on_detach.store(false, Ordering::Release);
                lunet_wl_compositor::android::host_ahb_pool::note_present_window(
                    window.as_native_ptr(),
                    generation,
                );
            }
            let attached = slot.is_some();
            drop(slot);
            crate::android_diagnostics::record_application(serde_json::json!({
                "event": "guest_surface",
                "generation": generation,
                "attached": attached,
                "handle": handle,
            }));
            s.notify_worker();
            Ok(())
        })();
    });
    result
}

/// `id=… route=… state=… fallback=… <launch tokens> status` for the live session; the launch
/// tokens (`first_present=`, `launch_error=`, …) are the [`launch_status`] contract.
/// Then the reconnect tokens `surface_generation= surface_present= content_present=`
/// ([`crate::android_last_present::surface_tokens`]), still before the free-form status.
///
/// Agreed token order: launch tokens, reconnect tokens, session tokens (`session_kind=`,
/// `session_end=`, from `LaunchMarks::session_tokens()`), recovery tokens
/// (`recovery_generation=`, `recovery_surface=`), free-form status.
///
/// `usable_present=0|1` then, once a frame was shown, `present_latency_ms=` close the surface
/// group ([`Shared::usable_present`], [`launch_status::PresentLatency`]).
///
/// A handle [`stop_handle`] stopped answers with that session's last line from [`ENDED`].
pub(crate) fn status_line(handle: u64) -> Option<String> {
    live_status_source(handle)
        .map(|shared| render_status_line(&shared))
        .or_else(|| ended_status_line(handle))
}

// Pin just this handle while formatting. Input and stop also need the registry lock.
fn live_status_source(handle: u64) -> Option<Arc<Shared>> {
    let slot = GUEST.lock().ok()?;
    let session = slot.as_ref().filter(|session| session.id == handle)?;
    Some(Arc::clone(&session.shared))
}

fn render_status_line(s: &Shared) -> String {
    use std::fmt::Write as _;

    let (mut line, mut status) = s.status_parts();
    if s.suspended.load(Ordering::Acquire) {
        status.push_str(" guest_suspended=1");
    }
    let (launch, mut session) = s
        .launch
        .lock()
        .map(|marks| (marks.tokens(), marks.session_tokens()))
        .unwrap_or_default();
    let surface = crate::android_last_present::surface_tokens(
        s.surface_generation.load(Ordering::Acquire),
        &s.surface_present,
    );
    let usable = u8::from(s.usable_present.load(Ordering::Acquire));
    // ` present_latency_ms=<x.y>`, or empty before the first shown frame.
    let latency = s.present_latency.lock().ok().map(|l| l.clone());
    let latency = latency
        .map(|snapshot| snapshot.token() + &snapshot.route_token())
        .unwrap_or_default();
    let recovery = s
        .recovery
        .lock()
        .map(|m| m.status_tokens())
        .unwrap_or_default();
    if let Some(seat) = s.pointer.lock().ok().and_then(|seat| seat.snapshot()) {
        let hidden = u8::from(s.cursor_hidden.load(Ordering::Relaxed));
        let _ = write!(session, " cursor_seat={seat} cursor_hidden={hidden}");
    }
    let _ = write!(
        line,
        "{launch} {surface} usable_present={usable}{latency}{session}{recovery} {status}"
    );
    line
}

/// Last status line of the session [`stop_handle`] took out of [`GUEST`]: written when it is
/// taken, then again once its worker has ended, so `PlaySessionNative.status(handle)` keeps
/// answering with the final tokens (`launch_error=`, `session_end=host_stop`, ...) after the
/// app's stop. One slot; the next stop replaces it. Never taken while `GUEST` is held.
static ENDED: Mutex<Option<(u64, String)>> = Mutex::new(None);

fn ended_status_line(handle: u64) -> Option<String> {
    let slot = ENDED.lock().ok()?;
    slot.as_ref()
        .filter(|(id, _)| *id == handle)
        .map(|(_, line)| line.clone())
}

/// The app's stop of `session` (already out of [`GUEST`]): a desktop ends as
/// `session_end=host_stop` (an earlier classification is kept, as the worker would), and the
/// line at this point becomes the handle's [`ENDED`] line.
fn retire(session: &GuestSession) {
    if session.shared.desktop_runtime.is_some() {
        session
            .shared
            .session_ended(desktop_session::session_end(None, Stopped::ByHost));
    }
    let line = render_status_line(&session.shared);
    if let Ok(mut slot) = ENDED.lock() {
        *slot = Some((session.id, line));
    }
}

/// [`GuestSession::stop`], then the final line (worker joined) replaces the [`retire`] one,
/// unless a later stop already took the slot.
fn stop_retired(session: GuestSession) {
    let id = session.id;
    let shared = Arc::clone(&session.shared);
    session.stop();
    let line = render_status_line(&shared);
    drop(shared);
    if let Ok(mut slot) = ENDED.lock()
        && slot.as_ref().is_some_and(|(ended, _)| *ended == id)
    {
        *slot = Some((id, line));
    }
}

/// Stops the session if `handle` is the live one; returns whether it was.
pub(crate) fn stop_handle(handle: u64) -> bool {
    let session = GUEST.lock().ok().and_then(|mut slot| {
        let matches = slot.as_ref().is_some_and(|s| s.id == handle);
        if matches { slot.take() } else { None }
    });
    let found = session.is_some();
    if let Some(session) = session {
        retire(&session);
        reap_finished_stop();
        if let Ok(mut slot) = START_STOP.lock() {
            if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
                let _ = std::thread::spawn(move || stop_retired(session));
            } else {
                *slot = Some(std::thread::spawn(move || stop_retired(session)));
            }
        } else {
            let _ = std::thread::spawn(move || stop_retired(session));
        }
    }
    found
}

/// Asks a live desktop session to log out (`plasma-quit`) and records that the app asked, so
/// the end reads `session_end=host_stop`. False for a closed or non-desktop session, or when
/// the request file cannot be written; the caller then stops the session.
pub(crate) fn request_logout(handle: u64) -> bool {
    with_shared_ret(handle as jlong, false, |s| {
        let Some(runtime) = &s.desktop_runtime else {
            return false;
        };
        s.logout_requested.store(true, Ordering::Release);
        desktop_session::request_logout(runtime).is_ok()
    })
}

pub(crate) fn set_frame_budget(handle: u64, fps: i32, thermal_limited: bool) -> bool {
    with_shared_ret(handle as jlong, false, |s| {
        if !s.frame_budget.publish(fps, thermal_limited) {
            return false;
        }
        s.notify_worker();
        true
    })
}

pub(crate) fn set_display_refresh_mhz(handle: u64, mhz: i32) -> bool {
    if mhz != 0 && !(1_000..=1_000_000).contains(&mhz) {
        return false;
    }
    with_shared_ret(handle as jlong, false, |s| {
        if s.display_refresh_mhz.swap(mhz as u32, Ordering::AcqRel) != mhz as u32 {
            s.notify_worker();
        }
        true
    })
}

/// Live-updates the GLES2 present spatial upscaler (`0=off, 1=cas, 2=fsr1`) and sharpening %.
pub(crate) fn set_present_upscale(handle: u64, mode: i32, sharpen_pct: i32) -> bool {
    with_shared_ret(handle as jlong, false, |_| {
        use lunet_wl_compositor::{cas_sharpen::UpscaleMode, session_effects};
        session_effects::update_filter(UpscaleMode::from_native(mode), sharpen_pct)
    })
}

/// Live-updates host-side Vulkan Compute frame generation (`0=off, 2=2x, 3=adaptive`).
pub(crate) fn set_frame_gen(handle: u64, mode: i32) -> bool {
    with_shared_ret(handle as jlong, false, |_| {
        use lunet_wl_compositor::{framegen_policy::FrameGenMode, session_effects};
        session_effects::update_generation(FrameGenMode::from_native(mode))
    })
}

/// Read only this live guest's post intervals, oldest first. Unlike status, no retired snapshot.
pub(crate) fn frame_times_us(handle: u64) -> Vec<i32> {
    if let Ok(slot) = GUEST.lock()
        && let Some(session) = slot.as_ref()
        && session.id == handle
        && !worker_finished(session)
        && let Ok(history) = session.shared.frame_times.lock()
    {
        return history
            .values_us
            .iter()
            .map(|&us| i32::try_from(us).unwrap_or(i32::MAX))
            .collect();
    }
    Vec::new()
}

/// Capture the pre-menu window and its launch together. A saved trial on disk can belong to
/// an earlier run, even when the title matches. Never associate it with this handle's timings.
pub(crate) fn game_trial_window(handle: u64) -> Option<String> {
    let (trial, intervals) = {
        let slot = GUEST.lock().ok()?;
        let session = slot
            .as_ref()
            .filter(|s| s.id == handle && !worker_finished(s))?;
        let shared = &session.shared;
        let trial = shared.game_trial.get()?;
        let history = shared.frame_times.lock().ok()?;
        if shared.stop.load(Ordering::Acquire)
            || history.reset_pending
            || history.last_post?.elapsed() > Duration::from_secs(1)
            || history.values_us.len() < 30
            || history.values_us.contains(&0)
        {
            return None;
        }
        (Arc::clone(trial), history.values_us.clone())
    };
    serde_json::to_string(&serde_json::json!({
        "trial": trial.as_ref(), "intervalsUs": intervals,
    }))
    .ok()
}

/// Returns non-zero Linux kernel TIDs of the active compositor and present threads so Android
/// ADPF (`PerformanceHintManager.Session`) boosts the real hot threads on Dimensity & Snapdragon.
pub(crate) fn session_thread_ids(handle: u64) -> Vec<i32> {
    with_shared_ret(handle as jlong, Vec::new(), |s| {
        let mut out = Vec::with_capacity(2);
        let comp = s.compositor_tid.load(Ordering::Acquire);
        if comp > 0 {
            out.push(comp);
        }
        let pres = s.present_tid.load(Ordering::Acquire);
        if pres > 0 && !out.contains(&pres) {
            out.push(pres);
        }
        out
    })
}

/// Feeds one mapped Android gamepad change ([`crate::linux_guest`]) to the guest pad.
pub(crate) fn pad_event(handle: u64, event: PadEvent) -> bool {
    let handle = handle as jlong;
    match event {
        PadEvent::Button { index, pressed } => gamepad_button(handle, index, pressed),
        PadEvent::Axis { index, value } => gamepad_axis(handle, index, value),
    }
}

pub(crate) fn owns(handle: jlong) -> bool {
    crate::android_input_route::native_input_route(handle)
        == crate::android_input_route::NativeInputRoute::Guest
}

pub(crate) fn release_pointer_for_handle(
    handle: jlong,
    stream_release_all: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    crate::android_input_route::dispatch_release_pointer(
        handle,
        || {
            pointer_button(handle, 0, 1);
            pointer_button(handle, 1, 1);
            Ok(())
        },
        stream_release_all,
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_PlaySessionNative_suspendOnDetach(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jboolean {
    native_entry(unowned_env, |_env| {
        with_shared_ret(handle, false, |shared| {
            if shared.stop.load(Ordering::Acquire) {
                return false;
            }
            shared.suspend_on_detach.store(true, Ordering::Release);
            shared.notify_worker();
            true
        })
    })
}

fn with_shared(handle: jlong, f: impl FnOnce(&Shared)) {
    with_shared_ret(handle, (), |shared| f(shared));
}

fn with_shared_ret<T>(handle: jlong, default: T, f: impl FnOnce(&Arc<Shared>) -> T) -> T {
    if let Ok(slot) = GUEST.lock()
        && let Some(session) = slot.as_ref()
        && u64::try_from(handle).is_ok_and(|h| h == session.id)
    {
        return f(&session.shared);
    }
    default
}

/// Hex parsing is `Sha256Digest::from_hex` (host-tested in lunet-pc-runtime manifest.rs).
fn parse_sha(hex: &str) -> Result<Sha256Digest, String> {
    let hex = hex.trim();
    if hex.len() != 64 || !hex.is_ascii() {
        return Err("rootfs SHA-256 must be 64 hex digits".into());
    }
    Sha256Digest::from_hex(hex).map_err(|_| "rootfs SHA-256 is not hex".to_owned())
}

fn read_strings(env: &mut jni::Env<'_>, array: &JObjectArray<'_>) -> Result<Vec<String>, String> {
    let len = array.len(env).map_err(|e| e.to_string())?;
    (0..len)
        .map(|i| {
            let item = array.get_element(env, i).map_err(|e| e.to_string())?;
            let s = JString::cast_local(env, item).map_err(|e| e.to_string())?;
            Ok(s.mutf8_chars(env).map_err(|e| e.to_string())?.into())
        })
        .collect()
}

/// `NativeBridge.setGuestDns(servers)`: DNS servers of the active Android network, used by the
/// next guest session's /etc/resolv.conf (validated in [`crate::guest_dns`]).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_setGuestDns(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    servers: JObjectArray<'_>,
) {
    native_entry(unowned_env, |env| {
        crate::guest_dns::set_servers(read_strings(env, &servers).unwrap_or_default());
    })
}

/// `NativeBridge.startSession(surface, strings)`; `strings` = nativeLibraryDir, rootfs dir,
/// runtime dir, tmp dir, bundle path, bundle SHA-256, session kind, then the guest argv
/// (`vkcube`) or the host Steam directory (`steam`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_startSession(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    surface: JObject<'_>,
    strings: JObjectArray<'_>,
) -> jlong {
    native_entry(unowned_env, |env| {
        let result = (|| -> Result<jlong, String> {
            let mut values = read_strings(env, &strings)?.into_iter();
            let mut next = |what: &str| values.next().ok_or_else(|| format!("missing {what}"));
            let dirs = SessionDirs {
                native_lib_dir: next("nativeLibraryDir")?,
                rootfs: next("rootfs dir")?,
                runtime_dir: next("runtime dir")?,
                tmp_dir: next("tmp dir")?,
            };
            graphics::set_native_library_dir(dirs.native_lib_dir.clone());
            let bundle = PathBuf::from(next("rootfs bundle")?);
            let bundle_sha = parse_sha(&next("rootfs SHA-256")?)?;
            let kind_name = next("session kind")?;
            let kind = GuestKind::parse(&kind_name, values.collect())?;
            let window = Window::from_surface(env, &surface)?;
            let config = SessionConfig {
                dirs,
                source: RootfsSource::Bundle {
                    bundle,
                    sha: bundle_sha,
                    steam_game: None,
                },
                kind,
                frontend: Frontend::NativeBridge,
                stream_available: false,
                engineering_guest_env: None,
                steam_args: Vec::new(),
                direct_steam_dir: None,
                launch: LaunchMarks::default(),
            };
            let id = start_session(Some(window), config)?;
            jlong::try_from(id).map_err(|_| "guest id overflow".to_owned())
        })();
        result.unwrap_or_else(|message| {
            if !env.exception_check() {
                throw_state(env, message);
            }
            0
        })
    })
}

/// Current route of the session: `ROUTE_LOCAL` until a fallback switches it to `ROUTE_STREAM`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_sessionRoute(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    native_entry(unowned_env, |_env| {
        let mut code = ROUTE_NONE;
        with_shared(handle, |s| {
            if let Some(record) = s.record() {
                code = route_code(record.route);
            }
        });
        code
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_sessionStatus<'local>(
    unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JString<'local> {
    native_entry(unowned_env, |env| {
        let text = if let Some(s) = u64::try_from(handle).ok().and_then(live_status_source) {
            let (mut line, detail) = s.status_parts();
            line.push_str(&detail);
            line
        } else {
            String::from("no session")
        };
        JString::from_str(env, text).unwrap_or_default()
    })
}

/// Interleaved little-endian i16 PCM (48 kHz stereo) from the guest audio ring, or null when
/// nothing is queued. Same frame layout the streaming path hands to `NearbyAudioRenderer`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_pollPcmFrame<'local>(
    unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    max_frames: jint,
) -> JByteArray<'local> {
    native_entry(unowned_env, |env| {
        let mut pcm = Vec::new();
        with_shared(handle, |s| {
            if let Ok(mut audio) = s.audio.lock()
                && let Some((pump, consumer)) = audio.as_mut()
            {
                let frame_bytes = AUDIO_FORMAT.frame_bytes();
                let ready = consumer.available() / frame_bytes;
                let frames = ready.min(usize::try_from(max_frames).unwrap_or(0));
                if frames > 0 {
                    pcm.resize(frames * frame_bytes, 0);
                    pump.fill(consumer, &mut pcm);
                }
            }
        });
        if pcm.is_empty() {
            return JByteArray::default();
        }
        env.byte_array_from_slice(&pcm).unwrap_or_default()
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_pollXimFocus<'local>(
    unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JString<'local> {
    native_entry(unowned_env, |env| {
        JString::from_str(env, poll_xim_focus(handle)).unwrap_or_default()
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_stopSession(
    unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    native_entry(unowned_env, |_env| {
        let session = GUEST.lock().ok().and_then(|mut slot| {
            let matches = slot
                .as_ref()
                .is_some_and(|s| u64::try_from(handle).is_ok_and(|h| h == s.id));
            if matches { slot.take() } else { None }
        });
        if let Some(session) = session {
            let _ = std::thread::Builder::new()
                .name("lunet-xim-stop".into())
                .spawn(move || session.stop());
        }
    })
}

fn now_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn last_good_store_root(config: &SessionConfig) -> Option<&str> {
    match &config.source {
        RootfsSource::Components(spec) => Some(spec.root.as_str()),
        RootfsSource::Bundle { .. } => None,
    }
}

/// The settings sheet can forget a failure while the session worker is still finishing.
fn with_direct_history<T>(op: impl FnOnce() -> Result<T, ComponentError>) -> Option<T> {
    let _guard = crate::components_api::STORE_LOCK.lock().ok()?;
    op().map_err(|error| {
        eprintln!("lunet-guest: direct-launch history unavailable: {error}");
    })
    .ok()
}

/// Returns `true` when a persisted rollback's `failed.game` (`"<id>@<version>"`) belongs to the
/// current session's game or profile, so a stale rollback from an unrelated title (e.g. an older
/// `vkcube@unknown` probe) never pollutes a different game's failure message.
fn rollback_matches_session(
    failed_game: &str,
    session_game: Option<&str>,
    profile_name: &str,
) -> bool {
    let expected = session_game
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .unwrap_or(profile_name);
    failed_game == expected
        || failed_game
            .strip_prefix(expected)
            .is_some_and(|rest| rest.starts_with('@'))
}

fn prepend_last_good_rollback(config: &SessionConfig, detail: &str) -> String {
    let RootfsSource::Components(spec) = &config.source else {
        return detail.to_owned();
    };
    let Ok(_serial) = crate::components_api::STORE_LOCK.lock() else {
        return detail.to_owned();
    };
    let Ok(store) = lunet_components::store::Store::open(std::path::PathBuf::from(&spec.root))
    else {
        return detail.to_owned();
    };
    let session_game = match &config.kind {
        GuestKind::WineApp(app) | GuestKind::LinuxApp(app) => Some(app.game_id.as_str()),
        _ => spec.game.as_deref(),
    };
    let profile_name = config.kind.profile().name();
    match store.latest_last_good_combo_rollback() {
        Ok(Some(rollback))
            if rollback_matches_session(&rollback.failed.game, session_game, profile_name) =>
        {
            format!("{rollback}。{detail}")
        }
        _ => detail.to_owned(),
    }
}

/// Worker: prepare, launch, then pump compositor frames and input until stop or fallback.
fn run(config: SessionConfig, shared: &Arc<Shared>) {
    install_android_panic_hook(&config.dirs.runtime_dir);
    shared
        .compositor_tid
        .store(current_linux_tid(), Ordering::Release);
    let result = drive(&config, shared);
    shared.compositor_tid.store(0, Ordering::Release);
    if let Some(gate) = shared.xim_control.as_ref() {
        gate.commits.lock().unwrap().cancel();
        let _mailbox = gate.mailbox.lock().unwrap();
        let handle = shared.record().map(|r| r.id).unwrap_or_default();
        emit_stop_stage(
            &gate.runtime_dir,
            "worker_exit_finalize",
            handle,
            gate.session,
            gate.generation,
            if result.is_ok() {
                "drive=ok"
            } else {
                "drive=err"
            },
        );
        lunet_xim_bridge::finalize_xim_runtime(
            &gate.runtime_dir,
            gate.session,
            gate.generation,
            "worker-exit",
        );
    }
    // Complete the local generation before exposing fallback/stop. No automatic
    // relaunch is taken here; presentation faults retain their distinct surface.
    if let Ok(mut recovery) = shared.recovery.lock() {
        recovery.finish_guest(result.as_ref().err().map(|(kind, _)| *kind));
    }
    shared.stop.store(true, Ordering::Release);
    if let Err((kind, detail)) = result {
        // Lease drop has already counted a pending trial as one not-ready.
        let detail = prepend_last_good_rollback(&config, &detail);
        // Generic code only when no call site recorded a more specific one.
        shared.launch_failed(LaunchError::from(kind));
        shared.fall_back(kind, &detail);
    }
}

type WorkerFailure = (FailureKind, String);

fn invalid(detail: String) -> WorkerFailure {
    (FailureKind::ComponentsInvalid, detail)
}

/// End of a desktop guest that exited by itself: `session_end=` from the guest's end mark (or
/// the app's logout request) and the exit status. A logout or an app-requested end is a normal
/// stop; a crash is `desktop_exited` once the shell was shown, else the generic spawn failure.
fn desktop_exit(
    shared: &Shared,
    runtime: &Path,
    exit: GuestExit,
    shown: bool,
    tail: String,
) -> Result<(), WorkerFailure> {
    let stopped = match exit.failure_kind() {
        None => Stopped::ExitedClean,
        Some(_) => Stopped::ExitedFailed,
    };
    let mark = desktop_session::read_end(runtime).or_else(|| {
        shared
            .logout_requested
            .load(Ordering::Acquire)
            .then_some(EndMark::HostStop)
    });
    let end = desktop_session::session_end(mark, stopped);
    shared.session_ended(end);
    match end {
        SessionEnd::UserLogout | SessionEnd::HostStop => {
            shared.apply(SessionEvent::Stop);
            shared.set_status(format!("desktop ended {}", end.code()));
            Ok(())
        }
        SessionEnd::Crash | SessionEnd::Timeout => {
            if shown {
                shared.launch_failed(LaunchError::DesktopExited);
            }
            Err((
                FailureKind::SpawnFailed,
                format!("desktop exited {exit:?}\n{tail}"),
            ))
        }
    }
}

fn drive(config: &SessionConfig, shared: &Arc<Shared>) -> Result<(), WorkerFailure> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drive_inner(config, shared))) {
        Ok(res) => res,
        Err(payload) => {
            let msg = panic_payload_message(payload.as_ref());
            Err((FailureKind::SpawnFailed, format!("internal_panic: {msg}")))
        }
    }
}

fn drive_inner(config: &SessionConfig, shared: &Arc<Shared>) -> Result<(), WorkerFailure> {
    shared.milestone("worker_enter");
    let files_dir = crate::local_app::library_bind::files_dir_of(&config.dirs.runtime_dir);
    // The component manager is in another process. Cover startup before steam.pid exists,
    // the client's final config.vdf flush and the direct-launch Steam bridge.
    let _steam_lock =
        if matches!(config.kind, GuestKind::Steam { .. }) || config.direct_steam_dir.is_some() {
            files_dir
                .map(|files| crate::steam_proton::lock(Path::new(files)))
                .transpose()
                .map_err(invalid)?
        } else {
            None
        };
    let mut component_trial = crate::component_trial::ComponentTrial::default();
    let volume_host_dir = prepare::check_storage(config, shared, files_dir)?;
    let mut dirs = config.dirs.clone();
    let Some(mut components) = prepare::pin(config, &mut dirs, shared, &mut component_trial)?
    else {
        return Ok(());
    };
    let steamworks_bridge_absent = components.check_wine(config, shared)?;
    shared.milestone("components_resolved");
    let rootfs = Path::new(&dirs.rootfs);
    if !rootfs::import(
        &config.kind,
        shared,
        rootfs,
        &components.bundle,
        &components.sha,
    )? {
        return Ok(());
    }
    let translator = components.check_runtime(config, rootfs, shared)?;
    rootfs::install_launchers(&config.kind, rootfs).map_err(invalid)?;
    shared.milestone("runtime_ready");
    let runtime = Path::new(&dirs.runtime_dir);
    std::fs::create_dir_all(runtime).map_err(|e| invalid(format!("runtime dir: {e}")))?;
    std::fs::create_dir_all(&dirs.tmp_dir).map_err(|e| invalid(format!("tmp dir: {e}")))?;
    // The guest's /dev/shm (bound by the launcher) starts empty for every session.
    let shm = runtime.join(lunet_guest_launcher::SHM_DIR_NAME);
    let _ = std::fs::remove_dir_all(&shm);
    std::fs::create_dir_all(&shm).map_err(|e| invalid(format!("shm dir: {e}")))?;
    // Leftovers belong to a previous session of this app only.
    let ring_path = runtime.join(AUDIO_RING_NAME);
    let _ = std::fs::remove_file(&ring_path);
    let audio_sock_path = runtime.join(lunet_audio_relay::mixer::AUDIO_SOCK_NAME);
    let _ = std::fs::remove_file(&audio_sock_path);
    let _ = std::fs::remove_file(runtime.join(DISPLAY_NAME));
    // A ready marker or URI left by a previous Steam session must not look live to the app.
    let _ = std::fs::remove_file(runtime.join(steam_session::OPEN_READY_FILE));
    let _ = std::fs::remove_file(runtime.join(steam_session::OPEN_URI_FILE));
    let input_path = runtime.join(INPUT_RING_NAME);
    let audio_mixer = audio::start_mixer(&ring_path, &audio_sock_path, shared)?;
    let input = start_gamepad(runtime, &input_path, shared).map_err(invalid)?;
    let mut playback = match config.frontend {
        Frontend::NativeBridge => None,
        Frontend::PlaySession => Some(audio::Playback::open(shared)?),
    };

    shared.milestone("io_ready");
    shared.set_status("starting compositor");
    let plan = SocketPlan::new(runtime).map_err(|e| invalid(format!("socket: {e:?}")))?;
    // The bundled Steam route has no component selection. Read only its game's
    // display preferences, never its component pins or environment overrides.
    let bundle_game = match (&config.source, files_dir) {
        (
            RootfsSource::Bundle {
                steam_game: Some(id),
                ..
            },
            Some(files),
        ) => {
            let _serial = crate::components_api::STORE_LOCK
                .lock()
                .map_err(|_| invalid("组件库锁异常".into()))?;
            lunet_components::store::Store::open(Path::new(files).join("components"))
                .and_then(|store| store.game_config(GuestProfile::Steam, id))
                .map_err(|e| invalid(e.to_string()))?
        }
        _ => None,
    };
    let display_game = components.game.as_ref().or(bundle_game.as_ref());
    let display = if matches!(
        config.kind,
        GuestKind::Steam { .. } | GuestKind::WineApp(_) | GuestKind::LinuxApp(_)
    ) {
        let window = shared
            .window
            .lock()
            .map_err(|_| invalid("guest window lock poisoned".into()))?
            .as_ref()
            .map(Window::native_size)
            .unwrap_or_default();
        Some(crate::guest_display::GuestDisplay::resolve(
            display_game,
            window,
            lunet_wl_compositor::guest_output::guest_output_from_env(),
        ))
    } else {
        None
    };
    // Drop the display mode after the server joins its workers, also on startup errors.
    let _display_guard = display
        .as_ref()
        .map(|d| lunet_wl_compositor::guest_output::SessionDisplayGuard::activate(d.mode));
    let mut server = Server::bind(&plan)
        .map_err(|e| (FailureKind::SpawnFailed, format!("compositor: {e:?}")))?;
    server.state_mut().set_windowed_input(matches!(
        &config.source,
        RootfsSource::Components(spec) if spec.epic_client == Some(guest_components::EpicSession::Launcher)
    ));
    // Sync any process-environment LUNET_FPS_LIMIT to host-export before per-game overrides.
    let mut initial_fps_limit = lunet_wl_compositor::frame_limiter::fps_limit_from_env();
    if let Some(fps) = initial_fps_limit {
        lunet_wl_compositor::host_export_server::set_fps_limit(Some(fps));
    }
    // Apply the per-game FPS ceiling and render scale before activating effects.
    if let Some((_, raw)) = components
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == lunet_wl_compositor::frame_limiter::FPS_LIMIT_ENV)
    {
        if let Some(fps) = lunet_wl_compositor::frame_limiter::parse_fps_limit(Some(raw)) {
            initial_fps_limit = Some(fps);
            server.set_fps_limit(Some(fps));
            lunet_wl_compositor::host_export_server::set_fps_limit(Some(fps));
        }
    }
    if let Some(percent) = display_game.and_then(|g| g.render_scale) {
        server.set_render_scale(f64::from(percent) / 100.0);
    }
    let effects = lunet_wl_compositor::session_effects::SessionEffects::activate(&components.env);
    if let Some(display) = display {
        server.set_guest_output_override(Some(display.desktop));
        let extent = server
            .state()
            .guest_logical_size()
            .ok_or_else(|| invalid("guest display size unavailable".into()))?;
        display.apply_to_env(&mut components.env, extent);
        lunet_wl_compositor::android::log::info(&format!(
            "lunet-display: desktop={}x{} render={}x{} mode={:?}",
            display.desktop.0, display.desktop.1, extent.0, extent.1, display.mode,
        ));
    } else if matches!(config.kind, GuestKind::X11Echo { .. })
        && lunet_wl_compositor::guest_output::guest_output_from_env().is_none()
    {
        server.set_guest_output_override(Some((1280, 800)));
    }
    // Bind host-export before the guest process is spawned so WSI can connect.
    let host_export =
        lunet_wl_compositor::host_export_server::start_if_enabled(&plan.host_export_path());
    let transfers = host_export
        .as_ref()
        .map(|listener| listener.transfers.clone())
        .unwrap_or_default();
    let track_wayland = !lunet_wl_compositor::server::cpu_shm_fixture_enabled();
    shared.milestone("compositor_ready");

    let mut spec = program::build_spec(
        config,
        &dirs,
        shared,
        files_dir,
        input,
        &translator,
        audio_mixer.is_some(),
    )?;
    spec.binds.extend(std::mem::take(&mut components.binds));
    let evdevd = shims::configure(&mut spec, &dirs, config, components.tier)?;
    vulkan::apply_components(
        config,
        &dirs,
        &mut spec,
        components.graphics.as_ref(),
        std::mem::take(&mut components.env),
    )?;
    let _media_trace_guard = diagnostics::trace_media(&mut spec, runtime);
    // One-shot EngineeringTextFixtureReceiver LUNET_* bag (launch-spec JSON
    // plus any in-process Rust bag). Consumed here and never written to disk
    // or the rootfs.
    let staged_guest_env = lunet_pc_runtime::engineering_guest_env::merge_for_session(
        config.engineering_guest_env.as_deref(),
    );
    let user_explicit_dxvk_config = components
        .game
        .as_ref()
        .is_some_and(|g| g.env.contains_key("DXVK_CONFIG"))
        || staged_guest_env.iter().any(|(k, _)| k == "DXVK_CONFIG");
    if !staged_guest_env.is_empty() {
        let keys: Vec<&str> = staged_guest_env.iter().map(|(k, _)| k.as_str()).collect();
        lunet_wl_compositor::android::log::info(&format!(
            "engineering-guest-env applied count={} keys=[{}]",
            staged_guest_env.len(),
            keys.join(",")
        ));
        spec.extra_env.extend(staged_guest_env);
    }
    program::configure_steam(config, &dirs, files_dir, &mut spec)?;
    shims::configure_render_node(&mut spec, &dirs);
    let (_vk_bridge_host, native_panvk_d3d12) = vulkan::configure(
        config,
        &dirs,
        &mut spec,
        &plan,
        &mut components,
        user_explicit_dxvk_config,
    )?;
    let x11_focus = matches!(
        config.kind,
        GuestKind::Steam { .. }
            | GuestKind::WineApp(_)
            | GuestKind::D3d11 { .. }
            | GuestKind::X11Echo { .. }
    )
    .then(|| {
        let guard = crate::x11_focus_keeper::X11FocusGuard::spawn(PathBuf::from(&dirs.tmp_dir));
        if initial_fps_limit.is_some() {
            guard.set_refresh_hz(initial_fps_limit);
        }
        guard
    });
    // Create directory bind targets as 0755 ourselves: PRoot makes missing ones without owner
    // rwx, and the tree then cannot be collected (os error 13).
    // Every directory bind of the launch plan: the runtime dir at /run/lunet, the evdev-fs
    // binds (/run/udev, /run/host, ...) and the session/component binds.
    let runtime_target = Path::new(&spec.runtime_dir)
        .is_dir()
        .then_some(lunet_guest_launcher::GUEST_RUNTIME_DIR);
    let dir_targets: Vec<&str> = spec
        .input
        .iter()
        .flat_map(|input| input.binds.iter())
        .chain(&spec.binds)
        .filter(|b| Path::new(&b.host).is_dir())
        .filter(|b| !lunet_guest_launcher::rendernode::skip_rootfs_bind_target(b.guest.as_str()))
        .map(|b| b.guest.as_str())
        .chain(runtime_target)
        .collect();
    lunet_components::consistency::prepare_bind_targets(Path::new(&dirs.rootfs), dir_targets)
        .map_err(|e| invalid(format!("bind targets: {e}")))?;
    let vfs_shim = crate::guest_evdev_shim::select_vfs_shim(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    let host_vfs = match &vfs_shim {
        crate::guest_evdev_shim::ShimSource::Shipped { host, .. }
        | crate::guest_evdev_shim::ShimSource::BaseImage { host, .. } => Some(host.clone()),
        crate::guest_evdev_shim::ShimSource::RootfsFallback => Some(
            Path::new(&dirs.rootfs)
                .join(crate::guest_evdev_shim::VFS_SHIM_GUEST_PATH.trim_start_matches('/'))
                .to_string_lossy()
                .into_owned(),
        ),
        crate::guest_evdev_shim::ShimSource::Missing => None,
    };
    let host_ldso = lunet_guest_launcher::native_guest::find_guest_ldso(Path::new(&dirs.rootfs));
    let runtime_mode_flag = std::fs::read_to_string(runtime.join("guest-runtime-mode")).ok();
    let mut runtime_mode =
        lunet_guest_launcher::native_guest::GuestRuntimeMode::resolve_with_default(
            &spec.extra_env,
            runtime_mode_flag.as_deref(),
            host_ldso.is_some() && host_vfs.is_some(),
        );
    // PRoot can run the rootfs copy as a wrapper. NativeDirect needs a live
    // host sidecar from the APK; otherwise no process consumes input.ring.
    let host_exec_helper =
        crate::guest_evdev_shim::find_native_exec_helper(Path::new(&dirs.native_lib_dir));
    let mut evdevd_host = None;
    if runtime_mode == lunet_guest_launcher::native_guest::GuestRuntimeMode::NativeDirect
        && let Some(ldso) = host_ldso.as_deref()
        && host_vfs.is_some()
        && spec.input.is_some()
        && let Some((host_evdevd, _)) = evdevd.bind()
    {
        match EvdevdHostGuard::spawn(
            &host_evdevd,
            runtime,
            &dirs.rootfs,
            ldso,
            host_exec_helper.as_deref(),
        ) {
            Ok(guard) => {
                lunet_wl_compositor::android::log::info(&format!(
                    "lunet-evdevd: native host sidecar active pid={}",
                    guard.pid()
                ));
                evdevd_host = Some(guard);
            }
            Err(e) => {
                lunet_wl_compositor::android::log::warn(&format!(
                    "lunet-evdevd: native host sidecar unavailable ({e})"
                ));
                // A failed startup may already have read the handshake.
                reset_gamepad_feed(&input_path, &shared.gamepad).map_err(invalid)?;
            }
        }
    }
    let mut launch = match runtime_mode {
        lunet_guest_launcher::native_guest::GuestRuntimeMode::NativeDirect => {
            match (host_ldso, host_vfs) {
                (Some(ldso), Some(vfs)) if spec.input.is_none() || evdevd_host.is_some() => {
                    lunet_wl_compositor::android::log::info(&format!(
                        "lunet-guest-runtime: mode=native ldso={ldso} vfs={} exec_helper={} (zero-proot)",
                        vfs_shim.label(),
                        if host_exec_helper.is_some() {
                            "shipped"
                        } else {
                            "direct"
                        }
                    ));
                    lunet_guest_launcher::native_guest::build_native(
                        &spec,
                        &ldso,
                        &vfs,
                        host_exec_helper.as_deref(),
                    )
                    .map_err(|e| invalid(format!("native launch plan: {e:?}")))?
                }
                (ldso, vfs) => {
                    lunet_wl_compositor::android::log::warn(&format!(
                        "lunet-guest-runtime: native requested but ldso={} vfs={} evdevd_host={}; falling back to proot",
                        ldso.is_some(),
                        vfs.is_some(),
                        evdevd_host.is_some()
                    ));
                    runtime_mode = lunet_guest_launcher::native_guest::GuestRuntimeMode::Proot;
                    build(&spec).map_err(|e| invalid(format!("launch plan: {e:?}")))?
                }
            }
        }
        lunet_guest_launcher::native_guest::GuestRuntimeMode::Proot => {
            build(&spec).map_err(|e| invalid(format!("launch plan: {e:?}")))?
        }
    };
    let direct_attempt = components.direct_attempt.map(|attempt| {
        attempt.for_runtime(
            runtime_mode == lunet_guest_launcher::native_guest::GuestRuntimeMode::NativeDirect,
        )
    });
    let direct_history = direct_attempt
        .as_ref()
        .zip(last_good_store_root(config).map(Path::new));
    let bridge_present = !steamworks_bridge_absent;
    if let Some((attempt, root)) = direct_history
        && with_direct_history(|| attempt.repeated(root, bridge_present)) == Some(true)
    {
        shared.launch_failed(LaunchError::RepeatedSteamDirectExit);
        return Err(invalid(
            "此游戏在当前构建和运行配置下两次直启都在首帧前退出".into(),
        ));
    }
    let mut native_fallback_attempts = 0u8;
    shared.milestone("launch_ready");
    shared.set_status("starting guest");
    // Declared before `guest` so Drop records the tail after GuestProcess::stop.
    let mut stderr_log = GuestStderrRecorder::new(PathBuf::from(&dirs.runtime_dir));
    let mut guest = GuestProcess::spawn(&launch)
        .map_err(|e| (FailureKind::SpawnFailed, format!("spawn: {e}")))?;
    stderr_log.attach(guest.stderr_tail_shared());

    let mut start = Instant::now();
    let (stage_session, stage_generation) = shared
        .xim_control
        .as_ref()
        .map(|gate| (gate.session, gate.generation))
        .unwrap_or((0, 0));
    let mut stage = StageProbe::new(
        PathBuf::from(&dirs.runtime_dir),
        shared.record().map(|r| r.id).unwrap_or_default(),
        stage_session,
        stage_generation,
        guest.id(),
        start,
    );
    stage.note("spawn", "", true);
    shared.milestone(match runtime_mode {
        lunet_guest_launcher::native_guest::GuestRuntimeMode::NativeDirect => "spawn_native",
        lunet_guest_launcher::native_guest::GuestRuntimeMode::Proot => "spawn_proot",
    });
    let mut device_loss_watch =
        native_panvk_d3d12.then(crate::vkd3d_device_loss::DeviceLossWatch::default);
    let presentation = config.kind.presentation_class();
    let first_frame_ms = presentation.first_frame_ms();
    let mut watchdog = presentation.stall_watchdog();
    let mut clock = SuspendClock::default();
    let mut pointer_output = (0u32, 0u32);
    let mut pointer_content = None;
    let mut presented = 0u64;
    let mut host_posts = lunet_wl_compositor::frame_transfer::HostPresents::default();
    let mut last_transfer_counts = transfers.snapshot();
    let mut last_guest_window_fps = None;
    let mut steam_usable_present = false;
    let mut steam_extended = false;
    let mut steam_deadline_ms = STEAM_USABLE_PRESENT_MS;
    let mut steam_last_progress_ms: Option<u64> = None;
    let mut steam_max_present = (0u32, 0u32);
    // Update hold: Valve's updater progress, sampled only while Steam has no usable present.
    let steam_update_dir = match &config.kind {
        GuestKind::Steam { host_steam_dir } => Some(PathBuf::from(host_steam_dir)),
        _ => None,
    };
    let mut steam_update = SteamUpdateWatch::default();
    let mut steam_update_polled_ms: Option<u64> = None;
    // first_present=1 (launch_status) is published once; host-export JSON presents count as
    // guest content because those clients commit buffer-less surfaces.
    let mut first_present_marked = false;
    let mut first_present_at_ms: Option<u64> = None;
    let mut last_volume_check_ms = 0u64;
    #[cfg(any(target_os = "android", target_os = "linux"))]
    let mut memory_guard = if matches!(config.kind, GuestKind::Steam { .. })
        && runtime_mode == lunet_guest_launcher::native_guest::GuestRuntimeMode::NativeDirect
    {
        memguard::Monitor::start(runtime, shared)
    } else {
        None
    };
    let _playtest_input = PlaytestInputGuard::spawn_if_enabled(runtime, Arc::clone(shared));
    let mut json_presented = false;
    // Desktop: first_present waits for the shell (plasma-ready) and the end is classified.
    let desktop = matches!(config.kind, GuestKind::Desktop);
    let mut input_delivery = InputDelivery::new(&config.kind);
    let mut text_target = None;
    // A buffer-less Wayland client can start submitting through Host Export
    // before the first dispatch. Publish the initial window and generation together.
    let mut observed_surface = {
        let slot = shared.window.lock().map_err(|_| {
            (
                FailureKind::PresentationLost,
                "guest window lock poisoned".to_owned(),
            )
        })?;
        let generation = shared.surface_generation.load(Ordering::Acquire);
        if let Some(window) = slot.as_ref() {
            lunet_wl_compositor::android::host_ahb_pool::note_present_window(
                window.as_native_ptr(),
                generation,
            );
        } else {
            lunet_wl_compositor::android::host_ahb_pool::clear_present_window();
        }
        generation
    };

    let wake = server
        .attach_presenter(present::GuestPresenter::new(
            Arc::clone(shared),
            config.frontend,
        ))
        .map_err(|e| {
            stderr_log.set_reason("presentation_lost");
            (
                FailureKind::PresentationLost,
                format!("present thread: {e:?}"),
            )
        })?;

    shared
        .wake
        .set(wake)
        .expect("one presenter per guest session");
    let mut last_panel_hz = 0;
    while !shared.stop.load(Ordering::Acquire) {
        let observed_mhz = shared.display_refresh_mhz.load(Ordering::Acquire);
        let panel_hz =
            crate::guest_display::framegen_panel_hz(observed_mhz, server.state().refresh_mhz());
        if panel_hz != last_panel_hz {
            lunet_wl_compositor::framegen_policy::set_display_max_hz(panel_hz);
            last_panel_hz = panel_hz;
        }
        if let Some((limit, thermal_limited)) = shared.frame_budget.take() {
            effects.set_thermal_limit(thermal_limited);
            server.set_fps_limit(limit);
            lunet_wl_compositor::host_export_server::set_fps_limit(limit);
            if let Some(ref focus) = x11_focus {
                focus.set_refresh_hz(limit);
            }
        }
        stage.note("dispatch_enter", "", false);
        server
            .dispatch_with_input(|server| {
                let focus_changed = text_target
                    .take()
                    .is_some_and(|target| target != server.keyboard_target());
                if input_delivery.dispatch(server, shared, focus_changed) {
                    text_target = Some(server.keyboard_target());
                }
            })
            .map_err(|e| {
                stderr_log.set_reason("presentation_lost");
                (FailureKind::PresentationLost, format!("compositor: {e:?}"))
            })?;
        stage.note("dispatch_exit", "", false);
        shared
            .cursor_hidden
            .store(server.state().cursor_hidden(), Ordering::Relaxed);
        for disconnect in lunet_wl_compositor::server::take_disconnects() {
            crate::android_diagnostics::record_application(serde_json::json!({
                "event": "guest_wayland_client_disconnected",
                "detail": disconnect,
            }));
        }

        stage.note("window_lock_enter", "", false);
        let window_slot = shared.window.lock().map_err(|_| {
            stderr_log.set_reason("presentation_lost");
            (
                FailureKind::PresentationLost,
                "guest window lock poisoned".to_owned(),
            )
        })?;
        let attached = window_slot.is_some();
        // `set_surface` bumps the generation while holding this lock, so this matches `window_slot`.
        let surface_generation = shared.surface_generation.load(Ordering::Acquire);
        let surface_wh = window_slot
            .as_ref()
            .map(|w| w.native_size())
            .unwrap_or((0, 0));
        // Only the attached window defines Android input pixels. An AHB scanout
        // can report the source extent, and queued presents may belong to an old
        // Surface. Configure the display early, but keep the first pointer
        // request pending until a presented client can receive the enter.
        if surface_wh.0 > 0 && surface_wh.1 > 0 {
            let size = (surface_wh.0 as i32, surface_wh.1 as i32);
            if surface_wh != pointer_output {
                server.set_output_size(size.0, size.1);
            }
            let content = server.state().pointer_logical_size();
            if presented > 0 && (surface_wh != pointer_output || content != pointer_content) {
                pointer_output = surface_wh;
                pointer_content = content;
                shared.set_pointer_bounds(size, content);
            }
        }
        // The presenter owns both the active swapchain and the replay buffer.
        if surface_generation != observed_surface {
            observed_surface = surface_generation;
            server.request_present_replay();
        }
        let attachment = if attached { "attached=1" } else { "attached=0" };
        stage.note("window_lock_held", attachment, false);
        let now = clock.tick(now_ms(start), attached);
        if let Some(playback) = &mut playback {
            playback.sync(shared, now, attached);
        }
        // Only an explicit menu action freezes the isolated PRoot group. Normal
        // backgrounding still permits Steam downloads and desktop tasks.
        let suspend =
            !attached && first_present_marked && shared.suspend_on_detach.load(Ordering::Acquire);
        if suspend != guest.suspended() {
            if let Err(error) = guest.set_suspended(suspend) {
                shared.suspend_on_detach.store(false, Ordering::Release);
                shared.set_status(format!("guest_suspend_error={error}"));
                if !suspend {
                    return Err((
                        FailureKind::PresentationLost,
                        format!("恢复游戏失败：{error}"),
                    ));
                }
            }
            shared.suspended.store(guest.suspended(), Ordering::Release);
            stage.note(
                "guest_pause",
                if guest.suspended() {
                    "paused=1"
                } else {
                    "paused=0"
                },
                true,
            );
        }
        if guest.suspended() {
            drop(window_slot);
            server.wait_for_activity(IDLE_WAIT);
            continue;
        }
        let before = presented;
        while let Some(outcome) = server.state_mut().next_present_outcome() {
            match outcome {
                PresentOutcome::Shown { why, .. } => {
                    // Wine can present Steam's loader error before Unity ever starts. Do
                    // not credit that dialog to the game or clear its direct-launch history.
                    if presented == 0
                        && config.launch.direct
                        && config.launch.steam_api
                        && server.state().sole_toplevel_title_is("Steam Error")
                    {
                        drop(window_slot);
                        stderr_log.set_reason("steam_client_required");
                        shared.launch_failed(LaunchError::SteamClientRequired);
                        let _ = guest.stop();
                        return Err((
                            FailureKind::SpawnFailed,
                            "Steam reported a load error during direct launch".into(),
                        ));
                    }
                    if track_wayland {
                        transfers.record_wayland(why);
                    }
                    presented += 1;
                    if presented == 1 {
                        shared.apply(SessionEvent::Ready);
                    }
                    // The compositor records the actual presented buffer on
                    // last_fw/last_fh from PresentFrame of
                    // presentable_surface (first buffer-holding subsurface, else the
                    // toplevel), so a gamescope picture on a subsurface is not missed.
                    let (bw, bh) = (server.state().last_fw(), server.state().last_fh());
                    if bw > 0 && bh > 0 {
                        let ref_wh = server
                            .state()
                            .guest_logical_size()
                            .and_then(|(w, h)| (w > 0 && h > 0).then_some((w as u32, h as u32)))
                            .unwrap_or(surface_wh);
                        steam_note_present(
                            &mut steam_usable_present,
                            &mut steam_last_progress_ms,
                            &mut steam_max_present,
                            now,
                            bw,
                            bh,
                            ref_wh.0,
                            ref_wh.1,
                        );
                    }
                }
                // A fixed Surface cannot be reattached while waiting for the guest.
                PresentOutcome::Failed(e) if config.frontend == Frontend::NativeBridge => {
                    stderr_log.set_reason("presentation_lost");
                    return Err((FailureKind::PresentationLost, e));
                }
                PresentOutcome::Skipped | PresentOutcome::Failed(_) | PresentOutcome::Detached => {}
            }
        }
        // Count successful Android submissions for the first-frame budget and stall watchdog.
        // The worker may finish after a Surface swap. Keep the frame for
        // cadence and watchdog accounting, but credit only its actual target.
        if transfers.take_host_presents(&mut host_posts) {
            let (w, h) = host_posts.extent;
            shared.surface_present.record(host_posts.generation, true);
            server.state_mut().record_host_export_presents(&host_posts);
            let first = presented == 0;
            presented = presented.saturating_add(host_posts.count);
            json_presented = true;
            if first {
                shared.apply(SessionEvent::Ready);
            }
            let ref_wh = server
                .state()
                .guest_logical_size()
                .and_then(|(gw, gh)| (gw > 0 && gh > 0).then_some((gw as u32, gh as u32)))
                .unwrap_or(surface_wh);
            steam_note_present(
                &mut steam_usable_present,
                &mut steam_last_progress_ms,
                &mut steam_max_present,
                now,
                w,
                h,
                ref_wh.0,
                ref_wh.1,
            );
        }
        // `usable_present=`: the watchdog's own flag, so the app and the watchdog never disagree.
        if steam_usable_present && !shared.usable_present.load(Ordering::Acquire) {
            shared.usable_present.store(true, Ordering::Release);
            shared.milestone("steam_usable_present");
        }
        // Same rule as the app's takeover proxy (`frames>0`, and `guest_commits>0`): a shown
        // compositor present counts once a guest content commit backs it.
        if !first_present_marked
            && presented > 0
            && (json_presented || server.state().guest_content_commits() > 0)
            && (!desktop || desktop_session::ready(runtime))
        {
            let first_ms = now_ms(start);
            first_present_marked = true;
            first_present_at_ms = Some(first_ms);
            shared.mark_first_present(first_ms);
            shared.milestone("first_present");
            if let Some((attempt, root)) = direct_history
                && native_fallback_attempts == 0
            {
                let _ = with_direct_history(|| attempt.saw_frame(root, bridge_present));
            }
        }
        // Retain the effective component IDs and digests, not the current store defaults.
        // No automatic promotion: a visible splash or launcher is not gameplay.
        if attached
            && first_present_marked
            && presented >= 30
            && server.state().guest_content_commits() >= 30
            && let Some(trial) = components.game_trial.take()
            && let Some(root) = last_good_store_root(config)
        {
            let dir = PathBuf::from(root);
            let trial = Arc::new(trial);
            let _ = shared.game_trial.set(Arc::clone(&trial));
            if let Err(e) = std::thread::Builder::new()
                .name("lunet-game-trial".into())
                .spawn(move || {
                    if let Err(e) = trial.record(&dir) {
                        eprintln!("lunet-guest: game trial unavailable: {e}");
                    }
                })
            {
                eprintln!("lunet-guest: game trial writer unavailable: {e}");
            }
        }
        let guest_windows = server.state_mut().take_guest_commit_windows();
        // Keep the last complete second visible between UI polls.
        for sample in &guest_windows {
            last_guest_window_fps = Some(sample.fps);
            let pct = server.state().guest_commit_fps_p50_p90();
            let (p50, p90) = match pct {
                Some((a, b)) => (format!("{a:.2}"), format!("{b:.2}")),
                None => ("na".into(), "na".into()),
            };
            let line = format!(
                "lunet-guest-commit: window_start_ms={} count={} fps={:.2} total={} warmup={} mailbox_replaced={} compositor_frames={} p50={} p90={} max_gap_ms={} (guest_commit_fps; not game-render FPS)",
                sample.start_ms,
                sample.count,
                sample.fps,
                sample.total,
                u8::from(sample.warmup),
                server.state().replaced_frames(),
                server.state().frames(),
                p50,
                p90,
                sample.max_gap_ms,
            );
            #[cfg(target_os = "android")]
            lunet_wl_compositor::android::log::info(&line);
            #[cfg(not(target_os = "android"))]
            let _ = line;
        }
        if let Err(error) =
            component_trial.observe_guest_commits(server.state().guest_content_commits())
        {
            eprintln!("lunet-guest: cannot save the working component selection: {error}");
        }
        let transfer_counts = transfers.snapshot();
        if presented > before || transfer_counts != last_transfer_counts {
            last_transfer_counts = transfer_counts;
            // Drain both present paths before resetting: a Surface swap can leave old reports
            // queued. Never wait for a HUD read; the ring retains every intervening interval.
            if attached && let Ok(mut history) = shared.frame_times.try_lock() {
                if history.reset_pending {
                    server.state_mut().reset_frame_stats();
                    history.reset_pending = false;
                }
                server
                    .state()
                    .frame_stats()
                    .copy_frame_times_us(&mut history.values_us);
                if presented > before {
                    history.last_post = Some(Instant::now());
                }
            }
            let c = server.state();
            let frame = c.frame_status(transfer_counts, last_guest_window_fps);
            if let Ok(mut status) = shared.status.lock() {
                status.message.clear();
                status.frame = Some(frame);
                c.frame_stats()
                    .copy_frame_times_us(&mut status.intervals_us);
            }
        }
        drop(window_slot);
        stage.note("window_lock_exit", attachment, false);

        let waiting = if desktop {
            !first_present_marked
        } else {
            presented == 0
        };
        if waiting && now >= first_frame_ms {
            stderr_log.set_reason("no_first_frame");
            shared.launch_failed(LaunchError::NoFirstPresent);
            if desktop {
                shared.session_ended(desktop_session::session_end(None, Stopped::ReadyTimeout));
            }
            let tail = guest.stderr_tail().join("\n");
            let _ = guest.stop();
            return Err((
                FailureKind::NoFrame,
                format!("no first frame within {first_frame_ms} ms\n{tail}"),
            ));
        }
        if matches!(config.kind, GuestKind::Steam { .. }) && !steam_usable_present {
            if let Some(dir) = &steam_update_dir
                && steam_update_polled_ms
                    .is_none_or(|t| now.saturating_sub(t) >= STEAM_UPDATE_POLL_MS)
            {
                steam_update_polled_ms = Some(now);
                for signal in steam_update_sample(dir) {
                    steam_update.note(now, signal);
                }
            }
            match steam_watch_step(
                now,
                steam_deadline_ms,
                steam_extended,
                steam_last_progress_ms,
                STEAM_USABLE_PRESENT_MS,
                &mut steam_update,
            ) {
                SteamWatchStep::Running => {}
                SteamWatchStep::Extend {
                    deadline_ms,
                    by_update,
                } => {
                    steam_extended |= !by_update;
                    steam_deadline_ms = deadline_ms;
                    crate::android_diagnostics::record_application(serde_json::json!({
                        "event": "steam_present_budget_extended",
                        "max_present": format!("{}x{}", steam_max_present.0, steam_max_present.1),
                        "deadline_ms": steam_deadline_ms,
                        "by_update": by_update,
                        "update_extended_ms": steam_update.extended_ms(),
                        "update_last_progress_ms": steam_update.last_progress_ms(),
                    }));
                }
                SteamWatchStep::Fire { rule } => {
                    stderr_log.set_reason("steam_present_unavailable");
                    shared.launch_failed(LaunchError::SteamPresentUnavailable);
                    write_steam_present_unavailable_marker_with_update(
                        runtime,
                        steam_max_present,
                        rule,
                        &steam_update,
                    );
                    crate::android_diagnostics::record_application(serde_json::json!({
                        "event": "steam_present_unavailable",
                        "max_present": format!("{}x{}", steam_max_present.0, steam_max_present.1),
                        "rule": rule,
                        "update_extended": steam_update.extended(),
                        "update_extended_ms": steam_update.extended_ms(),
                        "update_last_progress_ms": steam_update.last_progress_ms(),
                    }));
                    let tail = guest.stderr_tail().join("\n");
                    let _ = guest.stop();
                    return Err((
                        FailureKind::NoFrame,
                        format!(
                            "no usable Steam present (max_present={}x{} rule={rule})\n{tail}",
                            steam_max_present.0, steam_max_present.1,
                        ),
                    ));
                }
            }
        }
        // Both Wayland and host-export submissions advance the same local frame count.
        if let Some(watchdog) = watchdog.as_mut()
            && let Some(SessionEvent::FallbackToStream(reason)) = watchdog.observe_surface(
                now,
                attached.then_some(surface_generation),
                presented > before,
            )
        {
            stderr_log.set_reason("present_stall");
            let tail = guest.stderr_tail().join("\n");
            let _ = guest.stop();
            return Err((
                reason,
                format!("no frame for {CONTENT_STALL_MS} ms\n{tail}"),
            ));
        }
        if let Some(dir) = volume_host_dir.as_deref()
            && now.saturating_sub(last_volume_check_ms) >= 1_000
        {
            last_volume_check_ms = now;
            if !crate::local_app::library_bind::host_dir_accessible(Path::new(dir)) {
                shared.launch_failed(LaunchError::GameVolumeUnavailable);
                stderr_log.set_reason("game_volume_unavailable");
                let tail = guest.stderr_tail().join("\n");
                let _ = guest.stop();
                return Err((
                    FailureKind::SpawnFailed,
                    format!("game volume unavailable\n{tail}"),
                ));
            }
        }
        #[cfg(any(target_os = "android", target_os = "linux"))]
        if let Some(monitor) = memory_guard.as_mut()
            && attached
        {
            monitor.sample(now);
        }
        stage.note("poll_enter", "", false);
        match guest.poll() {
            Ok(None) => {
                stage.note("poll_idle", "", false);
                // Poll only a live game, outside the window lock. A normal guest exit
                // keeps its own classification even if stderr contains earlier errors.
                if let Some(watch) = device_loss_watch.as_mut() {
                    let commits = server.state().guest_content_commits();
                    let active = attached && !shared.suspend_on_detach.load(Ordering::Acquire);
                    let loss = watch.tick(
                        now,
                        active.then_some(surface_generation),
                        presented,
                        commits,
                        || {
                            let queue = guest.stderr_tail_shared();
                            let lines = queue.try_lock().ok()?;
                            crate::vkd3d_device_loss::latest_error(&lines)
                        },
                    );
                    if let Some(loss) = loss
                        && !shared.stop.load(Ordering::Acquire)
                        && !shared.suspend_on_detach.load(Ordering::Acquire)
                        && shared.surface_generation.load(Ordering::Acquire) == surface_generation
                    {
                        stderr_log.set_reason("vkd3d_device_lost");
                        let mut detail = format!(
                            "vkd3d-proton VK_ERROR_DEVICE_LOST stalled_ms={} presented={presented} guest_commits={commits}\n{}",
                            loss.stalled_ms, loss.line,
                        );
                        crate::android_diagnostics::record_application(serde_json::json!({
                            "event": "vkd3d_device_lost",
                            "stalled_ms": loss.stalled_ms,
                            "presented": presented,
                            "guest_commits": commits,
                            "error": loss.line,
                        }));
                        // The reader must be able to finish draining stderr while stop joins it.
                        if let Err(error) = guest.stop_after_device_loss() {
                            detail.push_str(&format!("\nguest stop: {error}"));
                        }
                        let kind = if presented == 0 {
                            FailureKind::NoFrame
                        } else {
                            FailureKind::PresentationLost
                        };
                        return Err((kind, detail));
                    }
                }
            }
            Ok(Some(exit)) => {
                stage.note("poll_exited", &format!("exit={exit:?}"), true);
                let tail_now = guest.stderr_tail().join("\n");
                let exit_code_val = match exit {
                    lunet_guest_launcher::GuestExit::Clean => Some(0),
                    lunet_guest_launcher::GuestExit::Failed { code } => code,
                };
                if lunet_guest_launcher::native_fallback::should_fallback_to_proot(
                    runtime_mode,
                    exit_code_val,
                    None,
                    presented,
                    native_fallback_attempts,
                    &tail_now,
                ) {
                    native_fallback_attempts += 1;
                    let marker = lunet_guest_launcher::native_fallback::format_fallback_marker(
                        exit_code_val,
                        None,
                        &tail_now,
                    );
                    let _ = std::fs::write(runtime.join("native-sigsys-fallback.log"), marker);
                    lunet_wl_compositor::android::log::warn(
                        "lunet-guest-runtime: native SIGSYS detected before first frame; automatically retrying under PRoot",
                    );
                    crate::android_diagnostics::record_application(serde_json::json!({
                        "event": "native_direct_sigsys_fallback",
                        "exit_code": exit_code_val,
                    }));
                    let _ = guest.stop();
                    drop(evdevd_host.take());
                    if spec.input.is_some() {
                        reset_gamepad_feed(&input_path, &shared.gamepad).map_err(invalid)?;
                    }
                    #[cfg(any(target_os = "android", target_os = "linux"))]
                    drop(memory_guard.take());
                    runtime_mode = lunet_guest_launcher::native_guest::GuestRuntimeMode::Proot;
                    launch = build(&spec).map_err(|e| invalid(format!("launch plan: {e:?}")))?;
                    stderr_log = GuestStderrRecorder::new(PathBuf::from(&dirs.runtime_dir));
                    guest = GuestProcess::spawn(&launch)
                        .map_err(|e| (FailureKind::SpawnFailed, format!("spawn: {e}")))?;
                    stderr_log.attach(guest.stderr_tail_shared());
                    start = Instant::now();
                    watchdog = presentation.stall_watchdog();
                    device_loss_watch =
                        native_panvk_d3d12.then(crate::vkd3d_device_loss::DeviceLossWatch::default);
                    clock = SuspendClock::default();
                    stage.guest_pid = guest.id();
                    shared.milestone("spawn_proot_retry");
                    stage.note("native_sigsys_fallback_proot", "", true);
                    shared.set_status("retrying guest under proot");
                    continue;
                }
                lunet_wl_compositor::android::log::warn(&format!(
                    "lunet-guest: exited status={exit:?} presented={presented}"
                ));
                stderr_log.set_reason("guest_exited");
                if desktop {
                    let tail = guest.stderr_tail().join("\n");
                    return desktop_exit(shared, runtime, exit, first_present_marked, tail);
                }
                if presented == 0 && matches!(config.kind, GuestKind::WineApp(_)) {
                    if volume_host_dir.as_deref().is_some_and(|d| {
                        !crate::local_app::library_bind::host_dir_accessible(Path::new(d))
                    }) {
                        shared.launch_failed(LaunchError::GameVolumeUnavailable);
                    } else {
                        if let Some((attempt, root)) = direct_history
                            && native_fallback_attempts == 0
                            && !shared.stop.load(Ordering::Acquire)
                        {
                            let _ = with_direct_history(|| {
                                attempt.record_zero_frame_exit(root, bridge_present)
                            });
                        }
                        shared.launch_failed(LaunchError::wine_app_zero_frame_error(
                            config.launch.direct,
                            config.launch.steam_api,
                            !steamworks_bridge_absent,
                        ));
                    }
                } else if presented > 0
                    && matches!(config.kind, GuestKind::WineApp(_))
                    && let Some(first_ms) = first_present_at_ms
                    && let Some(err) = LaunchError::wine_app_early_post_present_error(
                        config.launch.direct,
                        config.launch.steam_api,
                        !steamworks_bridge_absent,
                        now.saturating_sub(first_ms),
                    )
                {
                    crate::android_diagnostics::record_application(serde_json::json!({
                        "event": "steamworks_bridge_early_exit",
                        "presented": presented,
                        "ms_since_first_present": now.saturating_sub(first_ms),
                    }));
                    shared.launch_failed(err);
                }
                // K50 13:24:49: `lunet-steam` exits 139 when the client segfaults; that is a
                // crash of the running client, not a spawn failure (FailureKind stays generic).
                if matches!(config.kind, GuestKind::Steam { .. })
                    && let Some(signal) = exit_code_signal(exit)
                {
                    shared.launch_crashed(signal);
                }
                let tail = guest.stderr_tail().join("\n");
                return match config.kind.exit_failure(exit, presented) {
                    Some(kind) => {
                        let detail =
                            if presented > 0 && matches!(config.kind, GuestKind::WineApp(_)) {
                                format_wine_midgame_crash_detail(exit, presented, &tail)
                            } else {
                                format!("guest exited {exit:?}\n{tail}")
                            };
                        Err((kind, detail))
                    }
                    None => {
                        shared.apply(SessionEvent::Stop);
                        shared.set_status("guest exited");
                        Ok(())
                    }
                };
            }
            Err(e) => {
                stage.note("poll_err", "", true);
                stderr_log.set_reason("guest_wait");
                return Err((FailureKind::SpawnFailed, format!("guest wait: {e}")));
            }
        }
        stage.note("wait_enter", "", false);
        let timeout =
            if input_delivery.needs_tick() || (!first_present_marked && host_export.is_some()) {
                INPUT_RETRY
            } else {
                IDLE_WAIT
            };
        server.wait_for_activity(timeout);
        stage.note("wait_exit", "", false);
    }
    stderr_log.set_reason("host-stop");
    stage.note("guest_stop_enter", "", true);
    if desktop {
        shared.session_ended(desktop_session::session_end(None, Stopped::ByHost));
    }
    let _ = guest.stop();
    stage.note("guest_stop_exit", "", true);
    let state = shared
        .record()
        .map(|r| r.state)
        .unwrap_or(SessionState::Stopped);
    if state != SessionState::Stopped {
        shared.apply(SessionEvent::Stop);
    }
    shared.set_status("stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        HANDLE_BASE, jlong, owns, parse_sha, release_pointer_for_handle, rollback_matches_session,
    };

    #[test]
    fn guest_handles_are_separate_from_stream_handles() {
        assert!(owns(HANDLE_BASE as jlong));
        assert!(!owns(1));
        assert_eq!(
            crate::android_input_route::native_input_route(HANDLE_BASE as jlong),
            crate::android_input_route::NativeInputRoute::Guest
        );
        assert_eq!(
            crate::android_input_route::native_input_route(1),
            crate::android_input_route::NativeInputRoute::Stream
        );
        assert_eq!(
            crate::android_input_route::native_input_route(0),
            crate::android_input_route::NativeInputRoute::None
        );
    }

    #[test]
    fn guest_release_pointer_does_not_call_stream() {
        let mut stream = 0u32;
        release_pointer_for_handle(HANDLE_BASE as jlong, || {
            stream += 1;
            Ok(())
        })
        .expect("guest release");
        assert_eq!(stream, 0);
    }

    #[test]
    fn stream_release_pointer_keeps_stream_error() {
        let mut stream = 0u32;
        release_pointer_for_handle(1, || {
            stream += 1;
            Ok(())
        })
        .expect("stream release ok");
        assert_eq!(stream, 1);
        let error =
            release_pointer_for_handle(1, || Err("Lunet input generation is closed".to_owned()))
                .expect_err("stream closed");
        assert_eq!(error, "Lunet input generation is closed");
    }

    #[test]
    fn sha_parses_hex() {
        let hex = "dfa1b6a53274085360b0c97e2e51ef7d70efed43b38ab5cba91a8e5af2f45633";
        assert_eq!(parse_sha(hex).expect("sha").0[0], 0xdf);
        assert!(parse_sha("xyz").is_err());
    }

    #[test]
    fn stale_rollback_from_another_game_is_not_prepended() {
        assert!(rollback_matches_session(
            "905340@unknown",
            Some("905340"),
            "steam"
        ));
        assert!(rollback_matches_session(
            "905340@12345",
            Some("905340"),
            "steam"
        ));
        assert!(!rollback_matches_session(
            "vkcube@unknown",
            Some("905340"),
            "steam"
        ));
        assert!(!rollback_matches_session(
            "9053400@unknown",
            Some("905340"),
            "steam"
        ));
        assert!(rollback_matches_session("vkcube@unknown", None, "vkcube"));
        assert!(!rollback_matches_session("vkcube@unknown", None, "steam"));
    }
}
