//! Shared NEC uPD7759 ADPCM speech/sample processor for LanGame emulator boards.
//!
//! Port of MAME `src/devices/sound/upd7759.cpp` / `upd7759.h`
//! (license BSD-3-Clause; copyright-holders Juergen Buchmueller, Mike Balfour,
//! Howie Cohen, Olivier Galibert, Aaron Giles). The ADPCM step/state tables,
//! the thirteen-state byte engine, its per-state clock counts, the 21-clock DRQ
//! pulse, and the `/RESET`, `ST`, `/MD`, port, `/BUSY` and DRQ pin behavior
//! follow that device.
//!
//! Both modes are modeled. In stand-alone (master) mode the host pulses `ST`
//! with a sample number on the port and the chip reads its data ROM, which the
//! host lends to [`Upd7759::advance_clocks`]. In slave mode (`/MD` taken low
//! while idle) every byte comes from [`Upd7759::port_w`] and the chip requests
//! each one with a DRQ pulse; [`Upd7759::advance_clocks`] reports those rising
//! edges so boards can raise the interrupt MAME's `drq()` callback raises.
//!
//! Time is counted in chip clocks. The chip's DAC level (MAME
//! `sound_stream_update`: `m_sample * 128 / 32768` while not idle, 0 while idle)
//! is box-filtered over the elapsed clocks into mono `f32` samples at the
//! configured host sample rate, queued until the board pulls them with
//! [`Upd7759::write_samples`].

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// MAME `upd775x_device::STANDARD_CLOCK` (640 kHz), the default `UPD7759` clock.
pub const UPD7759_STANDARD_CLOCK_HZ: u32 = 640_000;

/// MAME `upd7759_device::device_start`: `m_sample_offset_shift = 1`.
const SAMPLE_OFFSET_SHIFT: u32 = 1;
/// MAME `device_rom_interface<17>`: 128 KiB data ROM address space.
const ROM_ADDRESS_MASK: usize = 0x1_ffff;
/// MAME `advance_state`: DRQ is held for 21 clocks before the state resumes.
const DRQ_HOLD_CLOCKS: i32 = 21;
/// Longest single state: a 64 x 1024-clock silence block.
const MAX_STATE_CLOCKS: i32 = 1024 * 64;
/// Shortest post-DRQ remainder: a rate-1 nibble (4 clocks) minus the DRQ hold.
const MIN_STATE_CLOCKS: i32 = 4 - DRQ_HOLD_CLOCKS;
const MAX_REPEAT_COUNT: u8 = 8;
const MAX_NIBBLES: u16 = 256;
const MAX_ADPCM_RATE: u8 = 64;
const MAX_ADPCM_STATE: i8 = 15;
/// MAME `sound_stream_update`: `sample_scale = 128.0 / 32768.0`.
const OUTPUT_SCALE: f32 = 128.0 / 32768.0;
const MAX_OUTPUT_MAGNITUDE: f32 = 32768.0 * OUTPUT_SCALE;
/// Rendered samples waiting for [`Upd7759::write_samples`] are capped at 1/10 s.
const PENDING_SAMPLE_DIVISOR: u32 = 10;

/// MAME `upd775x_step`.
const STEP: [[i16; 16]; 16] = [
    [0, 0, 1, 2, 3, 5, 7, 10, 0, 0, -1, -2, -3, -5, -7, -10],
    [0, 1, 2, 3, 4, 6, 8, 13, 0, -1, -2, -3, -4, -6, -8, -13],
    [0, 1, 2, 4, 5, 7, 10, 15, 0, -1, -2, -4, -5, -7, -10, -15],
    [0, 1, 3, 4, 6, 9, 13, 19, 0, -1, -3, -4, -6, -9, -13, -19],
    [0, 2, 3, 5, 8, 11, 15, 23, 0, -2, -3, -5, -8, -11, -15, -23],
    [
        0, 2, 4, 7, 10, 14, 19, 29, 0, -2, -4, -7, -10, -14, -19, -29,
    ],
    [
        0, 3, 5, 8, 12, 16, 22, 33, 0, -3, -5, -8, -12, -16, -22, -33,
    ],
    [
        1, 4, 7, 10, 15, 20, 29, 43, -1, -4, -7, -10, -15, -20, -29, -43,
    ],
    [
        1, 4, 8, 13, 18, 25, 35, 53, -1, -4, -8, -13, -18, -25, -35, -53,
    ],
    [
        1, 6, 10, 16, 22, 31, 43, 64, -1, -6, -10, -16, -22, -31, -43, -64,
    ],
    [
        2, 7, 12, 19, 27, 37, 51, 76, -2, -7, -12, -19, -27, -37, -51, -76,
    ],
    [
        2, 9, 16, 24, 34, 46, 64, 96, -2, -9, -16, -24, -34, -46, -64, -96,
    ],
    [
        3, 11, 19, 29, 41, 57, 79, 117, -3, -11, -19, -29, -41, -57, -79, -117,
    ],
    [
        4, 13, 24, 36, 50, 69, 96, 143, -4, -13, -24, -36, -50, -69, -96, -143,
    ],
    [
        4, 16, 29, 44, 62, 85, 118, 175, -4, -16, -29, -44, -62, -85, -118, -175,
    ],
    [
        6, 20, 36, 54, 76, 104, 144, 214, -6, -20, -36, -54, -76, -104, -144, -214,
    ],
];

