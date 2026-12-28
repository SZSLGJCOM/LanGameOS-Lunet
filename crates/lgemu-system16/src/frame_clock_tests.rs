use super::*;

/// MAME: main 68000 at 10 MHz, i8751 at 8 MHz / 12. 16A refreshes at 60/1 Hz
/// (`segas16a.cpp` `set_refresh_hz(60)`); 16B at 25.1748 MHz / (4 * 400 * 262)
/// = 62_937 / 1_048 Hz (`segas16b.cpp` `set_raw`).
fn exact(frames: u64, ticks_numerator: u64, ticks_denominator: u64, rate: (u64, u64)) -> u64 {
    frames * ticks_numerator * rate.1 / (ticks_denominator * rate.0)
}

fn totals(family: System16BoardFamily, frames: u64) -> (u64, u64) {
    let mut clock = System16FrameClock::new(family);
    (0..frames).fold((0, 0), |(main, mcu), _| {
        let budget = clock.next_frame();
        (main + budget.main_cycles, mcu + budget.mcu_cycles)
    })
}

fn assert_exact(family: System16BoardFamily, rate: (u64, u64)) {
    for frames in [1_u64, 59, 60, 1_048, 62_937, 144_144] {
        let (main, mcu) = totals(family, frames);
        assert_eq!(
            main,
            exact(frames, 10_000_000, 1, rate),
            "{family:?} main, {frames} frames"
        );
        assert_eq!(
            mcu,
            exact(frames, 8_000_000, 12, rate),
            "{family:?} MCU, {frames} frames"
        );
    }
}

#[test]
fn system16a_budgets_follow_sixty_hertz_without_drift() {
    assert_exact(System16BoardFamily::System16A, (60, 1));
}

#[test]
fn system16b_budgets_follow_raw_screen_rate_without_drift() {
    assert_exact(System16BoardFamily::System16B, (62_937, 1_048));
}

#[test]
fn cloned_clock_keeps_its_fractional_phase() {
    let mut clock = System16FrameClock::new(System16BoardFamily::System16B);
    for _ in 0..17 {
        clock.next_frame();
    }
    let mut fork = clock.clone();
    let a: Vec<_> = (0..100).map(|_| clock.next_frame()).collect();
    let b: Vec<_> = (0..100).map(|_| fork.next_frame()).collect();
    assert_eq!(a, b);
}

/// The old fixed 1/60 s budget (10 MHz / 60 per frame) drifts from the 16B raw rate.
#[test]
fn old_sixty_hertz_budget_drifts_from_system16b_rate() {
    let frames = 144_144_u64;
    let old_main = frames * (10_000_000 / 60);
    let old_mcu = frames * (8_000_000 / 12 / 60);
    let rate = (62_937, 1_048);
    assert_ne!(old_main, exact(frames, 10_000_000, 1, rate));
    assert_ne!(old_mcu, exact(frames, 8_000_000, 12, rate));
    assert_ne!(
        totals(System16BoardFamily::System16B, frames),
        (old_main, old_mcu)
    );
}
