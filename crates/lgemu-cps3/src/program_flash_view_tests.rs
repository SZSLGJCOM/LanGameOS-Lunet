use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_sh2::{Sh2Bus, Sh2Endianness};

use crate::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN, CPS3_SH7604_DMAC_CHCR0_ADDRESS,
    CPS3_SH7604_DMAC_DAR0_ADDRESS, CPS3_SH7604_DMAC_DMAOR_ADDRESS, CPS3_SH7604_DMAC_SAR0_ADDRESS,
    CPS3_SH7604_DMAC_TCR0_ADDRESS, CPS3_SIMM1_BASE_ADDRESS, Cps3ArchiveMember, Cps3BusError,
    Cps3DmacTransferBoundary, Cps3InstalledMedia, Cps3InstalledMediaManifest, Cps3MainCpuBus,
    Cps3SecurityDevice, Cps3SecurityKey, Cps3SecurityProfile, Cps3SecurityRange,
    Cps3SecuritySimmRange, Cps3SecurityTransform, Cps3SimmLaneMember, Cps3SimmLocation,
    Cps3WritableRam,
};

const TEST_RAM_BASE_ADDRESS: u32 = 0x0200_0000;
const DMA_LONGWORD_INCREMENT_CHANNEL_CONTROL: u32 = 0x0000_5801;

fn member(path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new("synthetic_flash_views", path)
        .expect("synthetic member path is explicit and safe")
}

fn location(lane: u8) -> Cps3SimmLocation {
    Cps3SimmLocation::new(1, lane).expect("a synthetic program-SIMM lane is valid")
}

fn resolved_rom(id: &str, path: &str, bytes: Vec<u8>) -> ResolvedRom {
    ResolvedRom {
        id: id.to_owned(),
        bytes,
        sha256: "synthetic-flash-view-digest".to_owned(),
        crc32: 0,
        source_archive_id: "synthetic_flash_views".to_owned(),
        source_member_path: path.to_owned(),
    }
}

fn program_flash_media() -> Cps3InstalledMedia {
    let boot = member("boot.bin");
    let mut lanes = Vec::with_capacity(4);
    let mut roms = vec![resolved_rom("boot", "boot.bin", vec![0, 0, 0, 0])];
    for lane in 0..4_u8 {
        let path = format!("simm1.{lane}");
        lanes.push(Cps3SimmLaneMember::new(location(lane), member(&path)));
        roms.push(resolved_rom(
            &path,
            &path,
            vec![u8::MAX; CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN],
        ));
    }
    let manifest = Cps3InstalledMediaManifest::preinstalled(boot, lanes);
    let set = ResolvedArcadeSet {
        selected_set_id: "synthetic_program_flash_views".to_owned(),
        board_id: "capcom_cps3".to_owned(),
        roms,
        disks: Vec::new(),
        content_identity_sha256: [0x73; 32],
    };
    Cps3InstalledMedia::from_resolved_set(set, &manifest)
        .expect("complete synthetic program-SIMM media resolves")
}

fn profile(key: Cps3SecurityKey) -> Cps3SecurityProfile {
    profile_with_transform(key, Cps3SecurityTransform::AddressMaskXor)
}

fn profile_with_transform(
    key: Cps3SecurityKey,
    simm_transform: Cps3SecurityTransform,
) -> Cps3SecurityProfile {
    let boot = Cps3SecurityRange::new(
        Cps3SecurityDevice::BootFlash,
        CPS3_BOOT_FLASH_BASE_ADDRESS,
        4,
        Cps3SecurityTransform::Raw,
    )
    .expect("synthetic boot range is canonical");
    let simm = Cps3SecurityRange::new(
        Cps3SecurityDevice::Simm1,
        CPS3_SIMM1_BASE_ADDRESS,
        CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN * 4,
        simm_transform,
    )
    .expect("complete four-lane program SIMM is canonical");
    let simm =
        Cps3SecuritySimmRange::new(simm, [location(0), location(1), location(2), location(3)])
            .expect("all four physical lanes are selected in hardware order");
    Cps3SecurityProfile::new(key, boot, simm, None)
        .expect("synthetic security profile has non-overlapping devices")
}

fn lane_address(lane: u8, chip_offset: usize) -> u32 {
    CPS3_SIMM1_BASE_ADDRESS + (chip_offset as u32 * 4) + u32::from(lane)
}

fn write_lane(views: &mut crate::Cps3ProgramViews, lane: u8, chip_offset: usize, value: u8) {
    views
        .write_program_flash_transaction(lane_address(lane, chip_offset), &[value])
        .expect("the synthetic lane write is in the selected program SIMM")
}

