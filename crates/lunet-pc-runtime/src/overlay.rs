//! Performance overlay: collect FPS, frame-time, CPU/GPU load, temperature and memory, and build
//! a model the compositor can draw on top of the game frame.
//!
//! The counters come from Android/Linux `sysfs`/`procfs`, whose layout differs per SoC. The raw
//! file reads happen in `lunet-core`; this module parses the text (pure, testable) and keeps the
//! rolling statistics.

use std::collections::VecDeque;

// ----------------------------------------------------------------------------------------------
// Frame-time statistics
// ----------------------------------------------------------------------------------------------

/// Rolling window of recent frame times (in microseconds) with FPS and percentile stats.
#[derive(Debug, Clone)]
pub struct FrameStats {
    window: VecDeque<u32>,
    capacity: usize,
    last_present_ns: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSummary {
    pub fps: f32,
    pub avg_ms: f32,
    pub min_ms: f32,
    pub max_ms: f32,
    pub p50_ms: f32,
    pub p95_ms: f32,
    pub p99_ms: f32,
    pub samples: usize,
}

impl FrameSummary {
    /// Consumes an owned sample window so sorting cannot reorder the live HUD graph.
    pub fn from_intervals_us(mut sorted: Vec<u32>) -> Self {
        if sorted.is_empty() {
            return FrameSummary {
                fps: 0.0,
                avg_ms: 0.0,
                min_ms: 0.0,
                max_ms: 0.0,
                p50_ms: 0.0,
                p95_ms: 0.0,
                p99_ms: 0.0,
                samples: 0,
            };
        }
        sorted.sort_unstable();
        let n = sorted.len();
        let sum: u64 = sorted.iter().map(|&v| v as u64).sum();
        let avg_us = sum as f32 / n as f32;
        let pct = |p: f32| -> f32 {
            let idx = (((n - 1) as f32) * p).round() as usize;
            sorted[idx.min(n - 1)] as f32 / 1000.0
        };
        FrameSummary {
            fps: if avg_us > 0.0 {
                1_000_000.0 / avg_us
            } else {
                0.0
            },
            avg_ms: avg_us / 1000.0,
            min_ms: sorted[0] as f32 / 1000.0,
            max_ms: sorted[n - 1] as f32 / 1000.0,
            p50_ms: pct(0.50),
            p95_ms: pct(0.95),
            p99_ms: pct(0.99),
            samples: n,
        }
    }

    /// Effective 1% low FPS derived from the 99th-percentile frame time (`1000 / p99_ms`).
    pub fn low1_fps(&self) -> f32 {
        if self.p99_ms > 0.0 {
            1000.0 / self.p99_ms
        } else {
            0.0
        }
    }
}

impl FrameStats {
    pub fn new(capacity: usize) -> Self {
        Self {
            window: VecDeque::new(),
            capacity: capacity.max(1),
            last_present_ns: None,
        }
    }

    /// Start a fresh timeline. Time spent without a presentation target is not a frame.
    pub fn reset(&mut self) {
        self.window.clear();
        self.last_present_ns = None;
    }

    /// Record a present timestamp (ns); derives the frame interval from the previous one.
    pub fn record_present(&mut self, now_ns: u64) {
        if let Some(prev) = self.last_present_ns
            && now_ns > prev
        {
            let dt_us = ((now_ns - prev) / 1_000) as u32;
            self.push_frame_time_us(dt_us);
        }
        self.last_present_ns = Some(now_ns);
    }

    /// Record a measured frame time directly (microseconds).
    pub fn push_frame_time_us(&mut self, us: u32) {
        if self.window.len() == self.capacity {
            self.window.pop_front();
        }
        self.window.push_back(us);
    }

    /// Copy raw presentation intervals in chronological order, retaining spikes over budget.
    /// The compositor reuses a preallocated destination even when the ring wraps.
    pub fn copy_frame_times_us(&self, out: &mut Vec<u32>) {
        let (first, second) = self.window.as_slices();
        out.clear();
        out.extend_from_slice(first);
        out.extend_from_slice(second);
    }

    pub fn summary(&self) -> FrameSummary {
        FrameSummary::from_intervals_us(self.window.iter().copied().collect())
    }

