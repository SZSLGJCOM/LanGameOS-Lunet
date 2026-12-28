use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_cps3::{
    CPS3_CACHE_RAM_BASE_ADDRESS, CPS3_CACHE_RAM_BYTE_LEN, CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS,
    CPS3_COLOUR_RAM_BASE_ADDRESS, CPS3_DEV_DIPSW_END_EXCLUSIVE_ADDRESS, CPS3_EEPROM_BASE_ADDRESS,
    CPS3_EEPROM_END_EXCLUSIVE_ADDRESS, CPS3_EEPROM_STORAGE_BYTE_LEN, CPS3_EXTRA_INPUTS_ADDRESS,
    CPS3_FRAM_BASE_ADDRESS, CPS3_FRAM_BYTE_LEN, CPS3_FRAM_END_EXCLUSIVE_ADDRESS,
    CPS3_INPUTS_ADDRESS, CPS3_IRQ6_ACK_ADDRESS, CPS3_IRQ10_ACK_ADDRESS, CPS3_IRQ12_ACK_ADDRESS,
    CPS3_IRQ14_ACK_ADDRESS, CPS3_OUTPORT_ADDRESS, CPS3_PPU_CHARACTER_DMA_ADDRESS,
    CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS, CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS,
    CPS3_PPU_DMA_STATUS_ADDRESS, CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
    CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS, CPS3_PPU_PALETTE_DMA_ADDRESS,
    CPS3_PPU_REGISTER_BASE_ADDRESS, CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS,
    CPS3_PPU_SPRITE_LIST_DMA_COMPLETION_MICROSECONDS, CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
    CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME, CPS3_REFERENCE_VIDEO_VBLANK_START_TICK,
    CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS, CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS,
    CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS, CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_A5_WINDOW_BASE_ADDRESS, CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_BCR1_ADDRESS, CPS3_SH7604_BCR2_ADDRESS, CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_BSC_REGISTER_WIDTH_BYTES, CPS3_SH7604_CCR_ADDRESS, CPS3_SH7604_CCR_WIDTH_BYTES,
    CPS3_SH7604_DMAC_CHCR0_ADDRESS, CPS3_SH7604_DMAC_CHCR1_ADDRESS, CPS3_SH7604_DMAC_DAR0_ADDRESS,
    CPS3_SH7604_DMAC_DAR1_ADDRESS, CPS3_SH7604_DMAC_DMAOR_ADDRESS, CPS3_SH7604_DMAC_DRCR0_ADDRESS,
    CPS3_SH7604_DMAC_DRCR1_ADDRESS, CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES,
    CPS3_SH7604_DMAC_REGISTER_WIDTH_BYTES, CPS3_SH7604_DMAC_SAR0_ADDRESS,
    CPS3_SH7604_DMAC_SAR1_ADDRESS, CPS3_SH7604_DMAC_TCR0_ADDRESS, CPS3_SH7604_DMAC_TCR1_ADDRESS,
    CPS3_SH7604_DMAC_VCRDMA0_ADDRESS, CPS3_SH7604_DMAC_VCRDMA1_ADDRESS,
    CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT, CPS3_SH7604_EXTERNAL_ADDRESS_MASK,
    CPS3_SH7604_FMR_SBYCR_ADDRESS, CPS3_SH7604_FMR_SBYCR_WIDTH_BYTES, CPS3_SH7604_INTC_ICR_ADDRESS,
    CPS3_SH7604_MCR_ADDRESS, CPS3_SH7604_RTCNT_ADDRESS, CPS3_SH7604_RTCOR_ADDRESS,
    CPS3_SH7604_RTCSR_ADDRESS, CPS3_SH7604_WCR_ADDRESS, CPS3_SH7604_WTCNT_ADDRESS,
    CPS3_SH7604_WTCNT_WIDTH_BYTES, CPS3_SOUND_BASE_ADDRESS, CPS3_SOUND_END_EXCLUSIVE_ADDRESS,
    CPS3_SOUND_KEY_ADDRESS, CPS3_SPRITE_RAM_BASE_ADDRESS, CPS3_SPRITE_RAM_END_EXCLUSIVE_ADDRESS,
    CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS, CPS3_UNSELECTED_0515_BUS_END_EXCLUSIVE_ADDRESS,
    CPS3_UNSELECTED_IO_BUS_BASE_ADDRESS, CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS,
    CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS, CPS3_UNSELECTED_PPU_BUS_END_EXCLUSIVE_ADDRESS,
    Cps3ArchiveMember, Cps3BusAccessWidth, Cps3BusError, Cps3DmacTransferBoundary,
    Cps3EepromStorage, Cps3GraphicsSimmPairMapping, Cps3InstalledMedia, Cps3InstalledMediaManifest,
    Cps3IrqAckLine, Cps3MainCpuBoard, Cps3MainCpuBus, Cps3MainCpuBusError, Cps3MainCpuError,
    Cps3PpuTimerClock, Cps3ProgramViews, Cps3ProgramViewsError, Cps3RawDataMapping,
    Cps3RawDataSource, Cps3ReferenceBoardClock, Cps3SecurityKey, Cps3SimmLaneMember,
    Cps3SimmLocation, Cps3SoundAccessWidth, Cps3UnmappedBusAccessDirection, Cps3WritableRam,
};
use lgemu_sh2::{Sh2AccessWidth, Sh2Bus, Sh2Cpu, Sh2Endianness, Sh2Error};

fn member(archive_id: &str, member_path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new(archive_id, member_path).expect("test member path is explicit and safe")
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

fn installed_media(boot_bytes: &[u8], simm_bytes: &[u8]) -> Cps3InstalledMedia {
    let boot = member("selected", "boot.bin");
    let simm = member("selected", "simm1.0");
    let manifest = Cps3InstalledMediaManifest::preinstalled(
        boot,
        vec![Cps3SimmLaneMember::new(
            Cps3SimmLocation::new(1, 0).expect("valid test SIMM location"),
            simm,
        )],
    );
    let set = ResolvedArcadeSet {
        selected_set_id: "fixture".to_owned(),
        board_id: "capcom_cps3".to_owned(),
        roms: vec![
            resolved_rom("boot", "boot.bin", boot_bytes),
            resolved_rom("simm", "simm1.0", simm_bytes),
        ],
        disks: Vec::new(),
        content_identity_sha256: [0x7a; 32],
    };
    Cps3InstalledMedia::from_resolved_set(set, &manifest)
        .expect("explicit installed media resolves")
}

fn installed_media_with_graphics_pair(
    boot_bytes: &[u8],
    first_lane_bytes: &[u8],
    second_lane_bytes: &[u8],
) -> Cps3InstalledMedia {
    let boot = member("selected", "boot.bin");
    let first = member("selected", "simm3.0");
    let second = member("selected", "simm3.1");
    let first_location = Cps3SimmLocation::new(3, 0).expect("valid graphics lane");
    let second_location = Cps3SimmLocation::new(3, 1).expect("valid graphics lane");
    let manifest = Cps3InstalledMediaManifest::preinstalled(
        boot,
        vec![
            Cps3SimmLaneMember::new(first_location, first),
            Cps3SimmLaneMember::new(second_location, second),
        ],
    );
    let set = ResolvedArcadeSet {
        selected_set_id: "graphics-fixture".to_owned(),
        board_id: "capcom_cps3".to_owned(),
        roms: vec![
            resolved_rom("boot", "boot.bin", boot_bytes),
            resolved_rom("first", "simm3.0", first_lane_bytes),
            resolved_rom("second", "simm3.1", second_lane_bytes),
        ],
        disks: Vec::new(),
        content_identity_sha256: [0x6d; 32],
    };
    Cps3InstalledMedia::from_resolved_set(set, &manifest)
        .expect("explicit graphics-pair media resolves")
}

fn opcode_image(base_address: u32, bytes: &[u8]) -> lgemu_cps3::Cps3OpcodeImage {
    lgemu_cps3::Cps3OpcodeImage::from_board_bytes(base_address, bytes.to_vec())
        .expect("test opcode image has a valid board range")
}

fn boot_vector_opcode_image(entry_point: u32, stack_pointer: u32) -> lgemu_cps3::Cps3OpcodeImage {
    let mut bytes = Vec::with_capacity(8);
    bytes.extend_from_slice(&entry_point.to_be_bytes());
    bytes.extend_from_slice(&stack_pointer.to_be_bytes());
    opcode_image(0, &bytes)
}

fn bounded_split_bus() -> Cps3MainCpuBus {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("bounded split-bus fixture is valid");
    Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("bounded fixture RAM is valid"),
    )
    .expect("bounded split-bus fixture has no map overlap")
}

#[test]
fn cps3_startup_probe_exposes_only_its_observed_byte_read() {
    let mut bus = bounded_split_bus();

    assert_eq!(bus.read_u8(0xffff_ff1e), Ok(1));
    assert_eq!(bus.last_unmapped_access(), None);
    assert_eq!(bus.write_u8(0xffff_ff13, 1), Ok(()));
    assert_eq!(
        bus.read_u8(0xffff_ff1e),
        Ok(0),
        "the observed acknowledgement clears only the exact startup probe"
    );
    assert_eq!(
        bus.write_u8(0xffff_ff13, 0),
        Err(Cps3BusError::UnmappedAddress {
            address: 0xffff_ff13
        }),
        "the observed acknowledgement does not authorize other narrow DIVU writes"
    );
    assert_eq!(
        bus.write_u16(0xffff_ff17, 0, Sh2Endianness::Big),
        Ok(true),
        "the observed narrow DIVU boundary is a single misaligned word transaction"
    );
    assert_eq!(
        bus.write_u16(0xffff_ff17, 0, Sh2Endianness::Big),
        Ok(true),
        "the observed startup clear loop may repeat the same word transaction"
    );
    assert_eq!(
        bus.write_u8(0xffff_ff17, 0),
        Err(Cps3BusError::UnmappedAddress {
            address: 0xffff_ff17
        }),
        "the observed transaction does not authorize an independent byte write"
    );
    assert_eq!(
        bus.read_u16(0xffff_ff1e, Sh2Endianness::Big),
        Ok(None),
        "the observed behavior does not authorize a wider probe read"
    );

    for address in [0xffff_ff1d, 0xffff_ff1f] {
        assert_eq!(
            bus.read_u8(address),
            Err(Cps3BusError::UnmappedAddress { address })
        );
        let access = bus
            .last_unmapped_access()
            .expect("the rejected adjacent access retains bounded context");
        assert_eq!(access.requested_address(), address);
        assert_eq!(access.normalized_address(), address);
        assert_eq!(access.width(), Cps3BusAccessWidth::Byte);
        assert_eq!(access.direction(), Cps3UnmappedBusAccessDirection::Read);
    }
}

#[test]
fn ppu_timer_clocked_interval_advances_only_the_bounded_ppu_time() {
    let opcode_bytes = [0x00_u8, 0x09].repeat(25); // 25 one-cycle NOPs.
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&vec![0xff; opcode_bytes.len()], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &opcode_bytes)],
    )
    .expect("clocked board fixture has valid raw and opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("clocked board fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("clocked board fixture mappings do not overlap");
    board
        .reset(0)
        .expect("clocked board fixture has a mapped entry");

    let mut clock = Cps3PpuTimerClock::new();
    let interval = board
        .run_ppu_timer_clocked_interval(&mut clock, 25)
        .expect("bounded NOP interval retires without a device error");

    assert_eq!(interval.execution.instructions_retired, 25);
    assert_eq!(interval.minimum_core_cycles_elapsed, 25);
    assert_eq!(interval.ppu_elapsed_microseconds, 1);
    assert!(interval.ppu_timing_available);
    assert_eq!(clock.residual_core_cycles(), 0);
    assert_eq!(
        board
            .reference_video_timing_state()
            .expect("explicit board owns a reference-video phase")
            .tick_in_frame(),
        0
    );
}

#[test]
fn reference_clocked_interval_advances_ppu_and_video_without_claiming_a_frame_runner() {
    let opcode_bytes = [0x00_u8, 0x09].repeat(25); // 25 one-cycle NOPs.
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&vec![0xff; opcode_bytes.len()], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &opcode_bytes)],
    )
    .expect("reference-clocked board fixture has valid raw and opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("reference-clocked board fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("reference-clocked board fixture mappings do not overlap");
    board
        .reset(0)
        .expect("reference-clocked board fixture has a mapped entry");

    let mut clock = Cps3ReferenceBoardClock::new();
    let interval = board
        .run_reference_clocked_interval(&mut clock, 25)
        .expect("bounded NOP interval retires without a device error");

    assert_eq!(interval.execution.instructions_retired, 25);
    assert_eq!(interval.minimum_core_cycles_elapsed, 25);
    assert_eq!(interval.ppu_elapsed_microseconds, 1);
    assert_eq!(interval.reference_video_ticks, 8);
    assert!(interval.ppu_timing_available);
    assert!(interval.reference_video_timing_available);
    assert!(!interval.vblank_risen);
    assert_eq!(
        board
            .reference_video_timing_state()
            .expect("explicit board owns a reference-video phase")
            .tick_in_frame(),
        8
    );
}

#[test]
fn sh2_program_writes_selects_and_reads_the_bounded_eeprom_proxy() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 8], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(
            0,
            &[
                0x21, 0x22, // MOV.L R2,@R1 -> EEPROM backing-store proxy
                0x60, 0x31, // MOV.W @R3,R0 -> select high half and receive zero
                0x65, 0x41, // MOV.W @R4,R5 -> read selected data word
                0x00, 0x09, // NOP
            ],
        )],
    )
    .expect("EEPROM fixture has explicit raw and opcode views");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("fixture RAM is valid"),
    )
    .expect("EEPROM fixture has disjoint mappings");
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).expect("opcode entry is aligned");
    cpu.set_register(1, CPS3_EEPROM_BASE_ADDRESS + 0x80)
        .expect("R1 is valid");
    cpu.set_register(2, 0x1122_3344).expect("R2 is valid");
    cpu.set_register(3, CPS3_EEPROM_BASE_ADDRESS + 0x100)
        .expect("R3 is valid");
    cpu.set_register(4, CPS3_EEPROM_BASE_ADDRESS + 0x202)
        .expect("R4 is valid");

    cpu.step(&mut bus)
        .expect("MOV.L reaches the EEPROM backing-store proxy");
    assert_eq!(
        &bus.eeprom_storage().bytes()[..4],
        &[0x11, 0x22, 0x33, 0x44]
    );

    cpu.step(&mut bus)
        .expect("MOV.W selection is one EEPROM proxy transaction");
    assert_eq!(cpu.register(0), Ok(0));
    cpu.step(&mut bus)
        .expect("MOV.W retrieves the selected EEPROM halfword");
    assert_eq!(cpu.register(5), Ok(0x1122));
    assert_eq!(
        bus.read_u32(CPS3_EEPROM_BASE_ADDRESS + 0x200, Sh2Endianness::Big),
        Ok(Some(0x0000_1122)),
        "data reads retain the latched selection rather than rereading backing bytes"
    );
    assert!(matches!(
        bus.read_u8(CPS3_EEPROM_END_EXCLUSIVE_ADDRESS),
        Err(Cps3BusError::UnmappedAddress { address }) if address == CPS3_EEPROM_END_EXCLUSIVE_ADDRESS
    ));
}