/// MAME `upd775x_state_table`.
const STATE_TABLE: [i8; 16] = [-1, -1, 0, 0, 1, 2, 2, 3, -1, -1, 0, 0, 1, 2, 2, 3];

/// MAME `upd775x_device` chip states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum ChipState {
    Idle,
    DropDrq,
    Start,
    FirstReq,
    LastSample,
    Dummy1,
    AddrMsb,
    AddrLsb,
    Dummy2,
    BlockHeader,
    NibbleCount,
    NibbleMsn,
    NibbleLsn,
}

/// MAME `MODE_SLAVE` / `MODE_STAND_ALONE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum ChipMode {
    Slave,
    StandAlone,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Upd7759 {
    clock_hz: u32,
    sample_rate: u32,
    /// Last byte written to the input port (MAME `m_fifo_in`).
    fifo_in: u8,
    /// `/RESET`, `ST`, `/MD` input levels and the DRQ output level.
    reset: bool,
    start: bool,
    md: bool,
    drq: bool,
    mode: ChipMode,
    state: ChipState,
    clocks_left: i32,
    nibbles_left: u16,
    repeat_count: u8,
    post_drq_state: ChipState,
    post_drq_clocks: i32,
    req_sample: u8,
    last_sample: u8,
    block_header: u8,
    /// Chip clocks per ADPCM nibble divided by 4 (MAME `m_sample_rate`).
    adpcm_rate: u8,
    first_valid_header: bool,
    offset: u32,
    repeat_offset: u32,
    adpcm_state: i8,
    adpcm_data: u8,
    sample: i16,
    drq_assertions: u64,
    /// Box-filter resampler: `sample_rate` units per clock, one output per `clock_hz`.
    resample_phase: u64,
    resample_sum: i64,
    resample_clocks: u32,
    pending: VecDeque<f32>,
}

impl Upd7759 {
    /// Creates a chip clocked at [`UPD7759_STANDARD_CLOCK_HZ`].
    pub fn new(sample_rate: u32) -> Self {
        Self::with_clock(sample_rate, UPD7759_STANDARD_CLOCK_HZ)
    }

    /// Creates a chip driven by `clock_hz`, rendering at `sample_rate` Hz.
    ///
    /// Pin and engine state match MAME's constructor plus `device_reset`:
    /// `/RESET`, `ST` and `/MD` high (stand-alone), idle, DRQ low.
    pub fn with_clock(sample_rate: u32, clock_hz: u32) -> Self {
        assert!(sample_rate > 0, "uPD7759 sample rate must be non-zero");
        assert!(clock_hz > 0, "uPD7759 clock must be non-zero");
        Self {
            clock_hz,
            sample_rate,
            fifo_in: 0,
            reset: true,
            start: true,
            md: true,
            drq: false,
            mode: ChipMode::StandAlone,
            state: ChipState::Idle,
            clocks_left: 0,
            nibbles_left: 0,
            repeat_count: 0,
            post_drq_state: ChipState::Idle,
            post_drq_clocks: 0,
            req_sample: 0,
            last_sample: 0,
            block_header: 0,
            adpcm_rate: 0,
            first_valid_header: false,
            offset: 0,
            repeat_offset: 0,
            adpcm_state: 0,
            adpcm_data: 0,
            sample: 0,
            drq_assertions: 0,
            resample_phase: 0,
            resample_sum: 0,
            resample_clocks: 0,
            pending: VecDeque::new(),
        }
    }

    /// `/RESET` pin (MAME `internal_reset_w`): a high-to-low edge resets the engine.
    pub fn reset_w(&mut self, state: bool) {
        let old_reset = self.reset;
        self.reset = state;
        if old_reset && !self.reset {
            self.device_reset();
        }
    }

