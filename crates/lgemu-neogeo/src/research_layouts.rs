//! Research-only Neo Geo MVS cartridge layouts for high-value inbox sets.
//!
//! These profiles are explicit ArcadeSetManifest + NeoGeoMvsCartridgeManifest
//! contracts. They do not discover layouts from ZIP names, do not admit sets into
//! the Arcade product catalog, and do not include motherboard BIOS/SM1/SFIX media.

use arcade_set_media::{
    ARCADE_SET_MANIFEST_SCHEMA, ArcadeSetManifest, RomMemberSource, RomRequirement, SetArchiveRole,
    SetArchiveSpec,
};

use crate::{
    NEOGEO_MVS_RESEARCH_PLATFORM_ID, NeoGeoMvsCartridgeManifest, NeoGeoMvsCartridgeRegion,
    NeoGeoMvsCartridgeRegionPlan, NeoGeoMvsLoadByteOrder, NeoGeoMvsLoadTransform,
    NeoGeoMvsRegionLoad, NeoGeoMvsRegionLoadSource,
};

pub const NEOGEO_MSLUG_RESEARCH_SET_ID: &str = "mslug";
pub const NEOGEO_MSLUG_RESEARCH_ARCHIVE_FILE_NAME: &str = "mslug.zip";
pub const NEOGEO_KOF97_RESEARCH_SET_ID: &str = "kof97";
pub const NEOGEO_KOF97_RESEARCH_ARCHIVE_FILE_NAME: &str = "kof97.zip";

const SELECTED_ARCHIVE_ID: &str = "selected";

/// Metal Slug (MVS, set mslug) research cartridge contract.
///
/// Program ROM follows MAME's banked ROM_CONTINUE layout: the first 1 MiB of
/// 201-p1.p1 lands at 0x100000, the second 1 MiB at 0x000000, both word-swapped.
pub fn mslug_research_cartridge_manifest() -> NeoGeoMvsCartridgeManifest {
    NeoGeoMvsCartridgeManifest::new(mslug_set_manifest(), mslug_region_plans())
        .expect("mslug research cartridge layout must validate")
}

/// The King of Fighters '97 (MVS, set kof97) research cartridge contract.
pub fn kof97_research_cartridge_manifest() -> NeoGeoMvsCartridgeManifest {
    NeoGeoMvsCartridgeManifest::new(kof97_set_manifest(), kof97_region_plans())
        .expect("kof97 research cartridge layout must validate")
}

fn mslug_set_manifest() -> ArcadeSetManifest {
    ArcadeSetManifest {
        schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
        selected_set_id: NEOGEO_MSLUG_RESEARCH_SET_ID.to_owned(),
        board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
        archives: vec![SetArchiveSpec {
            archive_id: SELECTED_ARCHIVE_ID.to_owned(),
            file_name: NEOGEO_MSLUG_RESEARCH_ARCHIVE_FILE_NAME.to_owned(),
            role: SetArchiveRole::Selected,
        }],
        roms: vec![
            rom_role(
                "p1",
                0x0020_0000,
                "b888993dbb7e9f0a28a01d7d2e1da00ef9cf6f38",
                "201-p1.p1",
            ),
            rom_role(
                "s1",
                0x0002_0000,
                "550b53628daec9f1e1e11a398854092d90f9505a",
                "201-s1.s1",
            ),
            rom_role(
                "m1",
                0x0002_0000,
                "fd75bd15aed30266a8b3775f276f997af57d1c06",
                "201-m1.m1",
            ),
            rom_role(
                "v1",
                0x0040_0000,
                "cd076928468ad6bcc5f19f88cb843ecb5e660681",
                "201-v1.v1",
            ),
            rom_role(
                "v2",
                0x0040_0000,
                "5f79ea9286d22ed208128f9c31ca75552ce08b57",
                "201-v2.v2",
            ),
            rom_role(
                "c1",
                0x0040_0000,
                "7b045d1a48980cb1a140699011cb1a3d4acdc4d1",
                "201-c1.c1",
            ),
            rom_role(
                "c2",
                0x0040_0000,
                "cb7254b885989223bba597b8ff0972dfa5957816",
                "201-c2.c2",
            ),
            rom_role(
                "c3",
                0x0040_0000,
                "0a7a27d603d1bb2520b5570ebf5b34a106e255a6",
                "201-c3.c3",
            ),
            rom_role(
                "c4",
                0x0040_0000,
                "4e94fda8ee63abf0f92afe08060a488546e5c280",
                "201-c4.c4",
            ),
        ],
        disks: Vec::new(),
    }
}