#[test]
fn cpu_only_board_reset_preserves_the_explicit_eeprom_backing_image() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 2], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("EEPROM reset fixture has explicit views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("EEPROM reset fixture has disjoint mappings");
    let mut bytes = [0; CPS3_EEPROM_STORAGE_BYTE_LEN];
    bytes[..4].copy_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    assert!(board.replace_eeprom_storage(Cps3EepromStorage::from_bytes(bytes)));

    board.reset(0).expect("first CPU-only reset succeeds");
    board.reset(0).expect("second CPU-only reset succeeds");
    assert_eq!(
        board
            .eeprom_storage()
            .expect("explicit CPS-3 board owns EEPROM backing")
            .into_bytes(),
        bytes
    );
}

#[test]
fn program_views_debug_redacts_media_hashes_keys_and_byte_patterns() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xde, 0xad, 0xbe, 0xef], &[0x13, 0x57]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x01, 0x23, 0x45, 0x67])],
    )
    .expect("sensitive debug fixture forms valid views")
    .with_cps3_cache_ram_opcode_view(Cps3SecurityKey::new(0x1234_5678, 0x9abc_def0));

    let debug = format!("{views:?}");
    assert!(debug.contains("data_mapping_count: 1"));
    assert!(debug.contains("opcode_image_count: 1"));
    assert!(debug.contains("cache_ram_opcode_view_enabled: true"));
    for forbidden in [
        "test-owned-digest",
        "222, 173, 190, 239",
        "1, 35, 69, 103",
        "305419896",
        "2596069104",
        "boot.bin",
    ] {
        assert!(
            !debug.contains(forbidden),
            "Cps3ProgramViews Debug exposed a protected marker"
        );
    }
}

#[test]
fn raw_media_and_main_cpu_program_reads_stay_distinct() {
    let simm_location = Cps3SimmLocation::new(1, 0).expect("valid test SIMM location");
    let media = installed_media(&[0xa5, 0x5a], &[0x33, 0x44]);
    let views = Cps3ProgramViews::from_installed_media(
        media,
        vec![
            Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0),
            Cps3RawDataMapping::new(Cps3RawDataSource::SimmLane(simm_location), 0x100),
        ],
        vec![
            opcode_image(0, &[0x00, 0x09]),
            opcode_image(0x100, &[0x55, 0x66]),
        ],
    )
    .expect("raw and opcode views may intentionally overlap");
    assert_eq!(views.read_data_u8(0), Some(0xa5));
    assert_eq!(views.read_data_u8(1), Some(0x5a));
    assert_eq!(views.read_data_u8(0x100), Some(0x33));
    assert_eq!(views.read_data_u8(0x101), Some(0x44));

    let mut bus = lgemu_cps3::Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("raw data does not overlap RAM");

    assert_eq!(bus.read_u8(0), Ok(0x00));
    assert_eq!(bus.fetch_u8(0), Ok(0x00));
    assert_eq!(bus.read_u8(1), Ok(0x09));
    assert_eq!(bus.fetch_u8(1), Ok(0x09));
    assert_eq!(bus.read_u8(0x100), Ok(0x55));
    assert_eq!(bus.read_u8(0x101), Ok(0x66));
    assert_eq!(bus.fetch_u8(0x100), Ok(0x55));
    assert_eq!(bus.fetch_u8(0x101), Ok(0x66));
}

#[test]
fn boot_rom_writes_discard_only_complete_transactions_without_mutating_views() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
    const BOOT_BYTE_LEN: u32 = 14;
    const SIMM_BASE_ADDRESS: u32 = 0x100;

    let simm_location = Cps3SimmLocation::new(1, 0).expect("valid test SIMM location");
    let boot_raw = [
        0xa5, 0x5a, 0x33, 0xcc, 0x10, 0x20, 0x30, 0x40, 0x11, 0x22, 0x44, 0x88, 0x66, 0x99,
    ];
    let boot_opcode = [
        0x21, 0x00, 0x21, 0x01, 0x21, 0x02, 0x9a, 0xbc, 0xde, 0xf0, 0x13, 0x57, 0x24, 0x68,
    ];
    let simm_raw = [0x31, 0x42, 0x53, 0x64, 0x75, 0x86, 0x97, 0xa8];
    let simm_opcode = [0xb8, 0xa7, 0x96, 0x85, 0x74, 0x63, 0x52, 0x41];
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&boot_raw, &simm_raw),
        vec![
            Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0),
            Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmLane(simm_location),
                SIMM_BASE_ADDRESS,
            ),
        ],
        vec![
            opcode_image(0, &boot_opcode),
            opcode_image(SIMM_BASE_ADDRESS, &simm_opcode),
        ],
    )
    .expect("synthetic boot-ROM write views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("boot ROM, SIMM, and RAM are disjoint");

    let boot_raw_before = (0..BOOT_BYTE_LEN)
        .map(|address| bus.program_views().read_data_u8(address))
        .collect::<Vec<_>>();
    let boot_operands_before = (0..BOOT_BYTE_LEN)
        .map(|address| bus.read_u8(address).expect("boot operand is mapped"))
        .collect::<Vec<_>>();
    let boot_opcodes_before = (0..BOOT_BYTE_LEN)
        .map(|address| bus.fetch_u8(address).expect("boot opcode is mapped"))
        .collect::<Vec<_>>();
    let simm_raw_before = (SIMM_BASE_ADDRESS..SIMM_BASE_ADDRESS + simm_raw.len() as u32)
        .map(|address| bus.program_views().read_data_u8(address))
        .collect::<Vec<_>>();
    let simm_operands_before = (SIMM_BASE_ADDRESS..SIMM_BASE_ADDRESS + simm_raw.len() as u32)
        .map(|address| bus.read_u8(address).expect("SIMM operand is mapped"))
        .collect::<Vec<_>>();
    let simm_opcodes_before = (SIMM_BASE_ADDRESS..SIMM_BASE_ADDRESS + simm_raw.len() as u32)
        .map(|address| bus.fetch_u8(address).expect("SIMM opcode is mapped"))
        .collect::<Vec<_>>();

    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0)
        .expect("the synthetic store sequence is aligned");
    cpu.set_register(0, u32::MAX)
        .expect("R0 is a valid SH-2 register");
    for destination in [0, 12, 8] {
        cpu.set_register(1, destination)
            .expect("R1 is a valid SH-2 register");
        cpu.step(&mut bus)
            .expect("the complete boot-ROM store is discarded");
    }
    assert_eq!(cpu.instructions_retired(), 3);
    assert_eq!(
        bus.write_u32(CACHE_THROUGH_ALIAS_BIT | 8, u32::MAX, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(bus.write_u16(5, u16::MAX, Sh2Endianness::Big), Ok(true));
    assert_eq!(bus.write_u32(5, u32::MAX, Sh2Endianness::Big), Ok(true));
    let state = bus.boot_rom_write_state();
    assert_eq!(state.write_count(), 6);
    let last_write = state
        .last_write()
        .expect("one normalized write is retained");
    assert_eq!(last_write.address(), 5);
    assert_eq!(last_write.width(), Cps3BusAccessWidth::Long);

    assert!(matches!(
        bus.write_u32(12, u32::MAX, Sh2Endianness::Big),
        Err(Cps3BusError::ProgramWrite { address: 12 })
    ));
    assert_eq!(bus.boot_rom_write_state(), state);

    assert!(matches!(
        bus.write_u8(SIMM_BASE_ADDRESS, 0xff),
        Err(Cps3BusError::ProgramWrite { address }) if address == SIMM_BASE_ADDRESS
    ));
    assert!(matches!(
        bus.write_u16(SIMM_BASE_ADDRESS, u16::MAX, Sh2Endianness::Big),
        Err(Cps3BusError::ProgramWrite { address }) if address == SIMM_BASE_ADDRESS
    ));
    assert!(matches!(
        bus.write_u32(SIMM_BASE_ADDRESS, u32::MAX, Sh2Endianness::Big),
        Err(Cps3BusError::ProgramWrite { address }) if address == SIMM_BASE_ADDRESS
    ));
    assert_eq!(bus.boot_rom_write_state(), state);

    assert_eq!(
        (0..BOOT_BYTE_LEN)
            .map(|address| bus.program_views().read_data_u8(address))
            .collect::<Vec<_>>(),
        boot_raw_before
    );
    assert_eq!(
        (0..BOOT_BYTE_LEN)
            .map(|address| bus.read_u8(address).expect("boot operand remains mapped"))
            .collect::<Vec<_>>(),
        boot_operands_before
    );
    assert_eq!(
        (0..BOOT_BYTE_LEN)
            .map(|address| bus.fetch_u8(address).expect("boot opcode remains mapped"))
            .collect::<Vec<_>>(),
        boot_opcodes_before
    );
    assert_eq!(
        (SIMM_BASE_ADDRESS..SIMM_BASE_ADDRESS + simm_raw.len() as u32)
            .map(|address| bus.program_views().read_data_u8(address))
            .collect::<Vec<_>>(),
        simm_raw_before
    );
    assert_eq!(
        (SIMM_BASE_ADDRESS..SIMM_BASE_ADDRESS + simm_raw.len() as u32)
            .map(|address| bus.read_u8(address).expect("SIMM operand remains mapped"))
            .collect::<Vec<_>>(),
        simm_operands_before
    );
    assert_eq!(
        (SIMM_BASE_ADDRESS..SIMM_BASE_ADDRESS + simm_raw.len() as u32)
            .map(|address| bus.fetch_u8(address).expect("SIMM opcode remains mapped"))
            .collect::<Vec<_>>(),
        simm_opcodes_before
    );
}

#[test]
fn boot_rom_write_discard_is_limited_to_the_physical_bios_aperture() {
    const BIOS_END_EXCLUSIVE_ADDRESS: u32 = 0x0008_0000;

    let oversized_boot = vec![0x5a; BIOS_END_EXCLUSIVE_ADDRESS as usize + 4];
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&oversized_boot, &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("the oversized synthetic raw mapping remains structurally valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0100_0000, 4).expect("test RAM is valid"),
    )
    .expect("the synthetic BIOS and RAM are disjoint");

    assert_eq!(
        bus.write_u32(BIOS_END_EXCLUSIVE_ADDRESS - 4, u32::MAX, Sh2Endianness::Big),
        Ok(true)
    );
    let state = bus.boot_rom_write_state();
    assert_eq!(state.write_count(), 1);
    assert!(matches!(
        bus.write_u8(BIOS_END_EXCLUSIVE_ADDRESS, 0xff),
        Err(Cps3BusError::ProgramWrite { address })
            if address == BIOS_END_EXCLUSIVE_ADDRESS
    ));
    assert!(matches!(
        bus.write_u16(
            BIOS_END_EXCLUSIVE_ADDRESS - 1,
            u16::MAX,
            Sh2Endianness::Big,
        ),
        Err(Cps3BusError::ProgramWrite { address })
            if address == BIOS_END_EXCLUSIVE_ADDRESS - 1
    ));
    assert_eq!(bus.boot_rom_write_state(), state);

    let remapped_base = 0x100;
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xa5; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(
            Cps3RawDataSource::BootFlash,
            remapped_base,
        )],
        vec![opcode_image(remapped_base, &[0x00, 0x09])],
    )
    .expect("the remapped synthetic raw view remains structurally valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 4).expect("test RAM is valid"),
    )
    .expect("the remapped raw view and RAM are disjoint");
    assert!(matches!(
        bus.write_u8(remapped_base, 0xff),
        Err(Cps3BusError::ProgramWrite { address }) if address == remapped_base
    ));
    assert_eq!(bus.boot_rom_write_state().write_count(), 0);
}

#[test]
fn raw_data_mapping_aliases_are_rejected_before_bus_assembly() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;

    let boot_alias = Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, CACHE_THROUGH_ALIAS_BIT);
    let error = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xa5; 4], &[0x33; 4]),
        vec![boot_alias],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect_err("cache-through boot aliases must not become inaccessible raw mappings");
    assert_eq!(
        error,
        Cps3ProgramViewsError::AliasedDataMapping {
            mapping: boot_alias,
            normalized_base_address: 0,
        }
    );

    let simm_location = Cps3SimmLocation::new(1, 0).expect("valid test SIMM location");
    let simm_alias = Cps3RawDataMapping::new(
        Cps3RawDataSource::SimmLane(simm_location),
        CACHE_THROUGH_ALIAS_BIT | 0x0600_0000,
    );
    let error = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xa5; 4], &[0x33; 4]),
        vec![simm_alias],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect_err("cache-through SIMM aliases must not become inaccessible raw mappings");
    assert_eq!(
        error,
        Cps3ProgramViewsError::AliasedDataMapping {
            mapping: simm_alias,
            normalized_base_address: 0x0600_0000,
        }
    );
}

#[test]
fn read_only_program_mappings_take_precedence_over_writable_bus_segments() {
    const DMAC_OPEN_BUS_DESTINATION: u32 = 0x07ff_0000;

    let simm_location = Cps3SimmLocation::new(1, 0).expect("valid test SIMM location");
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xa5; 4], &[0x33; 4]),
        vec![
            Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, CPS3_PPU_REGISTER_BASE_ADDRESS),
            Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmLane(simm_location),
                CPS3_CACHE_RAM_BASE_ADDRESS,
            ),
            Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmLane(simm_location),
                DMAC_OPEN_BUS_DESTINATION,
            ),
        ],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("the deliberately conflicting raw mappings are structurally valid")
    .with_cps3_cache_ram_opcode_view(Cps3SecurityKey::new(0x1234_5678, 0x9abc_def0));
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 4).expect("test RAM is valid"),
    )
    .expect("the deliberately conflicting raw mappings do not overlap RAM");

    let ppu_before = bus.ppu_state();
    assert!(matches!(
        bus.write_u32(
            CPS3_PPU_REGISTER_BASE_ADDRESS,
            u32::MAX,
            Sh2Endianness::Big
        ),
        Err(Cps3BusError::ProgramWrite { address })
            if address == CPS3_PPU_REGISTER_BASE_ADDRESS
    ));
    assert_eq!(bus.ppu_state(), ppu_before);
    assert!(matches!(
        bus.write_u8(CPS3_CACHE_RAM_BASE_ADDRESS, 0xff),
        Err(Cps3BusError::ProgramWrite { address })
            if address == CPS3_CACHE_RAM_BASE_ADDRESS
    ));
    assert_eq!(bus.read_u8(CPS3_CACHE_RAM_BASE_ADDRESS), Ok(0));

    bus.write_u32(
        CPS3_SH7604_DMAC_SAR0_ADDRESS,
        CPS3_PPU_REGISTER_BASE_ADDRESS,
        Sh2Endianness::Big,
    )
    .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_DAR0_ADDRESS,
        DMAC_OPEN_BUS_DESTINATION,
        Sh2Endianness::Big,
    )
    .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 1, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        0x0000_5001,
        Sh2Endianness::Big,
    )
    .unwrap();
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            boundary: Cps3DmacTransferBoundary::ReadOnlyProgramDestination { address },
            ..
        }) if address == DMAC_OPEN_BUS_DESTINATION
    ));
    assert_eq!(bus.boot_rom_write_state().write_count(), 0);
}

