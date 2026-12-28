//! System 16A/16B Z80 sound board built on the shared `lgemu-z80` and
//! `lgemu-ym2151` cores.
//!
//! Memory and port maps follow MAME `segas16a.cpp` / `segas16b.cpp`
//! (`sound_map`, `sound_portmap`). The main CPU's sound commands arrive through
//! a one-byte latch (MAME `generic_latch_8` / the 315-5195 `m_to_sound`; a new
//! command overwrites an unread one). System 16A drives the Z80 NMI from the
//! 8255 PPI port C D7 (`/OBF`) level, owned by the main board
//! ([`crate::ppi`]); a latch read asserts the PPI `ACK`. System 16B raises IRQ
//! through the 315-5195 mapper `PBF` line until the Z80 reads the latch. The
//! YM2151 IRQ output is not wired to the Z80 on either board.
//!
//! The execution probe interleaves the board with the main CPU: it runs the
//! Z80 up to the main CPU's time before every sound command (MAME
//! `synchronize` in `standard_io_w` / the mapper) and at every scanline.
//!
//! System 16B carries a uPD7759 (shared `lgemu-upd7759` core) in slave mode:
//! MAME `segas16b.cpp` gives it no `upd` ROM region, so the Z80 streams sample
//! bytes from its banked ROM through port 0x80, one per DRQ pulse, and the DRQ
//! line pulses the Z80 NMI (`upd7759_generate_nmi`). The chip is advanced after
//! every Z80 step (at most 23 T-states, i.e. under 3 chip clocks), far finer
//! than its 21-clock DRQ pulse and 28+ clock byte windows, so each request is
//! delivered as one NMI before the chip latches the port.
//!
//! System 16A carries the N7751 voice board ([`crate::n7751`]): the Z80 sends
//! it commands through port 0x80 and drives its reset and interrupt lines from
//! the YM2151 CT1/CT2 pins (register 0x1B). The MCU runs in step with the Z80
//! (400 k machine cycles per second) after every Z80 step.
//!
//! Audio is produced at [`SYSTEM16_AUDIO_SAMPLE_RATE`], the product audio
//! rate CPS-1 uses, in frames whose sample count comes from an exact
//! frame-rate divider, so audio time never drifts from video time. The
//! YM2151 is rendered in step with the Z80: each register write lands at the
//! output sample of the Z80's position in the frame ([`bus`]). The uPD7759
//! and N7751 DAC produce samples in chip time as the Z80 runs. Each source
//! reaches the single MAME mono speaker at its MAME route gain, in MAME's
//! output units.

mod bus;
pub(crate) mod clock;

use crate::error::System16Error;
use crate::media::{System16BoardFamily, System16ProductMedia};
use crate::n7751::{N7751_CYCLE_HZ, N7751Voice};
use bus::System16SoundBus;
use clock::{ClockConverter, FrameDivider, FrameRate};
use lgemu_upd7759::UPD7759_STANDARD_CLOCK_HZ;
use lgemu_ym2151::speaker::{add_route, add_ym2151_route, clamp_speaker, ym2151_route_gain};
use lgemu_z80::Z80Cpu;

/// Output sample rate of [`System16SoundBoard::audio_samples`] (mono `f32`),
/// the lgemu-arcade product audio rate.
pub const SYSTEM16_AUDIO_SAMPLE_RATE: u32 = 44_100;

