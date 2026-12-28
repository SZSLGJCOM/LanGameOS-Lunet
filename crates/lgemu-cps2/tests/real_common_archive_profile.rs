use lgemu_cps2::{
    CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL, Cps2ContentManifest, Cps2ExecutionProbeInput,
    Cps2ExecutionProbeLifecycle, Cps2ExecutionProbePlayerInput, Cps2InputLayout, Cps2Media,
    local_archive_research_board_manifest,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

const LOCAL_LONG_STEP_FRAMES: u64 = 600;
const LOCAL_CPS2_CANDIDATE_SET_IDS: &[&str] = &[
    "1944", "19xx", "armwar", "avsp", "batcir", "choko", "csclub", "cybots", "ddsom", "ddtod",
    "dimahoo", "dstlk", "ecofghtr", "gigawing", "hsf2", "jyangoku", "megaman", "megaman2",
    "mmatrix", "mpang", "msh", "mshvsf", "mvsc", "nwarr", "progear", "pzloop2", "qndream",
    "ringdest", "sfa", "sfa2", "sfa3", "sfz2al", "sgemf", "spf2t", "ssf2", "ssf2t", "vhunt2",
    "vsav", "vsav2", "xmcota", "xmvsf",
];
const COMMON_ARCHIVE_SET_IDS: &[&str] = &[
    "armwar", "avsp", "batcir", "choko", "csclub", "cybots", "ddsom", "dimahoo", "dstlk",
    "ecofghtr", "gigawing", "hsf2", "jyangoku", "megaman", "megaman2", "mmatrix", "mpang", "msh",
    "mshvsf", "nwarr", "progear", "pzloop2", "ringdest", "sfa", "sfa2", "sfa3", "sfz2al", "sgemf",
    "ssf2t", "vhunt2", "vsav", "vsav2", "xmcota", "xmvsf",
];

/// Executes each verified, common-layout local CPS-2 candidate through the
/// visual research pipeline. `LANGAME_CPS2_COMMON_SET` may select one entry
/// from the fixed local candidate list while investigating a failure.
#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_common_archives_bind_prepare_and_publish_nonempty_video() {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    let selected_set_ids = match std::env::var("LANGAME_CPS2_COMMON_SET").ok() {
        Some(requested_set) => {
            assert!(
                LOCAL_CPS2_CANDIDATE_SET_IDS.contains(&requested_set.as_str()),
                "requested set is not in the fixed local CPS-2 candidate list"
            );
            vec![requested_set]
        }
        None => COMMON_ARCHIVE_SET_IDS
            .iter()
            .map(|set_id| (*set_id).to_owned())
            .collect(),
    };

    for selected_set_id in selected_set_ids {
        verify_common_archive(Path::new(&root), &selected_set_id);
    }
}

fn verify_common_archive(root: &Path, archive_set_id: &str) {
    let selected_set_id = local_media_set_id(archive_set_id);
    let media = open_local_candidate(root, archive_set_id, selected_set_id);
    let board_manifest = local_archive_research_board_manifest(&media).unwrap_or_else(|error| {
        panic!("{selected_set_id} did not satisfy the strict common layout: {error}")
    });
    assert_eq!(
        board_manifest.input_layout(),
        expected_input_layout(selected_set_id),
        "{selected_set_id} must use its source-defined cabinet layout"
    );
    let execution = board_manifest
        .bind_media(&media)
        .unwrap_or_else(|error| panic!("{selected_set_id} common layout failed to bind: {error}"))
        .prepare()
        .unwrap_or_else(|error| {
            panic!("{selected_set_id} common layout failed opcode preparation: {error}")
        });
    let mut probe = execution.open_main_audio_probe().unwrap_or_else(|error| {
        panic!("{selected_set_id} common layout failed CPU probe construction: {error}")
    });

    for frame in 1..=LOCAL_LONG_STEP_FRAMES {
        probe
            .run_frame(common_cabinet_input(selected_set_id, frame))
            .unwrap_or_else(|error| {
                panic!("{selected_set_id} common layout failed at frame {frame}: {error}")
            });
    }

    assert_eq!(probe.frame(), LOCAL_LONG_STEP_FRAMES);
    assert_eq!(
        probe.main_cpu().lifecycle(),
        Cps2ExecutionProbeLifecycle::FrameBoundary
    );
    assert!(
        probe.fault_reason().is_none(),
        "{selected_set_id} must not leave the coupled probe faulted"
    );
    let report = probe.main_cpu().last_video_report().unwrap_or_else(|| {
        panic!("{selected_set_id} common layout did not publish a research framebuffer")
    });
    assert!(
        report
            .opaque_scroll_pixels
            .saturating_add(report.opaque_object_pixels)
            > 0,
        "{selected_set_id} common layout published an empty frame: {report:?}"
    );
    assert_eq!(
        probe.main_cpu().output().label,
        CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
    );
    let diagnostics = probe.main_cpu().access_diagnostics();
    assert!(
        diagnostics.input0_read_count > 0 && diagnostics.input2_read_count > 0,
        "{selected_set_id} common layout did not read cabinet inputs: {diagnostics:?}"
    );
}

