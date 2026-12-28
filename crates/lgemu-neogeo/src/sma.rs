//! NEO-SMA program protection (MAME `sma_prot_device`): program-ROM data and
//! address scrambling, a scrambled bank selector, a fixed 0x9a37 ID word at
//! 0x2fe446 and (kof99/garou) a 16-bit LFSR random port. Bank tables are
//! generated from MAME `prot_sma.cpp`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SmaKind {
    Kof99,
    Garou,
    Mslug3,
    Kof2000,
}

pub(crate) fn sma_kind(set_id: &str) -> Option<SmaKind> {
    match set_id {
        "kof99" => Some(SmaKind::Kof99),
        "garou" => Some(SmaKind::Garou),
        "mslug3" => Some(SmaKind::Mslug3),
        "kof2000" => Some(SmaKind::Kof2000),
        _ => None,
    }
}

pub(crate) const SMA_ID_ADDRESS: u32 = 0x002f_e446;
const SMA_ID_WORD: u16 = 0x9a37;

const KOF99_BANKS: [u32; 64] = [
    0x000000, 0x100000, 0x200000, 0x300000, 0x3cc000, 0x4cc000, 0x3f2000, 0x4f2000, 0x407800,
    0x507800, 0x40d000, 0x50d000, 0x417800, 0x517800, 0x420800, 0x520800, 0x424800, 0x524800,
    0x429000, 0x529000, 0x42e800, 0x52e800, 0x431800, 0x531800, 0x54d000, 0x551000, 0x567000,
    0x592800, 0x588800, 0x581800, 0x599800, 0x594800, 0x598000, 0x000000, 0x000000, 0x000000,
    0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000,
];
const GAROU_BANKS: [u32; 64] = [
    0x000000, 0x100000, 0x200000, 0x300000, 0x280000, 0x380000, 0x2d0000, 0x3d0000, 0x2f0000,
    0x3f0000, 0x400000, 0x500000, 0x420000, 0x520000, 0x440000, 0x540000, 0x498000, 0x598000,
    0x4a0000, 0x5a0000, 0x4a8000, 0x5a8000, 0x4b0000, 0x5b0000, 0x4b8000, 0x5b8000, 0x4c0000,
    0x5c0000, 0x4c8000, 0x5c8000, 0x4d0000, 0x5d0000, 0x458000, 0x558000, 0x460000, 0x560000,
    0x468000, 0x568000, 0x470000, 0x570000, 0x478000, 0x578000, 0x480000, 0x580000, 0x488000,
    0x588000, 0x490000, 0x590000, 0x5d0000, 0x5d8000, 0x5e0000, 0x5e8000, 0x5f0000, 0x5f8000,
    0x600000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000,
];
const KOF2000_BANKS: [u32; 64] = [
    0x000000, 0x100000, 0x200000, 0x300000, 0x3f7800, 0x4f7800, 0x3ff800, 0x4ff800, 0x407800,
    0x507800, 0x40f800, 0x50f800, 0x416800, 0x516800, 0x41d800, 0x51d800, 0x424000, 0x524000,
    0x523800, 0x623800, 0x526000, 0x626000, 0x528000, 0x628000, 0x52a000, 0x62a000, 0x52b800,
    0x62b800, 0x52d000, 0x62d000, 0x52e800, 0x62e800, 0x618000, 0x619000, 0x61a000, 0x61a800,
    0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000,
];
const MSLUG3_BANKS: [u32; 64] = [
    0x000000, 0x020000, 0x040000, 0x060000, 0x070000, 0x090000, 0x0b0000, 0x0d0000, 0x0e0000,
    0x0f0000, 0x120000, 0x130000, 0x140000, 0x150000, 0x180000, 0x190000, 0x1a0000, 0x1b0000,
    0x1e0000, 0x1f0000, 0x200000, 0x210000, 0x240000, 0x250000, 0x260000, 0x270000, 0x2a0000,
    0x2b0000, 0x2c0000, 0x2d0000, 0x300000, 0x310000, 0x320000, 0x330000, 0x360000, 0x370000,
    0x380000, 0x390000, 0x3c0000, 0x3d0000, 0x400000, 0x410000, 0x440000, 0x450000, 0x460000,
    0x470000, 0x4a0000, 0x4b0000, 0x4c0000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x000000,
    0x000000,
];

