//! Board-specific playability evidence behind the unified Arcade media and machine facade.

use crate::{ArcadeBoardId, ArcadeMachine};
pub use lgemu_cps::{SF2_PLAYABILITY_MAX_FRAMES, Sf2PlayabilityEvidence};
use std::path::Path;

/// Runs the SF2-specific active-fight diagnostic after strict media validation.
pub fn verify_sf2_playability_evidence(
    machine: &mut ArcadeMachine,
) -> Result<Sf2PlayabilityEvidence, String> {
    if machine.board_id() != ArcadeBoardId::CapcomCps1 {
        return Err(format!(
            "SF2 playability evidence cannot run for board {}",
            machine.board_id()
        ));
    }
    lgemu_cps::verify_sf2_playability_evidence(machine.cps1_console_mut()?)
}

/// Collects active-play evidence from a strictly verified SF2-family ZIP.
///
/// This local development diagnostic deliberately returns only bounded
/// evidence and does not change a product library record or development
/// acceptance status.
pub fn verify_sf2_playability_diagnostic_from_zip(
    path: &Path,
    layout_id: &str,
) -> Result<Sf2PlayabilityEvidence, String> {
    if !matches!(layout_id, "sf2" | "sf2ua") {
        return Err(format!(
            "no SF2 active-play diagnostic is registered for CPS-1 layout '{layout_id}'"
        ));
    }
    let mut machine =
        ArcadeMachine::from_cps1_zip_with_layout_for_local_diagnostics(path, layout_id)?;
    verify_sf2_playability_evidence(&mut machine)
}
