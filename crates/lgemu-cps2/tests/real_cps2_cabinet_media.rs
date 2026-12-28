use lgemu_cps2::{
    CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL, Cps2ContentManifest, Cps2ExecutionProbeInput,
    Cps2ExecutionProbeLifecycle, Cps2ExecutionProbePlayerInput, Cps2InputLayout, Cps2Media,
    Cps2ResearchBoardManifest, Cps2ResearchManifestError, armwar_research_board_manifest,
    avsp_research_board_manifest, batcir_research_board_manifest, choko_research_board_manifest,
    csclub_research_board_manifest, cybots_research_board_manifest, ddsom_research_board_manifest,
    ddtod_research_board_manifest, dimahoo_research_board_manifest, dstlk_research_board_manifest,
    ecofghtr_research_board_manifest, gigawing_research_board_manifest,
    hsf2_research_board_manifest, jyangoku_research_board_manifest,
    megaman2_research_board_manifest, mmancp2u_research_board_manifest,
    mmatrix_research_board_manifest, mpang_research_board_manifest, msh_research_board_manifest,
    mshvsf_research_board_manifest, nineteen_forty_four_research_board_manifest,
    nineteen_xx_research_board_manifest, nwarr_research_board_manifest,
    progeara_research_board_manifest, pzloop2_research_board_manifest,
    ringdest_research_board_manifest, sfa_research_board_manifest, sfa2_research_board_manifest,
    sfa3_research_board_manifest, sfz2al_research_board_manifest, sgemf_research_board_manifest,
    spf2t_research_board_manifest, ssf2t_research_board_manifest, vhunt2_research_board_manifest,
    vsav_research_board_manifest, vsav2_research_board_manifest, xmcota_research_board_manifest,
    xmvsf_research_board_manifest,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

const LOCAL_LONG_STEP_FRAMES: u64 = 600;

struct CabinetCandidate {
    selected_set_id: &'static str,
    /// ZIP stem when it differs from `selected_set_id` (merged parent archives).
    archive_set_id: Option<&'static str>,
    manifest: fn() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>,
    input_layout: Cps2InputLayout,
    frame_input: fn(u64) -> Cps2ExecutionProbeInput,
    main_cpu_bytes: usize,
    graphics_bytes: usize,
    audio_cpu_bytes: usize,
    qsound_sample_bytes: usize,
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_1944_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "1944",
        archive_set_id: None,
        manifest: nineteen_forty_four_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerTwoButtons,
        frame_input: two_button_frame_input,
        main_cpu_bytes: 0x20_0000,
        graphics_bytes: 0x140_0000,
        audio_cpu_bytes: 0x28_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_19xx_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "19xx",
        archive_set_id: None,
        manifest: nineteen_xx_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerTwoButtons,
        frame_input: two_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x100_0000,
        audio_cpu_bytes: 0x28_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_spf2t_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "spf2t",
        archive_set_id: None,
        manifest: spf2t_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerTwoButtons,
        frame_input: two_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0xc0_0000,
        audio_cpu_bytes: 0x5_0000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_ddtod_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "ddtod",
        archive_set_id: None,
        manifest: ddtod_research_board_manifest,
        input_layout: Cps2InputLayout::FourPlayerFourButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0xc0_0000,
        audio_cpu_bytes: 0x28_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_sfa_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "sfa",
        archive_set_id: None,
        manifest: sfa_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x20_0000,
        graphics_bytes: 0x100_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_hsf2_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "hsf2",
        archive_set_id: None,
        manifest: hsf2_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_msh_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "msh",
        archive_set_id: None,
        manifest: msh_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_xmcota_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "xmcota",
        archive_set_id: None,
        manifest: xmcota_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_vsav_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "vsav",
        archive_set_id: None,
        manifest: vsav_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_armwar_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "armwar",
        archive_set_id: None,
        manifest: armwar_research_board_manifest,
        input_layout: Cps2InputLayout::ThreePlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x140_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_gigawing_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "gigawing",
        archive_set_id: None,
        manifest: gigawing_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerTwoButtons,
        frame_input: two_button_frame_input,
        main_cpu_bytes: 0x20_0000,
        graphics_bytes: 0x100_0000,
        audio_cpu_bytes: 0x28_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_dimahoo_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "dimahoo",
        archive_set_id: None,
        manifest: dimahoo_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x20_0000,
        graphics_bytes: 0x100_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_sfa2_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "sfa2",
        archive_set_id: None,
        manifest: sfa2_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x140_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_sfa3_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "sfa3",
        archive_set_id: None,
        manifest: sfa3_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_mshvsf_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "mshvsf",
        archive_set_id: None,
        manifest: mshvsf_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_xmvsf_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "xmvsf",
        archive_set_id: None,
        manifest: xmvsf_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_ddsom_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "ddsom",
        archive_set_id: None,
        manifest: ddsom_research_board_manifest,
        input_layout: Cps2InputLayout::FourPlayerFourButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x180_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_cybots_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "cybots",
        archive_set_id: None,
        manifest: cybots_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_dstlk_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "dstlk",
        archive_set_id: None,
        manifest: dstlk_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x140_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_nwarr_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "nwarr",
        archive_set_id: None,
        manifest: nwarr_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_vsav2_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "vsav2",
        archive_set_id: None,
        manifest: vsav2_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_vhunt2_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "vhunt2",
        archive_set_id: None,
        manifest: vhunt2_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x200_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x80_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_ssf2t_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "ssf2t",
        archive_set_id: None,
        manifest: ssf2t_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x40_0000,
        graphics_bytes: 0x100_0000,
        audio_cpu_bytes: 0x48_000,
        qsound_sample_bytes: 0x40_0000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_avsp_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "avsp",
        archive_set_id: None,
        manifest: avsp_research_board_manifest,
        input_layout: Cps2InputLayout::ThreePlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x200000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_batcir_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "batcir",
        archive_set_id: None,
        manifest: batcir_research_board_manifest,
        input_layout: Cps2InputLayout::FourPlayerTwoButtons,
        frame_input: two_button_frame_input,
        main_cpu_bytes: 0x400000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x48000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_choko_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "choko",
        archive_set_id: None,
        manifest: choko_research_board_manifest,
        input_layout: Cps2InputLayout::OnePlayerThreeButtons,
        frame_input: one_player_three_button_frame_input,
        main_cpu_bytes: 0x100000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_csclub_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "csclub",
        archive_set_id: None,
        manifest: csclub_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x400000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_ecofghtr_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "ecofghtr",
        archive_set_id: None,
        manifest: ecofghtr_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x200000,
        graphics_bytes: 0xc00000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_jyangoku_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "jyangoku",
        archive_set_id: None,
        manifest: jyangoku_research_board_manifest,
        input_layout: Cps2InputLayout::OnePlayerTwoButtons,
        frame_input: one_player_two_button_frame_input,
        main_cpu_bytes: 0x100000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_mmancp2u_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "mmancp2u",
        archive_set_id: Some("megaman"),
        manifest: mmancp2u_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x200000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_megaman2_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "megaman2",
        archive_set_id: None,
        manifest: megaman2_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x200000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x48000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_mmatrix_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "mmatrix",
        archive_set_id: None,
        manifest: mmatrix_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerOneButton,
        frame_input: one_button_frame_input,
        main_cpu_bytes: 0x200000,
        graphics_bytes: 0x2000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x800000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_mpang_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "mpang",
        archive_set_id: None,
        manifest: mpang_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerOneButton,
        frame_input: one_button_frame_input,
        main_cpu_bytes: 0x100000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_progeara_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "progeara",
        archive_set_id: Some("progear"),
        manifest: progeara_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x100000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x800000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_pzloop2_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "pzloop2",
        archive_set_id: None,
        manifest: pzloop2_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerOneButtonWithPaddles,
        frame_input: paddle_one_button_frame_input,
        main_cpu_bytes: 0x200000,
        graphics_bytes: 0x1000000,
        audio_cpu_bytes: 0x28000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_ringdest_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "ringdest",
        archive_set_id: None,
        manifest: ringdest_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x400000,
        graphics_bytes: 0x1200000,
        audio_cpu_bytes: 0x48000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_sfz2al_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "sfz2al",
        archive_set_id: None,
        manifest: sfz2al_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerSixButtons,
        frame_input: six_button_frame_input,
        main_cpu_bytes: 0x400000,
        graphics_bytes: 0x1400000,
        audio_cpu_bytes: 0x48000,
        qsound_sample_bytes: 0x400000,
    });
}

