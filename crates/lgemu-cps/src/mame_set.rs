//! MAME-compatible set storage for registered CPS-1 board manifests.
//!
//! This module understands the on-disk parent/clone ZIP conventions only. It neither embeds nor
//! executes MAME; verified member bytes still enter the existing CPS-1 board assembler.

use arcade_set_media::{
    ARCADE_SET_MANIFEST_SCHEMA, ArcadeSetManifest, ResolvedArcadeSet, RomMemberSource,
    RomRequirement, SetArchiveRole, SetArchiveSpec, resolve_set,
};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Component, Path};

use crate::cartridge::CpsCartridge;
use crate::romdb::{self, ArchiveRomFile, CpsLayout, layout_by_id};

const CPS1_BOARD_ID: &str = "capcom_cps1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetStorage {
    NonMerged,
    Split,
    Merged,
}

pub(crate) fn load_mame_set(
    media_root: &Path,
    selected_set_id: &str,
) -> Result<CpsCartridge, String> {
    require_absolute_real_directory(media_root)?;
    let layout = layout_by_id(selected_set_id).ok_or_else(|| {
        format!(
            "CPS-1 set {selected_set_id:?} is not registered; MAME-compatible storage does not admit unknown boards"
        )
    })?;
    load_layout(media_root, layout)
}

fn load_layout(media_root: &Path, layout: &CpsLayout) -> Result<CpsCartridge, String> {
    let storage = detect_storage(media_root, layout)?;
    let manifest = storage_manifest(layout, storage)?;
    let resolved = resolve_set(media_root, &manifest).map_err(|error| {
        format!(
            "Resolving registered CPS-1 set {} from {} failed: {error}",
            layout.id,
            media_root.display()
        )
    })?;
    assemble_resolved_layout(layout, resolved)
}

fn detect_storage(media_root: &Path, layout: &CpsLayout) -> Result<SetStorage, String> {
    let selected_name = archive_name(layout.id);
    let selected_exists = inspect_archive_candidate(&media_root.join(&selected_name))?;
    let Some(parent_id) = layout.parent else {
        return selected_exists
            .then_some(SetStorage::NonMerged)
            .ok_or_else(|| {
                format!(
                    "Registered CPS-1 set {} requires {} below the Arcade media root {}",
                    layout.id,
                    selected_name,
                    media_root.display()
                )
            });
    };

    let parent_layout = layout_by_id(parent_id).ok_or_else(|| {
        format!(
            "CPS-1 layout {} declares unregistered parent {parent_id}",
            layout.id
        )
    })?;
    if parent_layout.id == layout.id {
        return Err(format!("CPS-1 layout {} cannot parent itself", layout.id));
    }
    let parent_name = archive_name(parent_layout.id);
    let parent_exists = inspect_archive_candidate(&media_root.join(&parent_name))?;

    match (selected_exists, parent_exists) {
        (true, true) => Ok(SetStorage::Split),
        (true, false) => Ok(SetStorage::NonMerged),
        (false, true) => Ok(SetStorage::Merged),
        (false, false) => Err(format!(
            "Registered CPS-1 clone {} requires non-merged {}, split {} plus {}, or merged {} below {}",
            layout.id,
            selected_name,
            selected_name,
            parent_name,
            parent_name,
            media_root.display()
        )),
    }
}

fn storage_manifest(layout: &CpsLayout, storage: SetStorage) -> Result<ArcadeSetManifest, String> {
    let parent_id = match layout.parent {
        Some(parent_id) => Some(
            layout_by_id(parent_id)
                .ok_or_else(|| {
                    format!(
                        "CPS-1 layout {} declares unregistered parent {parent_id}",
                        layout.id
                    )
                })?
                .id,
        ),
        None => None,
    };
    let archives = match storage {
        SetStorage::NonMerged => vec![archive_spec(
            "selected",
            layout.id,
            SetArchiveRole::Selected,
        )],
        SetStorage::Split => vec![
            archive_spec("selected", layout.id, SetArchiveRole::Selected),
            archive_spec(
                "parent",
                parent_id.ok_or_else(|| {
                    format!(
                        "Parentless CPS-1 set {} cannot use split storage",
                        layout.id
                    )
                })?,
                SetArchiveRole::Parent,
            ),
        ],
        SetStorage::Merged => vec![archive_spec(
            "merged_parent",
            parent_id.ok_or_else(|| {
                format!(
                    "Parentless CPS-1 set {} cannot use merged storage",
                    layout.id
                )
            })?,
            SetArchiveRole::Selected,
        )],
    };

    let roms = layout
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| RomRequirement {
            id: rom_role(index),
            size: file.len as u64,
            expected_sha1: file.sha1.map(str::to_owned),
            expected_sha256: None,
            sources: match storage {
                SetStorage::NonMerged => vec![member_source("selected", file.name)],
                SetStorage::Split => vec![
                    member_source("selected", file.name),
                    member_source("parent", file.name),
                ],
                SetStorage::Merged => vec![
                    member_source("merged_parent", &format!("{}/{}", layout.id, file.name)),
                    member_source("merged_parent", file.name),
                ],
            },
        })
        .collect();

    Ok(ArcadeSetManifest {
        schema: ARCADE_SET_MANIFEST_SCHEMA.to_owned(),
        selected_set_id: layout.id.to_owned(),
        board_id: CPS1_BOARD_ID.to_owned(),
        archives,
        roms,
        disks: Vec::new(),
    })
}

