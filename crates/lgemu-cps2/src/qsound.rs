//! QSound DL-1425 high-level device model.
//!
//! The implementation is a safe Rust device model derived from the isolated
//! BSD-3-Clause `qsoundhle.cpp`/`qsoundhle.h` reference (copyright superctr,
//! Valley Bell) at the repository's pinned MAME snapshot. It never embeds or
//! derives the DL-1425 firmware.
//!
//! The device runs from one of two table sources ([`Cps2QSoundProgram`]):
//! a caller-owned firmware dump (pan law, ADPCM steps and Q1 FIR read from the
//! DSP ROM, as in MAME's HLE), or the firmware-free builtin tables in
//! `qsound/builtin.rs`. Register map, voice/ADPCM/echo engines and the
//! DSP state machine (including the Z80-visible ready cadence) are shared, so
//! the sound driver behaves identically; only the final mix differs.

mod builtin;
mod effects;

#[cfg(test)]
mod tests;

#[path = "qsound/state.rs"]
pub(crate) mod state;

use effects::{AdpcmVoice, Delay, Echo, Fir, PcmVoice};
use std::fmt::{self, Display, Formatter};
use std::sync::Arc;

pub const CPS2_QSOUND_DSP_REGION_BYTES: usize = 0x2000;
pub const CPS2_QSOUND_DSP_DUMP_BYTES: usize = 0x6000;
pub const CPS2_QSOUND_DSP_WORDS: usize = CPS2_QSOUND_DSP_REGION_BYTES / 2;
pub const CPS2_QSOUND_OUTPUT_CLOCK_HZ: u32 = 60_000_000;
pub const CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR: u32 = 2 * 1248;

const PCM_VOICE_COUNT: usize = 16;
const ADPCM_VOICE_COUNT: usize = 3;
const MIXED_VOICE_COUNT: usize = PCM_VOICE_COUNT + ADPCM_VOICE_COUNT;
const OUTPUT_CHANNELS: usize = 2;

const DATA_PAN_TABLE: u16 = 0x110;
const DATA_ADPCM_TABLE: u16 = 0x9dc;
const PAN_DRY_OFFSET: u16 = 0;
const PAN_WET_OFFSET: u16 = 98;
const PAN_CHANNEL_OFFSET: u16 = 196;
const FILTER_ENTRY_WORDS: u16 = 95;
const DELAY_BASE_MODE_1: u16 = 0x554;
const DELAY_BASE_MODE_2: u16 = 0x53c;

const STATE_BOOT: u16 = 0x000;
const STATE_INITIALIZE_MODE_1: u16 = 0x288;
const STATE_INITIALIZE_MODE_2: u16 = 0x61a;
const STATE_REFRESH_MODE_1: u16 = 0x039;
const STATE_REFRESH_MODE_2: u16 = 0x04f;
const STATE_NORMAL_MODE_1: u16 = 0x314;
const STATE_NORMAL_MODE_2: u16 = 0x6b2;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Cps2QSoundFirmwareError {
    InvalidLength { bytes: usize },
}

impl Display for Cps2QSoundFirmwareError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength { bytes } => write!(
                formatter,
                "QSound DL-1425 firmware must be a {CPS2_QSOUND_DSP_REGION_BYTES:#x}-byte device region or {CPS2_QSOUND_DSP_DUMP_BYTES:#x}-byte dump; received {bytes:#x} bytes"
            ),
        }
    }
}

impl std::error::Error for Cps2QSoundFirmwareError {}

/// Validated, caller-owned DL-1425 firmware words.
///
/// Debug output deliberately exposes no firmware bytes. MAME's device dump is
/// commonly stored as a 0x6000-byte file whose final 0x4000 bytes are ignored;
/// the normalized device region is the first 0x2000 bytes, interpreted as
/// little-endian 16-bit words.
#[derive(Clone)]
pub struct Cps2QSoundDspFirmware {
    words: Arc<[u16]>,
}

impl fmt::Debug for Cps2QSoundDspFirmware {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2QSoundDspFirmware")
            .field("device_region_bytes", &CPS2_QSOUND_DSP_REGION_BYTES)
            .finish_non_exhaustive()
    }
}

impl Cps2QSoundDspFirmware {
    pub fn from_dump_bytes(bytes: &[u8]) -> Result<Self, Cps2QSoundFirmwareError> {
        if !matches!(
            bytes.len(),
            CPS2_QSOUND_DSP_REGION_BYTES | CPS2_QSOUND_DSP_DUMP_BYTES
        ) {
            return Err(Cps2QSoundFirmwareError::InvalidLength { bytes: bytes.len() });
        }

        let words = bytes[..CPS2_QSOUND_DSP_REGION_BYTES]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        debug_assert_eq!(words.len(), CPS2_QSOUND_DSP_WORDS);
        Ok(Self {
            words: words.into(),
        })
    }

