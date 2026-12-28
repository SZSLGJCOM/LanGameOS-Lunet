//! uPD4990A serial real-time clock wired to the MVS I/O block.
//!
//! The board ties C0-C2 high, so commands arrive serially: every CLK rising
//! edge shifts DATA IN into a 4-bit command register, and STB latches it.
//! In shift mode the command register's outgoing bit continues into the
//! 48-bit time shift register. The main CPU observes TP on bit 6 and
//! DATA OUT on bit 7 of `REG_STATUS_A` (0x320001).
//!
//! Time advances from the caller-supplied 12 MHz main-CPU clock, so the RTC
//! is deterministic for replay and save states.

/// Main CPU clock that drives RTC time.
pub const MVS_RTC_INPUT_CLOCK_HZ: u64 = 12_000_000;

const SHIFT_BYTES: usize = 6;
const MODE_REGISTER_HOLD: u8 = 0x0;
const MODE_SHIFT: u8 = 0x1;
const MODE_TIME_SET: u8 = 0x2;
const MODE_TIME_READ: u8 = 0x3;
const MODE_TP_64HZ: u8 = 0x4;
const MODE_TP_4096HZ: u8 = 0x7;
const MODE_TP_1S: u8 = 0x8;
const MODE_TP_60S: u8 = 0xb;
const MODE_INTERVAL_RESET: u8 = 0xc;
const MODE_INTERVAL_RUN: u8 = 0xd;
const MODE_INTERVAL_STOP: u8 = 0xe;

/// Calendar fields: BCD sec, min, hour, day; binary month<<4|weekday; BCD year.
pub type NeoGeoMvsRtcTime = [u8; SHIFT_BYTES];

