//! Opt-in local diagnostics for the compiled, exact `sfiii3n` no-CD research profile.
//!
//! The profile resolves only the selected caller-owned archive through `arcade-set-media` and
//! validates every declared member before CPS-3 receives bytes. The execution probes use the
//! reviewed fixed-set compatibility binding and do not claim a product launch, complete renderer, sound
//! path, SCSI implementation, or playability result.

use std::path::PathBuf;

use arcade_set_media::ArcadeSetResolveLimits;
use lgemu_cps3::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, CPS3_REFERENCE_VIDEO_VBLANK_START_TICK,
    CPS3_SFIII3N_BOOT_FLASH_BYTE_LEN, CPS3_SFIII3N_PROGRAM_SIMM_BYTE_LEN, CPS3_SIMM1_BASE_ADDRESS,
    CPS3_SIMM2_BASE_ADDRESS, CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES,
    CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS, Cps3BusAccessWidth, Cps3CabinetInput,
    Cps3ExecutionInterval, Cps3IrqAckLine, Cps3MainCpuBoard, Cps3NoCdResearchSession,
    Cps3ProgramViews, Cps3ResearchTimeSlice, Cps3ResearchTimeSliceResult, Cps3WritableRam,
    sfiii3n_research_board_manifest,
};
use lgemu_sh2::Sh2Endianness;

#[test]
#[ignore = "requires a user-supplied local sfiii3.zip under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_media_resolves_against_the_compiled_contract() {
    let media = resolve_local_sfiii3n_media();

    assert_eq!(media.manifest_id(), "sfiii3n.cps3.research");
    assert_eq!(media.manifest_revision(), 1);
    assert_eq!(media.selected_set_id(), "sfiii3n");
    assert_eq!(media.simm_lane_count(), 40);
    assert_ne!(media.content_identity_sha256(), &[0; 32]);
}

#[test]
#[ignore = "requires a user-supplied local sfiii3.zip under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_media_forms_security_opcode_views() {
    let views = prepare_local_views();

    assert_eq!(views.data_mappings().count(), 3);
    assert_eq!(
        views.opcode_images().len(),
        1,
        "only the immutable boot flash keeps a static opcode image"
    );
    assert_eq!(views.graphics_source_mappings().count(), 16);
    assert!(has_distinct_data_and_opcode_probe(
        &views,
        CPS3_BOOT_FLASH_BASE_ADDRESS,
        CPS3_SFIII3N_BOOT_FLASH_BYTE_LEN.min(4096),
    ));
    assert!(has_distinct_data_and_opcode_probe(
        &views,
        CPS3_SIMM1_BASE_ADDRESS,
        CPS3_SFIII3N_PROGRAM_SIMM_BYTE_LEN.min(4096),
    ));
    assert!(has_distinct_data_and_opcode_probe(
        &views,
        CPS3_SIMM2_BASE_ADDRESS,
        CPS3_SFIII3N_PROGRAM_SIMM_BYTE_LEN.min(4096),
    ));

    let _board = board_from_views(views);
}

