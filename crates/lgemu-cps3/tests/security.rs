use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_cps3::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES, CPS3_SIMM1_BASE_ADDRESS,
    CPS3_SIMM2_BASE_ADDRESS, Cps3ArchiveMember, Cps3InstalledMedia, Cps3InstalledMediaManifest,
    Cps3ProgramViews, Cps3RawDataMapping, Cps3RawDataSource, Cps3SecurityDevice, Cps3SecurityError,
    Cps3SecurityKey, Cps3SecurityProfile, Cps3SecurityRange, Cps3SecuritySimmRange,
    Cps3SecurityTransform, Cps3SimmLaneMember, Cps3SimmLocation, Cps3SimmSlot,
};

fn member(path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new("selected", path).expect("synthetic member path is explicit and safe")
}

fn location(slot: u8, lane: u8) -> Cps3SimmLocation {
    Cps3SimmLocation::new(slot, lane).expect("synthetic SIMM location is valid")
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

fn installed_media(boot: &[u8], lanes: &[(u8, u8, &[u8])]) -> Cps3InstalledMedia {
    let boot_member = member("boot.bin");
    let mut manifest_lanes = Vec::with_capacity(lanes.len());
    let mut roms = vec![resolved_rom("boot", "boot.bin", boot)];
    for (slot, lane, bytes) in lanes {
        let member_path = format!("simm{slot}.{lane}");
        manifest_lanes.push(Cps3SimmLaneMember::new(
            location(*slot, *lane),
            member(&member_path),
        ));
        roms.push(resolved_rom(&member_path, &member_path, bytes));
    }

    let manifest = Cps3InstalledMediaManifest::preinstalled(boot_member, manifest_lanes);
    let set = ResolvedArcadeSet {
        selected_set_id: "synthetic_security_fixture".to_owned(),
        board_id: "capcom_cps3".to_owned(),
        roms,
        disks: Vec::new(),
        content_identity_sha256: [0x6a; 32],
    };
    Cps3InstalledMedia::from_resolved_set(set, &manifest)
        .expect("explicit synthetic media resolves")
}

fn four_lanes(slot: u8) -> [Cps3SimmLocation; 4] {
    [
        location(slot, 0),
        location(slot, 1),
        location(slot, 2),
        location(slot, 3),
    ]
}

fn range(
    device: Cps3SecurityDevice,
    byte_len: usize,
    transform: Cps3SecurityTransform,
) -> Cps3SecurityRange {
    Cps3SecurityRange::new(device, device.base_address(), byte_len, transform)
        .expect("synthetic range uses the canonical device address")
}

fn simm_range(
    device: Cps3SecurityDevice,
    byte_len: usize,
    transform: Cps3SecurityTransform,
) -> Cps3SecuritySimmRange {
    let slot = match device {
        Cps3SecurityDevice::Simm1 => 1,
        Cps3SecurityDevice::Simm2 => 2,
        Cps3SecurityDevice::BootFlash => panic!("boot flash does not have SIMM lanes"),
    };
    Cps3SecuritySimmRange::new(range(device, byte_len, transform), four_lanes(slot))
        .expect("synthetic SIMM range has every explicit lane in hardware order")
}

fn bytes_at<F>(mut read: F, base_address: u32, byte_len: usize) -> Vec<u8>
where
    F: FnMut(u32) -> Option<u8>,
{
    (0..byte_len)
        .map(|offset| read(base_address + u32::try_from(offset).expect("small fixture offset")))
        .collect::<Option<Vec<_>>>()
        .expect("synthetic range is fully mapped")
}

#[test]
fn key_mask_is_dword_aligned_and_sensitive_to_both_key_words() {
    let key = Cps3SecurityKey::new(0x1234_5678, 0x0bad_c0de);
    assert_eq!(key.mask_for_dword(0x0600_0000), Ok(0x34ce_34ce));
    assert_ne!(
        key.mask_for_dword(0x0600_0000),
        Cps3SecurityKey::new(0x1234_5679, 0x0bad_c0de).mask_for_dword(0x0600_0000)
    );
    assert_ne!(
        key.mask_for_dword(0x0600_0000),
        Cps3SecurityKey::new(0x1234_5678, 0x0bad_c0df).mask_for_dword(0x0600_0000)
    );
    assert_eq!(
        key.mask_for_dword(2),
        Err(Cps3SecurityError::UnalignedDwordAddress { address: 2 })
    );
}

#[test]
fn explicit_profile_interleaves_lanes_preserves_raw_data_and_builds_distinct_opcode_views() {
    let boot = [0x12, 0x34, 0x56, 0x78];
    let simm1_lane0 = [0x10, 0x11];
    let simm1_lane1 = [0x20, 0x21];
    let simm1_lane2 = [0x30, 0x31];
    let simm1_lane3 = [0x40, 0x41];
    let simm2_lane0 = [0x50];
    let simm2_lane1 = [0x60];
    let simm2_lane2 = [0x70];
    let simm2_lane3 = [0x80];
    let media = installed_media(
        &boot,
        &[
            (1, 0, &simm1_lane0),
            (1, 1, &simm1_lane1),
            (1, 2, &simm1_lane2),
            (1, 3, &simm1_lane3),
            (2, 0, &simm2_lane0),
            (2, 1, &simm2_lane1),
            (2, 2, &simm2_lane2),
            (2, 3, &simm2_lane3),
        ],
    );
    let key = Cps3SecurityKey::new(0x1234_5678, 0x0bad_c0de);
    let profile = Cps3SecurityProfile::new(
        key,
        range(
            Cps3SecurityDevice::BootFlash,
            boot.len(),
            Cps3SecurityTransform::AddressMaskXor,
        ),
        simm_range(
            Cps3SecurityDevice::Simm1,
            8,
            Cps3SecurityTransform::AddressMaskXor,
        ),
        Some(simm_range(
            Cps3SecurityDevice::Simm2,
            4,
            Cps3SecurityTransform::AddressMaskXor,
        )),
    )
    .expect("synthetic profile has distinct canonical device ranges");
    let views = profile
        .prepare_program_views(media)
        .expect("all explicit lanes satisfy the profile");

    assert_eq!(
        bytes_at(
            |address| views.read_data_u8(address),
            CPS3_BOOT_FLASH_BASE_ADDRESS,
            boot.len(),
        ),
        boot
    );
    assert_eq!(
        bytes_at(
            |address| views.read_data_u8(address),
            CPS3_SIMM1_BASE_ADDRESS,
            8
        ),
        [0x10, 0x20, 0x30, 0x40, 0x11, 0x21, 0x31, 0x41]
    );
    assert_eq!(
        bytes_at(
            |address| views.read_data_u8(address),
            CPS3_SIMM2_BASE_ADDRESS,
            4
        ),
        [0x50, 0x60, 0x70, 0x80]
    );

    let raw_simm1_word = u32::from_be_bytes([0x10, 0x20, 0x30, 0x40]);
    let expected_opcode = (raw_simm1_word
        ^ key
            .mask_for_dword(CPS3_SIMM1_BASE_ADDRESS)
            .expect("canonical address is dword aligned"))
    .to_be_bytes();
    assert_eq!(
        bytes_at(
            |address| views.fetch_opcode_u8(address),
            CPS3_SIMM1_BASE_ADDRESS,
            4,
        ),
        expected_opcode
    );
    assert_eq!(
        bytes_at(
            |address| views.read_main_cpu_operand_u8(address),
            CPS3_SIMM1_BASE_ADDRESS,
            4,
        ),
        expected_opcode
    );
    assert_ne!(
        bytes_at(
            |address| views.read_data_u8(address),
            CPS3_SIMM1_BASE_ADDRESS,
            4
        ),
        bytes_at(
            |address| views.fetch_opcode_u8(address),
            CPS3_SIMM1_BASE_ADDRESS,
            4,
        )
    );
    assert_eq!(
        views.data_mappings().copied().collect::<Vec<_>>(),
        vec![
            Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, CPS3_BOOT_FLASH_BASE_ADDRESS),
            Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmSlot(Cps3SimmSlot::new(1).expect("valid slot")),
                CPS3_SIMM1_BASE_ADDRESS,
            ),
            Cps3RawDataMapping::new(
                Cps3RawDataSource::SimmSlot(Cps3SimmSlot::new(2).expect("valid slot")),
                CPS3_SIMM2_BASE_ADDRESS,
            ),
        ]
    );
    assert_eq!(views.opcode_images().len(), 3);
}