#[test]
fn cache_ram_writes_keep_raw_data_and_decrypted_fetches_distinct_and_bounded() {
    let key = Cps3SecurityKey::new(0x1a2b_3c4d, 0x5e6f_7081);
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff, 0xff], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic program views are valid")
    .with_cps3_cache_ram_opcode_view(key);
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("cache-RAM staging segment does not overlap the supplied mappings");

    let first_raw_dword = [0x90, 0x12, 0x34, 0x56];
    for (offset, value) in first_raw_dword.iter().copied().enumerate() {
        bus.write_u8(CPS3_CACHE_RAM_BASE_ADDRESS + offset as u32, value)
            .expect("the exact cache-RAM segment is writable");
    }
    let first_opcode_dword = (u32::from_be_bytes(first_raw_dword)
        ^ key
            .mask_for_dword(CPS3_CACHE_RAM_BASE_ADDRESS)
            .expect("the fixed cache-RAM base is dword aligned"))
    .to_be_bytes();
    assert_ne!(first_opcode_dword, first_raw_dword);
    for (offset, expected) in first_raw_dword.iter().copied().enumerate() {
        assert_eq!(
            bus.read_u8(CPS3_CACHE_RAM_BASE_ADDRESS + offset as u32),
            Ok(expected)
        );
    }
    for (offset, expected) in first_opcode_dword.iter().copied().enumerate() {
        assert_eq!(
            bus.fetch_u8(CPS3_CACHE_RAM_BASE_ADDRESS + offset as u32),
            Ok(expected)
        );
    }

    let changed_raw_dword = [0x90, 0xab, 0x34, 0x56];
    bus.write_u8(CPS3_CACHE_RAM_BASE_ADDRESS + 1, changed_raw_dword[1])
        .expect("a partial raw dword write remains visible");
    let changed_opcode_dword = (u32::from_be_bytes(changed_raw_dword)
        ^ key
            .mask_for_dword(CPS3_CACHE_RAM_BASE_ADDRESS)
            .expect("the fixed cache-RAM base is dword aligned"))
    .to_be_bytes();
    for (offset, expected) in changed_raw_dword.iter().copied().enumerate() {
        assert_eq!(
            bus.read_u8(CPS3_CACHE_RAM_BASE_ADDRESS + offset as u32),
            Ok(expected)
        );
    }
    for (offset, expected) in changed_opcode_dword.iter().copied().enumerate() {
        assert_eq!(
            bus.fetch_u8(CPS3_CACHE_RAM_BASE_ADDRESS + offset as u32),
            Ok(expected)
        );
    }

    let outside_cache_ram = CPS3_CACHE_RAM_BASE_ADDRESS + CPS3_CACHE_RAM_BYTE_LEN as u32;
    assert!(matches!(
        bus.read_u8(outside_cache_ram),
        Err(Cps3BusError::UnmappedAddress { address }) if address == outside_cache_ram
    ));
    assert!(matches!(
        bus.fetch_u8(outside_cache_ram),
        Err(Cps3BusError::UnmappedAddress { address }) if address == outside_cache_ram
    ));
    assert!(matches!(
        bus.write_u8(outside_cache_ram, 0xff),
        Err(Cps3BusError::UnmappedAddress { address }) if address == outside_cache_ram
    ));
}

#[test]
fn sh7604_a5_window_has_fixed_readback_discarded_writes_and_a_separate_cache_boundary() {
    let opcode_bytes = [
        0x60, 0x10, // MOV.B @R1,R0
        0x60, 0x11, // MOV.W @R1,R0
        0x60, 0x12, // MOV.L @R1,R0
        0x21, 0x01, // MOV.W R0,@R1
        0x21, 0x02, // MOV.L R0,@R1
    ];
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 10], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &opcode_bytes)],
    )
    .expect("synthetic A5-window program views are valid")
    .with_cps3_cache_ram_opcode_view(Cps3SecurityKey::new(0x1a2b_3c4d, 0x5e6f_7081));
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("the A5 window and cache boundary do not overlap the supplied mappings");

    let last_a5_byte = CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS - 1;
    let last_a5_word = CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS - 2;
    let last_a5_long = CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS - 4;
    assert!(matches!(
        bus.read_u8(CPS3_SH7604_A5_WINDOW_BASE_ADDRESS - 1),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_A5_WINDOW_BASE_ADDRESS - 1
    ));
    assert!(matches!(
        bus.write_u8(CPS3_SH7604_A5_WINDOW_BASE_ADDRESS - 1, 0),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_A5_WINDOW_BASE_ADDRESS - 1
    ));

    for address in [CPS3_SH7604_A5_WINDOW_BASE_ADDRESS, last_a5_byte] {
        assert_eq!(bus.read_u8(address), Ok(0xa5));
        assert_eq!(bus.write_u8(address, 0x10), Ok(()));
        assert_eq!(bus.read_u8(address), Ok(0xa5));
    }
    assert_eq!(
        bus.read_u16(CPS3_SH7604_A5_WINDOW_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0xa5a5))
    );
    assert_eq!(
        bus.read_u16(last_a5_word, Sh2Endianness::Big),
        Ok(Some(0xa5a5))
    );
    assert_eq!(
        bus.read_u32(CPS3_SH7604_A5_WINDOW_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0xa5a5_a5a5))
    );
    assert_eq!(
        bus.read_u32(last_a5_long, Sh2Endianness::Big),
        Ok(Some(0xa5a5_a5a5))
    );
    assert_eq!(
        bus.write_u16(last_a5_word, 0x1234, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(last_a5_long, 0x1234_5678, Sh2Endianness::Big),
        Ok(true)
    );

    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).expect("synthetic byte-load entry is aligned");
    cpu.set_register(1, last_a5_byte)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("the last A5 byte lane is readable");
    assert_eq!(cpu.register(0), Ok(0xffff_ffa5));

    cpu.reset(2).expect("synthetic word-load entry is aligned");
    cpu.set_register(1, last_a5_word)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("the last A5 word lane is readable");
    assert_eq!(cpu.register(0), Ok(0xffff_a5a5));

    cpu.reset(4).expect("synthetic long-load entry is aligned");
    cpu.set_register(1, last_a5_long)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("the final complete A5 readback dword is readable");
    assert_eq!(cpu.register(0), Ok(0xa5a5_a5a5));

    cpu.reset(6).expect("synthetic word-store entry is aligned");
    cpu.set_register(0, 0x1234)
        .expect("R0 is a valid SH-2 register");
    cpu.set_register(1, last_a5_word)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("A5 word writes are explicitly discarded");

    cpu.reset(8).expect("synthetic long-store entry is aligned");
    cpu.set_register(0, 0x1234_5678)
        .expect("R0 is a valid SH-2 register");
    cpu.set_register(1, last_a5_long)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("A5 longword writes are explicitly discarded");
    assert_eq!(
        bus.read_u32(last_a5_long, Sh2Endianness::Big),
        Ok(Some(0xa5a5_a5a5))
    );

    assert_eq!(
        CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS,
        CPS3_CACHE_RAM_BASE_ADDRESS
    );
    assert_eq!(
        bus.read_u8(CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS),
        Ok(0)
    );
    assert_eq!(
        bus.write_u8(CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS, 0x5a),
        Ok(())
    );
    assert_eq!(
        bus.read_u8(CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS),
        Ok(0x5a)
    );
}

#[test]
fn sh7604_cached_and_cache_through_windows_share_external_memory_and_ppu_registers() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;

    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x12, 0x34, 0x56, 0x78])],
    )
    .expect("synthetic external-window views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("external aliases do not change physical region overlap");

    assert_eq!(CPS3_SH7604_EXTERNAL_ADDRESS_MASK, 0xc7ff_ffff);
    assert_eq!(bus.fetch_u8(CACHE_THROUGH_ALIAS_BIT), Ok(0x12));
    assert_eq!(bus.read_u8(CACHE_THROUGH_ALIAS_BIT), Ok(0x12));

    let aliased_ram = CACHE_THROUGH_ALIAS_BIT | 0x0200_0000;
    bus.write_u8(aliased_ram, 0x5a)
        .expect("cache-through RAM aliases the cached physical window");
    assert_eq!(bus.ram_byte(0x0200_0000), Ok(0x5a));

    let aliased_ppu = CACHE_THROUGH_ALIAS_BIT | CPS3_PPU_REGISTER_BASE_ADDRESS;
    assert_eq!(
        bus.write_u32(aliased_ppu, 0x89ab_cdef, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(bus.read_u32(aliased_ppu, Sh2Endianness::Big), Ok(Some(0)));
    assert_eq!(
        bus.read_u8(CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS),
        Ok(0),
        "the sprite-list control aperture begins immediately after the write-only PPU registers"
    );

    assert_eq!(
        bus.read_u32(CPS3_SH7604_A5_WINDOW_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0xa5a5_a5a5))
    );
}

#[test]
fn sprite_list_dma_maps_only_its_physical_ram_status_and_control_lanes() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic sprite-list DMA views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("sprite-list DMA map is disjoint from installed media and RAM");

    assert_eq!(
        bus.write_u32(
            CPS3_SPRITE_RAM_BASE_ADDRESS,
            0x8000_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.read_u32(CPS3_SPRITE_RAM_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x8000_0000))
    );
    assert_eq!(
        bus.read_u16(CPS3_PPU_DMA_STATUS_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0))
    );
    assert_eq!(
        bus.write_u16(
            CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
            0xffff,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().sprite_list_dma_control(), 0);
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
            0x1234_0009,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert!(!bus.ppu_state().sprite_list_dma_pending());
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
            0xabcd_0008,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().sprite_list_dma_control(), 8);
    assert!(bus.ppu_state().sprite_list_dma_pending());
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    assert_eq!(
        bus.read_u16(CPS3_PPU_DMA_STATUS_ADDRESS, Sh2Endianness::Big),
        Ok(Some(1))
    );
    assert_eq!(
        bus.read_u32(CPS3_PPU_DMA_STATUS_ADDRESS, Sh2Endianness::Big),
        Ok(None)
    );
    bus.advance_ppu_time(CPS3_PPU_SPRITE_LIST_DMA_COMPLETION_MICROSECONDS);
    assert!(!bus.ppu_state().sprite_list_dma_pending());
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));

    assert_eq!(
        bus.write_u32(
            CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS,
            0x1234_0005,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().character_ram_bank(), 0x1234_0005);
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
            0x0007_ffff,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().graphics_flash_bank(), 5);

    assert_eq!(
        bus.read_u8(CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS),
        Ok(0),
        "the exact write-only control aperture reads the source-map default without exposing state"
    );
    assert_eq!(
        bus.write_u8(CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS, 0),
        Ok(())
    );
    assert_eq!(bus.unselected_ppu_bus_state().write_count(), 1);
    bus.write_u8(CPS3_SPRITE_RAM_END_EXCLUSIVE_ADDRESS, 0x5a)
        .expect("colour RAM begins immediately after sprite RAM");
    assert_eq!(bus.read_u8(CPS3_COLOUR_RAM_BASE_ADDRESS), Ok(0x5a));
}

#[test]
fn exact_unselected_ppu_data_bus_returns_zero_discards_writes_and_bounds_diagnostics() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic unselected-bus views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("the unselected PPU range has no mapped device storage");

    assert_eq!(bus.read_u8(CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS), Ok(0));
    assert_eq!(
        bus.read_u16(
            CACHE_THROUGH_ALIAS_BIT | (CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS + 2),
            Sh2Endianness::Big,
        ),
        Ok(Some(0))
    );
    assert_eq!(
        bus.read_u32(CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS + 4, Sh2Endianness::Big,),
        Ok(Some(0))
    );
    bus.write_u8(CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS, 0x12)
        .expect("one unselected byte write is discarded");
    assert_eq!(
        bus.write_u16(
            CACHE_THROUGH_ALIAS_BIT | (CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS + 2),
            0x3456,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS + 4,
            0x789a_bcde,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );

    let state = bus.unselected_ppu_bus_state();
    assert_eq!(state.read_count(), 3);
    assert_eq!(state.write_count(), 3);
    assert_eq!(
        state
            .last_read()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS + 4,
            Cps3BusAccessWidth::Long,
        ))
    );
    assert_eq!(
        state
            .last_write()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS + 4,
            Cps3BusAccessWidth::Long,
        ))
    );

    assert_eq!(
        bus.write_u8(CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS - 1, 0),
        Ok(())
    );
    assert_eq!(
        bus.write_u8(CPS3_UNSELECTED_PPU_BUS_END_EXCLUSIVE_ADDRESS, 0),
        Ok(())
    );
    assert_eq!(
        bus.write_u32(
            CPS3_UNSELECTED_PPU_BUS_END_EXCLUSIVE_ADDRESS - 2,
            0,
            Sh2Endianness::Big,
        ),
        Ok(false)
    );
    assert_eq!(bus.unselected_ppu_bus_state(), state);
}

