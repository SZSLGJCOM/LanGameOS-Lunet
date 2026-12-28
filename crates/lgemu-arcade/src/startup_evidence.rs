//! Bounded startup evidence collected through the unified Arcade facade.
//!
//! This module is deliberately downstream of strict media admission. It does not recognize,
//! authorize, import, or publish media, and a successful probe is evidence for this bounded
//! CPS-1 startup path only; it is not a broad game-compatibility claim.

use crate::{ArcadeBoardId, ArcadeCabinetButtons, ArcadeCabinetFrameInput, ArcadeMachine};
use std::collections::HashSet;
use std::path::Path;

pub const CPS1_STARTUP_EVIDENCE_FRAMES: u64 = 300;

const COIN_INPUT_START_FRAME: u64 = 180;
const START_INPUT_START_FRAME: u64 = 240;
const INPUT_PULSE_FRAMES: u64 = 4;
const MIN_NON_SILENT_AUDIO_SAMPLES: u64 = 128;
const NON_SILENT_AUDIO_THRESHOLD: f32 = 1.0e-5;
// Early CPS-1 boot can be a small animated title element rather than a full
// scene. Combined with RGB changes, eight colors, audio, PC progress, and
// input divergence, 512 non-black pixels rejects blank output without
// falsely rejecting the verified real SF2 startup sequence.
const MIN_VISIBLE_PIXELS: usize = 512;
const MIN_DISTINCT_COLORS: usize = 8;

/// Strong, bounded observations from a strictly constructed CPS-1 machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps1StartupEvidence {
    pub frames: u64,
    pub cpu_cycles: u64,
    pub initial_program_counter: u32,
    pub final_program_counter: u32,
    pub program_counter_changes: u64,
    pub coin_input_frames: u64,
    pub start_input_frames: u64,
    pub input_changed_machine_state: bool,
    pub framebuffer_bytes: usize,
    pub max_visible_pixels: usize,
    /// Maximum observed color count, saturated at the required evidence floor.
    pub max_distinct_colors: usize,
    pub visible_framebuffer_changes: u64,
    pub generated_audio_samples: u64,
    pub non_silent_audio_samples: u64,
}

/// Runs the common CPS-1 startup probe after a caller has completed strict media validation.
///
/// The probe starts from a fresh machine, emits separated deterministic Coin and Start pulses,
/// and advances a cloned neutral control from immediately before the first pulse. Success requires
/// actual sampled program-counter movement, an input-caused state divergence, finite non-silent
/// PCM, and at least two different visible, multi-color rendered frames.
pub fn verify_cps1_startup_evidence(
    machine: &mut ArcadeMachine,
) -> Result<Cps1StartupEvidence, String> {
    verify_cps1_startup_evidence_with_checkpoint(machine, |_| Ok(()))
}

