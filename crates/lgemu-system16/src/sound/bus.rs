//! Z80 memory and port maps of the System 16A/16B sound board (MAME
//! `segas16a.cpp` / `segas16b.cpp` `sound_map` and `sound_portmap`).
//!
//! YM2151 register writes go through the stereo frame renderer, so
//! each lands at the output sample the Z80 has reached in the frame.

use super::{SYSTEM16_AUDIO_SAMPLE_RATE, SYSTEM16_YM2151_CLOCK_HZ, SYSTEM16B_UPD7759_CLOCK_HZ};
use crate::media::{System16BoardFamily, System16ProductMedia, System16SoundBanking};
use crate::n7751::N7751Voice;
use lgemu_upd7759::Upd7759;
use lgemu_ym2151::{Ym2151, Ym2151StereoFrameRenderer};
use lgemu_z80::Z80Bus;
use std::convert::Infallible;
use std::sync::Arc;

/// MAME `ym2151_device` `port_write_handler`: a register 0x1B write drives CT2/CT1 (bits 7-6).
const YM2151_CT_REGISTER: u8 = 0x1b;
const SOUND_PROGRAM_END: u16 = 0x7fff;
const SOUND_BANK_START: u16 = 0x8000;
const SOUND_BANK_END: u16 = 0xdfff;
const SOUND_LATCH_ADDRESS: u16 = 0xe800;
const SOUND_RAM_START: u16 = 0xf800;
const SOUND_RAM_BYTES: usize = 0x800;
/// First sample-ROM byte in the MAME `soundcpu` region.
pub(super) const SOUND_SAMPLE_BASE: usize = 0x1_0000;
/// The Z80 IRQ sources on these boards place nothing on the data bus.
pub(super) const OPEN_BUS: u8 = 0xff;

/// The Z80's view of the board: ROM and RAM, the sound latch, the YM2151
/// and the voice chip (16B uPD7759 or 16A N7751).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct System16SoundBus {
    family: System16BoardFamily,
    banking: System16SoundBanking,
    #[serde(skip)]
    pub(super) rom: Arc<[u8]>,
    #[serde(with = "super::state::ram")]
    pub(super) ram: Box<[u8; SOUND_RAM_BYTES]>,
    /// Region offset mapped at 0x8000 (MAME `soundbank`, reset to 0x10000).
    pub(super) bank_base: usize,
    pub(super) latch: u8,
    pub(super) latch_pending: bool,
    pub(super) latch_reads: u64,
    /// Any latch read since the board last collected it (16A PPI `ACK`).
    pub(super) latch_read: bool,
    pub(super) ym: Ym2151,
    ym_address: u8,
    pub(super) ym_register_writes: u64,
    /// This frame's YM2151 output; the board moves its write position to
    /// the Z80's place in the frame before every Z80 step.
    pub(super) ym_frame: Ym2151StereoFrameRenderer,
    /// Last write to the 16B port 0x40 control/bank register.
    pub(super) upd7759_control: u8,
    pub(super) upd7759: Upd7759,
    /// System 16A voice board.
    pub(super) n7751: Option<N7751Voice>,
}

impl System16SoundBus {
    pub(super) fn new(media: &System16ProductMedia) -> Self {
        Self {
            family: media.family,
            banking: media.sound_banking,
            rom: Arc::from(media.sound_rom.as_slice()),
            ram: Box::new([0; SOUND_RAM_BYTES]),
            bank_base: SOUND_SAMPLE_BASE,
            latch: 0,
            latch_pending: false,
            latch_reads: 0,
            latch_read: false,
            ym: Ym2151::with_clock(SYSTEM16_AUDIO_SAMPLE_RATE, SYSTEM16_YM2151_CLOCK_HZ),
            ym_address: 0,
            ym_register_writes: 0,
            ym_frame: Ym2151StereoFrameRenderer::default(),
            upd7759_control: 0,
            upd7759: Upd7759::with_clock(SYSTEM16_AUDIO_SAMPLE_RATE, SYSTEM16B_UPD7759_CLOCK_HZ),
            // MAME `system16a_no7751` sets (e.g. `fantzone`) have no N7751 board.
            n7751: (media.family == System16BoardFamily::System16A
                && !media.n7751_program.is_empty())
            .then(|| {
                N7751Voice::new(
                    &media.n7751_program,
                    &media.n7751_data,
                    SYSTEM16_AUDIO_SAMPLE_RATE,
                )
            }),
        }
    }

    /// 16B: the mapper `PBF` output drives the Z80 IRQ line until `pread` clears it.
    pub(super) fn irq_asserted(&self) -> bool {
        self.family == System16BoardFamily::System16B && self.latch_pending
    }

    /// MAME 16A `sound_data_r` (asserts the PPI `ACK`, collected by the probe
    /// through [`System16SoundBoard::take_latch_acknowledge`]) and 16B mapper
    /// `pread` (clears `PBF`).
    fn read_latch(&mut self) -> u8 {
        self.latch_read = true;
        if self.latch_pending {
            self.latch_pending = false;
            self.latch_reads = self.latch_reads.saturating_add(1);
        }
        self.latch
    }

    fn rom_byte(&self, offset: usize) -> u8 {
        self.rom.get(offset).copied().unwrap_or(OPEN_BUS)
    }