#[test]
#[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
fn local_sgemf_assembles_prepares_opcode_view_and_runs_a_bounded_long_step() {
    verify_cabinet_candidate(CabinetCandidate {
        selected_set_id: "sgemf",
        archive_set_id: None,
        manifest: sgemf_research_board_manifest,
        input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
        frame_input: three_button_frame_input,
        main_cpu_bytes: 0x400000,
        graphics_bytes: 0x1400000,
        audio_cpu_bytes: 0x48000,
        qsound_sample_bytes: 0x800000,
    });
}

fn verify_cabinet_candidate(candidate: CabinetCandidate) {
    let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
        .expect("set LANGAME_CPS2_ROM_ROOT to the local read-only archive directory");
    let archive_set_id = candidate
        .archive_set_id
        .unwrap_or(candidate.selected_set_id);
    let media = open_local_candidate(Path::new(&root), archive_set_id, candidate.selected_set_id);
    let board_manifest = (candidate.manifest)().unwrap_or_else(|error| {
        panic!(
            "{} research manifest is invalid: {error}",
            candidate.selected_set_id
        )
    });
    let bound = board_manifest.bind_media(&media).unwrap_or_else(|error| {
        panic!(
            "{} research media binding failed: {error}",
            candidate.selected_set_id
        )
    });
    let sizes = bound.region_sizes();
    assert_eq!(sizes.main_cpu, candidate.main_cpu_bytes);
    assert_eq!(sizes.graphics, candidate.graphics_bytes);
    assert_eq!(sizes.audio_cpu, candidate.audio_cpu_bytes);
    assert_eq!(sizes.qsound_samples, candidate.qsound_sample_bytes);
    assert_ne!(bound.content_identity_sha256(), [0; 32]);
    assert_eq!(board_manifest.input_layout(), candidate.input_layout);

    let execution = bound.prepare().unwrap_or_else(|error| {
        panic!(
            "{} opcode preparation failed: {error}",
            candidate.selected_set_id
        )
    });
    assert_eq!(
        execution.encrypted_opcode_range().first_word(),
        0,
        "{} reset vectors must be in the selected key record's transformed opcode interval",
        candidate.selected_set_id
    );
    let mut machine_probe = execution.open_main_audio_probe().unwrap_or_else(|error| {
        panic!(
            "{} CPU reset-vector construction failed: {error}",
            candidate.selected_set_id
        )
    });

    for frame in 1..=LOCAL_LONG_STEP_FRAMES {
        let input = (candidate.frame_input)(frame);
        let summary = machine_probe.run_frame(input).unwrap_or_else(|error| {
            panic!(
                "{} bounded main/audio CPU execution failed at frame {frame}: {error}",
                candidate.selected_set_id
            )
        });
        assert_eq!(summary.frame, frame);
        assert_eq!(
            machine_probe.main_cpu().input_ports(),
            input.to_input_ports_with_layout(candidate.input_layout)
        );
    }

    assert_eq!(machine_probe.frame(), LOCAL_LONG_STEP_FRAMES);
    assert_eq!(
        machine_probe.main_cpu().lifecycle(),
        Cps2ExecutionProbeLifecycle::FrameBoundary
    );
    assert!(machine_probe.fault_reason().is_none());
    let video_report = machine_probe
        .main_cpu()
        .last_video_report()
        .unwrap_or_else(|| {
            panic!(
                "{} must publish a source-bound research framebuffer at VBlank",
                candidate.selected_set_id
            )
        });
    assert!(
        video_report
            .opaque_scroll_pixels
            .saturating_add(video_report.opaque_object_pixels)
            > 0,
        "{} research guest frame must contain opaque scroll or object pixels; report={video_report:?}",
        candidate.selected_set_id
    );
    assert_eq!(
        machine_probe.main_cpu().output().label,
        CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
    );

    let diagnostics = machine_probe.main_cpu().access_diagnostics();
    assert!(
        diagnostics.input0_read_count > 0 && diagnostics.input2_read_count > 0,
        "{} must read its active-low cabinet input ports during the bounded run; diagnostics={diagnostics:?}",
        candidate.selected_set_id
    );
}

