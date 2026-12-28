use lgemu_cps2::{
    CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME, CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL,
    Cps2ContentManifest, Cps2ExecutionProbeInput, Cps2ExecutionProbeLifecycle,
    Cps2ExecutionProbePlayerInput, Cps2InputLayout, Cps2Media, Cps2QSoundDspFirmware,
    load_qsound_firmware_from_path, load_qsound_firmware_from_rom_root,
    mvsc_research_board_manifest, qndream_research_board_manifest, ssf2_research_board_manifest,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

const LOCAL_LONG_STEP_FRAMES: u64 = 600;

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_qndream_mvsc_and_ssf2_archives_satisfy_the_candidate_contract() {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    for selected_set_id in ["qndream", "mvsc", "ssf2"] {
        inspect_local_candidate(Path::new(&root), selected_set_id);
    }
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_qndream_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    let media = open_local_candidate(Path::new(&root), "qndream");
    let board_manifest = qndream_research_board_manifest()
        .unwrap_or_else(|error| panic!("qndream research manifest is invalid: {error}"));
    let bound = board_manifest
        .bind_media(&media)
        .unwrap_or_else(|error| panic!("qndream research media binding failed: {error}"));
    let sizes = bound.region_sizes();
    assert_eq!(sizes.main_cpu, 2 * 1024 * 1024);
    assert_eq!(sizes.graphics, 16 * 1024 * 1024);
    assert_eq!(sizes.audio_cpu, 0x28000);
    assert_eq!(sizes.qsound_samples, 4 * 1024 * 1024);
    assert_ne!(bound.content_identity_sha256(), [0; 32]);
    assert_eq!(
        board_manifest.input_layout(),
        Cps2InputLayout::QuizFourButtons
    );
    let execution = bound
        .prepare()
        .unwrap_or_else(|error| panic!("qndream opcode preparation failed: {error}"));
    let mut machine_probe = execution
        .open_main_audio_probe()
        .unwrap_or_else(|error| panic!("qndream CPU reset-vector construction failed: {error}"));
    let mut last_summary = None;
    for frame in 1..=LOCAL_LONG_STEP_FRAMES {
        let input = qndream_frame_input(frame);
        let summary = machine_probe
            .run_frame(input)
            .unwrap_or_else(|error| panic!("qndream bounded main CPU execution failed: {error}"));
        assert_eq!(
            machine_probe.main_cpu().input_ports(),
            input.to_input_ports_with_layout(Cps2InputLayout::QuizFourButtons)
        );
        last_summary = Some(summary);
    }
    let last_summary = last_summary.expect("qndream must complete the bounded CPU long step");
    assert_eq!(machine_probe.frame(), LOCAL_LONG_STEP_FRAMES);
    assert_eq!(last_summary.frame, LOCAL_LONG_STEP_FRAMES);
    assert_eq!(
        machine_probe.main_cpu().lifecycle(),
        Cps2ExecutionProbeLifecycle::FrameBoundary
    );
    assert_eq!(machine_probe.fault_reason(), None);

    let trap0_vector_facts = machine_probe
        .main_cpu()
        .trap0_exception_vector_view_facts()
        .unwrap_or_else(|error| panic!("qndream TRAP #0 vector diagnosis failed: {error}"));
    assert!(trap0_vector_facts.data_view.word_aligned);
    assert!(
        trap0_vector_facts
            .data_view
            .instruction_word_in_program_image
    );
    assert!(!trap0_vector_facts.opcode_view.word_aligned);
    assert!(
        !trap0_vector_facts
            .opcode_view
            .instruction_word_in_program_image
    );

    let diagnostics = machine_probe.main_cpu().access_diagnostics();
    assert!(
        diagnostics.input0_read_count > 0 && diagnostics.input2_read_count > 0,
        "qndream must read its active-low cabinet input ports during the bounded run; diagnostics={diagnostics:?}"
    );
    assert_eq!(
        diagnostics.unmapped_read_count, 0,
        "qndream must not hide an unimplemented board read during its bounded run; diagnostics={diagnostics:?}"
    );
    assert_eq!(
        diagnostics.unmapped_write_count, 0,
        "qndream must not hide an unimplemented board write during its bounded run; diagnostics={diagnostics:?}"
    );
    assert_eq!(
        diagnostics.discarded_open_bus_write_count, 0,
        "qndream must not rely on a disconnected-aperture write during its bounded run; diagnostics={diagnostics:?}"
    );
    assert!(
        diagnostics.unmapped_access_samples.is_empty()
            && diagnostics.discarded_open_bus_write_samples.is_empty(),
        "qndream bounded-run diagnostics retained unexpected board-access samples: {diagnostics:?}"
    );

    let video_report = machine_probe
        .main_cpu()
        .last_video_report()
        .expect("qndream must publish a research guest frame after VBlank");
    assert!(
        video_report
            .opaque_scroll_pixels
            .saturating_add(video_report.opaque_object_pixels)
            > 0,
        "qndream research guest frame must contain opaque scroll or object pixels"
    );
    assert_eq!(
        machine_probe.main_cpu().output().label,
        CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
    );
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_mvsc_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    let media = open_local_candidate(Path::new(&root), "mvsc");
    let board_manifest = mvsc_research_board_manifest()
        .unwrap_or_else(|error| panic!("mvsc research manifest is invalid: {error}"));
    let bound = board_manifest
        .bind_media(&media)
        .unwrap_or_else(|error| panic!("mvsc research media binding failed: {error}"));
    let sizes = bound.region_sizes();
    assert_eq!(sizes.main_cpu, 4 * 1024 * 1024);
    assert_eq!(sizes.graphics, 32 * 1024 * 1024);
    assert_eq!(sizes.audio_cpu, 0x48_000);
    assert_eq!(sizes.qsound_samples, 8 * 1024 * 1024);
    assert_ne!(bound.content_identity_sha256(), [0; 32]);
    assert_eq!(
        board_manifest.input_layout(),
        Cps2InputLayout::TwoPlayerSixButtons
    );

    let execution = bound
        .prepare()
        .unwrap_or_else(|error| panic!("mvsc opcode preparation failed: {error}"));
    let mut machine_probe = execution
        .open_main_audio_probe()
        .unwrap_or_else(|error| panic!("mvsc CPU reset-vector construction failed: {error}"));
    let mut last_summary = None;
    for frame in 1..=LOCAL_LONG_STEP_FRAMES {
        let input = six_button_frame_input(frame);
        let summary = machine_probe.run_frame(input).unwrap_or_else(|error| {
            panic!("mvsc bounded main/audio CPU execution failed at frame {frame}: {error}")
        });
        assert_eq!(
            machine_probe.main_cpu().input_ports(),
            input.to_input_ports_with_layout(Cps2InputLayout::TwoPlayerSixButtons)
        );
        last_summary = Some(summary);
    }
    let last_summary = last_summary.expect("mvsc must complete the bounded CPU long step");
    assert_eq!(machine_probe.frame(), LOCAL_LONG_STEP_FRAMES);
    assert_eq!(last_summary.frame, LOCAL_LONG_STEP_FRAMES);
    assert_eq!(
        machine_probe.main_cpu().lifecycle(),
        Cps2ExecutionProbeLifecycle::FrameBoundary
    );
    assert!(machine_probe.fault_reason().is_none());
    let video_report = machine_probe
        .main_cpu()
        .last_video_report()
        .expect("mvsc must publish a source-bound research framebuffer at VBlank");
    assert!(
        video_report
            .opaque_scroll_pixels
            .saturating_add(video_report.opaque_object_pixels)
            > 0,
        "mvsc research guest frame must contain opaque scroll or object pixels; report={video_report:?}"
    );
    assert_eq!(
        machine_probe.main_cpu().output().label,
        CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
    );
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_ssf2_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    let media = open_local_candidate(Path::new(&root), "ssf2");
    let board_manifest = ssf2_research_board_manifest()
        .unwrap_or_else(|error| panic!("ssf2 research manifest is invalid: {error}"));
    let bound = board_manifest
        .bind_media(&media)
        .unwrap_or_else(|error| panic!("ssf2 research media binding failed: {error}"));
    let sizes = bound.region_sizes();
    assert_eq!(sizes.main_cpu, 0x40_0000);
    assert_eq!(sizes.graphics, 0xc0_0000);
    assert_eq!(sizes.audio_cpu, 0x28_000);
    assert_eq!(sizes.qsound_samples, 0x40_0000);
    assert_ne!(bound.content_identity_sha256(), [0; 32]);
    assert_eq!(
        board_manifest.input_layout(),
        Cps2InputLayout::TwoPlayerSixButtons
    );

    let execution = bound
        .prepare()
        .unwrap_or_else(|error| panic!("ssf2 opcode preparation failed: {error}"));
    assert!(
        execution.encrypted_opcode_range().first_word() == 0,
        "ssf2 reset vectors must be in the supplied key record's transformed opcode interval"
    );
    let mut machine_probe = execution
        .open_main_audio_probe()
        .unwrap_or_else(|error| panic!("ssf2 CPU reset-vector construction failed: {error}"));
    let mut last_summary = None;
    for frame in 1..=LOCAL_LONG_STEP_FRAMES {
        let input = six_button_frame_input(frame);
        let summary = machine_probe.run_frame(input).unwrap_or_else(|error| {
            panic!("ssf2 bounded main/audio CPU execution failed at frame {frame}: {error}")
        });
        assert_eq!(
            machine_probe.main_cpu().input_ports(),
            input.to_input_ports_with_layout(Cps2InputLayout::TwoPlayerSixButtons)
        );
        last_summary = Some(summary);
    }
    let last_summary = last_summary.expect("ssf2 must complete the bounded CPU long step");
    assert_eq!(machine_probe.frame(), LOCAL_LONG_STEP_FRAMES);
    assert_eq!(last_summary.frame, LOCAL_LONG_STEP_FRAMES);
    assert_eq!(
        machine_probe.main_cpu().lifecycle(),
        Cps2ExecutionProbeLifecycle::FrameBoundary
    );
    assert!(machine_probe.fault_reason().is_none());
    let video_report = machine_probe
        .main_cpu()
        .last_video_report()
        .expect("ssf2 must publish a source-bound research framebuffer at VBlank");
    assert!(
        video_report
            .opaque_scroll_pixels
            .saturating_add(video_report.opaque_object_pixels)
            > 0,
        "ssf2 research guest frame must contain opaque scroll or object pixels; report={video_report:?}"
    );
    assert_eq!(
        machine_probe.main_cpu().output().label,
        CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
    );
}

#[test]
#[ignore = "requires local CPS-2 ROM root plus qsound.zip/dl-1425.bin or LANGAME_CPS2_QSOUND_FIRMWARE"]
fn local_qndream_runs_coupled_cpu_and_qsound_frames_with_explicit_firmware() {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    let firmware = open_qsound_firmware_for_rom_root(Path::new(&root));
    let media = open_local_candidate(Path::new(&root), "qndream");
    let board_manifest = qndream_research_board_manifest()
        .unwrap_or_else(|error| panic!("qndream research manifest is invalid: {error}"));
    let execution = board_manifest
        .bind_media(&media)
        .unwrap_or_else(|error| panic!("qndream research media binding failed: {error}"))
        .prepare()
        .unwrap_or_else(|error| panic!("qndream opcode preparation failed: {error}"));
    let mut machine_probe = execution
        .open_main_audio_probe_with_qsound_firmware(firmware)
        .unwrap_or_else(|error| panic!("qndream coupled CPU/QSound construction failed: {error}"));
    let mut output = [[0_i16; 2]; CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME];
    let mut total_samples = 0_u64;

    for frame in 1..=LOCAL_LONG_STEP_FRAMES {
        let plan = machine_probe
            .next_qsound_frame_plan()
            .unwrap_or_else(|error| panic!("qndream QSound frame plan failed: {error}"));
        let summary = machine_probe
            .run_frame_with_qsound_output(
                qndream_frame_input(frame),
                &mut output[..plan.sample_frames],
            )
            .unwrap_or_else(|error| {
                panic!("qndream coupled CPU/QSound frame {frame} failed: {error}")
            });
        total_samples += u64::from(summary.audio_cpu.qsound_sample_frames);
        assert_eq!(summary.audio_cpu.total_qsound_sample_frames, total_samples);
    }

    assert_eq!(machine_probe.frame(), LOCAL_LONG_STEP_FRAMES);
    assert!(machine_probe.qsound_output_connected());
    assert_eq!(total_samples, 241_846);
    assert!(machine_probe.fault_reason().is_none());
}

#[test]
#[ignore = "requires local CPS-2 ROM root plus qsound.zip/dl-1425.bin or LANGAME_CPS2_QSOUND_FIRMWARE"]
fn local_mvsc_runs_coupled_cpu_and_qsound_frames_with_explicit_firmware() {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    let firmware = open_qsound_firmware_for_rom_root(Path::new(&root));
    let media = open_local_candidate(Path::new(&root), "mvsc");
    let execution = mvsc_research_board_manifest()
        .unwrap_or_else(|error| panic!("mvsc research manifest is invalid: {error}"))
        .bind_media(&media)
        .unwrap_or_else(|error| panic!("mvsc research media binding failed: {error}"))
        .prepare()
        .unwrap_or_else(|error| panic!("mvsc opcode preparation failed: {error}"));
    let mut machine_probe = execution
        .open_main_audio_probe_with_qsound_firmware(firmware)
        .unwrap_or_else(|error| panic!("mvsc coupled CPU/QSound construction failed: {error}"));
    let mut output = [[0_i16; 2]; CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME];
    let mut total_samples = 0_u64;

    for frame in 1..=LOCAL_LONG_STEP_FRAMES {
        let plan = machine_probe
            .next_qsound_frame_plan()
            .unwrap_or_else(|error| panic!("mvsc QSound frame plan failed: {error}"));
        let summary = machine_probe
            .run_frame_with_qsound_output(
                six_button_frame_input(frame),
                &mut output[..plan.sample_frames],
            )
            .unwrap_or_else(|error| {
                panic!("mvsc coupled CPU/QSound frame {frame} failed: {error}")
            });
        total_samples += u64::from(summary.audio_cpu.qsound_sample_frames);
        assert_eq!(summary.audio_cpu.total_qsound_sample_frames, total_samples);
    }

    assert_eq!(machine_probe.frame(), LOCAL_LONG_STEP_FRAMES);
    assert!(machine_probe.qsound_output_connected());
    assert_eq!(total_samples, 241_846);
    assert!(machine_probe.fault_reason().is_none());
}

fn qndream_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    match frame {
        2 => Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                button_4: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        3 => Cps2ExecutionProbeInput {
            player2: Cps2ExecutionProbePlayerInput {
                button_2: true,
                button_3: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        _ => Cps2ExecutionProbeInput::default(),
    }
}

fn six_button_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    match frame {
        2 => Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                button_4: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        3 => Cps2ExecutionProbeInput {
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_2: true,
                button_5: true,
                button_6: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        _ => Cps2ExecutionProbeInput::default(),
    }
}

fn inspect_local_candidate(root: &Path, selected_set_id: &str) {
    let media = open_local_candidate(root, selected_set_id);
    assert_eq!(media.selected_set_id(), selected_set_id);
}

fn open_local_candidate(root: &Path, selected_set_id: &str) -> Cps2Media {
    let path = root.join(format!("{selected_set_id}.zip"));
    let file = File::open(&path).unwrap_or_else(|error| {
        panic!(
            "failed to open local CPS-2 candidate {}: {error}",
            path.display()
        )
    });
    let mut reader = BufReader::new(file);
    let mut digest = Sha256::new();
    let mut archive_bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer).unwrap_or_else(|error| {
            panic!(
                "failed to hash local CPS-2 candidate {}: {error}",
                path.display()
            )
        });
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        archive_bytes += read as u64;
    }
    let manifest =
        Cps2ContentManifest::new(selected_set_id, archive_bytes, digest.finalize().into())
            .expect("local diagnostic identity must be canonical and bounded");
    Cps2Media::parse_candidate_from_path(&path, &manifest).unwrap_or_else(|error| {
        panic!(
            "local CPS-2 candidate {} failed its media contract: {error}",
            path.display()
        )
    })
}

fn open_explicit_qsound_firmware(path: &Path) -> Cps2QSoundDspFirmware {
    load_qsound_firmware_from_path(path).unwrap_or_else(|error| {
        panic!(
            "failed to load caller-supplied QSound firmware {}: {error}",
            path.display()
        )
    })
}

/// Prefer `LANGAME_CPS2_QSOUND_FIRMWARE`; otherwise load competitor-style
/// `qsound.zip` / `dl-1425.bin` from the ROM root. Fail closed if absent.
fn open_qsound_firmware_for_rom_root(rom_root: &Path) -> Cps2QSoundDspFirmware {
    if let Some(value) = std::env::var_os("LANGAME_CPS2_QSOUND_FIRMWARE") {
        return open_explicit_qsound_firmware(Path::new(&value));
    }
    load_qsound_firmware_from_rom_root(rom_root).unwrap_or_else(|error| {
        panic!(
            "QSound DL-1425 firmware missing beside {}: {error}; set LANGAME_CPS2_QSOUND_FIRMWARE or place qsound.zip next to the game ZIPs",
            rom_root.display()
        )
    })
}