    fn read(&self, address: u16) -> u16 {
        self.words[usize::from(address & 0x0fff)]
    }

    pub(crate) fn shares_backing_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.words, &other.words)
    }
}

/// Table source driving the QSound device.
#[derive(Clone, Debug)]
pub enum Cps2QSoundProgram {
    /// Caller-owned DL-1425 dump: firmware pan law, ADPCM steps and Q1 FIR.
    Firmware(Cps2QSoundDspFirmware),
    /// Firmware-free builtin tables (sqrt pan law, no Q1 FIR).
    Builtin,
}

/// Diagnostic and identity label of a [`Cps2QSoundProgram`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Cps2QSoundMode {
    Firmware,
    Builtin,
}

impl Cps2QSoundMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Firmware => "firmware",
            Self::Builtin => "builtin",
        }
    }
}

/// Identity of the builtin tables. Bump the suffix whenever builtin output
/// changes so peers and save states from another revision are rejected.
const BUILTIN_PROGRAM_IDENTITY: &[u8] = b"langame.qsound.builtin-tables.v1";

impl From<Cps2QSoundDspFirmware> for Cps2QSoundProgram {
    fn from(firmware: Cps2QSoundDspFirmware) -> Self {
        Self::Firmware(firmware)
    }
}

impl Cps2QSoundProgram {
    pub const fn mode(&self) -> Cps2QSoundMode {
        match self {
            Self::Firmware(_) => Cps2QSoundMode::Firmware,
            Self::Builtin => Cps2QSoundMode::Builtin,
        }
    }

    /// SHA-256 binding the exact table source: the normalized firmware words,
    /// or the builtin table revision. Distinct modes never share an identity.
    pub fn identity_sha256(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        match self {
            Self::Firmware(firmware) => {
                for word in firmware.words.iter() {
                    digest.update(word.to_le_bytes());
                }
            }
            Self::Builtin => digest.update(BUILTIN_PROGRAM_IDENTITY),
        }
        digest.finalize().into()
    }

    fn shares_backing_with(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Firmware(current), Self::Firmware(checkpoint)) => {
                current.shares_backing_with(checkpoint)
            }
            (Self::Builtin, Self::Builtin) => true,
            _ => false,
        }
    }

    fn adpcm_step_multiplier(&self, step: i8) -> u16 {
        match self {
            Self::Firmware(firmware) => firmware.read(
                DATA_ADPCM_TABLE
                    .wrapping_add(8)
                    .wrapping_add_signed(i16::from(step)),
            ),
            Self::Builtin => builtin::adpcm_step_multiplier(step),
        }
    }
}

/// Safe, deterministic QSound HLE state.
///
/// One `render_sample` call advances one 24.038 kHz DSP output interval. The
/// caller owns synchronization to the Z80 and display clocks.
#[derive(Clone)]
pub struct Cps2QSoundHle {
    program: Cps2QSoundProgram,
    sample_rom: Arc<[u8]>,
    data_latch: u16,
    output: [i16; OUTPUT_CHANNELS],
    pcm: [PcmVoice; PCM_VOICE_COUNT],
    adpcm: [AdpcmVoice; ADPCM_VOICE_COUNT],
    pan: [u16; MIXED_VOICE_COUNT],
    voice_output: [i16; MIXED_VOICE_COUNT],
    echo: Echo,
    filter: [Fir; OUTPUT_CHANNELS],
    alternate_filter: [Fir; OUTPUT_CHANNELS],
    wet: [Delay; OUTPUT_CHANNELS],
    dry: [Delay; OUTPUT_CHANNELS],
    state: u16,
    next_state: u16,
    delay_update: u16,
    state_counter: u8,
    ready: bool,
}

impl fmt::Debug for Cps2QSoundHle {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2QSoundHle")
            .field("mode", &self.program.mode())
            .field("sample_rom_bytes", &self.sample_rom.len())
            .field("state", &self.state)
            .field("ready", &self.ready)
            .finish_non_exhaustive()
    }
}

