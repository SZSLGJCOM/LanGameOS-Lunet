//! Decide when the compositor can interpolate between guest frames. The pacer
//! uses the observed frame interval, display refresh and GPU submission budget.
//! Presentation timestamps are recorded separately from submitted frames.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Environment variable selecting host-side frame generation (`off` | `2x` | `auto`/`adaptive`).
pub const FRAME_GEN_ENV: &str = "LUNET_FRAME_GEN";

/// Maximum synthesized intermediate frames emitted between two consecutive real guest frames.
pub const MAX_SYNTH_PER_REAL: usize = 3;

/// Minimum real-frame interval (`~240 FPS`) accepted into the EMA pacer.
const MIN_CLAMP_DT_US: u64 = 4_000;
/// Maximum real-frame interval (`~8.3 FPS`) accepted into the EMA pacer.
const MAX_CLAMP_DT_US: u64 = 120_000;
/// Above this gap (`100 ms`, `< 10 FPS`), skip synthesis to avoid warping across loading hitches.
pub const MAX_ACTIVE_BASE_DT_US: u64 = 100_000;
/// Bypass synthesis near the panel refresh rate, where few slots remain.
const MAX_BASE_TO_DISPLAY_RATIO: f64 = 0.92;
/// Retry a measured GPU overrun on every eighth eligible synthesis.
const GPU_BACKOFF_FRAMES: u8 = 7;
/// Default assumed display refresh rate when the host has not yet reported one.
pub const DEFAULT_DISPLAY_HZ: u32 = 60;

static DISPLAY_MAX_HZ: AtomicU32 = AtomicU32::new(DEFAULT_DISPLAY_HZ);

static STAT_MULTIPLIER: AtomicU32 = AtomicU32::new(1);
static STAT_ACTIVE: AtomicBool = AtomicBool::new(false);
static STAT_BASE_FPS_X10: AtomicU32 = AtomicU32::new(0);
static STAT_OUT_FPS_X10: AtomicU32 = AtomicU32::new(0);
static STAT_SYNTH_US: AtomicU32 = AtomicU32::new(0);
static STAT_GPU_SYNTH_US: AtomicU32 = AtomicU32::new(0);
static STAT_GENERATED_FRAMES: AtomicU64 = AtomicU64::new(0);
static STAT_SCENE_CUTS: AtomicU64 = AtomicU64::new(0);
static STAT_DROPPED_LATE_SYNTH: AtomicU64 = AtomicU64::new(0);
static STAT_PRESENTED_REAL_FPS_X10: AtomicU32 = AtomicU32::new(0);
static STAT_PRESENTED_SYNTH_FPS_X10: AtomicU32 = AtomicU32::new(0);
static STAT_LAST_REAL_PRESENT_NS: AtomicU64 = AtomicU64::new(0);
static STAT_LAST_SYNTH_PRESENT_NS: AtomicU64 = AtomicU64::new(0);
static STAT_LAST_UPDATE_MS: AtomicU64 = AtomicU64::new(0);

struct PresentRateWindow {
    window_start_ns: u64,
    real_count: u32,
    synth_count: u32,
}

static PRESENT_RATE: std::sync::Mutex<PresentRateWindow> = std::sync::Mutex::new(PresentRateWindow {
    window_start_ns: 0,
    real_count: 0,
    synth_count: 0,
});

/// Host-side Vulkan Compute frame generation operating mode.
///
/// Numeric discriminants match the JNI wire contract (`0 = Off`, `2 = X2`, `3 = Adaptive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum FrameGenMode {
    /// Present guest frames without interpolation.
    #[default]
    Off = 0,
    /// Insert a midpoint when the display and frame budget allow it.
    X2 = 2,
    /// Schedule up to three intermediate frames at the available refresh slots.
    Adaptive = 3,
}

impl FrameGenMode {
    /// The status field `fg_mult` carries the mode code for adaptive generation.
    /// Only `X2` has a fixed requested ratio.
    pub const fn status_code(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::X2 => 2,
            Self::Adaptive => 3,
        }
    }

    /// Maximum synthesized intermediate frames per real guest frame.
    pub const fn max_synth_count(self) -> usize {
        match self {
            Self::Off => 0,
            Self::X2 => 1,
            Self::Adaptive => MAX_SYNTH_PER_REAL,
        }
    }

    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::X2 => "2x",
            Self::Adaptive => "auto",
        }
    }

    pub const fn from_native(raw: i32) -> Self {
        match raw {
            2 => Self::X2,
            1 | 3 => Self::Adaptive,
            _ => Self::Off,
        }
    }
}

/// Parse `LUNET_FRAME_GEN` (`off` | `2x` | `auto` / `adaptive` | legacy `3x`).
pub fn parse_frame_gen_mode(raw: Option<&str>) -> FrameGenMode {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return FrameGenMode::Off;
    };
    if s.eq_ignore_ascii_case("auto")
        || s.eq_ignore_ascii_case("adaptive")
        || s.eq_ignore_ascii_case("panel")
        || s.eq_ignore_ascii_case("3x")
        || s.eq_ignore_ascii_case("x3")
        || s == "3"
    {
        FrameGenMode::Adaptive
    } else if s.eq_ignore_ascii_case("2x")
        || s.eq_ignore_ascii_case("x2")
        || s == "2"
        || s.eq_ignore_ascii_case("on")
        || s.eq_ignore_ascii_case("true")
        || s.eq_ignore_ascii_case("yes")
    {
        FrameGenMode::X2
    } else {
        FrameGenMode::Off
    }
}

/// Read [`FRAME_GEN_ENV`] from the current process environment.
pub fn frame_gen_mode_from_env() -> FrameGenMode {
    parse_frame_gen_mode(std::env::var(FRAME_GEN_ENV).ok().as_deref())
}

/// Update the reported maximum display refresh rate (Hz) used for headroom gating and SurfaceFlinger
/// output refresh calculation.
pub fn set_display_max_hz(hz: u32) {
    let clamped = hz.clamp(1, 240);
    DISPLAY_MAX_HZ.store(clamped, Ordering::Release);
}

