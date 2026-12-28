//! Drift-compensated frame-rate limiter for the Lunet Wayland compositor.
//!
//! Platform-independent so its pacing math and environment parsing are verified on every host
//! target (Windows, Linux, Android), then consumed by the Unix/Android Wayland [`crate::server`].

use std::time::Duration;

/// Environment variable configuring the initial compositor FPS ceiling (`0` or unset = unlimited).
pub const FPS_LIMIT_ENV: &str = "LUNET_FPS_LIMIT";

/// Minimum accepted FPS ceiling.
pub const MIN_FPS_LIMIT: u32 = 15;
/// Maximum accepted FPS ceiling.
pub const MAX_FPS_LIMIT: u32 = 240;

/// Parse an FPS limit string (`"60"` → `Some(60)`, `"0"` / `"off"` / `"unlimited"` → `None`).
/// Invalid or out-of-range strings return `None` (no silent bogus throttle).
pub fn parse_fps_limit(raw: Option<&str>) -> Option<u32> {
    let text = raw?.trim();
    if text.is_empty()
        || text == "0"
        || text.eq_ignore_ascii_case("off")
        || text.eq_ignore_ascii_case("unlimited")
    {
        return None;
    }
    let fps: u32 = text.parse().ok()?;
    (MIN_FPS_LIMIT..=MAX_FPS_LIMIT).contains(&fps).then_some(fps)
}

/// Read [`FPS_LIMIT_ENV`] from the current process environment.
pub fn fps_limit_from_env() -> Option<u32> {
    parse_fps_limit(std::env::var(FPS_LIMIT_ENV).ok().as_deref())
}

/// Drift-compensated frame interval gate.
///
/// Tracks the target submission deadline using monotonic [`Duration`] timestamps. When a frame
/// arrives slightly late, the next deadline advances from the previous deadline by one period
/// (clamped to `now` if more than one full frame behind) so long-term cadence stays locked to
/// the target FPS without burst catch-up frames.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameLimiter {
    fps: Option<u32>,
    interval: Option<Duration>,
    next_deadline: Option<Duration>,
}

impl FrameLimiter {
    pub fn new(fps: Option<u32>) -> Self {
        let mut limiter = Self::default();
        limiter.set_fps(fps);
        limiter
    }

    pub fn from_env() -> Self {
        Self::new(fps_limit_from_env())
    }

    /// Update the target FPS ceiling (`None` disables limiting). Out-of-range values clamp
    /// into [`MIN_FPS_LIMIT`]..=[`MAX_FPS_LIMIT`].
    pub fn set_fps(&mut self, fps: Option<u32>) {
        let clamped = fps.map(|f| f.clamp(MIN_FPS_LIMIT, MAX_FPS_LIMIT));
        if clamped == self.fps {
            return;
        }
        self.fps = clamped;
        self.interval = clamped.map(|f| Duration::from_nanos(1_000_000_000u64 / u64::from(f)));
        self.next_deadline = None;
    }

    pub fn fps(&self) -> Option<u32> {
        self.fps
    }

    pub fn interval(&self) -> Option<Duration> {
        self.interval
    }

    /// Whether a frame may be submitted at monotonic timestamp `now`.
    pub fn is_ready(&self, now: Duration) -> bool {
        match (self.interval, self.next_deadline) {
            (None, _) => true,
            (Some(_), None) => true,
            (Some(_), Some(deadline)) => now >= deadline,
        }
    }

    /// Remaining wait before the next frame is due (`Duration::ZERO` if ready or uncapped).
    pub fn wait_duration(&self, now: Duration) -> Duration {
        match (self.interval, self.next_deadline) {
            (Some(_), Some(deadline)) if deadline > now => deadline - now,
            _ => Duration::ZERO,
        }
    }

    /// Record that a frame was submitted at `now` and advance the deadline without burst drift.
    pub fn note_submitted(&mut self, now: Duration) {
        let Some(interval) = self.interval else {
            self.next_deadline = None;
            return;
        };
        let next = match self.next_deadline {
            Some(prev) if now < prev + interval => prev + interval,
            // More than one full period elapsed (stutter or idle): re-anchor to `now` so we do
            // not emit a rapid burst of catch-up frames.
            _ => now + interval,
        };
        self.next_deadline = Some(next);
    }

    /// Clear deadline state (e.g. after Surface detach/re-attach).
    pub fn reset(&mut self) {
        self.next_deadline = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fps_limit_safely() {
        assert_eq!(parse_fps_limit(None), None);
        assert_eq!(parse_fps_limit(Some("")), None);
        assert_eq!(parse_fps_limit(Some("0")), None);
        assert_eq!(parse_fps_limit(Some("unlimited")), None);
        assert_eq!(parse_fps_limit(Some("off")), None);
        assert_eq!(parse_fps_limit(Some("10")), None);
        assert_eq!(parse_fps_limit(Some("500")), None);
        assert_eq!(parse_fps_limit(Some("abc")), None);
        assert_eq!(parse_fps_limit(Some("30")), Some(30));
        assert_eq!(parse_fps_limit(Some(" 60 ")), Some(60));
        assert_eq!(parse_fps_limit(Some("120")), Some(120));
        assert_eq!(parse_fps_limit(Some("165")), Some(165));
    }

    #[test]
    fn uncapped_limiter_is_always_ready() {
        let mut lim = FrameLimiter::new(None);
        assert!(lim.is_ready(Duration::from_millis(0)));
        lim.note_submitted(Duration::from_millis(0));
        assert!(lim.is_ready(Duration::from_micros(1)));
        assert_eq!(lim.wait_duration(Duration::from_micros(1)), Duration::ZERO);
    }

    #[test]
    fn paces_steady_60fps_without_burst_catchup() {
        let mut lim = FrameLimiter::new(Some(60));
        let t0 = Duration::from_millis(100);
        assert!(lim.is_ready(t0));
        lim.note_submitted(t0);

        // 10 ms later: still ~6.66 ms until next frame.
        let t1 = Duration::from_millis(110);
        assert!(!lim.is_ready(t1));
        assert!(lim.wait_duration(t1) >= Duration::from_millis(6));

        // Slightly late (+1 ms past 16.666 ms): ready, and next deadline stays anchored to t0 + 2*period.
        let t2 = t0 + Duration::from_micros(17_667);
        assert!(lim.is_ready(t2));
        lim.note_submitted(t2);
        let t3 = t0 + Duration::from_micros(33_334);
        assert!(lim.is_ready(t3));

        // Long idle stall (+500 ms): re-anchors cleanly so two back-to-back frames are NOT burst-submitted.
        let t_idle = t3 + Duration::from_millis(500);
        assert!(lim.is_ready(t_idle));
        lim.note_submitted(t_idle);
        assert!(!lim.is_ready(t_idle + Duration::from_millis(5)));
    }
}