impl Cps2QSoundHle {
    pub fn new(program: impl Into<Cps2QSoundProgram>, sample_rom: Arc<[u8]>) -> Self {
        Self {
            program: program.into(),
            sample_rom,
            data_latch: 0,
            output: [0; OUTPUT_CHANNELS],
            pcm: std::array::from_fn(|_| PcmVoice::default()),
            adpcm: std::array::from_fn(|_| AdpcmVoice::default()),
            pan: [0; MIXED_VOICE_COUNT],
            voice_output: [0; MIXED_VOICE_COUNT],
            echo: Echo::default(),
            filter: std::array::from_fn(|_| Fir::default()),
            alternate_filter: std::array::from_fn(|_| Fir::default()),
            wet: std::array::from_fn(|_| Delay::default()),
            dry: std::array::from_fn(|_| Delay::default()),
            state: STATE_BOOT,
            next_state: 0,
            delay_update: 0,
            state_counter: 0,
            ready: false,
        }
    }

    pub const fn ready(&self) -> bool {
        self.ready
    }

    pub const fn mode(&self) -> Cps2QSoundMode {
        self.program.mode()
    }

    pub fn program_identity_sha256(&self) -> [u8; 32] {
        self.program.identity_sha256()
    }

    pub(crate) fn shares_program_with(&self, other: &Self) -> bool {
        self.program.shares_backing_with(&other.program)
    }

    pub const fn output_clock_hz() -> (u32, u32) {
        (
            CPS2_QSOUND_OUTPUT_CLOCK_HZ,
            CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR,
        )
    }

    pub fn write_host_byte(&mut self, offset: u8, value: u8) {
        match offset {
            0 => self.data_latch = (self.data_latch & 0x00ff) | (u16::from(value) << 8),
            1 => self.data_latch = (self.data_latch & 0xff00) | u16::from(value),
            2 => self.write_register(value, self.data_latch),
            _ => {}
        }
    }

    pub fn write_register(&mut self, address: u8, value: u16) {
        self.write_mapped_register(address, value);
        self.ready = false;
    }

    pub fn render_sample(&mut self) -> [i16; OUTPUT_CHANNELS] {
        match self.state {
            STATE_INITIALIZE_MODE_1 | STATE_INITIALIZE_MODE_2 | STATE_BOOT => {
                self.initialize_state()
            }
            STATE_REFRESH_MODE_1 => self.refresh_mode_1(),
            STATE_REFRESH_MODE_2 => self.refresh_mode_2(),
            STATE_NORMAL_MODE_1 | STATE_NORMAL_MODE_2 => self.render_normal_state(),
            _ => self.initialize_state(),
        }
        self.output
    }

    pub fn render_samples(&mut self, output: &mut [[i16; OUTPUT_CHANNELS]]) {
        for sample in output {
            *sample = self.render_sample();
        }
    }

    fn initialize_state(&mut self) {
        if self.state_counter >= 2 {
            self.state_counter = 0;
            self.state = self.next_state;
            return;
        }
        if self.state_counter == 1 {
            self.state_counter = 2;
            return;
        }

        let mode_2 = self.state == STATE_INITIALIZE_MODE_2;
        self.pcm.fill(PcmVoice::default());
        self.adpcm.fill(AdpcmVoice::default());
        self.filter.fill(Fir::default());
        self.alternate_filter.fill(Fir::default());
        self.wet.fill(Delay::default());
        self.dry.fill(Delay::default());
        self.echo = Echo::default();
        self.pan.fill(DATA_PAN_TABLE + 0x10);
        self.voice_output.fill(0);
        for voice in &mut self.pcm {
            voice.bank = 0x8000;
        }
        for voice in &mut self.adpcm {
            voice.bank = 0x8000;
        }

        if mode_2 {
            self.wet[0].delay = 1;
            self.filter[0].table_position = 0x0f73;
            self.filter[1].table_position = 0x0fa4;
            self.alternate_filter[0].table_position = 0x0f73;
            self.alternate_filter[1].table_position = 0x0fa4;
            self.echo.end_position = DELAY_BASE_MODE_2 + 6;
            self.next_state = STATE_REFRESH_MODE_2;
        } else {
            self.dry[0].delay = 46;
            self.dry[1].delay = 48;
            self.filter[0].table_position = DATA_FILTER_TABLE_START + FILTER_ENTRY_WORDS;
            self.filter[1].table_position = DATA_FILTER_TABLE_START + FILTER_ENTRY_WORDS * 2;
            self.echo.end_position = DELAY_BASE_MODE_1 + 6;
            self.next_state = STATE_REFRESH_MODE_1;
        }
        for channel in 0..OUTPUT_CHANNELS {
            self.wet[channel].volume = 0x3fff;
            self.dry[channel].volume = 0x3fff;
        }
        self.delay_update = 1;
        self.ready = false;
        self.state_counter = 1;
    }

