//! Bounded CPS-3 mainboard EEPROM proxy aperture.
//!
//! CPS-3 software accesses the mainboard 93C46 through a 32-bit proxy rather than through a
//! direct serial-pin model. This module intentionally represents only the observed proxy
//! transactions: a fixed persistent 128-byte backing store, a volatile read latch, and the
//! aperture's zero-read/discarded-write regions. It does not infer a serial EEPROM protocol,
//! erase timing, busy timing, or host persistence policy.

use std::fmt;

use lgemu_sh2::Sh2Endianness;

/// Base address of the observed CPS-3 mainboard EEPROM proxy aperture.
pub const CPS3_EEPROM_BASE_ADDRESS: u32 = 0x0500_1000;
/// Exclusive end address of the observed CPS-3 mainboard EEPROM proxy aperture.
pub const CPS3_EEPROM_END_EXCLUSIVE_ADDRESS: u32 = 0x0500_1204;
/// Number of persistent bytes exposed by the mainboard EEPROM proxy.
pub const CPS3_EEPROM_STORAGE_BYTE_LEN: usize = 0x80;

const CPS3_EEPROM_STORAGE_WRITE_OFFSET: u32 = 0x080;
const CPS3_EEPROM_STORAGE_WRITE_END_EXCLUSIVE_OFFSET: u32 = 0x100;
const CPS3_EEPROM_READ_SELECT_OFFSET: u32 = 0x100;
const CPS3_EEPROM_READ_SELECT_END_EXCLUSIVE_OFFSET: u32 = 0x180;
const CPS3_EEPROM_PREWRITE_OFFSET: u32 = 0x180;
const CPS3_EEPROM_PREWRITE_END_EXCLUSIVE_OFFSET: u32 = 0x200;
const CPS3_EEPROM_DATA_OFFSET: u32 = 0x200;
const CPS3_EEPROM_DATA_END_EXCLUSIVE_OFFSET: u32 = 0x204;

/// Persistent bytes suitable for caller-owned save-state or storage handling.
///
/// This value deliberately excludes the volatile read latch. The core neither opens files nor
/// selects a persistence namespace; a host must keep snapshots isolated by its own board and set
/// identity rules.
#[derive(Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3EepromStorage {
    bytes: [u8; CPS3_EEPROM_STORAGE_BYTE_LEN],
}

impl fmt::Debug for Cps3EepromStorage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3EepromStorage")
            .field("byte_len", &self.bytes.len())
            .field("contents", &"<redacted>")
            .finish()
    }
}

impl Default for Cps3EepromStorage {
    fn default() -> Self {
        Self {
            bytes: [0; CPS3_EEPROM_STORAGE_BYTE_LEN],
        }
    }
}

impl Cps3EepromStorage {
    /// Builds one fixed-size persistent EEPROM image from caller-owned bytes.
    pub const fn from_bytes(bytes: [u8; CPS3_EEPROM_STORAGE_BYTE_LEN]) -> Self {
        Self { bytes }
    }

    /// Returns the fixed-size persistent image without including volatile proxy state.
    pub const fn into_bytes(self) -> [u8; CPS3_EEPROM_STORAGE_BYTE_LEN] {
        self.bytes
    }

    /// Borrows the fixed-size persistent image without including volatile proxy state.
    pub const fn bytes(&self) -> &[u8; CPS3_EEPROM_STORAGE_BYTE_LEN] {
        &self.bytes
    }
}

#[derive(Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Eeprom {
    storage: Cps3EepromStorage,
    current_read: u16,
}

impl Cps3Eeprom {
    pub(crate) const fn storage(&self) -> Cps3EepromStorage {
        self.storage
    }

    /// Replaces only persistent backing bytes; a previously latched read remains volatile state.
    pub(crate) fn replace_storage(&mut self, storage: Cps3EepromStorage) {
        self.storage = storage;
    }

    pub(crate) fn read_u8(&mut self, address: u32) -> Option<u8> {
        let offset = aperture_offset(address, 1, 0)?;
        self.latch_if_selected(offset);
        Some(self.read_byte(offset))
    }

    pub(crate) fn read_u16(&mut self, address: u32, endianness: Sh2Endianness) -> Option<u16> {
        let offset = aperture_offset(address, 2, 1)?;
        self.latch_if_selected(offset);
        let bytes = [self.read_byte(offset), self.read_byte(offset + 1)];
        Some(match endianness {
            Sh2Endianness::Big => u16::from_be_bytes(bytes),
            Sh2Endianness::Little => u16::from_le_bytes(bytes),
        })
    }

    pub(crate) fn read_u32(&mut self, address: u32, endianness: Sh2Endianness) -> Option<u32> {
        let offset = aperture_offset(address, 4, 3)?;
        self.latch_if_selected(offset);
        let bytes = [
            self.read_byte(offset),
            self.read_byte(offset + 1),
            self.read_byte(offset + 2),
            self.read_byte(offset + 3),
        ];
        Some(match endianness {
            Sh2Endianness::Big => u32::from_be_bytes(bytes),
            Sh2Endianness::Little => u32::from_le_bytes(bytes),
        })
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        let Some(offset) = aperture_offset(address, 1, 0) else {
            return false;
        };
        self.write_storage_bytes(offset, &[value]);
        true
    }

