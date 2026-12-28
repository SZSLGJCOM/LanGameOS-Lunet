//! OPNB LFO (AM/PM) and phase step: port of MAME ymfm
//! (ymfm_opn.cpp:200-267 LFO and AM offset, 354-380 phase step,
//! ymfm_fm.ipp:325-360 PM adjustment).

/// LFO divider per rate (ymfm_opn.cpp:216).
const LFO_MAX_COUNT: [u32; 8] = [109, 78, 72, 68, 63, 45, 9, 6];

/// ymfm `s_lfo_pm_shifts` (ymfm_fm.ipp:336-346).
const PM_SHIFTS: [[u8; 8]; 8] = [
    [0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77],
    [0x77, 0x77, 0x77, 0x77, 0x72, 0x72, 0x72, 0x72],
    [0x77, 0x77, 0x77, 0x72, 0x72, 0x72, 0x17, 0x17],
    [0x77, 0x77, 0x72, 0x72, 0x17, 0x17, 0x12, 0x12],
    [0x77, 0x77, 0x72, 0x17, 0x17, 0x17, 0x12, 0x07],
    [0x77, 0x77, 0x17, 0x12, 0x07, 0x07, 0x02, 0x01],
    [0x77, 0x77, 0x17, 0x12, 0x07, 0x07, 0x02, 0x01],
    [0x77, 0x77, 0x17, 0x12, 0x07, 0x07, 0x02, 0x01],
];

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Lfo {
    counter: u32,
    am: u8,
}

impl Lfo {
    pub(super) fn valid_state(&self) -> bool {
        self.am <= 0x3f
    }

    /// Advances one FM sample from register 0x22 and returns the signed raw PM value.
    pub(super) fn clock(&mut self, control: u8) -> i32 {
        if control & 8 == 0 {
            // Disabled LFO holds position 0, whose AM value is 0x3f (ymfm_opn.cpp:205-213).
            self.counter = 0;
            self.am = 0x3f;
            return 0;
        }
        let subcount = self.counter & 0xff;
        self.counter = self.counter.wrapping_add(1);
        if subcount >= LFO_MAX_COUNT[usize::from(control & 7)] {
            self.counter = self.counter.wrapping_add(0x101 - subcount);
        }
        let mut am = ((self.counter >> 8) & 0x3f) as u8;
        if (self.counter >> 14) & 1 == 0 {
            am ^= 0x3f;
        }
        self.am = am;
        let mut pm = ((self.counter >> 10) & 7) as i32;
        if (self.counter >> 13) & 1 != 0 {
            pm ^= 7;
        }
        if (self.counter >> 14) & 1 != 0 {
            -pm
        } else {
            pm
        }
    }

    /// AM attenuation for AMS 0..=3 (ymfm_opn.cpp:257-267).
    pub(super) fn am_offset(&self, sensitivity: u8) -> u32 {
        (u32::from(self.am) << 1) >> ((1u32 << ((sensitivity & 3) ^ 3)) - 1)
    }
}

fn pm_adjustment(fnum_bits: u32, sensitivity: u32, raw_pm: i32) -> i32 {
    let shifts = PM_SHIFTS[sensitivity as usize][(raw_pm.unsigned_abs() & 7) as usize];
    let mut adjust = ((fnum_bits >> (shifts & 15)) + (fnum_bits >> (shifts >> 4))) as i32;
    if sensitivity > 5 {
        adjust <<= sensitivity - 5;
    }
    adjust >>= 2;
    if raw_pm < 0 { -adjust } else { adjust }
}

/// 10.10 phase step for a 14-bit block/fnum, signed detune, MUL nibble and PMS
/// (ymfm_opn.cpp compute_phase_step).
pub(super) fn phase_step(
    block_freq: u32,
    detune: i32,
    multiple: u8,
    pm_sensitivity: u32,
    raw_pm: i32,
) -> u32 {
    let mut fnum = (block_freq & 0x7ff) << 1;
    if pm_sensitivity != 0 {
        let adjust = pm_adjustment((block_freq >> 4) & 0x7f, pm_sensitivity, raw_pm);
        fnum = (fnum as i32 + adjust) as u32 & 0xfff;
    }
    let block = (block_freq >> 11) & 7;
    let step = ((fnum << block) >> 2).wrapping_add_signed(detune) & 0x1ffff;
    let multiple = if multiple == 0 {
        1
    } else {
        u32::from(multiple) * 2
    };
    (step * multiple) >> 1
}
