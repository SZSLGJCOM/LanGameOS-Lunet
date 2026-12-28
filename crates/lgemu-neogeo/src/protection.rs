//! Cartridge encryption/protection applied on top of MAME-shaped assembly.
//!
//! `kof98` (NEO-MVS PROGSF1 board): the program ROM is scrambled
//! (MAME `kof98_prot_device::decrypt_68k`) and an ALTERA overlay replaces the
//! header words at 0x000100/0x000102 after the game writes 0x0090 or 0x00f0
//! to 0x20aaaa (MAME `protection_r`/`protection_w`).

use crate::{NeoGeoMvsCartridge, NeoGeoMvsCartridgeRegion};

/// Word address the kof98 overlay latch decodes.
pub const KOF98_PROTECTION_WRITE_ADDRESS: u32 = 0x0020_aaaa;
const KOF98_PROGRAM_BYTES: usize = 0x0060_0000;

/// Applies the program-ROM decryption required by `cartridge`'s set id (a
/// no-op for unprotected sets).
pub fn apply_cartridge_decryption(mut cartridge: NeoGeoMvsCartridge) -> NeoGeoMvsCartridge {
    if cartridge.selected_set_id() == "kof98" {
        cartridge.map_region_bytes(NeoGeoMvsCartridgeRegion::MainProgram, kof98_decrypt_68k);
    }
    if let Some(kind) = crate::sma::sma_kind(cartridge.selected_set_id()) {
        cartridge.map_region_bytes(NeoGeoMvsCartridgeRegion::MainProgram, |program| {
            crate::sma::sma_decrypt_68k(kind, program)
        });
    }
    if let Some(block) = crate::cmc::pcm2_block_bytes(cartridge.selected_set_id()) {
        cartridge.map_region_bytes(NeoGeoMvsCartridgeRegion::AdpcmA, |samples| {
            crate::cmc::pcm2_decrypt(samples, block)
        });
    }
    if let Some(key) = crate::cmc::cmc50_gfx_key(cartridge.selected_set_id()) {
        // NEO-CMC50: CMC42-style sprite/fixed handling with the second table
        // set, plus an encrypted sound program.
        cartridge.map_region_bytes(
            NeoGeoMvsCartridgeRegion::AudioProgram,
            crate::cmc::cmc50_m1_decrypt,
        );
        let mut tail = Vec::new();
        cartridge.map_region_bytes(NeoGeoMvsCartridgeRegion::Sprites, |sprites| {
            crate::cmc::cmc50_gfx_decrypt(sprites, key);
            tail = sprites[sprites.len().saturating_sub(0x8_0000)..].to_vec();
        });
        cartridge.map_region_bytes(NeoGeoMvsCartridgeRegion::FixedLayer, |fixed| {
            crate::cmc::sfix_decrypt(&tail, fixed);
        });
    }
    if let Some(key) = crate::cmc::cmc42_gfx_key(cartridge.selected_set_id()) {
        // NEO-CMC42: sprites are encrypted and the fixed layer is the tail of
        // the decrypted sprite data (these boards carry no S ROM).
        const MAX_FIXED_BYTES: usize = 0x8_0000;
        let mut tail = Vec::new();
        cartridge.map_region_bytes(NeoGeoMvsCartridgeRegion::Sprites, |sprites| {
            crate::cmc::cmc42_gfx_decrypt(sprites, key);
            tail = sprites[sprites.len().saturating_sub(MAX_FIXED_BYTES)..].to_vec();
        });
        cartridge.map_region_bytes(NeoGeoMvsCartridgeRegion::FixedLayer, |fixed| {
            crate::cmc::sfix_decrypt(&tail, fixed);
        });
    }
    cartridge
}

/// Whether the main bus must model the kof98 header overlay for this set.
pub(crate) fn has_kof98_overlay(set_id: &str) -> bool {
    set_id == "kof98"
}

/// New overlay state after a 16-bit write of `data` to 0x20aaaa.
pub(crate) fn kof98_overlay_write(state: u8, data: u16) -> u8 {
    match data {
        0x0090 => 1,
        0x00f0 => 2,
        _ => state,
    }
}