#[test]
#[ignore = "requires a user-supplied local sfiii3.zip under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_forms_and_steps_an_isolated_no_cd_research_session() {
    const BOOT_WINDOW_INSTRUCTIONS: u32 = 4_000_000;
    const EXECUTION_QUANTUM_INSTRUCTIONS: u32 = 250_000;
    const MAXIMUM_SESSION_STEPS: u32 = 32;

    let mut session = Cps3NoCdResearchSession::new(resolve_local_sfiii3n_media())
        .expect("the verified sfiii3n media forms an isolated no-CD research session");
    assert_eq!(session.selected_set_id(), "sfiii3n");

    let mut retired = 0_u32;
    let mut steps = 0_u32;
    while retired < BOOT_WINDOW_INSTRUCTIONS && steps < MAXIMUM_SESSION_STEPS {
        let budget = (BOOT_WINDOW_INSTRUCTIONS - retired).min(EXECUTION_QUANTUM_INSTRUCTIONS);
        let summary = session
            .step(Cps3CabinetInput::default(), budget)
            .unwrap_or_else(|error| {
                panic!(
                    "sfiii3n no-CD research session failed after {retired} retired instructions: {error}; CPU checkpoint: {:?}",
                    session.cpu_checkpoint()
                )
            });
        assert!(summary.ppu_timing_available);
        assert!(summary.reference_video_timing_available);
        retired = retired.saturating_add(summary.execution.instructions_retired);
        steps = steps.saturating_add(1);
    }

    assert_eq!(
        retired, BOOT_WINDOW_INSTRUCTIONS,
        "sfiii3n no-CD research session did not retire the requested boot window"
    );
    let checkpoint = session.cpu_checkpoint();
    let ppu = session
        .ppu_render_view()
        .expect("the sfiii3n research session retains a complete PPU render view");
    let populated_sprite_bytes = ppu
        .sprite_list()
        .get(4..)
        .unwrap_or_default()
        .iter()
        .filter(|byte| **byte != 0)
        .count();
    assert!(
        populated_sprite_bytes > 0,
        "sfiii3n did not publish a non-empty CPS-3 sprite-list snapshot; checkpoint={checkpoint:?}"
    );
    let preview_report = session
        .render_sprite_preview()
        .expect("the sfiii3n research session retains its sprite-preview source state");
    assert_eq!(
        session
            .sprite_preview_rgba()
            .expect("the sfiii3n research session retained its rendered sprite preview")
            .len(),
        CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES
    );
    assert!(
        !preview_report.work_limit_reached,
        "sfiii3n diagnostic sprite preview exceeded its bounded work budget: {preview_report:?}"
    );
}

#[test]
#[ignore = "requires a user-supplied local sfiii3.zip under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_first_sh2_instruction_retires() {
    let views = prepare_local_views();
    let mut board = board_from_views(views);
    let start_pc = board.cpu().pc();
    let interval =
        run_one_instruction_or_report(&mut board, "CPS3_SFIII3N_SH2_FIRST_INSTRUCTION_BLOCKED");
    assert_eq!(interval.start_pc, start_pc);
    assert_eq!(interval.instructions_retired, 1);
}

#[test]
#[ignore = "requires a user-supplied local sfiii3.zip and CPS-3 SH-2/device support for its bounded reset interval"]
fn local_sfiii3n_initial_sh2_interval_retires() {
    const INITIAL_INSTRUCTION_BUDGET: u32 = 3_000_000;
    const PROVEN_INITIAL_INTERVAL_END_PC: u32 = 0x0000_ca7c;
    const BOOT_ROM_END_EXCLUSIVE_ADDRESS: u32 = 0x0008_0000;

    let views = prepare_local_views();
    let mut board = board_from_views(views);
    let start_pc = board.cpu().pc();
    for expected_retired in 1..=INITIAL_INSTRUCTION_BUDGET {
        let interval =
            run_one_instruction_or_report(&mut board, "CPS3_SFIII3N_SH2_INITIAL_INTERVAL_BLOCKED");
        if expected_retired == 1 {
            assert_eq!(interval.start_pc, start_pc);
        }
        assert_eq!(interval.instructions_retired, 1);
    }
    assert_eq!(
        board.cpu().instructions_retired(),
        u64::from(INITIAL_INSTRUCTION_BUDGET)
    );
    assert_eq!(board.cpu().pc(), PROVEN_INITIAL_INTERVAL_END_PC);
    let boot_rom_writes = board
        .boot_rom_write_state()
        .expect("the explicit CPS-3 board owns boot-ROM write diagnostics");
    assert!(boot_rom_writes.write_count() > 0);
    assert!(
        boot_rom_writes
            .last_write()
            .is_some_and(|access| access.address() < BOOT_ROM_END_EXCLUSIVE_ADDRESS)
    );
    let unselected_bus = board
        .unselected_ppu_bus_state()
        .expect("the explicit CPS-3 board owns unselected PPU-bus diagnostics");
    assert!(unselected_bus.write_count() > 0);
    assert_eq!(
        unselected_bus
            .last_write()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS + 2,
            Cps3BusAccessWidth::Word,
        ))
    );
}

