//! Receiver-requested encoder structure (intra refresh + slicing) for a shared stream encoder.
//! Wire schema version SOFA_ENCODER_STRUCTURE_VERSION; foreign versions are rejected.

use serde::{Deserialize, Serialize};

pub const SOFA_ENCODER_STRUCTURE_VERSION: u16 = 1;
/// Upper bound on slices per frame a receiver may request.
pub const MAX_SOFA_SLICES_PER_FRAME: u8 = 8;
const INTRA_REFRESH_PERIOD_FRAMES: std::ops::RangeInclusive<u16> = 15..=600;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SofaEncoderStructureRequest {
    pub version: u16,
    pub intra_refresh_period_frames: Option<u16>,
    pub slices_per_frame: u8,
}

impl Default for SofaEncoderStructureRequest {
    fn default() -> Self {
        Self {
            version: SOFA_ENCODER_STRUCTURE_VERSION,
            intra_refresh_period_frames: None,
            slices_per_frame: 1,
        }
    }
}

impl SofaEncoderStructureRequest {
    pub fn validate(self) -> Result<Self, String> {
        if self.version != SOFA_ENCODER_STRUCTURE_VERSION {
            return Err(format!(
                "unsupported encoder structure version {}",
                self.version
            ));
        }
        if !(1..=MAX_SOFA_SLICES_PER_FRAME).contains(&self.slices_per_frame) {
            return Err(format!(
                "slices per frame {} outside 1..={MAX_SOFA_SLICES_PER_FRAME}",
                self.slices_per_frame
            ));
        }
        if let Some(period) = self.intra_refresh_period_frames
            && !INTRA_REFRESH_PERIOD_FRAMES.contains(&period)
        {
            return Err(format!(
                "intra refresh period {period} outside 15..=600 frames"
            ));
        }
        Ok(self)
    }
}

/// One shared encoder serves every receiver: intra refresh only when all receivers request it
/// (shortest period wins), slicing at the largest requested count. Empty set yields the default.
pub fn merge_encoder_structure_requests(
    requests: &[SofaEncoderStructureRequest],
) -> Result<SofaEncoderStructureRequest, String> {
    let Some((first, rest)) = requests.split_first() else {
        return Ok(SofaEncoderStructureRequest::default());
    };
    let mut merged = first.validate()?;
    for request in rest {
        let request = request.validate()?;
        merged.intra_refresh_period_frames = merged
            .intra_refresh_period_frames
            .zip(request.intra_refresh_period_frames)
            .map(|(a, b)| a.min(b));
        merged.slices_per_frame = merged.slices_per_frame.max(request.slices_per_frame);
    }
    Ok(merged)
}

#[cfg(test)]
#[path = "encoder_structure_tests.rs"]
mod tests;
