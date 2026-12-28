use super::*;
use std::any::Any;
use std::fs::File;
use std::io::{Cursor, Write};

#[test]
fn registered_board_media_rejects_named_archives_without_required_roms() {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("unverified.bin", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"not a board ROM set").unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    for layout in [
        "ssf2", "vsav", "mslug", "kof97", "shinobi", "altbeast", "goldnaxe",
    ] {
        let identity = std::env::temp_dir().join(format!("{layout}.zip"));
        assert!(
            ArcadeMedia::from_zip_reader(&identity, Cursor::new(&bytes), bytes.len() as u64)
                .is_err(),
            "{layout}: selecting a registered filename must not admit unvalidated ROM bytes"
        );
    }
}

#[test]
fn facade_debug_is_limited_to_board_metadata() {
    let machine = ArcadeMachine::from_lgarc_bytes(&crate::build_synthetic_arcade_rom())
        .expect("built-in LGARC fixture must construct");

    assert_eq!(
        format!("{machine:?}"),
        "ArcadeMachine { board_id: LgarcM68kV1, frame: 0 }"
    );
}

#[test]
fn generic_arcade_zip_facade_accepts_one_valid_lgarc_member() {
    let path = archive_path("valid-lgarc");
    let file = File::create(&path).expect("temporary archive must be created");
    let mut archive = zip::ZipWriter::new(file);
    archive
        .start_file("game.lgarc", zip::write::SimpleFileOptions::default())
        .expect("LGARC member must be created");
    archive
        .write_all(&crate::build_synthetic_arcade_rom())
        .expect("LGARC member must be written");
    archive.finish().expect("temporary archive must finish");

    let machine = ArcadeMachine::from_zip(&path)
        .expect("a strict single-member LGARC archive must construct a machine");
    assert_eq!(machine.board_id(), ArcadeBoardId::LgarcM68kV1);

    std::fs::remove_file(path).expect("temporary archive must be removed");
}

#[test]
fn generic_arcade_zip_facade_rejects_non_lgarc_members() {
    let path = archive_path("unexpected-member");
    let file = File::create(&path).expect("temporary archive must be created");
    let mut archive = zip::ZipWriter::new(file);
    archive
        .start_file(
            "unregistered-board.bin",
            zip::write::SimpleFileOptions::default(),
        )
        .expect("unregistered member must be created");
    archive
        .write_all(b"not product-admitted arcade media")
        .expect("unregistered member must be written");
    archive.finish().expect("temporary archive must finish");

    let error = ArcadeMachine::from_zip(&path)
        .expect_err("an unregistered archive member must be rejected");
    assert!(error.contains("may only contain one .lgarc board image"));

    std::fs::remove_file(path).expect("temporary archive must be removed");
}

#[test]
fn generic_arcade_facade_rejects_raw_cps_program_images() {
    let path = std::env::temp_dir().join(format!(
        "langameos-arcade-raw-cps-{}.bin",
        std::process::id()
    ));
    std::fs::write(&path, [0_u8; 32]).expect("temporary program image must be written");

    let error = ArcadeMedia::from_path(&path)
        .expect_err("raw CPS program images must not enter the product facade");
    assert!(error.contains("verified board .zip archive"), "{error}");

    std::fs::remove_file(path).expect("temporary program image must be removed");
}

#[test]
fn mame_set_facade_keeps_cps1_admission_and_safe_root_validation() {
    let error = ArcadeMedia::from_mame_set(Path::new("games/arcade"), "sf2")
        .expect_err("relative MAME-compatible roots must be rejected");

    assert!(error.contains("absolute normalized directory"), "{error}");
}

#[test]
fn cps1_machine_dispatches_board_neutral_io_and_state() {
    let mut machine = cps1_machine_for_test();
    let state = machine.save_state().expect("CPS-1 state must serialize");
    let summary = machine
        .run_frame(ArcadeCabinetFrameInput {
            player1: ArcadeCabinetButtons {
                coin: true,
                start: true,
                action1: true,
                action2: true,
                action3: true,
                action4: true,
                action5: true,
                action6: true,
                ..ArcadeCabinetButtons::default()
            },
            ..ArcadeCabinetFrameInput::default()
        })
        .expect("CPS-1 board should advance through the unified facade");

    assert_eq!(summary.board_id, ArcadeBoardId::CapcomCps1);
    assert_eq!(summary.frame, 1);
    assert_eq!(summary.guest_instructions, None);
    assert_eq!(summary.executed_instructions, None);
    assert_eq!(machine.framebuffer().len(), lgemu_cps::FRAME_BUFFER_LEN);
    assert_eq!(
        machine.drain_audio_samples().len(),
        summary.generated_audio_samples
    );

    machine
        .load_state(&state)
        .expect("CPS-1 state must restore through the unified facade");
    assert_eq!(machine.frame(), 0);
    assert!(
        machine
            .into_lgarc_development_console()
            .expect_err("CPS-1 must not enter the LGARC-only development harness")
            .contains("LGARC-only")
    );
}