    /// `ST` pin (MAME `internal_start_w`): a high-to-low edge while idle, in
    /// stand-alone mode and out of reset starts the sample number on the port.
    pub fn start_w(&mut self, state: bool) {
        let old_start = self.start;
        self.start = state;
        if self.state == ChipState::Idle
            && self.mode == ChipMode::StandAlone
            && old_start
            && !self.start
            && self.reset
        {
            self.state = ChipState::Start;
        }
    }

    /// `/MD` pin (MAME `upd7759_device::internal_md_w`): while idle and out of
    /// reset, a high-to-low edge enters slave mode and starts the engine at
    /// once (MAME `m_timer->adjust(attotime::zero)`); low-to-high returns to
    /// stand-alone mode.
    pub fn md_w(&mut self, state: bool) {
        let old_md = self.md;
        self.md = state;
        if self.state != ChipState::Idle || !self.reset {
            return;
        }
        if old_md && !self.md {
            self.mode = ChipMode::Slave;
            self.state = ChipState::Start;
            self.clocks_left = 0;
        } else if !old_md && self.md {
            self.mode = ChipMode::StandAlone;
        }
    }

    /// Input port (MAME `internal_port_w`).
    pub fn port_w(&mut self, data: u8) {
        self.fifo_in = data;
    }

    /// Last byte written through [`Self::port_w`].
    pub fn last_port_write(&self) -> u8 {
        self.fifo_in
    }

    /// MAME `busy_r`: the `/BUSY` pin, i.e. `true` while the chip is idle.
    pub fn busy_r(&self) -> bool {
        self.state == ChipState::Idle
    }

    /// Current DRQ output level.
    pub fn drq(&self) -> bool {
        self.drq
    }

    /// DRQ rising edges reported by [`Self::advance_clocks`] since creation.
    pub fn drq_assertion_count(&self) -> u64 {
        self.drq_assertions
    }

    /// Runs the engine for `clocks` chip clocks and renders its output.
    ///
    /// `rom` is the stand-alone data ROM (mirrored across the 17-bit address
    /// space; empty reads as 0); slave-mode boards pass an empty slice.
    /// Returns the DRQ rising edges in this span. As in MAME, only the
    /// slave-mode engine (MAME `drq_update`) drives the DRQ callback, so
    /// stand-alone playback never reports edges.
    pub fn advance_clocks(&mut self, clocks: u32, rom: &[u8]) -> u32 {
        let mut remaining = clocks;
        let mut drq_rises = 0;
        loop {
            if self.state == ChipState::Idle {
                self.render(remaining);
                return drq_rises;
            }
            if self.clocks_left <= 0 {
                drq_rises += self.step_state(rom);
                continue;
            }
            if remaining == 0 {
                return drq_rises;
            }
            let run = remaining.min(self.clocks_left.unsigned_abs());
            self.render(run);
            self.clocks_left -= run as i32;
            remaining -= run;
        }
    }

    /// Fills `output` with rendered samples, oldest first. If the chip has not
    /// been advanced far enough, the remainder holds the current DAC level.
    pub fn write_samples(&mut self, output: &mut [f32]) {
        let hold = self.dac_level() as f32 * OUTPUT_SCALE;
        for sample in output {
            *sample = self.pending.pop_front().unwrap_or(hold);
        }
    }

    pub fn validate_state(&self, candidate: &Self) -> Result<(), String> {
        if candidate.sample_rate == 0 || candidate.sample_rate != self.sample_rate {
            return Err(format!(
                "uPD7759 state sample rate {} does not match runtime {}",
                candidate.sample_rate, self.sample_rate
            ));
        }
        if candidate.clock_hz == 0 || candidate.clock_hz != self.clock_hz {
            return Err(format!(
                "uPD7759 state clock {} does not match runtime {}",
                candidate.clock_hz, self.clock_hz
            ));
        }
        if candidate.drq != (candidate.state == ChipState::DropDrq) {
            return Err("uPD7759 state DRQ level does not match the DROP_DRQ state".to_owned());
        }
        if candidate.post_drq_state == ChipState::DropDrq {
            return Err("uPD7759 state post-DRQ state cannot be DROP_DRQ".to_owned());
        }
        for (name, clocks) in [
            ("clocks left", candidate.clocks_left),
            ("post-DRQ clocks", candidate.post_drq_clocks),
        ] {
            if !(MIN_STATE_CLOCKS..=MAX_STATE_CLOCKS).contains(&clocks) {
                return Err(format!("uPD7759 state has invalid {name} {clocks}"));
            }
        }
        if !(0..=MAX_ADPCM_STATE).contains(&candidate.adpcm_state) {
            return Err(format!(
                "uPD7759 state has invalid ADPCM state {}",
                candidate.adpcm_state
            ));
        }
        if candidate.nibbles_left > MAX_NIBBLES {
            return Err(format!(
                "uPD7759 state has invalid nibble count {}",
                candidate.nibbles_left
            ));
        }
        if candidate.repeat_count > MAX_REPEAT_COUNT {
            return Err(format!(
                "uPD7759 state has invalid repeat count {}",
                candidate.repeat_count
            ));
        }
        if candidate.adpcm_rate > MAX_ADPCM_RATE {
            return Err(format!(
                "uPD7759 state has invalid ADPCM rate {}",
                candidate.adpcm_rate
            ));
        }
        candidate.validate_resampler()
    }