/// Overlay word at `word_address` (0x100 or 0x102), `None` when the ROM shows.
pub(crate) fn kof98_overlay_word(state: u8, word_address: u32) -> Option<u16> {
    let low = word_address & 2 != 0;
    match (state, low) {
        (1, false) => Some(0x00c2),
        (1, true) => Some(0x00fd),
        (2, false) => Some(0x4e45),
        (2, true) => Some(0x4f2d),
        _ => None,
    }
}

/// Save-state image of every cartridge protection device (`None` for devices
/// the cartridge does not carry).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProtectionState {
    pub(crate) kof98_overlay: Option<u8>,
    pub(crate) mslugx: Option<(u16, u32)>,
    pub(crate) fatfury2_shift: Option<u32>,
    pub(crate) sma_rng: Option<u16>,
}

impl ProtectionState {
    /// Whether `self` carries exactly the devices present in `fitted`, with
    /// in-range values.
    pub(crate) fn matches_devices(&self, fitted: &Self) -> bool {
        self.kof98_overlay.is_some() == fitted.kof98_overlay.is_some()
            && self.kof98_overlay.is_none_or(|state| state <= 2)
            && self.mslugx.is_some() == fitted.mslugx.is_some()
            && self.fatfury2_shift.is_some() == fitted.fatfury2_shift.is_some()
            && self.sma_rng.is_some() == fitted.sma_rng.is_some()
    }
}

/// Metal Slug X ALTERA protection at 0x2fffe0-0x2fffef (MAME
/// `mslugx_prot_device`): the game pulses a command, then reads a bit stream
/// taken from program ROM at 0x0dedd2.
#[derive(Debug, Clone, Default)]
pub(crate) struct MslugxProtection {
    command: u16,
    counter: std::cell::Cell<u32>,
}

pub(crate) const MSLUGX_PROTECTION_START: u32 = 0x002f_ffe0;
pub(crate) const MSLUGX_PROTECTION_END: u32 = 0x002f_ffef;
const MSLUGX_BIT_TABLE: u32 = 0x000d_edd2;

pub(crate) fn has_mslugx_protection(set_id: &str) -> bool {
    set_id == "mslugx"
}

impl MslugxProtection {
    pub(crate) fn snapshot(&self) -> (u16, u32) {
        (self.command, self.counter.get())
    }

    pub(crate) fn from_snapshot((command, counter): (u16, u32)) -> Self {
        Self {
            command,
            counter: std::cell::Cell::new(counter),
        }
    }

    pub(crate) fn write(&mut self, address: u32, data: u16) {
        match (address - MSLUGX_PROTECTION_START) & 0xe {
            0x0 => self.command = 0,
            0x2 | 0x4 => self.command |= data,
            0xa => {
                self.counter.set(0);
                self.command = 0;
            }
            _ => {}
        }
    }

    /// `rom_byte` reads the cartridge program ROM; `ram_word` reads main-CPU
    /// work RAM (both through the normal bus decode).
    pub(crate) fn read(&self, rom_byte: impl Fn(u32) -> u8, ram_word: impl Fn(u32) -> u16) -> u16 {
        match self.command {
            0x0001 => {
                let counter = self.counter.get();
                self.counter.set(counter.wrapping_add(1));
                u16::from(
                    (rom_byte(MSLUGX_BIT_TABLE + ((counter >> 3) & 0xfff)) >> (!counter & 7)) & 1,
                )
            }
            0x0fff => {
                let select = i32::from(ram_word(0x0010_f00a)) - 1;
                let index = ((select >> 3) & 0x0fff) as u32;
                u16::from((rom_byte(MSLUGX_BIT_TABLE + index) >> (!select & 7)) & 1)
            }
            _ => 0,
        }
    }
}

/// Fatal Fury 2 / Super Sidekicks PRO-CT0 (ALPHA-8921) protection decoded
/// across 0x200000-0x2fffff (MAME `fatfury2_prot_device` + `alpha_8921_device`).
/// Writes clock a 32-bit shift register; reads expose its nibbles.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Fatfury2Protection {
    shift: u32,
}