#[test]
fn cps1_vertical_layout_exposes_presentation_metadata_without_changing_raw_video_contract() {
    let machine = cps1_1941_machine_for_test();

    assert_eq!(
        machine.display_rotation(),
        ArcadeDisplayRotation::CounterClockwise90
    );
    assert_eq!(machine.framebuffer().len(), lgemu_cps::FRAME_BUFFER_LEN);
}

#[test]
fn cps1_input_preserves_all_six_cabinet_actions() {
    let input = cps1_input(ArcadeCabinetFrameInput {
        player1: ArcadeCabinetButtons {
            up: true,
            down: true,
            left: true,
            right: true,
            coin: true,
            start: true,
            action1: true,
            action2: true,
            action3: true,
            action4: true,
            action5: true,
            action6: true,
        },
        ..ArcadeCabinetFrameInput::default()
    });

    let buttons = input.player1;
    assert!(buttons.up && buttons.down && buttons.left && buttons.right);
    assert!(buttons.coin && buttons.start);
    assert!(buttons.lp && buttons.mp && buttons.hp);
    assert!(buttons.lk && buttons.mk && buttons.hk);
}

#[test]
fn media_backend_preserves_the_public_send_sync_contract() {
    fn assert_send_sync<T: Send + Sync>() {}

    assert_send_sync::<ArcadeMedia>();
}

#[test]
fn selector_runs_only_one_full_parser_and_rewinds_its_snapshot() {
    let bytes = empty_zip_bytes();
    let archive_bytes = bytes.len() as u64;
    let mut reader = Cursor::new(bytes);
    reader.set_position(archive_bytes);
    let adapters = [
        ArcadeArchiveAdapter {
            label: "rejected-test-board",
            board_id: ArcadeBoardId::CapcomCps1,
            max_archive_bytes: 1_024 * 1_024,
            select: reject_test_archive,
            parse: parser_must_not_run,
        },
        ArcadeArchiveAdapter {
            label: "selected-test-board",
            board_id: ArcadeBoardId::LgarcM68kV1,
            max_archive_bytes: 1_024 * 1_024,
            select: select_test_archive,
            parse: parse_rewound_test_archive,
        },
    ];

    let media = ArcadeMedia::from_zip_reader_with_adapters(
        Path::new("selector-test.zip"),
        reader,
        archive_bytes,
        &adapters,
        false,
    )
    .expect("the unique selector must run exactly its own parser");
    assert_eq!(media.board_id(), ArcadeBoardId::LgarcM68kV1);
}

#[test]
fn ambiguous_archive_selectors_fail_before_full_parsing() {
    let bytes = empty_zip_bytes();
    let archive_bytes = bytes.len() as u64;
    let adapters = [
        ArcadeArchiveAdapter {
            label: "candidate-a",
            board_id: ArcadeBoardId::LgarcM68kV1,
            max_archive_bytes: 1_024 * 1_024,
            select: select_test_archive,
            parse: parser_must_not_run,
        },
        ArcadeArchiveAdapter {
            label: "candidate-b",
            board_id: ArcadeBoardId::CapcomCps1,
            max_archive_bytes: 1_024 * 1_024,
            select: select_test_archive,
            parse: parser_must_not_run,
        },
    ];

    let error = ArcadeMedia::from_zip_reader_with_adapters(
        Path::new("ambiguous-test.zip"),
        Cursor::new(bytes),
        archive_bytes,
        &adapters,
        false,
    )
    .expect_err("two selector candidates must fail closed");
    assert!(
        error.contains("multiple registered board selectors"),
        "{error}"
    );
    assert!(error.contains("candidate-a"), "{error}");
    assert!(error.contains("candidate-b"), "{error}");
}

#[test]
fn archive_adapter_cannot_return_media_for_another_board() {
    let bytes = empty_zip_bytes();
    let archive_bytes = bytes.len() as u64;
    let adapters = [ArcadeArchiveAdapter {
        label: "miswired-adapter",
        board_id: ArcadeBoardId::LgarcM68kV1,
        max_archive_bytes: 1_024 * 1_024,
        select: select_test_archive,
        parse: parse_miswired_test_archive,
    }];

    let error = ArcadeMedia::from_zip_reader_with_adapters(
        Path::new("miswired-test.zip"),
        Cursor::new(bytes),
        archive_bytes,
        &adapters,
        false,
    )
    .expect_err("adapter and media board identities must agree");
    assert!(error.contains("declared board 'lgarc_m68k_v1'"), "{error}");
    assert!(error.contains("media for 'capcom_cps1'"), "{error}");
}