/// This merged local archive lacks `pgae.03/.04`, while its Asia program and
/// matching key are both present. The test selects only that complete,
/// source-verified variant before `Cps2Media` derives its key-bound identity.
fn local_media_set_id(archive_set_id: &str) -> &str {
    match archive_set_id {
        "megaman" => "mmancp2u",
        "progear" => "progeara",
        _ => archive_set_id,
    }
}

fn expected_input_layout(selected_set_id: &str) -> Cps2InputLayout {
    match selected_set_id {
        "ddsom" | "ddtod" | "ddtodj" | "ddtodu" => Cps2InputLayout::FourPlayerFourButtons,
        "armwar" | "armwaru" | "avsp" | "avspj" | "avspu" => {
            Cps2InputLayout::ThreePlayerThreeButtons
        }
        "batcir" | "batcira" | "batcirj" => Cps2InputLayout::FourPlayerTwoButtons,
        "csclub" | "dimahoo" | "dimahoou" | "ecofghtr" | "ecofghtru" | "megaman2" | "mmancp2u"
        | "pfghtj" | "progear" | "progeara" | "progearj" | "sgemf" | "sgemfa" => {
            Cps2InputLayout::TwoPlayerThreeButtons
        }
        "gigawing" | "gigawingh" => Cps2InputLayout::TwoPlayerTwoButtons,
        "choko" => Cps2InputLayout::OnePlayerThreeButtons,
        "jyangoku" => Cps2InputLayout::OnePlayerTwoButtons,
        "mmatrix" | "mmatrixj" | "mpang" => Cps2InputLayout::TwoPlayerOneButton,
        "pzloop2" => Cps2InputLayout::TwoPlayerOneButtonWithPaddles,
        _ => Cps2InputLayout::TwoPlayerSixButtons,
    }
}

fn common_cabinet_input(selected_set_id: &str, frame: u64) -> Cps2ExecutionProbeInput {
    let mut input = match frame {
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
    };
    if selected_set_id == "pzloop2" {
        input.player1_paddle = (frame as u8).wrapping_mul(3);
        input.player2_paddle = (frame as u8).wrapping_mul(5).wrapping_add(1);
    }
    input
}

fn open_local_candidate(root: &Path, archive_set_id: &str, selected_set_id: &str) -> Cps2Media {
    let path = root.join(format!("{archive_set_id}.zip"));
    let file = File::open(&path).unwrap_or_else(|error| {
        panic!(
            "failed to open local {selected_set_id} candidate {}: {error}",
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
                "failed to hash local {selected_set_id} candidate {}: {error}",
                path.display()
            )
        });
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        archive_bytes = archive_bytes.checked_add(read as u64).unwrap_or_else(|| {
            panic!("local {selected_set_id} archive size overflowed while hashing")
        });
    }
    let manifest =
        Cps2ContentManifest::new(selected_set_id, archive_bytes, digest.finalize().into())
            .expect("local common-layout CPS-2 identity must be canonical and bounded");
    Cps2Media::parse_candidate_from_path(&path, &manifest).unwrap_or_else(|error| {
        panic!(
            "local {selected_set_id} candidate {} failed its media contract: {error}",
            path.display()
        )
    })
}