#[test]
fn exact_unselected_io_data_bus_is_bounded_between_dev_dipsw_and_eeprom() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic unselected-I/O views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("the unselected I/O range has no device storage");

    assert_eq!(bus.read_u8(CPS3_UNSELECTED_IO_BUS_BASE_ADDRESS), Ok(0));
    assert_eq!(
        bus.read_u16(CACHE_THROUGH_ALIAS_BIT | 0x0500_0c10, Sh2Endianness::Big,),
        Ok(Some(0))
    );
    assert_eq!(
        bus.read_u8(CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS - 1),
        Ok(0)
    );
    assert_eq!(
        bus.read_u32(
            CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS - 4,
            Sh2Endianness::Big,
        ),
        Ok(Some(0))
    );
    bus.write_u8(CPS3_UNSELECTED_IO_BUS_BASE_ADDRESS, 0x12)
        .expect("one unselected I/O byte write is discarded");
    assert_eq!(
        bus.write_u16(
            CACHE_THROUGH_ALIAS_BIT | 0x0500_0c14,
            0x3456,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS - 4,
            0x789a_bcde,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );

    let state = bus.unselected_io_bus_state();
    assert_eq!(state.read_count(), 4);
    assert_eq!(state.write_count(), 3);
    assert_eq!(
        state
            .last_read()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS - 4,
            Cps3BusAccessWidth::Long,
        ))
    );
    assert_eq!(
        state
            .last_write()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS - 4,
            Cps3BusAccessWidth::Long,
        ))
    );

    assert_eq!(
        bus.read_u8(CPS3_DEV_DIPSW_END_EXCLUSIVE_ADDRESS - 1),
        Ok(0xff)
    );
    assert_eq!(
        bus.read_u8(CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS),
        Ok(0),
        "the next byte is the EEPROM aperture, not another unselected-I/O lane"
    );
    assert_eq!(
        bus.read_u16(
            CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS - 1,
            Sh2Endianness::Big,
        ),
        Ok(None)
    );
    assert_eq!(bus.unselected_io_bus_state(), state);
    assert!(matches!(
        bus.read_u8(CPS3_EEPROM_END_EXCLUSIVE_ADDRESS),
        Err(Cps3BusError::UnmappedAddress { address }) if address == CPS3_EEPROM_END_EXCLUSIVE_ADDRESS
    ));
}

#[test]
fn observed_score_screen_no_handler_byte_read_returns_zero_without_expanding_the_map() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic observed score-screen boundary views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("the observed score-screen read has no backing device storage");

    assert_eq!(
        bus.read_u8(CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS),
        Ok(0)
    );

    let state = bus.observed_score_screen_read_bus_state();
    assert_eq!(state.read_count(), 1);
    assert_eq!(state.write_count(), 0);
    assert_eq!(
        state
            .last_read()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS,
            Cps3BusAccessWidth::Byte,
        ))
    );

    for adjacent in [
        CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS - 1,
        CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS + 1,
    ] {
        assert!(matches!(
            bus.read_u8(adjacent),
            Err(Cps3BusError::UnmappedAddress { address }) if address == adjacent
        ));
    }
    assert_eq!(
        bus.read_u16(
            CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS - 1,
            Sh2Endianness::Big,
        ),
        Ok(None)
    );
    assert_eq!(
        bus.read_u32(
            CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS - 3,
            Sh2Endianness::Big,
        ),
        Ok(None)
    );
    assert_eq!(bus.observed_score_screen_read_bus_state(), state);
}

#[test]
fn fixed_fram_is_zero_initialized_cpu_writable_and_does_not_expand_its_boundary() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic fixed FRAM views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("the fixed FRAM aperture is independently allocated");

    assert_eq!(CPS3_FRAM_BYTE_LEN, 0x400);
    assert_eq!(bus.read_u8(CPS3_FRAM_BASE_ADDRESS), Ok(0));
    assert_eq!(bus.read_u8(CPS3_FRAM_END_EXCLUSIVE_ADDRESS - 1), Ok(0));

    bus.write_u8(CACHE_THROUGH_ALIAS_BIT | (CPS3_FRAM_BASE_ADDRESS + 1), 0xa5)
        .expect("the cache-through alias resolves to fixed FRAM");
    bus.write_u8(CPS3_FRAM_END_EXCLUSIVE_ADDRESS - 1, 0x5a)
        .expect("the final FRAM byte is writable");
    assert_eq!(bus.read_u8(CPS3_FRAM_BASE_ADDRESS + 1), Ok(0xa5));
    assert_eq!(bus.read_u8(CPS3_FRAM_END_EXCLUSIVE_ADDRESS - 1), Ok(0x5a));

    assert!(matches!(
        bus.fetch_u8(CPS3_FRAM_BASE_ADDRESS),
        Err(Cps3BusError::UnmappedAddress { address }) if address == CPS3_FRAM_BASE_ADDRESS
    ));
    for address in [CPS3_FRAM_BASE_ADDRESS - 1, CPS3_FRAM_END_EXCLUSIVE_ADDRESS] {
        assert!(matches!(
            bus.read_u8(address),
            Err(Cps3BusError::UnmappedAddress { address: unmapped_address }) if unmapped_address == address
        ));
        assert!(matches!(
            bus.write_u8(address, 0),
            Err(Cps3BusError::UnmappedAddress { address: unmapped_address }) if unmapped_address == address
        ));
    }
}

#[test]
fn exact_unselected_0515_data_bus_does_not_admit_scsi_or_adjacent_space() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
    const SCSI_INDIRECT_REGISTER_BASE_ADDRESS: u32 = 0x0514_0000;
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic exact 0x0515 unselected-bus views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("the exact 0x0515 range has no device storage");

    assert_eq!(bus.read_u8(CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS), Ok(0));
    assert_eq!(
        bus.read_u16(
            CACHE_THROUGH_ALIAS_BIT | (CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS + 2),
            Sh2Endianness::Big,
        ),
        Ok(Some(0))
    );
    assert_eq!(
        bus.read_u32(CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS, Sh2Endianness::Big,),
        Ok(Some(0))
    );
    bus.write_u8(CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS, 0x12)
        .expect("one exact 0x0515 byte write is discarded");
    assert_eq!(
        bus.write_u16(
            CACHE_THROUGH_ALIAS_BIT | (CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS + 2),
            0x3456,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS,
            0x789a_bcde,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );

    let state = bus.unselected_0515_bus_state();
    assert_eq!(state.read_count(), 3);
    assert_eq!(state.write_count(), 3);
    assert_eq!(
        state
            .last_read()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS,
            Cps3BusAccessWidth::Long,
        ))
    );
    assert_eq!(
        state
            .last_write()
            .map(|access| (access.address(), access.width())),
        Some((
            CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS,
            Cps3BusAccessWidth::Long,
        ))
    );

    for adjacent in [
        SCSI_INDIRECT_REGISTER_BASE_ADDRESS,
        CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS - 1,
        CPS3_UNSELECTED_0515_BUS_END_EXCLUSIVE_ADDRESS,
    ] {
        assert!(matches!(
            bus.read_u8(adjacent),
            Err(Cps3BusError::UnmappedAddress { address }) if address == adjacent
        ));
    }
    assert_eq!(
        bus.read_u16(
            CPS3_UNSELECTED_0515_BUS_END_EXCLUSIVE_ADDRESS - 1,
            Sh2Endianness::Big,
        ),
        Ok(None)
    );
    assert_eq!(bus.unselected_0515_bus_state(), state);
}

#[test]
fn irq_acknowledgements_accept_only_lanes_inside_four_exact_apertures_without_asserting_lines() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic interrupt-acknowledge views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("interrupt acknowledgements are disjoint from RAM and media");

    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));

    assert_eq!(
        bus.write_u32(
            CACHE_THROUGH_ALIAS_BIT | CPS3_IRQ12_ACK_ADDRESS,
            0,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.irq_ack_state().count(Cps3IrqAckLine::Irq12), 1);
    assert_eq!(
        bus.irq_ack_state().last_acknowledged(),
        Some(Cps3IrqAckLine::Irq12)
    );
    assert_eq!(
        bus.write_u16(CPS3_IRQ12_ACK_ADDRESS, 0, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(CPS3_IRQ12_ACK_ADDRESS + 4, 0, Sh2Endianness::Big),
        Ok(false)
    );
    assert_eq!(
        bus.read_u32(CPS3_IRQ12_ACK_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0))
    );
    assert_eq!(bus.read_u8(CPS3_IRQ12_ACK_ADDRESS + 3), Ok(0));
    assert_eq!(
        bus.read_u16(CPS3_IRQ12_ACK_ADDRESS + 2, Sh2Endianness::Big),
        Ok(Some(0))
    );
    assert!(matches!(
        bus.read_u8(CPS3_IRQ12_ACK_ADDRESS + 4),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_IRQ12_ACK_ADDRESS + 4
    ));
    assert_eq!(bus.irq_ack_state().count(Cps3IrqAckLine::Irq12), 2);
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
}

#[test]
fn reference_video_ticks_latch_irq12_only_on_vblank_rising_edges() {
    let mut bus = bounded_split_bus();

    assert_eq!(bus.reference_video_timing_state().tick_in_frame(), 0);
    assert!(!bus.reference_video_timing_state().in_vblank());
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));
    let ppu_before = bus.ppu_state();
    bus.advance_ppu_time(1_000);
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));
    assert_eq!(bus.reference_video_timing_state().tick_in_frame(), 0);

    bus.advance_reference_video_ticks(u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK - 1));
    assert_eq!(
        bus.reference_video_timing_state().tick_in_frame(),
        CPS3_REFERENCE_VIDEO_VBLANK_START_TICK - 1
    );
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));

    bus.advance_reference_video_ticks(1);
    assert!(bus.reference_video_timing_state().in_vblank());
    assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));
    assert_eq!(bus.ppu_state(), ppu_before);
    assert_eq!(
        bus.write_u32(CPS3_IRQ12_ACK_ADDRESS, 0, Sh2Endianness::Big),
        Ok(true)
    );
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));

    bus.advance_reference_video_ticks(u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME - 1));
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));
    bus.advance_reference_video_ticks(1);
    assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq12));
}

#[test]
fn sh7604_icr_maps_only_its_exact_byte_and_word_lanes() {
    let mut bus = bounded_split_bus();

    assert_eq!(
        bus.read_u16(CPS3_SH7604_INTC_ICR_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0))
    );
    bus.write_u8(CPS3_SH7604_INTC_ICR_ADDRESS + 1, 1)
        .expect("ICR VECMD byte lane is mapped");
    assert!(bus.sh7604_intc_state().external_vector_mode());
    assert_eq!(bus.read_u8(CPS3_SH7604_INTC_ICR_ADDRESS + 1), Ok(1));
    assert_eq!(
        bus.write_u16(CPS3_SH7604_INTC_ICR_ADDRESS, 0xffff, Sh2Endianness::Big),
        Ok(true)
    );
    let intc = bus.sh7604_intc_state();
    assert_eq!(intc.icr_configuration(), 0x0101);
    assert!(intc.nmi_edge_select_enabled());
    assert_eq!(
        bus.read_u32(CPS3_SH7604_INTC_ICR_ADDRESS, Sh2Endianness::Big),
        Err(Cps3BusError::UnmappedAddress {
            address: CPS3_SH7604_INTC_ICR_ADDRESS
        })
    );
    assert_eq!(
        bus.write_u32(
            CPS3_SH7604_INTC_ICR_ADDRESS,
            0xffff_ffff,
            Sh2Endianness::Big
        ),
        Err(Cps3BusError::UnmappedAddress {
            address: CPS3_SH7604_INTC_ICR_ADDRESS
        })
    );
    assert_eq!(bus.sh7604_intc_state(), intc);
    assert_eq!(
        bus.write_u16(CPS3_SH7604_INTC_ICR_ADDRESS + 2, 0, Sh2Endianness::Big),
        Ok(false)
    );
}

#[test]
fn sh7604_icr_long_store_rejects_before_the_sh2_byte_fallback_can_mutate_it() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(
            0,
            &[
                0x21, 0x22, // MOV.L R2,@R1
                0x62, 0x12, // MOV.L @R1,R2
            ],
        )],
    )
    .expect("long-store fixture has explicit views");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("ICR fixture mappings are disjoint");
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).expect("aligned opcode entry is valid");
    cpu.set_register(1, CPS3_SH7604_INTC_ICR_ADDRESS)
        .expect("R1 exists");
    cpu.set_register(2, 0x0101_0000).expect("R2 exists");

    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::Bus(Cps3BusError::UnmappedAddress { address }))
            if address == CPS3_SH7604_INTC_ICR_ADDRESS
    ));
    assert_eq!(bus.sh7604_intc_state().icr_configuration(), 0);

    cpu.reset(2).expect("second aligned opcode entry is valid");
    cpu.set_register(1, CPS3_SH7604_INTC_ICR_ADDRESS)
        .expect("R1 exists after reset");
    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::Bus(Cps3BusError::UnmappedAddress { address }))
            if address == CPS3_SH7604_INTC_ICR_ADDRESS
    ));
    assert_eq!(bus.sh7604_intc_state().icr_configuration(), 0);
}

#[test]
fn score_screen_masked_lanes_and_write_only_register_reads_use_source_map_zero() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic score-screen views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("score-screen apertures are disjoint from RAM and media");

    bus.write_u8(CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS, 0xa5)
        .expect("a masked-out score-screen RAM byte write is discarded");
    assert_eq!(bus.read_u8(CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS), Ok(0));
    assert_eq!(bus.score_screen_ram_byte(0), Some(0));

    bus.write_u8(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS, 0xa5)
        .expect("a masked-out score-screen register byte write is discarded");
    let state = bus.score_screen_state();
    assert_eq!(
        bus.read_u8(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS + 1),
        Ok(0)
    );
    assert_eq!(
        bus.read_u16(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0))
    );
    assert_eq!(
        bus.read_u32(CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0))
    );
    assert_eq!(bus.score_screen_state(), state);
    assert_eq!(
        bus.read_u16(
            CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS - 1,
            Sh2Endianness::Big,
        ),
        Ok(None)
    );
}