#[test]
fn incomplete_or_mismatched_explicit_simm_lanes_fail_closed() {
    let profile = Cps3SecurityProfile::new(
        Cps3SecurityKey::new(1, 2),
        range(
            Cps3SecurityDevice::BootFlash,
            4,
            Cps3SecurityTransform::AddressMaskXor,
        ),
        simm_range(
            Cps3SecurityDevice::Simm1,
            4,
            Cps3SecurityTransform::AddressMaskXor,
        ),
        None,
    )
    .expect("synthetic profile is valid");
    let missing_lane = profile
        .prepare_program_views(installed_media(
            &[0, 0, 0, 0],
            &[(1, 0, &[0]), (1, 1, &[0]), (1, 2, &[0])],
        ))
        .expect_err("SIMM 1 lane 3 is required by the explicit profile");
    assert_eq!(
        missing_lane,
        Cps3SecurityError::MissingSimmLane {
            device: Cps3SecurityDevice::Simm1,
            location: location(1, 3),
        }
    );

    let mismatched_lane = profile
        .prepare_program_views(installed_media(
            &[0, 0, 0, 0],
            &[(1, 0, &[0]), (1, 1, &[0, 0]), (1, 2, &[0]), (1, 3, &[0])],
        ))
        .expect_err("all four lanes must have the same physical byte length");
    assert_eq!(
        mismatched_lane,
        Cps3SecurityError::SimmLaneLengthMismatch {
            device: Cps3SecurityDevice::Simm1,
            expected_location: location(1, 0),
            expected_byte_len: 1,
            location: location(1, 1),
            byte_len: 2,
        }
    );
}

