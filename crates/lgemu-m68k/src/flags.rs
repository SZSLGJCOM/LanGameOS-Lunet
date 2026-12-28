//! Condition codes and the flag-producing arithmetic shared by instruction
//! families. The algorithms are ports of ares' `algorithms.cpp` and
//! `conditions.cpp` (ISC license, Copyright ares team, Near et al).
//!
//! The helpers are pure: they return the result and the new condition-code
//! byte, so an instruction commits flags only after its final bus write
//! succeeded.

use crate::Cpu68000Lite;
use crate::effective_address::Size;

pub(crate) const CARRY: u16 = 0x0001;
pub(crate) const OVERFLOW: u16 = 0x0002;
pub(crate) const ZERO: u16 = 0x0004;
pub(crate) const NEGATIVE: u16 = 0x0008;
pub(crate) const EXTEND: u16 = 0x0010;
/// Implemented MC68000 status-register bits: T, S, I2..I0, X, N, Z, V, C.
pub(crate) const STATUS_REGISTER_MASK: u16 = 0xa71f;

const fn bit(condition: bool, flag: u16) -> u16 {
    if condition { flag } else { 0 }
}

/// N and Z from `result`, V and C clear; X is taken from `ccr`.
#[inline]
pub(crate) const fn logic_ccr(ccr: u16, size: Size, result: u32) -> u16 {
    (ccr & EXTEND) | bit(size.is_negative(result), NEGATIVE) | bit(size.clip(result) == 0, ZERO)
}

/// `target + source (+ X)`. With `extend`, Z is only ever cleared.
#[inline]
pub(crate) const fn add(
    ccr: u16,
    size: Size,
    source: u32,
    target: u32,
    extend: bool,
) -> (u32, u16) {
    let source = size.clip(source);
    let target = size.clip(target);
    let x = if extend && ccr & EXTEND != 0 { 1 } else { 0 };
    let result = target.wrapping_add(source).wrapping_add(x);
    let carries = target ^ source ^ result;
    let overflow = (target ^ result) & (source ^ result);
    let carry = (carries ^ overflow) & size.msb() != 0;
    let zero = if size.clip(result) != 0 {
        false
    } else if extend {
        ccr & ZERO != 0
    } else {
        true
    };
    (
        size.clip(result),
        bit(carry, CARRY | EXTEND)
            | bit(overflow & size.msb() != 0, OVERFLOW)
            | bit(zero, ZERO)
            | bit(size.is_negative(result), NEGATIVE),
    )
}

/// `target - source (- X)`. With `extend`, Z is only ever cleared.
#[inline]
pub(crate) const fn sub(
    ccr: u16,
    size: Size,
    source: u32,
    target: u32,
    extend: bool,
) -> (u32, u16) {
    let source = size.clip(source);
    let target = size.clip(target);
    let x = if extend && ccr & EXTEND != 0 { 1 } else { 0 };
    let result = target.wrapping_sub(source).wrapping_sub(x);
    let carries = target ^ source ^ result;
    let overflow = (target ^ result) & (source ^ target);
    let carry = (carries ^ overflow) & size.msb() != 0;
    let zero = if size.clip(result) != 0 {
        false
    } else if extend {
        ccr & ZERO != 0
    } else {
        true
    };
    (
        size.clip(result),
        bit(carry, CARRY | EXTEND)
            | bit(overflow & size.msb() != 0, OVERFLOW)
            | bit(zero, ZERO)
            | bit(size.is_negative(result), NEGATIVE),
    )
}

/// Flags of `target - source` with X preserved.
#[inline]
pub(crate) const fn compare(ccr: u16, size: Size, source: u32, target: u32) -> u16 {
    let (_, flags) = sub(ccr, size, source, target, false);
    (flags & !EXTEND) | (ccr & EXTEND)
}

impl Cpu68000Lite {
    #[inline]
    pub(crate) const fn ccr(&self) -> u16 {
        self.sr & 0x001f
    }

    pub(crate) const fn flag(&self, flag: u16) -> bool {
        self.sr & flag != 0
    }

    /// Replaces the five condition-code bits.
    #[inline]
    pub(crate) fn set_ccr(&mut self, ccr: u16) {
        self.sr = (self.sr & 0xff00) | (ccr & 0x001f);
    }

    /// Evaluates one of the sixteen MC68000 condition tests.
    #[inline]
    pub(crate) const fn condition(&self, condition: u8) -> bool {
        let c = self.flag(CARRY);
        let v = self.flag(OVERFLOW);
        let z = self.flag(ZERO);
        let n = self.flag(NEGATIVE);
        match condition & 0x0f {
            0x0 => true,
            0x1 => false,
            0x2 => !c && !z,
            0x3 => c || z,
            0x4 => !c,
            0x5 => c,
            0x6 => !z,
            0x7 => z,
            0x8 => !v,
            0x9 => v,
            0xa => !n,
            0xb => n,
            0xc => n == v,
            0xd => n != v,
            0xe => n == v && !z,
            _ => n != v || z,
        }
    }
}
