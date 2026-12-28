use super::*;
use crate::server::{PixelSwizzle, PresentPathTag, ShmFrame};
use lunet_pc_runtime::present_pipeline::PipelineKind;
use pretty_assertions::assert_eq;

fn cpu_frame() -> PresentFrame {
    PresentFrame::Cpu(ShmFrame {
        width: 2,
        height: 2,
        rgba: vec![0; 16],
        swizzle: PixelSwizzle::Rgba,
        dirty_y: None,
    })
}

fn shown(why: &'static str) -> PresentOutcome {
    PresentOutcome::Shown {
        window: (2, 2),
        refresh: None,
        present_us: 40,
        path: PresentPathTag::ACpu,
        why,
    }
}

#[test]
fn records_frame_id_and_keeps_log_bounded_without_body() {
    let mut pipe = PresentPipe::new();
    pipe.record(7, &cpu_frame(), &shown("cpu"), 0, None);
    let line = pipe.maybe_line().expect("first frame emits");
    assert!(line.starts_with("lunet-present-pipe "));
    assert!(line.contains("transfer=ShmCpuUpload"));
    assert!(line.contains("why=cpu"));
    assert!(!line.contains("rgba"));
    assert!(line.len() < 800);
    assert_eq!(pipe.samples.back().map(|s| s.frame_id), Some(7));
}

#[test]
fn detached_and_failed_are_not_throughput_success() {
    let mut pipe = PresentPipe::new();
    pipe.record(1, &cpu_frame(), &PresentOutcome::Detached, 0, None);
    pipe.record(2, &cpu_frame(), &PresentOutcome::Failed("lock".into()), 0, None);
    pipe.record(3, &cpu_frame(), &shown("dmabuf-egl"), 0, None);
    let last = pipe.samples.back().unwrap();
    assert_eq!(last.why, "dmabuf-egl");
    assert_eq!(
        last.transfer,
        lunet_pc_runtime::present_transfer::PresentTransfer::GpuBlitImport
    );
    assert!(!lunet_pc_runtime::present_transfer::is_zero_copy(
        last.transfer
    ));
    assert_eq!(pipe.samples[0].kind, PipelineKind::Detached);
    assert_ne!(pipe.samples[0].kind, PipelineKind::StaticNoDamage);
    assert_eq!(pipe.samples[1].drops, 1);
}

#[test]
fn stop_does_not_need_further_samples() {
    let mut pipe = PresentPipe::new();
    assert!(pipe.maybe_line().is_none());
}

#[test]
fn copy_convert_comes_from_submit_and_wall_stays_presenter_only() {
    let mut pipe = PresentPipe::new();
    pipe.record(9, &cpu_frame(), &shown("cpu"), 0, Some(1234));
    let sample = pipe.samples.back().expect("sample");
    assert_eq!(sample.copy_convert_us, Some(1234));
    assert_eq!(sample.lock_blit_post_us, Some(40));
    assert_eq!(sample.wall_us, Some(40));
    assert_ne!(sample.wall_us, Some(1234 + 40));
    assert_eq!(sample.x11_damage_us, None);
    assert_eq!(sample.compositor_us, None);
    assert_eq!(sample.guest_commit_us, None);
}

#[test]
fn host_ahb_direct_why_is_not_logged_as_dmabuf_cpu_map_copy() {
    let mut pipe = PresentPipe::new();
    pipe.record(1, &cpu_frame(), &shown("ahb-direct-host-test"), 0, None);
    let last = pipe.samples.back().expect("sample");
    assert_eq!(last.why, "ahb-direct-host-test");
    assert_eq!(
        last.transfer,
        lunet_pc_runtime::present_transfer::PresentTransfer::HostKnownPixelTest
    );
    assert!(!lunet_pc_runtime::present_transfer::is_zero_copy(last.transfer));
}

#[test]
fn rolling_window_reports_only_the_latest_frames() {
    let mut pipe = PresentPipe::new();
    let frame = cpu_frame();
    for id in 1..=60 {
        pipe.record(id, &frame, &shown("cpu"), u64::from(id <= 28), None);
        let line = pipe.maybe_line();
        assert_eq!(line.is_some(), matches!(id, 1 | 30 | 60));
        if id == 60 {
            let line = line.unwrap();
            assert!(line.contains("frames=32 "));
            assert!(line.contains("drops=0 "));
            assert!(line.contains("why=cpu "));
        }
    }
    assert_eq!(pipe.samples.front().unwrap().frame_id, 29);
    assert_eq!(pipe.samples.back().unwrap().frame_id, 60);
}
