use super::*;
use crate::present_transfer::PresentTransfer;

fn sample(kind: PipelineKind, copy_us: Option<u64>, post_us: Option<u64>, wall_us: Option<u64>) -> FrameSample {
    FrameSample {
        frame_id: 1,
        sequence: 1,
        guest_commit_us: Some(40),
        x11_damage_us: None,
        compositor_us: Some(30),
        copy_convert_us: copy_us,
        lock_blit_post_us: post_us,
        wall_us,
        wait_us: Some(5),
        drops: 0,
        transfer: PresentTransfer::DmabufCpuMapCopy,
        why: "cpu",
        kind,
    }
}

#[test]
fn kind_distinguishes_static_duplicate_and_throughput() {
    assert_eq!(classify_kind(false, false), PipelineKind::StaticNoDamage);
    assert_eq!(classify_kind(true, true), PipelineKind::DuplicateRepeat);
    assert_eq!(classify_kind(true, false), PipelineKind::Throughput);
}

#[test]
fn wall_time_is_not_the_sum_of_overlapping_stages() {
    let mut s = sample(PipelineKind::Throughput, Some(100), Some(100), Some(120));
    s.x11_damage_us = Some(50);
    assert_eq!(stage_sum_us(&s), Some(320));
    assert_ne!(s.wall_us, stage_sum_us(&s));
    assert_eq!(s.wall_us, Some(120));
}

#[test]
fn aggregate_reports_p50_p95_and_keeps_unmeasured_x11_empty() {
    let samples = [
        sample(PipelineKind::Throughput, Some(80), Some(90), Some(110)),
        sample(PipelineKind::Throughput, Some(100), Some(110), Some(130)),
        sample(PipelineKind::StaticNoDamage, None, None, None),
        FrameSample {
            drops: 2,
            kind: PipelineKind::DuplicateRepeat,
            ..sample(PipelineKind::DuplicateRepeat, Some(100), Some(100), Some(120))
        },
    ];
    let agg = aggregate(&samples).unwrap();
    assert_eq!(agg.frames, 4);
    assert_eq!(agg.throughput_n, 2);
    assert_eq!(agg.static_n, 1);
    assert_eq!(agg.duplicate_n, 1);
    assert_eq!(agg.drops, 2);
    assert_eq!(agg.x11_damage.n, 0);
    assert!(agg.x11_damage.mean_us.is_none());
    assert_eq!(agg.copy_convert.n, 3);
    assert_eq!(agg.copy_convert.p50_us, Some(100));
    let line = format_bounded_line(&agg);
    assert!(line.starts_with("lunet-present-pipe "));
    assert!(line.contains("static=1"));
    assert!(line.contains("dup=1"));
    assert!(line.contains("x11_n=0"));
    assert!(line.contains("transfer=DmabufCpuMapCopy"));
    assert!(!line.contains("rgba"));
    assert!(line.len() < 800);
}

#[test]
fn empty_window_has_no_aggregate() {
    assert!(aggregate(&[]).is_none());
}

#[test]
fn detached_is_not_static_no_damage() {
    assert_ne!(PipelineKind::Detached, PipelineKind::StaticNoDamage);
    let samples = [
        sample(PipelineKind::Detached, None, None, None),
        sample(PipelineKind::StaticNoDamage, None, None, None),
        sample(PipelineKind::Throughput, Some(80), Some(90), Some(110)),
    ];
    let agg = aggregate(&samples).unwrap();
    assert_eq!(agg.frames, 3);
    assert_eq!(agg.static_n, 1);
    assert_eq!(agg.throughput_n, 1);
    assert_eq!(agg.duplicate_n, 0);
}