    fn validate_resampler(&self) -> Result<(), String> {
        let clock = u64::from(self.clock_hz);
        let rate = u64::from(self.sample_rate);
        if self.resample_phase >= clock {
            return Err("uPD7759 resampler phase is out of range".to_owned());
        }
        if u64::from(self.resample_clocks) * rate > self.resample_phase {
            return Err("uPD7759 resampler clock count is out of range".to_owned());
        }
        let sum_limit = i64::from(self.resample_clocks) * 32_768;
        if self.resample_sum.abs() > sum_limit {
            return Err("uPD7759 resampler sum is out of range".to_owned());
        }
        if self.pending.len() > self.pending_capacity() {
            return Err(format!(
                "uPD7759 state has {} pending samples",
                self.pending.len()
            ));
        }
        if let Some(sample) = self
            .pending
            .iter()
            .find(|sample| !sample.is_finite() || sample.abs() > MAX_OUTPUT_MAGNITUDE)
        {
            return Err(format!("uPD7759 state has invalid pending sample {sample}"));
        }
        Ok(())
    }

    /// MAME `upd775x_device::device_reset` plus `upd7759_device::device_reset`.
    /// The pin levels and host resampler are left alone.
    fn device_reset(&mut self) {
        self.state = ChipState::Idle;
        self.clocks_left = 0;
        self.nibbles_left = 0;
        self.repeat_count = 0;
        self.post_drq_state = ChipState::Idle;
        self.post_drq_clocks = 0;
        self.req_sample = 0;
        self.last_sample = 0;
        self.block_header = 0;
        self.adpcm_rate = 0;
        self.first_valid_header = false;
        self.offset = 0;
        self.repeat_offset = 0;
        self.adpcm_state = 0;
        self.adpcm_data = 0;
        self.sample = 0;
        self.mode = ChipMode::StandAlone;
        self.drq = false;
    }

    /// One engine transition; returns 1 when it raised the slave-mode DRQ pin.
    fn step_state(&mut self, rom: &[u8]) -> u32 {
        let drq_before = self.drq;
        self.advance_state(rom);
        if self.state == ChipState::Idle {
            // MAME stops the engine here (slave: timer not re-armed; stand-alone:
            // the stream loop breaks with no clocks left).
            self.clocks_left = 0;
        }
        if self.mode == ChipMode::Slave && !drq_before && self.drq {
            self.drq_assertions = self.drq_assertions.saturating_add(1);
            1
        } else {
            0
        }
    }

    /// MAME `upd775x_device::update_adpcm`.
    fn update_adpcm(&mut self, nibble: u8) {
        let nibble = usize::from(nibble & 0x0f);
        self.sample = self
            .sample
            .wrapping_add(STEP[usize::from(self.adpcm_state as u8)][nibble]);
        self.adpcm_state = (self.adpcm_state + STATE_TABLE[nibble]).clamp(0, MAX_ADPCM_STATE);
    }

    /// MAME `device_rom_interface::read_byte` on the 17-bit data ROM space.
    fn read_rom(rom: &[u8], offset: u32) -> u8 {
        if rom.is_empty() {
            return 0;
        }
        rom[(offset as usize & ROM_ADDRESS_MASK) % rom.len()]
    }

    /// Next engine byte: the data ROM at `offset` in stand-alone mode, the port in slave mode.
    fn input_byte(&self, rom: &[u8], offset: u32) -> u8 {
        match self.mode {
            ChipMode::StandAlone => Self::read_rom(rom, offset),
            ChipMode::Slave => self.fifo_in,
        }
    }

    /// Stream byte at the current offset; the offset only advances in stand-alone mode.
    fn next_stream_byte(&mut self, rom: &[u8]) -> u8 {
        let byte = self.input_byte(rom, self.offset);
        if self.mode == ChipMode::StandAlone {
            self.offset = self.offset.wrapping_add(1);
        }
        byte
    }