    pub(crate) fn write_u16(
        &mut self,
        address: u32,
        value: u16,
        endianness: Sh2Endianness,
    ) -> bool {
        let Some(offset) = aperture_offset(address, 2, 1) else {
            return false;
        };
        let bytes = match endianness {
            Sh2Endianness::Big => value.to_be_bytes(),
            Sh2Endianness::Little => value.to_le_bytes(),
        };
        self.write_storage_bytes(offset, &bytes);
        true
    }

    pub(crate) fn write_u32(
        &mut self,
        address: u32,
        value: u32,
        endianness: Sh2Endianness,
    ) -> bool {
        let Some(offset) = aperture_offset(address, 4, 3) else {
            return false;
        };
        let bytes = match endianness {
            Sh2Endianness::Big => value.to_be_bytes(),
            Sh2Endianness::Little => value.to_le_bytes(),
        };
        self.write_storage_bytes(offset, &bytes);
        true
    }

    fn latch_if_selected(&mut self, offset: u32) {
        if !(CPS3_EEPROM_READ_SELECT_OFFSET..CPS3_EEPROM_READ_SELECT_END_EXCLUSIVE_OFFSET)
            .contains(&offset)
        {
            return;
        }

        let word_offset = (offset - CPS3_EEPROM_READ_SELECT_OFFSET) & !3;
        let storage_index = usize::try_from(word_offset).expect("EEPROM selection is bounded");
        let bytes = &self.storage.bytes[storage_index..storage_index + 4];
        let word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);

        // The MAME CPS-3 oracle tests only its highest byte lane. Consequently, an 8-bit read
        // from a word's first physical lane selects its high half, while every other byte lane
        // selects its low half. Aligned word accesses naturally select +0 or +2, and a longword
        // access selects the high half. This records that observable proxy behavior without
        // claiming an undocumented physical serial-bus protocol.
        self.current_read = if offset & 3 == 0 {
            (word >> 16) as u16
        } else {
            word as u16
        };
    }

    fn read_byte(&self, offset: u32) -> u8 {
        if !(CPS3_EEPROM_DATA_OFFSET..CPS3_EEPROM_DATA_END_EXCLUSIVE_OFFSET).contains(&offset) {
            return 0;
        }
        let index = usize::try_from(offset - CPS3_EEPROM_DATA_OFFSET)
            .expect("EEPROM data offset is bounded");
        [
            0,
            0,
            (self.current_read >> 8) as u8,
            self.current_read as u8,
        ][index]
    }

    fn write_storage_bytes(&mut self, offset: u32, bytes: &[u8]) {
        if (CPS3_EEPROM_PREWRITE_OFFSET..CPS3_EEPROM_PREWRITE_END_EXCLUSIVE_OFFSET)
            .contains(&offset)
        {
            return;
        }
        let Ok(byte_len) = u32::try_from(bytes.len()) else {
            return;
        };
        let Some(end) = offset.checked_add(byte_len) else {
            return;
        };
        if !(CPS3_EEPROM_STORAGE_WRITE_OFFSET..=CPS3_EEPROM_STORAGE_WRITE_END_EXCLUSIVE_OFFSET)
            .contains(&offset)
            || end > CPS3_EEPROM_STORAGE_WRITE_END_EXCLUSIVE_OFFSET
        {
            return;
        }

        let storage_index = usize::try_from(offset - CPS3_EEPROM_STORAGE_WRITE_OFFSET)
            .expect("EEPROM storage offset is bounded");
        self.storage.bytes[storage_index..storage_index + bytes.len()].copy_from_slice(bytes);
    }
}

