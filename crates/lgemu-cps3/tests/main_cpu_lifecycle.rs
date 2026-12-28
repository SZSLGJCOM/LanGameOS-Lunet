use lgemu_cps3::{
    Cps3BusError, Cps3MainCpuBoard, Cps3MainCpuError, Cps3MemoryMapError, Cps3ProgramImage,
    Cps3WritableRam,
};
use lgemu_sh2::Sh2Endianness;

fn board_program(base_address: u32, words: &[u16]) -> Cps3ProgramImage {
    let mut bytes = Vec::with_capacity(words.len() * 2);
    for word in words {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    Cps3ProgramImage::from_board_bytes(base_address, bytes).expect("fixture mapping is valid")
}

#[test]
fn mapped_memory_debug_reports_shape_without_dumping_contents() {
    let program = Cps3ProgramImage::from_board_bytes(0x100, [0xde, 0xad, 0xbe, 0xef])
        .expect("fixture program mapping is valid");
    let ram = Cps3WritableRam::new(0x200, 4).expect("fixture RAM mapping is valid");

    let program_debug = format!("{program:?}");
    assert!(program_debug.contains("byte_len: 4"));
    assert!(program_debug.contains("<redacted>"));
    assert!(!program_debug.contains("222"));
    assert!(!program_debug.contains("173"));

    let ram_debug = format!("{ram:?}");
    assert!(ram_debug.contains("byte_len: 4"));
    assert!(ram_debug.contains("<redacted>"));
    assert!(!ram_debug.contains("[0, 0, 0, 0]"));
}

#[test]
fn explicit_mapped_fixture_resets_runs_multiple_intervals_and_observes_ram() {
    let program = board_program(
        0x0000_0100,
        &[
            0xe120, // MOV #0x20,R1
            0xe05a, // MOV #0x5a,R0
            0x2100, // MOV.B R0,@R1
            0x6210, // MOV.B @R1,R2
            0xa000, // BRA target after the delay slot
            0x7001, // ADD #1,R0 (delay slot)
            0xaffe, // BRA to itself
            0x7201, // ADD #1,R2 (delay slot)
        ],
    );
    let ram = Cps3WritableRam::new(0x0000_0020, 0x20).expect("fixture RAM is valid");
    let mut board = Cps3MainCpuBoard::new(program, ram, Sh2Endianness::Big)
        .expect("fixture mappings do not overlap");
    assert_eq!(board.irq_state(), None);

    board.reset(0x0000_0100).expect("mapped reset entry");
    let first = board.run_interval(6).expect("first execution interval");
    assert_eq!(first.start_pc, 0x0000_0100);
    assert_eq!(first.end_pc, 0x0000_010c);
    assert_eq!(first.instructions_retired, 6);
    assert_eq!(first.delay_slots_retired, 1);
    assert!(!first.waiting_for_interrupt);
    assert_eq!(board.ram_byte(0x0000_0020), Ok(0x5a));
    assert_eq!(board.cpu().register(0), Ok(0x5b));
    assert_eq!(board.cpu().register(2), Ok(0x5a));

    let second = board.run_interval(4).expect("second execution interval");
    assert_eq!(second.start_pc, 0x0000_010c);
    assert_eq!(second.end_pc, 0x0000_010c);
    assert_eq!(second.instructions_retired, 4);
    assert_eq!(second.delay_slots_retired, 2);
    assert!(!second.waiting_for_interrupt);
    assert_eq!(board.cpu().register(2), Ok(0x5c));
    assert_eq!(board.cpu().instructions_retired(), 10);
}

#[test]
fn mapped_program_is_read_only_to_the_cpu() {
    let program = board_program(
        0,
        &[
            0xe100, // MOV #0,R1
            0xe055, // MOV #0x55,R0
            0x2100, // MOV.B R0,@R1
        ],
    );
    let ram = Cps3WritableRam::new(0x20, 0x20).expect("fixture RAM is valid");
    let mut board = Cps3MainCpuBoard::new(program, ram, Sh2Endianness::Big)
        .expect("fixture mappings do not overlap");
    board.reset(0).expect("mapped reset entry");

    assert!(matches!(
        board.run_interval(3),
        Err(Cps3MainCpuError::BusAccess {
            pc: 4,
            error: Cps3BusError::ProgramWrite { address: 0 },
            unmapped_access: None,
        })
    ));
}

#[test]
fn board_requires_non_overlapping_explicit_regions_and_a_program_entry() {
    let program = board_program(0x100, &[0x0009]);
    let ram = Cps3WritableRam::new(0x101, 0x10).expect("fixture RAM shape is valid");
    assert!(matches!(
        Cps3MainCpuBoard::new(program, ram, Sh2Endianness::Big),
        Err(Cps3MemoryMapError::OverlappingProgramAndRam)
    ));

    let program = board_program(0x100, &[0x0009]);
    let ram = Cps3WritableRam::new(0x200, 0x10).expect("fixture RAM is valid");
    let mut board = Cps3MainCpuBoard::new(program, ram, Sh2Endianness::Big)
        .expect("fixture mappings do not overlap");
    assert!(matches!(
        board.run_interval(1),
        Err(Cps3MainCpuError::ResetRequired)
    ));
    assert!(matches!(
        board.reset(0x200),
        Err(Cps3MainCpuError::ResetEntryOutsideProgram { entry_point: 0x200 })
    ));
}