    /// MAME `upd775x_device::advance_state`.
    fn advance_state(&mut self, rom: &[u8]) {
        match self.state {
            ChipState::Idle => self.clocks_left = 4,
            ChipState::DropDrq => {
                self.drq = false;
                self.clocks_left = self.post_drq_clocks;
                self.state = self.post_drq_state;
            }
            ChipState::Start => {
                self.req_sample = match self.mode {
                    ChipMode::StandAlone => self.fifo_in,
                    ChipMode::Slave => 0x10,
                };
                // MAME: `70 + m_start_delay`; no System 16 board sets a start delay.
                self.clocks_left = 70;
                self.state = ChipState::FirstReq;
            }
            ChipState::FirstReq => {
                self.drq = true;
                self.clocks_left = 44;
                self.state = ChipState::LastSample;
            }
            ChipState::LastSample => {
                self.last_sample = self.input_byte(rom, 0);
                self.drq = true;
                self.clocks_left = 28;
                self.state = if self.req_sample > self.last_sample {
                    ChipState::Idle
                } else {
                    ChipState::Dummy1
                };
            }
            ChipState::Dummy1 => {
                self.drq = true;
                self.clocks_left = 32;
                self.state = ChipState::AddrMsb;
            }
            ChipState::AddrMsb => {
                let byte = self.input_byte(rom, u32::from(self.req_sample) * 2 + 5);
                self.offset = u32::from(byte) << (8 + SAMPLE_OFFSET_SHIFT);
                self.drq = true;
                self.clocks_left = 44;
                self.state = ChipState::AddrLsb;
            }
            ChipState::AddrLsb => {
                let byte = self.input_byte(rom, u32::from(self.req_sample) * 2 + 6);
                self.offset |= u32::from(byte) << SAMPLE_OFFSET_SHIFT;
                self.drq = true;
                self.clocks_left = 36;
                self.state = ChipState::Dummy2;
            }
            ChipState::Dummy2 => {
                self.offset = self.offset.wrapping_add(1);
                self.first_valid_header = false;
                self.drq = true;
                self.clocks_left = 36;
                self.state = ChipState::BlockHeader;
            }
            ChipState::BlockHeader => self.advance_block_header(rom),
            ChipState::NibbleCount => {
                self.nibbles_left = u16::from(self.next_stream_byte(rom)) + 1;
                self.drq = true;
                self.clocks_left = 36;
                self.state = ChipState::NibbleMsn;
            }
            ChipState::NibbleMsn => {
                self.adpcm_data = self.next_stream_byte(rom);
                self.update_adpcm(self.adpcm_data >> 4);
                self.drq = true;
                self.advance_nibble(ChipState::NibbleLsn);
            }
            ChipState::NibbleLsn => {
                self.update_adpcm(self.adpcm_data & 0x0f);
                self.advance_nibble(ChipState::NibbleMsn);
            }
        }

        if self.drq {
            self.post_drq_state = self.state;
            self.post_drq_clocks = self.clocks_left - DRQ_HOLD_CLOCKS;
            self.state = ChipState::DropDrq;
            self.clocks_left = DRQ_HOLD_CLOCKS;
        }
    }

    /// MAME `advance_state` `STATE_BLOCK_HEADER`.
    fn advance_block_header(&mut self, rom: &[u8]) {
        if self.repeat_count != 0 {
            self.repeat_count -= 1;
            self.offset = self.repeat_offset;
        }
        self.block_header = self.next_stream_byte(rom);
        self.drq = true;

        match self.block_header & 0xc0 {
            0x00 => {
                // Silence.
                self.clocks_left = 1024 * (i32::from(self.block_header & 0x3f) + 1);
                self.state = if self.block_header == 0 && self.first_valid_header {
                    ChipState::Idle
                } else {
                    ChipState::BlockHeader
                };
                self.sample = 0;
                self.adpcm_state = 0;
            }
            0x40 => {
                // 256 nibbles.
                self.adpcm_rate = (self.block_header & 0x3f) + 1;
                self.nibbles_left = 256;
                self.clocks_left = 36;
                self.state = ChipState::NibbleMsn;
            }
            0x80 => {
                // n nibbles.
                self.adpcm_rate = (self.block_header & 0x3f) + 1;
                self.clocks_left = 36;
                self.state = ChipState::NibbleCount;
            }
            _ => {
                // Repeat loop.
                self.repeat_count = (self.block_header & 7) + 1;
                self.repeat_offset = self.offset;
                self.clocks_left = 36;
                self.state = ChipState::BlockHeader;
            }
        }

        if self.block_header != 0 {
            self.first_valid_header = true;
        }
    }

    /// Shared tail of the MSN/LSN states: wait one nibble period, then the
    /// next nibble or, when the block is exhausted, the next block header.
    fn advance_nibble(&mut self, next: ChipState) {
        self.clocks_left = i32::from(self.adpcm_rate) * 4;
        self.nibbles_left = self.nibbles_left.wrapping_sub(1);
        self.state = if self.nibbles_left == 0 {
            ChipState::BlockHeader
        } else {
            next
        };
    }

