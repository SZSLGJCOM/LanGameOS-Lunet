//! Cross-boundary CPS-3 boot-chain regression using only synthetic, caller-owned media.
//!
//! This is deliberately not a real ROM, CD/SCSI, renderer, audio, or playability test. It proves
//! that the independently bounded preparation, reset, EEPROM, SLEEP, IRQ, acknowledge, and RTE
//! components keep their agreed interfaces when composed.

use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_cps3::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, CPS3_EEPROM_BASE_ADDRESS, CPS3_IRQ12_ACK_ADDRESS,
    CPS3_REFERENCE_VIDEO_VBLANK_START_TICK, CPS3_SIMM1_BASE_ADDRESS, Cps3ArchiveMember,
    Cps3ExecutionInterval, Cps3InstalledMedia, Cps3InstalledMediaManifest, Cps3IrqAckLine,
    Cps3MainCpuBoard, Cps3MainCpuError, Cps3ResearchTimeSlice, Cps3SecurityDevice, Cps3SecurityKey,
    Cps3SecurityProfile, Cps3SecurityRange, Cps3SecuritySimmRange, Cps3SecurityTransform,
    Cps3SimmLaneMember, Cps3SimmLocation, Cps3WritableRam,
};
use lgemu_sh2::Sh2Endianness;

const BOOT_BYTE_LEN: usize = 0x11c;

fn member(path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new("synthetic", path).expect("synthetic member path is safe")
}

fn location(lane: u8) -> Cps3SimmLocation {
    Cps3SimmLocation::new(1, lane).expect("synthetic SIMM 1 lane is valid")
}

fn resolved_rom(id: &str, member_path: &str, bytes: &[u8]) -> ResolvedRom {
    ResolvedRom {
        id: id.to_owned(),
        bytes: bytes.to_vec(),
        sha256: "synthetic-only".to_owned(),
        crc32: 0,
        source_archive_id: "synthetic".to_owned(),
        source_member_path: member_path.to_owned(),
    }
}

fn installed_media(raw_boot: &[u8]) -> Cps3InstalledMedia {
    let boot_member = member("boot.bin");
    let lane_bytes = [[0x10], [0x20], [0x30], [0x40]];
    let mut manifest_lanes = Vec::with_capacity(lane_bytes.len());
    let mut roms = vec![resolved_rom("boot", "boot.bin", raw_boot)];
    for (lane, bytes) in lane_bytes.iter().enumerate() {
        let lane = u8::try_from(lane).expect("the fixture has four SIMM lanes");
        let path = format!("simm1.{lane}");
        manifest_lanes.push(Cps3SimmLaneMember::new(location(lane), member(&path)));
        roms.push(resolved_rom(&path, &path, bytes));
    }

    let manifest = Cps3InstalledMediaManifest::preinstalled(boot_member, manifest_lanes);
    let set = ResolvedArcadeSet {
        selected_set_id: "synthetic_boot_chain".to_owned(),
        board_id: "capcom_cps3".to_owned(),
        roms,
        disks: Vec::new(),
        content_identity_sha256: [0x6b; 32],
    };
    Cps3InstalledMedia::from_resolved_set(set, &manifest)
        .expect("all synthetic archive members resolve explicitly")
}

