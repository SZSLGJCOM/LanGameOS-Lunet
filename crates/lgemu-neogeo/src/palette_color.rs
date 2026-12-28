//! Pure MVS raw-palette-word color conversion.
//!
//! This module turns one raw palette RAM word into one calibrated RGB value.
//! It owns no palette storage, board latch, scanline, sprite, or framebuffer
//! state. The caller explicitly selects whether Q0's screen-shadow output is
//! applied to the returned color.

use std::sync::OnceLock;

/// Output path selected for one MVS palette color lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeoGeoMvsPaletteOutputMode {
    Normal,
    ScreenShadow,
}

/// The five-bit color components and dark flag packed into one MVS palette
/// RAM word. Component values are raw electrical ladder inputs, not RGB8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsPaletteWordComponents {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub dark: bool,
}

/// One calibrated 8-bit-per-channel MVS palette color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsPaletteRgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

/// Splits the scattered MVS raw palette-word fields without applying the
/// resistor ladder or screen-shadow selection.
pub const fn unpack_mvs_palette_word(raw_word: u16) -> NeoGeoMvsPaletteWordComponents {
    NeoGeoMvsPaletteWordComponents {
        dark: raw_word & 0x8000 != 0,
        red: (((raw_word >> 14) & 0x0001) | ((raw_word >> 7) & 0x001e)) as u8,
        green: (((raw_word >> 13) & 0x0001) | ((raw_word >> 3) & 0x001e)) as u8,
        blue: (((raw_word >> 12) & 0x0001) | ((raw_word << 1) & 0x001e)) as u8,
    }
}

/// Converts one raw MVS palette RAM word to calibrated RGB8.
///
/// `Normal` selects the regular/dark ladder according to raw bit 15.
/// `ScreenShadow` selects the matching shadow/dark-shadow ladder. It does
/// not infer Q0; callers with board state must choose that mode explicitly.
pub fn decode_mvs_palette_word(
    raw_word: u16,
    output_mode: NeoGeoMvsPaletteOutputMode,
) -> NeoGeoMvsPaletteRgb {
    MvsPaletteDecoder::new(output_mode).decode(raw_word)
}

/// Raw-word decoder with both ladders of one output mode resolved up front.
///
/// The scanline composer converts every visible pixel; resolving the lookup
/// tables once per line keeps the per-pixel work to field extraction and
/// three table reads, with results identical to [`decode_mvs_palette_word`].
#[derive(Clone, Copy)]
pub(crate) struct MvsPaletteDecoder {
    regular: &'static [u8; 32],
    dark: &'static [u8; 32],
}

impl MvsPaletteDecoder {
    pub(crate) fn new(output_mode: NeoGeoMvsPaletteOutputMode) -> Self {
        Self {
            regular: palette_lookup(/*dark*/ false, output_mode),
            dark: palette_lookup(/*dark*/ true, output_mode),
        }
    }

    #[inline]
    pub(crate) fn decode(self, raw_word: u16) -> NeoGeoMvsPaletteRgb {
        let components = unpack_mvs_palette_word(raw_word);
        let lookup = if components.dark {
            self.dark
        } else {
            self.regular
        };
        NeoGeoMvsPaletteRgb {
            red: lookup[usize::from(components.red)],
            green: lookup[usize::from(components.green)],
            blue: lookup[usize::from(components.blue)],
        }
    }
}

const MVS_COLOR_LADDER_OHMS: [f64; 5] = [3900.0, 2200.0, 1000.0, 470.0, 220.0];
const MVS_DARK_PULLDOWN_OHMS: f64 = 8200.0;
const MVS_SHADOW_PULLDOWN_OHMS: f64 = 150.0;

struct MvsPaletteLookups {
    normal: [u8; 32],
    dark: [u8; 32],
    screen_shadow: [u8; 32],
    dark_screen_shadow: [u8; 32],
}

fn palette_lookup(dark: bool, output_mode: NeoGeoMvsPaletteOutputMode) -> &'static [u8; 32] {
    static LOOKUPS: OnceLock<MvsPaletteLookups> = OnceLock::new();
    let lookups = LOOKUPS.get_or_init(build_palette_lookups);
    match (output_mode, dark) {
        (NeoGeoMvsPaletteOutputMode::Normal, false) => &lookups.normal,
        (NeoGeoMvsPaletteOutputMode::Normal, true) => &lookups.dark,
        (NeoGeoMvsPaletteOutputMode::ScreenShadow, false) => &lookups.screen_shadow,
        (NeoGeoMvsPaletteOutputMode::ScreenShadow, true) => &lookups.dark_screen_shadow,
    }
}

fn build_palette_lookups() -> MvsPaletteLookups {
    let normal_weights = resistor_ladder_weights(None);
    let calibration = 255.0 / normal_weights.iter().sum::<f64>();
    MvsPaletteLookups {
        normal: build_lookup(normal_weights, calibration),
        dark: build_lookup(
            resistor_ladder_weights(Some(MVS_DARK_PULLDOWN_OHMS)),
            calibration,
        ),
        screen_shadow: build_lookup(
            resistor_ladder_weights(Some(MVS_SHADOW_PULLDOWN_OHMS)),
            calibration,
        ),
        dark_screen_shadow: build_lookup(
            resistor_ladder_weights(Some(parallel_resistance(
                MVS_DARK_PULLDOWN_OHMS,
                MVS_SHADOW_PULLDOWN_OHMS,
            ))),
            calibration,
        ),
    }
}