    /// Normalised bar heights (0.0..=1.0) for a frame-time graph, oldest first.
    pub fn graph(&self, budget_ms: f32) -> Vec<f32> {
        let budget_us = (budget_ms.max(0.1)) * 1000.0;
        self.window
            .iter()
            .map(|&us| (us as f32 / budget_us).clamp(0.0, 1.0))
            .collect()
    }

    /// 99.9th-percentile frame time (ms) over the rolling window (0.0 when empty).
    pub fn p999_ms(&self) -> f32 {
        if self.window.is_empty() {
            return 0.0;
        }
        let mut sorted: Vec<u32> = self.window.iter().copied().collect();
        sorted.sort_unstable();
        let n = sorted.len();
        let idx = (((n - 1) as f32) * 0.999).round() as usize;
        sorted[idx.min(n - 1)] as f32 / 1000.0
    }

    /// 0.1% low FPS derived from [`Self::p999_ms`] (0.0 when empty).
    pub fn low0_1_fps(&self) -> f32 {
        let p = self.p999_ms();
        if p > 0.0 { 1000.0 / p } else { 0.0 }
    }
}

// ----------------------------------------------------------------------------------------------
// sysfs / procfs parsers (per-SoC differences)
// ----------------------------------------------------------------------------------------------

/// Which GPU-load source this device exposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuLoadSource {
    /// Qualcomm Adreno: `/sys/class/kgsl/kgsl-3d0/gpubusy` -> "<busy> <total>".
    AdrenoKgsl,
    /// Arm Mali via devfreq: `/sys/class/devfreq/<gpu>/load` -> "NN@freq" or "NN".
    MaliDevfreq,
    /// Generic devfreq busy percentage already in 0..=100.
    GenericPercent,
}

/// Parse temperature from a thermal-zone file (`/sys/class/thermal/thermal_zoneN/temp`).
/// Values are millidegrees on virtually all SoCs; some report plain degrees, which we detect.
pub fn parse_thermal_millidegrees(content: &str) -> Option<f32> {
    let raw: i64 = content.trim().parse().ok()?;
    let celsius = if raw.abs() > 1000 {
        raw as f32 / 1000.0
    } else {
        raw as f32
    };
    Some(celsius)
}

/// Parse GPU busy percentage (0..=100) for the given source.
pub fn parse_gpu_load(source: GpuLoadSource, content: &str) -> Option<f32> {
    let content = content.trim();
    match source {
        GpuLoadSource::AdrenoKgsl => {
            let mut it = content.split_whitespace();
            let busy: f64 = it.next()?.parse().ok()?;
            let total: f64 = it.next()?.parse().ok()?;
            if total <= 0.0 {
                return Some(0.0);
            }
            Some(((busy / total) * 100.0).clamp(0.0, 100.0) as f32)
        }
        GpuLoadSource::MaliDevfreq => {
            // "NN" or "NN@freqHz"; NN is already a 0..=100 percentage on Mali devfreq `load`.
            let head = content.split('@').next()?;
            let v: f32 = head.trim().parse().ok()?;
            Some(v.clamp(0.0, 100.0))
        }
        GpuLoadSource::GenericPercent => {
            let v: f32 = content.parse().ok()?;
            Some(v.clamp(0.0, 100.0))
        }
    }
}

/// A snapshot of `/proc/stat`'s first (aggregate) line for CPU-busy sampling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTimes {
    pub idle: u64,
    pub total: u64,
}

/// Parse the aggregate `cpu` line of `/proc/stat`.
pub fn parse_proc_stat_cpu(content: &str) -> Option<CpuTimes> {
    let line = content.lines().find(|l| l.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|f| f.parse().ok())
        .collect();
    if fields.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq ...
    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    let total: u64 = fields.iter().sum();
    Some(CpuTimes { idle, total })
}

/// CPU busy percentage between two `/proc/stat` snapshots.
pub fn cpu_busy_percent(prev: CpuTimes, now: CpuTimes) -> f32 {
    let dt = now.total.saturating_sub(prev.total);
    let di = now.idle.saturating_sub(prev.idle);
    if dt == 0 {
        return 0.0;
    }
    (((dt - di) as f32 / dt as f32) * 100.0).clamp(0.0, 100.0)
}

/// Parse used-memory MiB from `/proc/meminfo` (MemTotal - MemAvailable).
pub fn parse_meminfo_used_mib(content: &str) -> Option<f32> {
    let mut total = None;
    let mut avail = None;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok());
        }
    }
    let (t, a) = (total?, avail?);
    Some(((t - a) / 1024.0).max(0.0) as f32) // kB -> MiB
}