    /// DAC input: the ADPCM accumulator while playing, 0 while idle.
    fn dac_level(&self) -> i16 {
        if self.state == ChipState::Idle {
            0
        } else {
            self.sample
        }
    }

    fn pending_capacity(&self) -> usize {
        (self.sample_rate / PENDING_SAMPLE_DIVISOR).max(1) as usize
    }

    /// Box-filters `clocks` chip clocks of the current DAC level into host samples.
    fn render(&mut self, mut clocks: u32) {
        let level = i64::from(self.dac_level());
        let clock = u64::from(self.clock_hz);
        let rate = u64::from(self.sample_rate);
        while clocks > 0 {
            let until_output = (clock - self.resample_phase).div_ceil(rate);
            let run = until_output.min(u64::from(clocks)) as u32;
            self.resample_sum += level * i64::from(run);
            self.resample_clocks += run;
            self.resample_phase += u64::from(run) * rate;
            clocks -= run;
            if self.resample_phase < clock {
                continue;
            }
            let average = self.resample_sum as f32 / self.resample_clocks as f32 * OUTPUT_SCALE;
            while self.resample_phase >= clock {
                self.resample_phase -= clock;
                if self.pending.len() == self.pending_capacity() {
                    self.pending.pop_front();
                }
                self.pending.push_back(average);
            }
            self.resample_sum = 0;
            self.resample_clocks = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RATE: u32 = 48_000;
    /// Slave-mode stream: last sample 0xff, dummy, address 0x12/0x34, dummy,
    /// "n nibbles" header at rate 16, count 15 (16 nibbles), 8 data bytes,
    /// end marker, and the answer to the DRQ the end header raises (ignored).
    const SLAVE_STREAM: [u8; 17] = [
        0xff, 0x00, 0x12, 0x34, 0x00, 0x8f, 0x0f, 0x77, 0x71, 0xfd, 0x29, 0x5c, 0x3a, 0x18, 0x90,
        0x00, 0x55,
    ];

    /// MAME `update_adpcm` applied by hand to a nibble sequence.
    fn decode_by_table(nibbles: &[u8]) -> (i16, i8) {
        let mut sample = 0_i16;
        let mut state = 0_i8;
        for nibble in nibbles {
            sample = sample.wrapping_add(STEP[state as usize][usize::from(*nibble)]);
            state = (state + STATE_TABLE[usize::from(*nibble)]).clamp(0, 15);
        }
        (sample, state)
    }

    fn slave_stream_nibbles() -> Vec<u8> {
        SLAVE_STREAM[7..15]
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 0x0f])
            .collect()
    }

    /// Plays `stream` in slave mode, answering each DRQ edge immediately.
    /// Returns every rendered sample and the (busy, accumulator) pair seen per clock.
    fn play_slave(chip: &mut Upd7759, stream: &[u8], clocks: u32) -> (Vec<f32>, Vec<(bool, i16)>) {
        let mut next = 0;
        let mut rendered = Vec::new();
        let mut trace = Vec::new();
        chip.md_w(false);
        for _ in 0..clocks {
            if chip.advance_clocks(1, &[]) > 0 {
                chip.port_w(stream[next]);
                next += 1;
            }
            trace.push((chip.busy_r(), chip.sample));
            let mut block = vec![0.0; chip.pending.len()];
            chip.write_samples(&mut block);
            rendered.extend(block);
        }
        (rendered, trace)
    }

    #[test]
    fn adpcm_decode_of_a_known_nibble_sequence_matches_mame_tables() {
        let mut chip = Upd7759::new(SAMPLE_RATE);
        // Hand-evaluated `upd775x_step` / `upd775x_state_table` walk:
        // 7:+10 s3, 7:+19 s6, 7:+33 s9, 0:+1 s8, 8:-1 s7, 15:-43 s10, 3:+19 s10, 1:+7 s9.
        let expected = [
            (10, 3),
            (29, 6),
            (62, 9),
            (63, 8),
            (62, 7),
            (19, 10),
            (38, 10),
            (45, 9),
        ];
        for (nibble, (sample, state)) in [7, 7, 7, 0, 8, 15, 3, 1].into_iter().zip(expected) {
            chip.update_adpcm(nibble);
            assert_eq!((chip.sample, chip.adpcm_state), (sample, state));
        }

        // The state index saturates at both ends of the table.
        let mut low = Upd7759::new(SAMPLE_RATE);
        low.update_adpcm(0);
        low.update_adpcm(9);
        assert_eq!((low.sample, low.adpcm_state), (0, 0));
        let mut high = Upd7759::new(SAMPLE_RATE);
        for _ in 0..7 {
            high.update_adpcm(7);
        }
        assert_eq!(high.adpcm_state, 15);
        assert_eq!(high.sample, 10 + 19 + 33 + 64 + 117 + 214 + 214);
    }

