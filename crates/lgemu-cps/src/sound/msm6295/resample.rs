//! MAME's default stream resampler (`audio_resampler_lofi`,
//! `src/emu/resampler.cpp`), which brings the MSM6295's own-rate stream to
//! the speaker rate: a 4-point interpolation of the samples around the
//! output time, with the polynomials MAME takes from Yamaha's chips.

/// Samples the interpolation reads: MAME's `ssample - 4 .. ssample - 1`
/// around the newest sample `ssample`, which it keeps as well.
pub(super) const HISTORY_LEN: usize = 5;
/// Largest `sum |weight|` of the four interpolation weights (at phase 1/2),
/// the most the interpolation can amplify its input.
pub(super) const MAX_GAIN: f32 = 1.25;

/// `f0(t) = (t - t^3) / 6`, subtracted for the outer samples.
fn outer_weight(t: f32) -> f32 {
    (t - t * t * t) / 6.0
}

/// `f1(t) = t + (t^2 - t^3) / 2`, added for the inner samples.
fn inner_weight(t: f32) -> f32 {
    t + (t * t - t * t * t) / 2.0
}

/// Interpolates between `history[1]` and `history[2]` at `phase` in
/// `0.0..1.0`: MAME's `-s0 * f0(1 - p) + s1 * f1(1 - p) + s2 * f1(p) -
/// s3 * f0(p)` over the oldest four samples of `history`.
pub(super) fn interpolate(history: &[f32; HISTORY_LEN], phase: f32) -> f32 {
    let [s0, s1, s2, s3, _] = *history;
    -s0 * outer_weight(1.0 - phase) + s1 * inner_weight(1.0 - phase) + s2 * inner_weight(phase)
        - s3 * outer_weight(phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_passes_through_the_inner_samples_and_keeps_dc() {
        let history = [0.3, -0.5, 0.75, 0.2, 9.0];
        assert_eq!(interpolate(&history, 0.0), -0.5);
        assert!((interpolate(&history, 1.0) - 0.75).abs() < 1e-6);
        let dc = [0.4; HISTORY_LEN];
        for phase in [0.1, 0.25, 0.5, 0.9] {
            assert!((interpolate(&dc, phase) - 0.4).abs() < 1e-6);
        }
    }

    #[test]
    fn the_largest_gain_is_reached_at_half_phase() {
        let alternating = [-1.0, 1.0, 1.0, -1.0, 0.0];
        assert!((interpolate(&alternating, 0.5) - MAX_GAIN).abs() < 1e-6);
    }
}