fn flash_bus(key: Cps3SecurityKey) -> Cps3MainCpuBus {
    let views = profile(key)
        .prepare_program_flash_views(program_flash_media())
        .expect("the explicit research path attaches dynamic program flash");
    Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(TEST_RAM_BASE_ADDRESS, 16)
            .expect("the synthetic DMA source RAM is valid"),
    )
    .expect("the synthetic flash bus has no overlapping mappings")
}

fn arm_all_lanes_for_program(bus: &mut Cps3MainCpuBus) {
    for (command_offset, command) in [
        (0x555, 0xaaaa_aaaa),
        (0x2aa, 0x5555_5555),
        (0x555, 0xa0a0_a0a0),
    ] {
        assert_eq!(
            bus.write_u32(lane_address(0, command_offset), command, Sh2Endianness::Big,),
            Ok(true)
        );
    }
}

fn program_all_lanes(bus: &mut Cps3MainCpuBus, chip_offset: usize, value: u32) {
    arm_all_lanes_for_program(bus);
    assert_eq!(
        bus.write_u32(lane_address(0, chip_offset), value, Sh2Endianness::Big),
        Ok(true)
    );
}

fn configure_dmac_longword(
    bus: &mut Cps3MainCpuBus,
    source_address: u32,
    destination_address: u32,
) {
    bus.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0)
        .expect("DMA master enable can be cleared before reconfiguration");
    for (register, value) in [
        (CPS3_SH7604_DMAC_SAR0_ADDRESS, source_address),
        (CPS3_SH7604_DMAC_DAR0_ADDRESS, destination_address),
        (CPS3_SH7604_DMAC_TCR0_ADDRESS, 1),
        (
            CPS3_SH7604_DMAC_CHCR0_ADDRESS,
            DMA_LONGWORD_INCREMENT_CHANNEL_CONTROL,
        ),
    ] {
        assert_eq!(bus.write_u32(register, value, Sh2Endianness::Big), Ok(true));
    }
}

#[test]
fn flash_backed_program_views_keep_raw_operand_and_fetch_coherent() {
    let key = Cps3SecurityKey::new(0x1234_5678, 0x0bad_c0de);
    let mut views = profile(key)
        .prepare_program_flash_views(program_flash_media())
        .expect("the explicit research path attaches dynamic program flash");
    let target_offset = 0x0120;
    let target = lane_address(0, target_offset);

    write_lane(&mut views, 0, 0x555, 0xaa);
    write_lane(&mut views, 0, 0x2aa, 0x55);
    write_lane(&mut views, 0, 0x555, 0xa0);
    write_lane(&mut views, 0, target_offset, 0x30);

    assert_eq!(views.read_data_u8(target), Some(0x30));
    let dword_address = target & !3;
    let expected = (u32::from_be_bytes([0x30, 0xff, 0xff, 0xff])
        ^ key
            .mask_for_dword(dword_address)
            .expect("program-SIMM dword is aligned"))
    .to_be_bytes();
    assert_eq!(views.fetch_opcode_u8(target), Some(expected[0]));
    assert_eq!(views.read_main_cpu_operand_u8(target), Some(expected[0]));
    assert_ne!(views.read_data_u8(target), views.fetch_opcode_u8(target));
    assert_eq!(views.opcode_images().len(), 1);
}

