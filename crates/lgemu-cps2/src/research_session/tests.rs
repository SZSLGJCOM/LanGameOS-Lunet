use super::*;
use crate::{
    CPS2_KEY_BYTES, CPS2_QSOUND_DSP_REGION_BYTES, CPS2_REGION_CONTRACT_ID, Cps2ApprovedSetProfile,
    Cps2BoardRevision, Cps2ContentManifest, Cps2ExecutionProbePlayerInput, Cps2InputCapabilities,
    Cps2InputLayout, Cps2LoadTransform, Cps2Media, Cps2PhysicalMedia, Cps2ProgramProtection,
    Cps2Region, Cps2RegionManifest, Cps2RegionSizes, Cps2RequiredRegions, Cps2RomLoad,
    Cps2RomMember,
};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions as FileOptions;

const PROGRAM_BYTES: usize = 0x400;
const GRAPHICS_BYTES: usize = 0x20_0000;
const AUDIO_BYTES: usize = 0x14_000;

#[test]
fn capabilities_keep_state_room_and_product_routes_closed() {
    assert_eq!(
        CPS2_RESEARCH_SESSION_CAPABILITIES.frame_step,
        Cps2ResearchSessionCapabilityStatus::ResearchOnly
    );
    assert_eq!(
        CPS2_RESEARCH_SESSION_CAPABILITIES.save_state,
        Cps2ResearchSessionCapabilityStatus::Unsupported
    );
    assert_eq!(
        CPS2_RESEARCH_SESSION_CAPABILITIES.load_state,
        Cps2ResearchSessionCapabilityStatus::Unsupported
    );
    assert_eq!(
        CPS2_RESEARCH_SESSION_CAPABILITIES.rollback,
        Cps2ResearchSessionCapabilityStatus::Unsupported
    );
    assert_eq!(
        CPS2_RESEARCH_SESSION_CAPABILITIES.room,
        Cps2ResearchSessionCapabilityStatus::Unsupported
    );
    assert_eq!(
        CPS2_RESEARCH_SESSION_CAPABILITIES.product_launch,
        Cps2ResearchSessionCapabilityStatus::ProductDenied
    );
}

#[test]
fn session_construction_is_bound_to_a_research_lease_not_a_set_name_allowlist() {
    let driver = driver();

    assert_eq!(driver.selected_set_id(), "qndream");
    assert_eq!(driver.manifest_id(), "qndream.session-fixture.research");
}

#[test]
fn qndream_input_drives_a_frame_and_publishes_video_and_exact_audio_together() {
    let mut driver = driver();
    let input = required_success_input();

    assert_eq!(driver.status(), Cps2ResearchSessionStatus::Prepared);
    assert!(driver.published_frame().is_none());
    let summary = driver.run_frame(input).unwrap();
    let published = driver.published_frame().unwrap();

    assert_eq!(summary.frame, 1);
    assert_eq!(summary.qsound_sample_frames, 403);
    assert_eq!(published.frame, 1);
    assert_eq!(
        published.label,
        "CPS-2 development-only source-bound RGBA and caller-firmware QSound research publication; not a product launch or playability claim"
    );
    assert_eq!(published.width, 384);
    assert_eq!(published.height, 224);
    assert_eq!(published.rgba.len(), 384 * 224 * 4);
    assert_eq!(published.qsound_stereo.len(), 403);
    assert_eq!(
        driver.status(),
        Cps2ResearchSessionStatus::FramePublished {
            frame: 1,
            qsound_sample_frames: 403,
        }
    );
}

#[test]
fn fault_keeps_the_previous_publication_and_terminally_closes_the_session() {
    let mut driver = driver();
    driver.run_frame(required_success_input()).unwrap();
    let before = driver.published_frame().unwrap();
    let rgba = before.rgba.to_vec();
    let audio = before.qsound_stereo.to_vec();

    let error = driver
        .run_frame(Cps2ExecutionProbeInput::default())
        .unwrap_err();

    assert!(matches!(error, Cps2ResearchSessionError::FrameExecution(_)));
    assert_eq!(driver.status(), Cps2ResearchSessionStatus::TerminalFault);
    assert!(driver.fault_reason().is_some());
    let retained = driver.published_frame().unwrap();
    assert_eq!(retained.frame, 1);
    assert_eq!(retained.rgba, rgba);
    assert_eq!(retained.qsound_stereo, audio);

    let terminal = driver.run_frame(required_success_input()).unwrap_err();
    assert!(matches!(
        terminal,
        Cps2ResearchSessionError::TerminalFault(_)
    ));
    assert_eq!(driver.published_frame().unwrap().frame, 1);
}