#[test]
#[ignore = "requires a user-supplied local sfiii3.zip under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_latches_vblank_with_reviewed_compatibility_data() {
    let views = prepare_local_views();
    let mut board = board_from_views(views);
    let vblank_slice = run_research_slice_or_report(
        &mut board,
        Cps3ResearchTimeSlice {
            instruction_budget: 1,
            ppu_elapsed_microseconds: 0,
            reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK),
        },
        "CPS3_SFIII3N_VBLANK_LATCH_BLOCKED",
    );
    assert!(vblank_slice.reference_video_timing_available);
    assert!(vblank_slice.vblank_risen);
    assert!(
        board
            .irq_state()
            .expect("the explicit CPS-3 board owns IRQ source latches")
            .is_asserted(Cps3IrqAckLine::Irq12),
        "the explicit VBlank research boundary must latch IRQ12 before any unsupported device behavior is inferred"
    );
}

#[test]
#[ignore = "requires a user-supplied local sfiii3.zip and the CPS-3 custom-SH-2 compatibility probe"]
fn local_sfiii3n_retires_the_first_custom_unaligned_boot_write_after_sprite_dma_completion() {
    const PRE_DMA_COMPLETION_INTERVAL_BUDGET: u32 = 2_000_000;
    const PRE_DMA_COMPLETION_INTERVALS: u32 = 2;
    const SPRITE_DMA_COMPLETION_MICROSECONDS: u32 = 4;
    const INSTRUCTIONS_TO_UNALIGNED_BOOT_WRITE: u32 = 3_725;
    const UNALIGNED_BOOT_WRITE_PC: u32 = 0x0001_3dce;
    const NEXT_PC_AFTER_UNALIGNED_BOOT_WRITE: u32 = 0x0001_3dd0;
    const UNALIGNED_BOOT_WRITE_ADDRESS: u32 = 5;

    let views = prepare_local_views();
    let mut board = board_from_views(views);
    for _ in 0..PRE_DMA_COMPLETION_INTERVALS {
        let interval = run_interval_or_report(
            &mut board,
            PRE_DMA_COMPLETION_INTERVAL_BUDGET,
            "CPS3_SFIII3N_PRE_DMA_COMPLETION_BLOCKED",
        );
        assert_eq!(
            interval.instructions_retired,
            PRE_DMA_COMPLETION_INTERVAL_BUDGET
        );
    }
    assert_eq!(board.cpu().pc(), 0x0000_ca7c);

    let resumed = run_research_slice_or_report(
        &mut board,
        Cps3ResearchTimeSlice {
            instruction_budget: INSTRUCTIONS_TO_UNALIGNED_BOOT_WRITE,
            ppu_elapsed_microseconds: SPRITE_DMA_COMPLETION_MICROSECONDS,
            reference_video_ticks: 0,
        },
        "CPS3_SFIII3N_POST_SPRITE_DMA_BLOCKED",
    );
    assert!(resumed.ppu_timing_available);
    assert_eq!(
        resumed.execution.instructions_retired,
        INSTRUCTIONS_TO_UNALIGNED_BOOT_WRITE
    );
    assert_eq!(board.cpu().pc(), UNALIGNED_BOOT_WRITE_PC);

    let boot_writes_before = board
        .boot_rom_write_state()
        .expect("the explicit CPS-3 board owns boot-ROM write diagnostics")
        .write_count();
    let unaligned_write = run_research_slice_or_report(
        &mut board,
        Cps3ResearchTimeSlice {
            instruction_budget: 1,
            ppu_elapsed_microseconds: 0,
            reference_video_ticks: 0,
        },
        "CPS3_SFIII3N_UNALIGNED_BOOT_WRITE_BLOCKED",
    );
    assert_eq!(unaligned_write.execution.instructions_retired, 1);
    assert_eq!(board.cpu().pc(), NEXT_PC_AFTER_UNALIGNED_BOOT_WRITE);
    let boot_writes_after = board
        .boot_rom_write_state()
        .expect("the explicit CPS-3 board owns boot-ROM write diagnostics");
    assert_eq!(boot_writes_after.write_count(), boot_writes_before + 1);
    assert_eq!(
        boot_writes_after
            .last_write()
            .map(|access| (access.address(), access.width())),
        Some((UNALIGNED_BOOT_WRITE_ADDRESS, Cps3BusAccessWidth::Word))
    );
}