pub fn display_max_hz() -> u32 {
    DISPLAY_MAX_HZ.load(Ordering::Acquire).clamp(1, 240)
}

/// Request enough display slots for the guest cap and the configured interpolation mode.
pub fn effective_output_fps_target(
    base_fps_limit: Option<u32>,
    mode: FrameGenMode,
    panel_max_hz: u32,
) -> Option<u32> {
    let cap = base_fps_limit?;
    if panel_max_hz < 30 {
        // Do not turn a low-power readback into a vote for a higher display mode.
        return None;
    }
    let panel = panel_max_hz.clamp(30, 240);
    match mode {
        FrameGenMode::Off => Some(cap),
        FrameGenMode::X2 => Some(cap.saturating_mul(2).min(panel)),
        FrameGenMode::Adaptive => Some(cap.saturating_mul((MAX_SYNTH_PER_REAL + 1) as u32).min(panel)),
    }
}

/// Snapshot of frame generation telemetry for the status line, PerfOverlay, and diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameGenStats {
    pub multiplier: u32,
    pub active: bool,
    pub base_fps_x10: u32,
    pub output_fps_x10: u32,
    /// Host CPU submission + fence export latency EMA (microseconds).
    pub synth_us: u32,
    /// Measured GPU execution time EMA from `sync_file` hardware timestamps (microseconds).
    pub gpu_synth_us: u32,
    pub generated_frames: u64,
    pub scene_cuts: u64,
    /// Synthesized frames discarded because they missed their panel presentation deadline.
    pub dropped_late_synth: u64,
    /// SurfaceFlinger-observed real-frame presentation rate (`fps * 10`).
    pub presented_real_fps_x10: u32,
    /// SurfaceFlinger-observed synthetic-frame presentation rate (`fps * 10`).
    pub presented_synth_fps_x10: u32,
    /// Last SurfaceFlinger latch/present monotonic timestamp (ns) for a real frame.
    pub last_real_present_ns: u64,
    /// Last SurfaceFlinger latch/present monotonic timestamp (ns) for a synthetic frame.
    pub last_synth_present_ns: u64,
}

impl FrameGenStats {
    pub fn base_fps(self) -> f32 {
        self.base_fps_x10 as f32 / 10.0
    }

    pub fn output_fps(self) -> f32 {
        self.output_fps_x10 as f32 / 10.0
    }

    pub fn presented_real_fps(self) -> f32 {
        self.presented_real_fps_x10 as f32 / 10.0
    }

    pub fn presented_synth_fps(self) -> f32 {
        self.presented_synth_fps_x10 as f32 / 10.0
    }
}

/// Reset live telemetry counters on session start/stop.
pub fn reset_stats() {
    STAT_MULTIPLIER.store(1, Ordering::Relaxed);
    STAT_ACTIVE.store(false, Ordering::Relaxed);
    STAT_BASE_FPS_X10.store(0, Ordering::Relaxed);
    STAT_OUT_FPS_X10.store(0, Ordering::Relaxed);
    STAT_SYNTH_US.store(0, Ordering::Relaxed);
    STAT_GPU_SYNTH_US.store(0, Ordering::Relaxed);
    STAT_GENERATED_FRAMES.store(0, Ordering::Relaxed);
    STAT_SCENE_CUTS.store(0, Ordering::Relaxed);
    STAT_DROPPED_LATE_SYNTH.store(0, Ordering::Relaxed);
    STAT_PRESENTED_REAL_FPS_X10.store(0, Ordering::Relaxed);
    STAT_PRESENTED_SYNTH_FPS_X10.store(0, Ordering::Relaxed);
    STAT_LAST_REAL_PRESENT_NS.store(0, Ordering::Relaxed);
    STAT_LAST_SYNTH_PRESENT_NS.store(0, Ordering::Relaxed);
    STAT_LAST_UPDATE_MS.store(0, Ordering::Relaxed);
    if let Ok(mut w) = PRESENT_RATE.lock() {
        w.window_start_ns = 0;
        w.real_count = 0;
        w.synth_count = 0;
    }
}

/// Publish updated runtime telemetry from the Android framegen worker thread.
pub fn publish_stats(
    mode: FrameGenMode,
    base_fps: f32,
    output_fps: f32,
    synth_us: u32,
    generated_delta: u64,
    scene_cut: bool,
    now_ms: u64,
) {
    STAT_MULTIPLIER.store(mode.status_code(), Ordering::Relaxed);
    STAT_ACTIVE.store(generated_delta != 0, Ordering::Relaxed);
    STAT_BASE_FPS_X10.store((base_fps.clamp(0.0, 999.9) * 10.0).round() as u32, Ordering::Relaxed);
    STAT_OUT_FPS_X10.store((output_fps.clamp(0.0, 999.9) * 10.0).round() as u32, Ordering::Relaxed);
    STAT_SYNTH_US.store(synth_us, Ordering::Relaxed);
    if generated_delta > 0 {
        STAT_GENERATED_FRAMES.fetch_add(generated_delta, Ordering::Relaxed);
    }
    if scene_cut {
        STAT_SCENE_CUTS.fetch_add(1, Ordering::Relaxed);
    }
    STAT_LAST_UPDATE_MS.store(now_ms, Ordering::Relaxed);
}

/// Record a GPU execution duration sample (microseconds) from `sync_file` hardware timestamps.
pub fn record_gpu_synth_us(sample_us: u32) {
    let prev = STAT_GPU_SYNTH_US.load(Ordering::Relaxed);
    let next = if prev == 0 {
        sample_us
    } else {
        (prev.saturating_mul(3).saturating_add(sample_us)) / 4
    };
    STAT_GPU_SYNTH_US.store(next, Ordering::Relaxed);
}

/// Record synthetic frames skipped because they missed their display presentation deadline.
pub fn record_dropped_late_synth(delta: u64) {
    if delta > 0 {
        STAT_DROPPED_LATE_SYNTH.fetch_add(delta, Ordering::Relaxed);
    }
}