    #[test]
    fn drq_pulses_for_each_requested_byte_with_mame_timing() {
        let mut chip = Upd7759::new(SAMPLE_RATE);
        chip.md_w(false);
        assert!(!chip.busy_r());
        // START runs immediately, then FIRST_REQ waits 70 clocks.
        assert_eq!(chip.advance_clocks(69, &[]), 0);
        assert!(!chip.drq());
        assert_eq!(chip.advance_clocks(1, &[]), 1);
        assert!(chip.drq());
        assert_eq!(chip.advance_clocks(20, &[]), 0);
        assert!(chip.drq());
        assert_eq!(chip.advance_clocks(1, &[]), 0);
        assert!(!chip.drq());

        // LAST_SAMPLE latches the port 44 clocks after FIRST_REQ and requests again.
        chip.port_w(0xff);
        assert_eq!(chip.advance_clocks(22, &[]), 0);
        assert_eq!(chip.advance_clocks(1, &[]), 1);
        assert_eq!(chip.last_sample, 0xff);
        assert_eq!(chip.state, ChipState::DropDrq);
        assert_eq!(chip.post_drq_state, ChipState::Dummy1);
        assert_eq!(chip.drq_assertion_count(), 2);
    }

    #[test]
    fn slave_last_sample_below_0x10_returns_to_idle() {
        let mut chip = Upd7759::new(SAMPLE_RATE);
        chip.md_w(false);
        chip.port_w(0x0f);
        assert_eq!(chip.advance_clocks(70 + 44 + 28, &[]), 2);
        assert!(chip.busy_r());
        assert!(!chip.drq());
    }

    #[test]
    fn slave_mode_sequence_plays_nonzero_bounded_pcm_and_goes_idle() {
        let mut chip = Upd7759::new(SAMPLE_RATE);
        let (rendered, trace) = play_slave(&mut chip, &SLAVE_STREAM, 6_000);

        assert_eq!(chip.drq_assertion_count(), SLAVE_STREAM.len() as u64);
        assert_eq!(chip.offset, (0x12 << 9 | 0x34 << 1) + 1);
        assert_eq!(chip.adpcm_rate, 16);
        // Every nibble lands in the accumulator in order, 64 clocks apart.
        let nibbles = slave_stream_nibbles();
        let mut levels: Vec<i16> = trace.iter().map(|(_, sample)| *sample).collect();
        levels.dedup();
        let expected: Vec<i16> = (0..=nibbles.len())
            .map(|count| decode_by_table(&nibbles[..count]).0)
            .collect();
        assert_eq!(
            levels,
            expected.iter().copied().chain([0]).collect::<Vec<_>>()
        );
        // The 0x00 end header is a silence block: it clears the accumulator and state.
        assert_eq!((chip.sample, chip.adpcm_state), (0, 0));
        assert!(!trace[0].0);
        assert!(chip.busy_r());
        assert!(trace.last().unwrap().0);

        let peak = rendered.iter().copied().map(f32::abs).fold(0.0, f32::max);
        assert!(peak > 0.1, "peak {peak}");
        assert!(peak <= 1.0, "peak {peak}");
        // Idle output is silent even though the accumulator keeps its value.
        assert_eq!(rendered.last().copied(), Some(0.0));
        // 6000 clocks at 640 kHz = 450 samples at 48 kHz.
        assert_eq!(rendered.len(), 450);
    }

    #[test]
    fn stand_alone_mode_reads_the_rom_header_without_drq_edges() {
        // Header: last sample 0, "5a a5 69 55", sample 0 at word 0x0004 (byte 8),
        // then dummy byte, "n nibbles" header at rate 10, 4 nibbles, 2 bytes, end.
        let rom = [
            0x00, 0x5a, 0xa5, 0x69, 0x55, 0x00, 0x04, 0x00, 0x00, 0x89, 0x03, 0x77, 0x70, 0x00,
        ];
        let mut chip = Upd7759::new(SAMPLE_RATE);
        chip.port_w(0x00);
        chip.start_w(false);
        assert!(!chip.busy_r());
        let mut rendered = vec![0.0; 1];
        let mut peak = 0.0_f32;
        let mut edges = 0;
        let mut accumulator_peak = 0_i16;
        for _ in 0..3_000 {
            edges += chip.advance_clocks(1, &rom);
            accumulator_peak = accumulator_peak.max(chip.sample);
            if !chip.pending.is_empty() {
                chip.write_samples(&mut rendered);
                peak = peak.max(rendered[0].abs());
            }
        }
        assert_eq!(edges, 0);
        assert_eq!(chip.drq_assertion_count(), 0);
        assert!(chip.busy_r());
        assert_eq!(chip.offset as usize, rom.len());
        assert_eq!(accumulator_peak, decode_by_table(&[7, 7, 7, 0]).0);
        assert!(peak > 0.1);

        // `ST` only triggers on a falling edge.
        chip.start_w(false);
        assert!(chip.busy_r());
    }