#[test]
fn archive_probe_limit_is_derived_from_the_supplied_adapter_registry() {
    let adapters = [
        ArcadeArchiveAdapter {
            label: "small-limit",
            board_id: ArcadeBoardId::LgarcM68kV1,
            max_archive_bytes: 64,
            select: reject_test_archive,
            parse: parser_must_not_run,
        },
        ArcadeArchiveAdapter {
            label: "large-limit",
            board_id: ArcadeBoardId::CapcomCps1,
            max_archive_bytes: 128,
            select: reject_test_archive,
            parse: parser_must_not_run,
        },
    ];

    assert_eq!(registered_adapter_probe_limit(&adapters), Ok(128));
}

#[test]
fn media_backend_cannot_return_a_runtime_for_another_board() {
    let media = ArcadeMedia {
        inner: Box::new(TestMediaBackend {
            media_board_id: ArcadeBoardId::LgarcM68kV1,
            runtime_board_id: ArcadeBoardId::CapcomCps1,
            summary_board_id: ArcadeBoardId::CapcomCps1,
        }),
    };

    let error = media
        .into_machine()
        .expect_err("media and runtime board identities must agree");
    assert!(error.contains("media for 'lgarc_m68k_v1'"), "{error}");
    assert!(error.contains("runtime for 'capcom_cps1'"), "{error}");
}

#[test]
fn runtime_cannot_return_a_summary_for_another_board() {
    let mut machine = ArcadeMachine {
        inner: Box::new(TestRuntimeBackend {
            board_id: ArcadeBoardId::LgarcM68kV1,
            summary_board_id: ArcadeBoardId::CapcomCps1,
            frame: 0,
        }),
    };

    let error = machine
        .run_frame(ArcadeCabinetFrameInput::default())
        .expect_err("runtime and summary board identities must agree");
    assert!(error.contains("runtime for 'lgarc_m68k_v1'"), "{error}");
    assert!(error.contains("summary for 'capcom_cps1'"), "{error}");
}

#[test]
fn adapter_diagnostics_bound_unicode_and_count_attempted_failures() {
    let mut diagnostics = AdapterFailureDiagnostics::with_adapter_capacity(12);
    let oversized = "界".repeat(MAX_ADAPTER_FAILURE_BYTES);
    for index in 0..12 {
        diagnostics.record(&format!("adapter-{index}"), &oversized);
    }

    assert_eq!(diagnostics.attempted_failures, 12);
    assert_eq!(diagnostics.details.len(), MAX_REPORTED_ADAPTER_FAILURES);
    assert_eq!(diagnostics.omitted_failures(), 4);
    assert!(
        diagnostics
            .details
            .iter()
            .all(|detail| detail.len() <= MAX_ADAPTER_FAILURE_BYTES)
    );
    assert_eq!(
        diagnostics.details.join("; ").len(),
        diagnostics.detail_bytes
    );
    assert!(diagnostics.detail_bytes <= MAX_ADAPTER_DIAGNOSTIC_BYTES);
    assert!(
        diagnostics
            .details
            .iter()
            .all(|detail| detail.ends_with("..."))
    );

    let rendered = diagnostics.render();
    assert!(rendered.contains("4 additional adapter failures omitted"));
}

#[test]
fn dynamic_backend_clone_preserves_identity_and_independent_state() {
    let lgarc = ArcadeMachine::from_lgarc_bytes(&crate::build_synthetic_arcade_rom())
        .expect("LGARC fixture must construct");
    let cps1 = cps1_machine_for_test();

    for mut original in [lgarc, cps1] {
        let mut cloned = original.clone();
        let board_id = original.board_id();
        let cloned_state = cloned.save_state().expect("clone state must serialize");
        assert_eq!(cloned.board_id(), board_id);

        original
            .run_frame(ArcadeCabinetFrameInput::default())
            .expect("original runtime must advance");
        assert_eq!(original.frame(), 1);
        assert_eq!(cloned.frame(), 0);
        assert_eq!(
            cloned
                .save_state()
                .expect("clone state must remain readable"),
            cloned_state
        );

        cloned
            .run_frame(ArcadeCabinetFrameInput::default())
            .expect("cloned runtime must advance independently");
        assert_eq!(cloned.board_id(), board_id);
        assert_eq!(cloned.frame(), 1);
    }
}

fn cps1_machine_for_test() -> ArcadeMachine {
    let cartridge = CpsCartridge::from_program_bytes(&[0_u8; 32])
        .expect("test-only CPS-1 developer cartridge must construct");
    let console =
        CpsConsole::from_cartridge(cartridge).expect("test-only CPS-1 console must construct");
    ArcadeMachine {
        inner: Box::new(Cps1RuntimeBackend(console)),
    }
}

