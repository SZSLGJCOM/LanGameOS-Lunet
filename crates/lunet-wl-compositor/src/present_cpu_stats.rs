//! Lightweight monotonic-clock aggregates for CPU present stages.
//! Protocol `last_copy_us` (~1 µs on dmabuf) is a separate compositor field and
//! is never mixed into `pixel_copy_us` here.
//! Successful post intervals are producer queued fps, not physical display fps.

use std::cell::RefCell;
use std::time::Instant;

const EMIT_EVERY: usize = 30;

#[derive(Clone, Copy, Debug, Default)]
pub struct CpuStageSample {
    pub path: &'static str,
    pub width: u32,
    pub height: u32,
    pub src_bytes: u64,
    pub dst_bytes: u64,
    pub ahb_lock_us: u64,
    pub dmabuf_map_us: u64,
    pub sync_us: u64,
    pub pixel_copy_us: u64,
    pub format_convert_us: u64,
    pub ahb_unlock_us: u64,
    pub egl_post_us: u64,
    pub gpu_blit_us: u64,
    pub win_lock_us: u64,
    pub win_clear_us: u64,
    pub win_blit_us: u64,
    pub win_unlock_us: u64,
    pub lastframe_copy_us: u64,
    /// Bytes actually memcpy'd into the lastframe cache. 0 when owned swap is used.
    pub lastframe_copy_bytes: u64,
    /// 1 when this sample adopted owned present storage instead of copying.
    pub lastframe_owned_used: u64,
    /// Time to move storage into the cache (not a pixel copy).
    pub lastframe_owned_us: u64,
    /// End-to-end cache update time including lock acquisition.
    pub lastframe_store_us: u64,
}

#[cfg(any(test, target_os = "android"))]
impl CpuStageSample {
    /// Only stages belonging to the frame that actually posted count here.
    pub(crate) fn finish_egl(mut self, wall_us: u64) -> Self {
        self.egl_post_us = wall_us
            .saturating_sub(self.gpu_blit_us)
            .saturating_sub(self.ahb_lock_us)
            .saturating_sub(self.dmabuf_map_us)
            .saturating_sub(self.sync_us)
            .saturating_sub(self.pixel_copy_us)
            .saturating_sub(self.ahb_unlock_us);
        self
    }
}

struct Agg {
    samples: Vec<CpuStageSample>,
    intervals_us: Vec<u64>,
    last_post: Option<Instant>,
}

impl Default for Agg {
    fn default() -> Self {
        Self {
            samples: Vec::with_capacity(EMIT_EVERY),
            intervals_us: Vec::with_capacity(EMIT_EVERY),
            last_post: None,
        }
    }
}

thread_local! {
    static AGG: RefCell<Agg> = RefCell::new(Agg::default());
}

/// Inclusive percentile on a sorted slice. Empty -> 0.
pub fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let p = p.clamp(0.0, 1.0);
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