#[test]
fn sound_and_digital_io_map_exact_register_lanes_and_cache_through_aliases() {
    const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic sound and I/O views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("sound and I/O apertures are independent from program and work RAM");

    let voice_register = CACHE_THROUGH_ALIAS_BIT | (CPS3_SOUND_BASE_ADDRESS + 4);
    assert_eq!(
        bus.write_u32(voice_register, 0x1122_3344, Sh2Endianness::Big),
        Ok(true)
    );
    bus.write_u8(voice_register + 1, 0xaa)
        .expect("the voice byte lane is mapped");
    assert_eq!(
        bus.write_u16(voice_register + 2, 0xbbcc, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.read_u32(voice_register, Sh2Endianness::Big),
        Ok(Some(0x11aa_bbcc))
    );
    assert_eq!(
        bus.write_u16(
            CACHE_THROUGH_ALIAS_BIT | CPS3_SOUND_KEY_ADDRESS,
            0x0009,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.sound_state().key(), 9);

    let unknown_sound = CACHE_THROUGH_ALIAS_BIT | (CPS3_SOUND_BASE_ADDRESS + 0x210);
    assert_eq!(bus.read_u32(unknown_sound, Sh2Endianness::Big), Ok(Some(0)));
    assert_eq!(
        bus.write_u16(unknown_sound, 0x1234, Sh2Endianness::Big),
        Ok(true)
    );
    let sound = bus.sound_state();
    assert_eq!(sound.unknown_read_count(), 1);
    assert_eq!(sound.unknown_write_count(), 1);
    assert_eq!(
        sound.last_unknown_read().map(|access| access.width()),
        Some(Cps3SoundAccessWidth::Long)
    );
    assert_eq!(
        sound.last_unknown_write().map(|access| access.width()),
        Some(Cps3SoundAccessWidth::Word)
    );

    bus.set_inputs(0x1122_3344, 0x5566_7788);
    assert_eq!(
        bus.read_u32(
            CACHE_THROUGH_ALIAS_BIT | CPS3_INPUTS_ADDRESS,
            Sh2Endianness::Big,
        ),
        Ok(Some(0x1122_3344))
    );
    assert_eq!(
        bus.read_u16(
            CACHE_THROUGH_ALIAS_BIT | (CPS3_EXTRA_INPUTS_ADDRESS + 2),
            Sh2Endianness::Big,
        ),
        Ok(Some(0x7788))
    );
    assert_eq!(
        bus.write_u16(
            CACHE_THROUGH_ALIAS_BIT | CPS3_OUTPORT_ADDRESS,
            0x0031,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.io_state().outport_low(), 0x31);
    assert_eq!(bus.io_state().coin_lockout(), [false, true]);
    assert_eq!(bus.io_state().coin_counter_pulses(), [1, 1]);
    assert_eq!(bus.io_state().outport_write_count(), 1);

    assert!(matches!(
        bus.read_u8(CPS3_SOUND_END_EXCLUSIVE_ADDRESS),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SOUND_END_EXCLUSIVE_ADDRESS
    ));
}

#[test]
fn explicit_graphics_pair_drives_dma_and_only_matching_acknowledgements_clear_irq10() {
    let first_location = Cps3SimmLocation::new(3, 0).expect("valid graphics lane");
    let second_location = Cps3SimmLocation::new(3, 1).expect("valid graphics lane");
    let mapping = Cps3GraphicsSimmPairMapping::new(0, first_location, second_location);
    let views = Cps3ProgramViews::from_installed_media(
        installed_media_with_graphics_pair(
            &[0xff; 4],
            &[0x10, 0x30, 0x50, 0x70],
            &[0x20, 0x40, 0x60, 0x80],
        ),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic program views are valid")
    .with_graphics_simm_sources(vec![mapping])
    .expect("the explicit adjacent graphics pair is complete");
    assert_eq!(
        views.graphics_source_mappings().collect::<Vec<_>>(),
        [mapping]
    );
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("test RAM is valid"),
    )
    .expect("graphics source space is independent from the main-CPU address map");

    for (offset, value) in [0, 0x100 >> 3, 0x0040_0000 >> 1, 0x0100_0000]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            bus.write_u32(
                CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS + offset as u32 * 4,
                value,
                Sh2Endianness::Big,
            ),
            Ok(true)
        );
    }
    assert_eq!(
        bus.write_u16(CPS3_PPU_CHARACTER_DMA_ADDRESS + 2, 0, Sh2Endianness::Big,),
        Ok(true)
    );
    assert_eq!(
        bus.write_u16(
            CPS3_PPU_CHARACTER_DMA_ADDRESS + 4,
            0x0040,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.read_u32(
            CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS + 0x100,
            Sh2Endianness::Big,
        ),
        Ok(Some(0x1020_3040))
    );
    assert_eq!(
        bus.read_u32(
            CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS + 0x104,
            Sh2Endianness::Big,
        ),
        Ok(Some(0x5060_7080))
    );
    assert_eq!(
        bus.read_u8(CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS + 0x101),
        Ok(0x20)
    );
    assert_eq!(
        bus.read_u16(
            CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS + 0x102,
            Sh2Endianness::Big,
        ),
        Ok(Some(0x3040))
    );
    assert_eq!(bus.ppu_state().dma_status(), 2);
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    bus.advance_ppu_time(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS - 1);
    assert_eq!(bus.ppu_state().dma_status(), 2);
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    bus.advance_ppu_time(1);
    assert_eq!(bus.ppu_state().dma_status(), 0);
    assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    for address in [
        CPS3_IRQ12_ACK_ADDRESS,
        CPS3_IRQ14_ACK_ADDRESS,
        CPS3_IRQ6_ACK_ADDRESS,
    ] {
        assert_eq!(bus.write_u32(address, 0, Sh2Endianness::Big), Ok(true));
        assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    }
    assert_eq!(
        bus.write_u16(CPS3_IRQ10_ACK_ADDRESS + 3, 0, Sh2Endianness::Big),
        Ok(false)
    );
    assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    assert_eq!(
        bus.write_u32(CPS3_IRQ10_ACK_ADDRESS + 4, 0, Sh2Endianness::Big),
        Ok(false)
    );
    assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    assert_eq!(
        bus.write_u32(CPS3_IRQ10_ACK_ADDRESS, 0, Sh2Endianness::Big),
        Ok(true)
    );
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));

    assert_eq!(
        bus.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS,
            0x0020_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 12,
            0x0002_0002,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.read_u32(CPS3_COLOUR_RAM_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x1020_3040))
    );
    assert_eq!(bus.ppu_state().dma_status(), 4);
    bus.advance_ppu_time(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS);
    assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    assert_eq!(
        bus.write_u16(CPS3_IRQ10_ACK_ADDRESS + 2, 0, Sh2Endianness::Big),
        Ok(true)
    );
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));

    assert_eq!(
        bus.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS,
            0x0020_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_PALETTE_DMA_ADDRESS + 12,
            0x0002_0002,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    bus.advance_ppu_time(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS);
    assert!(bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    bus.write_u8(CPS3_IRQ10_ACK_ADDRESS + 3, 0)
        .expect("the final IRQ10 acknowledge byte lane is mapped");
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
    bus.advance_ppu_time(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS);
    assert!(!bus.irq_state().is_asserted(Cps3IrqAckLine::Irq10));
}

#[test]
fn split_view_board_requires_reset_and_a_complete_opcode_entry() {
    let media = installed_media(&[0xff, 0xff], &[0x33]);
    let views = Cps3ProgramViews::from_installed_media(
        media,
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("test program views are valid");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split test board is valid");

    assert!(
        !board
            .irq_state()
            .expect("split board owns CPS-3 source latches")
            .is_asserted(Cps3IrqAckLine::Irq10)
    );

    assert!(matches!(
        board.run_interval(1),
        Err(lgemu_cps3::Cps3MainCpuError::ResetRequired)
    ));
    assert!(matches!(
        board.reset(2),
        Err(lgemu_cps3::Cps3MainCpuError::ResetEntryOutsideProgram { entry_point: 2 })
    ));

    board.reset(0).expect("opcode entry is complete");
    let interval = board
        .run_interval(1)
        .expect("opcode fetch, not raw data, executes the NOP");
    assert_eq!(interval.end_pc, 2);
}

#[test]
fn split_view_board_resets_from_prepared_boot_vectors() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 8], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x100, 0x40),
            opcode_image(0x100, &[0x00, 0x09]),
        ],
    )
    .expect("synthetic raw and opcode views are valid");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split board is valid");

    board
        .reset_from_boot_vectors()
        .expect("prepared opcode vectors name a mapped entry and stack top");

    assert_eq!(board.cpu().pc(), 0x100);
    assert_eq!(board.cpu().register(15), Ok(0x40));
    assert_eq!(
        board
            .run_interval(1)
            .expect("the decoded opcode entry is executable")
            .end_pc,
        0x102
    );
}

#[test]
fn split_board_autovectors_vblank_until_its_handler_acknowledges_and_rte_resumes() {
    let mut boot_bytes = vec![0xff; 0x11c];
    boot_bytes[0x118..0x11c].copy_from_slice(&0x40_u32.to_be_bytes());
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&boot_bytes, &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x20, 0x300),
            opcode_image(0x118, &0x40_u32.to_be_bytes()),
            opcode_image(
                0x20,
                &[
                    0xe0, 0x00, // MOV #0,R0
                    0x40, 0x0e, // LDC R0,SR
                    0x00, 0x09, // NOP (LDC interrupt interlock)
                    0x00, 0x09, // NOP (normal code resumed after RTE)
                ],
            ),
            opcode_image(
                0x40,
                &[
                    0xd1, 0x02, // MOV.L @(2,PC),R1 -> IRQ12 acknowledge aperture
                    0xe0, 0x00, // MOV #0,R0
                    0x21, 0x02, // MOV.L R0,@R1
                    0x00, 0x2b, // RTE
                    0x00, 0x09, // RTE delay slot
                    0x00, 0x09, // alignment padding
                    0x05, 0x10, 0x00, 0x00, // IRQ12 acknowledge aperture
                ],
            ),
        ],
    )
    .expect("autovector fixture has complete raw and opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x200, 0x100).expect("stack fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("autovector fixture maps RAM outside program media");

    board
        .reset_from_boot_vectors()
        .expect("prepared boot vectors set PC and R15");
    let setup = board
        .run_interval(3)
        .expect("setup lowers SR.IMASK after the documented LDC interlock");
    assert_eq!(setup.end_pc, 0x26);
    assert_eq!(setup.interrupts_accepted, 0);
    assert_eq!(board.cpu().interrupt_mask_level(), 0);

    assert!(
        board.advance_reference_video_ticks(u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK,))
    );
    assert!(
        board
            .reference_video_timing_state()
            .expect("explicit board exposes the reference-video phase")
            .in_vblank()
    );
    let entry = board
        .run_interval(1)
        .expect("VECMD reset state autovectors IRQ12 before handler retirement");
    assert_eq!(entry.start_pc, 0x26);
    assert_eq!(entry.end_pc, 0x42);
    assert_eq!(entry.instructions_retired, 1);
    assert_eq!(entry.interrupts_accepted, 1);
    assert_eq!(board.cpu().interrupt_mask_level(), 12);
    assert_eq!(board.cpu().register(15), Ok(0x2f8));
    assert!(
        board
            .irq_state()
            .expect("CPU acceptance alone never clears an asserted source latch")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );

    let interval = board
        .run_interval(3)
        .expect("the IRQ12 handler retires its exact acknowledge and RTE");
    assert_eq!(interval.start_pc, 0x42);
    assert_eq!(interval.end_pc, 0x48);
    assert_eq!(interval.instructions_retired, 3);
    assert_eq!(interval.interrupts_accepted, 0);
    assert_eq!(board.cpu().interrupt_mask_level(), 0);
    assert_eq!(board.cpu().register(15), Ok(0x300));
    assert!(
        !board
            .irq_state()
            .expect("the mapped IRQ12 handler acknowledges its source latch")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("explicit CPS-3 board records exact acknowledge writes")
            .count(Cps3IrqAckLine::Irq12),
        1
    );

    assert_eq!(
        board
            .run_interval(1)
            .expect("RTE delay slot retires without a re-entry after acknowledge"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x48,
            end_pc: 0x26,
            instructions_retired: 1,
            delay_slots_retired: 1,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("normal code resumes at the preserved interrupt return PC")
            .end_pc,
        0x28
    );
}

#[test]
fn split_board_sleep_waits_for_vblank_irq_and_resumes_from_the_saved_sleep_address() {
    let mut boot_bytes = vec![0xff; 0x11c];
    boot_bytes[0x118..0x11c].copy_from_slice(&0x40_u32.to_be_bytes());
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&boot_bytes, &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x20, 0x300),
            opcode_image(0x118, &0x40_u32.to_be_bytes()),
            opcode_image(
                0x20,
                &[
                    0xe0, 0x00, // MOV #0,R0
                    0x40, 0x0e, // LDC R0,SR
                    0x00, 0x09, // NOP (LDC interrupt interlock)
                    0x00, 0x1b, // SLEEP
                    0xe1, 0x07, // MOV #7,R1 (runs only after the resumed SLEEP)
                    0x00, 0x09, // NOP
                ],
            ),
            opcode_image(
                0x40,
                &[
                    0xd1, 0x02, // MOV.L @(2,PC),R1 -> IRQ12 acknowledge aperture
                    0xe0, 0x00, // MOV #0,R0
                    0x21, 0x02, // MOV.L R0,@R1
                    0x00, 0x2b, // RTE
                    0x00, 0x09, // RTE delay slot
                    0x00, 0x09, // alignment padding
                    0x05, 0x10, 0x00, 0x00, // IRQ12 acknowledge aperture
                ],
            ),
        ],
    )
    .expect("SLEEP fixture has complete raw and opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x200, 0x100).expect("stack fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("SLEEP fixture mappings are disjoint");

    board
        .reset_from_boot_vectors()
        .expect("prepared boot vectors set PC and R15");
    assert_eq!(
        board
            .run_interval(4)
            .expect("setup executes SLEEP after the LDC interlock"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x20,
            end_pc: 0x26,
            instructions_retired: 4,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: true,
        }
    );
    assert!(board.cpu().is_sleeping());
    assert_eq!(board.cpu().pc(), 0x26);

    assert_eq!(
        board
            .run_interval(8)
            .expect("a sleeping CPU stops the remaining host budget without polling instructions"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x26,
            end_pc: 0x26,
            instructions_retired: 0,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: true,
        }
    );

    assert!(
        board.advance_reference_video_ticks(u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK,))
    );
    assert!(
        board
            .irq_state()
            .expect("explicit CPS-3 board exposes VBlank source state")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("an eligible VBlank IRQ wakes SLEEP and begins its handler"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x26,
            end_pc: 0x42,
            instructions_retired: 1,
            delay_slots_retired: 0,
            interrupts_accepted: 1,
            waiting_for_interrupt: false,
        }
    );
    assert!(!board.cpu().is_sleeping());
    assert_eq!(board.cpu().register(15), Ok(0x2f8));
    assert_eq!(board.ram_byte(0x2f8), Ok(0));
    assert_eq!(board.ram_byte(0x2f9), Ok(0));
    assert_eq!(board.ram_byte(0x2fa), Ok(0));
    assert_eq!(board.ram_byte(0x2fb), Ok(0x26));
    assert!(
        board
            .irq_state()
            .expect("CPU exception entry does not acknowledge VBlank")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );

    assert_eq!(
        board
            .run_interval(3)
            .expect("the IRQ12 handler acknowledges its source and retires RTE")
            .end_pc,
        0x48
    );
    assert!(
        !board
            .irq_state()
            .expect("the mapped handler acknowledges VBlank")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("explicit board records the exact IRQ12 acknowledgement")
            .count(Cps3IrqAckLine::Irq12),
        1
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("RTE delay slot returns to the saved SLEEP instruction address")
            .end_pc,
        0x26
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("the one-time resumed SLEEP advances to its continuation"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x26,
            end_pc: 0x28,
            instructions_retired: 1,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("normal main code resumes after the one-time SLEEP replay")
            .end_pc,
        0x2a
    );
    assert_eq!(board.cpu().register(1), Ok(7));
}

