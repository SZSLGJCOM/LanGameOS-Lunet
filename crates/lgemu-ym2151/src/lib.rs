//! Shared Yamaha YM2151 (OPM) model for LanGame emulator boards.
//!
//! The chip owns its register file, a bounded FM voice model, the noise
//! generator and LFO ([`noise_lfo`], integer-exact with MAME's ymfm), and the
//! two programmable timers. Boards feed register writes, advance the timers in
//! chip clock cycles, and pull samples at the configured output
//! sample rate. [`Ym2151FrameRenderer`] and [`Ym2151StereoFrameRenderer`]
//! apply register writes at the writing CPU's position in the video frame.
//! Voices use fixed-point arithmetic with 10.16 phase, Q16 envelopes,
//! integer sine and pitch tables, and a 16-bit stereo DAC.
//! [`Ym2151::write_stereo_i16`] exposes the YM3012 stereo pair; [`Ym2151::write_samples`]
//! remains the mono `f32` compatibility path (mean of L/R at the historical
//! carrier scale) so existing boards keep compiling. As on the chip (and in ymfm)
//! the voices run at the FM sample rate, chip clock / 64; each output sample is
//! the mean of the FM samples that fall within it. The chip clock scales note pitch and is part of the
//! validated save state; timer periods are counted in chip cycles, so boards
//! whose CPU clock differs from the chip clock convert elapsed time first.
//! [`speaker`] is MAME's speaker stage for the boards that route the chip:
//! route gains in MAME stream units, summed and clamped like MAME's output.

mod frame;
mod noise_lfo;
pub mod speaker;
mod tables;
mod voice;

pub use frame::{Ym2151FrameRenderer, Ym2151StereoFrameRenderer};
use noise_lfo::{LFO_AM_DEPTH_REGISTER, LFO_PM_DEPTH_REGISTER, NoiseLfo};
use serde::{Deserialize, Serialize};
use tables::PHASE_PERIOD;
use voice::{GAIN_ONE, PhaseStepCache, SINE_PEAK_I, stereo_to_mono_f32};

const REG_COUNT: usize = 256;
const CHANNEL_COUNT: usize = 8;
const OPERATORS_PER_CHANNEL: usize = 4;
const OPERATOR_COUNT: usize = CHANNEL_COUNT * OPERATORS_PER_CHANNEL;
const OPERATOR_REGISTER_OFFSETS: [usize; OPERATORS_PER_CHANNEL] = [0, 16, 8, 24];
const TIMER_A_STATUS: u8 = 0x01;
const TIMER_B_STATUS: u8 = 0x02;
const TIMER_STATUS_MASK: u8 = TIMER_A_STATUS | TIMER_B_STATUS;
const TIMER_A_LOAD: u8 = 0x01;
const TIMER_B_LOAD: u8 = 0x02;
const TIMER_A_ENABLE: u8 = 0x04;
const TIMER_B_ENABLE: u8 = 0x08;
const TIMER_A_CLEAR: u8 = 0x10;
const TIMER_B_CLEAR: u8 = 0x20;
const ENVELOPE_OFF: u8 = 0;
const ENVELOPE_ATTACK: u8 = 1;
const ENVELOPE_DECAY: u8 = 2;
const ENVELOPE_SUSTAIN: u8 = 3;
const ENVELOPE_RELEASE: u8 = 4;
/// Chip clocks per FM sample: envelopes, phases, the noise generator and the
/// LFO step once per FM sample.
const FM_CLOCKS_PER_SAMPLE: u64 = 64;
/// Common YM2151 master clock (NTSC colour burst), used by CPS-1 boards.
pub const YM2151_CLOCK_HZ: u32 = 3_579_545;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ym2151 {
    #[serde(with = "byte_table")]
    regs: [u8; REG_COUNT],
    /// Operator phase in 10.16 units (10-bit hardware index + 16-bit fraction).
    phase: [u32; OPERATOR_COUNT],
    /// Operator envelope in Q16 linear gain (`0..=65536`).
    envelope: [i32; OPERATOR_COUNT],
    envelope_stage: [u8; OPERATOR_COUNT],
    key_on: [u8; CHANNEL_COUNT],
    /// Operator 1 feedback history, in sine units.
    feedback_history: [[i32; 2]; CHANNEL_COUNT],
    noise_lfo: NoiseLfo,
    /// Chip clocks toward the next FM sample, in units of 1 / `sample_rate`.
    fm_clock_phase: u64,
    /// Latest FM stereo sample, repeated while no FM sample completes (output
    /// rates above chip clock / 64).
    fm_stereo: [i16; 2],
    timer_a_remaining: u32,
    timer_b_remaining: u32,
    timer_a_running: bool,
    timer_b_running: bool,
    status: u8,
    irq_assertions: u64,
    sample_rate: u32,
    chip_clock: u32,
    /// Memo of each operator's phase step, a pure function of registers that
    /// change only on writes; not machine state, so never serialized.
    #[serde(skip)]
    phase_steps: PhaseStepCache,
}

