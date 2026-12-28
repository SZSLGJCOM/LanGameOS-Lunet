use arcade_set_media::{
    ARCADE_SET_MANIFEST_SCHEMA, ArcadeSetManifest, ResolvedArcadeSet, ResolvedRom, RomMemberSource,
    RomRequirement, SetArchiveRole, SetArchiveSpec,
};
use lgemu_arcade_contract::ArcadeBoardAdmission;
use sha2::{Digest, Sha256};

use crate::{
    NEOGEO_MVS_RESEARCH_PLATFORM_ID, NeoGeoMvsCartridgeError, NeoGeoMvsCartridgeManifest,
    NeoGeoMvsCartridgeRegion, NeoGeoMvsCartridgeRegionPlan, NeoGeoMvsLoadByteOrder,
    NeoGeoMvsLoadTransform, NeoGeoMvsRegionLoad, NeoGeoMvsRegionLoadSource,
    product_board_descriptor,
};

#[test]
fn mvs_product_board_id_matches_platform_contract() {
    assert_eq!(
        product_board_descriptor().admission,
        ArcadeBoardAdmission::RuntimeRegistered
    );
    assert_eq!(product_board_descriptor().id.as_str(), "snk_neogeo_mvs");
    assert_eq!(NEOGEO_MVS_RESEARCH_PLATFORM_ID, "snk_neogeo_mvs");
}

#[test]
fn assembles_word_swapped_program_and_two_lane_sprites() {
    let (manifest, resolved) = simple_fixture();

    let cartridge = manifest.assemble_resolved_set(resolved).unwrap();

    assert_eq!(
        cartridge.region_bytes(NeoGeoMvsCartridgeRegion::MainProgram),
        Some(&[0x11, 0x10, 0x21, 0x20][..])
    );
    assert_eq!(
        cartridge.region_bytes(NeoGeoMvsCartridgeRegion::Sprites),
        Some(&[0x81, 0x91, 0x82, 0x92][..])
    );
    assert_eq!(
        cartridge.region_bytes(NeoGeoMvsCartridgeRegion::FixedLayer),
        Some(&[0x31, 0x32][..])
    );
    assert_ne!(
        cartridge.source_content_identity_sha256(),
        cartridge.cartridge_identity_sha256()
    );
}

#[test]
fn supports_four_lane_sprites_and_32_bit_word_swapped_programs() {
    let roles = [
        ("p1", &[0x10, 0x11, 0x12, 0x13][..]),
        ("p2", &[0x20, 0x21, 0x22, 0x23][..]),
        ("s1", &[0x31, 0x32][..]),
        ("m1", &[0x41, 0x42][..]),
        ("va", &[0x51, 0x52][..]),
        ("c1", &[0x61, 0x62][..]),
        ("c2", &[0x71, 0x72][..]),
        ("c3", &[0x81, 0x82][..]),
        ("c4", &[0x91, 0x92][..]),
    ];
    let regions = required_regions(
        vec![
            interleave("p1", 0, 4, 2, 4, NeoGeoMvsLoadByteOrder::Swap16),
            interleave("p2", 2, 4, 2, 4, NeoGeoMvsLoadByteOrder::Swap16),
        ],
        8,
        vec![
            interleave("c1", 0, 2, 1, 4, NeoGeoMvsLoadByteOrder::Native),
            interleave("c2", 2, 2, 1, 4, NeoGeoMvsLoadByteOrder::Native),
            interleave("c3", 1, 2, 1, 4, NeoGeoMvsLoadByteOrder::Native),
            interleave("c4", 3, 2, 1, 4, NeoGeoMvsLoadByteOrder::Native),
        ],
        8,
        vec![direct("m1", 0, 2)],
        2,
    );
    let (manifest, resolved) = fixture(&roles, regions);

    let cartridge = manifest.assemble_resolved_set(resolved).unwrap();

    assert_eq!(
        cartridge.region_bytes(NeoGeoMvsCartridgeRegion::MainProgram),
        Some(&[0x11, 0x10, 0x21, 0x20, 0x13, 0x12, 0x23, 0x22][..])
    );
    assert_eq!(
        cartridge.region_bytes(NeoGeoMvsCartridgeRegion::Sprites),
        Some(&[0x61, 0x81, 0x71, 0x91, 0x62, 0x82, 0x72, 0x92][..])
    );
}