/// MAME `bitswap`: `order` lists source bits from the result's MSB down.
fn bitswap(value: usize, order: &[u8]) -> usize {
    order
        .iter()
        .fold(0, |out, &bit| (out << 1) | ((value >> bit) & 1))
}

#[derive(Debug, Clone)]
pub(crate) struct SmaProtection {
    kind: SmaKind,
    rng: std::cell::Cell<u16>,
}

impl SmaProtection {
    pub(crate) fn new(kind: SmaKind) -> Self {
        Self {
            kind,
            rng: std::cell::Cell::new(0x2345),
        }
    }

    pub(crate) fn rng(&self) -> u16 {
        self.rng.get()
    }

    pub(crate) fn set_rng(&self, value: u16) {
        self.rng.set(value);
    }

    /// Word address whose write selects the program bank.
    pub(crate) fn bank_select_address(&self) -> u32 {
        match self.kind {
            SmaKind::Kof99 => 0x002f_fff0,
            SmaKind::Garou => 0x002f_ffc0,
            SmaKind::Mslug3 => 0x002f_ffe4,
            SmaKind::Kof2000 => 0x002f_ffec,
        }
    }

    /// Program-region offset of the 0x200000 window for selector `sel`.
    pub(crate) fn bank_base(&self, sel: u16) -> usize {
        let sel = usize::from(sel);
        let (table, index) = match self.kind {
            SmaKind::Kof99 => (&KOF99_BANKS, bitswap(sel, &[5, 12, 10, 8, 6, 14])),
            SmaKind::Garou => (&GAROU_BANKS, bitswap(sel, &[12, 14, 6, 7, 9, 5])),
            SmaKind::Mslug3 => (&MSLUG3_BANKS, bitswap(sel, &[9, 3, 6, 15, 12, 14])),
            SmaKind::Kof2000 => (&KOF2000_BANKS, bitswap(sel, &[5, 10, 3, 7, 14, 15])),
        };
        0x10_0000 + table[index] as usize
    }

    /// Protection read at `word_address`, `None` when the ROM shows through.
    pub(crate) fn read(&self, word_address: u32) -> Option<u16> {
        if word_address == SMA_ID_ADDRESS {
            return Some(SMA_ID_WORD);
        }
        let random = match self.kind {
            SmaKind::Kof99 => matches!(word_address, 0x002f_fff8 | 0x002f_fffa),
            SmaKind::Garou => matches!(word_address, 0x002f_ffcc | 0x002f_fff0),
            SmaKind::Kof2000 => matches!(word_address, 0x002f_ffd8 | 0x002f_ffda),
            SmaKind::Mslug3 => false,
        };
        random.then(|| self.next_random())
    }

    fn next_random(&self) -> u16 {
        let old = self.rng.get();
        let newbit = ((old >> 2)
            ^ (old >> 3)
            ^ (old >> 5)
            ^ (old >> 6)
            ^ (old >> 7)
            ^ (old >> 11)
            ^ (old >> 12)
            ^ (old >> 15))
            & 1;
        self.rng.set((old << 1) | newbit);
        old
    }
}

