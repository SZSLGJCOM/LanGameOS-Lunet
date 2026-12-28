//! Bounded, sample-aggregated timings for the SteamOS present chain.
//!
//! Stages may overlap. [`FrameSample::wall_us`] is an independently measured
//! end-to-end interval and must not be replaced by the sum of stage times.
//! Guest commit counts, display refresh, and repeated frames are distinct from
//! game-render FPS. Unmeasured stages stay `None` instead of being invented.

use crate::present_transfer::PresentTransfer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentStage {
    GuestCommit,
    X11DamageGrab,
    CompositorConsume,
    CopyConvert,
    LockBlitPost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineKind {
    /// New damage moving through the pipe (throughput sample).
    Throughput,
    /// Focus on one frame's stage latencies (same numbers, different report axis).
    Latency,
    /// Guest produced no new damage this window.
    StaticNoDamage,
    /// Presenter repeated the last image (pacer Repeat / no new buffer).
    DuplicateRepeat,
    /// Surface or presenter was gone (HOME / cache / detach). Not StaticNoDamage:
    /// the guest may still have produced damage that could not be shown.
    Detached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameSample {
    pub frame_id: u64,
    pub sequence: u64,
    pub guest_commit_us: Option<u64>,
    pub x11_damage_us: Option<u64>,
    pub compositor_us: Option<u64>,
    pub copy_convert_us: Option<u64>,
    pub lock_blit_post_us: Option<u64>,
    /// Independent wall interval for this present, if measured.
    pub wall_us: Option<u64>,
    pub wait_us: Option<u64>,
    pub drops: u64,
    pub transfer: PresentTransfer,
    pub why: &'static str,
    pub kind: PipelineKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StageStats {
    pub n: usize,
    pub mean_us: Option<f64>,
    pub p50_us: Option<u64>,
    pub p95_us: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PipelineAggregate {
    pub frames: usize,
    pub throughput_n: usize,
    pub static_n: usize,
    pub duplicate_n: usize,
    pub drops: u64,
    pub guest_commit: StageStats,
    pub x11_damage: StageStats,
    pub compositor: StageStats,
    pub copy_convert: StageStats,
    pub lock_blit_post: StageStats,
    pub wall: StageStats,
    pub transfer: PresentTransfer,
    pub why: &'static str,
}

pub fn classify_kind(has_new_damage: bool, is_repeat: bool) -> PipelineKind {
    if !has_new_damage {
        PipelineKind::StaticNoDamage
    } else if is_repeat {
        PipelineKind::DuplicateRepeat
    } else {
        PipelineKind::Throughput
    }
}

pub fn stage_sum_us(sample: &FrameSample) -> Option<u64> {
    let parts = [
        sample.guest_commit_us,
        sample.x11_damage_us,
        sample.compositor_us,
        sample.copy_convert_us,
        sample.lock_blit_post_us,
    ];
    if parts.iter().any(Option::is_none) {
        return None;
    }
    Some(parts.into_iter().flatten().sum())
}

fn percentile(sorted: &[u64], pct: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let idx = ((sorted.len() - 1) as f64 * pct / 100.0).round() as usize;
    sorted.get(idx).copied()
}

fn stats(sorted: &mut [u64]) -> StageStats {
    if sorted.is_empty() {
        return StageStats {
            n: 0,
            mean_us: None,
            p50_us: None,
            p95_us: None,
        };
    }
    sorted.sort_unstable();
    let sum: u128 = sorted.iter().copied().map(u128::from).sum();
    StageStats {
        n: sorted.len(),
        mean_us: Some(sum as f64 / sorted.len() as f64),
        p50_us: percentile(sorted, 50.0),
        p95_us: percentile(sorted, 95.0),
    }
}

pub fn aggregate(samples: &[FrameSample]) -> Option<PipelineAggregate> {
    if samples.is_empty() {
        return None;
    }
    let mut values = Vec::with_capacity(samples.len());
    let mut stage = |f: fn(&FrameSample) -> Option<u64>| {
        values.clear();
        values.extend(samples.iter().filter_map(f));
        stats(&mut values)
    };
    Some(PipelineAggregate {
        frames: samples.len(),
        throughput_n: samples
            .iter()
            .filter(|s| s.kind == PipelineKind::Throughput)
            .count(),
        static_n: samples
            .iter()
            .filter(|s| s.kind == PipelineKind::StaticNoDamage)
            .count(),
        duplicate_n: samples
            .iter()
            .filter(|s| s.kind == PipelineKind::DuplicateRepeat)
            .count(),
        drops: samples.iter().map(|s| s.drops).sum(),
        guest_commit: stage(|s| s.guest_commit_us),
        x11_damage: stage(|s| s.x11_damage_us),
        compositor: stage(|s| s.compositor_us),
        copy_convert: stage(|s| s.copy_convert_us),
        lock_blit_post: stage(|s| s.lock_blit_post_us),
        wall: stage(|s| s.wall_us),
        transfer: samples[samples.len() - 1].transfer,
        why: samples[samples.len() - 1].why,
    })
}

/// One bounded status line. No framebuffer bytes, text, or paths.
pub fn format_bounded_line(agg: &PipelineAggregate) -> String {
    fn fmt_stats(name: &str, s: &StageStats) -> String {
        match (s.mean_us, s.p50_us, s.p95_us) {
            (Some(mean), Some(p50), Some(p95)) => {
                format!("{name}_n={} {name}_mean_us={mean:.0} {name}_p50_us={p50} {name}_p95_us={p95}", s.n)
            }
            _ => format!("{name}_n=0 {name}_mean_us=na {name}_p50_us=na {name}_p95_us=na"),
        }
    }
    format!(
        "lunet-present-pipe frames={} throughput={} static={} dup={} drops={} transfer={:?} why={} {} {} {} {} {} {}",
        agg.frames,
        agg.throughput_n,
        agg.static_n,
        agg.duplicate_n,
        agg.drops,
        agg.transfer,
        agg.why,
        fmt_stats("guest", &agg.guest_commit),
        fmt_stats("x11", &agg.x11_damage),
        fmt_stats("compose", &agg.compositor),
        fmt_stats("copy", &agg.copy_convert),
        fmt_stats("post", &agg.lock_blit_post),
        fmt_stats("wall", &agg.wall),
    )
}

#[cfg(test)]
#[path = "present_pipeline_tests.rs"]
mod tests;
