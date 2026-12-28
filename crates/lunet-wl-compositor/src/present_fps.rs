//! Present success/fail counters for once-per-second `lunet-present` logs.
//! Record paths use only integer fields (no heap). Snapshot/format happens at emit time.

pub const EMIT_PERIOD_MS: u64 = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct PresentFpsSnapshot {
    pub n: u64,
    pub dt_ms: u64,
    pub fps: f64,
    pub fails: u64,
    pub blit_us_avg: u64,
    pub blit_us_max: u64,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug)]
pub struct PresentFpsMeter {
    origin_ms: Option<u64>,
    last_emit_ms: Option<u64>,
    last_emit_n: u64,
    n: u64,
    fails: u64,
    blit_us_sum: u128,
    blit_us_max: u64,
    w: u32,
    h: u32,
}

impl PresentFpsMeter {
    pub fn new() -> Self {
        Self {
            origin_ms: None,
            last_emit_ms: None,
            last_emit_n: 0,
            n: 0,
            fails: 0,
            blit_us_sum: 0,
            blit_us_max: 0,
            w: 0,
            h: 0,
        }
    }

    pub fn record_failure(&mut self) {
        self.fails = self.fails.saturating_add(1);
    }

    /// Record one successful present. `now_ms` is a caller-supplied monotonic clock.
    /// Returns a snapshot at most once per [`EMIT_PERIOD_MS`].
    pub fn record_success(
        &mut self,
        now_ms: u64,
        blit_us: u64,
        w: u32,
        h: u32,
    ) -> Option<PresentFpsSnapshot> {
        if self.origin_ms.is_none() {
            self.origin_ms = Some(now_ms);
            self.last_emit_ms = Some(now_ms);
        }
        self.n = self.n.saturating_add(1);
        self.blit_us_sum = self.blit_us_sum.saturating_add(u128::from(blit_us));
        if blit_us > self.blit_us_max {
            self.blit_us_max = blit_us;
        }
        self.w = w;
        self.h = h;

        let last_emit = self.last_emit_ms?;
        let interval = now_ms.saturating_sub(last_emit);
        if interval < EMIT_PERIOD_MS {
            return None;
        }
        let origin = self.origin_ms?;
        let dt_ms = now_ms.saturating_sub(origin).max(1);
        let dn = self.n.saturating_sub(self.last_emit_n);
        let fps = (dn as f64) * 1000.0 / (interval as f64);
        let blit_us_avg = if self.n == 0 {
            0
        } else {
            u64::try_from(self.blit_us_sum / u128::from(self.n)).unwrap_or(u64::MAX)
        };
        self.last_emit_ms = Some(now_ms);
        self.last_emit_n = self.n;
        Some(PresentFpsSnapshot {
            n: self.n,
            dt_ms,
            fps,
            fails: self.fails,
            blit_us_avg,
            blit_us_max: self.blit_us_max,
            w,
            h,
        })
    }
}

impl Default for PresentFpsMeter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{PresentFpsMeter, PresentFpsSnapshot};

    #[test]
    fn success_counts_and_emits_once_per_second() {
        let mut m = PresentFpsMeter::new();
        assert!(m.record_success(0, 100, 1920, 1080).is_none());
        assert!(m.record_success(200, 120, 1920, 1080).is_none());
        assert!(m.record_success(400, 80, 1920, 1080).is_none());
        let snap = m
            .record_success(1000, 100, 2322, 1038)
            .expect("emit at 1000ms");
        assert_eq!(
            snap,
            PresentFpsSnapshot {
                n: 4,
                dt_ms: 1000,
                fps: 4.0,
                fails: 0,
                blit_us_avg: 100,
                blit_us_max: 120,
                w: 2322,
                h: 1038,
            }
        );
        assert!(m.record_success(1400, 90, 2322, 1038).is_none());
        let snap2 = m
            .record_success(2000, 110, 2322, 1038)
            .expect("second emit");
        assert_eq!(snap2.n, 6);
        assert_eq!(snap2.dt_ms, 2000);
        assert_eq!(snap2.fps, 2.0);
        assert_eq!(snap2.fails, 0);
    }

    #[test]
    fn failures_do_not_count_as_success() {
        let mut m = PresentFpsMeter::new();
        m.record_failure();
        m.record_failure();
        assert!(m.record_success(0, 50, 100, 100).is_none());
        m.record_failure();
        let snap = m.record_success(1000, 150, 100, 100).expect("emit");
        assert_eq!(snap.n, 2);
        assert_eq!(snap.fails, 3);
        assert_eq!(snap.blit_us_avg, 100);
        assert_eq!(snap.blit_us_max, 150);
        assert_eq!(snap.fps, 2.0);
    }

    #[test]
    fn new_resets_presenter_lifetime() {
        let mut m = PresentFpsMeter::new();
        let _ = m.record_success(0, 10, 1, 1);
        let _ = m.record_success(1000, 20, 1, 1);
        m.record_failure();
        let mut m = PresentFpsMeter::new();
        assert!(m.record_success(0, 5, 8, 8).is_none());
        let snap = m.record_success(1000, 5, 8, 8).expect("fresh emit");
        assert_eq!(snap.n, 2);
        assert_eq!(snap.fails, 0);
        assert_eq!(snap.blit_us_max, 5);
        assert_eq!(snap.w, 8);
        assert_eq!(snap.h, 8);
    }
}