fn run_one_instruction_or_report(
    board: &mut Cps3MainCpuBoard,
    diagnostic_label: &str,
) -> Cps3ExecutionInterval {
    run_interval_or_report(board, 1, diagnostic_label)
}

fn run_interval_or_report(
    board: &mut Cps3MainCpuBoard,
    instruction_budget: u32,
    diagnostic_label: &str,
) -> Cps3ExecutionInterval {
    board
        .run_interval(instruction_budget)
        .unwrap_or_else(|error| {
            panic!(
                "{diagnostic_label}: error={error}; instruction_budget={instruction_budget}; {}",
                board_diagnostic_state(board),
            )
        })
}

fn run_research_slice_or_report(
    board: &mut Cps3MainCpuBoard,
    slice: Cps3ResearchTimeSlice,
    diagnostic_label: &str,
) -> Cps3ResearchTimeSliceResult {
    board.run_research_time_slice(slice).unwrap_or_else(|error| {
        panic!(
            "{diagnostic_label}: error={error}; instruction_budget={}; ppu_elapsed_microseconds={}; reference_video_ticks={}; {}",
            slice.instruction_budget,
            slice.ppu_elapsed_microseconds,
            slice.reference_video_ticks,
            board_diagnostic_state(board),
        )
    })
}

fn board_diagnostic_state(board: &Cps3MainCpuBoard) -> String {
    let first_scsi_trace = board
        .scsi_trace_state()
        .and_then(|state| state.first_access());
    let graphics_flash_bank = board.ppu_state().map(|state| state.graphics_flash_bank());
    let irq12_asserted = board
        .irq_state()
        .map(|state| state.is_asserted(Cps3IrqAckLine::Irq12));
    format!(
        "pc={:#010x}; retired={}; waiting_for_interrupt={}; irq12_asserted={irq12_asserted:?}; first_scsi_trace={first_scsi_trace:?}; graphics_flash_bank={graphics_flash_bank:?}",
        board.cpu().pc(),
        board.cpu().instructions_retired(),
        board.cpu().is_sleeping(),
    )
}

fn prepare_local_views() -> Cps3ProgramViews {
    resolve_local_sfiii3n_media()
        .prepare_program_views()
        .expect("the compiled sfiii3n profile prepares views with reviewed compatibility data")
}

fn board_from_views(views: Cps3ProgramViews) -> Cps3MainCpuBoard {
    // This validates only SH-2 reset admission from the prepared opcode-view boot vectors. It
    // deliberately does not create a scheduler, peripheral map, video, audio, input, CHD/SCSI
    // path, or product launch claim.
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0200_0000, 0x0008_0000)
            .expect("the local probe work-RAM mapping is valid"),
        Sh2Endianness::Big,
    )
    .expect("the local program views do not overlap work RAM");
    board
        .reset_from_boot_vectors()
        .expect("the prepared boot opcode view contains complete mapped PC and stack vectors");
    board
}

fn resolve_local_sfiii3n_media() -> lgemu_cps3::Cps3NoCdResearchBoundMedia {
    let manifest =
        sfiii3n_research_board_manifest().expect("the compiled sfiii3n profile is valid");
    manifest
        .resolve_from_media_root(
            &local_media_root(),
            ArcadeSetResolveLimits::default(),
            |_, _, _| false,
        )
        .expect("the local sfiii3.zip satisfies the compiled sfiii3n media contract")
}

fn local_media_root() -> PathBuf {
    std::env::var_os("LANGAME_CPS3_ROM_ROOT")
        .map(PathBuf::from)
        .expect("set LANGAME_CPS3_ROM_ROOT to the local read-only archive directory")
}

fn has_distinct_data_and_opcode_probe(
    views: &Cps3ProgramViews,
    base_address: u32,
    byte_len: usize,
) -> bool {
    (0..byte_len).any(|offset| {
        let address = base_address + u32::try_from(offset).expect("bounded local probe offset");
        views.read_data_u8(address) != views.fetch_opcode_u8(address)
    })
}