fn kof97_set_manifest() -> ArcadeSetManifest {
    ArcadeSetManifest {
        schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
        selected_set_id: NEOGEO_KOF97_RESEARCH_SET_ID.to_owned(),
        board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
        archives: vec![SetArchiveSpec {
            archive_id: SELECTED_ARCHIVE_ID.to_owned(),
            file_name: NEOGEO_KOF97_RESEARCH_ARCHIVE_FILE_NAME.to_owned(),
            role: SetArchiveRole::Selected,
        }],
        roms: vec![
            rom_role(
                "p1",
                0x0010_0000,
                "8bc42be872fd497eb198ca13bf004852b88eb1dc",
                "232-p1.p1",
            ),
            rom_role(
                "p2",
                0x0040_0000,
                "9744620a70513490aaf9c5eda33e5ec31222be19",
                "232-p2.sp2",
            ),
            rom_role(
                "s1",
                0x0002_0000,
                "18d8e7feb51ea88816f1c786932a53655b0de6a0",
                "232-s1.s1",
            ),
            rom_role(
                "m1",
                0x0002_0000,
                "ed77cbae2b208d1177a9f5f6e8cd57070e90b65b",
                "232-m1.m1",
            ),
            rom_role(
                "v1",
                0x0040_0000,
                "ebdbc977332e6d93e266755000b43857e0082965",
                "232-v1.v1",
            ),
            rom_role(
                "v2",
                0x0040_0000,
                "98d283e2bcc9291a53f52afd35ef76dfb0828432",
                "232-v2.v2",
            ),
            rom_role(
                "v3",
                0x0040_0000,
                "54e77c4e9e6b89458e59824e478ddc33a9c72655",
                "232-v3.v3",
            ),
            rom_role(
                "c1",
                0x0080_0000,
                "e8b63bbc814de171fd18c5864a7fc639970c1ecf",
                "232-c1.c1",
            ),
            rom_role(
                "c2",
                0x0080_0000,
                "fdb2b9326362e27b1c7a5beb977e0bc537488186",
                "232-c2.c2",
            ),
            rom_role(
                "c3",
                0x0080_0000,
                "14d3124a08ded59f86932c6b28e1a4e48c564ccd",
                "232-c3.c3",
            ),
            rom_role(
                "c4",
                0x0080_0000,
                "f769c1bd1b019521111ff3f0d22c63cb1f2640ef",
                "232-c4.c4",
            ),
            rom_role(
                "c5",
                0x0040_0000,
                "b39c65f27873f71a6f5a5d1d04e5435f874472ee",
                "232-c5.c5",
            ),
            rom_role(
                "c6",
                0x0040_0000,
                "4d5689ede24a5fe4330bd85d4d3f4eb2795308bb",
                "232-c6.c6",
            ),
        ],
        disks: Vec::new(),
    }
}

fn mslug_region_plans() -> Vec<NeoGeoMvsCartridgeRegionPlan> {
    vec![
        plan(
            NeoGeoMvsCartridgeRegion::MainProgram,
            0x0020_0000,
            vec![
                word_swap_at("p1", 0x0000_0000, 0x0010_0000, 0x0010_0000),
                word_swap_at("p1", 0x0010_0000, 0x0000_0000, 0x0010_0000),
            ],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::FixedLayer,
            0x0002_0000,
            vec![direct("s1", 0, 0x0002_0000)],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::AudioProgram,
            0x0002_0000,
            vec![direct("m1", 0, 0x0002_0000)],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::AdpcmA,
            0x0080_0000,
            vec![
                direct("v1", 0x0000_0000, 0x0040_0000),
                direct("v2", 0x0040_0000, 0x0040_0000),
            ],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::Sprites,
            0x0100_0000,
            vec![
                interleave_byte("c1", 0x0000_0000, 0x0040_0000),
                interleave_byte("c2", 0x0000_0001, 0x0040_0000),
                interleave_byte("c3", 0x0080_0000, 0x0040_0000),
                interleave_byte("c4", 0x0080_0001, 0x0040_0000),
            ],
        ),
    ]
}

