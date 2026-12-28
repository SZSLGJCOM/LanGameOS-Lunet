//! MAME's speaker stage for the boards that route this chip.
//!
//! A MAME driver sends each sound output to a speaker with
//! `add_route(output, speaker, gain)`, and the speaker sums the routes in the
//! chips' native stream units: ymfm output / 32768 for the YM2151, the ADPCM
//! signal / 2048 per voice for the MSM6295, and so on. MAME's sound manager
//! then converts the speaker stream to 16-bit samples with a hard clamp
//! (`sound.cpp`: `std::clamp(int(sample * 32768), -32768, 32767)`). It has
//! no limiter or compressor, so a board that overdrives its speaker clips
//! there, in MAME as here.

use crate::voice::{CARRIER_OUTPUT_LEVEL, SINE_PEAK, stereo_to_mono_f32};

/// Speaker gain for this crate's mono output under a MAME YM2151 route of
/// `route` on both chip outputs (`ALL_OUTPUTS`, or outputs 0 and 1 at the same
/// gain) into a mono speaker.
///
/// MAME adds `route * (L + R)` in ymfm units, where a full-level carrier
/// peaks at `SINE_PEAK / 32768` on each side it is panned to. This crate
/// renders `(L + R) / 2` with a full-level carrier at `CARRIER_OUTPUT_LEVEL`.
pub const fn ym2151_route_gain(route: f32) -> f32 {
    route * 2.0 * (SINE_PEAK / 32768.0) / CARRIER_OUTPUT_LEVEL
}

/// Adds `source * gain` into `speaker`: one MAME `add_route`.
pub fn add_route(speaker: &mut [f32], source: &[f32], gain: f32) {
    for (mixed, sample) in speaker.iter_mut().zip(source) {
        *mixed += sample * gain;
    }
}

/// Fold the stereo DAC pair into a mono speaker at [`ym2151_route_gain`].
/// Return the number of audible samples before gain for board diagnostics.
#[inline]
pub fn add_ym2151_route(speaker: &mut [f32], stereo: &[[i16; 2]], gain: f32) -> usize {
    let mut nonzero = 0;
    for (mixed, &sample) in speaker.iter_mut().zip(stereo) {
        let mono = stereo_to_mono_f32(sample);
        nonzero += usize::from(mono != 0.0);
        *mixed += mono * gain;
    }
    nonzero
}

/// MAME's 16-bit output conversion: clamps the summed speaker to full scale.
pub fn clamp_speaker(speaker: &mut [f32]) {
    for sample in speaker {
        *sample = sample.clamp(-1.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ym2151;

    #[test]
    fn routes_sum_at_their_gains_before_the_speaker_is_clamped() {
        let mut speaker = [0.0; 3];
        add_route(&mut speaker, &[1.0, -1.0, 0.25], 0.8);
        add_route(&mut speaker, &[1.0, -0.5, -0.25], 0.5);
        assert_eq!(speaker, [1.3, -1.05, 0.075]);
        clamp_speaker(&mut speaker);
        assert_eq!(speaker, [1.0, -1.0, 0.075]);
    }

    #[test]
    fn stereo_routes_preserve_board_pcm_bits_and_nonzero_count() {
        let stereo = [
            [8168, 8168],
            [i16::MIN, i16::MIN],
            [i16::MAX, i16::MIN],
            [771, -771],
            [0, 1],
            [9999, 1111],
        ];
        // CPS-1 and System 16 both convert the pair to mono before applying
        // route gain. Combining the two factors changes the final rounding.
        for (route, expected) in [
            (
                0.35,
                [
                    0x3e32accd, 0xbf333333, 0xb7333333, 0, 0x37333333, 0x3df30800,
                ],
            ),
            (
                0.43,
                [
                    0x3e5b83d7, 0xbf5c28f6, 0xb75c28f6, 0, 0x375c28f6, 0x3e154a66,
                ],
            ),
        ] {
            let mut output = [0.0; 6];
            let count = add_ym2151_route(&mut output, &stereo, ym2151_route_gain(route));
            assert_eq!(count, 5);
            assert_eq!(output.map(f32::to_bits), expected);
        }
    }

    /// A centred full-level carrier peaks at `route * 2 * 8168 / 32768` on
    /// the speaker, as ymfm's `attenuation_to_volume(0)` = 8168 on both sides.
    #[test]
    fn a_full_level_centred_carrier_reaches_the_mame_speaker_level() {
        let mut chip = Ym2151::with_clock(44_100, 3_579_545);
        chip.write(0x20, 0xC7); // both sides, algorithm 7: every operator a carrier
        chip.write(0x28, 0x2A); // A2 = 110 Hz: many output samples per cycle
        chip.write(0x40, 0x01);
        chip.write(0x60, 0x00); // M1 total level 0 dB
        chip.write(0x80, 0x1F);
        for operator in [0x68, 0x70, 0x78] {
            chip.write(operator, 0x7F); // the other operators silent
        }
        chip.write(0x08, 0x08);
        let mut samples = vec![0.0; 4_410];
        chip.write_samples(&mut samples);

        let route = 0.35;
        let peak = samples[441..]
            .iter()
            .map(|sample| (sample * ym2151_route_gain(route)).abs())
            .fold(0.0, f32::max);
        let expected = route * 2.0 * 8168.0 / 32768.0;
        assert!(
            (peak - expected).abs() < expected * 0.01,
            "{peak} vs {expected}"
        );
    }
}