/// Record an actual SurfaceFlinger latch/present completion timestamp (ns) for a real or
/// synthetic frame, updating separate display-observed presentation rates.
pub fn record_host_present_timing(is_synth: bool, present_ns: u64) {
    if present_ns == 0 {
        return;
    }
    if is_synth {
        STAT_LAST_SYNTH_PRESENT_NS.store(present_ns, Ordering::Relaxed);
    } else {
        STAT_LAST_REAL_PRESENT_NS.store(present_ns, Ordering::Relaxed);
    }
    let mut w = PRESENT_RATE.lock().unwrap_or_else(|e| e.into_inner());
    if w.window_start_ns == 0 || present_ns < w.window_start_ns {
        // The first timestamp starts the interval. Count the frames which
        // finish after it, just as we do for every subsequent window.
        w.window_start_ns = present_ns;
        w.real_count = 0;
        w.synth_count = 0;
        return;
    }
    if is_synth {
        w.synth_count = w.synth_count.saturating_add(1);
    } else {
        w.real_count = w.real_count.saturating_add(1);
    }
    let elapsed_ns = present_ns.saturating_sub(w.window_start_ns);
    if elapsed_ns >= 1_000_000_000 {
        let elapsed_s = (elapsed_ns as f64) / 1_000_000_000.0;
        let real_x10 = (((w.real_count as f64) / elapsed_s) * 10.0)
            .clamp(0.0, 9999.0)
            .round() as u32;
        let synth_x10 = (((w.synth_count as f64) / elapsed_s) * 10.0)
            .clamp(0.0, 9999.0)
            .round() as u32;
        STAT_PRESENTED_REAL_FPS_X10.store(real_x10, Ordering::Relaxed);
        STAT_PRESENTED_SYNTH_FPS_X10.store(synth_x10, Ordering::Relaxed);
        w.window_start_ns = present_ns;
        w.real_count = 0;
        w.synth_count = 0;
    }
}

/// Read current frame generation telemetry snapshot.
pub fn snapshot_stats() -> FrameGenStats {
    FrameGenStats {
        multiplier: STAT_MULTIPLIER.load(Ordering::Relaxed),
        active: STAT_ACTIVE.load(Ordering::Relaxed),
        base_fps_x10: STAT_BASE_FPS_X10.load(Ordering::Relaxed),
        output_fps_x10: STAT_OUT_FPS_X10.load(Ordering::Relaxed),
        synth_us: STAT_SYNTH_US.load(Ordering::Relaxed),
        gpu_synth_us: STAT_GPU_SYNTH_US.load(Ordering::Relaxed),
        generated_frames: STAT_GENERATED_FRAMES.load(Ordering::Relaxed),
        scene_cuts: STAT_SCENE_CUTS.load(Ordering::Relaxed),
        dropped_late_synth: STAT_DROPPED_LATE_SYNTH.load(Ordering::Relaxed),
        presented_real_fps_x10: STAT_PRESENTED_REAL_FPS_X10.load(Ordering::Relaxed),
        presented_synth_fps_x10: STAT_PRESENTED_SYNTH_FPS_X10.load(Ordering::Relaxed),
        last_real_present_ns: STAT_LAST_REAL_PRESENT_NS.load(Ordering::Relaxed),
        last_synth_present_ns: STAT_LAST_SYNTH_PRESENT_NS.load(Ordering::Relaxed),
    }
}

/// Read the timestamp (ms) of the last telemetry publication.
pub fn last_stats_update_ms() -> u64 {
    STAT_LAST_UPDATE_MS.load(Ordering::Relaxed)
}

/// Compute `(uv_prev, uv_curr)` at continuous intermediate time `t ∈ [0, 1]` given bidirectional
/// motion `(mv_fwd = Prev -> Curr, mv_bwd = Curr -> Prev)` in normalized UV coordinates.
///
/// For a feature moving `+delta` from `Prev (t=0)` to `Curr (t=1)`:
/// - `mv_fwd = +delta`, `mv_bwd = -delta`
/// - At `t`: `x(t) = x_prev + t * delta`, so:
///   - `uv_prev = uv - t * mv_fwd`
///   - `uv_curr = uv - (1 - t) * mv_bwd`
///
/// Must stay strictly identical to `fg_flow_project.comp` and `fg_synthesize.comp`.
pub fn bidirectional_warp_uvs(
    uv: (f32, f32),
    mv_fwd_prev_to_curr: (f32, f32),
    mv_bwd_curr_to_prev: (f32, f32),
    alpha: f32,
) -> ((f32, f32), (f32, f32)) {
    let t = alpha.clamp(0.0, 1.0);
    let uv_prev = (
        (uv.0 - t * mv_fwd_prev_to_curr.0).clamp(0.0, 1.0),
        (uv.1 - t * mv_fwd_prev_to_curr.1).clamp(0.0, 1.0),
    );
    let uv_curr = (
        (uv.0 - (1.0 - t) * mv_bwd_curr_to_prev.0).clamp(0.0, 1.0),
        (uv.1 - (1.0 - t) * mv_bwd_curr_to_prev.1).clamp(0.0, 1.0),
    );
    (uv_prev, uv_curr)
}

/// Compute directional occlusion-guided blend weights `(w_prev, w_curr)` summing to `1.0`.
///
/// Physics contract (matching `fg_synthesize.comp`):
/// - `occ_fwd` (evaluated at `uv_prev`): high when background visible in `Prev` gets covered by a
///   moving foreground object in `Curr` -> **trust `Prev`** (`w_prev -> ~1`).
/// - `occ_bwd` (evaluated at `uv_curr`): high when background hidden behind foreground in `Prev`
///   becomes newly exposed in `Curr` -> **trust `Curr`** (`w_curr -> ~1`).
/// - When both are low (mutually visible), falls back to clean `(1 - alpha, alpha)`.
pub fn asymmetric_occlusion_weights(alpha: f32, occ_fwd: f32, occ_bwd: f32) -> (f32, f32) {
    let t = alpha.clamp(0.0, 1.0);
    let op = occ_fwd.clamp(0.0, 1.0);
    let oc = occ_bwd.clamp(0.0, 1.0);
    let prefer_prev = op * (1.0 - oc);
    let prefer_curr = oc * (1.0 - op);
    let wp = (1.0 - t) * (1.0 - 0.96 * prefer_curr) + 0.96 * prefer_prev * t;
    let wc = t * (1.0 - 0.96 * prefer_prev) + 0.96 * prefer_curr * (1.0 - t);
    let sum = (wp + wc).max(1e-5);
    (wp / sum, wc / sum)
}