impl Ym2151 {
    /// Creates a chip clocked at [`YM2151_CLOCK_HZ`].
    pub fn new(sample_rate: u32) -> Self {
        Self::with_clock(sample_rate, YM2151_CLOCK_HZ)
    }

    /// Creates a chip driven by `clock_hz`; pitch scales relative to [`YM2151_CLOCK_HZ`].
    pub fn with_clock(sample_rate: u32, clock_hz: u32) -> Self {
        let mut regs = [0; REG_COUNT];
        regs[0x20..0x20 + CHANNEL_COUNT].fill(0xc0);
        Self {
            regs,
            phase: [0; OPERATOR_COUNT],
            envelope: [0; OPERATOR_COUNT],
            envelope_stage: [ENVELOPE_OFF; OPERATOR_COUNT],
            key_on: [0; CHANNEL_COUNT],
            feedback_history: [[0; 2]; CHANNEL_COUNT],
            noise_lfo: NoiseLfo::default(),
            fm_clock_phase: 0,
            fm_stereo: [0; 2],
            timer_a_remaining: 0,
            timer_b_remaining: 0,
            timer_a_running: false,
            timer_b_running: false,
            status: 0,
            irq_assertions: 0,
            sample_rate,
            chip_clock: clock_hz,
            phase_steps: PhaseStepCache::default(),
        }
    }

    pub fn write(&mut self, reg: u8, value: u8) {
        match usize::from(reg) {
            // AM and PM depth share 0x19 (D7 selects PM); like ymfm, PM depth
            // is kept in the otherwise unused 0x1A.
            LFO_AM_DEPTH_REGISTER => {
                self.regs[LFO_AM_DEPTH_REGISTER + usize::from(value >> 7)] = value;
            }
            LFO_PM_DEPTH_REGISTER => {}
            index => self.regs[index] = value,
        }
        match reg {
            0x08 => self.write_key_on(value),
            0x14 => self.write_timer_control(value),
            _ => {}
        }
    }

    pub fn read_status(&self) -> u8 {
        self.status
    }

    /// Last value written to `reg`; 0x19 holds the last AM depth write and
    /// 0x1A the last PM depth write (a 0x19 write with D7 set).
    pub fn register(&self, reg: u8) -> u8 {
        self.regs[usize::from(reg)]
    }

    pub fn irq_active(&self) -> bool {
        self.status & TIMER_STATUS_MASK != 0
    }

    pub fn irq_assertion_count(&self) -> u64 {
        self.irq_assertions
    }

