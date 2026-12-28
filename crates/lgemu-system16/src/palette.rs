//! Sega 16-bit palette RAM decode (MAME `sega_16bit_common_base`,
//! `segaic16.cpp` `palette_init` / `paletteram_w`).
//!
//! Palette RAM holds 2048 words `sBGR BBBB GGGG RRRR`. Each 5-bit gun drives
//! a resistor ladder (3.9K, 2K, 1K, 1K/2, 1K/4); a sixth 470 ohm resistor on
//! a tristate buffer gives every entry a shadow (pull-down) or hilight
//! (pull-up) variant, selected by bit 15 and addressed at `index + 2048`.

use std::sync::OnceLock;

/// Palette RAM words (MAME `m_palette_entries`, 0x1000 bytes).
pub(crate) const PALETTE_ENTRIES: usize = 2048;

/// Per-gun intensity tables for 5-bit inputs.
struct PaletteTables {
    normal: [u8; 32],
    shadow: [u8; 32],
    hilight: [u8; 32],
}

fn tables() -> &'static PaletteTables {
    static TABLES: OnceLock<PaletteTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let normal = resistor_weights(&[3900, 2000, 1000, 1000 / 2, 1000 / 4, 0]);
        let sh = resistor_weights(&[3900, 2000, 1000, 1000 / 2, 1000 / 4, 470]);
        let mut tables = PaletteTables {
            normal: [0; 32],
            shadow: [0; 32],
            hilight: [0; 32],
        };
        for value in 0..32 {
            let bits = [0, 1, 2, 3, 4].map(|bit| f64::from((value >> bit) & 1));
            tables.normal[value as usize] = combine_weights(&normal, &bits, 0.0);
            tables.shadow[value as usize] = combine_weights(&sh, &bits, 0.0);
            tables.hilight[value as usize] = combine_weights(&sh, &bits, 1.0);
        }
        tables
    })
}

/// MAME `compute_resistor_weights(0, 255, -1.0, n, resistances, weights, 0, 0)`
/// (`src/emu/video/resnet.cpp`): one network, no pull-up/down, autoscaled so
/// all inputs high give 255. A resistance of 0 means "not connected".
fn resistor_weights(resistances: &[i32; 6]) -> [f64; 6] {
    const MAXVAL: f64 = 255.0;
    let mut weights = [0.0; 6];
    for (n, weight) in weights.iter_mut().enumerate() {
        let mut r0 = 1.0 / 1e12;
        let mut r1 = 1.0 / 1e12;
        for (j, &resistance) in resistances.iter().enumerate() {
            if resistance == 0 {
                continue;
            }
            let conductance = 1.0 / f64::from(resistance);
            if j == n {
                r1 += conductance;
            } else {
                r0 += conductance;
            }
        }
        let (r0, r1) = (1.0 / r0, 1.0 / r1);
        *weight = (MAXVAL * r0 / (r1 + r0)).clamp(0.0, MAXVAL);
    }
    let scale = MAXVAL / weights.iter().sum::<f64>();
    weights.map(|weight| weight * scale)
}

/// MAME `combine_weights`: `int(sum(w[i] * bit[i]) + 0.5)`.
fn combine_weights(weights: &[f64; 6], bits: &[f64; 5], bit5: f64) -> u8 {
    let sum = weights[..5]
        .iter()
        .zip(bits)
        .map(|(weight, bit)| weight * bit)
        .sum::<f64>()
        + weights[5] * bit5;
    (sum + 0.5) as u8
}

/// RGB of pen `index` (0..4096): entries 0-2047 are the normal colors, 2048-4095
/// the shadow/hilight variant of `index - 2048`.
pub(crate) fn pen_rgb(palette_ram: &[u8], index: usize) -> [u8; 3] {
    let entry = index % PALETTE_ENTRIES;
    let word = palette_ram
        .get(entry * 2..entry * 2 + 2)
        .map_or(0, |bytes| u16::from_be_bytes([bytes[0], bytes[1]]));
    let r = (((word >> 12) & 0x01) | ((word << 1) & 0x1e)) as usize;
    let g = (((word >> 13) & 0x01) | ((word >> 3) & 0x1e)) as usize;
    let b = (((word >> 14) & 0x01) | ((word >> 7) & 0x1e)) as usize;
    let tables = tables();
    let gun = if index < PALETTE_ENTRIES {
        &tables.normal
    } else if word & 0x8000 != 0 {
        &tables.hilight
    } else {
        &tables.shadow
    };
    [gun[r], gun[g], gun[b]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ram_with(entry: usize, word: u16) -> Vec<u8> {
        let mut ram = vec![0; PALETTE_ENTRIES * 2];
        ram[entry * 2..entry * 2 + 2].copy_from_slice(&word.to_be_bytes());
        ram
    }

    #[test]
    fn resistor_ladder_matches_mame_weights() {
        let tables = tables();
        // Full-scale input is 255 for the normal ladder (the unconnected
        // sixth resistor contributes nothing) and 0 for black.
        assert_eq!(tables.normal[0], 0);
        assert_eq!(tables.normal[31], 255);
        // Bit 4 (4 x 1K) carries about half the output, bit 0 (3.9K) the least.
        assert_eq!(tables.normal[16], 132);
        assert_eq!(tables.normal[1], 8);
        // The 470 ohm pull steals headroom: shadow is darker, hilight brighter
        // and saturates at full scale.
        assert_eq!(tables.shadow[31], 200);
        assert_eq!(tables.hilight[31], 255);
        assert_eq!(tables.hilight[0], 55);
        assert_eq!(tables.shadow[0], 0);
    }

    #[test]
    fn palette_word_packs_low_bit_in_the_top_nibble() {
        // R = 0x0f with the shared low bit (bit 12) set: gun value 31.
        let ram = ram_with(5, 0x100f);
        assert_eq!(pen_rgb(&ram, 5), [255, 0, 0]);
        // Without bit 12 the red gun is 30 (0x0f << 1).
        let ram = ram_with(5, 0x000f);
        assert_eq!(pen_rgb(&ram, 5), [tables().normal[30], 0, 0]);
        // Green in bits 4-7 (+ bit 13), blue in bits 8-11 (+ bit 14).
        let ram = ram_with(9, 0x60f0 | 0x0f00);
        assert_eq!(pen_rgb(&ram, 9), [0, 255, 255]);
    }

    #[test]
    fn effect_entries_shadow_or_hilight_by_bit_15() {
        let shadowed = ram_with(3, 0x0fff);
        let [r, g, b] = pen_rgb(&shadowed, 3 + PALETTE_ENTRIES);
        assert_eq!([r, g, b], [tables().shadow[30]; 3]);
        assert!(r < pen_rgb(&shadowed, 3)[0]);
        let lit = ram_with(3, 0x8fff);
        assert_eq!(
            pen_rgb(&lit, 3 + PALETTE_ENTRIES),
            [tables().hilight[30]; 3]
        );
        assert!(pen_rgb(&lit, 3 + PALETTE_ENTRIES)[0] > pen_rgb(&lit, 3)[0]);
    }
}
