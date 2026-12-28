//! One FM operator (ymfm `fm_operator`) specialised for OPN2 registers.

use serde::{Deserialize, Serialize};

use crate::regs::Registers;
use crate::tables::{abs_sin_attenuation, attenuation_increment, attenuation_to_volume, detune_adjustment};

pub(crate) const EG_QUIET: u32 = 0x380;
pub(crate) const EG_ATTACK: usize = 1;
pub(crate) const EG_DECAY: usize = 2;
pub(crate) const EG_SUSTAIN: usize = 3;
pub(crate) const EG_RELEASE: usize = 4;
const PHASE_STEP_DYNAMIC: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Cache {
    phase_step: u32,
    total_level: u32,
    block_freq: u32,
    detune: i32,
    multiple: u32,
    eg_sustain: u32,
    eg_rate: [u32; 6],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Operator {
    choffs: u32,
    opoffs: u32,
    phase: u32,
    env_attenuation: u32,
    env_state: usize,
    ssg_inverted: bool,
    key_state: u32,
    keyon_live: u32,
    cache: Cache,
}

fn effective_rate(rawrate: u32, ksr: u32) -> u32 {
    if rawrate == 0 { 0 } else { (rawrate + ksr).min(63) }
}

impl Operator {
    pub(crate) fn valid(&self, channel: u32, slot: u32) -> bool {
        self.choffs == channel && self.opoffs == slot
            && (EG_ATTACK..=EG_RELEASE).contains(&self.env_state)
            && self.env_attenuation <= 0x3ff && self.key_state <= 1 && self.keyon_live <= 1
    }

    pub(crate) fn new(choffs: u32, opoffs: u32) -> Self {
        Self {
            choffs,
            opoffs,
            phase: 0,
            env_attenuation: 0x3ff,
            env_state: EG_RELEASE,
            ssg_inverted: false,
            key_state: 0,
            keyon_live: 0,
            cache: Cache::default(),
        }
    }

    pub(crate) fn phase(&self) -> u32 {
        self.phase >> 10
    }

    pub(crate) fn keyonoff(&mut self, on: u32) {
        self.keyon_live = (self.keyon_live & !1) | (on & 1);
    }

    /// `fm_operator::prepare`: refresh the cache, latch the key state, and
    /// report whether the operator still makes sound.
    pub(crate) fn prepare(&mut self, regs: &Registers) -> bool {
        self.cache_operator_data(regs);
        self.clock_keystate(u32::from(self.keyon_live != 0), regs);
        self.env_state != EG_RELEASE || self.env_attenuation < EG_QUIET
    }

    /// `opn_registers_base::cache_operator_data`.
    fn cache_operator_data(&mut self, regs: &Registers) {
        let (choffs, opoffs) = (self.choffs, self.opoffs);
        let mut block_freq = regs.ch_block_freq(choffs);
        if regs.multi_freq() && choffs == 2 {
            match opoffs {
                2 => block_freq = regs.multi_block_freq(1),
                10 => block_freq = regs.multi_block_freq(2),
                6 => block_freq = regs.multi_block_freq(0),
                _ => {}
            }
        }
        let c = &mut self.cache;
        c.block_freq = block_freq;
        let mut keycode = ((block_freq >> 10) & 0xf) << 1;
        keycode |= (0xfe80 >> ((block_freq >> 7) & 0xf)) & 1;
        c.detune = detune_adjustment(regs.op_byte(0x30, 4, 3, opoffs), keycode);
        c.multiple = regs.op_byte(0x30, 0, 4, opoffs) * 2;
        if c.multiple == 0 {
            c.multiple = 1;
        }
        c.phase_step = if !regs.lfo_enable() || regs.ch_lfo_pm_sens(choffs) == 0 {
            compute_phase_step(regs, choffs, c, 0)
        } else {
            PHASE_STEP_DYNAMIC
        };
        c.total_level = regs.op_byte(0x40, 0, 7, opoffs) << 3;
        let sl = regs.op_byte(0x80, 4, 4, opoffs);
        c.eg_sustain = (sl | ((sl + 1) & 0x10)) << 5;
        let ksrval = keycode >> (regs.op_byte(0x50, 6, 2, opoffs) ^ 3);
        c.eg_rate[EG_ATTACK] = effective_rate(regs.op_byte(0x50, 0, 5, opoffs) * 2, ksrval);
        c.eg_rate[EG_DECAY] = effective_rate(regs.op_byte(0x60, 0, 5, opoffs) * 2, ksrval);
        c.eg_rate[EG_SUSTAIN] = effective_rate(regs.op_byte(0x70, 0, 5, opoffs) * 2, ksrval);
        c.eg_rate[EG_RELEASE] = effective_rate(regs.op_byte(0x80, 0, 4, opoffs) * 4 + 2, ksrval);
    }

    fn ssg_enable(&self, regs: &Registers) -> bool {
        regs.op_byte(0x90, 3, 1, self.opoffs) != 0
    }

    fn ssg_mode(&self, regs: &Registers) -> u32 {
        regs.op_byte(0x90, 0, 3, self.opoffs)
    }

    pub(crate) fn clock(&mut self, regs: &Registers, env_counter: u32, lfo_raw_pm: i32) {
        if self.ssg_enable(regs) {
            self.clock_ssg_eg_state(regs);
        } else {
            self.ssg_inverted = false;
        }
        if env_counter & 3 == 0 {
            self.clock_envelope(regs, env_counter >> 2);
        }
        let mut step = self.cache.phase_step;
        if step == PHASE_STEP_DYNAMIC {
            step = compute_phase_step(regs, self.choffs, &self.cache, lfo_raw_pm);
        }
        self.phase = self.phase.wrapping_add(step);
    }

    pub(crate) fn compute_volume(&self, regs: &Registers, phase: u32, am_offset: u32) -> i32 {
        if self.env_attenuation > EG_QUIET {
            return 0;
        }
        let index = phase & 0x3ff;
        let sin = abs_sin_attenuation(index) | (((index >> 9) & 1) << 15);
        let env = self.envelope_attenuation(regs, am_offset) << 2;
        let result = attenuation_to_volume((sin & 0x7fff) + env) as i32;
        if sin & 0x8000 != 0 { -result } else { result }
    }

    fn start_attack(&mut self, regs: &Registers, is_restart: bool) {
        if self.env_state == EG_ATTACK {
            return;
        }
        self.env_state = EG_ATTACK;
        if !is_restart {
            self.ssg_inverted = self.ssg_enable(regs) && (self.ssg_mode(regs) & 4) != 0;
            self.phase = 0;
        }
        if self.cache.eg_rate[EG_ATTACK] >= 62 {
            self.env_attenuation = 0;
        }
    }

    fn start_release(&mut self) {
        if self.env_state >= EG_RELEASE {
            return;
        }
        self.env_state = EG_RELEASE;
        if self.ssg_inverted {
            self.env_attenuation = 0x200u32.wrapping_sub(self.env_attenuation) & 0x3ff;
            self.ssg_inverted = false;
        }
    }

    fn clock_keystate(&mut self, keystate: u32, regs: &Registers) {
        if keystate ^ self.key_state != 0 {
            self.key_state = keystate;
            if keystate != 0 {
                self.start_attack(regs, false);
            } else {
                self.start_release();
            }
        }
    }

    fn clock_ssg_eg_state(&mut self, regs: &Registers) {
        if self.env_attenuation & 0x200 == 0 {
            return;
        }
        let mode = self.ssg_mode(regs);
        if mode & 1 != 0 {
            self.ssg_inverted = ((mode >> 2) ^ (mode >> 1)) & 1 != 0;
            if self.env_state != EG_ATTACK {
                self.env_attenuation = if self.ssg_inverted { 0x200 } else { 0x3ff };
            }
        } else {
            self.ssg_inverted ^= (mode >> 1) & 1 != 0;
            if self.env_state == EG_DECAY || self.env_state == EG_SUSTAIN {
                self.start_attack(regs, true);
            }
            if (mode >> 1) & 1 == 0 {
                self.phase = 0;
            }
        }
        if self.env_state == EG_RELEASE {
            self.env_attenuation = 0x3ff;
        }
    }

    fn clock_envelope(&mut self, regs: &Registers, env_counter: u32) {
        if self.env_state == EG_ATTACK && self.env_attenuation == 0 {
            self.env_state = EG_DECAY;
        }
        if self.env_state == EG_DECAY && self.env_attenuation >= self.cache.eg_sustain {
            self.env_state = EG_SUSTAIN;
        }
        let rate = self.cache.eg_rate[self.env_state];
        let rate_shift = rate >> 2;
        let counter = env_counter << rate_shift;
        if counter & 0x7ff != 0 {
            return;
        }
        let bit = if rate_shift <= 11 { 11 } else { rate_shift };
        let increment = attenuation_increment(rate, (counter >> bit) & 7);
        if self.env_state == EG_ATTACK {
            if rate < 62 {
                let delta = ((!self.env_attenuation).wrapping_mul(increment) as i32) >> 4;
                self.env_attenuation = (self.env_attenuation as i32 + delta) as u32;
            }
        } else {
            if !self.ssg_enable(regs) {
                self.env_attenuation += increment;
            } else if self.env_attenuation < 0x200 {
                self.env_attenuation += 4 * increment;
            }
            if self.env_attenuation >= 0x400 {
                self.env_attenuation = 0x3ff;
            }
        }
    }

    fn envelope_attenuation(&self, regs: &Registers, am_offset: u32) -> u32 {
        let mut result = self.env_attenuation;
        if self.ssg_inverted {
            result = 0x200u32.wrapping_sub(result) & 0x3ff;
        }
        if regs.op_byte(0x60, 7, 1, self.opoffs) != 0 {
            result += am_offset;
        }
        (result + self.cache.total_level).min(0x3ff)
    }

    #[cfg(test)]
    pub(crate) fn debug_envelope(&self) -> (usize, u32) {
        (self.env_state, self.env_attenuation)
    }
}

/// `opn_registers_base::compute_phase_step`.
fn compute_phase_step(regs: &Registers, choffs: u32, cache: &Cache, lfo_raw_pm: i32) -> u32 {
    let mut fnum = (cache.block_freq & 0x7ff) << 1;
    let pm_sensitivity = regs.ch_lfo_pm_sens(choffs);
    if pm_sensitivity != 0 {
        let adj = crate::tables::lfo_pm_phase_adjustment((cache.block_freq >> 4) & 0x7f, pm_sensitivity, lfo_raw_pm);
        fnum = (fnum as i32 + adj) as u32 & 0xfff;
    }
    let block = (cache.block_freq >> 11) & 7;
    let mut phase_step = (fnum << block) >> 2;
    phase_step = (phase_step as i32 + cache.detune) as u32 & 0x1ffff;
    (phase_step * cache.multiple) >> 1
}
