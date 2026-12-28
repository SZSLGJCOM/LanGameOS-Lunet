use super::*;
use crate::state::{Cps3StateError, require};

#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3MainCpuBoardState {
    cpu: Sh2Cpu,
    bus: crate::program_views::state::Cps3MainCpuBusState,
    has_been_reset: bool,
}

impl Cps3MainCpuBoard {
    pub(crate) fn capture_state(&self) -> Result<Cps3MainCpuBoardState, Cps3StateError> {
        let Cps3BoardBus::Split(bus) = &self.bus else {
            return Err(Cps3StateError::Invalid(
                "session requires the installed-media board bus",
            ));
        };
        Ok(Cps3MainCpuBoardState {
            cpu: self.cpu.clone(),
            bus: bus.capture_state(),
            has_been_reset: self.has_been_reset,
        })
    }

    pub(crate) fn restore_state(
        &mut self,
        state: Cps3MainCpuBoardState,
    ) -> Result<(), Cps3StateError> {
        state
            .cpu
            .validate_state()
            .map_err(Cps3StateError::Invalid)?;
        require(
            state.cpu.has_same_configuration(&self.cpu),
            "SH-2 board configuration",
        )?;
        let Cps3BoardBus::Split(bus) = &mut self.bus else {
            return Err(Cps3StateError::Invalid(
                "session requires the installed-media board bus",
            ));
        };
        bus.restore_state(state.bus)?;
        self.cpu = state.cpu;
        self.has_been_reset = state.has_been_reset;
        self.block_cache.clear();
        Ok(())
    }
}
