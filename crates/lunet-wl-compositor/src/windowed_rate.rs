//! Fixed, non-overlapping 1-second window counters.
//!
//! Each closed window yields one FPS sample (`count * 1000 / WINDOW_MS`). That is a
//! window rate, not a frame-time percentile: p90 FPS is a high-rate window, not the
//! worst hitch. Guest submit callers name the result `guest_commit_fps`.
//!
//! Percentiles cover the most recent [`MAX_STEADY_SAMPLES`] steady windows (a rolling view, so a
//! long session reports its current state rather than its first minutes). Each window also
//! carries `max_gap_ms`, the longest interval between two consecutive events whose later event
//! fell in that window: a window with few events and a long gap is a stall or idle, a window
//! with many events and a short gap is smooth motion, which a bare count cannot tell apart.

pub const WINDOW_MS: u64 = 1000;
pub const DEFAULT_WARMUP_WINDOWS: u64 = 2;
const MAX_STEADY_SAMPLES: usize = 180;

/// One closed 1-second window.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowSample {
    pub start_ms: u64,
    pub count: u64,
    pub fps: f64,
    pub warmup: bool,
    pub total: u64,
    /// Longest interval between consecutive events ending in this window (0 with fewer than one
    /// earlier event to measure from).
    pub max_gap_ms: u64,
}

/// Cumulative event counter that emits non-overlapping 1s windows.
#[derive(Debug)]
pub struct WindowedCountMeter {
    warmup_windows: u64,
    origin_ms: Option<u64>,
    window_start_ms: Option<u64>,
    in_window: u64,
    window_max_gap_ms: u64,
    last_event_ms: Option<u64>,
    total: u64,
    completed_windows: u64,
    steady: Vec<f64>,
    pending: Vec<WindowSample>,
}

impl WindowedCountMeter {
    pub fn new(warmup_windows: u64) -> Self {
        Self {
            warmup_windows,
            origin_ms: None,
            window_start_ms: None,
            in_window: 0,
            window_max_gap_ms: 0,
            last_event_ms: None,
            total: 0,
            completed_windows: 0,
            steady: Vec::new(),
            pending: Vec::new(),
        }
    }

    pub fn with_default_warmup() -> Self {
        Self::new(DEFAULT_WARMUP_WINDOWS)
    }

    #[cfg(test)]
    pub fn reset(&mut self) {
        *self = Self::new(self.warmup_windows);
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    #[cfg(test)]
    pub fn steady_samples(&self) -> &[f64] {
        &self.steady
    }

    /// Count one event at `now_ms` (monotonic milliseconds).
    pub fn record(&mut self, now_ms: u64) {
        self.advance(now_ms);
        if self.origin_ms.is_none() {
            self.origin_ms = Some(now_ms);
            self.window_start_ms = Some(now_ms);
        }
        if let Some(last) = self.last_event_ms {
            self.window_max_gap_ms = self.window_max_gap_ms.max(now_ms.saturating_sub(last));
        }
        self.last_event_ms = Some(now_ms);
        self.in_window = self.in_window.saturating_add(1);
        self.total = self.total.saturating_add(1);
    }

    /// Close any windows that ended by `now_ms`, including zero-count windows after start.
    pub fn take_windows(&mut self, now_ms: u64) -> Vec<WindowSample> {
        self.advance(now_ms);
        std::mem::take(&mut self.pending)
    }

    /// Nearest-rank percentile of steady-state window FPS. `p` in (0, 100].
    pub fn fps_percentile(&self, p: f64) -> Option<f64> {
        percentile_nearest_rank(&self.steady, p)
    }

    fn advance(&mut self, now_ms: u64) {
        let Some(mut start) = self.window_start_ms else {
            return;
        };
        while now_ms.saturating_sub(start) >= WINDOW_MS {
            let count = self.in_window;
            self.in_window = 0;
            let max_gap_ms = std::mem::take(&mut self.window_max_gap_ms);
            let warmup = self.completed_windows < self.warmup_windows;
            let fps = (count as f64) * 1000.0 / (WINDOW_MS as f64);
            let sample = WindowSample {
                start_ms: start,
                count,
                fps,
                warmup,
                total: self.total,
                max_gap_ms,
            };
            if !warmup {
                if self.steady.len() >= MAX_STEADY_SAMPLES {
                    self.steady.remove(0);
                }
                self.steady.push(fps);
            }
            self.completed_windows = self.completed_windows.saturating_add(1);
            self.pending.push(sample);
            start = start.saturating_add(WINDOW_MS);
            self.window_start_ms = Some(start);
        }
    }
}

/// Nearest-rank percentile of `samples` (unsorted). Empty or invalid `p` yields `None`.
pub fn percentile_nearest_rank(samples: &[f64], p: f64) -> Option<f64> {
    if samples.is_empty() || !(p > 0.0 && p <= 100.0) {
        return None;
    }
    let mut values = samples.to_vec();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = ((p / 100.0) * values.len() as f64).ceil() as usize;
    Some(values[rank.clamp(1, values.len()) - 1])
}

#[cfg(test)]
#[path = "windowed_rate_tests.rs"]
mod tests;
