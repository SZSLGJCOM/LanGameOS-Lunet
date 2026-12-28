use lgemu_cps2::{
    Cps2ApprovedSetProfile, Cps2BoardRevision, Cps2InputCapabilities, Cps2ProgramProtection,
    Cps2RegionCoverage, Cps2RegionRange, Cps2RegionSizes, Cps2RequiredRegion, Cps2RequiredRegions,
};

fn inputs() -> Cps2InputCapabilities {
    Cps2InputCapabilities::new(2, 6, 2, true, true).unwrap()
}

fn regions() -> Cps2RequiredRegions {
    Cps2RequiredRegions::complete(Cps2RegionSizes {
        main_cpu: 4,
        graphics: 8,
        audio_cpu: 4,
        qsound_samples: 8,
    })
}

#[test]
fn approved_profile_requires_every_runtime_region() {
    let mut sizes = regions().sizes();
    sizes.graphics = 0;

    let error = Cps2ApprovedSetProfile::new(
        "qndream.world",
        1,
        "qndream",
        [0x11; 32],
        Cps2BoardRevision::new("cps2-b-93646b-6").unwrap(),
        inputs(),
        Cps2ProgramProtection::EncryptedOpcodes,
        Cps2RequiredRegions::complete(sizes),
    )
    .unwrap_err();

    assert!(error.contains("graphics size 0"), "{error}");
}

#[test]
fn profile_identity_commits_to_revision_and_inputs() {
    let base = Cps2ApprovedSetProfile::new(
        "qndream.world",
        1,
        "qndream",
        [0x11; 32],
        Cps2BoardRevision::new("cps2-b-93646b-6").unwrap(),
        inputs(),
        Cps2ProgramProtection::EncryptedOpcodes,
        regions(),
    )
    .unwrap();
    let revised = Cps2ApprovedSetProfile::new(
        "qndream.world",
        2,
        "qndream",
        [0x11; 32],
        Cps2BoardRevision::new("cps2-b-93646b-6").unwrap(),
        Cps2InputCapabilities::new(2, 4, 2, true, true).unwrap(),
        Cps2ProgramProtection::EncryptedOpcodes,
        regions(),
    )
    .unwrap();
    let content_replaced = Cps2ApprovedSetProfile::new(
        "qndream.world",
        1,
        "qndream",
        [0x22; 32],
        Cps2BoardRevision::new("cps2-b-93646b-6").unwrap(),
        inputs(),
        Cps2ProgramProtection::EncryptedOpcodes,
        regions(),
    )
    .unwrap();

    assert_eq!(base.approved_content_identity_sha256(), [0x11; 32]);
    assert_ne!(
        base.profile_identity_sha256(),
        revised.profile_identity_sha256()
    );
    assert_ne!(
        base.profile_identity_sha256(),
        content_replaced.profile_identity_sha256()
    );
}

#[test]
fn approved_profile_can_describe_the_cps2_audio_bank_address_hole() {
    let audio = Cps2RequiredRegion::exact_ranges(
        0x28_000,
        vec![
            Cps2RegionRange::new(0, 0x8_000).unwrap(),
            Cps2RegionRange::new(0x10_000, 0x18_000).unwrap(),
        ],
    );
    let required = Cps2RequiredRegions::new(
        Cps2RequiredRegion::complete(0x20_0000),
        Cps2RequiredRegion::complete(0x80_0000),
        audio,
        Cps2RequiredRegion::complete(0x40_0000),
    );

    let profile = Cps2ApprovedSetProfile::new(
        "qndream.japan",
        1,
        "qndream",
        [0x11; 32],
        Cps2BoardRevision::new("cps2-b-93646b-6").unwrap(),
        Cps2InputCapabilities::new(2, 4, 2, true, true).unwrap(),
        Cps2ProgramProtection::EncryptedOpcodes,
        required,
    )
    .unwrap();

    assert_eq!(
        profile.required_regions().audio_cpu().coverage(),
        &Cps2RegionCoverage::ExactRanges(vec![
            Cps2RegionRange::new(0, 0x8_000).unwrap(),
            Cps2RegionRange::new(0x10_000, 0x18_000).unwrap(),
        ])
    );
}
