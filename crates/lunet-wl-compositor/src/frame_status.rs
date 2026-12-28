//! A frame report is sampled on the compositor and formatted only on a status read.

use crate::frame_transfer::TransferCounts;
use crate::framegen_policy::FrameGenStats;
use crate::session_effects::GenerationPolicy;
use lunet_pc_runtime::overlay::FrameSummary;
use std::fmt::Write;

#[derive(Debug, Clone, Copy)]
pub struct FrameStatus {
    frames: u64,
    dmabuf: u64,
    replaced: u64,
    refresh_mhz: i32,
    path: &'static str,
    copy_us: u64,
    present_us: u64,
    copy_to_post_us: u64,
    width: u32,
    height: u32,
    why: &'static str,
    guest_commits: u64,
    guest_fps: Option<f64>,
    transfers: TransferCounts,
    fps_limit: Option<u32>,
    generation: GenerationPolicy,
    fg: FrameGenStats,
}

#[cfg(any(target_os = "android", target_os = "linux"))]
impl crate::server::LunetCompositor {
    /// Sample the same batch as the frame-time window. Live effect settings can
    /// change between the last post and a later read of a retired handle.
    pub fn frame_status(&self, transfers: TransferCounts, guest_fps: Option<f64>) -> FrameStatus {
        FrameStatus {
            frames: self.frames(),
            dmabuf: self.dmabuf_frames(),
            replaced: self.replaced_frames(),
            refresh_mhz: self.refresh_mhz(),
            path: self.last_path().as_str(),
            copy_us: self.last_copy_us(),
            present_us: self.last_present_us(),
            copy_to_post_us: self.last_copy_to_post_us(),
            width: self.last_fw(),
            height: self.last_fh(),
            why: self.last_why(),
            guest_commits: self.guest_content_commits(),
            guest_fps,
            transfers,
            fps_limit: self.fps_limit(),
            generation: crate::session_effects::generation_policy(),
            fg: crate::framegen_policy::snapshot_stats(),
        }
    }
}