    pub fn cycles_until_timer_event(&self) -> Option<u32> {
        [
            self.timer_a_running.then_some(self.timer_a_remaining),
            self.timer_b_running.then_some(self.timer_b_remaining),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub fn advance_cycles(&mut self, cycles: u32) {
        if cycles == 0 {
            return;
        }

        let irq_was_active = self.irq_active();
        let timer_a_period = self.timer_a_period();
        let timer_b_period = self.timer_b_period();
        if self.timer_a_running
            && Self::advance_timer(&mut self.timer_a_remaining, timer_a_period, cycles)
            && self.regs[0x14] & TIMER_A_ENABLE != 0
        {
            self.status |= TIMER_A_STATUS;
        }
        if self.timer_b_running
            && Self::advance_timer(&mut self.timer_b_remaining, timer_b_period, cycles)
            && self.regs[0x14] & TIMER_B_ENABLE != 0
        {
            self.status |= TIMER_B_STATUS;
        }
        self.count_irq_rising_edge(irq_was_active);
    }

    fn write_key_on(&mut self, value: u8) {
        let channel = usize::from(value & 0x07);
        let next_mask = (value >> 3) & 0x0F;
        let previous_mask = self.key_on[channel];
        self.key_on[channel] = next_mask;

        for operator in 0..OPERATORS_PER_CHANNEL {
            let mask = 1 << operator;
            let index = Self::operator_index(channel, operator);
            match (previous_mask & mask != 0, next_mask & mask != 0) {
                (false, true) => {
                    self.phase[index] = 0;
                    self.envelope[index] = 0;
                    self.envelope_stage[index] = ENVELOPE_ATTACK;
                }
                (true, false) => self.envelope_stage[index] = ENVELOPE_RELEASE,
                _ => {}
            }
        }
    }

    fn write_timer_control(&mut self, value: u8) {
        let irq_was_active = self.irq_active();
        if value & TIMER_A_CLEAR != 0 {
            self.status &= !TIMER_A_STATUS;
        }
        if value & TIMER_B_CLEAR != 0 {
            self.status &= !TIMER_B_STATUS;
        }

        if value & TIMER_A_LOAD != 0 {
            if !self.timer_a_running {
                self.timer_a_remaining = self.timer_a_period();
                self.timer_a_running = true;
            }
        } else {
            self.timer_a_remaining = 0;
            self.timer_a_running = false;
        }
        if value & TIMER_B_LOAD != 0 {
            if !self.timer_b_running {
                self.timer_b_remaining = self.timer_b_period();
                self.timer_b_running = true;
            }
        } else {
            self.timer_b_remaining = 0;
            self.timer_b_running = false;
        }
        self.count_irq_rising_edge(irq_was_active);
    }

    fn count_irq_rising_edge(&mut self, irq_was_active: bool) {
        if !irq_was_active && self.irq_active() {
            self.irq_assertions = self.irq_assertions.saturating_add(1);
        }
    }

    fn advance_timer(remaining: &mut u32, period: u32, cycles: u32) -> bool {
        if cycles < *remaining {
            *remaining -= cycles;
            return false;
        }

        let after_first_expiry = cycles - *remaining;
        let remainder = after_first_expiry % period;
        *remaining = if remainder == 0 {
            period
        } else {
            period - remainder
        };
        true
    }

    fn timer_a_period(&self) -> u32 {
        let value = (u32::from(self.regs[0x10]) << 2) | u32::from(self.regs[0x11] & 0x03);
        (1024 - value) * 64
    }

    fn timer_b_period(&self) -> u32 {
        (256 - u32::from(self.regs[0x12])) * 1024
    }

    pub fn validate_state(&self, candidate: &Self) -> Result<(), String> {
        if candidate.sample_rate == 0 || candidate.sample_rate != self.sample_rate {
            return Err(format!(
                "YM2151 state sample rate {} does not match runtime {}",
                candidate.sample_rate, self.sample_rate
            ));
        }
        if candidate.chip_clock != self.chip_clock {
            return Err(format!(
                "YM2151 state chip clock {} does not match runtime {}",
                candidate.chip_clock, self.chip_clock
            ));
        }
        if candidate.status & !TIMER_STATUS_MASK != 0 {
            return Err("YM2151 state has invalid status bits".to_owned());
        }
        candidate.noise_lfo.validate()?;
        if candidate.fm_clock_phase >= candidate.fm_sample_period() {
            return Err("YM2151 state has an invalid FM sample phase".to_owned());
        }
        if candidate.fm_stereo[0].unsigned_abs() as i32 > 32_767
            || candidate.fm_stereo[1].unsigned_abs() as i32 > 32_767
        {
            return Err(format!(
                "YM2151 state has invalid FM sample {:?}",
                candidate.fm_stereo
            ));
        }

        for (operator, phase) in candidate.phase.iter().copied().enumerate() {
            if phase >= PHASE_PERIOD {
                return Err(format!(
                    "YM2151 state operator {operator} has invalid phase {phase}"
                ));
            }
        }
        for (operator, envelope) in candidate.envelope.iter().copied().enumerate() {
            if !(0..=GAIN_ONE).contains(&envelope) {
                return Err(format!(
                    "YM2151 state operator {operator} has invalid envelope {envelope}"
                ));
            }
            let stage = candidate.envelope_stage[operator];
            if stage > ENVELOPE_RELEASE {
                return Err(format!(
                    "YM2151 state operator {operator} has invalid envelope stage {stage}"
                ));
            }
            let channel = operator / OPERATORS_PER_CHANNEL;
            let slot = operator % OPERATORS_PER_CHANNEL;
            let keyed = candidate.key_on[channel] & (1 << slot) != 0;
            if !keyed && (ENVELOPE_ATTACK..=ENVELOPE_SUSTAIN).contains(&stage) {
                return Err(format!(
                    "YM2151 state operator {operator} has a keyed-on envelope stage"
                ));
            }
        }
        for (channel, mask) in candidate.key_on.iter().copied().enumerate() {
            if mask & !0x0F != 0 {
                return Err(format!(
                    "YM2151 state channel {channel} has invalid key-on bits"
                ));
            }
        }
        for (channel, history) in candidate.feedback_history.iter().enumerate() {
            for (slot, sample) in history.iter().copied().enumerate() {
                if !(-SINE_PEAK_I..=SINE_PEAK_I).contains(&sample) {
                    return Err(format!(
                        "YM2151 state channel {channel} feedback sample {slot} is invalid"
                    ));
                }
            }
        }

        candidate.validate_timer_state(
            "A",
            candidate.timer_a_running,
            candidate.timer_a_remaining,
            TIMER_A_LOAD,
            candidate.timer_a_period(),
        )?;
        candidate.validate_timer_state(
            "B",
            candidate.timer_b_running,
            candidate.timer_b_remaining,
            TIMER_B_LOAD,
            candidate.timer_b_period(),
        )
    }

    fn validate_timer_state(
        &self,
        name: &str,
        running: bool,
        remaining: u32,
        load_mask: u8,
        period: u32,
    ) -> Result<(), String> {
        if running != (self.regs[0x14] & load_mask != 0) {
            return Err(format!(
                "YM2151 timer {name} running state does not match control register"
            ));
        }
        if running && !(1..=period).contains(&remaining) {
            return Err(format!(
                "YM2151 timer {name} has invalid remaining cycles {remaining}"
            ));
        }
        if !running && remaining != 0 {
            return Err(format!(
                "YM2151 timer {name} is stopped with remaining cycles"
            ));
        }
        Ok(())
    }

    /// Downmix the same resampled integer DAC pair heard on a stereo board.
    /// Converting before the integer average would produce different PCM.
    pub fn write_samples(&mut self, output: &mut [f32]) {
        let period = self.fm_sample_period();
        for output_sample in output {
            *output_sample = stereo_to_mono_f32(self.next_dac_pair(period));
        }
    }

    /// Fills `output` with the 16-bit YM3012 L/R pair at the configured
    /// sample rate. Each output sample is the integer mean of the FM samples
    /// completed within it, or the held previous sample when none complete.
    pub fn write_stereo_i16(&mut self, output: &mut [[i16; 2]]) {
        let period = self.fm_sample_period();
        for output_sample in output {
            *output_sample = self.next_dac_pair(period);
        }
    }

    fn next_dac_pair(&mut self, period: u64) -> [i16; 2] {
        self.fm_clock_phase += u64::from(self.chip_clock);
        let (mut left, mut right, mut count) = (0_i32, 0_i32, 0_i32);
        while self.fm_clock_phase >= period {
            self.fm_clock_phase -= period;
            self.fm_stereo = self.clock_fm_sample_stereo();
            left += i32::from(self.fm_stereo[0]);
            right += i32::from(self.fm_stereo[1]);
            count += 1;
        }
        if count == 0 {
            self.fm_stereo
        } else {
            [(left / count) as i16, (right / count) as i16]
        }
    }

    /// One FM sample in units of 1 / `sample_rate` chip clocks.
    fn fm_sample_period(&self) -> u64 {
        FM_CLOCKS_PER_SAMPLE * u64::from(self.sample_rate.max(1))
    }

    const fn operator_index(channel: usize, operator: usize) -> usize {
        channel * OPERATORS_PER_CHANNEL + operator
    }

    #[cfg(test)]
    pub fn generate_samples(&mut self, count: usize) -> Vec<f32> {
        let mut output = vec![0.0; count];
        self.write_samples(&mut output);
        output
    }

    #[cfg(test)]
    pub fn generate_stereo_i16(&mut self, count: usize) -> Vec<[i16; 2]> {
        let mut output = vec![[0; 2]; count];
        self.write_stereo_i16(&mut output);
        output
    }
}

/// Serde adapter for fixed-size byte tables such as the 256-byte register
/// file (serde derives arrays only up to 32 elements).
///
/// Length-prefixed byte sequence, matching the CPS-1 save-state layout of
/// the register file.
mod byte_table {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, const N: usize>(
        bytes: &[u8; N],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        bytes.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        deserializer: D,
    ) -> Result<[u8; N], D::Error> {
        let bytes = <Vec<u8>>::deserialize(deserializer)?;
        bytes.try_into().map_err(|bytes: Vec<u8>| {
            serde::de::Error::invalid_length(bytes.len(), &"a fixed-size YM2151 byte table")
        })
    }
}

#[cfg(test)]
mod tests;