#[test]
fn split_board_prioritizes_irq12_over_palette_dma_irq10_and_resumes_each_handler() {
    let mut boot_bytes = vec![0xff; 0x11c];
    boot_bytes[0x114..0x118].copy_from_slice(&0x50_u32.to_be_bytes());
    boot_bytes[0x118..0x11c].copy_from_slice(&0x70_u32.to_be_bytes());
    let first_location = Cps3SimmLocation::new(3, 0).expect("valid graphics lane");
    let second_location = Cps3SimmLocation::new(3, 1).expect("valid graphics lane");
    let graphics_pair = Cps3GraphicsSimmPairMapping::new(0, first_location, second_location);
    let views = Cps3ProgramViews::from_installed_media(
        installed_media_with_graphics_pair(
            &boot_bytes,
            &[0x10, 0x30, 0x50, 0x70],
            &[0x20, 0x40, 0x60, 0x80],
        ),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x20, 0x300),
            opcode_image(0x114, &0x50_u32.to_be_bytes()),
            opcode_image(0x118, &0x70_u32.to_be_bytes()),
            opcode_image(
                0x20,
                &[
                    0xe0, 0x00, // MOV #0,R0
                    0x40, 0x0e, // LDC R0,SR
                    0x00, 0x09, // NOP (LDC interrupt interlock)
                    0xd1, 0x05, // MOV.L @(5,PC),R1 -> palette DMA source register
                    0xd2, 0x05, // MOV.L @(5,PC),R2 -> graphics source 0x00200000
                    0x21, 0x22, // MOV.L R2,@R1
                    0xd3, 0x05, // MOV.L @(5,PC),R3 -> palette DMA control register
                    0xd4, 0x06, // MOV.L @(6,PC),R4 -> length/control trigger
                    0x23, 0x42, // MOV.L R4,@R3
                    0x00, 0x09, // NOP (normal code resumed after RTE)
                    0x00, 0x09, // literal alignment padding
                    0x00, 0x09, // literal alignment padding
                    0x00, 0x09, // literal alignment padding
                    0x00, 0x09, // literal alignment padding
                    0x04, 0x0c, 0x00, 0xa0, // palette DMA source register
                    0x00, 0x20, 0x00, 0x00, // interleaved graphics source 0
                    0x04, 0x0c, 0x00, 0xac, // palette DMA control register
                    0x00, 0x02, 0x00, 0x02, // one-word DMA length/control trigger
                ],
            ),
            opcode_image(
                0x50,
                &[
                    0xd1, 0x02, // MOV.L @(2,PC),R1 -> IRQ10 acknowledge aperture
                    0xe0, 0x00, // MOV #0,R0
                    0x21, 0x02, // MOV.L R0,@R1
                    0x00, 0x2b, // RTE
                    0x00, 0x09, // RTE delay slot
                    0x00, 0x09, // alignment padding
                    0x05, 0x11, 0x00, 0x00, // IRQ10 acknowledge aperture
                ],
            ),
            opcode_image(
                0x70,
                &[
                    0xd1, 0x02, // MOV.L @(2,PC),R1 -> IRQ12 acknowledge aperture
                    0xe0, 0x00, // MOV #0,R0
                    0x21, 0x02, // MOV.L R0,@R1
                    0x00, 0x2b, // RTE
                    0x00, 0x09, // RTE delay slot
                    0x00, 0x09, // alignment padding
                    0x05, 0x10, 0x00, 0x00, // IRQ12 acknowledge aperture
                ],
            ),
        ],
    )
    .expect("simultaneous IRQ fixture has complete raw and opcode views")
    .with_graphics_simm_sources(vec![graphics_pair])
    .expect("simultaneous IRQ fixture has its explicit graphics SIMM pair");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x200, 0x100).expect("stack fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("simultaneous IRQ fixture mappings are disjoint");

    board
        .reset_from_boot_vectors()
        .expect("prepared boot vectors set PC and R15");
    board
        .run_interval(3)
        .expect("setup lowers SR.IMASK after the documented LDC interlock");
    assert_eq!(board.cpu().interrupt_mask_level(), 0);
    assert_eq!(
        board
            .run_interval(6)
            .expect("CPU configures the bounded palette DMA transaction")
            .end_pc,
        0x32
    );
    assert!(
        board
            .ppu_state()
            .expect("explicit board exposes PPU state")
            .palette_dma_pending()
    );
    assert!(
        !board
            .irq_state()
            .expect("PPU completion has not occurred yet")
            .is_asserted(Cps3IrqAckLine::Irq10)
    );

    assert!(board.advance_ppu_time(CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS));
    assert!(
        board
            .irq_state()
            .expect("palette DMA completion latches IRQ10")
            .is_asserted(Cps3IrqAckLine::Irq10)
    );
    assert!(
        board.advance_reference_video_ticks(u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK,))
    );
    assert!(
        board
            .irq_state()
            .expect("reference-video VBlank latches IRQ12 independently of IRQ10")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );

    assert_eq!(
        board
            .run_interval(1)
            .expect("higher-priority IRQ12 autovectors before the pending IRQ10 source"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x32,
            end_pc: 0x72,
            instructions_retired: 1,
            delay_slots_retired: 0,
            interrupts_accepted: 1,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(board.cpu().interrupt_mask_level(), 12);
    assert_eq!(board.cpu().register(15), Ok(0x2f8));
    assert!(
        board
            .irq_state()
            .expect("CPU acceptance alone never clears the higher-priority source latch")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert!(
        board
            .irq_state()
            .expect("IRQ10 remains pending until its own handler runs")
            .is_asserted(Cps3IrqAckLine::Irq10)
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("explicit board records exact acknowledge writes")
            .count(Cps3IrqAckLine::Irq12),
        0
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("IRQ10 has not yet reached its lower-priority handler")
            .count(Cps3IrqAckLine::Irq10),
        0
    );

    assert_eq!(
        board
            .run_interval(3)
            .expect("the IRQ12 handler retires its exact acknowledge and RTE"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x72,
            end_pc: 0x78,
            instructions_retired: 3,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(board.cpu().interrupt_mask_level(), 0);
    assert_eq!(board.cpu().register(15), Ok(0x300));
    assert!(
        !board
            .irq_state()
            .expect("IRQ12 acknowledge clears only the higher-priority source latch")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert!(
        board
            .irq_state()
            .expect("IRQ10 remains pending until its own handler runs")
            .is_asserted(Cps3IrqAckLine::Irq10)
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("the IRQ12 handler records its exact acknowledge write")
            .count(Cps3IrqAckLine::Irq12),
        1
    );

    assert_eq!(
        board
            .run_interval(1)
            .expect("IRQ12 RTE delay slot completes before the pending lower-priority line enters"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x78,
            end_pc: 0x32,
            instructions_retired: 1,
            delay_slots_retired: 1,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("IRQ10 enters only after IRQ12 has restored the normal interrupt mask"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x32,
            end_pc: 0x52,
            instructions_retired: 1,
            delay_slots_retired: 0,
            interrupts_accepted: 1,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(board.cpu().interrupt_mask_level(), 10);
    assert_eq!(board.cpu().register(15), Ok(0x2f8));
    assert!(
        board
            .irq_state()
            .expect("IRQ10 remains asserted after CPU entry and before guest acknowledgement")
            .is_asserted(Cps3IrqAckLine::Irq10)
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("IRQ10 handler has not written its acknowledge aperture yet")
            .count(Cps3IrqAckLine::Irq10),
        0
    );
    assert_eq!(
        board
            .run_interval(3)
            .expect("the IRQ10 handler retires its exact acknowledge and RTE"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x52,
            end_pc: 0x58,
            instructions_retired: 3,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(board.cpu().interrupt_mask_level(), 0);
    assert_eq!(board.cpu().register(15), Ok(0x300));
    assert!(
        !board
            .irq_state()
            .expect("IRQ10 handler acknowledges the PPU completion source")
            .is_asserted(Cps3IrqAckLine::Irq10)
    );
    assert_eq!(
        board
            .irq_ack_state()
            .expect("explicit board records IRQ10's exact acknowledge write")
            .count(Cps3IrqAckLine::Irq10),
        1
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("IRQ10 RTE delay slot retires without a re-entry after acknowledge"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x58,
            end_pc: 0x32,
            instructions_retired: 1,
            delay_slots_retired: 1,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("normal code resumes at the preserved IRQ10 return PC")
            .end_pc,
        0x34
    );
}

#[test]
fn cpu_resets_preserve_explicit_cps3_video_phase_and_source_latches() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 8], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x20, 0x300),
            opcode_image(0x20, &[0x00, 0x09]),
        ],
    )
    .expect("reset-preservation fixture has complete views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x200, 0x100).expect("stack fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("reset-preservation fixture mappings are disjoint");

    board
        .reset_from_boot_vectors()
        .expect("prepared boot vectors set PC and R15");
    assert!(board.advance_reference_video_ticks(17));
    assert!(board.signal_vblank_rising());
    assert_eq!(
        board
            .reference_video_timing_state()
            .expect("split board exposes video timing")
            .tick_in_frame(),
        17
    );
    assert!(
        board
            .irq_state()
            .expect("split board retains source latches")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );

    board.reset(0x20).expect("opcode entry is still mapped");
    board
        .reset_from_boot_vectors()
        .expect("boot vectors remain mapped after CPU reset");
    assert_eq!(
        board
            .reference_video_timing_state()
            .expect("CPU-only resets preserve video phase")
            .tick_in_frame(),
        17
    );
    assert!(
        board
            .irq_state()
            .expect("CPU-only resets preserve source latches")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
}

#[test]
fn vecmd_waits_for_an_eligible_irl_before_reporting_the_missing_external_vector() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 0x34], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x20, 0x300),
            opcode_image(
                0x20,
                &[
                    0xd1, 0x03, // MOV.L @(3,PC),R1 -> 0x30
                    0xe2, 0x01, // MOV #1,R2
                    0x21, 0x21, // MOV.W R2,@R1 (ICR.VECMD)
                    0xe0, 0x00, // MOV #0,R0
                    0x40, 0x0e, // LDC R0,SR
                    0x00, 0x09, // NOP (LDC interrupt interlock)
                    0x00, 0x09, // NOP (must not retire after the boundary error)
                    0x00, 0x09, // padding before the aligned literal
                    0xff, 0xff, 0xfe, 0xe0, // ICR address
                ],
            ),
        ],
    )
    .expect("VECMD fixture has complete raw and opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x200, 0x100).expect("stack fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("VECMD fixture mappings are disjoint");

    board
        .reset_from_boot_vectors()
        .expect("prepared boot vectors set PC and R15");
    assert_eq!(
        board
            .run_interval(3)
            .expect("firmware-style ICR setup retires while IRQs remain masked")
            .end_pc,
        0x26
    );
    assert!(
        board
            .sh7604_intc_state()
            .expect("split board exposes bounded ICR state")
            .external_vector_mode()
    );

    assert!(board.signal_vblank_rising());
    assert_eq!(
        board
            .run_interval(1)
            .expect("masked IRQ12 does not consume or reject the instruction"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x26,
            end_pc: 0x28,
            instructions_retired: 1,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("LDC may lower IMASK before the documented interlock expires")
            .end_pc,
        0x2a
    );
    assert_eq!(
        board
            .run_interval(1)
            .expect("the post-LDC protected instruction still retires"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x2a,
            end_pc: 0x2c,
            instructions_retired: 1,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: false,
        }
    );

    assert!(matches!(
        board.run_interval(1),
        Err(Cps3MainCpuError::ExternalInterruptVectorRequired { priority: 12 })
    ));
    assert_eq!(board.cpu().pc(), 0x2c);
    assert!(
        board
            .irq_state()
            .expect("split board retains source latches")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
    assert!(
        board
            .sh7604_intc_state()
            .expect("split board retains ICR state")
            .external_vector_mode()
    );
}

#[test]
fn vecmd_reports_the_missing_external_vector_before_ending_a_sleeping_interval() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 0x34], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x20, 0x300),
            opcode_image(
                0x20,
                &[
                    0xd1, 0x03, // MOV.L @(3,PC),R1 -> 0x30
                    0xe2, 0x01, // MOV #1,R2
                    0x21, 0x21, // MOV.W R2,@R1 (ICR.VECMD)
                    0xe0, 0x00, // MOV #0,R0
                    0x40, 0x0e, // LDC R0,SR
                    0x00, 0x09, // NOP (LDC interrupt interlock)
                    0x00, 0x1b, // SLEEP
                    0x00, 0x09, // alignment padding
                    0xff, 0xff, 0xfe, 0xe0, // ICR address
                ],
            ),
        ],
    )
    .expect("VECMD SLEEP fixture has complete raw and opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x200, 0x100).expect("stack fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("VECMD SLEEP fixture mappings are disjoint");

    board
        .reset_from_boot_vectors()
        .expect("prepared boot vectors set PC and R15");
    assert_eq!(
        board
            .run_interval(7)
            .expect("firmware-style setup reaches SLEEP after the LDC interlock"),
        lgemu_cps3::Cps3ExecutionInterval {
            start_pc: 0x20,
            end_pc: 0x2c,
            instructions_retired: 7,
            delay_slots_retired: 0,
            interrupts_accepted: 0,
            waiting_for_interrupt: true,
        }
    );
    assert!(
        board
            .sh7604_intc_state()
            .expect("split board exposes bounded ICR state")
            .external_vector_mode()
    );
    assert!(board.signal_vblank_rising());

    assert!(matches!(
        board.run_interval(1),
        Err(Cps3MainCpuError::ExternalInterruptVectorRequired { priority: 12 })
    ));
    assert!(board.cpu().is_sleeping());
    assert_eq!(board.cpu().pc(), 0x2c);
    assert_eq!(board.cpu().register(15), Ok(0x300));
    assert!(
        board
            .irq_state()
            .expect("the unresolved external-vector source remains latched")
            .is_asserted(Cps3IrqAckLine::Irq12)
    );
}

#[test]
fn boot_vector_reset_rejects_incomplete_opcode_vectors_and_unmapped_pc_or_stack() {
    let incomplete_views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &0x100_u32.to_be_bytes())],
    )
    .expect("partial synthetic opcode image is a valid view");
    let mut incomplete_board = Cps3MainCpuBoard::from_program_views(
        incomplete_views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split board is valid");
    assert!(matches!(
        incomplete_board.reset_from_boot_vectors(),
        Err(Cps3MainCpuError::ResetBootVectorOutsideOpcodeView { vector_address: 4 })
    ));

    let unmapped_entry_views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 8], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![boot_vector_opcode_image(0x100, 0x40)],
    )
    .expect("synthetic vector image is a valid view");
    let mut unmapped_entry_board = Cps3MainCpuBoard::from_program_views(
        unmapped_entry_views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split board is valid");
    assert!(matches!(
        unmapped_entry_board.reset_from_boot_vectors(),
        Err(Cps3MainCpuError::ResetEntryOutsideProgram { entry_point: 0x100 })
    ));

    let unmapped_stack_views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 8], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            boot_vector_opcode_image(0x100, 0x44),
            opcode_image(0x100, &[0x00, 0x09]),
        ],
    )
    .expect("synthetic vector and entry images are valid views");
    let mut unmapped_stack_board = Cps3MainCpuBoard::from_program_views(
        unmapped_stack_views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split board is valid");
    assert!(matches!(
        unmapped_stack_board.reset_from_boot_vectors(),
        Err(Cps3MainCpuError::ResetStackOutsideRam {
            stack_pointer: 0x44
        })
    ));
}