fn archive_spec(archive_id: &str, set_id: &str, role: SetArchiveRole) -> SetArchiveSpec {
    SetArchiveSpec {
        archive_id: archive_id.to_owned(),
        file_name: archive_name(set_id),
        role,
    }
}

fn archive_name(set_id: &str) -> String {
    format!("{set_id}.zip")
}

fn member_source(archive_id: &str, member_path: &str) -> RomMemberSource {
    RomMemberSource {
        archive_id: archive_id.to_owned(),
        member_path: member_path.to_owned(),
    }
}

fn rom_role(index: usize) -> String {
    format!("rom_{index:04}")
}

fn assemble_resolved_layout(
    layout: &CpsLayout,
    resolved: ResolvedArcadeSet,
) -> Result<CpsCartridge, String> {
    if resolved.selected_set_id != layout.id
        || resolved.board_id != CPS1_BOARD_ID
        || !resolved.disks.is_empty()
        || resolved.roms.len() != layout.files.len()
    {
        return Err(format!(
            "Resolved CPS-1 set {} no longer matches its registered board manifest",
            layout.id
        ));
    }

    let mut files = HashMap::with_capacity(layout.files.len());
    for (index, (spec, resolved_rom)) in layout.files.iter().zip(resolved.roms).enumerate() {
        let expected_id = rom_role(index);
        if resolved_rom.id != expected_id {
            return Err(format!(
                "Resolved CPS-1 set {} returned ROM role {}; expected {expected_id}",
                layout.id, resolved_rom.id
            ));
        }
        files.insert(
            spec.name.to_owned(),
            ArchiveRomFile {
                data: resolved_rom.bytes,
                crc32: resolved_rom.crc32,
            },
        );
    }
    romdb::assemble_layout(layout, &files, layout.id)
}

fn require_absolute_real_directory(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err(format!(
            "Arcade media root must be an absolute normalized directory: {}",
            path.display()
        ));
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        format!(
            "Inspecting Arcade media root {} failed: {error}",
            path.display()
        )
    })?;
    if metadata.file_type().is_symlink() || is_windows_reparse(&metadata) || !metadata.is_dir() {
        return Err(format!(
            "Arcade media root is not a real directory: {}",
            path.display()
        ));
    }
    Ok(())
}

fn inspect_archive_candidate(path: &Path) -> Result<bool, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "Inspecting CPS-1 set archive {} failed: {error}",
                path.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() || is_windows_reparse(&metadata) || !metadata.is_file() {
        return Err(format!(
            "CPS-1 set archive is not a real file: {}",
            path.display()
        ));
    }
    Ok(true)
}