fn kof97_region_plans() -> Vec<NeoGeoMvsCartridgeRegionPlan> {
    vec![
        plan(
            NeoGeoMvsCartridgeRegion::MainProgram,
            0x0050_0000,
            vec![
                word_swap("p1", 0x0000_0000, 0x0010_0000),
                word_swap("p2", 0x0010_0000, 0x0040_0000),
            ],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::FixedLayer,
            0x0002_0000,
            vec![direct("s1", 0, 0x0002_0000)],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::AudioProgram,
            0x0002_0000,
            vec![direct("m1", 0, 0x0002_0000)],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::AdpcmA,
            0x00c0_0000,
            vec![
                direct("v1", 0x0000_0000, 0x0040_0000),
                direct("v2", 0x0040_0000, 0x0040_0000),
                direct("v3", 0x0080_0000, 0x0040_0000),
            ],
        ),
        plan(
            NeoGeoMvsCartridgeRegion::Sprites,
            0x0280_0000,
            vec![
                interleave_byte("c1", 0x0000_0000, 0x0080_0000),
                interleave_byte("c2", 0x0000_0001, 0x0080_0000),
                interleave_byte("c3", 0x0100_0000, 0x0080_0000),
                interleave_byte("c4", 0x0100_0001, 0x0080_0000),
                interleave_byte("c5", 0x0200_0000, 0x0040_0000),
                interleave_byte("c6", 0x0200_0001, 0x0040_0000),
            ],
        ),
    ]
}