#[test]
fn supports_explicit_fill_and_ordered_region_self_copy() {
    let roles = [
        ("p1", &[0x10, 0x11, 0x12, 0x13][..]),
        ("s1", &[0x31, 0x32][..]),
        ("m1", &[0x41, 0x42][..]),
        ("va", &[0x51, 0x52][..]),
        ("c1", &[0x61, 0x62][..]),
        ("c2", &[0x71, 0x72][..]),
    ];
    let regions = required_regions(
        vec![
            word_swap("p1", 0, 4),
            NeoGeoMvsRegionLoad {
                source: NeoGeoMvsRegionLoadSource::Fill { value: 0xff },
                source_offset: 0,
                destination_offset: 4,
                length: 1,
                transform: NeoGeoMvsLoadTransform::Direct,
            },
        ],
        5,
        vec![
            interleave("c1", 0, 2, 1, 2, NeoGeoMvsLoadByteOrder::Native),
            interleave("c2", 1, 2, 1, 2, NeoGeoMvsLoadByteOrder::Native),
        ],
        4,
        vec![
            direct("m1", 0, 2),
            NeoGeoMvsRegionLoad {
                source: NeoGeoMvsRegionLoadSource::Region {
                    region: NeoGeoMvsCartridgeRegion::AudioProgram,
                },
                source_offset: 0,
                destination_offset: 2,
                length: 2,
                transform: NeoGeoMvsLoadTransform::Direct,
            },
        ],
        4,
    );
    let (manifest, resolved) = fixture(&roles, regions);

    let cartridge = manifest.assemble_resolved_set(resolved).unwrap();

    assert_eq!(
        cartridge.region_bytes(NeoGeoMvsCartridgeRegion::MainProgram),
        Some(&[0x11, 0x10, 0x13, 0x12, 0xff][..])
    );
    assert_eq!(
        cartridge.region_bytes(NeoGeoMvsCartridgeRegion::AudioProgram),
        Some(&[0x41, 0x42, 0x41, 0x42][..])
    );
}

#[test]
fn rejects_unfilled_region_gaps_before_a_cartridge_is_published() {
    let (mut manifest, resolved) = simple_fixture();
    manifest
        .regions
        .iter_mut()
        .find(|plan| plan.region == NeoGeoMvsCartridgeRegion::MainProgram)
        .unwrap()
        .size = 5;
    manifest.validate().unwrap();

    let error = manifest.assemble_resolved_set(resolved).unwrap_err();

    assert_eq!(
        error,
        NeoGeoMvsCartridgeError::RegionIncomplete {
            region: NeoGeoMvsCartridgeRegion::MainProgram,
            first_missing_offset: 4,
        }
    );
}

#[test]
fn rejects_uninitialized_self_region_copies() {
    let (mut manifest, resolved) = simple_fixture();
    let audio = manifest
        .regions
        .iter_mut()
        .find(|plan| plan.region == NeoGeoMvsCartridgeRegion::AudioProgram)
        .unwrap();
    audio.loads = vec![
        NeoGeoMvsRegionLoad {
            source: NeoGeoMvsRegionLoadSource::Region {
                region: NeoGeoMvsCartridgeRegion::AudioProgram,
            },
            source_offset: 0,
            destination_offset: 0,
            length: 2,
            transform: NeoGeoMvsLoadTransform::Direct,
        },
        direct("m1", 2, 2),
    ];
    audio.size = 4;
    manifest.validate().unwrap();

    let error = manifest.assemble_resolved_set(resolved).unwrap_err();

    assert_eq!(
        error,
        NeoGeoMvsCartridgeError::SourceRegionUninitialized {
            region: NeoGeoMvsCartridgeRegion::AudioProgram,
            source_region: NeoGeoMvsCartridgeRegion::AudioProgram,
            offset: 0,
        }
    );
}

#[test]
fn rejects_unmapped_resolved_roles_and_wrong_board_identity() {
    let (mut manifest, _) = simple_fixture();
    manifest
        .set_manifest
        .roms
        .push(rom_requirement("unused", &[0xa5]));
    let error = manifest.validate().unwrap_err();
    assert!(error.to_string().contains("never maps ROM role 'unused'"));

    let (manifest, mut resolved) = simple_fixture();
    resolved.board_id = "another_board".to_owned();
    let error = manifest.assemble_resolved_set(resolved).unwrap_err();
    assert_eq!(
        error,
        NeoGeoMvsCartridgeError::ResolvedBoardMismatch {
            expected: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
            actual: "another_board".to_owned(),
        }
    );
}

#[test]
fn cancellation_drops_partial_cartridge_assembly() {
    let (manifest, resolved) = simple_fixture();

    let error = manifest
        .assemble_resolved_set_with_control(resolved, || true)
        .unwrap_err();

    assert_eq!(error, NeoGeoMvsCartridgeError::AssemblyCancelled);
}

fn simple_fixture() -> (NeoGeoMvsCartridgeManifest, ResolvedArcadeSet) {
    let roles = [
        ("p1", &[0x10, 0x11, 0x20, 0x21][..]),
        ("s1", &[0x31, 0x32][..]),
        ("m1", &[0x41, 0x42][..]),
        ("va", &[0x51, 0x52][..]),
        ("c1", &[0x81, 0x82][..]),
        ("c2", &[0x91, 0x92][..]),
    ];
    fixture(
        &roles,
        required_regions(
            vec![word_swap("p1", 0, 4)],
            4,
            vec![
                interleave("c1", 0, 2, 1, 2, NeoGeoMvsLoadByteOrder::Native),
                interleave("c2", 1, 2, 1, 2, NeoGeoMvsLoadByteOrder::Native),
            ],
            4,
            vec![direct("m1", 0, 2)],
            2,
        ),
    )
}