#[test]
fn invalid_range_and_lane_declarations_are_rejected_before_media_preparation() {
    assert_eq!(
        Cps3SecurityRange::new(
            Cps3SecurityDevice::Simm1,
            CPS3_SIMM1_BASE_ADDRESS + 4,
            4,
            Cps3SecurityTransform::AddressMaskXor,
        ),
        Err(Cps3SecurityError::NonCanonicalDeviceBase {
            device: Cps3SecurityDevice::Simm1,
            base_address: CPS3_SIMM1_BASE_ADDRESS + 4,
            expected_base_address: CPS3_SIMM1_BASE_ADDRESS,
        })
    );
    assert_eq!(
        Cps3SecurityRange::new(
            Cps3SecurityDevice::BootFlash,
            CPS3_BOOT_FLASH_BASE_ADDRESS,
            2,
            Cps3SecurityTransform::AddressMaskXor,
        ),
        Err(Cps3SecurityError::NonDwordDeviceRange {
            device: Cps3SecurityDevice::BootFlash,
            byte_len: 2,
        })
    );
    assert_eq!(
        Cps3SecurityRange::new(
            Cps3SecurityDevice::BootFlash,
            CPS3_BOOT_FLASH_BASE_ADDRESS,
            CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES + 4,
            Cps3SecurityTransform::AddressMaskXor,
        ),
        Err(Cps3SecurityError::BootFlashRangeExceedsPhysicalAperture {
            byte_len: CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES + 4,
            physical_aperture_bytes: CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES,
        })
    );

    let invalid_lanes = [
        location(1, 1),
        location(1, 0),
        location(1, 2),
        location(1, 3),
    ];
    assert_eq!(
        Cps3SecuritySimmRange::new(
            range(
                Cps3SecurityDevice::Simm1,
                4,
                Cps3SecurityTransform::AddressMaskXor,
            ),
            invalid_lanes,
        ),
        Err(Cps3SecurityError::InvalidSimmLaneSelection {
            device: Cps3SecurityDevice::Simm1,
            location: location(1, 1),
            expected_slot: 1,
            expected_lane: 0,
        })
    );
}

#[test]
fn raw_transform_is_explicit_and_does_not_alias_data_and_opcode_views() {
    let boot = [0xaa, 0xbb, 0xcc, 0xdd];
    let media = installed_media(
        &boot,
        &[(1, 0, &[1]), (1, 1, &[2]), (1, 2, &[3]), (1, 3, &[4])],
    );
    let profile = Cps3SecurityProfile::new(
        Cps3SecurityKey::new(0xffff_ffff, 0xffff_ffff),
        range(Cps3SecurityDevice::BootFlash, 4, Cps3SecurityTransform::Raw),
        simm_range(Cps3SecurityDevice::Simm1, 4, Cps3SecurityTransform::Raw),
        None,
    )
    .expect("raw treatment remains caller-selected and typed");
    let views: Cps3ProgramViews = profile
        .prepare_program_views(media)
        .expect("raw treatment still requires exact physical lane mapping");

    assert_eq!(
        bytes_at(
            |address| views.read_data_u8(address),
            CPS3_BOOT_FLASH_BASE_ADDRESS,
            4,
        ),
        bytes_at(
            |address| views.fetch_opcode_u8(address),
            CPS3_BOOT_FLASH_BASE_ADDRESS,
            4,
        )
    );
    assert_eq!(
        bytes_at(
            |address| views.read_data_u8(address),
            CPS3_SIMM1_BASE_ADDRESS,
            4
        ),
        [1, 2, 3, 4]
    );
    assert_eq!(
        bytes_at(
            |address| views.read_main_cpu_operand_u8(address),
            CPS3_SIMM1_BASE_ADDRESS,
            4,
        ),
        [1, 2, 3, 4]
    );
}
