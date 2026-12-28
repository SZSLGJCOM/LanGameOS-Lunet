use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_cps3::{
    Cps3ArchiveMember, Cps3InstallMode, Cps3InstalledMedia, Cps3InstalledMediaError,
    Cps3InstalledMediaManifest, Cps3SimmLaneMember, Cps3SimmLocation,
};

fn member(archive_id: &str, member_path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new(archive_id, member_path).expect("test member path is explicit and safe")
}

fn resolved_rom(id: &str, archive_id: &str, member_path: &str, bytes: &[u8]) -> ResolvedRom {
    ResolvedRom {
        id: id.to_owned(),
        bytes: bytes.to_vec(),
        sha256: "test-owned-digest".to_owned(),
        crc32: 0,
        source_archive_id: archive_id.to_owned(),
        source_member_path: member_path.to_owned(),
    }
}

fn resolved_set(roms: Vec<ResolvedRom>) -> ResolvedArcadeSet {
    ResolvedArcadeSet {
        selected_set_id: "fixture".to_owned(),
        board_id: "capcom_cps3".to_owned(),
        roms,
        disks: Vec::new(),
        content_identity_sha256: [0x3c; 32],
    }
}

#[test]
fn preinstalled_media_preserves_full_nested_member_paths() {
    let boot = member("selected", "sfiii3n/boot.bin");
    let nested_lane = member("selected", "sfiii3n/simm1.0");
    let manifest = Cps3InstalledMediaManifest::preinstalled(
        boot.clone(),
        vec![
            Cps3SimmLaneMember::new(
                Cps3SimmLocation::new(1, 0).expect("valid SIMM location"),
                nested_lane.clone(),
            ),
            Cps3SimmLaneMember::new(
                Cps3SimmLocation::new(2, 0).expect("valid SIMM location"),
                member("selected", "simm2.0"),
            ),
        ],
    );
    let set = resolved_set(vec![
        resolved_rom("boot", "selected", "sfiii3n/boot.bin", &[1, 2]),
        resolved_rom("nested_lane", "selected", "sfiii3n/simm1.0", &[3, 4]),
        resolved_rom(
            "same_basename_elsewhere",
            "selected",
            "other/simm1.0",
            &[9, 9],
        ),
        resolved_rom("second_lane", "selected", "simm2.0", &[5, 6]),
    ]);

    let media = Cps3InstalledMedia::from_resolved_set(set, &manifest)
        .expect("full member paths select one unambiguous installed image");

    assert_eq!(media.mode(), Cps3InstallMode::Preinstalled);
    assert_eq!(media.content_identity_sha256(), &[0x3c; 32]);
    assert_eq!(media.boot_flash().source(), &boot);
    assert_eq!(media.boot_flash().bytes(), &[1, 2]);
    let lane = media
        .simm_lane(Cps3SimmLocation::new(1, 0).expect("valid SIMM location"))
        .expect("explicit nested lane is present");
    assert_eq!(lane.source(), &nested_lane);
    assert_eq!(lane.source().member_path(), "sfiii3n/simm1.0");
    assert_eq!(lane.bytes(), &[3, 4]);

    let member_debug = format!("{:?}", media.boot_flash());
    assert!(member_debug.contains("<redacted>"));
    assert!(!member_debug.contains("test-owned-digest"));
    assert!(!member_debug.contains("[1, 2]"));

    let media_debug = format!("{media:?}");
    assert!(media_debug.contains("<redacted>"));
    assert!(!media_debug.contains("test-owned-digest"));
    assert!(!media_debug.contains("[1, 2]"));
    assert!(!media_debug.contains("[3, 4]"));
}

#[test]
fn ambiguous_full_member_reference_fails_closed() {
    let boot = member("selected", "sfiii3n/boot.bin");
    let lane_source = member("selected", "sfiii3n/simm1.0");
    let location = Cps3SimmLocation::new(1, 0).expect("valid SIMM location");
    let manifest = Cps3InstalledMediaManifest::preinstalled(
        boot.clone(),
        vec![Cps3SimmLaneMember::new(location, lane_source.clone())],
    );
    let set = resolved_set(vec![
        resolved_rom("boot", "selected", "sfiii3n/boot.bin", &[1]),
        resolved_rom("first_alias", "selected", "sfiii3n/simm1.0", &[2]),
        resolved_rom("second_alias", "selected", "sfiii3n/simm1.0", &[3]),
    ]);

    assert_eq!(
        Cps3InstalledMedia::from_resolved_set(set, &manifest),
        Err(Cps3InstalledMediaError::AmbiguousSimmMember {
            location,
            source: lane_source,
            matches: 2,
        })
    );
}