fn required_success_input() -> Cps2ExecutionProbeInput {
    Cps2ExecutionProbeInput {
        player1: Cps2ExecutionProbePlayerInput {
            button_2: true,
            ..Cps2ExecutionProbePlayerInput::default()
        },
        ..Cps2ExecutionProbeInput::default()
    }
}

fn driver() -> Cps2ResearchSessionDriver {
    let lease = plaintext_qndream_lease();
    let firmware =
        Cps2QSoundDspFirmware::from_dump_bytes(&vec![0; CPS2_QSOUND_DSP_REGION_BYTES]).unwrap();
    Cps2ResearchSessionDriver::new(lease, firmware).unwrap()
}

fn plaintext_qndream_lease() -> Cps2ResearchExecutionLease {
    let program = input_gated_program();
    let graphics = vec![0; GRAPHICS_BYTES];
    let mut audio = vec![0xff; AUDIO_BYTES];
    audio[0] = 0x76;
    let samples = [0x40_u8];
    let archive = archive(&[
        ("qndream.key", &[0x5a; CPS2_KEY_BYTES]),
        ("program.03", &program),
        ("graphics.13m", &graphics),
        ("audio.01", &audio),
        ("qsound.11m", &samples),
    ]);
    let content_manifest = Cps2ContentManifest::new(
        "qndream",
        archive.len() as u64,
        Sha256::digest(&archive).into(),
    )
    .unwrap();
    let media =
        Cps2Media::parse_candidate_from_reader(Cursor::new(archive), &content_manifest).unwrap();
    let sizes = Cps2RegionSizes {
        main_cpu: program.len(),
        graphics: graphics.len(),
        audio_cpu: audio.len(),
        qsound_samples: samples.len(),
    };
    let manifest = Cps2RegionManifest {
        contract: CPS2_REGION_CONTRACT_ID.to_owned(),
        selected_set_id: "qndream".to_owned(),
        program_protection: Cps2ProgramProtection::PlaintextOpcodes,
        sizes,
        members: vec![
            member("program.03", &program, Cps2Region::MainCpu),
            member("graphics.13m", &graphics, Cps2Region::Graphics),
            member("audio.01", &audio, Cps2Region::AudioCpu),
            member("qsound.11m", &samples, Cps2Region::QSoundSamples),
        ],
    };
    let profile = Cps2ApprovedSetProfile::new(
        "qndream.session-fixture.profile",
        1,
        "qndream",
        media.identity().identity_sha256(),
        Cps2BoardRevision::new("qndream-session-fixture-board").unwrap(),
        Cps2InputCapabilities::for_layout(Cps2InputLayout::QuizFourButtons),
        Cps2ProgramProtection::PlaintextOpcodes,
        Cps2RequiredRegions::complete(sizes),
    )
    .unwrap();
    let physical = Cps2PhysicalMedia::assemble(&media, &manifest, &profile).unwrap();
    Cps2ResearchExecutionLease::from_plaintext_fixture(
        "qndream.session-fixture.research",
        1,
        Cps2InputLayout::QuizFourButtons,
        physical,
    )
    .unwrap()
}

fn input_gated_program() -> Vec<u8> {
    let mut program = vec![0xff; PROGRAM_BYTES];
    program[0..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
    program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
    program[0x100..0x110].copy_from_slice(&[
        0x30, 0x39, 0x00, 0x80, 0x40, 0x00, // MOVE.W ($00804000).L,D0
        0x08, 0x00, 0x00, 0x02, // BTST #2,D0 (qndream answer 2)
        0x66, 0x02, // BNE.S unsupported opcode when not pressed
        0x60, 0xf2, // BRA.S $0100
        0xa0, 0x00, // unsupported Line-A opcode
    ]);
    program
}

fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = FileOptions::default().last_modified_time(zip::DateTime::default());
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn member(path: &str, bytes: &[u8], region: Cps2Region) -> Cps2RomMember {
    Cps2RomMember {
        member_path: path.to_owned(),
        bytes: bytes.len() as u64,
        sha256: Sha256::digest(bytes).into(),
        loads: vec![Cps2RomLoad {
            source_offset: 0,
            length: bytes.len() as u64,
            region,
            destination_offset: 0,
            transform: Cps2LoadTransform::Direct,
        }],
    }
}