fn required_regions(
    main_loads: Vec<NeoGeoMvsRegionLoad>,
    main_size: u64,
    sprite_loads: Vec<NeoGeoMvsRegionLoad>,
    sprite_size: u64,
    audio_loads: Vec<NeoGeoMvsRegionLoad>,
    audio_size: u64,
) -> Vec<NeoGeoMvsCartridgeRegionPlan> {
    vec![
        plan(NeoGeoMvsCartridgeRegion::MainProgram, main_size, main_loads),
        plan(
            NeoGeoMvsCartridgeRegion::FixedLayer,
            2,
            vec![direct("s1", 0, 2)],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::AudioProgram,
            audio_size,
            audio_loads,
        ),
        plan(
            NeoGeoMvsCartridgeRegion::AdpcmA,
            2,
            vec![direct("va", 0, 2)],
        ),
        plan(NeoGeoMvsCartridgeRegion::Sprites, sprite_size, sprite_loads),
    ]
}

fn fixture(
    roles: &[(&str, &[u8])],
    regions: Vec<NeoGeoMvsCartridgeRegionPlan>,
) -> (NeoGeoMvsCartridgeManifest, ResolvedArcadeSet) {
    let set_manifest = ArcadeSetManifest {
        schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
        selected_set_id: "fixture".to_owned(),
        board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
        archives: vec![SetArchiveSpec {
            archive_id: "selected".to_owned(),
            file_name: "fixture.zip".to_owned(),
            role: SetArchiveRole::Selected,
        }],
        roms: roles
            .iter()
            .map(|(id, bytes)| rom_requirement(id, bytes))
            .collect(),
        disks: Vec::new(),
    };
    let manifest = NeoGeoMvsCartridgeManifest::new(set_manifest, regions).unwrap();
    let resolved = ResolvedArcadeSet {
        selected_set_id: "fixture".to_owned(),
        board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
        roms: roles
            .iter()
            .map(|(id, bytes)| ResolvedRom {
                id: (*id).to_owned(),
                bytes: bytes.to_vec(),
                sha256: "synthetic".to_owned(),
                crc32: 0,
                source_archive_id: "selected".to_owned(),
                source_member_path: format!("{id}.bin"),
            })
            .collect(),
        disks: Vec::new(),
        content_identity_sha256: [0x42; 32],
    };
    (manifest, resolved)
}

fn rom_requirement(id: &str, bytes: &[u8]) -> RomRequirement {
    RomRequirement {
        id: id.to_owned(),
        size: bytes.len() as u64,
        expected_sha1: None,
        expected_sha256: Some(
            Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        ),
        sources: vec![RomMemberSource {
            archive_id: "selected".to_owned(),
            member_path: format!("{id}.bin"),
        }],
    }
}

fn plan(
    region: NeoGeoMvsCartridgeRegion,
    size: u64,
    loads: Vec<NeoGeoMvsRegionLoad>,
) -> NeoGeoMvsCartridgeRegionPlan {
    NeoGeoMvsCartridgeRegionPlan {
        region,
        size,
        loads,
    }
}

fn direct(id: &str, destination_offset: u64, length: u64) -> NeoGeoMvsRegionLoad {
    NeoGeoMvsRegionLoad {
        source: NeoGeoMvsRegionLoadSource::RomRole { id: id.to_owned() },
        source_offset: 0,
        destination_offset,
        length,
        transform: NeoGeoMvsLoadTransform::Direct,
    }
}

fn word_swap(id: &str, destination_offset: u64, length: u64) -> NeoGeoMvsRegionLoad {
    NeoGeoMvsRegionLoad {
        source: NeoGeoMvsRegionLoadSource::RomRole { id: id.to_owned() },
        source_offset: 0,
        destination_offset,
        length,
        transform: NeoGeoMvsLoadTransform::WordSwap16,
    }
}

fn interleave(
    id: &str,
    destination_offset: u64,
    length: u64,
    unit_bytes: u8,
    stride_bytes: u8,
    byte_order: NeoGeoMvsLoadByteOrder,
) -> NeoGeoMvsRegionLoad {
    NeoGeoMvsRegionLoad {
        source: NeoGeoMvsRegionLoadSource::RomRole { id: id.to_owned() },
        source_offset: 0,
        destination_offset,
        length,
        transform: NeoGeoMvsLoadTransform::Interleave {
            unit_bytes,
            stride_bytes,
            byte_order,
        },
    }
}