pub fn format_report(samples: &[CpuStageSample], intervals_us: &[u64]) -> String {
    fn col(samples: &[CpuStageSample], f: impl Fn(&CpuStageSample) -> u64) -> (u64, u64) {
        let mut xs: Vec<u64> = samples.iter().map(f).collect();
        xs.sort_unstable();
        (percentile(&xs, 0.50), percentile(&xs, 0.95))
    }
    let n = samples.len();
    let path = samples.first().map(|s| s.path).unwrap_or("none");
    let w = samples.last().map(|s| s.width).unwrap_or(0);
    let h = samples.last().map(|s| s.height).unwrap_or(0);
    let src = samples.last().map(|s| s.src_bytes).unwrap_or(0);
    let dst = samples.last().map(|s| s.dst_bytes).unwrap_or(0);
    let (lock50, lock95) = col(samples, |s| s.ahb_lock_us);
    let (map50, map95) = col(samples, |s| s.dmabuf_map_us);
    let (sync50, sync95) = col(samples, |s| s.sync_us);
    let (copy50, copy95) = col(samples, |s| s.pixel_copy_us);
    let (conv50, conv95) = col(samples, |s| s.format_convert_us);
    let (unl50, unl95) = col(samples, |s| s.ahb_unlock_us);
    let (egl50, egl95) = col(samples, |s| s.egl_post_us);
    let (gpu50, gpu95) = col(samples, |s| s.gpu_blit_us);
    let (wl50, wl95) = col(samples, |s| s.win_lock_us);
    let (wc50, wc95) = col(samples, |s| s.win_clear_us);
    let (wb50, wb95) = col(samples, |s| s.win_blit_us);
    let (wu50, wu95) = col(samples, |s| s.win_unlock_us);
    let (lf50, lf95) = col(samples, |s| s.lastframe_copy_us);
    let (lfb50, lfb95) = col(samples, |s| s.lastframe_copy_bytes);
    let (lfu50, lfu95) = col(samples, |s| s.lastframe_owned_used);
    let (lfo50, lfo95) = col(samples, |s| s.lastframe_owned_us);
    let (lfs50, lfs95) = col(samples, |s| s.lastframe_store_us);
    let mut iv = intervals_us.to_vec();
    iv.sort_unstable();
    let i50 = percentile(&iv, 0.50);
    let i95 = percentile(&iv, 0.95);
    let queued_fps = if i50 == 0 { 0.0 } else { 1_000_000.0 / i50 as f64 };
    format!(
        "lunet-present-cpu: n={n} path={path} {w}x{h} src_bytes/frame={src} dst_bytes/frame={dst} \
ahb_lock_us p50={lock50} p95={lock95} \
dmabuf_map_us p50={map50} p95={map95} \
sync_us p50={sync50} p95={sync95} \
pixel_copy_us p50={copy50} p95={copy95} \
format_convert_us p50={conv50} p95={conv95} \
ahb_unlock_us p50={unl50} p95={unl95} \
egl_post_us p50={egl50} p95={egl95} \
gpu_blit_us p50={gpu50} p95={gpu95} \
win_lock_us p50={wl50} p95={wl95} \
win_clear_us p50={wc50} p95={wc95} \
win_blit_us p50={wb50} p95={wb95} \
win_unlock_us p50={wu50} p95={wu95} \
lastframe_copy_us p50={lf50} p95={lf95} \
lastframe_copy_bytes p50={lfb50} p95={lfb95} \
lastframe_owned_used p50={lfu50} p95={lfu95} \
lastframe_owned_us p50={lfo50} p95={lfo95} \
lastframe_store_us p50={lfs50} p95={lfs95} \
queued_interval_us p50={i50} p95={i95} \
queued_fps_p50={queued_fps:.2} (producer queued, not display fps)"
    )
}

pub fn record_success(sample: CpuStageSample) {
    let mut emit_msg = None;
    AGG.with(|cell| {
        let mut agg = cell.borrow_mut();
        let now = Instant::now();
        if let Some(prev) = agg.last_post {
            let us = u64::try_from(prev.elapsed().as_micros()).unwrap_or(u64::MAX);
            agg.intervals_us.push(us);
        }
        agg.last_post = Some(now);
        agg.samples.push(sample);
        if agg.samples.len() >= EMIT_EVERY {
            emit_msg = Some(format_report(&agg.samples, &agg.intervals_us));
            agg.samples.clear();
            agg.intervals_us.clear();
        }
    });
    if let Some(msg) = emit_msg {
        emit(&msg);
    }
}

fn emit(msg: &str) {
    #[cfg(target_os = "android")]
    crate::android::log::info(msg);
    #[cfg(not(target_os = "android"))]
    let _ = msg;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egl_post_time_only_excludes_the_current_frames_stages() {
        let cpu = CpuStageSample {
            ahb_lock_us: 1,
            dmabuf_map_us: 2,
            sync_us: 3,
            pixel_copy_us: 40,
            ahb_unlock_us: 4,
            ..Default::default()
        };
        assert_eq!(cpu.finish_egl(55).egl_post_us, 5);
        assert_eq!(cpu.finish_egl(49).egl_post_us, 0);

        let gpu = CpuStageSample { gpu_blit_us: 8, ..Default::default() };
        assert_eq!(gpu.finish_egl(19).egl_post_us, 11);
        assert_eq!(CpuStageSample::default().finish_egl(12).egl_post_us, 12);
    }

    #[test]
    fn percentile_empty_and_p50_p95() {
        assert_eq!(percentile(&[], 0.5), 0);
        let xs = [1u64, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        assert_eq!(percentile(&xs, 0.50), 6);
        assert_eq!(percentile(&xs, 0.95), 10);
    }

    #[test]
    fn report_mentions_queued_not_display_and_pixel_copy() {
        let s = CpuStageSample {
            path: "ahb-cpu",
            width: 1280,
            height: 720,
            src_bytes: 1280 * 720 * 4,
            dst_bytes: 1280 * 720 * 4,
            pixel_copy_us: 4000,
            ahb_lock_us: 1000,
            ..Default::default()
        };
        let msg = format_report(&[s], &[12_000, 13_000]);
        assert!(msg.contains("pixel_copy_us p50=4000"));
        assert!(msg.contains("producer queued, not display fps"));
        assert!(msg.contains("lunet-present-cpu:"));
        assert!(!msg.contains("physical display fps"));
    }
}