#[cfg(windows)]
fn is_windows_reparse(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_windows_reparse(_metadata: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romdb::{
        CpsArchiveMemberScope, DEFAULT_CPS_RUNTIME_PROFILE, LoadSpan, RegionSpec, RomFileSpec,
        RomRegion,
    };
    use std::fs::File;
    use std::io::Write;
    use std::path::PathBuf;
    use zip::write::SimpleFileOptions as FileOptions;

    const TEST_REGIONS: &[RegionSpec] = &[
        RegionSpec {
            region: RomRegion::Program,
            len: 1,
            fill: 0,
        },
        RegionSpec {
            region: RomRegion::Gfx,
            len: 1,
            fill: 0,
        },
        RegionSpec {
            region: RomRegion::AudioCpu,
            len: 1,
            fill: 0,
        },
        RegionSpec {
            region: RomRegion::Oki,
            len: 1,
            fill: 0,
        },
    ];
    const TEST_LOADS: &[LoadSpan] = &[
        LoadSpan {
            region: RomRegion::Program,
            source_offset: 0,
            target_offset: 0,
            len: 1,
            group: 1,
            stride: 1,
            reverse_group: false,
        },
        LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 1,
            target_offset: 0,
            len: 1,
            group: 1,
            stride: 1,
            reverse_group: false,
        },
        LoadSpan {
            region: RomRegion::AudioCpu,
            source_offset: 2,
            target_offset: 0,
            len: 1,
            group: 1,
            stride: 1,
            reverse_group: false,
        },
        LoadSpan {
            region: RomRegion::Oki,
            source_offset: 3,
            target_offset: 0,
            len: 1,
            group: 1,
            stride: 1,
            reverse_group: false,
        },
    ];
    const TEST_FILES: &[RomFileSpec] = &[RomFileSpec {
        name: "chip.bin",
        len: 4,
        crc32: 0xed82_cd11,
        sha1: Some("81fe8bfe87576c3ecb22426f8e57847382917acf"),
        loads: TEST_LOADS,
    }];
    const TEST_LAYOUT: CpsLayout = CpsLayout {
        id: "child",
        title: "Test child layout",
        parent: Some("sf2"),
        board: "test",
        member_scope: CpsArchiveMemberScope::UniqueBasename,
        runtime_profile: DEFAULT_CPS_RUNTIME_PROFILE,
        regions: TEST_REGIONS,
        files: TEST_FILES,
    };

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "langame-cps-mame-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_archive(root: &Path, set_id: &str, members: &[(&str, &[u8])]) {
        let file = File::create(root.join(archive_name(set_id))).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        for (name, bytes) in members {
            archive.start_file(*name, FileOptions::default()).unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap();
    }

    fn assert_test_cartridge(cartridge: CpsCartridge) {
        assert_eq!(cartridge.layout_id.as_deref(), Some("child"));
        assert_eq!(cartridge.program_rom, b"a");
        assert_eq!(cartridge.gfx_rom, b"b");
        assert_eq!(cartridge.z80_rom.as_ref(), b"c");
        assert_eq!(cartridge.oki_rom.as_ref(), b"d");
    }

    #[test]
    fn nonmerged_set_resolves_selected_root_member() {
        let root = TestRoot::new("nonmerged");
        write_archive(&root.0, "child", &[("chip.bin", b"abcd")]);

        assert_eq!(
            detect_storage(&root.0, &TEST_LAYOUT).unwrap(),
            SetStorage::NonMerged
        );
        assert_test_cartridge(load_layout(&root.0, &TEST_LAYOUT).unwrap());
    }

    #[test]
    fn split_set_falls_back_from_selected_root_to_parent_root() {
        let root = TestRoot::new("split");
        write_archive(&root.0, "child", &[]);
        write_archive(&root.0, "sf2", &[("chip.bin", b"abcd")]);

        assert_eq!(
            detect_storage(&root.0, &TEST_LAYOUT).unwrap(),
            SetStorage::Split
        );
        assert_test_cartridge(load_layout(&root.0, &TEST_LAYOUT).unwrap());
    }

    #[test]
    fn merged_set_resolves_clone_member_nested_in_parent_archive() {
        let root = TestRoot::new("merged");
        write_archive(&root.0, "sf2", &[("child/chip.bin", b"abcd")]);

        assert_eq!(
            detect_storage(&root.0, &TEST_LAYOUT).unwrap(),
            SetStorage::Merged
        );
        assert_test_cartridge(load_layout(&root.0, &TEST_LAYOUT).unwrap());
    }

    #[test]
    fn public_loader_requires_absolute_root_and_registered_set() {
        let relative = Path::new("games/arcade");
        assert!(
            load_mame_set(relative, "sf2")
                .unwrap_err()
                .contains("absolute normalized directory")
        );

        let root = TestRoot::new("unknown");
        assert!(
            load_mame_set(&root.0, "child")
                .unwrap_err()
                .contains("is not registered")
        );
    }

    #[test]
    #[ignore = "requires a legally supplied LANGAME_CPS1_MAME_ROM_ROOT containing sf2.zip"]
    fn real_registered_sf2_set_reaches_existing_board_assembler() {
        let root = PathBuf::from(
            std::env::var_os("LANGAME_CPS1_MAME_ROM_ROOT")
                .expect("LANGAME_CPS1_MAME_ROM_ROOT must name the real CPS-1 MAME-set directory"),
        );

        let cartridge = load_mame_set(&root, "sf2").expect("load verified real SF2 set");

        assert_eq!(cartridge.layout_id.as_deref(), Some("sf2"));
        assert!(!cartridge.uses_synth_fallback());
        assert!(!cartridge.program_rom.is_empty());
        assert!(!cartridge.gfx_rom.is_empty());
    }
}