    fn refresh_mode_1(&mut self) {
        if let Cps2QSoundProgram::Firmware(firmware) = &self.program {
            for filter in &mut self.filter {
                filter.load_taps(95, |address| firmware.read(address));
            }
        }
        self.state = STATE_NORMAL_MODE_1;
        self.next_state = STATE_NORMAL_MODE_1;
    }

    fn refresh_mode_2(&mut self) {
        if let Cps2QSoundProgram::Firmware(firmware) = &self.program {
            for channel in 0..OUTPUT_CHANNELS {
                self.filter[channel].load_taps(45, |address| firmware.read(address));
                self.alternate_filter[channel].load_taps(44, |address| firmware.read(address));
            }
        }
        self.state = STATE_NORMAL_MODE_2;
        self.next_state = STATE_NORMAL_MODE_2;
    }

    fn render_normal_state(&mut self) {
        self.ready = true;
        let delay_base = if self.state == STATE_NORMAL_MODE_2 {
            DELAY_BASE_MODE_2
        } else {
            DELAY_BASE_MODE_1
        };
        self.echo
            .set_length(self.echo.end_position.wrapping_sub(delay_base) as i16);

        let sample_rom = SampleRom::new(&self.sample_rom);
        let mut echo_input = 0_i32;
        for index in 0..PCM_VOICE_COUNT {
            self.voice_output[index] = self.pcm[index].render(
                |bank, address| sample_rom.read(bank, address),
                &mut echo_input,
            );
        }

        let adpcm_index = usize::from(self.state_counter % 3);
        let nibble = self.state_counter / 3;
        let program = &self.program;
        self.voice_output[PCM_VOICE_COUNT + adpcm_index] = self.adpcm[adpcm_index].render(
            |bank, address| sample_rom.read(bank, address),
            |step| program.adpcm_step_multiplier(step),
            self.voice_output[PCM_VOICE_COUNT + adpcm_index],
            nibble,
        );

        let echo_output = self.echo.apply(echo_input);
        // Moving the program out for the mix lends the firmware tables without
        // an Arc round trip per output sample.
        match std::mem::replace(&mut self.program, Cps2QSoundProgram::Builtin) {
            Cps2QSoundProgram::Firmware(firmware) => {
                self.mix_firmware(&firmware, echo_output);
                self.program = Cps2QSoundProgram::Firmware(firmware);
            }
            Cps2QSoundProgram::Builtin => self.mix_builtin(echo_output),
        }
        self.delay_update = 0;

        self.state_counter += 1;
        if self.state_counter > 5 {
            self.state_counter = 0;
            self.state = self.next_state;
        }
    }

    /// Firmware path: firmware dry/wet pan tables, Q1 FIR and delay lines.
    fn mix_firmware(&mut self, firmware: &Cps2QSoundDspFirmware, echo_output: i16) {
        for channel in 0..OUTPUT_CHANNELS {
            let mut wet = if channel == 1 {
                i32::from(echo_output) << 14
            } else {
                0
            };
            let mut dry = if channel == 0 {
                i32::from(echo_output) << 14
            } else {
                0
            };
            for voice in 0..MIXED_VOICE_COUNT {
                let pan_index = self.pan[voice]
                    .wrapping_add(u16::try_from(channel).unwrap_or(0) * PAN_CHANNEL_OFFSET);
                let sample = i32::from(self.voice_output[voice]);
                let dry_gain =
                    i32::from(firmware.read(pan_index.wrapping_add(PAN_DRY_OFFSET)) as i16);
                let wet_gain =
                    i32::from(firmware.read(pan_index.wrapping_add(PAN_WET_OFFSET)) as i16);
                dry = dry.wrapping_sub(sample.wrapping_mul(dry_gain));
                wet = wet.wrapping_sub(sample.wrapping_mul(wet_gain));
            }
            dry = dry.clamp(-0x1fff_ffff, 0x1fff_ffff) << 2;
            wet = wet.clamp(-0x1fff_ffff, 0x1fff_ffff) << 2;
            wet = self.filter[channel].apply((wet >> 16) as i16);
            if self.state == STATE_NORMAL_MODE_2 {
                dry = self.alternate_filter[channel].apply((dry >> 16) as i16);
            }
            let mixed = self.wet[channel]
                .apply(wet)
                .wrapping_add(self.dry[channel].apply(dry));
            let rounded = mixed.wrapping_add(0x2000) & !0x3fff;
            self.output[channel] = (rounded >> 14).clamp(-0x7fff, 0x7fff) as i16;
            if self.delay_update != 0 {
                self.wet[channel].update_read_position();
                self.dry[channel].update_read_position();
            }
        }
    }