/// GPU-computed whole-frame scene-cut statistics (`fg_scene_cut.comp` `std430` layout).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SceneCutBlock {
    /// Whole-frame mean L1 luma difference in `[0.0, 1.0]`.
    pub mean_diff: f32,
    /// Fraction of L4 pixels exceeding the per-pixel change threshold (`0.16`).
    pub high_diff_fraction: f32,
    /// Absolute change in global mean luma (catches white/black flashes).
    pub global_luma_jump: f32,
    /// Normalized Cross-Correlation in `[-1.0, 1.0]` (low on hard cuts, ~1 on lighting shifts).
    pub ncc: f32,
    /// `1` if the GPU classified this transition as a hard scene cut, else `0`.
    pub is_cut: u32,
    pub frame_seq: u32,
    pub _pad0: u32,
    pub _pad1: u32,
}

const _: () = assert!(std::mem::size_of::<SceneCutBlock>() == 32);

/// Classify a whole-frame scene cut from L4 luma statistics (exact contract with `fg_scene_cut.comp`).
pub fn classify_scene_cut(
    mean_diff: f32,
    high_diff_fraction: f32,
    global_luma_jump: f32,
    ncc: f32,
) -> bool {
    mean_diff >= 0.32
        || (mean_diff >= 0.20 && high_diff_fraction >= 0.48 && ncc < 0.55)
        || (global_luma_jump >= 0.28 && high_diff_fraction >= 0.38)
        || (ncc < 0.25 && mean_diff >= 0.14)
}

/// Monotonic causal presentation plan for one arriving real guest frame `N` (given prior `N-1`).
///
/// Supports continuous-time synthesis of `0..=MAX_SYNTH_PER_REAL` intermediate frames at arbitrary
/// fractional `t ∈ (0, 1)` aligned to physical display refresh slots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameGenPlan {
    pub synth_count: usize,
    pub synth_alphas: [f32; MAX_SYNTH_PER_REAL],
    pub synth_delays_us: [u64; MAX_SYNTH_PER_REAL],
    /// Strict presentation deadline (relative to real-frame arrival) for each synthesized frame.
    /// Any synthetic frame missing its deadline is dropped immediately so `Real(N)` is never delayed.
    pub synth_deadlines_us: [u64; MAX_SYNTH_PER_REAL],
    pub real_delay_us: u64,
    pub ema_dt_us: u64,
    pub active: bool,
}

impl FrameGenPlan {
    /// Only pace slots which actually made it to SurfaceFlinger. If the first synthesis was
    /// dropped, release the real frame immediately instead of waiting for a now empty window.
    pub fn real_delay_after(&self, emitted: usize) -> u64 {
        if emitted >= self.synth_count {
            self.real_delay_us
        } else {
            self.synth_delays_us[emitted]
        }
    }

    pub const fn passthrough(ema_dt_us: u64) -> Self {
        Self {
            synth_count: 0,
            synth_alphas: [0.0; MAX_SYNTH_PER_REAL],
            synth_delays_us: [0; MAX_SYNTH_PER_REAL],
            synth_deadlines_us: [0; MAX_SYNTH_PER_REAL],
            real_delay_us: 0,
            ema_dt_us,
            active: false,
        }
    }
}

/// Choose from slots already released by the compositor. The last real frame remains an input
/// to the current flow pass even if it is no longer being scanned out.
pub fn writable_slot(
    count: usize,
    cursor: usize,
    previous: Option<usize>,
    released: impl Fn(usize) -> bool,
) -> Option<usize> {
    (0..count).map(|offset| (cursor + offset) % count)
        .find(|&index| Some(index) != previous && released(index))
}

/// Stateful continuous-time EMA pacer with physical panel refresh-slot budgeting and GPU load guard.
#[derive(Debug, Clone)]
pub struct FrameGenPacer {
    last_real_us: Option<u64>,
    ema_dt_us: u64,
    stable_frames: u32,
    /// Accumulated fractional panel-refresh budget (us) for non-integer ratios such as
    /// `40→60 Hz` (`1.5×`), `45→60 Hz` (`1.33×`), or `48→120 Hz` (`2.5×`).
    spare_panel_budget_us: u64,
    missed_gpu_budget: u8,
}