#[test]
fn boot_vector_reset_does_not_stitch_adjacent_opcode_images_into_a_vector() {
    let pc_split_across_images = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 8], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            opcode_image(0, &[0x00, 0x00]),
            opcode_image(2, &[0x01, 0x00, 0x00, 0x00, 0x00, 0x40]),
            opcode_image(0x100, &[0x00, 0x09]),
        ],
    )
    .expect("adjacent synthetic opcode images remain distinct declarations");
    let mut pc_split_board = Cps3MainCpuBoard::from_program_views(
        pc_split_across_images,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split test board is valid");
    assert!(matches!(
        pc_split_board.reset_from_boot_vectors(),
        Err(Cps3MainCpuError::ResetBootVectorOutsideOpcodeView { vector_address: 0 })
    ));

    let stack_split_across_images = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 8], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            opcode_image(0, &0x100_u32.to_be_bytes()),
            opcode_image(4, &[0x00, 0x00]),
            opcode_image(6, &[0x00, 0x40]),
            opcode_image(0x100, &[0x00, 0x09]),
        ],
    )
    .expect("adjacent synthetic opcode images remain distinct declarations");
    let mut stack_split_board = Cps3MainCpuBoard::from_program_views(
        stack_split_across_images,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split test board is valid");
    assert!(matches!(
        stack_split_board.reset_from_boot_vectors(),
        Err(Cps3MainCpuError::ResetBootVectorOutsideOpcodeView { vector_address: 4 })
    ));
}

#[test]
fn sh7604_ccr_is_an_exact_byte_device_with_observable_configuration_state() {
    let mut bytes = Vec::with_capacity(12);
    for word in [0xd101_u16, 0xe0ff, 0x2101, 0x0009] {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    bytes.extend_from_slice(&CPS3_SH7604_CCR_ADDRESS.to_be_bytes());
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 12], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &bytes)],
    )
    .expect("synthetic CCR program views are valid");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split board is valid");
    board.reset(0).expect("synthetic entry is mapped");
    board
        .run_interval(3)
        .expect("aligned word CCR write is available to the CPU");

    let ccr = board
        .sh7604_ccr_state()
        .expect("split CPS-3 board owns the bounded SH7604 CCR segment");
    assert_eq!(ccr.readback_value(), 0xcf);
    assert_eq!(ccr.cache_purge_requests(), 1);
    assert_eq!(CPS3_SH7604_CCR_WIDTH_BYTES, 1);

    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff, 0xff], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic CCR byte-access views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("test bus is valid");
    assert_eq!(bus.read_u8(CPS3_SH7604_CCR_ADDRESS), Ok(0));
    assert!(matches!(
        bus.read_u8(CPS3_SH7604_CCR_ADDRESS + CPS3_SH7604_CCR_WIDTH_BYTES),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_CCR_ADDRESS + CPS3_SH7604_CCR_WIDTH_BYTES
    ));
    assert!(matches!(
        bus.write_u8(
            CPS3_SH7604_CCR_ADDRESS + CPS3_SH7604_CCR_WIDTH_BYTES,
            0xff,
        ),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_CCR_ADDRESS + CPS3_SH7604_CCR_WIDTH_BYTES
    ));

    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff, 0xff], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x61, 0x11])],
    )
    .expect("synthetic CCR word-read views are valid");
    let mut word_bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("test bus is valid");
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).expect("synthetic PC is aligned");
    cpu.set_register(1, CPS3_SH7604_CCR_ADDRESS)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut word_bus)
        .expect("an aligned word CCR read is a single board transaction");
    assert_eq!(cpu.register(1), Ok(0));

    cpu.reset(0).expect("synthetic PC is aligned");
    cpu.set_register(1, CPS3_SH7604_CCR_ADDRESS + 1)
        .expect("R1 is a valid SH-2 register");
    assert!(matches!(
        cpu.step(&mut word_bus),
        Err(Sh2Error::AddressMisaligned {
            pc: 0,
            address,
            width: Sh2AccessWidth::Word,
        }) if address == CPS3_SH7604_CCR_ADDRESS + 1
    ));
}

#[test]
fn sh7604_wtcnt_has_exact_keyed_byte_and_word_state_without_synthetic_ticking() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x61, 0x11, 0x21, 0x01])],
    )
    .expect("synthetic WTCNT program views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("test bus is valid");

    assert_eq!(CPS3_SH7604_WTCNT_WIDTH_BYTES, 2);
    assert_eq!(bus.read_u8(CPS3_SH7604_WTCNT_ADDRESS), Ok(0x18));
    assert_eq!(bus.read_u8(CPS3_SH7604_WTCNT_ADDRESS + 1), Ok(0));
    assert_eq!(
        bus.read_u16(CPS3_SH7604_WTCNT_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x1800))
    );
    assert!(matches!(
        bus.read_u8(CPS3_SH7604_WTCNT_ADDRESS + CPS3_SH7604_WTCNT_WIDTH_BYTES),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_WTCNT_ADDRESS + CPS3_SH7604_WTCNT_WIDTH_BYTES
    ));
    assert!(matches!(
        bus.write_u8(
            CPS3_SH7604_WTCNT_ADDRESS + CPS3_SH7604_WTCNT_WIDTH_BYTES,
            0xff,
        ),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_WTCNT_ADDRESS + CPS3_SH7604_WTCNT_WIDTH_BYTES
    ));

    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).expect("synthetic PC is aligned");
    cpu.set_register(1, CPS3_SH7604_WTCNT_ADDRESS)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("an aligned WTCNT word read is a single board transaction");
    assert_eq!(cpu.register(1), Ok(0x0000_1800));

    cpu.reset(2).expect("synthetic PC is aligned");
    cpu.set_register(0, 0x0000_5a7e)
        .expect("R0 is a valid SH-2 register");
    cpu.set_register(1, CPS3_SH7604_WTCNT_ADDRESS)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("an aligned WTCNT word write is a single board transaction");
    let state = bus.sh7604_wtcnt_state();
    assert_eq!(state.counter(), 0x7e);
    assert_eq!(state.control(), 0);
    assert_eq!(state.readback_word(), 0x187e);

    bus.write_u8(CPS3_SH7604_WTCNT_ADDRESS, 0x5a)
        .expect("the high WTCNT lane is mapped");
    bus.write_u8(CPS3_SH7604_WTCNT_ADDRESS + 1, 0x44)
        .expect("the low WTCNT lane is mapped");
    assert_eq!(bus.sh7604_wtcnt_state().counter(), 0x44);

    bus.write_u16(CPS3_SH7604_WTCNT_ADDRESS, 0xa520, Sh2Endianness::Big)
        .expect("the WTCNT control word is mapped");
    let state = bus.sh7604_wtcnt_state();
    assert_eq!(state.counter(), 0x44);
    assert_eq!(state.control(), 0x20);
    assert_eq!(state.readback_word(), 0x3844);

    bus.write_u16(CPS3_SH7604_WTCNT_ADDRESS, 0xa500, Sh2Endianness::Big)
        .expect("the WTCNT control word is mapped");
    let state = bus.sh7604_wtcnt_state();
    assert_eq!(state.counter(), 0);
    assert_eq!(state.control(), 0);
    assert_eq!(state.readback_word(), 0x1800);
}

#[test]
fn sh7604_fmr_sbycr_has_exact_byte_lanes_and_discards_full_word_clock_writes() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x61, 0x11, 0x21, 0x01])],
    )
    .expect("synthetic FMR/SBYCR program views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("test bus is valid");

    assert_eq!(CPS3_SH7604_FMR_SBYCR_WIDTH_BYTES, 2);
    assert!(matches!(
        bus.read_u8(CPS3_SH7604_FMR_SBYCR_ADDRESS - 1),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_FMR_SBYCR_ADDRESS - 1
    ));
    assert_eq!(bus.read_u8(CPS3_SH7604_FMR_SBYCR_ADDRESS), Ok(0));
    assert_eq!(bus.read_u8(CPS3_SH7604_FMR_SBYCR_ADDRESS + 1), Ok(0));
    assert_eq!(
        bus.read_u16(CPS3_SH7604_FMR_SBYCR_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0))
    );

    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).expect("synthetic PC is aligned");
    cpu.set_register(1, CPS3_SH7604_FMR_SBYCR_ADDRESS)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("an aligned FMR/SBYCR word read is a single board transaction");
    assert_eq!(cpu.register(1), Ok(0));

    cpu.reset(2).expect("synthetic PC is aligned");
    cpu.set_register(0, 0x0000_5a1f)
        .expect("R0 is a valid SH-2 register");
    cpu.set_register(1, CPS3_SH7604_FMR_SBYCR_ADDRESS)
        .expect("R1 is a valid SH-2 register");
    cpu.step(&mut bus)
        .expect("a full FMR/SBYCR word write is handled by the board");
    assert_eq!(bus.sh7604_fmr_sbycr_state().standby_control(), 0);

    bus.write_u8(CPS3_SH7604_FMR_SBYCR_ADDRESS, 0x03)
        .expect("the FMR byte lane is mapped");
    assert_eq!(bus.sh7604_fmr_sbycr_state().standby_control(), 0);
    bus.write_u8(CPS3_SH7604_FMR_SBYCR_ADDRESS + 1, 0x1f)
        .expect("the SBYCR byte lane is mapped");
    let state = bus.sh7604_fmr_sbycr_state();
    assert_eq!(state.standby_control(), 0x1f);
    assert_eq!(state.readback_word(), 0x001f);
    assert_eq!(
        bus.read_u16(CPS3_SH7604_FMR_SBYCR_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x001f))
    );
}