#[test]
fn cpu_and_dmac_use_atomic_program_flash_transactions() {
    let key = Cps3SecurityKey::new(0x1234_5678, 0x0bad_c0de);
    let mut bus = flash_bus(key);
    let target_offset = 0x0120;
    let target = lane_address(0, target_offset);

    program_all_lanes(&mut bus, target_offset, 0x3010_2040);
    assert_eq!(
        [
            bus.program_views().read_data_u8(target),
            bus.program_views().read_data_u8(target + 1),
            bus.program_views().read_data_u8(target + 2),
            bus.program_views().read_data_u8(target + 3),
        ],
        [Some(0x30), Some(0x10), Some(0x20), Some(0x40)]
    );

    arm_all_lanes_for_program(&mut bus);
    assert!(matches!(
        bus.write_u32(target, u32::MAX, Sh2Endianness::Big),
        Err(Cps3BusError::ProgramFlashWriteRejected {
            address,
            byte_len: 4,
        }) if address == target
    ));
    assert_eq!(
        [
            bus.program_views().read_data_u8(target),
            bus.program_views().read_data_u8(target + 1),
            bus.program_views().read_data_u8(target + 2),
            bus.program_views().read_data_u8(target + 3),
        ],
        [Some(0x30), Some(0x10), Some(0x20), Some(0x40)],
        "a failed CPU longword leaves every selected flash lane unchanged"
    );

    for (offset, value) in [0_u32, 1, 2, 3].into_iter().zip([0x08, 0x04, 0x02, 0x01]) {
        bus.write_u8(TEST_RAM_BASE_ADDRESS + offset, value)
            .expect("DMA source RAM accepts the synthetic longword");
    }
    arm_all_lanes_for_program(&mut bus);
    configure_dmac_longword(&mut bus, TEST_RAM_BASE_ADDRESS, target + 4);
    assert_eq!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        [
            bus.program_views().read_data_u8(target + 4),
            bus.program_views().read_data_u8(target + 5),
            bus.program_views().read_data_u8(target + 6),
            bus.program_views().read_data_u8(target + 7),
        ],
        [Some(0x08), Some(0x04), Some(0x02), Some(0x01)]
    );

    for (offset, value) in [0_u32, 1, 2, 3].into_iter().zip([u8::MAX, 0, 0, 0]) {
        bus.write_u8(TEST_RAM_BASE_ADDRESS + offset, value)
            .expect("DMA source RAM accepts a rejected longword");
    }
    arm_all_lanes_for_program(&mut bus);
    configure_dmac_longword(&mut bus, TEST_RAM_BASE_ADDRESS, target);
    assert!(matches!(
        bus.write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, 1, Sh2Endianness::Big),
        Err(Cps3BusError::DmacTransferUnsupported {
            boundary: Cps3DmacTransferBoundary::ProgramFlashWriteRejected {
                address,
                byte_len: 4,
            },
            ..
        }) if address == target
    ));
    assert_eq!(
        [
            bus.program_views().read_data_u8(target),
            bus.program_views().read_data_u8(target + 1),
            bus.program_views().read_data_u8(target + 2),
            bus.program_views().read_data_u8(target + 3),
        ],
        [Some(0x30), Some(0x10), Some(0x20), Some(0x40)],
        "a failed DMAC longword leaves every selected flash lane unchanged"
    );
}

#[test]
fn opcodes_only_transform_masks_fetches_but_not_operand_reads() {
    let key = Cps3SecurityKey::new(0, 0);
    let views = profile_with_transform(key, Cps3SecurityTransform::AddressMaskXorOpcodesOnly)
        .prepare_program_flash_views(program_flash_media())
        .expect("the explicit research path attaches dynamic program flash");
    let mut bus = Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(TEST_RAM_BASE_ADDRESS, 16)
            .expect("the synthetic DMA source RAM is valid"),
    )
    .expect("the synthetic flash bus has no overlapping mappings");
    let address = CPS3_SIMM1_BASE_ADDRESS + 0x7f_ffe0;
    let mask = key
        .mask_for_dword(address)
        .expect("the aligned probe address is valid");
    assert_ne!(mask, 0, "Second Impact's zero key still masks opcodes");

    assert_eq!(
        bus.read_u32(address, Sh2Endianness::Big),
        Ok(Some(u32::MAX)),
        "operand reads must see the raw device bytes"
    );
    assert_eq!(
        bus.read_u8(address + 1),
        Ok(u8::MAX),
        "byte operand reads must see the raw device bytes"
    );
    assert_eq!(
        bus.fetch_u16(address, Sh2Endianness::Big),
        Ok(Some(((u32::MAX ^ mask) >> 16) as u16)),
        "instruction fetches must stay masked"
    );
}

#[test]
fn sh2_block_cache_epoch_advances_on_flash_commands_and_cache_control_writes() {
    let mut bus = flash_bus(Cps3SecurityKey::new(0, 0));
    assert!(bus.code_cacheable(CPS3_SIMM1_BASE_ADDRESS));
    assert!(
        bus.code_cacheable(CPS3_SIMM1_BASE_ADDRESS | 0x2000_0000),
        "cache-through alias"
    );
    assert!(
        !bus.code_cacheable(CPS3_SIMM1_BASE_ADDRESS + 1),
        "odd PCs are never cached"
    );
    assert!(
        !bus.code_cacheable(TEST_RAM_BASE_ADDRESS),
        "work RAM fetches are not cached"
    );
    let start = bus
        .code_cache_epoch()
        .expect("explicit CPS-3 bus enables the block cache");
    let _ = bus.fetch_u16(CPS3_SIMM1_BASE_ADDRESS, Sh2Endianness::Big);
    assert_eq!(
        bus.code_cache_epoch(),
        Some(start),
        "fetches never advance the epoch"
    );
    arm_all_lanes_for_program(&mut bus);
    let after_flash = bus.code_cache_epoch().unwrap();
    assert_ne!(
        after_flash, start,
        "flash command writes must invalidate cached code"
    );
    bus.write_u8(0xffff_fe92, 0x10)
        .expect("CCR byte write is mapped");
    assert_ne!(
        bus.code_cache_epoch().unwrap(),
        after_flash,
        "CCR writes must invalidate"
    );
}