/// MAME `segas16a.cpp`: `Z80(config, m_soundcpu, 4000000)`.
const SYSTEM16A_Z80_CLOCK_HZ: u64 = 4_000_000;
/// MAME `segas16b.cpp`: `Z80(config, m_soundcpu, MASTER_CLOCK_10MHz/2)` (20 MHz / 2 / 2).
const SYSTEM16B_Z80_CLOCK_HZ: u64 = 5_000_000;
/// MAME: 16A `YM2151(config, m_ymsnd, 4000000)`, 16B `YM2151(config, m_ym2151, MASTER_CLOCK_8MHz/2)`.
const SYSTEM16_YM2151_CLOCK_HZ: u32 = 4_000_000;
/// MAME `segas16b.cpp` `UPD7759(config, m_upd7759)`: default `STANDARD_CLOCK` (640 kHz).
const SYSTEM16B_UPD7759_CLOCK_HZ: u32 = UPD7759_STANDARD_CLOCK_HZ;
/// MAME `segas16a.cpp` / `segas16b.cpp`: YM2151 `add_route(ALL_OUTPUTS, ..., 0.43)`.
const SYSTEM16_YM2151_ROUTE_GAIN: f32 = 0.43;
/// YM2151 level on the speaker, in MAME output units.
const SYSTEM16_YM2151_MIX_GAIN: f32 = ym2151_route_gain(SYSTEM16_YM2151_ROUTE_GAIN);
/// MAME `segas16b.cpp`: uPD7759 route 0.48. `lgemu-upd7759` already outputs
/// MAME's stream level.
const SYSTEM16B_UPD7759_MIX_GAIN: f32 = 0.48;
/// MAME `segas16a.cpp`: `DAC_8BIT_R2R` route 0.4 over the DAC's -1..1 range,
/// unfiltered (the N7751 program parks the DAC at the 0x80 midpoint).
const SYSTEM16A_DAC_MIX_GAIN: f32 = 0.4;
/// MAME `segas16a.cpp`: `m_screen->set_refresh_hz(60)`.
pub(crate) const SYSTEM16A_FRAME_RATE: FrameRate = FrameRate {
    numerator: 60,
    denominator: 1,
};
/// MAME `segas16b.cpp`: `set_raw(MASTER_CLOCK_25MHz/4, 400, 0, 320, 262, 0, 224)`,
/// i.e. 25.1748 MHz / (4 * 400 * 262) ~= 60.05 Hz.
pub(crate) const SYSTEM16B_FRAME_RATE: FrameRate = FrameRate {
    numerator: 25_174_800,
    denominator: 4 * 400 * 262,
};

/// Per-frame sound board activity reported to the execution probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct System16SoundFrame {
    pub cycles: u64,
    pub latch_writes_consumed: u32,
    pub ym2151_register_writes: u32,
}

/// Z80 sound CPU, its bus, and the per-frame audio buffer.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct System16SoundBoard {
    cpu: Z80Cpu,
    bus: System16SoundBus,
    /// 16A NMI input level (PPI PC7 low); the Z80 NMI is edge triggered.
    nmi_line: bool,
    /// Current frame: Z80 T-state budget, T-states run, and counter snapshots.
    frame_budget: u64,
    frame_cycles: u64,
    frame_latch_reads: u64,
    frame_ym_writes: u64,
    /// A Z80 fault ended this frame's Z80 time.
    frame_stopped: bool,
    z80_frame: FrameDivider,
    sample_frame: FrameDivider,
    /// Output samples in the current frame.
    frame_samples: usize,
    ym_clock: ClockConverter,
    upd7759_clock: ClockConverter,
    n7751_clock: ClockConverter,
    cycle_overrun: u64,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, f32, 735>")]
    audio: Vec<f32>,
    /// Scratch buffer for one source's share of each frame's audio.
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, f32, 735>")]
    source_audio: Vec<f32>,
    #[serde(with = "state::fault")]
    fault: Option<System16Error>,
}

impl System16SoundBoard {
    pub fn new(media: &System16ProductMedia) -> Self {
        let (z80_clock_hz, frame_rate) = match media.family {
            System16BoardFamily::System18 => {
                unreachable!("System 18 is rejected by System16ExecutionProbe::try_new")
            }
            System16BoardFamily::System16A => (SYSTEM16A_Z80_CLOCK_HZ, SYSTEM16A_FRAME_RATE),
            System16BoardFamily::System16B => (SYSTEM16B_Z80_CLOCK_HZ, SYSTEM16B_FRAME_RATE),
        };
        Self {
            cpu: Z80Cpu::new(),
            bus: System16SoundBus::new(media),
            nmi_line: false,
            frame_budget: 0,
            frame_cycles: 0,
            frame_latch_reads: 0,
            frame_ym_writes: 0,
            frame_stopped: false,
            z80_frame: FrameDivider::new(z80_clock_hz, frame_rate),
            sample_frame: FrameDivider::new(u64::from(SYSTEM16_AUDIO_SAMPLE_RATE), frame_rate),
            frame_samples: 0,
            ym_clock: ClockConverter::new(z80_clock_hz, SYSTEM16_YM2151_CLOCK_HZ),
            upd7759_clock: ClockConverter::new(z80_clock_hz, SYSTEM16B_UPD7759_CLOCK_HZ),
            n7751_clock: ClockConverter::new(z80_clock_hz, N7751_CYCLE_HZ),
            cycle_overrun: 0,
            audio: Vec::new(),
            source_audio: Vec::new(),
            fault: None,
        }
    }

    pub fn program_counter(&self) -> u16 {
        self.cpu.state().pc
    }