fn security_profile(key: Cps3SecurityKey) -> Cps3SecurityProfile {
    let boot_range = Cps3SecurityRange::new(
        Cps3SecurityDevice::BootFlash,
        CPS3_BOOT_FLASH_BASE_ADDRESS,
        BOOT_BYTE_LEN,
        Cps3SecurityTransform::AddressMaskXor,
    )
    .expect("synthetic boot range is canonical and dword-sized");
    let simm_range = Cps3SecurityRange::new(
        Cps3SecurityDevice::Simm1,
        CPS3_SIMM1_BASE_ADDRESS,
        4,
        Cps3SecurityTransform::AddressMaskXor,
    )
    .expect("synthetic SIMM range is canonical and dword-sized");
    let simm1 = Cps3SecuritySimmRange::new(
        simm_range,
        [location(0), location(1), location(2), location(3)],
    )
    .expect("all synthetic SIMM lanes are explicit and ordered");

    Cps3SecurityProfile::new(key, boot_range, simm1, None)
        .expect("synthetic profile has non-overlapping canonical devices")
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn expected_boot_opcode_image() -> Vec<u8> {
    let mut bytes = vec![0; BOOT_BYTE_LEN];
    put_u32(&mut bytes, 0x000, 0x0000_0020);
    put_u32(&mut bytes, 0x004, 0x0000_0300);
    put_u32(&mut bytes, 0x118, 0x0000_0060); // IRQ12 autovector: 0x46 * 4

    for (offset, opcode) in [
        (0x020, 0xd106), // MOV.L @(6,PC),R1 -> EEPROM backing-store proxy
        (0x022, 0xd207), // MOV.L @(7,PC),R2 -> value
        (0x024, 0x2122), // MOV.L R2,@R1
        (0x026, 0xd307), // MOV.L @(7,PC),R3 -> EEPROM selection proxy
        (0x028, 0x6031), // MOV.W @R3,R0
        (0x02a, 0xd407), // MOV.L @(7,PC),R4 -> EEPROM data proxy
        (0x02c, 0x6541), // MOV.W @R4,R5
        (0x02e, 0xe000), // MOV #0,R0
        (0x030, 0x400e), // LDC R0,SR
        (0x032, 0x0009), // LDC interrupt interlock
        (0x034, 0x001b), // SLEEP
        (0x036, 0xe107), // MOV #7,R1 (one-time SLEEP resume sentinel)
        (0x038, 0x0009),
        (0x03a, 0x0009),
        (0x060, 0xd102), // MOV.L @(2,PC),R1 -> IRQ12 acknowledge aperture
        (0x062, 0xe000), // MOV #0,R0
        (0x064, 0x2102), // MOV.L R0,@R1
        (0x066, 0x002b), // RTE
        (0x068, 0x0009), // RTE delay slot
    ] {
        put_u16(&mut bytes, offset, opcode);
    }
    put_u32(&mut bytes, 0x03c, CPS3_EEPROM_BASE_ADDRESS + 0x80);
    put_u32(&mut bytes, 0x040, 0x1122_3344);
    put_u32(&mut bytes, 0x044, CPS3_EEPROM_BASE_ADDRESS + 0x100);
    put_u32(&mut bytes, 0x048, CPS3_EEPROM_BASE_ADDRESS + 0x202);
    put_u32(&mut bytes, 0x06c, CPS3_IRQ12_ACK_ADDRESS);
    bytes
}

fn raw_boot_for_opcode_image(key: Cps3SecurityKey, opcode_bytes: &[u8]) -> Vec<u8> {
    assert_eq!(
        opcode_bytes.len() % 4,
        0,
        "security operates on complete dwords"
    );
    let mut raw_bytes = opcode_bytes.to_vec();
    for (word_index, bytes) in raw_bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let address = u32::try_from(word_index)
            .expect("fixture word index fits in u32")
            .checked_mul(4)
            .expect("fixture dword address fits in u32");
        let opcode = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let raw = opcode
            ^ key
                .mask_for_dword(address)
                .expect("fixture dword address is aligned");
        bytes.copy_from_slice(&raw.to_be_bytes());
    }
    raw_bytes
}