fn resistor_ladder_weights(pulldown_ohms: Option<f64>) -> [f64; 5] {
    std::array::from_fn(|selected_bit| {
        let ground_conductance = MVS_COLOR_LADDER_OHMS
            .iter()
            .enumerate()
            .filter(|(bit, _)| *bit != selected_bit)
            .map(|(_, resistance)| 1.0 / resistance)
            .sum::<f64>()
            + pulldown_ohms.map_or(0.0, |resistance| 1.0 / resistance);
        let high_conductance = 1.0 / MVS_COLOR_LADDER_OHMS[selected_bit];
        255.0 * high_conductance / (high_conductance + ground_conductance)
    })
}

fn build_lookup(weights: [f64; 5], calibration: f64) -> [u8; 32] {
    std::array::from_fn(|value| {
        let intensity = weights
            .iter()
            .enumerate()
            .filter(|(bit, _)| value & (1 << bit) != 0)
            .map(|(_, weight)| weight)
            .sum::<f64>()
            * calibration;
        (intensity + 0.5).clamp(0.0, 255.0) as u8
    })
}

fn parallel_resistance(first_ohms: f64, second_ohms: f64) -> f64 {
    1.0 / (1.0 / first_ohms + 1.0 / second_ohms)
}

#[cfg(test)]
mod tests {
    use super::{
        MvsPaletteDecoder, NeoGeoMvsPaletteOutputMode, NeoGeoMvsPaletteRgb,
        NeoGeoMvsPaletteWordComponents, decode_mvs_palette_word, palette_lookup,
        unpack_mvs_palette_word,
    };

    #[test]
    fn unpacks_the_scattered_five_bit_channels_and_dark_flag() {
        assert_eq!(
            unpack_mvs_palette_word(0xffff),
            NeoGeoMvsPaletteWordComponents {
                red: 31,
                green: 31,
                blue: 31,
                dark: true,
            }
        );
        assert_eq!(
            unpack_mvs_palette_word(0x4000),
            NeoGeoMvsPaletteWordComponents {
                red: 1,
                green: 0,
                blue: 0,
                dark: false,
            }
        );
        assert_eq!(
            unpack_mvs_palette_word(0x0088),
            NeoGeoMvsPaletteWordComponents {
                red: 0,
                green: 16,
                blue: 16,
                dark: false,
            }
        );
    }

    #[test]
    fn applies_normal_dark_shadow_and_dark_shadow_resistor_ladders() {
        assert_eq!(
            decode_mvs_palette_word(0x7fff, NeoGeoMvsPaletteOutputMode::Normal),
            NeoGeoMvsPaletteRgb {
                red: 255,
                green: 255,
                blue: 255,
            }
        );
        assert_eq!(
            decode_mvs_palette_word(0xffff, NeoGeoMvsPaletteOutputMode::Normal),
            NeoGeoMvsPaletteRgb {
                red: 251,
                green: 251,
                blue: 251,
            }
        );
        assert_eq!(
            decode_mvs_palette_word(0x7fff, NeoGeoMvsPaletteOutputMode::ScreenShadow),
            NeoGeoMvsPaletteRgb {
                red: 142,
                green: 142,
                blue: 142,
            }
        );
        assert_eq!(
            decode_mvs_palette_word(0xffff, NeoGeoMvsPaletteOutputMode::ScreenShadow),
            NeoGeoMvsPaletteRgb {
                red: 141,
                green: 141,
                blue: 141,
            }
        );
    }

    #[test]
    fn keeps_each_channel_independent_after_the_hardware_bit_reorder() {
        assert_eq!(
            decode_mvs_palette_word(0x4000, NeoGeoMvsPaletteOutputMode::Normal),
            NeoGeoMvsPaletteRgb {
                red: 8,
                green: 0,
                blue: 0,
            }
        );
        assert_eq!(
            decode_mvs_palette_word(0x2000, NeoGeoMvsPaletteOutputMode::Normal),
            NeoGeoMvsPaletteRgb {
                red: 0,
                green: 8,
                blue: 0,
            }
        );
        assert_eq!(
            decode_mvs_palette_word(0x1000, NeoGeoMvsPaletteOutputMode::Normal),
            NeoGeoMvsPaletteRgb {
                red: 0,
                green: 0,
                blue: 8,
            }
        );
    }

    #[test]
    fn line_decoder_matches_the_ladder_lookup_for_every_word_and_mode() {
        for output_mode in [
            NeoGeoMvsPaletteOutputMode::Normal,
            NeoGeoMvsPaletteOutputMode::ScreenShadow,
        ] {
            let decoder = MvsPaletteDecoder::new(output_mode);
            for raw_word in 0..=u16::MAX {
                let components = unpack_mvs_palette_word(raw_word);
                let lookup = palette_lookup(components.dark, output_mode);
                let expected = NeoGeoMvsPaletteRgb {
                    red: lookup[usize::from(components.red)],
                    green: lookup[usize::from(components.green)],
                    blue: lookup[usize::from(components.blue)],
                };
                assert_eq!(decoder.decode(raw_word), expected, "{raw_word:#06x}");
            }
        }
    }
}