// ----------------------------------------------------------------------------------------------
// Overlay render model
// ----------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayAnchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// All metrics the overlay can display; any field may be `None` when a device lacks the source.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Metrics {
    pub frame: Option<FrameSummary>,
    pub cpu_percent: Option<f32>,
    pub gpu_percent: Option<f32>,
    pub temperature_c: Option<f32>,
    pub used_mem_mib: Option<f32>,
}

/// A drawable overlay: text lines plus a normalised frame-time graph.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayModel {
    pub anchor: OverlayAnchor,
    pub lines: Vec<String>,
    pub graph: Vec<f32>,
}

/// Build the overlay from current metrics. Missing sources are simply omitted.
pub fn build_overlay(metrics: &Metrics, anchor: OverlayAnchor, graph: Vec<f32>) -> OverlayModel {
    let mut lines = Vec::new();
    if let Some(f) = metrics.frame {
        lines.push(format!("FPS {:.0}  {:.1}ms", f.fps, f.avg_ms));
        lines.push(format!("1%  {:.1}ms  max {:.1}ms", f.p99_ms, f.max_ms));
    }
    if let Some(c) = metrics.cpu_percent {
        lines.push(format!("CPU {c:.0}%"));
    }
    if let Some(g) = metrics.gpu_percent {
        lines.push(format!("GPU {g:.0}%"));
    }
    if let Some(t) = metrics.temperature_c {
        lines.push(format!("TEMP {t:.0}C"));
    }
    if let Some(m) = metrics.used_mem_mib {
        lines.push(format!("MEM {m:.0}MiB"));
    }
    OverlayModel {
        anchor,
        lines,
        graph,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_stats_derive_fps_from_present_timestamps() {
        let mut s = FrameStats::new(240);
        // 10 frames at a steady 16.666 ms spacing -> ~60 fps
        let mut t = 0u64;
        for _ in 0..10 {
            s.record_present(t);
            t += 16_666_000;
        }
        let sum = s.summary();
        assert!((sum.fps - 60.0).abs() < 1.0, "fps={}", sum.fps);
        assert!((sum.avg_ms - 16.666).abs() < 0.1);
        assert_eq!(sum.samples, 9);
    }

    #[test]
    fn percentiles_catch_a_spike() {
        let mut s = FrameStats::new(100);
        for _ in 0..98 {
            s.push_frame_time_us(16_000);
        }
        s.push_frame_time_us(50_000); // one stutter
        s.push_frame_time_us(60_000); // another
        let sum = s.summary();
        assert!(sum.max_ms >= 59.0);
        assert!((sum.p50_ms - 16.0).abs() < 0.1, "p50={}", sum.p50_ms);
        assert!(sum.p99_ms >= 50.0, "p99={}", sum.p99_ms);
        assert!(sum.p95_ms < 50.0, "p95={}", sum.p95_ms);
        assert!((sum.low1_fps() - (1000.0 / sum.p99_ms)).abs() < 0.05);
        assert!(s.p999_ms() >= 59.0);
        assert!(s.low0_1_fps() > 0.0 && s.low0_1_fps() <= sum.low1_fps() + 0.01);
    }

    #[test]
    fn window_is_bounded() {
        let mut s = FrameStats::new(3);
        for i in 0..10 {
            s.push_frame_time_us(1000 * (i + 1));
        }
        assert_eq!(s.summary().samples, 3);
    }

    #[test]
    fn hud_snapshot_replaces_old_values_and_preserves_wrapped_present_order() {
        let mut stats = FrameStats::new(240);
        let mut times = Vec::with_capacity(240);
        times.push(123);
        let mut ns = 500_000_000;
        stats.record_present(ns);
        stats.copy_frame_times_us(&mut times);
        assert!(times.is_empty());
        for us in 1..=300 {
            ns += us * 1_000;
            stats.record_present(ns);
        }
        stats.record_present(ns + 72_500_000);
        stats.record_present(ns + 88_500_000);
        stats.copy_frame_times_us(&mut times);
        assert_eq!(times.len(), 240);
        assert_eq!(times[0], 63);
        assert_eq!(&times[237..], &[300, 72_500, 16_000]);
        assert_eq!(stats.summary().samples, times.len());
    }

    #[test]
    fn reset_excludes_paused_time_and_pre_pause_history() {
        let mut stats = FrameStats::new(240);
        stats.record_present(0);
        stats.record_present(33_000_000);
        stats.reset();
        stats.record_present(20_000_000_000);
        assert_eq!(stats.summary().samples, 0);
        stats.record_present(20_016_000_000);
        let mut times = Vec::new();
        stats.copy_frame_times_us(&mut times);
        assert_eq!(times, [16_000]);
    }

    #[test]
    fn graph_normalises_against_the_budget() {
        let mut s = FrameStats::new(4);
        s.push_frame_time_us(8_000);
        s.push_frame_time_us(16_666);
        s.push_frame_time_us(33_000);
        let g = s.graph(16.666);
        assert!((g[0] - 0.48).abs() < 0.02);
        assert!((g[1] - 1.0).abs() < 0.01);
        assert_eq!(g[2], 1.0); // clamped over budget
    }

    #[test]
    fn thermal_handles_millidegrees_and_degrees() {
        assert_eq!(parse_thermal_millidegrees("45200"), Some(45.2));
        assert_eq!(parse_thermal_millidegrees("48"), Some(48.0));
        assert_eq!(parse_thermal_millidegrees("bad"), None);
    }

    #[test]
    fn adreno_gpu_load_is_a_busy_over_total_ratio() {
        assert_eq!(
            parse_gpu_load(GpuLoadSource::AdrenoKgsl, "500 1000"),
            Some(50.0)
        );
        assert_eq!(parse_gpu_load(GpuLoadSource::AdrenoKgsl, "0 0"), Some(0.0));
    }

    #[test]
    fn mali_and_generic_gpu_load() {
        assert_eq!(
            parse_gpu_load(GpuLoadSource::MaliDevfreq, "73@850000000"),
            Some(73.0)
        );
        assert_eq!(parse_gpu_load(GpuLoadSource::MaliDevfreq, "40"), Some(40.0));
        assert_eq!(
            parse_gpu_load(GpuLoadSource::GenericPercent, "150"),
            Some(100.0)
        );
    }

    #[test]
    fn cpu_busy_from_two_proc_stat_snapshots() {
        let a = parse_proc_stat_cpu("cpu  100 0 100 800 0 0 0 0\ncpu0 1 2 3 4").unwrap();
        let b = parse_proc_stat_cpu("cpu  300 0 300 900 0 0 0 0").unwrap();
        // delta total = 500, delta idle = 100 -> 80% busy
        assert!((cpu_busy_percent(a, b) - 80.0).abs() < 0.01);
    }

    #[test]
    fn meminfo_used_is_total_minus_available() {
        let c = "MemTotal:       8000000 kB\nMemFree: 100 kB\nMemAvailable:   2000000 kB\n";
        let used = parse_meminfo_used_mib(c).unwrap();
        assert!((used - 5859.375).abs() < 0.1, "used={used}"); // 6_000_000 kB
    }

    #[test]
    fn overlay_omits_absent_sources() {
        let metrics = Metrics {
            cpu_percent: Some(42.0),
            temperature_c: Some(47.0),
            ..Default::default()
        };
        let m = build_overlay(&metrics, OverlayAnchor::TopRight, vec![0.5, 1.0]);
        assert_eq!(m.anchor, OverlayAnchor::TopRight);
        assert_eq!(m.lines, vec!["CPU 42%".to_string(), "TEMP 47C".to_string()]);
        assert_eq!(m.graph, vec![0.5, 1.0]);
    }

    #[test]
    fn overlay_renders_full_metric_set() {
        let metrics = Metrics {
            frame: Some(FrameSummary {
                fps: 59.6,
                avg_ms: 16.7,
                min_ms: 15.0,
                max_ms: 40.0,
                p50_ms: 16.6,
                p95_ms: 20.0,
                p99_ms: 33.0,
                samples: 120,
            }),
            cpu_percent: Some(55.0),
            gpu_percent: Some(88.0),
            temperature_c: Some(52.0),
            used_mem_mib: Some(3200.0),
        };
        let m = build_overlay(&metrics, OverlayAnchor::BottomLeft, vec![]);
        assert_eq!(m.lines.len(), 6);
        assert!(m.lines[0].starts_with("FPS 60"));
    }
}