#[test]
fn sh7604_bsc_preserves_bounded_big_endian_byte_word_and_longword_transactions() {
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 4], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic BSC program views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("test bus is valid");

    assert_eq!(CPS3_SH7604_BSC_REGISTER_WIDTH_BYTES, 4);
    assert_eq!(
        bus.read_u32(CPS3_SH7604_BCR1_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x0000_03f0))
    );
    assert_eq!(
        bus.write_u32(CPS3_SH7604_BCR1_ADDRESS, 0x0000_1234, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(bus.sh7604_bsc_state().bcr1(), 0x03f0);
    assert_eq!(
        bus.write_u32(CPS3_SH7604_BCR1_ADDRESS, 0xa55a_ffff, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(bus.sh7604_bsc_state().bcr1(), 0x1ff7);

    assert_eq!(
        bus.write_u16(CPS3_SH7604_BCR2_ADDRESS + 2, 0x1234, Sh2Endianness::Big),
        Ok(true)
    );
    bus.write_u8(CPS3_SH7604_BCR2_ADDRESS + 2, 0xab)
        .expect("the BCR2 high data byte is mapped");
    assert_eq!(
        bus.read_u32(CPS3_SH7604_BCR2_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x0000_ab34))
    );

    assert_eq!(
        bus.write_u32(CPS3_SH7604_WCR_ADDRESS, 0x1234_5678, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u16(CPS3_SH7604_WCR_ADDRESS, 0xabcd, Sh2Endianness::Big),
        Ok(true)
    );
    bus.write_u8(CPS3_SH7604_WCR_ADDRESS + 3, 0xef)
        .expect("the WCR low byte is mapped");
    assert_eq!(bus.sh7604_bsc_state().wcr(), 0xabcd_56ef);

    assert_eq!(
        bus.write_u32(CPS3_SH7604_MCR_ADDRESS, u32::MAX, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.read_u32(CPS3_SH7604_MCR_ADDRESS, Sh2Endianness::Big),
        Ok(Some(!0x0000_0103))
    );

    assert_eq!(
        bus.write_u32(CPS3_SH7604_RTCSR_ADDRESS, 0x1122_33ff, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u16(CPS3_SH7604_RTCNT_ADDRESS + 2, 0xa55a, Sh2Endianness::Big),
        Ok(true)
    );
    bus.write_u8(CPS3_SH7604_RTCOR_ADDRESS + 3, 0x77)
        .expect("the RTCOR low byte is mapped");
    let state = bus.sh7604_bsc_state();
    assert_eq!(state.rtcsr(), 0xf8);
    assert_eq!(state.rtcnt(), 0x5a);
    assert_eq!(state.rtcor(), 0x77);
    assert_eq!(
        bus.read_u16(CPS3_SH7604_RTCSR_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0))
    );
    assert_eq!(
        bus.read_u16(CPS3_SH7604_RTCSR_ADDRESS + 2, Sh2Endianness::Big),
        Ok(Some(0x00f8))
    );

    assert!(matches!(
        bus.read_u8(CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS
    ));
    assert_eq!(
        bus.read_u32(CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS, Sh2Endianness::Big),
        Ok(None)
    );
}

#[test]
fn sh7604_dmac_retains_registers_and_completes_bounded_data_movement() {
    let mut bytes = Vec::with_capacity(12);
    for word in [0xd101_u16, 0xe012, 0x2102, 0x0009] {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    bytes.extend_from_slice(&CPS3_SH7604_DMAC_SAR0_ADDRESS.to_be_bytes());
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[0xff; 12], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &bytes)],
    )
    .expect("synthetic DMAC checkpoint views are valid");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("split board is valid");
    board.reset(0).expect("synthetic entry is mapped");
    board
        .run_interval(3)
        .expect("the CPU can retain an aligned SAR0 longword write");
    assert_eq!(
        board
            .sh7604_dmac_state()
            .expect("split boards expose a DMAC register checkpoint")
            .channel0()
            .source_address(),
        0x12
    );

    let views = Cps3ProgramViews::from_installed_media(
        installed_media(
            &[0xa5, 0x5a, 0x33, 0xcc, 0x10, 0x20, 0x30, 0x40, 1, 2, 3, 4],
            &[0x33],
        ),
        vec![
            Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0),
            Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmLane(
                    Cps3SimmLocation::new(1, 0).expect("valid test SIMM location"),
                ),
                0x100,
            ),
        ],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic DMAC bus views are valid");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x20, 0x20).expect("test RAM is valid"),
    )
    .expect("test bus is valid");

    assert_eq!(CPS3_SH7604_DMAC_REGISTER_WIDTH_BYTES, 4);
    bus.write_u8(CPS3_SH7604_DMAC_DRCR0_ADDRESS, 0xff)
        .expect("DRCR0 is an independent byte register");
    bus.write_u8(CPS3_SH7604_DMAC_DRCR1_ADDRESS, 0x02)
        .expect("DRCR1 is an independent byte register");
    assert_eq!(bus.read_u8(CPS3_SH7604_DMAC_DRCR0_ADDRESS), Ok(0x03));
    assert_eq!(bus.read_u8(CPS3_SH7604_DMAC_DRCR1_ADDRESS), Ok(0x02));
    assert_eq!(bus.sh7604_dmac_state().channel0().request_control(), 0x03);
    assert_eq!(bus.sh7604_dmac_state().channel1().request_control(), 0x02);
    assert_eq!(
        bus.read_u16(CPS3_SH7604_DMAC_DRCR1_ADDRESS, Sh2Endianness::Big),
        Ok(None)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_SH7604_DMAC_SAR0_ADDRESS,
            0x1234_5678,
            Sh2Endianness::Big
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u16(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0xabcd, Sh2Endianness::Big),
        Ok(true)
    );
    bus.write_u8(CPS3_SH7604_DMAC_SAR0_ADDRESS + 3, 0xef)
        .expect("the low SAR0 byte lane is mapped");
    assert_eq!(
        bus.read_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0xabcd_56ef))
    );

    assert_eq!(
        bus.write_u32(
            CPS3_SH7604_DMAC_DAR1_ADDRESS,
            0x0200_0040,
            Sh2Endianness::Big
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, u32::MAX, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.sh7604_dmac_state().channel0().transfer_count(),
        0x00ff_ffff
    );
    assert_eq!(
        bus.write_u16(
            CPS3_SH7604_DMAC_CHCR1_ADDRESS + 2,
            0xa5a0,
            Sh2Endianness::Big
        ),
        Ok(true)
    );
    assert_eq!(bus.sh7604_dmac_state().channel1().channel_control(), 0xa5a0);

    assert_eq!(
        bus.write_u32(
            CPS3_SH7604_DMAC_VCRDMA0_ADDRESS,
            u32::MAX,
            Sh2Endianness::Big
        ),
        Ok(true)
    );
    bus.write_u8(CPS3_SH7604_DMAC_VCRDMA1_ADDRESS + 3, 0x55)
        .expect("the VCRDMA1 low byte lane is mapped");
    assert_eq!(bus.sh7604_dmac_state().interrupt_vector(0), Some(0x7f));
    assert_eq!(bus.sh7604_dmac_state().interrupt_vector(1), Some(0x55));
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 0x0f, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(bus.sh7604_dmac_state().dma_operation(), 0x09);

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0)
        .expect("DMA master enable can be cleared");
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_DAR0_ADDRESS, 0x20, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 4, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_SH7604_DMAC_CHCR0_ADDRESS,
            0x0000_5001,
            Sh2Endianness::Big
        ),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        [
            bus.ram_byte(0x20).unwrap(),
            bus.ram_byte(0x21).unwrap(),
            bus.ram_byte(0x22).unwrap(),
            bus.ram_byte(0x23).unwrap(),
        ],
        [0xa5, 0x5a, 0x33, 0xcc]
    );
    assert_eq!(bus.sh7604_dmac_state().channel0().transfer_count(), 0);
    assert_eq!(
        bus.sh7604_dmac_state().channel0().channel_control(),
        0x0000_5003
    );
    assert_eq!(bus.sh7604_dmac_state().channel0().source_address(), 0);
    assert_eq!(
        bus.sh7604_dmac_state().channel0().destination_address(),
        0x20
    );

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 4, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_DAR0_ADDRESS, 0, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 1, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        0x0000_5001,
        Sh2Endianness::Big,
    )
    .unwrap();
    let boot_raw_before = bus.program_views().read_data_u8(0);
    let boot_operand_before = bus.read_u8(0).expect("boot operand is mapped");
    let boot_opcode_before = bus.fetch_u8(0).expect("boot opcode is mapped");
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Ok(true)
    );
    let boot_write_state = bus.boot_rom_write_state();
    assert_eq!(boot_write_state.write_count(), 1);
    let last_write = boot_write_state
        .last_write()
        .expect("the discarded DMAC boot-ROM write is retained");
    assert_eq!(last_write.address(), 0);
    assert_eq!(last_write.width(), Cps3BusAccessWidth::Byte);
    assert_eq!(bus.program_views().read_data_u8(0), boot_raw_before);
    assert_eq!(bus.read_u8(0), Ok(boot_operand_before));
    assert_eq!(bus.fetch_u8(0), Ok(boot_opcode_before));

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_DAR0_ADDRESS, 10, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 4, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        0x0000_5001,
        Sh2Endianness::Big,
    )
    .unwrap();
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            boundary: Cps3DmacTransferBoundary::UnmappedDestination { address: 12 },
            ..
        })
    ));
    assert_eq!(bus.boot_rom_write_state(), boot_write_state);

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_DAR0_ADDRESS, 0x100, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 1, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        0x0000_5001,
        Sh2Endianness::Big,
    )
    .unwrap();
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            boundary: Cps3DmacTransferBoundary::ReadOnlyProgramDestination { address: 0x100 },
            ..
        })
    ));
    assert_eq!(bus.boot_rom_write_state(), boot_write_state);

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0x20, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_DAR0_ADDRESS,
        0x27ff_0000,
        Sh2Endianness::Big,
    )
    .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 4, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        0x0000_5a41,
        Sh2Endianness::Big,
    )
    .unwrap();
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(bus.sh7604_dmac_state().channel0().transfer_count(), 0);
    assert_eq!(
        bus.sh7604_dmac_state().channel0().channel_control(),
        0x0000_5a43
    );
    assert!(matches!(
        bus.read_u8(0x07ff_000c),
        Err(Cps3BusError::UnmappedAddress { address }) if address == 0x07ff_000c
    ));

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0x20, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_DAR0_ADDRESS,
        0x27ff_000c,
        Sh2Endianness::Big,
    )
    .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 1, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        0x0000_5001,
        Sh2Endianness::Big,
    )
    .unwrap();
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            boundary: Cps3DmacTransferBoundary::UnmappedDestination {
                address: 0x07ff_000c
            },
            ..
        })
    ));

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0x20, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_DAR0_ADDRESS,
        0x27ff_0010,
        Sh2Endianness::Big,
    )
    .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 1, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        0x0000_5a41,
        Sh2Endianness::Big,
    )
    .unwrap();
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            boundary: Cps3DmacTransferBoundary::UnmappedDestination {
                address: 0x07ff_0010
            },
            ..
        })
    ));

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(
        CPS3_SH7604_DMAC_SAR0_ADDRESS,
        0x0300_0000,
        Sh2Endianness::Big,
    )
    .unwrap();
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_DAR0_ADDRESS, 0x20, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 1, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_CHCR0_ADDRESS, 1, Sh2Endianness::Big),
        Ok(true)
    );
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            channel: 0,
            source_address: 0x0300_0000,
            destination_address: 0x20,
            transfer_count: 1,
            channel_control: 1,
            dma_operation: 1,
            boundary: Cps3DmacTransferBoundary::UnmappedSource {
                address: 0x0300_0000,
            },
        })
    ));
    assert_eq!(bus.sh7604_dmac_state().dma_operation(), 1);

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 0, Sh2Endianness::Big)
        .unwrap();
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            channel: 0,
            source_address: 0,
            destination_address: 0x20,
            transfer_count: 0,
            channel_control: 1,
            dma_operation: 1,
            boundary: Cps3DmacTransferBoundary::TransferExceedsSynchronousLimit {
                requested_byte_len,
                max_byte_len: CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES,
            },
        }) if requested_byte_len == u64::from(CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT)
    ));

    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0).unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 1, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_VCRDMA0_ADDRESS, 0x55, Sh2Endianness::Big)
        .unwrap();
    bus.write_u32(CPS3_SH7604_DMAC_CHCR0_ADDRESS, 5, Sh2Endianness::Big)
        .unwrap();
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            channel: 0,
            source_address: 0,
            destination_address: 0x20,
            transfer_count: 1,
            channel_control: 5,
            dma_operation: 1,
            boundary: Cps3DmacTransferBoundary::InterruptControllerUnavailable { vector: 0x55 },
        })
    ));

    for gap in [
        CPS3_SH7604_DMAC_VCRDMA0_ADDRESS + 4,
        CPS3_SH7604_DMAC_VCRDMA1_ADDRESS - 1,
        CPS3_SH7604_DMAC_DMAOR_ADDRESS + 4,
    ] {
        assert!(matches!(
            bus.read_u8(gap),
            Err(Cps3BusError::UnmappedAddress { address }) if address == gap
        ));
    }

    assert_eq!(
        CPS3_SH7604_DMAC_DAR0_ADDRESS,
        CPS3_SH7604_DMAC_SAR0_ADDRESS + 4
    );
    assert_eq!(
        CPS3_SH7604_DMAC_TCR1_ADDRESS,
        CPS3_SH7604_DMAC_SAR1_ADDRESS + 8
    );
    assert_eq!(
        CPS3_SH7604_DMAC_DAR1_ADDRESS,
        CPS3_SH7604_DMAC_SAR1_ADDRESS + 4
    );
    assert_eq!(
        CPS3_SH7604_DMAC_CHCR0_ADDRESS,
        CPS3_SH7604_DMAC_TCR0_ADDRESS + 4
    );
    assert_eq!(
        CPS3_SH7604_DMAC_CHCR1_ADDRESS,
        CPS3_SH7604_DMAC_TCR1_ADDRESS + 4
    );
}

#[test]
fn overlapping_raw_data_mappings_are_rejected_before_bus_assembly() {
    let simm_location = Cps3SimmLocation::new(1, 0).expect("valid test SIMM location");
    let first = Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0);
    let second = Cps3RawDataMapping::new(Cps3RawDataSource::SimmLane(simm_location), 1);
    let error = Cps3ProgramViews::from_installed_media(
        installed_media(&[1, 2], &[3, 4]),
        vec![first, second],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect_err("overlapping raw mappings cannot have read precedence");

    assert_eq!(
        error,
        Cps3ProgramViewsError::OverlappingDataMappings { first, second }
    );
}

#[test]
fn raw_data_and_ram_overlap_is_rejected_before_execution() {
    let mapping = Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0);
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[1, 2], &[3]),
        vec![mapping],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("program views are independently valid");
    let error = match Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(1, 0x20).expect("test RAM is valid"),
    ) {
        Err(error) => error,
        Ok(_) => panic!("ordinary data reads cannot choose between raw storage and RAM"),
    };

    assert_eq!(
        error,
        Cps3MainCpuBusError::DataAndRamOverlap {
            mapping,
            ram_base_address: 1,
            ram_byte_len: 0x20,
        }
    );
}

#[test]
fn raw_data_cannot_overlap_the_fixed_fram_aperture() {
    let mapping = Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, CPS3_FRAM_BASE_ADDRESS);
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&[1, 2], &[3]),
        vec![mapping],
        vec![opcode_image(0, &[0x00, 0x09])],
    )
    .expect("synthetic fixed-FRAM overlap views are independently valid");
    let error = match Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 0x20).expect("test RAM is valid"),
    ) {
        Err(error) => error,
        Ok(_) => panic!("raw program media cannot overlap the fixed FRAM aperture"),
    };

    assert_eq!(
        error,
        Cps3MainCpuBusError::DataAndRamOverlap {
            mapping,
            ram_base_address: CPS3_FRAM_BASE_ADDRESS,
            ram_byte_len: CPS3_FRAM_BYTE_LEN,
        }
    );
}

fn block_execution_board(block_cache: bool) -> Cps3MainCpuBoard {
    let opcode_bytes = vec![
        0x70, 0x01, // ADD #1,R0
        0xaf, 0xfd, // BRA 0x0000
        0x00, 0x09, // NOP (delay slot ends the block)
    ];
    let views = Cps3ProgramViews::from_installed_media(
        installed_media(&vec![0xff; opcode_bytes.len()], &[0x33]),
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![opcode_image(0, &opcode_bytes)],
    )
    .expect("block-execution fixture has valid raw and opcode views");
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0200_0000, 4).expect("block-execution fixture RAM is valid"),
        Sh2Endianness::Big,
    )
    .expect("block-execution fixture mappings do not overlap");
    board.set_sh2_block_cache_enabled(block_cache);
    board
        .reset(0)
        .expect("block-execution fixture has a mapped entry");
    board
}

#[test]
fn block_level_execution_matches_per_instruction_execution_across_vblank_irqs() {
    let mut stepped = block_execution_board(false);
    let mut blocked = block_execution_board(true);
    let mut stepped_clock = Cps3ReferenceBoardClock::new();
    let mut blocked_clock = Cps3ReferenceBoardClock::new();
    let mut vblanks = 0;
    // Odd budgets end intervals mid-block; VBlank latches IRQ12 (masked by the reset SR), which
    // forces single-instruction blocks until it would be acknowledged.
    for budget in [
        1_u32, 2, 3, 7, 50_001, 333_333, 400_000, 999, 400_000, 123_457,
    ] {
        let a = stepped
            .run_reference_clocked_interval(&mut stepped_clock, budget)
            .expect("per-instruction interval runs");
        let b = blocked
            .run_reference_clocked_interval(&mut blocked_clock, budget)
            .expect("block-level interval runs");
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "budget {budget}");
        assert_eq!(
            format!("{:?}", stepped.cpu()),
            format!("{:?}", blocked.cpu())
        );
        assert_eq!(format!("{stepped_clock:?}"), format!("{blocked_clock:?}"));
        vblanks += u32::from(a.vblank_risen);
    }
    assert!(
        vblanks > 0,
        "the fixture must cross at least one VBlank edge"
    );
    let stats = blocked.sh2_block_cache_stats();
    assert!(stats.blocks > 0);
    assert_eq!(stepped.sh2_block_cache_stats().blocks, 0);
}

#[test]
fn block_level_execution_matches_with_per_instruction_ppu_timer_clock() {
    let mut stepped = block_execution_board(false);
    let mut blocked = block_execution_board(true);
    let mut stepped_clock = Cps3PpuTimerClock::new();
    let mut blocked_clock = Cps3PpuTimerClock::new();
    for budget in [5_u32, 1, 10_007, 77] {
        let a = stepped
            .run_ppu_timer_clocked_interval(&mut stepped_clock, budget)
            .unwrap();
        let b = blocked
            .run_ppu_timer_clocked_interval(&mut blocked_clock, budget)
            .unwrap();
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "budget {budget}");
        assert_eq!(
            format!("{:?}", stepped.cpu()),
            format!("{:?}", blocked.cpu())
        );
    }
}