    /// MAME `segas16b_state::upd7759_control_w`. With a sample area present,
    /// D7 drives the uPD7759 `/MD` pin inverted and D6 its `/RESET` pin, in
    /// that order (so `/MD` and `/RESET` falling together start no sample),
    /// then the ROM board selects the 0x8000 bank.
    pub(super) fn write_upd7759_control(&mut self, data: u8) {
        self.upd7759_control = data;
        let size = self.rom.len().saturating_sub(SOUND_SAMPLE_BASE);
        if size == 0 {
            return;
        }
        self.upd7759.md_w(data & 0x80 == 0);
        self.upd7759.reset_w(data & 0x40 != 0);

        let Some(bank_offset) = sample_bank_offset(self.banking, data) else {
            return;
        };
        self.bank_base = SOUND_SAMPLE_BASE + bank_offset % size;
    }

    /// MAME `segas16b_state::upd7759_status_r`: `busy_r() << 7`, where `busy_r`
    /// is the `/BUSY` pin (1 while idle).
    fn read_upd7759_status(&self) -> u8 {
        u8::from(self.upd7759.busy_r()) << 7
    }
}

impl Z80Bus for System16SoundBus {
    type Error = Infallible;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(match address {
            0..=SOUND_PROGRAM_END => self.rom_byte(usize::from(address)),
            SOUND_BANK_START..=SOUND_BANK_END if self.family == System16BoardFamily::System16B => {
                self.rom_byte(self.bank_base + usize::from(address - SOUND_BANK_START))
            }
            SOUND_LATCH_ADDRESS => self.read_latch(),
            SOUND_RAM_START.. => self.ram[usize::from(address - SOUND_RAM_START)],
            _ => OPEN_BUS,
        })
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        if address >= SOUND_RAM_START {
            self.ram[usize::from(address - SOUND_RAM_START)] = value;
        }
        Ok(())
    }

    /// `sound_portmap` uses `global_mask(0xff)`; each device mirrors across 0x40 ports.
    fn input_port(&mut self, port: u16) -> Result<u8, Self::Error> {
        let port = port as u8;
        Ok(match port & 0xc0 {
            0x00 if port & 0x01 == 0x01 => self.ym.read_status(),
            0x80 if self.family == System16BoardFamily::System16B => self.read_upd7759_status(),
            0xc0 => self.read_latch(),
            _ => OPEN_BUS,
        })
    }

    fn output_port(&mut self, port: u16, value: u8) -> Result<(), Self::Error> {
        let port = port as u8;
        match (port & 0xc0, self.family) {
            (0x00, _) if port & 0x01 == 0x00 => self.ym_address = value,
            (0x00, _) => {
                self.ym_frame.write(&mut self.ym, self.ym_address, value);
                self.ym_register_writes = self.ym_register_writes.saturating_add(1);
                if self.ym_address == YM2151_CT_REGISTER
                    && let Some(voice) = self.n7751.as_mut()
                {
                    voice.write_control(value >> 6);
                }
            }
            (0x40, System16BoardFamily::System16B) => self.write_upd7759_control(value),
            (0x80, System16BoardFamily::System16B) => self.upd7759.port_w(value),
            (0x80, System16BoardFamily::System16A) => {
                if let Some(voice) = self.n7751.as_mut() {
                    voice.write_command(value);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        Ok(OPEN_BUS)
    }
}

impl System16SoundBus {
    pub(super) fn restore_media(&mut self, runtime: &Self) -> Result<(), String> {
        if self.family != runtime.family || self.banking != runtime.banking {
            return Err("System16 sound board configuration mismatch".into());
        }
        // Reset leaves bank_base at 0x10000, including a fixed/empty bank.
        let sample_bytes = runtime.rom.len().saturating_sub(SOUND_SAMPLE_BASE);
        let offset = sample_bank_offset(self.banking, self.upd7759_control).unwrap_or(0);
        let expected_bank = SOUND_SAMPLE_BASE
            + if sample_bytes == 0 {
                0
            } else {
                offset % sample_bytes
            };
        if self.bank_base != expected_bank {
            return Err("System16 sound ROM bank does not match control latch".into());
        }
        runtime.ym.validate_state(&self.ym)?;
        runtime.upd7759.validate_state(&self.upd7759)?;
        match (&mut self.n7751, &runtime.n7751) {
            (Some(candidate), Some(current)) => candidate.restore_media(current)?,
            (None, None) => {}
            _ => return Err("System16 N7751 presence mismatch".into()),
        }
        self.rom.clone_from(&runtime.rom);
        Ok(())
    }
}

/// Sample-bank offset past 0x10000 selected by a port 0x40 write (MAME
/// `segas16b_state::upd7759_control_w`, keyed by `m_romboard`); `None` on 16A.
fn sample_bank_offset(banking: System16SoundBanking, data: u8) -> Option<usize> {
    let rom_select = usize::from((data & 0x08) >> 3);
    let low_bank = usize::from(data & 0x07) * 0x4000;
    Some(match banking {
        System16SoundBanking::Fixed => return None,
        System16SoundBanking::Board171_5521 => rom_select * 0x2_0000 + low_bank,
        System16SoundBanking::Board171_5797 => {
            rom_select * 0x4_0000 + usize::from((data & 0x10) >> 4) * 0x2_0000 + low_bank
        }
        // 171-5358: D2-D5 are active-low ROM selects (the last low one wins), D1-D0 A15-A14.
        System16SoundBanking::Board171_5358Small | System16SoundBanking::Board171_5358 => {
            let mut bank = 0;
            for (bit, base) in [
                (0x04, 0x0_0000),
                (0x08, 0x1_0000),
                (0x10, 0x2_0000),
                (0x20, 0x3_0000),
            ] {
                if data & bit == 0 {
                    bank = base;
                }
            }
            bank + usize::from(data & 0x03) * 0x4000
        }
    })
}