fn two_button_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    match frame {
        2 => Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                button_2: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        3 => Cps2ExecutionProbeInput {
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_1: true,
                button_2: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        _ => Cps2ExecutionProbeInput::default(),
    }
}

fn three_button_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    match frame {
        2 => Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                button_2: true,
                button_3: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        3 => Cps2ExecutionProbeInput {
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_1: true,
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

fn one_button_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    match frame {
        2 => Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        3 => Cps2ExecutionProbeInput {
            player2: Cps2ExecutionProbePlayerInput {
                left: true,
                button_1: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        _ => Cps2ExecutionProbeInput::default(),
    }
}

fn paddle_one_button_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    let mut input = one_button_frame_input(frame);
    if frame == 2 {
        input.player1_paddle = 0x40;
    } else if frame == 3 {
        input.player2_paddle = 0xc0;
    }
    input
}

fn one_player_two_button_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    match frame {
        2 => Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
                button_2: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        },
        _ => Cps2ExecutionProbeInput::default(),
    }
}

fn one_player_three_button_frame_input(frame: u64) -> Cps2ExecutionProbeInput {
    match frame {
        2 => Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                right: true,
                button_1: true,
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
        archive_bytes += read as u64;
    }
    let manifest =
        Cps2ContentManifest::new(selected_set_id, archive_bytes, digest.finalize().into())
            .expect("local CPS-2 diagnostic identity must be canonical and bounded");
    Cps2Media::parse_candidate_from_path(&path, &manifest).unwrap_or_else(|error| {
        panic!(
            "local {selected_set_id} candidate {} failed its media contract: {error}",
            path.display()
        )
    })
}
