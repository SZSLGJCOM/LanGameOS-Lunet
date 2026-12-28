//! Trace-only CPS-3 WD33C93 aperture tests.
//!
//! These fixtures validate diagnostics only. They provide no SCSI controller, target, CD image,
//! no-media result, or real-ROM boot assertion.

use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_cps3::{
    CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS, Cps3ArchiveMember, Cps3BusAccessWidth, Cps3BusError,
    Cps3InstalledMedia, Cps3InstalledMediaManifest, Cps3MainCpuBoard, Cps3MainCpuBus,
    Cps3MainCpuError, Cps3ProgramViews, Cps3RawDataMapping, Cps3RawDataSource,
    Cps3ScsiTraceDirection, Cps3ScsiTracePort, Cps3SimmLaneMember, Cps3SimmLocation,
    Cps3WritableRam,
};
use lgemu_sh2::{Sh2Bus, Sh2Endianness};

const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;

fn member(archive_id: &str, member_path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new(archive_id, member_path).expect("test member path is valid")
}

fn resolved_rom(id: &str, member_path: &str, bytes: &[u8]) -> ResolvedRom {
    ResolvedRom {
        id: id.to_owned(),
        bytes: bytes.to_vec(),
        sha256: "test-owned-digest".to_owned(),
        crc32: 0,
        source_archive_id: "selected".to_owned(),
        source_member_path: member_path.to_owned(),
    }
}

fn program_views(opcode_bytes: &[u8]) -> Cps3ProgramViews {
    let boot = member("selected", "boot.bin");
    let simm = member("selected", "simm1.0");
    let manifest = Cps3InstalledMediaManifest::preinstalled(
        boot.clone(),
        vec![Cps3SimmLaneMember::new(
            Cps3SimmLocation::new(1, 0).expect("test SIMM location is valid"),
            simm.clone(),
        )],
    );
    let installed_media = Cps3InstalledMedia::from_resolved_set(
        ResolvedArcadeSet {
            selected_set_id: "scsi-trace-fixture".to_owned(),
            board_id: "capcom_cps3".to_owned(),
            roms: vec![
                resolved_rom("boot", "boot.bin", &[0xff; 16]),
                resolved_rom("simm", "simm1.0", &[0x33]),
            ],
            disks: Vec::new(),
            content_identity_sha256: [0x5a; 32],
        },
        &manifest,
    )
    .expect("fixture media resolves from only caller-provided bytes");

    Cps3ProgramViews::from_installed_media(
        installed_media,
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            lgemu_cps3::Cps3OpcodeImage::from_board_bytes(0, opcode_bytes.to_vec())
                .expect("fixture opcode range is valid"),
        ],
    )
    .expect("fixture views are disjoint and explicit")
}

fn bus() -> Cps3MainCpuBus {
    Cps3MainCpuBus::new(
        program_views(&[0x00, 0x09]),
        Cps3WritableRam::new(0x0200_0000, 0x20).expect("fixture RAM is valid"),
    )
    .expect("fixture bus map is valid")
}

#[test]
fn selected_wd33c93_lanes_are_recorded_but_never_receive_a_fabricated_response() {
    let mut bus = bus();
    let base = CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS;

    for unselected_lane in [base, base + 2] {
        assert!(matches!(
            bus.read_u8(unselected_lane),
            Err(Cps3BusError::UnmappedAddress { address }) if address == unselected_lane
        ));
    }
    assert_eq!(bus.scsi_trace_state().read_count(), 0);
    assert_eq!(bus.scsi_trace_state().write_count(), 0);

    let read_access = match bus.read_u8(CACHE_THROUGH_ALIAS_BIT | (base + 1)) {
        Err(Cps3BusError::ScsiTraceRequired { access }) => access,
        other => panic!("selected WD33C93 address lane must trace then fail, got {other:?}"),
    };
    assert_eq!(
        read_access.requested_address(),
        CACHE_THROUGH_ALIAS_BIT | (base + 1)
    );
    assert_eq!(read_access.normalized_address(), base + 1);
    assert_eq!(read_access.width(), Cps3BusAccessWidth::Byte);
    assert_eq!(read_access.direction(), Cps3ScsiTraceDirection::Read);
    assert!(read_access.selects_port(Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus));
    assert!(!read_access.selects_port(Cps3ScsiTracePort::SelectedRegister));
    assert_eq!(
        read_access.write_value(Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus),
        None
    );

    let write_access = match bus.write_u32(base, 0x00aa_00dd, Sh2Endianness::Big) {
        Err(Cps3BusError::ScsiTraceRequired { access }) => access,
        other => panic!("selected WD33C93 longword must trace then fail, got {other:?}"),
    };
    assert_eq!(write_access.normalized_address(), base);
    assert_eq!(write_access.width(), Cps3BusAccessWidth::Long);
    assert_eq!(write_access.direction(), Cps3ScsiTraceDirection::Write);
    assert!(write_access.selects_port(Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus));
    assert!(write_access.selects_port(Cps3ScsiTracePort::SelectedRegister));
    assert_eq!(
        write_access.write_value(Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus),
        Some(0xaa),
        "physical lane +1 precedes the selected-register lane in a big-endian longword"
    );
    assert_eq!(
        write_access.write_value(Cps3ScsiTracePort::SelectedRegister),
        Some(0xdd)
    );

    let state = bus.scsi_trace_state();
    assert_eq!(state.read_count(), 1);
    assert_eq!(state.write_count(), 1);
    assert_eq!(state.first_access(), Some(read_access));
    assert_eq!(state.last_access(), Some(write_access));

    assert!(matches!(
        bus.fetch_u8(base + 1),
        Err(Cps3BusError::UnmappedAddress { address }) if address == base + 1
    ));
    assert_eq!(
        bus.scsi_trace_state(),
        state,
        "the trace aperture does not admit an instruction-fetch mapping"
    );
}

#[test]
fn split_board_reports_the_faulting_instruction_pc_and_preserves_the_first_trace() {
    let mut board = Cps3MainCpuBoard::from_program_views(
        program_views(&[
            0xd1, 0x01, // MOV.L @(1,PC),R1 -> 0x05140000 at 0x00000008
            0xe0, 0x00, // MOV #0,R0
            0x21, 0x02, // MOV.L R0,@R1 -> selected WD33C93 longword transaction
            0x00, 0x09, // NOP
            0x05, 0x14, 0x00, 0x00,
        ]),
        Cps3WritableRam::new(0x0200_0000, 0x20).expect("fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("fixture board is valid");
    board.reset(0).expect("fixture entry is mapped");

    let error = board
        .run_interval(3)
        .expect_err("the trace-only aperture must stop before a controller response");
    let access = match error {
        Cps3MainCpuError::ScsiTraceRequired { pc, access } => {
            assert_eq!(pc, 4);
            access
        }
        other => panic!("the board must preserve a trace-only SCSI boundary, got {other:?}"),
    };
    assert_eq!(access.direction(), Cps3ScsiTraceDirection::Write);
    assert_eq!(access.width(), Cps3BusAccessWidth::Long);
    assert_eq!(
        access.write_value(Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus),
        Some(0)
    );
    assert_eq!(
        access.write_value(Cps3ScsiTracePort::SelectedRegister),
        Some(0)
    );
    assert_eq!(
        board
            .scsi_trace_state()
            .expect("split board exposes its trace-only diagnostic state")
            .first_access(),
        Some(access)
    );
}