pub fn verify_cps1_startup_evidence_with_checkpoint(
    machine: &mut ArcadeMachine,
    mut checkpoint: impl FnMut(u64) -> Result<(), String>,
) -> Result<Cps1StartupEvidence, String> {
    if machine.board_id() != ArcadeBoardId::CapcomCps1 {
        return Err(format!(
            "CPS-1 startup evidence cannot run for board {}",
            machine.board_id()
        ));
    }
    if machine.frame() != 0 {
        return Err(format!(
            "CPS-1 startup evidence requires a fresh machine at frame 0; got {}",
            machine.frame()
        ));
    }

    let descriptor = machine.board_descriptor();
    let framebuffer_bytes = usize::from(descriptor.video.width)
        .checked_mul(usize::from(descriptor.video.height))
        .and_then(|pixels| pixels.checked_mul(usize::from(descriptor.video.bytes_per_pixel)))
        .ok_or_else(|| "CPS-1 video descriptor overflows framebuffer length".to_string())?;
    if machine.framebuffer().len() != framebuffer_bytes {
        return Err(format!(
            "CPS-1 initial framebuffer length {} differs from descriptor {framebuffer_bytes}",
            machine.framebuffer().len()
        ));
    }

    let initial_program_counter = machine.diagnostic_program_counter();
    let mut previous_program_counter = initial_program_counter;
    let mut program_counter_changes = 0_u64;
    let mut previous_cycles = machine.cpu_cycles();
    let mut neutral_control = None;
    let mut coin_input_frames = 0_u64;
    let mut start_input_frames = 0_u64;
    let mut generated_audio_samples = 0_u64;
    let mut non_silent_audio_samples = 0_u64;
    let mut max_visible_pixels = 0_usize;
    let mut max_distinct_colors = 0_usize;
    let mut previous_visible_framebuffer = None::<Vec<u8>>;
    let mut visible_framebuffer_changes = 0_u64;

    for frame in 0..CPS1_STARTUP_EVIDENCE_FRAMES {
        checkpoint(frame)?;
        if frame == COIN_INPUT_START_FRAME {
            neutral_control = Some(machine.clone());
        }

        let input = deterministic_cps1_startup_input(frame);
        coin_input_frames = coin_input_frames.saturating_add(input.player1.coin as u64);
        start_input_frames = start_input_frames.saturating_add(input.player1.start as u64);
        let summary = machine
            .run_frame(input)
            .map_err(|error| format!("CPS-1 startup frame {frame} failed: {error}"))?;
        let expected_frame = frame + 1;
        if summary.board_id != ArcadeBoardId::CapcomCps1 || summary.frame != expected_frame {
            return Err(format!(
                "CPS-1 frame identity diverged at input frame {frame}: board={} frame={}",
                summary.board_id, summary.frame
            ));
        }
        if summary.cpu_cycles <= previous_cycles {
            return Err(format!(
                "CPS-1 CPU cycle counter did not advance at frame {expected_frame}"
            ));
        }
        previous_cycles = summary.cpu_cycles;
        if summary.program_counter != previous_program_counter {
            program_counter_changes = program_counter_changes.saturating_add(1);
        }
        previous_program_counter = summary.program_counter;

        let framebuffer = machine.framebuffer();
        if framebuffer.len() != framebuffer_bytes {
            return Err(format!(
                "CPS-1 framebuffer length changed at frame {expected_frame}: {} != {framebuffer_bytes}",
                framebuffer.len()
            ));
        }
        let (visible_pixels, distinct_colors) = visible_frame_stats(framebuffer);
        max_visible_pixels = max_visible_pixels.max(visible_pixels);
        max_distinct_colors = max_distinct_colors.max(distinct_colors);
        if visible_pixels >= MIN_VISIBLE_PIXELS && distinct_colors >= MIN_DISTINCT_COLORS {
            match previous_visible_framebuffer.as_mut() {
                Some(previous) if visible_rgb_framebuffers_differ(previous, framebuffer) => {
                    visible_framebuffer_changes = visible_framebuffer_changes.saturating_add(1);
                    previous.clear();
                    previous.extend_from_slice(framebuffer);
                }
                Some(_) => {}
                None => previous_visible_framebuffer = Some(framebuffer.to_vec()),
            }
        }

        let audio = machine.drain_audio_samples();
        if audio.len() != summary.generated_audio_samples {
            return Err(format!(
                "CPS-1 audio count diverged at frame {expected_frame}: {} != {}",
                audio.len(),
                summary.generated_audio_samples
            ));
        }
        generated_audio_samples = generated_audio_samples
            .checked_add(audio.len() as u64)
            .ok_or_else(|| "CPS-1 generated audio count overflowed".to_string())?;
        for sample in &audio {
            if !sample.is_finite() || !(-1.0..=1.0).contains(sample) {
                return Err(format!(
                    "CPS-1 emitted invalid PCM at frame {expected_frame}: {sample}"
                ));
            }
            non_silent_audio_samples = non_silent_audio_samples
                .saturating_add((sample.abs() > NON_SILENT_AUDIO_THRESHOLD) as u64);
        }

        if let Some(control) = neutral_control.as_mut() {
            control
                .run_frame(ArcadeCabinetFrameInput::default())
                .map_err(|error| format!("CPS-1 neutral control frame {frame} failed: {error}"))?;
            let _ = control.drain_audio_samples();
        }
    }

    if machine.frame() != CPS1_STARTUP_EVIDENCE_FRAMES {
        return Err(format!(
            "CPS-1 startup ended at frame {}; expected {CPS1_STARTUP_EVIDENCE_FRAMES}",
            machine.frame()
        ));
    }
    if coin_input_frames != INPUT_PULSE_FRAMES || start_input_frames != INPUT_PULSE_FRAMES {
        return Err(format!(
            "CPS-1 deterministic input schedule diverged: coin={coin_input_frames} start={start_input_frames}"
        ));
    }
    if program_counter_changes == 0 {
        return Err(format!(
            "CPS-1 program counter never changed from {initial_program_counter:#010x} across rendered frames"
        ));
    }
    if max_visible_pixels < MIN_VISIBLE_PIXELS || max_distinct_colors < MIN_DISTINCT_COLORS {
        return Err(format!(
            "CPS-1 produced no sufficiently visible multi-color frame: visible={max_visible_pixels} colors={max_distinct_colors}"
        ));
    }
    if visible_framebuffer_changes == 0 {
        return Err(
            "CPS-1 did not produce two different visible multi-color framebuffers".to_string(),
        );
    }
    if non_silent_audio_samples < MIN_NON_SILENT_AUDIO_SAMPLES {
        return Err(format!(
            "CPS-1 produced only {non_silent_audio_samples} non-silent PCM samples"
        ));
    }

    let neutral_control = neutral_control
        .ok_or_else(|| "CPS-1 startup probe did not create its neutral control".to_string())?;
    let input_changed_machine_state = machine
        .save_state()
        .map_err(|error| format!("cannot save CPS-1 input candidate state: {error}"))?
        != neutral_control
            .save_state()
            .map_err(|error| format!("cannot save CPS-1 neutral control state: {error}"))?;
    if !input_changed_machine_state {
        return Err("CPS-1 Coin/Start input did not diverge from the neutral control".to_string());
    }

    Ok(Cps1StartupEvidence {
        frames: machine.frame(),
        cpu_cycles: machine.cpu_cycles(),
        initial_program_counter,
        final_program_counter: machine.diagnostic_program_counter(),
        program_counter_changes,
        coin_input_frames,
        start_input_frames,
        input_changed_machine_state,
        framebuffer_bytes,
        max_visible_pixels,
        max_distinct_colors,
        visible_framebuffer_changes,
        generated_audio_samples,
        non_silent_audio_samples,
    })
}