impl Default for FrameGenPacer {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameGenPacer {
    pub fn new() -> Self {
        Self {
            last_real_us: None,
            ema_dt_us: 33_333,
            stable_frames: 0,
            spare_panel_budget_us: 0,
            missed_gpu_budget: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn has_display_headroom(&self, panel_max_hz: u32) -> bool {
        panel_max_hz >= 30
            && self.stable_frames != 0
            && 1_000_000.0 / (self.ema_dt_us as f64)
                < f64::from(panel_max_hz.min(240)) * MAX_BASE_TO_DISPLAY_RATIO
    }

    /// Keep fractional frame pairs, but skip full-screen copies during GPU
    /// backoff. Seed a fresh pair one frame before the next timed attempt.
    pub fn needs_history(&self, panel_max_hz: u32) -> bool {
        self.has_display_headroom(panel_max_hz)
            && matches!(self.missed_gpu_budget, 0 | GPU_BACKOFF_FRAMES)
    }

    pub fn ema_base_fps(&self) -> f32 {
        if self.ema_dt_us == 0 {
            0.0
        } else {
            1_000_000.0 / (self.ema_dt_us as f32)
        }
    }

    /// Record arrival of a real frame at monotonic timestamp `now_us` and compute a continuous-time
    /// presentation plan constrained to physical `panel_max_hz` slots and `gpu_synth_us` budget.
    pub fn on_real_frame(
        &mut self,
        now_us: u64,
        mode: FrameGenMode,
        panel_max_hz: u32,
        scene_cut: bool,
        gpu_synth_us: u32,
    ) -> FrameGenPlan {
        let prev = self.last_real_us.replace(now_us);
        let Some(prev_us) = prev else {
            self.stable_frames = 0;
            self.spare_panel_budget_us = 0;
            return FrameGenPlan::passthrough(self.ema_dt_us);
        };

        let raw_dt_us = now_us.saturating_sub(prev_us);
        if raw_dt_us == 0 || raw_dt_us > MAX_ACTIVE_BASE_DT_US {
            self.stable_frames = 0;
            self.spare_panel_budget_us = 0;
            self.missed_gpu_budget = 0;
            return FrameGenPlan::passthrough(self.ema_dt_us);
        }

        let clamped_dt = raw_dt_us.clamp(MIN_CLAMP_DT_US, MAX_CLAMP_DT_US);
        if self.stable_frames == 0 {
            self.ema_dt_us = clamped_dt;
        } else {
            self.ema_dt_us = (self.ema_dt_us * 3 + clamped_dt) / 4;
        }
        self.stable_frames = self.stable_frames.saturating_add(1);

        if scene_cut {
            // Hard scene cut: bypass across `(prev -> curr)` and keep `curr` as frame 1 of the
            // new scene so the very next frame pairs cleanly without stale-scene mixing.
            self.stable_frames = 1;
            self.spare_panel_budget_us = 0;
            self.missed_gpu_budget = 0;
            return FrameGenPlan::passthrough(self.ema_dt_us);
        }

        if !mode.is_enabled() || self.stable_frames < 2 || !self.has_display_headroom(panel_max_hz) {
            self.spare_panel_budget_us = 0;
            self.missed_gpu_budget = 0;
            return FrameGenPlan::passthrough(self.ema_dt_us);
        }
        let panel_hz_u32 = panel_max_hz.min(240);
        let panel_period_us = (1_000_000u64 / u64::from(panel_hz_u32)).max(4_000);
        let min_display_step_us = (panel_period_us * 85) / 100;
        let slots_per_base = (self.ema_dt_us as f64) / (panel_period_us as f64);

        // If measured GPU time exceeds 55% of a refresh interval, cap
        // adaptive synthesis at one intermediate frame to leave time for rendering.
        let mut max_synths = mode.max_synth_count().min(MAX_SYNTH_PER_REAL);
        if max_synths > 1 && u64::from(gpu_synth_us) > (panel_period_us * 55) / 100 {
            max_synths = 1;
        }

        // Continuous-time refresh-slot budgeting:
        // Determine exact guaranteed integer intermediate slots + fractional spare-slot rollover
        // so average submitted rate smoothly matches `min(base * (max_synths + 1), panel_hz)` even
        // on non-integer refresh ratios (`40→60`, `45→60`, `48→120`, `36→144`).
        let total_slots_floor = (slots_per_base + 0.08).floor().max(1.0) as usize;
        let base_synths = total_slots_floor.saturating_sub(1).min(max_synths);

        let eff_synth = if base_synths >= max_synths {
            self.spare_panel_budget_us = 0;
            max_synths
        } else {
            let consumed_us = (base_synths as u64 + 1).saturating_mul(panel_period_us);
            if self.ema_dt_us > consumed_us {
                let spare = self.ema_dt_us - consumed_us;
                let total_spare = self.spare_panel_budget_us.saturating_add(spare);
                if total_spare >= panel_period_us {
                    self.spare_panel_budget_us = total_spare
                        .saturating_sub(panel_period_us)
                        .min(panel_period_us);
                    (base_synths + 1).min(max_synths)
                } else {
                    self.spare_panel_budget_us = total_spare;
                    base_synths
                }
            } else {
                self.spare_panel_budget_us = 0;
                base_synths
            }
        };

        if eff_synth == 0 {
            return FrameGenPlan::passthrough(self.ema_dt_us);
        }

        // Clamp total causal window slightly under `ema_dt_us` (`0.94x`) so the delayed real frame
        // always finishes before the next real frame arrives even under small frame-time variance.
        let paced_dt = (self.ema_dt_us * 94) / 100;
        let denom = (eff_synth + 1) as u64;
        let raw_step = paced_dt / denom;
        let step = if raw_step >= min_display_step_us {
            raw_step
        } else if (eff_synth as u64).saturating_mul(min_display_step_us) <= paced_dt {
            min_display_step_us
        } else {
            raw_step.max(1_000)
        };

        let mut synth_alphas = [0.0f32; MAX_SYNTH_PER_REAL];
        let mut synth_delays_us = [0u64; MAX_SYNTH_PER_REAL];
        let mut synth_deadlines_us = [0u64; MAX_SYNTH_PER_REAL];
        let deadline_margin_us = (step / 6).clamp(800, 1_500);

        for s in 0..eff_synth {
            let delay = (s as u64).saturating_mul(step);
            let next_slot = ((s as u64) + 1).saturating_mul(step);
            synth_delays_us[s] = delay;
            synth_deadlines_us[s] = next_slot
                .saturating_sub(deadline_margin_us)
                .max(delay + step / 2);

            // Continuous-time alpha aligned to actual display slot fraction.
            let alpha = if eff_synth == 1 && slots_per_base < 1.85 {
                ((next_slot as f32) / (self.ema_dt_us as f32)).clamp(0.25, 0.75)
            } else {
                ((s + 1) as f32) / ((eff_synth + 1) as f32)
            };
            synth_alphas[s] = alpha;
        }

        let real_delay_us = (eff_synth as u64).saturating_mul(step).min(paced_dt);

        // If even one flow pass cannot finish in time, favour the real frame. A bounded
        // re-sample is essential: with synthesis disabled no new GPU timings arrive.
        if u64::from(gpu_synth_us) >= synth_deadlines_us[0]
            && self.missed_gpu_budget < GPU_BACKOFF_FRAMES
        {
            self.missed_gpu_budget += 1;
            return FrameGenPlan::passthrough(self.ema_dt_us);
        }
        self.missed_gpu_budget = 0;

        FrameGenPlan {
            synth_count: eff_synth,
            synth_alphas,
            synth_delays_us,
            synth_deadlines_us,
            real_delay_us,
            ema_dt_us: self.ema_dt_us,
            active: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_generation_environment_and_native_values() {
        assert_eq!(parse_frame_gen_mode(None), FrameGenMode::Off);
        assert_eq!(parse_frame_gen_mode(Some("off")), FrameGenMode::Off);
        assert_eq!(parse_frame_gen_mode(Some("1x")), FrameGenMode::Off);
        assert_eq!(parse_frame_gen_mode(Some("2x")), FrameGenMode::X2);
        assert_eq!(parse_frame_gen_mode(Some("X2")), FrameGenMode::X2);
        assert_eq!(parse_frame_gen_mode(Some("2")), FrameGenMode::X2);
        assert_eq!(parse_frame_gen_mode(Some("on")), FrameGenMode::X2);
        assert_eq!(parse_frame_gen_mode(Some("auto")), FrameGenMode::Adaptive);
        assert_eq!(parse_frame_gen_mode(Some("adaptive")), FrameGenMode::Adaptive);
        // Legacy "3x" configs continue parsing smoothly into Adaptive continuous-time mode.
        assert_eq!(parse_frame_gen_mode(Some("3x")), FrameGenMode::Adaptive);
        assert_eq!(parse_frame_gen_mode(Some("3")), FrameGenMode::Adaptive);
        assert_eq!(FrameGenMode::X2.status_code(), 2);
        assert_eq!(FrameGenMode::Adaptive.max_synth_count(), MAX_SYNTH_PER_REAL);

        for mode in [FrameGenMode::Off, FrameGenMode::X2, FrameGenMode::Adaptive] {
            assert_eq!(FrameGenMode::from_native(mode as i32), mode);
            assert_eq!(parse_frame_gen_mode(Some(mode.label())), mode);
        }
        assert_eq!(FrameGenMode::from_native(1), FrameGenMode::Adaptive);
        assert_eq!(FrameGenMode::from_native(258), FrameGenMode::Off);
    }

    #[test]
    fn output_refresh_scales_cap_up_to_panel_max() {
        assert_eq!(effective_output_fps_target(Some(30), FrameGenMode::Off, 120), Some(30));
        assert_eq!(effective_output_fps_target(Some(30), FrameGenMode::X2, 120), Some(60));
        assert_eq!(effective_output_fps_target(Some(30), FrameGenMode::Adaptive, 120), Some(120));
        assert_eq!(effective_output_fps_target(Some(45), FrameGenMode::Adaptive, 120), Some(120));
        assert_eq!(effective_output_fps_target(Some(40), FrameGenMode::X2, 60), Some(60));
        assert_eq!(effective_output_fps_target(None, FrameGenMode::X2, 120), None);
    }

    #[test]
    fn busy_scanout_slots_are_never_overwritten() {
        assert_eq!(writable_slot(3, 2, Some(0), |_| false), None);
        assert_eq!(writable_slot(3, 2, Some(0), |i| i == 0), None);
        assert_eq!(writable_slot(3, 2, Some(0), |i| i < 2), Some(1));
        assert_eq!(writable_slot(4, 3, None, |_| true), Some(3));
    }

    #[test]
    fn missing_slots_shorten_real_frame_delay_and_gpu_guard_recovers() {
        let mut pacer = FrameGenPacer::new();
        let mut tick = 0;
        let mut next = |gpu| {
            tick += 25_000;
            pacer.on_real_frame(tick, FrameGenMode::Adaptive, 120, false, gpu)
        };
        next(0);
        next(0);
        let plan = next(0);
        assert_eq!(plan.synth_count, 2);
        assert_eq!(plan.real_delay_after(0), 0);
        assert_eq!(plan.real_delay_after(1), plan.synth_delays_us[1]);
        assert_eq!(plan.real_delay_after(2), plan.real_delay_us);
        assert!(!next(20_000).active);
        assert!((0..8).any(|_| next(20_000).active));
        assert_eq!(next(1_000).synth_count, 2);
    }

    #[test]
    fn pacer_emits_monotonic_continuous_time_schedules_and_respects_guards() {
        let mut pacer = FrameGenPacer::new();
        // Frame 0: no history -> passthrough.
        let p0 = pacer.on_real_frame(0, FrameGenMode::X2, 120, false, 1_200);
        assert!(!p0.active);
        assert_eq!(p0.synth_count, 0);

        // Frame 1 (25 ms -> 40 FPS): warmup -> passthrough.
        let p1 = pacer.on_real_frame(25_000, FrameGenMode::X2, 120, false, 1_200);
        assert!(!p1.active);

        // Frame 2 (40 FPS on 120 Hz in X2 mode): steady 2x at t=0.5.
        let p2 = pacer.on_real_frame(50_000, FrameGenMode::X2, 120, false, 1_200);
        assert!(p2.active);
        assert_eq!(p2.synth_count, 1);
        assert!((p2.synth_alphas[0] - 0.5).abs() < 1e-4);
        assert_eq!(p2.synth_delays_us[0], 0);
        assert!(p2.real_delay_us > p2.synth_deadlines_us[0]);

        // Scene cut -> cleanly bypasses synthesis.
        let p_cut = pacer.on_real_frame(75_000, FrameGenMode::X2, 120, true, 1_200);
        assert!(!p_cut.active);
        assert_eq!(p_cut.synth_count, 0);

        // Adaptive mode at 40 FPS on 120 Hz (3.0 slots/base) emits 2 intermediate frames (1/3, 2/3).
        let p3 = pacer.on_real_frame(100_000, FrameGenMode::Adaptive, 120, false, 1_200);
        assert!(p3.active);
        assert_eq!(p3.synth_count, 2);
        assert!((p3.synth_alphas[0] - (1.0 / 3.0)).abs() < 1e-4);
        assert!((p3.synth_alphas[1] - (2.0 / 3.0)).abs() < 1e-4);
        assert_eq!(p3.synth_delays_us[0], 0);
        assert!(p3.synth_delays_us[1] > p3.synth_deadlines_us[0]);
        assert!(p3.real_delay_us > p3.synth_deadlines_us[1]);

        // GPU budget guard: if GPU compute takes 6 ms on 120 Hz (8.33 ms slot), Adaptive steps down to 1 synth.
        let p_heavy = pacer.on_real_frame(125_000, FrameGenMode::Adaptive, 120, false, 6_000);
        assert!(p_heavy.active);
        assert_eq!(p_heavy.synth_count, 1);

        // Hitch (> 100 ms) -> resets warmup and bypasses synthesis.
        let p_hitch = pacer.on_real_frame(400_000, FrameGenMode::X2, 120, false, 1_200);
        assert!(!p_hitch.active);
    }

    #[test]
    fn pacer_matches_non_integer_ratios_and_never_overflows_panel_refresh() {
        // 40 FPS (25 ms) on 60 Hz panel in Adaptive mode -> continuous-time 1.5x -> <= 60 Hz.
        let mut pacer = FrameGenPacer::new();
        let mut total_submitted = 0u32;
        let mut max_synths = 0usize;
        for i in 0..42u64 {
            let plan = pacer.on_real_frame(i * 25_000, FrameGenMode::Adaptive, 60, false, 1_300);
            if i >= 2 {
                total_submitted += 1 + plan.synth_count as u32;
                max_synths = max_synths.max(plan.synth_count);
            }
        }
        assert_eq!(max_synths, 1);
        assert!((58..=60).contains(&total_submitted), "got {total_submitted}");

        // 48 FPS (20.833 ms) on 120 Hz panel -> continuous-time 2.5x -> ~120 Hz (alternates 1 & 2 synths).
        let mut pacer48 = FrameGenPacer::new();
        let mut total_120 = 0u32;
        for i in 0..50u64 {
            let plan = pacer48.on_real_frame(i * 20_833, FrameGenMode::Adaptive, 120, false, 1_300);
            if i >= 2 {
                total_120 += 1 + plan.synth_count as u32;
            }
        }
        assert!((116..=121).contains(&total_120), "48 FPS on 120 Hz emitted {total_120}");

        // 36 FPS on 144 Hz panel (4.0 slots/base) -> 3 synths (0.25, 0.50, 0.75).
        let mut pacer144 = FrameGenPacer::new();
        pacer144.on_real_frame(0, FrameGenMode::Adaptive, 144, false, 1_100);
        pacer144.on_real_frame(27_778, FrameGenMode::Adaptive, 144, false, 1_100);
        let p = pacer144.on_real_frame(55_556, FrameGenMode::Adaptive, 144, false, 1_100);
        assert!(p.active);
        assert_eq!(p.synth_count, 3);
        assert!((p.synth_alphas[0] - 0.25).abs() < 1e-4);
        assert!((p.synth_alphas[1] - 0.50).abs() < 1e-4);
        assert!((p.synth_alphas[2] - 0.75).abs() < 1e-4);
    }

    #[test]
    fn low_power_readback_clears_surface_vote_and_stops_synthesis() {
        for mode in [FrameGenMode::Off, FrameGenMode::X2, FrameGenMode::Adaptive] {
            assert_eq!(effective_output_fps_target(Some(45), mode, 24), None);
        }
        let mut pacer = FrameGenPacer::new();
        for i in 0..10 {
            let plan = pacer.on_real_frame(i * 40_000, FrameGenMode::Adaptive, 24, false, 1_000);
            assert!(!plan.active);
            assert_eq!(plan.synth_count, 0);
        }
        assert!(pacer.on_real_frame(400_000, FrameGenMode::Adaptive, 120, false, 1_000).active);
    }

    #[test]
    fn adaptive_history_skips_panel_rate_but_keeps_fractional_pairs() {
        let mut pacer = FrameGenPacer::new();
        for index in 0..120 {
            let plan = pacer.on_real_frame(index * 8_333, FrameGenMode::Adaptive, 120, false, 500);
            assert!(!plan.active);
            assert!(!pacer.needs_history(120));
        }
        // The panel gets faster. Seed one fresh image before using the new pair.
        assert!(pacer.needs_history(144));
        assert!(!pacer.needs_history(24));
        pacer.reset();
        let mut synths = 0;
        for index in 0..61 {
            let plan = pacer.on_real_frame(index * 25_000, FrameGenMode::Adaptive, 60, false, 500);
            assert_eq!(pacer.needs_history(60), index != 0);
            synths += plan.synth_count;
        }
        assert!((28..=30).contains(&synths));
        pacer.on_real_frame(4_000_000, FrameGenMode::Adaptive, 60, false, 500);
        assert!(!pacer.needs_history(60));
    }

    #[test]
    fn overloaded_gpu_skips_history_until_the_frame_before_the_next_probe() {
        for mode in [FrameGenMode::X2, FrameGenMode::Adaptive] {
            let mut pacer = FrameGenPacer::new();
            for i in 0..3 {
                pacer.on_real_frame(i * 25_000, mode, 120, false, 1_000);
            }
            for i in 3..11 {
                let plan = pacer.on_real_frame(i * 25_000, mode, 120, false, 20_000);
                assert_eq!(plan.active, i == 10);
                assert_eq!(pacer.needs_history(120), i >= 9);
            }
            // A pause resets both the budget and the pair of source frames.
            pacer.on_real_frame(275_000, mode, 120, false, 20_000);
            assert!(!pacer.needs_history(120));
            pacer.on_real_frame(500_000, mode, 120, false, 1_000);
            assert!(!pacer.needs_history(120));
            pacer.on_real_frame(525_000, mode, 120, false, 1_000);
            assert!(pacer.needs_history(120));
            assert!(pacer.on_real_frame(550_000, mode, 120, false, 1_000).active);
        }
    }

    #[test]
    fn pacer_skips_synthesis_when_already_near_panel_refresh() {
        let mut pacer = FrameGenPacer::new();
        pacer.on_real_frame(0, FrameGenMode::X2, 60, false, 1_000);
        pacer.on_real_frame(16_666, FrameGenMode::X2, 60, false, 1_000);
        let p = pacer.on_real_frame(33_333, FrameGenMode::X2, 60, false, 1_000);
        assert!(!p.active);
        assert!(!pacer.needs_history(60));

        let p120 = pacer.on_real_frame(50_000, FrameGenMode::X2, 120, false, 1_000);
        assert!(p120.active);
        assert_eq!(p120.synth_count, 1);
    }

    #[test]
    fn bidirectional_warp_and_asymmetric_occlusion_are_physically_exact() {
        // Feature moving +9 px right across 64px texture: mv_fwd = +9/64, mv_bwd = -9/64.
        const W: usize = 64;
        const H: usize = 16;
        let render_spot = |cx: f32, cy: f32| -> Vec<f32> {
            let mut img = vec![0.0f32; W * H];
            for y in 0..H {
                for x in 0..W {
                    let dx = (x as f32 + 0.5) - cx;
                    let dy = (y as f32 + 0.5) - cy;
                    img[y * W + x] = (-(dx * dx + dy * dy) / 2.5).exp();
                }
            }
            img
        };
        let sample = |img: &[f32], uv: (f32, f32)| -> f32 {
            let fx = (uv.0 * W as f32 - 0.5).clamp(0.0, (W - 1) as f32);
            let fy = (uv.1 * H as f32 - 0.5).clamp(0.0, (H - 1) as f32);
            let x0 = fx.floor() as usize;
            let y0 = fy.floor() as usize;
            let x1 = (x0 + 1).min(W - 1);
            let y1 = (y0 + 1).min(H - 1);
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;
            let top = img[y0 * W + x0] * (1.0 - tx) + img[y0 * W + x1] * tx;
            let bot = img[y1 * W + x0] * (1.0 - tx) + img[y1 * W + x1] * tx;
            top * (1.0 - ty) + bot * ty
        };

        let prev = render_spot(10.5, 8.5);
        let curr = render_spot(19.5, 8.5);
        let mv_fwd = (9.0 / W as f32, 0.0);
        let mv_bwd = (-9.0 / W as f32, 0.0);

        for (alpha, expected_x) in [
            (0.25, 12.75f32),
            (1.0 / 3.0, 13.5f32),
            (0.5, 15.0f32),
            (2.0 / 3.0, 16.5f32),
            (0.75, 17.25f32),
        ] {
            let mut wx = 0.0f32;
            let mut ws = 0.0f32;
            for y in 0..H {
                for x in 0..W {
                    let uv = ((x as f32 + 0.5) / W as f32, (y as f32 + 0.5) / H as f32);
                    let (uv_p, uv_c) = bidirectional_warp_uvs(uv, mv_fwd, mv_bwd, alpha);
                    let val = sample(&prev, uv_p) * (1.0 - alpha) + sample(&curr, uv_c) * alpha;
                    wx += (x as f32 + 0.5) * val;
                    ws += val;
                }
            }
            let cx = wx / ws;
            assert!(
                (cx - expected_x).abs() < 0.05,
                "alpha={alpha}: expected {expected_x}, got {cx}"
            );
        }

        // Occlusion physics check:
        // Newly disoccluded in Curr (occ_fwd=0, occ_bwd=1) -> trusts Curr (>95%).
        let (wp, wc) = asymmetric_occlusion_weights(0.5, 0.0, 1.0);
        assert!(wc > 0.95 && wp < 0.05, "disocclusion weights ({wp}, {wc})");
        // About to be occluded in Curr (occ_fwd=1, occ_bwd=0) -> trusts Prev (>95%).
        let (wp, wc) = asymmetric_occlusion_weights(0.5, 1.0, 0.0);
        assert!(wp > 0.95 && wc < 0.05, "occlusion weights ({wp}, {wc})");
        // Mutually visible -> clean (1-t, t).
        let (wp, wc) = asymmetric_occlusion_weights(0.3, 0.0, 0.0);
        assert!((wp - 0.7).abs() < 1e-4 && (wc - 0.3).abs() < 1e-4);
    }

    #[test]
    fn scene_cut_classifier_uses_ncc_luma_jump_and_high_diff() {
        // Static / gentle motion -> not a cut.
        assert!(!classify_scene_cut(0.02, 0.01, 0.01, 0.98));
        // Lighting/exposure shift (same structure, high NCC) -> not a cut.
        assert!(!classify_scene_cut(0.16, 0.30, 0.15, 0.92));
        // Low correlation can indicate a cut even at equal brightness.
        assert!(classify_scene_cut(0.18, 0.35, 0.02, 0.12));
        // A white flash counts as a cut.
        assert!(classify_scene_cut(0.65, 0.88, 0.75, 0.10));
    }

    #[test]
    fn telemetry_tracks_gpu_time_late_drops_and_observed_present_rates() {
        let _serial = crate::session_effects::TEST_LOCK.lock().unwrap();
        reset_stats();
        record_gpu_synth_us(1_400);
        record_gpu_synth_us(1_800);
        record_dropped_late_synth(2);
        let base_ns = 10_000_000_000u64;
        for i in 0..30u64 {
            let t_synth = base_ns + i * 33_333_333;
            let t_real = t_synth + 16_666_666;
            record_host_present_timing(true, t_synth);
            record_host_present_timing(false, t_real);
        }
        record_host_present_timing(false, base_ns + 1_000_000_000);
        let snap = snapshot_stats();
        assert_eq!(snap.gpu_synth_us, 1_500);
        assert_eq!(snap.dropped_late_synth, 2);
        assert_eq!(snap.presented_real_fps(), 31.0);
        assert_eq!(snap.presented_synth_fps(), 29.0);
        assert!(snap.last_real_present_ns >= base_ns + 1_000_000_000);
        assert!(snap.last_synth_present_ns > base_ns);
        for i in 1..=60u64 {
            record_host_present_timing(false, base_ns + 1_000_000_000 + i * 1_000_000_000 / 60);
        }
        let direct = snapshot_stats();
        assert_eq!(direct.presented_real_fps(), 60.0);
        assert_eq!(direct.presented_synth_fps(), 0.0);
        reset_stats();
    }
}
