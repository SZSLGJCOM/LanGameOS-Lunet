//! Register-visible CPS-3 sound state.
//!
//! The device retains the sixteen eight-register voices, the key register, and the key-on
//! position/fraction reset. It does not invent a mixer clock or consume graphics media.

use lgemu_sh2::Sh2Endianness;

pub const CPS3_SOUND_BASE_ADDRESS: u32 = 0x040e_0000;
pub const CPS3_SOUND_END_EXCLUSIVE_ADDRESS: u32 = 0x040e_0300;
pub const CPS3_SOUND_KEY_ADDRESS: u32 = 0x040e_0200;
pub const CPS3_SOUND_KEY_END_EXCLUSIVE_ADDRESS: u32 = 0x040e_0204;
pub const CPS3_SOUND_VOICE_COUNT: usize = 16;
pub const CPS3_SOUND_VOICE_REGISTER_COUNT: usize = 8;

const CPS3_SOUND_VOICE_END_EXCLUSIVE_ADDRESS: u32 = CPS3_SOUND_KEY_ADDRESS;
const CPS3_SOUND_VOICE_BYTE_LEN: usize = CPS3_SOUND_VOICE_REGISTER_COUNT * 4;

/// Width of one access to a mapped but unknown CPS-3 sound offset.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Cps3SoundAccessWidth {
    Byte,
    Word,
    Long,
}

/// Last bounded access record for a mapped but unknown CPS-3 sound offset.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3UnknownSoundAccess {
    address: u32,
    width: Cps3SoundAccessWidth,
}

impl Cps3UnknownSoundAccess {
    pub const fn address(self) -> u32 {
        self.address
    }

    pub const fn width(self) -> Cps3SoundAccessWidth {
        self.width
    }
}

/// Register and playback-cursor checkpoint for one CPS-3 sound voice.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3SoundVoiceState {
    registers: [u32; CPS3_SOUND_VOICE_REGISTER_COUNT],
    position: u32,
    fraction: u32,
}

impl Cps3SoundVoiceState {
    pub const fn registers(self) -> [u32; CPS3_SOUND_VOICE_REGISTER_COUNT] {
        self.registers
    }

    pub const fn register(self, index: usize) -> Option<u32> {
        if index < CPS3_SOUND_VOICE_REGISTER_COUNT {
            Some(self.registers[index])
        } else {
            None
        }
    }

    pub const fn position(self) -> u32 {
        self.position
    }

    pub const fn fraction(self) -> u32 {
        self.fraction
    }
}

/// Register-visible sound checkpoint plus bounded unknown-offset diagnostics.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3SoundState {
    voices: [Cps3SoundVoiceState; CPS3_SOUND_VOICE_COUNT],
    key: u16,
    unknown_read_count: u32,
    unknown_write_count: u32,
    last_unknown_read: Option<Cps3UnknownSoundAccess>,
    last_unknown_write: Option<Cps3UnknownSoundAccess>,
}

impl Cps3SoundState {
    pub const fn voices(self) -> [Cps3SoundVoiceState; CPS3_SOUND_VOICE_COUNT] {
        self.voices
    }

    pub const fn voice(self, index: usize) -> Option<Cps3SoundVoiceState> {
        if index < CPS3_SOUND_VOICE_COUNT {
            Some(self.voices[index])
        } else {
            None
        }
    }

    pub const fn key(self) -> u16 {
        self.key
    }

    pub const fn unknown_read_count(self) -> u32 {
        self.unknown_read_count
    }

    pub const fn unknown_write_count(self) -> u32 {
        self.unknown_write_count
    }

    pub const fn last_unknown_read(self) -> Option<Cps3UnknownSoundAccess> {
        self.last_unknown_read
    }

    pub const fn last_unknown_write(self) -> Option<Cps3UnknownSoundAccess> {
        self.last_unknown_write
    }
}

#[derive(Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sound {
    state: Cps3SoundState,
}

impl Cps3Sound {
    pub(crate) const fn state(&self) -> Cps3SoundState {
        self.state
    }

    pub(crate) fn read_u8(&mut self, address: u32) -> Option<u8> {
        let offset = sound_offset(address, 1, 0)?;
        if let Some(value) = self.known_byte(offset) {
            return Some(value);
        }
        self.record_unknown_read(address, Cps3SoundAccessWidth::Byte);
        Some(0)
    }

    pub(crate) fn read_u16(&mut self, address: u32, endianness: Sh2Endianness) -> Option<u16> {
        let offset = sound_offset(address, 2, 1)?;
        let Some(first) = self.known_byte(offset) else {
            self.record_unknown_read(address, Cps3SoundAccessWidth::Word);
            return Some(0);
        };
        let second = self
            .known_byte(offset + 1)
            .expect("aligned known sound word stays within one register");
        Some(decode_u16([first, second], endianness))
    }