/// Collects bounded CPS-1 startup evidence from one strictly verified ZIP.
///
/// This is a local development diagnostic only: it uses the same exact-byte
/// media parser as the product path, but returns evidence rather than changing
/// a product library record or a development-acceptance record.
pub fn verify_cps1_startup_diagnostic_from_zip(
    path: &Path,
    layout_id: &str,
) -> Result<Cps1StartupEvidence, String> {
    let mut machine =
        ArcadeMachine::from_cps1_zip_with_layout_for_local_diagnostics(path, layout_id)?;
    verify_cps1_startup_evidence(&mut machine)
}

fn deterministic_cps1_startup_input(frame: u64) -> ArcadeCabinetFrameInput {
    ArcadeCabinetFrameInput {
        player1: ArcadeCabinetButtons {
            coin: (COIN_INPUT_START_FRAME..COIN_INPUT_START_FRAME + INPUT_PULSE_FRAMES)
                .contains(&frame),
            start: (START_INPUT_START_FRAME..START_INPUT_START_FRAME + INPUT_PULSE_FRAMES)
                .contains(&frame),
            ..ArcadeCabinetButtons::default()
        },
        ..ArcadeCabinetFrameInput::default()
    }
}

fn visible_frame_stats(framebuffer: &[u8]) -> (usize, usize) {
    let mut visible_pixels = 0_usize;
    let mut colors = HashSet::with_capacity(MIN_DISTINCT_COLORS);
    for pixel in framebuffer.as_chunks::<4>().0 {
        if pixel[0] > 8 || pixel[1] > 8 || pixel[2] > 8 {
            visible_pixels = visible_pixels.saturating_add(1);
        }
        if colors.len() < MIN_DISTINCT_COLORS {
            colors.insert(u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]));
        }
    }
    (visible_pixels, colors.len())
}

fn visible_rgb_framebuffers_differ(previous: &[u8], current: &[u8]) -> bool {
    previous.len() != current.len()
        || previous
            .as_chunks::<4>()
            .0
            .iter()
            .zip(current.as_chunks::<4>().0)
            .any(|(previous, current)| previous[..3] != current[..3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_input_schedule_has_separated_coin_and_start_edges() {
        let inputs = (0..CPS1_STARTUP_EVIDENCE_FRAMES)
            .map(deterministic_cps1_startup_input)
            .collect::<Vec<_>>();

        assert_eq!(
            inputs.iter().filter(|input| input.player1.coin).count(),
            INPUT_PULSE_FRAMES as usize
        );
        assert_eq!(
            inputs.iter().filter(|input| input.player1.start).count(),
            INPUT_PULSE_FRAMES as usize
        );
        assert!(inputs.iter().all(|input| {
            !(input.player1.coin && input.player1.start)
                && input.player2 == ArcadeCabinetButtons::default()
        }));
        assert!(!inputs[COIN_INPUT_START_FRAME as usize - 1].player1.coin);
        assert!(
            !inputs[(COIN_INPUT_START_FRAME + INPUT_PULSE_FRAMES) as usize]
                .player1
                .coin
        );
        assert!(!inputs[START_INPUT_START_FRAME as usize - 1].player1.start);
        assert!(
            !inputs[(START_INPUT_START_FRAME + INPUT_PULSE_FRAMES) as usize]
                .player1
                .start
        );
    }

    #[test]
    fn visible_stats_ignore_alpha_and_bound_color_tracking() {
        let framebuffer = [
            0, 0, 0, 255, 9, 0, 0, 0, 0, 9, 0, 64, 0, 0, 9, 128, 9, 0, 0, 255,
        ];

        assert_eq!(visible_frame_stats(&framebuffer), (4, 4));
    }

    #[test]
    fn visible_framebuffer_change_ignores_alpha_only_updates() {
        let transparent_black = [0_u8, 0, 0, 0];
        let opaque_black = [0_u8, 0, 0, 255];
        let visible_red = [9_u8, 0, 0, 255];

        assert!(!visible_rgb_framebuffers_differ(
            &transparent_black,
            &opaque_black
        ));
        assert!(visible_rgb_framebuffers_differ(&opaque_black, &visible_red));
    }
}
