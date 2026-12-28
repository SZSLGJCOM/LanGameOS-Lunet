//! The UI samples counters without holding up the board, network or audio thread.
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub(in crate::arcade) struct Metrics {
    rtt_us: AtomicU64,
    corrections: AtomicU64,
    window: AtomicU64,
    completed: AtomicU64,
    predicted: AtomicU64,
    recoveries: AtomicU64,
    checkpoint: AtomicU64,
    open_seat_notice: AtomicU8,
}

impl Metrics {
    pub(in crate::arcade) fn snapshot(&self) -> [i64; 8] {
        let us = self.rtt_us.load(Relaxed);
        [
            if us == 0 {
                -1
            } else {
                us.div_ceil(1000) as i64
            },
            self.corrections.load(Relaxed) as i64,
            self.window.load(Relaxed) as i64,
            self.completed.load(Relaxed) as i64,
            self.predicted.load(Relaxed) as i64,
            self.recoveries.load(Relaxed) as i64,
            self.checkpoint.load(Relaxed) as i64,
            i64::from(self.open_seat_notice.load(Relaxed)),
        ]
    }

    pub(super) fn open_seat_notice(&self, reason: u8) {
        self.open_seat_notice.store(reason, Relaxed);
    }

    pub(super) fn configure(&self, window: u8) {
        self.window.store(u64::from(window), Relaxed);
    }

    pub(super) fn completed(&self, frame: u64) {
        self.completed.store(frame, Relaxed);
    }

    pub(super) fn verified(&self, frame: u64) {
        self.checkpoint.store(frame, Relaxed);
    }

    pub(super) fn recovered(&self) {
        self.recoveries.fetch_add(1, Relaxed);
    }

    #[cfg(all(target_os = "android", feature = "android-jni"))]
    pub(super) fn sample_rtt(&self, socket: &tokio::net::TcpStream) {
        let us = crate::android_arcade::tcp_rtt_us(socket);
        self.rtt_us.store(u64::from(us), Relaxed);
    }
}
