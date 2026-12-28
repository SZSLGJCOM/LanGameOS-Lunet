use super::{WindowedCountMeter, percentile_nearest_rank};

#[test]
fn cumulative_count_tracks_every_record() {
    let mut m = WindowedCountMeter::new(0);
    assert_eq!(m.total(), 0);
    m.record(0);
    m.record(10);
    m.record(20);
    assert_eq!(m.total(), 3);
}

#[test]
fn one_second_windows_are_non_overlapping() {
    let mut m = WindowedCountMeter::new(0);
    for t in [0_u64, 100, 400, 900] {
        m.record(t);
    }
    m.record(1000);
    m.record(1500);
    let windows = m.take_windows(2000);
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].start_ms, 0);
    assert_eq!(windows[0].count, 4);
    assert_eq!(windows[0].fps, 4.0);
    assert_eq!(windows[1].start_ms, 1000);
    assert_eq!(windows[1].count, 2);
    assert_eq!(windows[1].fps, 2.0);
    assert_eq!(m.total(), 6);
}

#[test]
fn zero_frame_windows_emit_after_start() {
    let mut m = WindowedCountMeter::new(0);
    m.record(0);
    let windows = m.take_windows(3000);
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0].count, 1);
    assert_eq!(windows[1].count, 0);
    assert_eq!(windows[1].fps, 0.0);
    assert_eq!(windows[2].count, 0);
    assert!(windows.iter().all(|w| !w.warmup));
}

#[test]
fn warmup_windows_are_excluded_from_percentiles() {
    let mut m = WindowedCountMeter::with_default_warmup();
    m.record(0);
    for t in 1000..1003 {
        m.record(t);
    }
    for t in 2000..2007 {
        m.record(t);
    }
    let windows = m.take_windows(3000);
    assert_eq!(windows.len(), 3);
    assert!(windows[0].warmup && windows[0].count == 1);
    assert!(windows[1].warmup && windows[1].count == 3);
    assert!(!windows[2].warmup);
    assert_eq!(windows[2].count, 7);
    assert_eq!(m.steady_samples(), &[7.0]);
    assert_eq!(m.fps_percentile(50.0), Some(7.0));
    assert_eq!(m.fps_percentile(90.0), Some(7.0));
}

#[test]
fn reset_clears_counts_samples_and_pending_windows() {
    let mut m = WindowedCountMeter::new(0);
    m.record(0);
    let _ = m.take_windows(1000);
    assert_eq!(m.total(), 1);
    assert!(!m.steady_samples().is_empty());
    m.reset();
    assert_eq!(m.total(), 0);
    assert!(m.steady_samples().is_empty());
    assert!(m.take_windows(5000).is_empty());
    m.record(0);
    assert_eq!(m.total(), 1);
}

#[test]
fn nearest_rank_percentiles_use_sorted_window_fps() {
    let samples = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0];
    assert_eq!(percentile_nearest_rank(&samples, 50.0), Some(50.0));
    assert_eq!(percentile_nearest_rank(&samples, 90.0), Some(90.0));
    assert_eq!(percentile_nearest_rank(&[], 50.0), None);
    assert_eq!(percentile_nearest_rank(&samples, 0.0), None);
}

#[test]
fn percentiles_follow_the_most_recent_steady_windows() {
    // A long session: 180 fast windows, then 180 slow ones. The percentiles must describe now.
    let mut m = WindowedCountMeter::new(0);
    let mut t = 0_u64;
    for _ in 0..180 {
        for k in 0..30 {
            m.record(t + k * 30);
        }
        t += 1000;
    }
    for _ in 0..180 {
        for k in 0..4 {
            m.record(t + k * 250);
        }
        t += 1000;
    }
    let _ = m.take_windows(t);
    assert_eq!(m.steady_samples().len(), 180);
    assert_eq!(m.fps_percentile(50.0), Some(4.0));
    assert_eq!(m.fps_percentile(90.0), Some(4.0));
}

#[test]
fn max_gap_tells_a_stall_from_smooth_motion() {
    let mut m = WindowedCountMeter::new(0);
    // Window 0: 10 events 20 ms apart.
    for k in 0..10 {
        m.record(k * 20);
    }
    // Window 1: one event 1.5 s after the last one (gap measured across the boundary).
    m.record(1680);
    // Windows 2 and 3: nothing, then one event in window 3.
    m.record(3500);
    let w = m.take_windows(4000);
    assert_eq!(w.len(), 4);
    assert_eq!((w[0].count, w[0].max_gap_ms), (10, 20));
    assert_eq!((w[1].count, w[1].max_gap_ms), (1, 1500));
    assert_eq!((w[2].count, w[2].max_gap_ms), (0, 0));
    assert_eq!((w[3].count, w[3].max_gap_ms), (1, 1820));
    m.reset();
    m.record(0);
    assert_eq!(m.take_windows(1000)[0].max_gap_ms, 0, "first event has nothing to measure from");
}