impl FrameStatus {
    /// Preserve the status tokens read by Android and the frame capture tools.
    /// Guest content commits and compositor posts measure different events.
    pub fn into_line(self, intervals_us: Vec<u32>) -> String {
        let mut status = String::with_capacity(640);
        let _ = write!(
            status,
            "running frames={} dmabuf={} replaced={} refresh_mhz={} path={} copy_us={} present_us={} copy_to_post_us={} fw={} fh={} why={} guest_commits={} guest_commit_fps=",
            self.frames,
            self.dmabuf,
            self.replaced,
            self.refresh_mhz,
            self.path,
            self.copy_us,
            self.present_us,
            self.copy_to_post_us,
            self.width,
            self.height,
            self.why,
            self.guest_commits,
        );
        if let Some(fps) = self.guest_fps {
            let _ = write!(status, "{fps:.2}");
        } else {
            status.push_str("na");
        }
        let _ = write!(status, " {}", self.transfers);
        if intervals_us.len() >= 2 {
            let summary = FrameSummary::from_intervals_us(intervals_us);
            let _ = write!(
                status,
                " p50_ms={:.1} p95_ms={:.1} p99_ms={:.1} low1_fps={:.1}",
                summary.p50_ms,
                summary.p95_ms,
                summary.p99_ms,
                summary.low1_fps()
            );
        }
        if let Some(cap) = self.fps_limit {
            let _ = write!(status, " fps_cap={cap}");
        }
        let _ = write!(
            status,
            " thermal_limited={}",
            u8::from(self.generation.thermal_limited)
        );
        let fg = self.fg;
        if self.generation.mode.is_enabled() {
            let mult = if fg.active {
                fg.multiplier
            } else {
                self.generation.mode.status_code()
            };
            let _ = write!(
                status,
                " fg_mult={mult} fg_active={} fg_base={:.1} fg_out={:.1} fg_us={} fg_gpu_us={} fg_real_disp={:.1} fg_synth_disp={:.1} fg_cuts={} fg_late={}",
                u8::from(fg.active),
                fg.base_fps(),
                fg.output_fps(),
                fg.synth_us,
                fg.gpu_synth_us,
                fg.presented_real_fps(),
                fg.presented_synth_fps(),
                fg.scene_cuts,
                fg.dropped_late_synth,
            );
        } else if fg.active || fg.scene_cuts != 0 || fg.dropped_late_synth != 0 {
            // An in-flight worker can still publish after a mode change.
            // Keep session totals without reviving its old FPS in the HUD.
            let _ = write!(
                status,
                " fg_active=0 fg_cuts={} fg_late={}",
                fg.scene_cuts, fg.dropped_late_synth
            );
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framegen_policy::FrameGenMode;

    fn sample() -> FrameStatus {
        FrameStatus {
            frames: 50,
            dmabuf: 46,
            replaced: 3,
            refresh_mhz: 120_000,
            path: "gpu",
            copy_us: 123,
            present_us: 456,
            copy_to_post_us: 568,
            width: 1280,
            height: 720,
            why: "dmabuf-egl",
            guest_commits: 53,
            guest_fps: None,
            transfers: TransferCounts {
                direct: 10,
                gpu_blit: 40,
                ..TransferCounts::default()
            },
            fps_limit: None,
            generation: GenerationPolicy {
                mode: FrameGenMode::Off,
                thermal_limited: false,
            },
            fg: FrameGenStats::default(),
        }
    }

    #[test]
    fn first_post_keeps_transfer_totals_without_fabricated_rates() {
        assert_eq!(
            sample().into_line(vec![14_000]),
            concat!(
                "running frames=50 dmabuf=46 replaced=3 refresh_mhz=120000 path=gpu ",
                "copy_us=123 present_us=456 copy_to_post_us=568 fw=1280 fh=720 why=dmabuf-egl ",
                "guest_commits=53 guest_commit_fps=na copy_total=50 copy_direct=10 copy_gpu_blit=40 ",
                "copy_cpu=0 copy_unknown=0 copy_synth=0 copy_path=none copy_reason=none hexp_end=none thermal_limited=0"
            )
        );
    }

    #[test]
    fn suspended_generation_does_not_report_an_in_flight_frame_as_active() {
        let mut frame = sample();
        frame.generation.thermal_limited = true;
        frame.fg.active = true;
        frame.fg.scene_cuts = 2;
        frame.fg.dropped_late_synth = 7;
        let line = frame.into_line(vec![]);
        assert!(line.ends_with("thermal_limited=1 fg_active=0 fg_cuts=2 fg_late=7"));
        assert!(!line.contains("fg_mult="));
    }

    #[test]
    fn frame_intervals_and_generated_frames_keep_their_own_rates() {
        let mut frame = sample();
        frame.guest_fps = Some(59.947);
        frame.fps_limit = Some(60);
        frame.generation.mode = FrameGenMode::Adaptive;
        let intervals = vec![10_000, 50_000, 20_000, 16_000, 18_000];
        let warming = frame.into_line(intervals.clone());
        assert!(warming.contains("guest_commit_fps=59.95 "));
        assert!(warming.contains(
            "p50_ms=18.0 p95_ms=50.0 p99_ms=50.0 low1_fps=20.0 fps_cap=60 thermal_limited=0 fg_mult=3 fg_active=0 "
        ));
        frame.fg = FrameGenStats {
            active: true,
            multiplier: 2,
            base_fps_x10: 550,
            output_fps_x10: 1100,
            synth_us: 411,
            gpu_synth_us: 200,
            presented_real_fps_x10: 520,
            presented_synth_fps_x10: 482,
            scene_cuts: 2,
            dropped_late_synth: 4,
            ..FrameGenStats::default()
        };
        let active = frame.into_line(intervals);
        assert!(active.ends_with("fg_mult=2 fg_active=1 fg_base=55.0 fg_out=110.0 fg_us=411 fg_gpu_us=200 fg_real_disp=52.0 fg_synth_disp=48.2 fg_cuts=2 fg_late=4"));
    }
}
