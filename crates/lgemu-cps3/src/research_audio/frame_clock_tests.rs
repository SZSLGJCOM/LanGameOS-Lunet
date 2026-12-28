use super::*;
/// MAME `capcom/cps3.cpp`: `set_raw(XTAL(42'954'545) / 5, 546, 0, 384, 264, 0, 224)`,
/// i.e. 8_590_909 / 144_144 Hz. Exact samples after `n` frames:
/// `floor(n * 37_286 * 144_144 / 8_590_909)`.
fn exact_samples_after(frames: u64) -> u64 {
    frames * 37_286 * 144_144 / 8_590_909
}

#[test]
fn audio_frames_follow_mame_rational_frame_rate_without_drift() {
    for frames in [1_u64, 59, 60, 600, 8_590_909 / 144_144 + 1, 144_144] {
        let mut clock = Cps3AudioFrameClock::default();
        let total: u64 = (0..frames).map(|_| clock.next_frames() as u64).sum();
        assert_eq!(total, exact_samples_after(frames), "{frames} frames");
    }
}

#[test]
fn per_frame_audio_stays_within_rational_floor_and_ceiling_and_clone_keeps_fraction() {
    let mut clock = Cps3AudioFrameClock::default();
    let first: Vec<_> = (0..17).map(|_| clock.next_frames()).collect();
    let mut fork = clock;
    let rest: Vec<_> = (17..8_590).map(|_| clock.next_frames()).collect();
    let fork_rest: Vec<_> = (17..8_590).map(|_| fork.next_frames()).collect();
    assert_eq!(rest, fork_rest);
    // 37_286 * 144_144 / 8_590_909 ~= 625.63 samples per frame.
    assert!(first.iter().chain(&rest).all(|n| matches!(n, 625 | 626)));
    assert_eq!(
        first.iter().chain(&rest).sum::<usize>() as u64,
        exact_samples_after(8_590)
    );
}

/// The old 60 Hz clock gave `n * 37_286 / 60` samples; at the MAME rate it drifts.
#[test]
fn old_sixty_hertz_frame_length_drifts_from_mame_rational_rate() {
    let frames = 144_144_u64;
    let old_sixty_hertz = frames * 37_286 / 60;
    assert_ne!(old_sixty_hertz, exact_samples_after(frames));
    let mut clock = Cps3AudioFrameClock::default();
    let total: u64 = (0..frames).map(|_| clock.next_frames() as u64).sum();
    assert_ne!(total, old_sixty_hertz);
}
