use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RegisterSet {
    pub a: u8,
    pub f: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
}

impl RegisterSet {
    pub const fn af(self) -> u16 {
        u16::from_be_bytes([self.a, self.f])
    }

    pub const fn bc(self) -> u16 {
        u16::from_be_bytes([self.b, self.c])
    }

    pub const fn de(self) -> u16 {
        u16::from_be_bytes([self.d, self.e])
    }

    pub const fn hl(self) -> u16 {
        u16::from_be_bytes([self.h, self.l])
    }

    pub fn set_af(&mut self, value: u16) {
        [self.a, self.f] = value.to_be_bytes();
    }

    pub fn set_bc(&mut self, value: u16) {
        [self.b, self.c] = value.to_be_bytes();
    }

    pub fn set_de(&mut self, value: u16) {
        [self.d, self.e] = value.to_be_bytes();
    }

    pub fn set_hl(&mut self, value: u16) {
        [self.h, self.l] = value.to_be_bytes();
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum InterruptMode {
    #[default]
    Mode0,
    Mode1,
    Mode2,
}

/// Serializable architectural state. Device state remains owned by the bus.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Z80State {
    pub registers: RegisterSet,
    pub alternate_registers: RegisterSet,
    pub ix: u16,
    pub iy: u16,
    pub sp: u16,
    pub pc: u16,
    pub i: u8,
    pub r: u8,
    pub iff1: bool,
    pub iff2: bool,
    pub interrupt_mode: InterruptMode,
    pub halted: bool,
    pub maskable_interrupt_pending: bool,
    pub non_maskable_interrupt_pending: bool,
    /// Internal EI inhibition countdown. Serialized for deterministic restore.
    pub(crate) ei_delay: u8,
}

impl Z80State {
    /// Validate decoded internal state before a board publishes a restore.
    /// Registers are full-width storage and InterruptMode is a typed enum.
    pub fn validate_runtime_state(&self) -> Result<(), String> {
        if self.ei_delay > 2 {
            return Err("Z80 state has invalid EI inhibition countdown".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod state_validation_tests {
    use super::*;

    #[test]
    fn ei_countdown_accepts_instruction_states_and_rejects_corruption() {
        let mut state = Z80State::default();
        for delay in 0..=2 {
            state.ei_delay = delay;
            state.validate_runtime_state().unwrap();
        }
        state.ei_delay = 3;
        assert!(state.validate_runtime_state().is_err());
    }
}