fn aperture_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<u32> {
    if address & alignment_mask != 0 {
        return None;
    }
    let byte_len = u32::try_from(byte_len).ok()?;
    let end = address.checked_add(byte_len)?;
    if CPS3_EEPROM_BASE_ADDRESS <= address && end <= CPS3_EEPROM_END_EXCLUSIVE_ADDRESS {
        Some(address - CPS3_EEPROM_BASE_ADDRESS)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_writes_are_hidden_from_direct_reads_but_latched_by_the_proxy_selector() {
        let mut eeprom = Cps3Eeprom::default();
        assert!(eeprom.write_u32(
            CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_STORAGE_WRITE_OFFSET,
            0x1122_3344,
            Sh2Endianness::Big,
        ));
        assert_eq!(&eeprom.storage().bytes()[..4], &[0x11, 0x22, 0x33, 0x44]);
        assert_eq!(
            eeprom.read_u32(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_STORAGE_WRITE_OFFSET,
                Sh2Endianness::Big,
            ),
            Some(0)
        );

        assert_eq!(
            eeprom.read_u16(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_READ_SELECT_OFFSET,
                Sh2Endianness::Big,
            ),
            Some(0)
        );
        assert_eq!(
            eeprom.read_u16(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_DATA_OFFSET + 2,
                Sh2Endianness::Big,
            ),
            Some(0x1122)
        );

        assert_eq!(
            eeprom.read_u16(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_READ_SELECT_OFFSET + 2,
                Sh2Endianness::Big,
            ),
            Some(0)
        );
        assert_eq!(
            eeprom.read_u32(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_DATA_OFFSET,
                Sh2Endianness::Big,
            ),
            Some(0x0000_3344)
        );
    }

    #[test]
    fn byte_lane_selection_follows_the_observed_mame_proxy_behavior() {
        let mut eeprom = Cps3Eeprom::default();
        assert!(eeprom.write_u32(
            CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_STORAGE_WRITE_OFFSET,
            0x1122_3344,
            Sh2Endianness::Big,
        ));

        assert_eq!(
            eeprom.read_u8(CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_READ_SELECT_OFFSET),
            Some(0)
        );
        assert_eq!(
            eeprom.read_u16(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_DATA_OFFSET + 2,
                Sh2Endianness::Big,
            ),
            Some(0x1122)
        );

        for offset in 1..4 {
            assert_eq!(
                eeprom.read_u8(CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_READ_SELECT_OFFSET + offset,),
                Some(0)
            );
            assert_eq!(
                eeprom.read_u16(
                    CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_DATA_OFFSET + 2,
                    Sh2Endianness::Big,
                ),
                Some(0x3344)
            );
        }
    }

    #[test]
    fn writes_only_update_the_persistent_storage_window_and_snapshots_exclude_the_latch() {
        let mut eeprom = Cps3Eeprom::default();
        assert!(eeprom.write_u8(
            CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_STORAGE_WRITE_OFFSET,
            0x11
        ));
        assert!(eeprom.write_u8(
            CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_STORAGE_WRITE_OFFSET + 1,
            0x22
        ));
        assert!(eeprom.write_u16(
            CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_STORAGE_WRITE_OFFSET + 2,
            0x3344,
            Sh2Endianness::Big,
        ));
        let snapshot = eeprom.storage();
        assert_eq!(&snapshot.bytes()[..4], &[0x11, 0x22, 0x33, 0x44]);

        assert_eq!(
            eeprom.read_u32(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_READ_SELECT_OFFSET,
                Sh2Endianness::Big,
            ),
            Some(0)
        );
        assert!(eeprom.write_u32(
            CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_PREWRITE_OFFSET,
            u32::MAX,
            Sh2Endianness::Big,
        ));
        assert!(eeprom.write_u8(CPS3_EEPROM_BASE_ADDRESS + 0x20, 0xaa));
        assert_eq!(eeprom.storage(), snapshot);

        eeprom.replace_storage(Cps3EepromStorage::from_bytes(
            [0x55; CPS3_EEPROM_STORAGE_BYTE_LEN],
        ));
        assert_eq!(
            eeprom.storage().bytes(),
            &[0x55; CPS3_EEPROM_STORAGE_BYTE_LEN]
        );
        assert_eq!(
            eeprom.read_u16(
                CPS3_EEPROM_BASE_ADDRESS + CPS3_EEPROM_DATA_OFFSET + 2,
                Sh2Endianness::Big,
            ),
            Some(0x1122),
            "replacing persistent bytes does not invent a volatile-latch reset"
        );
    }

    #[test]
    fn aperture_boundaries_are_full_transaction_boundaries() {
        let mut eeprom = Cps3Eeprom::default();
        assert_eq!(eeprom.read_u8(CPS3_EEPROM_BASE_ADDRESS - 1), None);
        assert_eq!(eeprom.read_u8(CPS3_EEPROM_END_EXCLUSIVE_ADDRESS), None);
        assert_eq!(
            eeprom.read_u16(CPS3_EEPROM_END_EXCLUSIVE_ADDRESS - 1, Sh2Endianness::Big),
            None
        );
        assert_eq!(
            eeprom.read_u32(CPS3_EEPROM_END_EXCLUSIVE_ADDRESS - 4, Sh2Endianness::Big),
            Some(0)
        );
        assert!(!eeprom.write_u8(CPS3_EEPROM_END_EXCLUSIVE_ADDRESS, 0));
        assert!(!eeprom.write_u16(CPS3_EEPROM_END_EXCLUSIVE_ADDRESS - 1, 0, Sh2Endianness::Big,));
    }

    #[test]
    fn storage_debug_reports_shape_without_exposing_persistent_bytes() {
        let storage = Cps3EepromStorage::from_bytes([0x5a; CPS3_EEPROM_STORAGE_BYTE_LEN]);
        let debug = format!("{storage:?}");

        assert!(debug.contains("byte_len: 128"));
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("90, 90"));
    }
}