pub(crate) const FATFURY2_PROTECTION_START: u32 = 0x0020_0000;
pub(crate) const FATFURY2_PROTECTION_END: u32 = 0x002f_ffff;

pub(crate) fn has_fatfury2_protection(set_id: &str) -> bool {
    matches!(set_id, "fatfury2" | "ssideki")
}

/// MAME `bitswap`: `order` lists source bits from the result's MSB down.
fn bitswap(value: u32, order: &[u8]) -> u32 {
    order
        .iter()
        .fold(0, |out, &bit| (out << 1) | ((value >> bit) & 1))
}

const PRO_CT0_C_ORDER: [u8; 16] = [15, 11, 14, 10, 13, 9, 12, 8, 7, 3, 6, 2, 5, 1, 4, 0];

impl Fatfury2Protection {
    pub(crate) fn shift(&self) -> u32 {
        self.shift
    }

    pub(crate) fn from_shift(shift: u32) -> Self {
        Self { shift }
    }

    pub(crate) fn read(&self, address: u32) -> u16 {
        let offset = (address - FATFURY2_PROTECTION_START) >> 1;
        let (even, h) = (offset & 2 != 0, offset & 4 != 0);
        let sr = self.shift;
        let (mut gbd, mut gad) = if h {
            (bitswap(sr, &[30, 22, 14, 6]), bitswap(sr, &[31, 23, 15, 7]))
        } else {
            (bitswap(sr, &[25, 17, 9, 1]), bitswap(sr, &[24, 16, 8, 0]))
        };
        if even {
            std::mem::swap(&mut gad, &mut gbd);
        }
        (((gbd & 3) << 6) | (((gbd >> 2) & 3) << 4) | ((gad & 3) << 2) | ((gad >> 2) & 3)) as u16
    }

    pub(crate) fn write(&mut self, address: u32, data: u16) {
        let offset = (address - FATFURY2_PROTECTION_START) >> 1;
        let (load, h) = (offset & 1 != 0, offset & 4 != 0);
        let sr = self.shift;
        let field = |shift: u32| (sr >> shift) & 0x3f;
        self.shift = if load {
            (bitswap((offset >> 3) & 0xffff, &PRO_CT0_C_ORDER) << 16)
                | bitswap(u32::from(data), &PRO_CT0_C_ORDER)
        } else if h {
            (field(24) << 26) | (field(16) << 18) | (field(8) << 10) | (field(0) << 2)
        } else {
            (field(26) << 24) | (field(18) << 16) | (field(10) << 8) | field(2)
        };
    }
}