    /// Mono samples at [`SYSTEM16_AUDIO_SAMPLE_RATE`] rendered by the last frame.
    pub fn audio_samples(&self) -> &[f32] {
        &self.audio
    }

    /// Last value written to the uPD7759 control port (16B port 0x40).
    pub fn upd7759_control(&self) -> u8 {
        self.bus.upd7759_control
    }

    /// Last value written to the uPD7759 data port (16B port 0x80).
    pub fn upd7759_data(&self) -> u8 {
        self.bus.upd7759.last_port_write()
    }

    /// Last value written to the N7751 command port (16A port 0x80); `None`
    /// on System 16B, which has no N7751.
    pub fn n7751_command(&self) -> Option<u8> {
        self.bus.n7751.as_ref().map(N7751Voice::last_command)
    }

    /// Current N7751 DAC code (16A port 1 of the MCU).
    pub fn n7751_dac(&self) -> Option<u8> {
        self.bus.n7751.as_ref().map(N7751Voice::dac)
    }

    /// Most recent Z80 fault; the board stops that frame's Z80 slice on a fault.
    pub fn fault(&self) -> Option<&System16Error> {
        self.fault.as_ref()
    }

    /// Main-CPU sound command: MAME `generic_latch_8_device::write` (16A PPI
    /// port A) / 315-5195 `write_to_sound` (16B, raises `PBF`). A command
    /// the Z80 has not read yet is overwritten.
    pub(crate) fn write_latch(&mut self, value: u8) {
        self.bus.latch = value;
        self.bus.latch_pending = true;
    }

    /// 16A: level of the Z80 NMI input (PPI port C D7 low). The Z80 takes
    /// one NMI per released-to-asserted edge.
    pub(crate) fn set_nmi_line(&mut self, asserted: bool) {
        if asserted && !self.nmi_line {
            self.cpu.request_non_maskable_interrupt();
        }
        self.nmi_line = asserted;
    }

    /// Whether the Z80 read the latch (asserting the 16A PPI `ACK`) since the
    /// last call.
    pub(crate) fn take_latch_acknowledge(&mut self) -> bool {
        std::mem::take(&mut self.bus.latch_read)
    }

    /// Starts a frame: fixes its Z80 T-state budget (minus the previous
    /// frame's overrun) and output sample count, and snapshots the activity
    /// counters.
    pub(crate) fn begin_frame(&mut self) {
        self.frame_budget = self
            .z80_frame
            .next_frame()
            .saturating_sub(self.cycle_overrun);
        self.frame_samples = self.sample_frame.next_frame() as usize;
        self.bus.ym_frame.begin(self.frame_samples);
        self.frame_cycles = 0;
        self.frame_stopped = false;
        self.frame_latch_reads = self.bus.latch_reads;
        self.frame_ym_writes = self.bus.ym_register_writes;
    }

    /// Runs the Z80 to the point of the frame the main CPU has reached
    /// (`main_cycles` of `main_budget`). A Z80 fault stops the rest of the
    /// frame's Z80 time; it is reported through [`Self::fault`].
    pub(crate) fn run_until(&mut self, main_cycles: u64, main_budget: u64) {
        let target = self.frame_budget * main_cycles.min(main_budget) / main_budget.max(1);
        while !self.frame_stopped && self.frame_cycles < target {
            match self.step() {
                Ok(t_states) => self.frame_cycles += u64::from(t_states),
                Err(error) => {
                    self.fault = Some(error);
                    self.frame_stopped = true;
                }
            }
        }
    }

    /// Runs the rest of the frame's Z80 time, then mixes the frame's YM2151
    /// output with the uPD7759 (16B) or N7751 DAC (16A) samples produced
    /// during it.
    pub(crate) fn finish_frame(&mut self) -> System16SoundFrame {
        self.run_until(1, 1);
        let cycles = self.frame_cycles;
        self.cycle_overrun = cycles.saturating_sub(self.frame_budget);

        let sample_count = self.frame_samples;
        self.audio.clear();
        self.audio.resize(sample_count, 0.0);
        self.source_audio.clear();
        self.source_audio.resize(sample_count, 0.0);
        let ym = self.bus.ym_frame.finish(&mut self.bus.ym);
        add_ym2151_route(&mut self.audio, ym, SYSTEM16_YM2151_MIX_GAIN);
        let voice_gain = if let Some(voice) = self.bus.n7751.as_mut() {
            voice.write_samples(&mut self.source_audio);
            SYSTEM16A_DAC_MIX_GAIN
        } else {
            self.bus.upd7759.write_samples(&mut self.source_audio);
            SYSTEM16B_UPD7759_MIX_GAIN
        };
        add_route(&mut self.audio, &self.source_audio, voice_gain);
        clamp_speaker(&mut self.audio);

        System16SoundFrame {
            cycles,
            latch_writes_consumed: (self.bus.latch_reads - self.frame_latch_reads) as u32,
            ym2151_register_writes: (self.bus.ym_register_writes - self.frame_ym_writes) as u32,
        }
    }

