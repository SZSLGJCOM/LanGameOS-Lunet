//! One-time CPS-2 graphics-region normalization.

use std::fmt;

pub const CPS2_GRAPHICS_BANK_BYTES: usize = 0x20_0000;
const GRAPHICS_WORD_BYTES: usize = 8;
const GRAPHICS_WORDS_PER_BANK: usize = CPS2_GRAPHICS_BANK_BYTES / GRAPHICS_WORD_BYTES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps2GraphicsNormalizationError {
    InvalidBankLayout {
        bank_bytes: usize,
        actual_bytes: usize,
    },
}

impl fmt::Display for Cps2GraphicsNormalizationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBankLayout {
                bank_bytes,
                actual_bytes,
            } => write!(
                formatter,
                "assembled CPS-2 graphics have {actual_bytes} bytes; expected a non-zero multiple of {bank_bytes} bytes"
            ),
        }
    }
}

impl std::error::Error for Cps2GraphicsNormalizationError {}

/// Owns graphics bytes after the CPS-2 2 MiB bank permutation has been applied exactly once.
///
/// Construction consumes the assembled region so callers cannot accidentally alternate between
/// physical and normalized addressing. One 2 MiB scratch allocation is reused across every bank;
/// normalization is linear in the graphics-region size and never occurs on the frame path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps2NormalizedGraphics {
    bytes: Vec<u8>,
}

impl Cps2NormalizedGraphics {
    pub fn from_assembled(mut bytes: Vec<u8>) -> Result<Self, Cps2GraphicsNormalizationError> {
        if bytes.is_empty() || !bytes.len().is_multiple_of(CPS2_GRAPHICS_BANK_BYTES) {
            return Err(Cps2GraphicsNormalizationError::InvalidBankLayout {
                bank_bytes: CPS2_GRAPHICS_BANK_BYTES,
                actual_bytes: bytes.len(),
            });
        }

        let mut scratch = vec![0; CPS2_GRAPHICS_BANK_BYTES];
        for bank in bytes.as_chunks_mut::<CPS2_GRAPHICS_BANK_BYTES>().0 {
            unshuffle_bank(bank, &mut scratch);
        }
        Ok(Self { bytes })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl AsRef<[u8]> for Cps2NormalizedGraphics {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

fn unshuffle_bank(bank: &mut [u8], scratch: &mut [u8]) {
    debug_assert_eq!(bank.len(), CPS2_GRAPHICS_BANK_BYTES);
    debug_assert_eq!(scratch.len(), CPS2_GRAPHICS_BANK_BYTES);
    scratch.copy_from_slice(bank);
    let half = GRAPHICS_WORDS_PER_BANK / 2;
    for output_word in 0..GRAPHICS_WORDS_PER_BANK {
        let source_word = if output_word < half {
            output_word * 2
        } else {
            (output_word - half) * 2 + 1
        };
        let source = source_word * GRAPHICS_WORD_BYTES;
        let destination = output_word * GRAPHICS_WORD_BYTES;
        bank[destination..destination + GRAPHICS_WORD_BYTES]
            .copy_from_slice(&scratch[source..source + GRAPHICS_WORD_BYTES]);
    }
}