/// Default deterministic power-on time: 2026-01-01 (Thursday) 00:00:00.
pub const MVS_RTC_DEFAULT_TIME: NeoGeoMvsRtcTime = [0x00, 0x00, 0x00, 0x01, 0x14, 0x26];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum DataOut {
    OneHertz,
    ShiftLsb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum TpSource {
    /// Square wave with this half-period in input-clock cycles.
    Square { half_period: u64 },
    /// Interval timer with this half-period; it may be stopped.
    Interval { half_period: u64, running: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NeoGeoMvsRtc {
    time: NeoGeoMvsRtcTime,
    shift: [u8; SHIFT_BYTES],
    command: u8,
    mode: u8,
    data_in: bool,
    clk: bool,
    stb: bool,
    data_out: DataOut,
    tp: TpSource,
    tp_phase: u64,
    second_phase: u64,
}

impl Default for NeoGeoMvsRtc {
    fn default() -> Self {
        Self::with_time(MVS_RTC_DEFAULT_TIME)
    }
}

impl NeoGeoMvsRtc {
    pub fn with_time(time: NeoGeoMvsRtcTime) -> Self {
        Self {
            time,
            shift: [0; SHIFT_BYTES],
            command: 0,
            mode: MODE_REGISTER_HOLD,
            data_in: false,
            clk: false,
            stb: false,
            data_out: DataOut::OneHertz,
            tp: TpSource::Square {
                half_period: square_half_period(64),
            },
            tp_phase: 0,
            second_phase: 0,
        }
    }

    pub fn time(&self) -> NeoGeoMvsRtcTime {
        self.time
    }

    /// Input-clock phase within the current second, in `[0, MVS_RTC_INPUT_CLOCK_HZ)`.
    pub fn second_phase(&self) -> u64 {
        self.second_phase
    }

    /// True when calendar fields use valid BCD ranges, month 1-12, and weekday 0-6.
    pub fn time_is_valid(time: NeoGeoMvsRtcTime) -> bool {
        let [sec, min, hour, day, month_weekday, year] = time;
        let month = month_weekday >> 4;
        let weekday = month_weekday & 0x0f;
        is_bcd(sec)
            && from_bcd(sec) <= 59
            && is_bcd(min)
            && from_bcd(min) <= 59
            && is_bcd(hour)
            && from_bcd(hour) <= 23
            && (1..=12).contains(&month)
            && weekday <= 6
            && is_bcd(year)
            && from_bcd(year) <= 99
            && is_bcd(day)
            && day >= 0x01
            && from_bcd(day) <= from_bcd(days_in_month(month, year))
    }

    /// Host calendar write. Clears the serial/command state like [`Self::with_time`].
    pub fn set_time(&mut self, time: NeoGeoMvsRtcTime) -> Result<(), String> {
        self.set_time_and_second_phase(time, 0)
    }

    /// Host calendar write that also restores the sub-second input-clock phase.
    pub fn set_time_and_second_phase(
        &mut self,
        time: NeoGeoMvsRtcTime,
        second_phase: u64,
    ) -> Result<(), String> {
        if !Self::time_is_valid(time) {
            return Err(format!("invalid uPD4990A calendar fields: {time:?}"));
        }
        if second_phase >= MVS_RTC_INPUT_CLOCK_HZ {
            return Err(format!(
                "uPD4990A second phase {second_phase} must be below {MVS_RTC_INPUT_CLOCK_HZ} input clocks"
            ));
        }
        *self = Self::with_time(time);
        self.second_phase = second_phase;
        Ok(())
    }

    pub(crate) fn valid_state(&self) -> bool {
        let half = match self.tp {
            TpSource::Square { half_period } | TpSource::Interval { half_period, .. } => {
                half_period
            }
        };
        self.command <= 0xf
            && self.mode <= 0xf
            && half > 0
            && self.tp_phase < 2 * half
            && self.second_phase < MVS_RTC_INPUT_CLOCK_HZ
    }

    /// Applies one write to the RTC control latch (DATA, CLK, STB in bits 0-2).
    pub fn write_control(&mut self, value: u8) {
        self.data_in = value & 1 != 0;
        let clk = value & 2 != 0;
        let stb = value & 4 != 0;
        if clk && !self.clk {
            self.clock_rising();
        }
        if stb && !self.stb {
            self.strobe_rising();
        }
        self.clk = clk;
        self.stb = stb;
    }

    /// TP output level.
    pub fn tp(&self) -> bool {
        let half = match self.tp {
            TpSource::Square { half_period } | TpSource::Interval { half_period, .. } => {
                half_period
            }
        };
        self.tp_phase < half
    }

    /// DATA OUT level.
    pub fn data_out(&self) -> bool {
        match self.data_out {
            DataOut::OneHertz => self.second_phase < MVS_RTC_INPUT_CLOCK_HZ / 2,
            DataOut::ShiftLsb => self.shift[0] & 1 != 0,
        }
    }

    /// Advances calendar time and TP by main-CPU cycles.
    pub fn advance(&mut self, cycles: u64) {
        let tp_running = match self.tp {
            TpSource::Square { .. } => true,
            TpSource::Interval { running, .. } => running,
        };
        if tp_running {
            let half = match self.tp {
                TpSource::Square { half_period } | TpSource::Interval { half_period, .. } => {
                    half_period
                }
            };
            // Called per 68000 instruction: skip the divide unless the TP period wrapped.
            let phase = self.tp_phase + cycles;
            let period = 2 * half;
            self.tp_phase = if phase < period {
                phase
            } else {
                phase % period
            };
        }
        let total = self.second_phase + cycles;
        for _ in 0..total / MVS_RTC_INPUT_CLOCK_HZ {
            self.tick_second();
        }
        self.second_phase = total % MVS_RTC_INPUT_CLOCK_HZ;
    }

    fn clock_rising(&mut self) {
        let out = self.command & 1;
        self.command = (self.command >> 1) | (u8::from(self.data_in) << 3);
        if self.mode == MODE_SHIFT {
            let mut carry = out;
            for byte in self.shift.iter_mut().rev() {
                let next = *byte & 1;
                *byte = (*byte >> 1) | (carry << 7);
                carry = next;
            }
        }
    }

    fn strobe_rising(&mut self) {
        self.mode = self.command;
        match self.command {
            MODE_REGISTER_HOLD => self.data_out = DataOut::OneHertz,
            MODE_SHIFT => self.data_out = DataOut::ShiftLsb,
            MODE_TIME_SET => {
                self.time = self.shift;
                self.second_phase = 0;
                self.data_out = DataOut::ShiftLsb;
            }
            MODE_TIME_READ => {
                self.shift = self.time;
                self.data_out = DataOut::OneHertz;
            }
            MODE_TP_64HZ..=MODE_TP_4096HZ => {
                const HZ: [u64; 4] = [64, 256, 2048, 4096];
                self.tp = TpSource::Square {
                    half_period: square_half_period(HZ[usize::from(self.command - MODE_TP_64HZ)]),
                };
                self.tp_phase = 0;
            }
            MODE_TP_1S..=MODE_TP_60S => {
                const SECONDS: [u64; 4] = [1, 10, 30, 60];
                let seconds = SECONDS[usize::from(self.command - MODE_TP_1S)];
                self.tp = TpSource::Interval {
                    half_period: seconds * MVS_RTC_INPUT_CLOCK_HZ / 2,
                    running: true,
                };
                self.tp_phase = 0;
            }
            MODE_INTERVAL_RESET => self.tp_phase = 0,
            MODE_INTERVAL_RUN | MODE_INTERVAL_STOP => {
                if let TpSource::Interval { running, .. } = &mut self.tp {
                    *running = self.command == MODE_INTERVAL_RUN;
                }
            }
            _ => {} // Test mode accelerates internal counters; not used by the BIOS.
        }
    }

    fn tick_second(&mut self) {
        let [sec, min, hour, day, month_weekday, year] = &mut self.time;
        if !bcd_increment(sec, 0x59, 0x00) || !bcd_increment(min, 0x59, 0x00) {
            return;
        }
        if !bcd_increment(hour, 0x23, 0x00) {
            return;
        }
        let weekday = (*month_weekday & 0x0f) % 7;
        let mut month = *month_weekday >> 4;
        *month_weekday = (month << 4) | ((weekday + 1) % 7);
        if !bcd_increment(day, days_in_month(month, *year), 0x01) {
            return;
        }
        if month >= 12 {
            month = 1;
            bcd_increment(year, 0x99, 0x00);
        } else {
            month += 1;
        }
        *month_weekday = (month << 4) | (*month_weekday & 0x0f);
    }
}

fn square_half_period(hz: u64) -> u64 {
    MVS_RTC_INPUT_CLOCK_HZ / (2 * hz)
}

fn is_bcd(value: u8) -> bool {
    (value & 0x0f) <= 9 && (value >> 4) <= 9
}

fn from_bcd(value: u8) -> u8 {
    (value >> 4) * 10 + (value & 0x0f)
}

fn to_bcd(value: u8) -> u8 {
    ((value / 10) << 4) | (value % 10)
}

/// Increments a BCD field; returns true when it wrapped from `max` to `min`.
fn bcd_increment(field: &mut u8, max: u8, min: u8) -> bool {
    if *field >= max {
        *field = min;
        return true;
    }
    *field = to_bcd(from_bcd(*field) + 1);
    false
}

/// Months are binary (1-12) on the uPD4990A; days and years are BCD.
fn days_in_month(month: u8, year_bcd: u8) -> u8 {
    match month {
        2 if from_bcd(year_bcd).is_multiple_of(4) => 0x29,
        2 => 0x28,
        4 | 6 | 9 | 11 => 0x30,
        _ => 0x31,
    }
}

#[cfg(test)]
#[path = "rtc_tests.rs"]
mod tests;
