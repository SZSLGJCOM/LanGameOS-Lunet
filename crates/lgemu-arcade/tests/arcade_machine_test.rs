use lgemu_arcade::{
    ArcadeBoardId, ArcadeCabinetButtons, ArcadeCabinetFrameInput, ArcadeMachine,
    build_synthetic_arcade_rom,
};

#[test]
fn unified_arcade_machine_routes_lgarc_to_its_board_contract() {
    let mut machine = ArcadeMachine::from_lgarc_bytes(&build_synthetic_arcade_rom())
        .expect("synthetic LGARC fixture must construct its board machine");

    let summary = machine
        .run_frame(ArcadeCabinetFrameInput {
            player1: ArcadeCabinetButtons {
                action1: true,
                ..ArcadeCabinetButtons::default()
            },
            ..ArcadeCabinetFrameInput::default()
        })
        .expect("LGARC board should advance");

    assert_eq!(summary.board_id, ArcadeBoardId::LgarcM68kV1);
    assert_eq!(machine.board_descriptor().input.action_button_count, 4);
    assert!(
        machine
            .drain_audio_samples()
            .iter()
            .any(|sample| *sample != 0.0)
    );
}
