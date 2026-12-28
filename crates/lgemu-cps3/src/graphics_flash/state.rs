use super::*;
use crate::state::{Cps3StateError, require};

#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3GraphicsFlashState {
    pairs: Vec<[Cps3GraphicsFlashLane; CPS3_GRAPHICS_FLASH_LANES_PER_PAIR]>,
}

impl Cps3GraphicsFlash {
    pub(crate) fn capture_state(&self) -> Cps3GraphicsFlashState {
        Cps3GraphicsFlashState {
            pairs: self.pairs.iter().map(|pair| pair.lanes.clone()).collect(),
        }
    }
    pub(crate) fn restore_state(
        &mut self,
        state: Cps3GraphicsFlashState,
    ) -> Result<(), Cps3StateError> {
        require(
            state.pairs.len() == self.pairs.len(),
            "graphics flash pair count",
        )?;
        for (saved, pair) in state.pairs.iter().zip(&self.pairs) {
            for lane in saved {
                require(
                    lane.chip_byte_len == pair.chip_byte_len
                        && lane.sectors.len()
                            == pair
                                .chip_byte_len
                                .div_ceil(CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN),
                    "graphics flash lane dimensions",
                )?;
                for sector in &lane.sectors {
                    if let Cps3GraphicsFlashSector::Owned(bytes) = sector {
                        require(
                            bytes.len() == CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN,
                            "graphics flash sector length",
                        )?;
                    }
                }
            }
        }
        for (saved, pair) in state.pairs.into_iter().zip(&mut self.pairs) {
            pair.lanes = saved;
        }
        Ok(())
    }
}