    /// One whole frame with no main-CPU interaction (board-level tests).
    #[cfg(test)]
    fn run_frame(&mut self) -> System16SoundFrame {
        self.begin_frame();
        self.finish_frame()
    }

    fn step(&mut self) -> Result<u32, System16Error> {
        self.cpu.state_mut().maskable_interrupt_pending = self.bus.irq_asserted();
        self.bus
            .ym_frame
            .set_cpu_time(self.frame_cycles, self.frame_budget);
        let step = self
            .cpu
            .step(&mut self.bus)
            .map_err(|error| System16Error::SoundCpuStep {
                reason: error.to_string(),
            })?;
        let t_states = u32::from(step.t_states);
        let ym_cycles = self.ym_clock.convert(t_states);
        self.bus.ym.advance_cycles(ym_cycles);
        if let Some(voice) = self.bus.n7751.as_mut() {
            voice.advance(self.n7751_clock.convert(t_states));
        } else {
            let upd_clocks = self.upd7759_clock.convert(t_states);
            // No `upd` ROM region on 16B: the chip only runs in slave mode.
            if self.bus.upd7759.advance_clocks(upd_clocks, &[]) > 0 {
                // MAME `upd7759_generate_nmi`: DRQ rising edge pulses the Z80 NMI.
                self.cpu.request_non_maskable_interrupt();
            }
        }
        Ok(t_states)
    }
}

/// Hand-assembled Z80 sound programs shared by the board and probe tests.
#[cfg(test)]
pub(crate) mod test_programs {
    /// Handler body shared by the fixtures: A = latch, then YM2151 reg 0x28 = A.
    const WRITE_LATCH_TO_YM_KEY_CODE: [u8; 8] = [
        0x47, // LD B,A
        0x3e, 0x28, // LD A,28h
        0xd3, 0x00, // OUT (00h),A   ; YM2151 address
        0x78, // LD A,B
        0xd3, 0x01, // OUT (01h),A   ; YM2151 data
    ];

    /// System 16B: IM 1 idle loop; the RST 38h handler reads the latch port.
    pub(crate) fn system16b_latch_program() -> Vec<u8> {
        let mut program = vec![0_u8; 0x60];
        program[..9].copy_from_slice(&[
            0x31, 0x00, 0x00, // LD SP,0000h   ; stack grows into F800-FFFF RAM
            0xed, 0x56, // IM 1
            0xfb, // EI
            0x76, // HALT
            0x18, 0xfd, // JR -3 (HALT)
        ]);
        program[0x38..0x3a].copy_from_slice(&[0xdb, 0xc0]); // IN A,(C0h)
        program[0x3a..0x42].copy_from_slice(&WRITE_LATCH_TO_YM_KEY_CODE);
        program[0x42..0x45].copy_from_slice(&[0xfb, 0xed, 0x4d]); // EI ; RETI
        program
    }

    /// System 16A: HALT idle loop; the NMI handler at 0066h reads latch memory E800h.
    pub(crate) fn system16a_latch_program() -> Vec<u8> {
        let mut program = vec![0_u8; 0x80];
        program[..6].copy_from_slice(&[
            0x31, 0x00, 0x00, // LD SP,0000h
            0x76, // HALT
            0x18, 0xfd, // JR -3 (HALT)
        ]);
        program[0x66..0x69].copy_from_slice(&[0x3a, 0x00, 0xe8]); // LD A,(E800h)
        program[0x69..0x71].copy_from_slice(&WRITE_LATCH_TO_YM_KEY_CODE);
        program[0x71..0x73].copy_from_slice(&[0xed, 0x45]); // RETN
        program
    }
}

#[cfg(test)]
#[path = "sound_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sound_audio_tests.rs"]
mod audio_tests;

#[cfg(test)]
#[path = "sound_ym_stereo_tests.rs"]
mod ym_stereo_tests;

#[path = "sound/state.rs"]
mod state;
