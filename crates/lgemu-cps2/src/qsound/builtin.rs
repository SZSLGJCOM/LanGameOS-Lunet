//! Firmware-free QSound tables.
//!
//! The DL-1425 firmware carries the pan-law tables, the ADPCM step-size
//! multipliers and the Q1 spatializer FIR coefficients that the firmware HLE
//! reads at run time. Without a caller-owned dump the device falls back to
//! values derived here from first principles, in the same spirit as the
//! firmware-free QSound emulators (sqrt pan law, no Q1 filter):
//!
//! * Pan: constant-power square-root law over the guest's 33 pan positions
//!   (`0x110` = hard left, `0x120` = centre, `0x130` = hard right), so the
//!   per-voice left/right energy always sums to unity.
//! * ADPCM: the Yamaha ADPCM-B step-size adaptation multipliers (x/64) indexed
//!   by code magnitude. Capcom titles do not use the DL-1425 ADPCM channels, so
//!   this only keeps the register surface total and deterministic.
//! * No Q1 FIR and no wet/dry delay lines: those coefficients exist only in the
//!   firmware, and nothing here reconstructs or approximates firmware bytes.
//!
//! Everything is integer arithmetic evaluated at compile time, so builtin
//! output is bit-identical across hosts and rollback replays.

use super::DATA_PAN_TABLE;

/// Number of distinct guest pan positions (`0..=32`).
const PAN_POSITIONS: usize = 33;
/// Gain scale of the builtin pan law: unity is `1 << PAN_GAIN_SHIFT`.
pub(super) const PAN_GAIN_SHIFT: u32 = 14;

const fn integer_sqrt(value: u32) -> u32 {
    if value < 2 {
        return value;
    }
    let mut low = 1_u32;
    let mut high = if value < 0xffff { value } else { 0xffff };
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if middle * middle <= value {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

/// `sqrt(k / 32)` in Q14 for every pan position `k`.
const PAN_GAINS: [u16; PAN_POSITIONS] = {
    let mut table = [0_u16; PAN_POSITIONS];
    let mut position = 0;
    while position < PAN_POSITIONS {
        // sqrt(k / 32) * 2^14 == sqrt(k * 2^23).
        table[position] = integer_sqrt((position as u32) << 23) as u16;
        position += 1;
    }
    table
};

/// Yamaha ADPCM-B step-size multipliers (x/64) by code magnitude 0..=7.
const ADPCM_STEP_MULTIPLIERS: [u16; 8] = [57, 57, 57, 57, 77, 102, 128, 153];

/// Maps a guest pan register to `0..=32`; out-of-range writes saturate at the
/// nearest edge so a stray register value cannot index outside the law.
fn pan_position(register: u16) -> usize {
    let signed = register.wrapping_sub(DATA_PAN_TABLE) as i16;
    signed.clamp(0, (PAN_POSITIONS - 1) as i16) as usize
}

/// Q14 gain of `register` on output `channel` (0 = left, 1 = right).
pub(super) fn pan_gain(register: u16, channel: usize) -> i32 {
    let position = pan_position(register);
    let index = if channel == 0 {
        PAN_POSITIONS - 1 - position
    } else {
        position
    };
    i32::from(PAN_GAINS[index])
}

/// Step-size multiplier for one signed 4-bit ADPCM code.
pub(super) fn adpcm_step_multiplier(step: i8) -> u16 {
    let magnitude = usize::from(step.unsigned_abs()).min(ADPCM_STEP_MULTIPLIERS.len() - 1);
    ADPCM_STEP_MULTIPLIERS[magnitude]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_sqrt_is_exact_floor() {
        for value in [
            0_u32,
            1,
            2,
            3,
            4,
            15,
            16,
            17,
            1 << 23,
            32 << 23,
            u32::MAX >> 4,
        ] {
            let root = integer_sqrt(value);
            assert!(u64::from(root) * u64::from(root) <= u64::from(value));
            assert!(u64::from(root + 1) * u64::from(root + 1) > u64::from(value));
        }
    }

    #[test]
    fn pan_law_is_constant_power_and_symmetric() {
        assert_eq!(pan_gain(DATA_PAN_TABLE, 0), 1 << PAN_GAIN_SHIFT);
        assert_eq!(pan_gain(DATA_PAN_TABLE, 1), 0);
        assert_eq!(pan_gain(DATA_PAN_TABLE + 32, 0), 0);
        assert_eq!(pan_gain(DATA_PAN_TABLE + 32, 1), 1 << PAN_GAIN_SHIFT);
        assert_eq!(
            pan_gain(DATA_PAN_TABLE + 16, 0),
            pan_gain(DATA_PAN_TABLE + 16, 1)
        );
        let unity = 1_i64 << (2 * PAN_GAIN_SHIFT);
        for position in 0..=32_u16 {
            let left = i64::from(pan_gain(DATA_PAN_TABLE + position, 0));
            let right = i64::from(pan_gain(DATA_PAN_TABLE + position, 1));
            let energy = left * left + right * right;
            // Flooring a root r loses less than 2r + 1 of its square, and the
            // two roots sum to at most sqrt(2) * 2^14.
            assert!(
                (0..=3 * (1 << PAN_GAIN_SHIFT)).contains(&(unity - energy)),
                "{position}"
            );
        }
    }

    #[test]
    fn out_of_range_pan_registers_saturate_at_the_edges() {
        assert_eq!(pan_gain(0, 0), 1 << PAN_GAIN_SHIFT);
        assert_eq!(pan_gain(u16::MAX, 0), 1 << PAN_GAIN_SHIFT);
        assert_eq!(pan_gain(DATA_PAN_TABLE + 0x200, 1), 1 << PAN_GAIN_SHIFT);
    }

    #[test]
    fn adpcm_multipliers_cover_every_signed_code() {
        for step in -8_i8..=7 {
            let multiplier = adpcm_step_multiplier(step);
            assert!((57..=153).contains(&multiplier));
        }
        assert_eq!(adpcm_step_multiplier(-8), 153);
        assert_eq!(adpcm_step_multiplier(0), 57);
    }
}