    /// Builtin path: constant-power pan of all 19 voices plus the echo return,
    /// with the DSP's round-to-nearest output stage. No Q1 FIR or delay lines.
    fn mix_builtin(&mut self, echo_output: i16) {
        for channel in 0..OUTPUT_CHANNELS {
            let mut mixed = i64::from(echo_output) << builtin::PAN_GAIN_SHIFT;
            for voice in 0..MIXED_VOICE_COUNT {
                mixed += i64::from(self.voice_output[voice])
                    * i64::from(builtin::pan_gain(self.pan[voice], channel));
            }
            let rounded = (mixed + (1 << (builtin::PAN_GAIN_SHIFT - 1))) >> builtin::PAN_GAIN_SHIFT;
            self.output[channel] = rounded.clamp(-0x7fff, 0x7fff) as i16;
        }
    }

    fn write_mapped_register(&mut self, address: u8, value: u16) {
        if address < 0x80 {
            let voice = usize::from(address >> 3);
            match address & 7 {
                0 => self.pcm[(voice + 1) % PCM_VOICE_COUNT].bank = value,
                1 => self.pcm[voice].address = value as i16,
                2 => self.pcm[voice].rate = value,
                3 => self.pcm[voice].phase = value,
                4 => self.pcm[voice].loop_length = value as i16,
                5 => self.pcm[voice].end_address = value as i16,
                6 => self.pcm[voice].volume = value as i16,
                _ => {}
            }
            return;
        }
        if (0x80..=0x8f).contains(&address) {
            self.pan[usize::from(address - 0x80)] = value;
            return;
        }
        if (0x90..=0x92).contains(&address) {
            self.pan[PCM_VOICE_COUNT + usize::from(address - 0x90)] = value;
            return;
        }
        if (0xba..=0xc9).contains(&address) {
            self.pcm[usize::from(address - 0xba)].echo = value as i16;
            return;
        }
        for channel in 0..ADPCM_VOICE_COUNT {
            let base = 0xca + (channel as u8 * 4);
            match address.wrapping_sub(base) {
                0 => self.adpcm[channel].start_address = value,
                1 => self.adpcm[channel].end_address = value,
                2 => self.adpcm[channel].bank = value,
                3 => self.adpcm[channel].volume = value as i16,
                _ => continue,
            }
            return;
        }
        if (0xd6..=0xd8).contains(&address) {
            self.adpcm[usize::from(address - 0xd6)].start_flag = value;
            return;
        }
        match address {
            0x93 => self.echo.feedback = value as i16,
            0xd9 => self.echo.end_position = value,
            0xda | 0xdc => self.filter[usize::from((address - 0xda) / 2)].table_position = value,
            0xdb | 0xdd => {
                self.alternate_filter[usize::from((address - 0xdb) / 2)].table_position = value
            }
            0xde | 0xe0 => self.wet[usize::from((address - 0xde) / 2)].delay = value as i16,
            0xdf | 0xe1 => self.dry[usize::from((address - 0xdf) / 2)].delay = value as i16,
            0xe2 => self.delay_update = value,
            0xe3 => self.next_state = value,
            0xe4 | 0xe6 => self.wet[usize::from((address - 0xe4) / 2)].volume = value as i16,
            0xe5 | 0xe7 => self.dry[usize::from((address - 0xe5) / 2)].volume = value as i16,
            _ => {}
        }
    }
}

const DATA_FILTER_TABLE_START: u16 = 0x0d53;

#[cfg(test)]
fn read_sample_byte(sample_rom: &[u8], bank: u16, address: i16) -> i16 {
    SampleRom::new(sample_rom).read(bank, address)
}

/// The sample ROM as the voices address it: mirrored up to the next power of
/// two of its size, which is computed once per output sample.
struct SampleRom<'rom> {
    bytes: &'rom [u8],
    mirror_mask: Option<usize>,
}

impl<'rom> SampleRom<'rom> {
    fn new(bytes: &'rom [u8]) -> Self {
        Self {
            bytes,
            mirror_mask: bytes
                .len()
                .checked_next_power_of_two()
                .map(|mapped_size| mapped_size - 1),
        }
    }

    fn read(&self, bank: u16, address: i16) -> i16 {
        const SAMPLE_ADDRESS_MASK: usize = 0x00ff_ffff;
        let byte_address = ((usize::from(bank & 0x7fff) << 16) | usize::from(address as u16))
            & SAMPLE_ADDRESS_MASK;
        let byte = self
            .mirror_mask
            .and_then(|mask| self.bytes.get(byte_address & mask))
            .copied()
            .unwrap_or(0);
        i16::from_be_bytes([byte, 0])
    }
}