pub(crate) fn kof98_decrypt_68k(src: &mut [u8]) {
    if src.len() < KOF98_PROGRAM_BYTES {
        return;
    }
    const SEC: [usize; 8] = [
        0x000000, 0x100000, 0x000004, 0x100004, 0x10000a, 0x00000a, 0x10000e, 0x00000e,
    ];
    const POS: [usize; 4] = [0x000, 0x004, 0x00a, 0x00e];
    let dst = src[..0x20_0000].to_vec();
    let copy = |src: &mut [u8], to: usize, from: usize| {
        src[to..to + 2].copy_from_slice(&dst[from..from + 2]);
    };
    for i in (0x800..0x10_0000).step_by(0x200) {
        for j in (0..0x100).step_by(0x10) {
            for k in (0..16).step_by(2) {
                copy(src, i + j + k, i + j + SEC[k / 2] + 0x100);
                copy(src, i + j + k + 0x100, i + j + SEC[k / 2]);
            }
            if (0x08_0000..0x0c_0000).contains(&i) {
                for p in POS {
                    copy(src, i + j + p, i + j + p);
                    copy(src, i + j + p + 0x100, i + j + p + 0x100);
                }
            } else if i >= 0x0c_0000 {
                for p in POS {
                    copy(src, i + j + p, i + j + p + 0x100);
                    copy(src, i + j + p + 0x100, i + j + p);
                }
            }
        }
        copy(src, i, i);
        copy(src, i + 2, i + 0x10_0000);
        copy(src, i + 0x100, i + 0x100);
        copy(src, i + 0x102, i + 0x10_0100);
    }
    src.copy_within(0x20_0000..0x60_0000, 0x10_0000);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protection_state_restore_requires_the_same_fitted_devices() {
        let fitted = ProtectionState {
            sma_rng: Some(0x2345),
            ..ProtectionState::default()
        };
        let saved = ProtectionState {
            sma_rng: Some(0x1234),
            ..ProtectionState::default()
        };
        assert!(saved.matches_devices(&fitted));
        assert!(!ProtectionState::default().matches_devices(&fitted));
        let bad_overlay = ProtectionState {
            kof98_overlay: Some(3),
            ..ProtectionState::default()
        };
        let kof98 = ProtectionState {
            kof98_overlay: Some(0),
            ..ProtectionState::default()
        };
        assert!(!bad_overlay.matches_devices(&kof98));
        let mslugx = MslugxProtection::from_snapshot((0x0fff, 77));
        assert_eq!(mslugx.snapshot(), (0x0fff, 77));
        assert_eq!(
            Fatfury2Protection::from_shift(0xdead_beef).shift(),
            0xdead_beef
        );
    }

    #[test]
    fn fatfury2_pro_ct0_loads_and_rotates_like_mame() {
        let mut prot = Fatfury2Protection::default();
        // Load (A1 set) with all-ones data: the low half of the register fills.
        prot.write(FATFURY2_PROTECTION_START + 2, 0xffff);
        assert_eq!(prot.shift, 0x0000_ffff);
        // h=0 read: GAD = bits 24,16,8,0 -> 0b0011, GBD = 25,17,9,1 -> 0b0011.
        assert_eq!(prot.read(FATFURY2_PROTECTION_START), 0x00cc);
        // A shift with h=1 moves each byte's low six bits up by two.
        prot.write(FATFURY2_PROTECTION_START + 8, 0);
        assert_eq!(prot.shift, 0x0000_fcfc);
        assert!(has_fatfury2_protection("ssideki") && !has_fatfury2_protection("fatfury1"));
    }

    #[test]
    fn kof98_overlay_follows_mame_protection_states() {
        assert_eq!(kof98_overlay_word(0, 0x100), None);
        let state = kof98_overlay_write(0, 0x0090);
        assert_eq!(kof98_overlay_word(state, 0x100), Some(0x00c2));
        assert_eq!(kof98_overlay_word(state, 0x102), Some(0x00fd));
        let state = kof98_overlay_write(state, 0x00aa);
        assert_eq!(state, 1);
        let state = kof98_overlay_write(state, 0x00f0);
        assert_eq!(kof98_overlay_word(state, 0x100), Some(0x4e45));
        assert_eq!(kof98_overlay_word(state, 0x102), Some(0x4f2d));
    }

    #[test]
    fn mslugx_protection_streams_rom_bits_after_command_one() {
        let mut protection = MslugxProtection::default();
        protection.write(0x2fffea, 0);
        protection.write(0x2fffe0, 0);
        protection.write(0x2fffe2, 1);
        let rom = |address: u32| {
            if address == MSLUGX_BIT_TABLE {
                0b1010_0000
            } else {
                0
            }
        };
        let bits: Vec<u16> = (0..4).map(|_| protection.read(rom, |_| 0)).collect();
        assert_eq!(bits, [1, 0, 1, 0]);
        protection.write(0x2fffe0, 0);
        protection.write(0x2fffe4, 0x0fff);
        // select = 1 - 1 = 0 -> bit 7 of the first table byte.
        assert_eq!(protection.read(rom, |_| 1), 1);
    }

    #[test]
    fn kof98_decrypt_moves_the_second_program_rom_down_and_keeps_vectors() {
        let mut rom = vec![0_u8; KOF98_PROGRAM_BYTES];
        rom[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        rom[0x20_0000] = 0xaa;
        rom[0x5f_ffff] = 0xbb;
        kof98_decrypt_68k(&mut rom);
        assert_eq!(&rom[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(rom[0x10_0000], 0xaa);
        assert_eq!(rom[0x4f_ffff], 0xbb);
    }
}