    pub(crate) fn read_u32(&mut self, address: u32, endianness: Sh2Endianness) -> Option<u32> {
        let offset = sound_offset(address, 4, 3)?;
        let Some(first) = self.known_byte(offset) else {
            self.record_unknown_read(address, Cps3SoundAccessWidth::Long);
            return Some(0);
        };
        let bytes = [
            first,
            self.known_byte(offset + 1)
                .expect("aligned known sound longword stays within one register"),
            self.known_byte(offset + 2)
                .expect("aligned known sound longword stays within one register"),
            self.known_byte(offset + 3)
                .expect("aligned known sound longword stays within one register"),
        ];
        Some(decode_u32(bytes, endianness))
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        self.write_transaction(address, &[value], 0, Cps3SoundAccessWidth::Byte)
    }

    pub(crate) fn write_u16(&mut self, address: u32, bytes: [u8; 2]) -> bool {
        self.write_transaction(address, &bytes, 1, Cps3SoundAccessWidth::Word)
    }

    pub(crate) fn write_u32(&mut self, address: u32, bytes: [u8; 4]) -> bool {
        self.write_transaction(address, &bytes, 3, Cps3SoundAccessWidth::Long)
    }

    fn known_byte(&self, offset: usize) -> Option<u8> {
        if offset < (CPS3_SOUND_VOICE_END_EXCLUSIVE_ADDRESS - CPS3_SOUND_BASE_ADDRESS) as usize {
            let voice = offset / CPS3_SOUND_VOICE_BYTE_LEN;
            let voice_offset = offset % CPS3_SOUND_VOICE_BYTE_LEN;
            let register = voice_offset / 4;
            let lane = voice_offset % 4;
            return Some(self.state.voices[voice].registers[register].to_be_bytes()[lane]);
        }
        let key_offset =
            offset.checked_sub((CPS3_SOUND_KEY_ADDRESS - CPS3_SOUND_BASE_ADDRESS) as usize)?;
        if key_offset < 4 {
            return Some((u32::from(self.state.key) << 16).to_be_bytes()[key_offset]);
        }
        None
    }

    fn write_transaction(
        &mut self,
        address: u32,
        bytes: &[u8],
        alignment_mask: u32,
        width: Cps3SoundAccessWidth,
    ) -> bool {
        let Some(offset) = sound_offset(address, bytes.len(), alignment_mask) else {
            return false;
        };
        if offset < (CPS3_SOUND_VOICE_END_EXCLUSIVE_ADDRESS - CPS3_SOUND_BASE_ADDRESS) as usize {
            let voice = offset / CPS3_SOUND_VOICE_BYTE_LEN;
            let voice_offset = offset % CPS3_SOUND_VOICE_BYTE_LEN;
            let register = voice_offset / 4;
            let lane = voice_offset % 4;
            let retained = &mut self.state.voices[voice].registers[register];
            let mut retained_bytes = retained.to_be_bytes();
            retained_bytes[lane..lane + bytes.len()].copy_from_slice(bytes);
            *retained = u32::from_be_bytes(retained_bytes);
            return true;
        }

        let key_base_offset = (CPS3_SOUND_KEY_ADDRESS - CPS3_SOUND_BASE_ADDRESS) as usize;
        if (key_base_offset..key_base_offset + 4).contains(&offset) {
            let key_lane = offset - key_base_offset;
            let mut retained = (u32::from(self.state.key) << 16).to_be_bytes();
            retained[key_lane..key_lane + bytes.len()].copy_from_slice(bytes);
            self.set_key((u32::from_be_bytes(retained) >> 16) as u16);
            return true;
        }

        self.record_unknown_write(address, width);
        true
    }

    /// Stores the research mixer's advanced playback cursors back into the device.
    ///
    /// Like MAME's `cps3_voice::pos/frac`, the device owns one cursor per voice: the key-on
    /// write resets it at write time, so a voice keyed off and on again within one host frame
    /// restarts its new sample instead of resuming the previous note's position.
    pub(crate) fn store_voice_cursors(&mut self, cursors: [(u32, u32); CPS3_SOUND_VOICE_COUNT]) {
        for (state, (position, fraction)) in self.state.voices.iter_mut().zip(cursors) {
            state.position = position;
            state.fraction = fraction;
        }
    }

    fn set_key(&mut self, key: u16) {
        let rising = key & !self.state.key;
        for (voice, state) in self.state.voices.iter_mut().enumerate() {
            if rising & (1_u16 << voice) != 0 {
                state.position = 0;
                state.fraction = 0;
            }
        }
        self.state.key = key;
    }

    fn record_unknown_read(&mut self, address: u32, width: Cps3SoundAccessWidth) {
        self.state.unknown_read_count = self.state.unknown_read_count.saturating_add(1);
        self.state.last_unknown_read = Some(Cps3UnknownSoundAccess { address, width });
    }

    fn record_unknown_write(&mut self, address: u32, width: Cps3SoundAccessWidth) {
        self.state.unknown_write_count = self.state.unknown_write_count.saturating_add(1);
        self.state.last_unknown_write = Some(Cps3UnknownSoundAccess { address, width });
    }
}

