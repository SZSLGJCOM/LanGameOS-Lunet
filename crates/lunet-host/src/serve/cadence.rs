use std::time::{Duration, Instant};

/// Bound the wait for an actual encoder refresh independently of the
/// transport ACK deadline. A repeated request must not restart this timer.
#[derive(Default)]
pub(super) struct KeyFrameWatchdog(Option<Instant>);

impl KeyFrameWatchdog {
    pub(super) fn request(&mut self, now: Instant) {
        self.0.get_or_insert(now);
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        self.0
            .is_some_and(|first| now.saturating_duration_since(first) >= Duration::from_millis(250))
    }
}

/// One sampling slot per negotiated frame. Keep the nanosecond clock separate
/// from the integer microseconds carried in the video envelope.
pub(super) struct CaptureClock {
    epoch: Instant,
    slot: u32,
    fps: u32,
    next: Instant,
    period: Duration,
}

impl CaptureClock {
    pub(super) fn new(fps: u32, now: Instant) -> Self {
        Self {
            epoch: now,
            slot: 0,
            fps,
            next: now,
            period: Duration::from_secs(1) / fps,
        }
    }

    /// Returns the media timestamp and the number of whole slots missed.
    pub(super) fn wait(&mut self) -> (Instant, u64) {
        let now = Instant::now();
        if now < self.next {
            std::thread::sleep(self.next - now);
        }
        self.advance(Instant::now())
    }

    fn advance(&mut self, now: Instant) -> (Instant, u64) {
        let late = now.saturating_duration_since(self.next);
        let missed = if late >= self.period / 2 {
            // An encoder stall or a large IDR acknowledgement must not turn
            // into a burst of dependent frames. Resume from the current slot.
            self.epoch = now;
            self.slot = 0;
            self.next = now;
            (late.as_nanos() * u128::from(self.fps) / 1_000_000_000) as u64
        } else {
            // Preserve phase through ordinary wake-up jitter. The receiver
            // uses these timestamps to schedule each frame against audio.
            0
        };
        let sampled_at = self.next;
        // Always derive the slot from its epoch. Adding one rounded
        // duration per frame accumulates both 1/fps and platform clock
        // quantization errors, particularly at 144 and 240 Hz.
        self.slot += 1;
        if self.slot == self.fps {
            self.epoch += Duration::from_secs(1);
            self.slot = 0;
        }
        self.next = self.epoch + Duration::from_secs(u64::from(self.slot)) / self.fps;
        (sampled_at, missed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_requests_do_not_postpone_a_stuck_encoder_restart() {
        let start = Instant::now();
        let mut guard = KeyFrameWatchdog::default();
        assert!(!guard.expired(start));
        for ms in [0, 17, 50, 100, 249] {
            let now = start + Duration::from_millis(ms);
            guard.request(now);
            assert!(!guard.expired(now));
        }
        assert!(guard.expired(start + Duration::from_millis(250)));
    }

    #[test]
    fn small_wakeup_jitter_cannot_accumulate_or_modulate_media_time() {
        for fps in [30, 60, 90, 120, 144, 240] {
            let start = Instant::now();
            let mut clock = CaptureClock::new(fps, start);
            for i in 0..=fps * 60 {
                let ideal = Duration::from_secs_f64(i as f64 / fps as f64);
                let jitter = Duration::from_micros(if i % 2 == 0 { 100 } else { 900 });
                let (sample, missed) = clock.advance(start + ideal + jitter);
                assert_eq!(missed, 0);
                assert!(sample.duration_since(start).abs_diff(ideal) < Duration::from_micros(8));
            }
        }
    }

    #[test]
    fn an_overrun_leaves_no_backlog_to_encode_at_full_speed() {
        let start = Instant::now();
        // A 20 ms period makes exact boundary cases unambiguous.
        for (delay_ms, expected_skips) in [(10, 0), (19, 0), (20, 1), (51, 2), (80, 4), (367, 18)] {
            let mut clock = CaptureClock::new(50, start);
            assert_eq!(clock.advance(start), (start, 0));
            let late = start + Duration::from_millis(20 + delay_ms);
            assert_eq!(clock.advance(late), (late, expected_skips));
            assert_eq!(clock.next, late + Duration::from_millis(20));
            let next = clock.next;
            assert_eq!(clock.advance(next), (next, 0));
        }
    }
}