/// Decrypts an SMA program region (68000 byte order) in place; regions
/// shorter than MAME's 0x900000 layout are left untouched.
pub(crate) fn sma_decrypt_68k(kind: SmaKind, bytes: &mut [u8]) {
    if bytes.len() < 0x90_0000 {
        return;
    }
    let mut words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect();
    let (data_order, fixed_source, fixed_order, bank_block, bank_order): (
        [u8; 16],
        usize,
        [u8; 19],
        usize,
        &[u8],
    ) = match kind {
        SmaKind::Kof99 => (
            [13, 7, 3, 0, 9, 4, 5, 6, 1, 12, 8, 14, 10, 11, 2, 15],
            0x70_0000,
            [
                18, 11, 6, 14, 17, 16, 5, 8, 10, 12, 0, 4, 3, 2, 7, 9, 15, 13, 1,
            ],
            0x800,
            &[6, 2, 4, 9, 8, 3, 1, 7, 0, 5],
        ),
        SmaKind::Garou => (
            [13, 12, 14, 10, 8, 2, 3, 1, 5, 9, 11, 4, 15, 0, 6, 7],
            0x71_0000,
            [
                18, 4, 5, 16, 14, 7, 9, 6, 13, 17, 15, 3, 1, 2, 12, 11, 8, 10, 0,
            ],
            0x8000,
            &[9, 4, 8, 3, 13, 6, 2, 7, 0, 12, 1, 11, 10, 5],
        ),
        SmaKind::Kof2000 => (
            [12, 8, 11, 3, 15, 14, 7, 0, 10, 13, 6, 5, 9, 2, 1, 4],
            0x73_a000,
            [
                18, 8, 4, 15, 13, 3, 14, 16, 2, 6, 17, 7, 12, 10, 0, 5, 11, 1, 9,
            ],
            0x800,
            &[4, 1, 3, 8, 6, 2, 7, 0, 9, 5],
        ),
        SmaKind::Mslug3 => (
            [4, 11, 14, 3, 1, 13, 0, 7, 2, 8, 12, 15, 10, 9, 5, 6],
            0x5d_0000,
            [
                18, 15, 2, 1, 13, 3, 0, 9, 6, 16, 4, 11, 5, 7, 12, 17, 14, 10, 8,
            ],
            0x1_0000,
            &[2, 11, 0, 14, 6, 4, 13, 8, 9, 3, 10, 7, 5, 12, 1],
        ),
    };
    let banked = 0x8_0000; // word index of region offset 0x100000
    for word in &mut words[banked..banked + 0x40_0000] {
        *word = bitswap(usize::from(*word), &data_order) as u16;
    }
    let unscramble_banks = |words: &mut [u16]| {
        let block = bank_block / 2;
        // kof99/kof2000 only scramble the start of the banked area.
        let span = match kind {
            SmaKind::Kof99 => 0x30_0000,
            SmaKind::Kof2000 => 0x31_d000,
            SmaKind::Garou | SmaKind::Mslug3 => 0x40_0000,
        };
        for start in (banked..banked + span).step_by(block) {
            let buffer = words[start..start + block].to_vec();
            for j in 0..block {
                words[start + j] = buffer[bitswap(j, bank_order)];
            }
        }
    };
    let relocate_fixed = |words: &mut [u16]| {
        for i in 0..0x6_0000 {
            words[i] = words[fixed_source / 2 + bitswap(i, &fixed_order)];
        }
    };
    if matches!(kind, SmaKind::Kof99 | SmaKind::Kof2000) {
        unscramble_banks(&mut words);
        relocate_fixed(&mut words);
    } else {
        relocate_fixed(&mut words);
        unscramble_banks(&mut words);
    }
    for (pair, word) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(words) {
        pair.copy_from_slice(&word.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sma_lfsr_and_id_word_match_mame() {
        let prot = SmaProtection::new(SmaKind::Kof99);
        assert_eq!(prot.read(SMA_ID_ADDRESS), Some(0x9a37));
        assert_eq!(prot.read(0x002f_fff8), Some(0x2345));
        // newbit for 0x2345 = b2^b3^b5^b6^b7^b11^b12^b15 = 1^0^0^1^0^0^0^0 = 0.
        assert_eq!(prot.read(0x002f_fffa), Some(0x468a));
        assert_eq!(prot.read(0x002f_fff0), None);
        assert_eq!(SmaProtection::new(SmaKind::Mslug3).read(0x002f_fff8), None);
    }

    #[test]
    fn sma_bank_selector_unscrambles_like_mame() {
        let prot = SmaProtection::new(SmaKind::Kof99);
        assert_eq!(prot.bank_base(0), 0x10_0000);
        // Selector bit 14 is result bit 0 -> table[1] = 0x100000.
        assert_eq!(prot.bank_base(1 << 14), 0x20_0000);
        assert_eq!(sma_kind("garou"), Some(SmaKind::Garou));
        assert_eq!(sma_kind("kof2000"), Some(SmaKind::Kof2000));
        assert_eq!(sma_kind("kof2001"), None);
    }
}
