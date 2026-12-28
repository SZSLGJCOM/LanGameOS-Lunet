//! OPN envelope generator with SSG-EG: integer port of MAME ymfm
//! (ymfm_fm.ipp:145-166 increment table, 531-737 attack/release/SSG-EG/clock,
//! ymfm_opn.cpp:339-345 rate cache, ymfm_fm.ipp:758-779 output attenuation).

/// Envelope stages in ymfm order, used to index the rate cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum EnvState {
    Attack,
    Decay,
    Sustain,
    #[default]
    Release,
}

/// ymfm `s_increment_table` (ymfm_fm.ipp:147-164): eight 4-bit increments per rate.
const INCREMENTS: [u32; 64] = [
    0x00000000, 0x00000000, 0x10101010, 0x10101010, 0x10101010, 0x10101010, 0x11101110, 0x11101110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110, 0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110, 0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110, 0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110, 0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110, 0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x11111111, 0x21112111, 0x21212121, 0x22212221, 0x22222222, 0x42224222, 0x42424242, 0x44424442,
    0x44444444, 0x84448444, 0x84848484, 0x88848884, 0x88888888, 0x88888888, 0x88888888, 0x88888888,
];

/// Envelope output above this attenuation is silent (ymfm `EG_QUIET`).
pub(super) const EG_QUIET: u16 = 0x380;

/// Register-derived envelope parameters for one operator (ymfm `opdata_cache` subset).
#[derive(Clone, Copy)]
pub(super) struct EnvParams {
    rates: [u32; 4],
    sustain: u32,
    ssg_enable: bool,
    ssg_mode: u8,
}

impl EnvParams {
    /// `offset` is the operator register offset, `keycode` the channel's 5-bit key code.
    pub(super) fn read(regs: &[u8; 512], offset: usize, keycode: u32) -> Self {
        let ksr = keycode >> ((regs[0x50 + offset] >> 6) ^ 3);
        let rate = |raw: u32| if raw == 0 { 0 } else { (raw + ksr).min(63) };
        let level = u32::from(regs[0x80 + offset] >> 4);
        Self {
            rates: [
                rate(u32::from(regs[0x50 + offset] & 31) * 2),
                rate(u32::from(regs[0x60 + offset] & 31) * 2),
                rate(u32::from(regs[0x70 + offset] & 31) * 2),
                rate(u32::from(regs[0x80 + offset] & 15) * 4 + 2),
            ],
            sustain: (level | ((level + 1) & 0x10)) << 5,
            ssg_enable: regs[0x90 + offset] & 8 != 0,
            ssg_mode: regs[0x90 + offset] & 7,
        }
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct Envelope {
    pub(super) attenuation: u16,
    state: EnvState,
    ssg_inverted: bool,
    key_state: bool,
}

impl Default for Envelope {
    fn default() -> Self {
        Self {
            attenuation: 0x3ff,
            state: EnvState::Release,
            ssg_inverted: false,
            key_state: false,
        }
    }
}

impl Envelope {
    pub(super) fn valid_state(&self) -> bool {
        self.attenuation <= 0x3ff
    }

    /// Applies a key edge (ymfm_fm.ipp:575-597). Returns true when the phase must reset.
    pub(super) fn clock_keystate(&mut self, key: bool, params: &EnvParams) -> bool {
        if key == self.key_state {
            return false;
        }
        self.key_state = key;
        if key {
            return self.start_attack(false, params);
        }
        self.start_release();
        false
    }

    /// ymfm_fm.ipp:531-554. Returns true when the phase must reset (key-on only).
    fn start_attack(&mut self, restart: bool, params: &EnvParams) -> bool {
        if self.state == EnvState::Attack {
            return false;
        }
        self.state = EnvState::Attack;
        if !restart {
            self.ssg_inverted = params.ssg_enable && params.ssg_mode & 4 != 0;
        }
        if params.rates[EnvState::Attack as usize] >= 62 {
            self.attenuation = 0;
        }
        !restart
    }

    /// ymfm_fm.ipp:562-573.
    fn start_release(&mut self) {
        if self.state == EnvState::Release {
            return;
        }
        self.state = EnvState::Release;
        if self.ssg_inverted {
            self.attenuation = 0x200u16.wrapping_sub(self.attenuation) & 0x3ff;
            self.ssg_inverted = false;
        }
    }

    /// SSG-EG state (ymfm_fm.ipp:446-450, 606-666). Returns true when the phase must reset.
    pub(super) fn clock_ssg_eg(&mut self, params: &EnvParams) -> bool {
        if !params.ssg_enable {
            self.ssg_inverted = false;
            return false;
        }
        if self.attenuation & 0x200 == 0 {
            return false;
        }
        let mode = params.ssg_mode;
        let mut reset_phase = false;
        if mode & 1 != 0 {
            self.ssg_inverted = ((mode >> 2) ^ (mode >> 1)) & 1 != 0;
            if self.state != EnvState::Attack {
                self.attenuation = if self.ssg_inverted { 0x200 } else { 0x3ff };
            }
        } else {
            self.ssg_inverted ^= mode & 2 != 0;
            if matches!(self.state, EnvState::Decay | EnvState::Sustain) {
                self.start_attack(true, params);
            }
            reset_phase = mode & 2 == 0;
        }
        if self.state == EnvState::Release {
            self.attenuation = 0x3ff;
        }
        reset_phase
    }

    /// One envelope tick at `counter` (env_counter >> 2), ymfm_fm.ipp:675-737.
    pub(super) fn clock(&mut self, counter: u32, params: &EnvParams) {
        if self.state == EnvState::Attack && self.attenuation == 0 {
            self.state = EnvState::Decay;
        }
        if self.state == EnvState::Decay && u32::from(self.attenuation) >= params.sustain {
            self.state = EnvState::Sustain;
        }
        let rate = params.rates[self.state as usize];
        let shift = rate >> 2;
        let counter = counter << shift;
        if counter & 0x7ff != 0 {
            return;
        }
        let index = (counter >> shift.max(11)) & 7;
        let increment = (INCREMENTS[rate as usize] >> (4 * index)) & 15;
        let attenuation = i32::from(self.attenuation);
        if self.state == EnvState::Attack {
            if rate < 62 {
                // ymfm stores a uint16 result; only the low 10 bits are ever non-zero here.
                let next = attenuation + ((!attenuation * increment as i32) >> 4);
                self.attenuation = (next & 0xffff) as u16;
            }
            return;
        }
        let mut next = attenuation as u32;
        if !params.ssg_enable {
            next += increment;
        } else if next < 0x200 {
            next += 4 * increment;
        }
        self.attenuation = next.min(0x3ff) as u16;
    }

    /// Effective attenuation with SSG inversion, LFO AM and total level (ymfm_fm.ipp:758-779).
    pub(super) fn output_attenuation(&self, am_offset: u32, total_level: u32) -> u32 {
        let mut result = u32::from(self.attenuation);
        if self.ssg_inverted {
            result = 0x200u32.wrapping_sub(result) & 0x3ff;
        }
        (result + am_offset + total_level).min(0x3ff)
    }
}