fn rom_role(id: &str, size: u64, sha1: &str, member_path: &str) -> RomRequirement {
    RomRequirement {
        id: id.to_owned(),
        size,
        expected_sha1: Some(sha1.to_owned()),
        expected_sha256: None,
        sources: vec![RomMemberSource {
            archive_id: SELECTED_ARCHIVE_ID.to_owned(),
            member_path: member_path.to_owned(),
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
    word_swap_at(id, 0, destination_offset, length)
}

fn word_swap_at(
    id: &str,
    source_offset: u64,
    destination_offset: u64,
    length: u64,
) -> NeoGeoMvsRegionLoad {
    NeoGeoMvsRegionLoad {
        source: NeoGeoMvsRegionLoadSource::RomRole { id: id.to_owned() },
        source_offset,
        destination_offset,
        length,
        transform: NeoGeoMvsLoadTransform::WordSwap16,
    }
}

fn interleave_byte(id: &str, destination_offset: u64, length: u64) -> NeoGeoMvsRegionLoad {
    NeoGeoMvsRegionLoad {
        source: NeoGeoMvsRegionLoadSource::RomRole { id: id.to_owned() },
        source_offset: 0,
        destination_offset,
        length,
        transform: NeoGeoMvsLoadTransform::Interleave {
            unit_bytes: 1,
            stride_bytes: 2,
            byte_order: NeoGeoMvsLoadByteOrder::Native,
        },
    }
}

/// MAME-shaped `neogeo.zip` system firmware contract (Europe MVS Ver.2 + SM1 + SFIX).
///
/// Motherboard media only. Caller supplies a media root containing `neogeo.zip`.
pub fn neo_geo_mvs_system_firmware_manifest() -> crate::NeoGeoMvsSystemFirmwareManifest {
    neo_geo_mvs_system_firmware_manifest_in_archive("neogeo.zip")
}

/// The same motherboard firmware contract, looked up inside `archive_file_name`.
///
/// Merged MAME sets (for example a cartridge ZIP that also carries
/// `sp-s2.sp1`/`sm1.sm1`/`sfix.sfix`) satisfy it; hashes are still verified.
pub fn neo_geo_mvs_system_firmware_manifest_in_archive(
    archive_file_name: &str,
) -> crate::NeoGeoMvsSystemFirmwareManifest {
    use crate::{
        NeoGeoMvsSystemFirmwareLoadTransform, NeoGeoMvsSystemFirmwareManifest,
        NeoGeoMvsSystemFirmwareRegion, NeoGeoMvsSystemFirmwareRegionPlan,
    };
    let set_manifest = ArcadeSetManifest {
        schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
        selected_set_id: "neogeo".to_owned(),
        board_id: NEOGEO_MVS_RESEARCH_PLATFORM_ID.to_owned(),
        archives: vec![SetArchiveSpec {
            archive_id: SELECTED_ARCHIVE_ID.to_owned(),
            file_name: archive_file_name.to_owned(),
            role: SetArchiveRole::Selected,
        }],
        roms: vec![
            rom_role(
                "main_bios",
                0x0002_0000,
                "4f5ed7105b7128794654ce82b51723e16e389543",
                "sp-s2.sp1",
            ),
            rom_role(
                "audio_bios",
                0x0002_0000,
                "42f9d7ddd6c0931fd64226a60dc73602b2819dcf",
                "sm1.sm1",
            ),
            rom_role(
                "system_fixed",
                0x0002_0000,
                "fd4a618cdcdbf849374f0a50dd8efe9dbab706c3",
                "sfix.sfix",
            ),
        ],
        disks: Vec::new(),
    };
    NeoGeoMvsSystemFirmwareManifest::new(
        set_manifest,
        vec![
            NeoGeoMvsSystemFirmwareRegionPlan {
                region: NeoGeoMvsSystemFirmwareRegion::MainBios,
                rom_role: "main_bios".to_owned(),
                transform: NeoGeoMvsSystemFirmwareLoadTransform::WordSwap16,
            },
            NeoGeoMvsSystemFirmwareRegionPlan {
                region: NeoGeoMvsSystemFirmwareRegion::AudioBios,
                rom_role: "audio_bios".to_owned(),
                transform: NeoGeoMvsSystemFirmwareLoadTransform::Direct,
            },
            NeoGeoMvsSystemFirmwareRegionPlan {
                region: NeoGeoMvsSystemFirmwareRegion::SystemFixedLayer,
                rom_role: "system_fixed".to_owned(),
                transform: NeoGeoMvsSystemFirmwareLoadTransform::Direct,
            },
        ],
    )
    .expect("neo-geo system firmware layout must validate")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_firmware_manifests_validate_for_bios_and_merged_archives() {
        assert_eq!(
            neo_geo_mvs_system_firmware_manifest().selected_set_id(),
            "neogeo"
        );
        let merged = neo_geo_mvs_system_firmware_manifest_in_archive("mslug.zip");
        assert!(merged.validate().is_ok());
    }

    #[test]
    fn mslug_research_layout_keeps_banked_program_and_four_sprite_planes() {
        let manifest = mslug_research_cartridge_manifest();
        assert_eq!(manifest.selected_set_id(), NEOGEO_MSLUG_RESEARCH_SET_ID);
        assert_eq!(manifest.set_manifest.roms.len(), 9);

        let main = region(&manifest, NeoGeoMvsCartridgeRegion::MainProgram);
        assert_eq!(main.size, 0x0020_0000);
        assert_eq!(main.loads.len(), 2);
        assert_eq!(main.loads[0].destination_offset, 0x0010_0000);
        assert_eq!(main.loads[0].source_offset, 0x0000_0000);
        assert_eq!(main.loads[1].destination_offset, 0x0000_0000);
        assert_eq!(main.loads[1].source_offset, 0x0010_0000);
        assert!(matches!(
            main.loads[0].transform,
            NeoGeoMvsLoadTransform::WordSwap16
        ));

        let sprites = region(&manifest, NeoGeoMvsCartridgeRegion::Sprites);
        assert_eq!(sprites.size, 0x0100_0000);
        assert_eq!(sprites.loads.len(), 4);
    }

    #[test]
    fn kof97_research_layout_keeps_five_meg_program_and_six_sprite_planes() {
        let manifest = kof97_research_cartridge_manifest();
        assert_eq!(manifest.selected_set_id(), NEOGEO_KOF97_RESEARCH_SET_ID);
        assert_eq!(manifest.set_manifest.roms.len(), 13);

        let main = region(&manifest, NeoGeoMvsCartridgeRegion::MainProgram);
        assert_eq!(main.size, 0x0050_0000);
        assert_eq!(main.loads.len(), 2);

        let sprites = region(&manifest, NeoGeoMvsCartridgeRegion::Sprites);
        assert_eq!(sprites.size, 0x0280_0000);
        assert_eq!(sprites.loads.len(), 6);

        let adpcm = region(&manifest, NeoGeoMvsCartridgeRegion::AdpcmA);
        assert_eq!(adpcm.size, 0x00c0_0000);
        assert_eq!(adpcm.loads.len(), 3);
    }

    fn region(
        manifest: &NeoGeoMvsCartridgeManifest,
        wanted: NeoGeoMvsCartridgeRegion,
    ) -> &NeoGeoMvsCartridgeRegionPlan {
        manifest
            .regions
            .iter()
            .find(|plan| plan.region == wanted)
            .expect("region plan must exist")
    }
}