    #[test]
    fn reset_falling_edge_aborts_playback_and_drops_drq() {
        let mut chip = Upd7759::new(SAMPLE_RATE);
        chip.md_w(false);
        chip.advance_clocks(71, &[]);
        assert!(chip.drq());
        chip.reset_w(false);
        assert!(chip.busy_r());
        assert!(!chip.drq());
        assert_eq!(chip.mode, ChipMode::StandAlone);

        // Held in reset, /MD edges do not start the engine.
        chip.md_w(true);
        chip.md_w(false);
        assert!(chip.busy_r());
        // /MD low while /RESET rises: still no sample, the edge was missed.
        chip.reset_w(true);
        assert!(chip.busy_r());
        chip.md_w(true);
        chip.md_w(false);
        assert!(!chip.busy_r());
    }

    #[test]
    fn resampler_emits_host_rate_averages_of_the_dac_level() {
        let mut chip = Upd7759::new(SAMPLE_RATE);
        chip.state = ChipState::BlockHeader;
        chip.clocks_left = MAX_STATE_CLOCKS;
        chip.sample = 128;
        chip.advance_clocks(40, &[]);
        let mut out = [0.0; 3];
        chip.write_samples(&mut out);
        assert_eq!(out, [0.5; 3]);
        // Underrun holds the DAC level; idle holds silence.
        let mut hold = [0.0; 2];
        chip.write_samples(&mut hold);
        assert_eq!(hold, [0.5; 2]);
        chip.state = ChipState::Idle;
        chip.write_samples(&mut hold);
        assert_eq!(hold, [0.0; 2]);

        let mut second = Upd7759::new(SAMPLE_RATE);
        second.advance_clocks(UPD7759_STANDARD_CLOCK_HZ, &[]);
        assert_eq!(second.pending.len(), second.pending_capacity());
    }

    #[test]
    fn validation_rejects_inconsistent_state() {
        let chip = Upd7759::new(SAMPLE_RATE);
        chip.validate_state(&chip.clone()).unwrap();

        type Corruption = (fn(&mut Upd7759), &'static str);
        let cases: [Corruption; 7] = [
            (|c| c.sample_rate = 44_100, "sample rate"),
            (|c| c.clock_hz = 320_000, "clock"),
            (|c| c.adpcm_state = 16, "ADPCM state"),
            (|c| c.drq = true, "DRQ level"),
            (|c| c.clocks_left = MAX_STATE_CLOCKS + 1, "clocks left"),
            (|c| c.nibbles_left = 257, "nibble count"),
            (|c| c.pending.push_back(f32::NAN), "pending sample"),
        ];
        for (corrupt, message) in cases {
            let mut candidate = chip.clone();
            corrupt(&mut candidate);
            let error = chip.validate_state(&candidate).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn serde_roundtrip_mid_sample_resumes_identically() {
        let mut chip = Upd7759::new(SAMPLE_RATE);
        chip.md_w(false);
        let mut next = 0;
        for _ in 0..900 {
            if chip.advance_clocks(1, &[]) > 0 {
                chip.port_w(SLAVE_STREAM[next]);
                next += 1;
            }
        }
        assert!(!chip.busy_r());

        let encoded = serde_json::to_vec(&chip).unwrap();
        let mut restored: Upd7759 = serde_json::from_slice(&encoded).unwrap();
        chip.validate_state(&restored).unwrap();
        assert_eq!(serde_json::to_vec(&restored).unwrap(), encoded);

        for _ in 0..3_000 {
            let original = chip.advance_clocks(1, &[]);
            assert_eq!(restored.advance_clocks(1, &[]), original);
            if original > 0 {
                chip.port_w(SLAVE_STREAM[next]);
                restored.port_w(SLAVE_STREAM[next]);
                next += 1;
            }
        }
        let mut a = vec![0.0; 400];
        let mut b = vec![0.0; 400];
        chip.write_samples(&mut a);
        restored.write_samples(&mut b);
        assert_eq!(a, b);
        assert!(chip.busy_r() && restored.busy_r());
    }
}
