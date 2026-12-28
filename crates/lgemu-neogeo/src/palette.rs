//! Raw MVS palette-RAM storage.
//!
//! This preserves only the palette words selected by the generic system latch.
//! It does not decode colors, apply shadow/highlight behavior, or produce a
//! renderer-facing color format.

use std::fmt;

/// Raw 16-bit palette words in one MVS palette bank.
pub const MVS_PALETTE_RAM_WORDS_PER_BANK: usize = 0x1000;
/// Number of raw palette banks selected by the generic Q7 latch level.
pub const MVS_PALETTE_RAM_BANKS: usize = 2;
/// Total raw 16-bit palette words retained by this foundation.
pub const MVS_PALETTE_RAM_WORDS: usize = MVS_PALETTE_RAM_WORDS_PER_BANK * MVS_PALETTE_RAM_BANKS;

/// Volatile raw MVS palette storage.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct NeoGeoMvsPaletteRam {
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::boxed::<_, _, MVS_PALETTE_RAM_WORDS>"
    )]
    words: Box<[u16]>,
}

impl Default for NeoGeoMvsPaletteRam {
    fn default() -> Self {
        Self {
            words: vec![0; MVS_PALETTE_RAM_WORDS].into_boxed_slice(),
        }
    }
}

impl fmt::Debug for NeoGeoMvsPaletteRam {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsPaletteRam")
            .field("banks", &MVS_PALETTE_RAM_BANKS)
            .field("words_per_bank", &MVS_PALETTE_RAM_WORDS_PER_BANK)
            .field("contents", &"<volatile raw palette words>")
            .finish()
    }
}

impl NeoGeoMvsPaletteRam {
    pub(crate) fn valid_state(&self) -> bool {
        self.words.len() == MVS_PALETTE_RAM_WORDS
    }

    /// Raw words of one bank, or `None` for a bank outside the RAM.
    pub(crate) fn bank_words(&self, bank: usize) -> Option<&[u16]> {
        let start = bank.checked_mul(MVS_PALETTE_RAM_WORDS_PER_BANK)?;
        self.words
            .get(start..start.checked_add(MVS_PALETTE_RAM_WORDS_PER_BANK)?)
    }

    /// Returns a bounded raw palette word. It does not imply an RGB value.
    pub fn word(&self, bank: usize, offset: usize) -> Option<u16> {
        let index = bank
            .checked_mul(MVS_PALETTE_RAM_WORDS_PER_BANK)?
            .checked_add(offset)?;
        self.words.get(index).copied()
    }

    pub(crate) fn read(&self, bank: usize, offset: usize) -> Option<u16> {
        self.word(bank, offset)
    }

    pub(crate) fn write(&mut self, bank: usize, offset: usize, value: u16) -> bool {
        let Some(index) = bank
            .checked_mul(MVS_PALETTE_RAM_WORDS_PER_BANK)
            .and_then(|base| base.checked_add(offset))
        else {
            return false;
        };
        let Some(word) = self.words.get_mut(index) else {
            return false;
        };
        *word = value;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bank_words_match_word_reads_and_reject_missing_banks() {
        let mut palette = NeoGeoMvsPaletteRam::default();
        assert!(palette.write(1, 0x0ff, 0x8123));
        assert!(palette.write(0, 0xfff, 0x7fff));
        for bank in 0..MVS_PALETTE_RAM_BANKS {
            let words = palette.bank_words(bank).expect("bank in range");
            assert_eq!(words.len(), MVS_PALETTE_RAM_WORDS_PER_BANK);
            for (offset, &word) in words.iter().enumerate() {
                assert_eq!(Some(word), palette.word(bank, offset));
            }
        }
        assert_eq!(palette.bank_words(MVS_PALETTE_RAM_BANKS), None);
        assert_eq!(palette.bank_words(usize::MAX), None);
    }
}
