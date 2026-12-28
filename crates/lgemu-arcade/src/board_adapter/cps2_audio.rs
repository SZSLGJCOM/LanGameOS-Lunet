use lgemu_cps2::{
    Cps2ExecutionProbeInput, Cps2FramePresentation, Cps2MainAudioExecutionProbe,
    Cps2MainAudioExecutionProbeSummary, Cps2QSoundFirmwareLoadError, Cps2QSoundProgram,
    load_qsound_firmware_from_path, load_qsound_firmware_from_rom_root,
};
use std::path::{Path, PathBuf};

pub const CPS1_QSOUND_AUDIO_SPEC: crate::ArcadeAudioSpec = crate::ArcadeAudioSpec {
    sample_rate: lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_HZ
        / lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR,
    channels: 2,
};

pub(super) fn select_product_program(rom_root: &Path) -> Result<Cps2QSoundProgram, String> {
    select_program("CPS-2", "LANGAME_CPS2_QSOUND_FIRMWARE", Some(rom_root))
}

/// QSound table source for an audible product session, chosen like the
/// competitors that run without the DSP dump: a caller-owned DL-1425 image
/// (`qsound.zip` / `dl-1425.bin` beside the ROM, or an explicit override)
/// drives the firmware tables; when none is present the builtin tables are
/// used. A firmware file that is present but unreadable or not DL-1425 still
/// fails, as does an explicit override that cannot be loaded.
pub(super) fn select_program(
    board: &str,
    board_override: &str,
    rom_root: Option<&Path>,
) -> Result<Cps2QSoundProgram, String> {
    let override_path = std::env::var_os(board_override)
        .or_else(|| std::env::var_os("LANGAME_CPS2_QSOUND_FIRMWARE"));
    let firmware_root = std::env::var_os("LANGAME_ARCADE_FIRMWARE_ROOT").map(PathBuf::from);
    let override_path = override_path.map(PathBuf::from);
    select_program_with_paths(
        board,
        override_path.as_deref(),
        firmware_root.as_deref().or(rom_root),
    )
}

fn select_program_with_paths(
    board: &str,
    override_path: Option<&Path>,
    rom_root: Option<&Path>,
) -> Result<Cps2QSoundProgram, String> {
    let loaded = match (override_path, rom_root) {
        (Some(path), _) => load_qsound_firmware_from_path(path),
        (None, Some(root)) => match load_qsound_firmware_from_rom_root(root) {
            Err(Cps2QSoundFirmwareLoadError::Missing { .. }) => {
                return Ok(Cps2QSoundProgram::Builtin);
            }
            loaded => loaded,
        },
        (None, None) => return Ok(Cps2QSoundProgram::Builtin),
    };
    loaded
        .map(Cps2QSoundProgram::from)
        .map_err(|error| format!("{board} QSound firmware: {error}"))
}

/// Fractional DL-1425 samples for one CPS-1 512×262 pixel-clock frame.
/// The residue is session-owned and cloned with rollback/diagnostic instances.
pub(super) const CPS1_SAMPLE_PHASE_DENOMINATOR: u64 =
    8_000_000 * lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR as u64;

pub(super) fn cps1_sample_frames(phase: u64) -> (usize, u64) {
    const NUMERATOR: u64 = lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_HZ as u64 * 512 * 262;
    let total = phase + NUMERATOR;
    (
        (total / CPS1_SAMPLE_PHASE_DENOMINATOR) as usize,
        total % CPS1_SAMPLE_PHASE_DENOMINATOR,
    )
}

/// Runs one frame; `presentation` only decides whether video is composed; QSound PCM is always
/// generated because the DSP state it advances is part of the machine.
pub(super) fn run_frame(
    probe: &mut Cps2MainAudioExecutionProbe,
    input: Cps2ExecutionProbeInput,
    presentation: Cps2FramePresentation,
) -> Result<(Cps2MainAudioExecutionProbeSummary, Vec<f32>), String> {
    if !probe.qsound_output_connected() {
        return probe
            .run_frame_with_presentation(input, presentation)
            .map(|summary| (summary, Vec::new()));
    }
    let plan = probe.next_qsound_frame_plan()?;
    let mut stereo = vec![[0_i16; 2]; plan.sample_frames];
    let summary =
        probe.run_frame_with_qsound_output_and_presentation(input, &mut stereo, presentation)?;
    Ok((summary, interleave(&stereo)))
}

fn interleave(stereo: &[[i16; 2]]) -> Vec<f32> {
    stereo
        .iter()
        .flat_map(|frame| frame.iter().map(|sample| f32::from(*sample) / 32768.0))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn absent_firmware_selects_builtin_tables_and_invalid_firmware_still_fails() {
        use lgemu_cps2::{Cps2QSoundMode, Cps2QSoundProgram};
        let root =
            std::env::temp_dir().join(format!("langame-qsound-errors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        let absent = super::select_program_with_paths("CPS-2", None, Some(&root)).unwrap();
        assert_eq!(absent.mode(), Cps2QSoundMode::Builtin);
        let rootless = super::select_program_with_paths("CPS-1", None, None).unwrap();
        assert!(matches!(rootless, Cps2QSoundProgram::Builtin));

        let bad = root.join("dl-1425.bin");
        std::fs::write(&bad, b"invalid firmware").unwrap();
        let beside = super::select_program_with_paths("CPS-2", None, Some(&root)).unwrap_err();
        assert!(beside.contains("CPS-2 QSound firmware"), "{beside}");
        assert!(beside.contains("unsupported length"), "{beside}");
        let explicit =
            super::select_program_with_paths("CPS-1", Some(&bad), Some(&root)).unwrap_err();
        assert!(explicit.contains("CPS-1 QSound firmware"));
        assert!(explicit.contains("unsupported length"), "{explicit}");
        let missing_override = root.join("missing").join("dl-1425.bin");
        let error =
            super::select_program_with_paths("CPS-1", Some(&missing_override), None).unwrap_err();
        assert!(error.contains("not found"), "{error}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cps1_pcm_count_tracks_the_actual_video_and_dsp_clocks() {
        let mut phase = 0;
        let mut frames = 0;
        for _ in 0..600 {
            let (count, next) = super::cps1_sample_frames(phase);
            assert!((403..=404).contains(&count));
            frames += count as u64;
            phase = next;
        }
        assert_eq!(
            frames,
            60_000_000_u64 * 512 * 262 * 600 / (8_000_000 * 2496)
        );
    }

    #[test]
    fn product_bridge_audio_contracts_match_native_generators() {
        use crate::{ArcadeBoardId, board_descriptor};
        assert_eq!(
            board_descriptor(ArcadeBoardId::CapcomCps2)
                .audio
                .sample_rate,
            lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_HZ / lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR
        );
        assert_eq!(
            board_descriptor(ArcadeBoardId::SnkNeoGeoMvs)
                .audio
                .sample_rate,
            lgemu_neogeo::MVS_AUDIO_SAMPLE_RATE
        );
        assert_eq!(
            board_descriptor(ArcadeBoardId::SegaSystem16)
                .audio
                .sample_rate,
            lgemu_system16::SYSTEM16_AUDIO_SAMPLE_RATE
        );
    }

    #[test]
    fn product_bridge_pcm_keeps_channel_order_and_full_negative_scale() {
        assert_eq!(
            super::interleave(&[[-32768, 0], [16384, 32767]]),
            vec![-1.0, 0.0, 0.5, 32767.0 / 32768.0]
        );
    }
}