#[test]
fn prepared_security_boot_flow_connects_vectors_eeprom_sleep_and_acknowledged_irq() {
    let key = Cps3SecurityKey::new(0x1234_5678, 0x0bad_c0de);
    let expected_opcode = expected_boot_opcode_image();
    let raw_boot = raw_boot_for_opcode_image(key, &expected_opcode);
    assert_ne!(
        &raw_boot[..8],
        &expected_opcode[..8],
        "the fixture must require the explicit security preparation path"
    );

    let views = security_profile(key)
        .prepare_program_views(installed_media(&raw_boot))
        .expect("synthetic raw boot and explicit SIMM lanes prepare opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0000_0200, 0x100).expect("stack RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("prepared program views and stack RAM do not overlap");

    assert!(matches!(
        board.run_research_time_slice(Cps3ResearchTimeSlice {
            instruction_budget: 1,
            ppu_elapsed_microseconds: 100,
            reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK),
        }),
        Err(Cps3MainCpuError::ResetRequired)
    ));
    assert_eq!(
        board
            .reference_video_timing_state()
            .expect("split board owns the reference video state")
            .tick_in_frame(),
        0,
        "an unreset slice must not advance board devices"
    );

    board
        .reset_from_boot_vectors()
        .expect("prepared opcode vectors select the entry point and stack pointer");
    assert_eq!(board.cpu().pc(), 0x20);
    assert_eq!(board.cpu().register(15), Ok(0x300));

    assert!(matches!(
        board.run_research_time_slice(Cps3ResearchTimeSlice {
            instruction_budget: 0,
            ppu_elapsed_microseconds: 100,
            reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK),
        }),
        Err(Cps3MainCpuError::EmptyIntervalInstructionBudget)
    ));
    assert_eq!(
        board
            .reference_video_timing_state()
            .expect("split board owns the reference video state")
            .tick_in_frame(),
        0,
        "an empty slice must not advance board devices"
    );

    let boot_slice = board
        .run_research_time_slice(Cps3ResearchTimeSlice {
            instruction_budget: 11,
            ppu_elapsed_microseconds: 0,
            reference_video_ticks: 0,
        })
        .expect("the composed boot prefix enters SLEEP");
    assert!(boot_slice.ppu_timing_available);
    assert!(boot_slice.reference_video_timing_available);
    assert!(!boot_slice.vblank_risen);
    assert_eq!(
        boot_slice.execution,
        Cps3ExecutionInterval {
            start_pc: 0x20,
            end_pc: 0x34,
            instructions_retired: 11,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: true,
        }
    );
    assert_eq!(
        &board
            .eeprom_storage()
            .expect("explicit board owns the EEPROM backing")
            .bytes()[..4],
        &[0x11, 0x22, 0x33, 0x44]
    );
    assert_eq!(board.cpu().register(5), Ok(0x1122));
    let mut fork = board.clone();
    assert_eq!(fork.cpu().pc(), board.cpu().pc());
    assert_eq!(
        fork.cpu().instructions_retired(),
        board.cpu().instructions_retired()
    );
    fork.poke_ram_byte(0x200, 0x42).unwrap();
    assert_eq!(fork.ram_byte(0x200).unwrap(), 0x42);
    assert_eq!(board.ram_byte(0x200).unwrap(), 0);
    // Seven fixture instructions cover IRQ entry, acknowledge, RTE and the
    // resume sentinel; bytes after that program are data, not executable code.
    let slice = Cps3ResearchTimeSlice {
        instruction_budget: 7,
        ppu_elapsed_microseconds: 0,
        reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK),
    };
    let mut baseline = board.clone();
    assert_eq!(
        fork.run_research_time_slice(slice).unwrap(),
        baseline.run_research_time_slice(slice).unwrap()
    );
    assert_eq!(fork.cpu().pc(), baseline.cpu().pc());
    assert_eq!(fork.cpu().pc(), 0x38);
    assert_eq!(fork.cpu().register(1), Ok(7));
    assert_eq!(board.cpu().pc(), 0x34);
    assert_eq!(
        board
            .run_interval(1)
            .expect("SLEEP does not retire without an eligible interrupt"),
        Cps3ExecutionInterval {
            start_pc: 0x34,
            end_pc: 0x34,
            instructions_retired: 0,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: true,
        }
    );

    let vblank_slice = board
        .run_research_time_slice(Cps3ResearchTimeSlice {
            instruction_budget: 1,
            ppu_elapsed_microseconds: 0,
            reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK),
        })
        .expect("a VBlank boundary wakes SLEEP through the same slice arbitration");
    assert!(vblank_slice.ppu_timing_available);
    assert!(vblank_slice.reference_video_timing_available);
    assert!(vblank_slice.vblank_risen);
    assert!(
        board
            .irq_state()
            .expect("split board exposes IRQ source latches")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert_eq!(
        vblank_slice.execution,
        Cps3ExecutionInterval {
            start_pc: 0x34,
            end_pc: 0x62,
            instructions_retired: 1,
            delay_slots_retired: 0,
            interrupts_accepted: 1,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(board.cpu().register(15), Ok(0x2f8));
    assert!(
        board
            .irq_state()
            .expect("accepting an IRQ never acknowledges its source")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );

    assert_eq!(
        board
            .run_interval(3)
            .expect("the IRQ handler acknowledges then retires RTE"),
        Cps3ExecutionInterval {
            start_pc: 0x62,
            end_pc: 0x68,
            instructions_retired: 3,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(board.cpu().register(15), Ok(0x300));
    assert!(
        !board
            .irq_state()
            .expect("the handler's exact aperture clears IRQ12")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("split board records write-only acknowledges")
            .count(Cps3IrqAckLine::Irq12),
        1
    );

    assert_eq!(
        board
            .run_interval(1)
            .expect("RTE delay slot returns to the saved SLEEP address"),
        Cps3ExecutionInterval {
            start_pc: 0x68,
            end_pc: 0x34,
            instructions_retired: 1,
            delay_slots_retired: 1,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("the saved SLEEP retires once without sleeping again")
            .end_pc,
        0x36
    );
    assert!(!board.cpu().is_sleeping());
    assert_eq!(
        board
            .run_interval(1)
            .expect("the resumed normal instruction retires")
            .end_pc,
        0x38
    );
    assert_eq!(board.cpu().register(1), Ok(7));
}
