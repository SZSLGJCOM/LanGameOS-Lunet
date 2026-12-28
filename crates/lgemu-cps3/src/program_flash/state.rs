use super::*;
use crate::state::{Cps3StateError, require};

#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3ProgramFlashState {
    lanes: [Cps3ProgramFlashLane; CPS3_PROGRAM_FLASH_LANE_COUNT],
}

impl Cps3ProgramFlash {
    pub(crate) fn capture_state(&self) -> Cps3ProgramFlashState {
        Cps3ProgramFlashState {
            lanes: self.lanes.clone(),
        }
    }
    pub(crate) fn restore_state(
        &mut self,
        state: Cps3ProgramFlashState,
    ) -> Result<(), Cps3StateError> {
        for lane in &state.lanes {
            require(
                lane.sectors.len() == CPS3_PROGRAM_FLASH_SECTOR_COUNT,
                "program flash sector count",
            )?;
            for sector in &lane.sectors {
                if let Cps3ProgramFlashSector::Owned(bytes) = sector {
                    require(
                        bytes.len() == CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN,
                        "program flash sector length",
                    )?;
                }
            }
        }
        self.lanes = state.lanes;
        Ok(())
    }
}