fn sound_offset(address: u32, byte_len: usize, alignment_mask: u32) -> Option<usize> {
    if address & alignment_mask != 0 {
        return None;
    }
    let byte_len = u32::try_from(byte_len).ok()?;
    let end = address.checked_add(byte_len)?;
    if address < CPS3_SOUND_BASE_ADDRESS || end > CPS3_SOUND_END_EXCLUSIVE_ADDRESS {
        return None;
    }
    usize::try_from(address - CPS3_SOUND_BASE_ADDRESS).ok()
}

fn decode_u16(bytes: [u8; 2], endianness: Sh2Endianness) -> u16 {
    match endianness {
        Sh2Endianness::Big => u16::from_be_bytes(bytes),
        Sh2Endianness::Little => u16::from_le_bytes(bytes),
    }
}

fn decode_u32(bytes: [u8; 4], endianness: Sh2Endianness) -> u32 {
    match endianness {
        Sh2Endianness::Big => u32::from_be_bytes(bytes),
        Sh2Endianness::Little => u32::from_le_bytes(bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_registers_merge_exact_big_endian_byte_word_and_longword_lanes() {
        let mut sound = Cps3Sound::default();
        let register = CPS3_SOUND_BASE_ADDRESS + 4;

        assert!(sound.write_u32(register, 0x1122_3344_u32.to_be_bytes()));
        assert!(sound.write_u8(register + 1, 0xaa));
        assert!(sound.write_u16(register + 2, 0xbbcc_u16.to_be_bytes()));
        assert_eq!(
            sound.read_u32(register, Sh2Endianness::Big),
            Some(0x11aa_bbcc)
        );
        assert_eq!(
            sound.read_u16(register + 2, Sh2Endianness::Big),
            Some(0xbbcc)
        );
        assert_eq!(sound.read_u8(register + 1), Some(0xaa));
        assert_eq!(
            sound.state().voice(0).and_then(|voice| voice.register(1)),
            Some(0x11aa_bbcc)
        );
    }

    #[test]
    fn key_lanes_reset_position_and_fraction_only_on_off_to_on_transitions() {
        let mut sound = Cps3Sound::default();
        sound.state.voices[3].position = 7;
        sound.state.voices[3].fraction = 11;

        assert!(sound.write_u16(CPS3_SOUND_KEY_ADDRESS, 0x0008_u16.to_be_bytes()));
        assert_eq!(sound.state().key(), 8);
        assert_eq!(
            sound.state().voice(3).map(|voice| voice.position()),
            Some(0)
        );
        assert_eq!(
            sound.state().voice(3).map(|voice| voice.fraction()),
            Some(0)
        );

        sound.state.voices[3].position = 13;
        sound.state.voices[3].fraction = 17;
        assert!(sound.write_u32(CPS3_SOUND_KEY_ADDRESS, 0x0008_ffff_u32.to_be_bytes()));
        assert_eq!(
            sound.state().voice(3).map(|voice| voice.position()),
            Some(13)
        );
        assert_eq!(
            sound.state().voice(3).map(|voice| voice.fraction()),
            Some(17)
        );

        assert!(sound.write_u8(CPS3_SOUND_KEY_ADDRESS + 1, 0));
        assert_eq!(sound.state().key(), 0);
        assert!(sound.write_u8(CPS3_SOUND_KEY_ADDRESS + 1, 8));
        assert_eq!(
            sound.state().voice(3).map(|voice| voice.position()),
            Some(0)
        );
        assert_eq!(
            sound.state().voice(3).map(|voice| voice.fraction()),
            Some(0)
        );
        assert_eq!(
            sound.read_u32(CPS3_SOUND_KEY_ADDRESS, Sh2Endianness::Big),
            Some(0x0008_0000)
        );
    }

    #[test]
    fn unknown_mapped_offsets_return_zero_discard_writes_and_bound_diagnostics() {
        let mut sound = Cps3Sound::default();
        let unknown = CPS3_SOUND_BASE_ADDRESS + 0x210;

        assert_eq!(sound.read_u8(unknown), Some(0));
        assert_eq!(sound.read_u16(unknown, Sh2Endianness::Big), Some(0));
        assert_eq!(sound.read_u32(unknown, Sh2Endianness::Big), Some(0));
        assert!(sound.write_u8(unknown, 0x12));
        assert!(sound.write_u16(unknown, 0x3456_u16.to_be_bytes()));
        assert!(sound.write_u32(unknown, 0x789a_bcde_u32.to_be_bytes()));

        let state = sound.state();
        assert_eq!(state.unknown_read_count(), 3);
        assert_eq!(state.unknown_write_count(), 3);
        assert_eq!(
            state.last_unknown_read().map(|access| access.width()),
            Some(Cps3SoundAccessWidth::Long)
        );
        assert_eq!(
            state.last_unknown_write().map(|access| access.width()),
            Some(Cps3SoundAccessWidth::Long)
        );
        assert_eq!(sound.read_u8(CPS3_SOUND_END_EXCLUSIVE_ADDRESS), None);
        assert!(!sound.write_u8(CPS3_SOUND_END_EXCLUSIVE_ADDRESS, 0));
        assert_eq!(sound.read_u16(unknown + 1, Sh2Endianness::Big), None);
        assert!(!sound.write_u32(unknown + 2, [0; 4]));
    }
}
