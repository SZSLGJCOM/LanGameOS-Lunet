//! Fixed CPS-3 executable cache-RAM staging segment.
//!
//! This is the board-visible 1 KiB RAM window, not a model of the SH7604 on-chip cache. Normal
//! CPU data accesses retain the raw bytes written by the guest. Instruction fetches use a second
//! view whose affected big-endian dword is refreshed through the caller-supplied CPS-3 security
//! key after every raw-byte write.

use crate::security::Cps3SecurityKey;

/// First address in the CPS-3 executable cache-RAM staging segment.
pub const CPS3_CACHE_RAM_BASE_ADDRESS: u32 = 0xc000_0000;
/// Exact byte length of the CPS-3 executable cache-RAM staging segment.
pub const CPS3_CACHE_RAM_BYTE_LEN: usize = 0x400;

pub(crate) const CPS3_CACHE_RAM_END_EXCLUSIVE: u32 = 0xc000_0400;

/// Explicit key material used to derive the cache-RAM instruction-fetch view.
///
/// This is intentionally separate from installed media: a board owner must provide the key
/// through an explicit CPS-3 security profile or opt in directly on prepared program views.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cps3CacheRamOpcodeTransform {
    key: Cps3SecurityKey,
}

impl Cps3CacheRamOpcodeTransform {
    pub(crate) const fn new(key: Cps3SecurityKey) -> Self {
        Self { key }
    }

    fn opcode_dword(self, address: u32, raw_dword: u32) -> u32 {
        raw_dword ^ self.key.mask_for_aligned_dword(address)
    }
}

/// Mutable raw cache-RAM bytes paired with their instruction-fetch view.
#[derive(Debug, Clone)]
pub(crate) struct Cps3CacheRam {
    raw: [u8; CPS3_CACHE_RAM_BYTE_LEN],
    opcode: [u8; CPS3_CACHE_RAM_BYTE_LEN],
    transform: Cps3CacheRamOpcodeTransform,
}

impl Cps3CacheRam {
    pub(crate) fn capture_state(&self) -> Cps3CacheRamState {
        Cps3CacheRamState {
            raw: self.raw,
            opcode: self.opcode,
        }
    }

    pub(crate) fn restore_state(
        &mut self,
        state: Cps3CacheRamState,
    ) -> Result<(), crate::Cps3StateError> {
        for offset in (0..CPS3_CACHE_RAM_BYTE_LEN).step_by(4) {
            let raw = u32::from_be_bytes([
                state.raw[offset],
                state.raw[offset + 1],
                state.raw[offset + 2],
                state.raw[offset + 3],
            ]);
            let opcode = u32::from_be_bytes([
                state.opcode[offset],
                state.opcode[offset + 1],
                state.opcode[offset + 2],
                state.opcode[offset + 3],
            ]);
            // Unwritten reset cells retain zero in both views; writes refresh complete dwords.
            crate::state::require(
                (raw == 0 && opcode == 0)
                    || opcode
                        == self
                            .transform
                            .opcode_dword(CPS3_CACHE_RAM_BASE_ADDRESS + offset as u32, raw),
                "cache RAM opcode transform",
            )?;
        }
        self.raw = state.raw;
        self.opcode = state.opcode;
        Ok(())
    }

    pub(crate) const fn new(transform: Cps3CacheRamOpcodeTransform) -> Self {
        Self {
            raw: [0; CPS3_CACHE_RAM_BYTE_LEN],
            opcode: [0; CPS3_CACHE_RAM_BYTE_LEN],
            transform,
        }
    }

    pub(crate) fn contains_instruction(&self, address: u32) -> bool {
        (CPS3_CACHE_RAM_BASE_ADDRESS..CPS3_CACHE_RAM_END_EXCLUSIVE - 1).contains(&address)
    }

    pub(crate) fn read_data_u8(&self, address: u32) -> Option<u8> {
        self.offset_of(address)
            .and_then(|offset| self.raw.get(offset).copied())
    }

    pub(crate) fn fetch_opcode_u8(&self, address: u32) -> Option<u8> {
        self.offset_of(address)
            .and_then(|offset| self.opcode.get(offset).copied())
    }

    /// Writes one raw cache-RAM byte and refreshes that containing dword's opcode view.
    pub(crate) fn write_data_u8(&mut self, address: u32, value: u8) -> bool {
        let Some(offset) = self.offset_of(address) else {
            return false;
        };
        let Some(raw_byte) = self.raw.get_mut(offset) else {
            return false;
        };
        *raw_byte = value;
        self.refresh_opcode_dword(address & !3);
        true
    }

    fn offset_of(&self, address: u32) -> Option<usize> {
        if !(CPS3_CACHE_RAM_BASE_ADDRESS..CPS3_CACHE_RAM_END_EXCLUSIVE).contains(&address) {
            return None;
        }
        usize::try_from(address - CPS3_CACHE_RAM_BASE_ADDRESS).ok()
    }

    fn refresh_opcode_dword(&mut self, dword_address: u32) {
        let Some(offset) = self.offset_of(dword_address) else {
            return;
        };
        let Some(end) = offset.checked_add(4) else {
            return;
        };
        let Some(raw_dword) = self
            .raw
            .get(offset..end)
            .and_then(|bytes| bytes.try_into().ok().map(u32::from_be_bytes))
        else {
            return;
        };
        let opcode_dword = self.transform.opcode_dword(dword_address, raw_dword);
        let Some(opcode_bytes) = self.opcode.get_mut(offset..end) else {
            return;
        };
        opcode_bytes.copy_from_slice(&opcode_dword.to_be_bytes());
    }
}

#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3CacheRamState {
    raw: [u8; CPS3_CACHE_RAM_BYTE_LEN],
    opcode: [u8; CPS3_CACHE_RAM_BYTE_LEN],
}
