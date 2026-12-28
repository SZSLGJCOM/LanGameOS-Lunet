use lgemu_neogeo::{
    NeoGeoMvsCartridgeRegion, kof97_research_cartridge_manifest, mslug_research_cartridge_manifest,
};
use std::path::{Path, PathBuf};

fn media_root() -> PathBuf {
    PathBuf::from(std::env::var("LANGAMEOS_NEOGEO_MEDIA_ROOT").expect(
        "LANGAMEOS_NEOGEO_MEDIA_ROOT must point at a directory holding mslug.zip / kof97.zip",
    ))
}

fn assemble_and_check(
    label: &str,
    media_root: &Path,
    manifest: lgemu_neogeo::NeoGeoMvsCartridgeManifest,
    required: &[NeoGeoMvsCartridgeRegion],
) {
    let cartridge = manifest
        .resolve_from_media_root(media_root)
        .unwrap_or_else(|error| panic!("{label} assemble failed: {error}"));
    assert_eq!(cartridge.selected_set_id(), label);
    for region in required {
        let bytes = cartridge
            .region_bytes(*region)
            .unwrap_or_else(|| panic!("{label} missing region {region:?}"));
        assert!(!bytes.is_empty(), "{label} region {region:?} empty");
    }
    let fp = cartridge.assembly_fingerprint_sha256();
    eprintln!("ok {label} fingerprint={:02x?}", &fp[..8]);
}

#[test]
#[ignore = "requires LANGAMEOS_NEOGEO_MEDIA_ROOT with legally supplied mslug.zip and kof97.zip"]
fn inbox_mslug_and_kof97_research_layouts_assemble() {
    let root = media_root();
    assemble_and_check(
        "mslug",
        &root,
        mslug_research_cartridge_manifest(),
        &[
            NeoGeoMvsCartridgeRegion::MainProgram,
            NeoGeoMvsCartridgeRegion::FixedLayer,
            NeoGeoMvsCartridgeRegion::AudioProgram,
            NeoGeoMvsCartridgeRegion::AdpcmA,
            NeoGeoMvsCartridgeRegion::Sprites,
        ],
    );
    assemble_and_check(
        "kof97",
        &root,
        kof97_research_cartridge_manifest(),
        &[
            NeoGeoMvsCartridgeRegion::MainProgram,
            NeoGeoMvsCartridgeRegion::FixedLayer,
            NeoGeoMvsCartridgeRegion::AudioProgram,
            NeoGeoMvsCartridgeRegion::AdpcmA,
            NeoGeoMvsCartridgeRegion::Sprites,
        ],
    );
}