fn cps1_1941_machine_for_test() -> ArcadeMachine {
    let mut cartridge = CpsCartridge::from_program_bytes(&[0_u8; 32])
        .expect("test-only CPS-1 developer cartridge must construct");
    cartridge.layout_id = Some("1941".to_owned());
    let console =
        CpsConsole::from_cartridge(cartridge).expect("registered CPS-1 fixture must construct");
    ArcadeMachine {
        inner: Box::new(Cps1RuntimeBackend(console)),
    }
}

struct TestMediaBackend {
    media_board_id: ArcadeBoardId,
    runtime_board_id: ArcadeBoardId,
    summary_board_id: ArcadeBoardId,
}

impl ArcadeMediaBackend for TestMediaBackend {
    fn board_id(&self) -> ArcadeBoardId {
        self.media_board_id
    }

    fn layout_id(&self) -> Option<&str> {
        None
    }

    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        Ok(Box::new(TestRuntimeBackend {
            board_id: self.runtime_board_id,
            summary_board_id: self.summary_board_id,
            frame: 0,
        }))
    }

    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        self.into_runtime()
    }
}

#[derive(Clone)]
struct TestRuntimeBackend {
    board_id: ArcadeBoardId,
    summary_board_id: ArcadeBoardId,
    frame: u64,
}

impl ArcadeRuntimeBackend for TestRuntimeBackend {
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }

    fn board_id(&self) -> ArcadeBoardId {
        self.board_id
    }

    fn game_title(&self) -> &str {
        "test runtime"
    }

    fn media_layout_id(&self) -> Option<&str> {
        None
    }

    fn display_rotation(&self) -> ArcadeDisplayRotation {
        ArcadeDisplayRotation::None
    }

    fn frame(&self) -> u64 {
        self.frame
    }

    fn cpu_cycles(&self) -> u64 {
        self.frame
    }

    fn diagnostic_program_counter(&self) -> u32 {
        0
    }

    fn run_frame(
        &mut self,
        _input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.frame = self.frame.saturating_add(1);
        Ok(ArcadeMachineFrameSummary {
            board_id: self.summary_board_id,
            frame: self.frame,
            cpu_cycles: self.frame,
            program_counter: 0,
            generated_audio_samples: 0,
            guest_instructions: None,
            executed_instructions: None,
        })
    }

    fn framebuffer(&self) -> &[u8] {
        &[]
    }

    fn drain_audio_samples(&mut self) -> Vec<f32> {
        Vec::new()
    }

    fn save_state(&self) -> Result<Vec<u8>, String> {
        Ok(self.frame.to_le_bytes().to_vec())
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), String> {
        let bytes: [u8; 8] = state
            .try_into()
            .map_err(|_| "test runtime state must contain one u64".to_owned())?;
        self.frame = u64::from_le_bytes(bytes);
        Ok(())
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

fn select_test_archive(
    _archive_identity: &Path,
    _probe: &crate::board_adapter::ArcadeArchiveProbe,
) -> ArcadeArchiveSelection {
    ArcadeArchiveSelection::Candidate
}

fn reject_test_archive(
    _archive_identity: &Path,
    _probe: &crate::board_adapter::ArcadeArchiveProbe,
) -> ArcadeArchiveSelection {
    ArcadeArchiveSelection::Rejected("not this test board".to_owned())
}

fn parse_rewound_test_archive(
    _archive_identity: &Path,
    reader: &mut dyn crate::board_adapter::ReadSeek,
    _archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    let position = reader
        .stream_position()
        .map_err(|error| format!("test parser failed to inspect position: {error}"))?;
    if position != 0 {
        return Err(format!("test parser started at byte {position}"));
    }
    Ok(Box::new(TestMediaBackend {
        media_board_id: ArcadeBoardId::LgarcM68kV1,
        runtime_board_id: ArcadeBoardId::LgarcM68kV1,
        summary_board_id: ArcadeBoardId::LgarcM68kV1,
    }))
}

fn parse_miswired_test_archive(
    _archive_identity: &Path,
    _reader: &mut dyn crate::board_adapter::ReadSeek,
    _archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    Ok(Box::new(TestMediaBackend {
        media_board_id: ArcadeBoardId::CapcomCps1,
        runtime_board_id: ArcadeBoardId::CapcomCps1,
        summary_board_id: ArcadeBoardId::CapcomCps1,
    }))
}

fn parser_must_not_run(
    _archive_identity: &Path,
    _reader: &mut dyn crate::board_adapter::ReadSeek,
    _archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    panic!("non-selected or ambiguous adapter parser must not run")
}

fn empty_zip_bytes() -> Vec<u8> {
    let cursor = Cursor::new(Vec::new());
    let archive = zip::ZipWriter::new(cursor);
    archive
        .finish()
        .expect("empty ZIP fixture must finish")
        .into_inner()
}

fn archive_path(label: &str) -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock must be after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("langameos-arcade-{label}-{nonce}.zip"))
}
