use sha1::{Digest, Sha1};
use std::collections::HashMap;

use crate::cartridge::CpsCartridge;

use super::{
    CpsAudioBoardProfile, CpsLayout, CpsProtectionProfile, LoadSpan, RomFileSpec, RomRegion,
    layout_member_matches,
};

#[derive(Debug, Clone)]
pub(crate) struct ArchiveRomFile {
    pub data: Vec<u8>,
    pub crc32: u32,
}

#[derive(Debug)]
struct RegionImage {
    bytes: Vec<u8>,
    written: Vec<bool>,
}

pub(crate) fn assemble_layout(
    layout: &CpsLayout,
    files: &HashMap<String, ArchiveRomFile>,
    game_title: &str,
) -> Result<CpsCartridge, String> {
    let mut regions = assemble_regions(layout, files)?;
    let program_rom = take_region(&mut regions, RomRegion::Program, layout.id)?;
    let gfx_rom = take_region(&mut regions, RomRegion::Gfx, layout.id)?;
    let audio_cpu_rom = take_region(&mut regions, RomRegion::AudioCpu, layout.id)?;
    let (oki_rom, qsound_samples) = match layout.runtime_profile.audio_board {
        CpsAudioBoardProfile::Ym2151Msm6295 => {
            reject_declared_region(&regions, RomRegion::QSoundSamples, layout.id)?;
            (
                take_region(&mut regions, RomRegion::Oki, layout.id)?,
                Vec::new(),
            )
        }
        CpsAudioBoardProfile::QSound => {
            reject_declared_region(&regions, RomRegion::Oki, layout.id)?;
            let samples = take_region(&mut regions, RomRegion::QSoundSamples, layout.id)?;
            if samples.is_empty() {
                return Err(format!(
                    "CPS-QSound layout {} must declare nonempty QSound sample media",
                    layout.id
                ));
            }
            (Vec::new(), samples)
        }
    };
    let total_rom_size = layout.files.iter().try_fold(0usize, |total, spec| {
        total
            .checked_add(spec.len)
            .ok_or_else(|| format!("CPS layout {} ROM size overflow", layout.id))
    })?;

    // Ghouls'n Ghosts original PCB firmware performs a ~1400-frame (23+ seconds) memory self-test
    // at boot while keeping display output blank. As in MAME, patch out this slow loop
    // (jmp 0x00000400 at 0x61964) so players experience an instant, responsive boot without black screen.
    let mut program_rom = program_rom;
    if layout.id == "ghouls" && program_rom.len() >= 0x6196a {
        program_rom[0x61964..0x6196a].copy_from_slice(&[0x4e, 0xf9, 0x00, 0x00, 0x04, 0x00]);
    }

    if layout.runtime_profile.protection == CpsProtectionProfile::Mach215ProgramCipher {
        decrypt_mach215_program(&mut program_rom, layout.id)?;
    }

    Ok(CpsCartridge {
        game_title: game_title.to_owned(),
        layout_id: Some(layout.id.to_owned()),
        board: Some(layout.board.to_owned()),
        rom_files: layout
            .files
            .iter()
            .map(|spec| spec.name.to_owned())
            .collect(),
        total_rom_size,
        program_rom,
        gfx_rom,
        z80_rom: audio_cpu_rom.into(),
        oki_rom: oki_rom.into(),
        qsound_samples: qsound_samples.into(),
    })
}

/// Pang! 3's Mach215 encrypts the low byte of every program word from 0x80000 up to
/// 0x100000. Each set ciphertext bit contributes a fixed XOR pattern to the plaintext
/// byte; bits 3 and 7 contribute when clear.
fn decrypt_mach215_program(program: &mut [u8], layout_id: &str) -> Result<(), String> {
    const ENCRYPTED: std::ops::Range<usize> = 0x80000..0x100000;
    const CONTRIBUTIONS: [(u8, bool, u8); 8] = [
        (0x01, true, 0x04),
        (0x02, true, 0x21),
        (0x04, true, 0x01),
        (0x08, false, 0x50),
        (0x10, true, 0x40),
        (0x20, true, 0x06),
        (0x40, true, 0x08),
        (0x80, false, 0x88),
    ];
    let encrypted = program.get_mut(ENCRYPTED).ok_or_else(|| {
        format!("CPS layout {layout_id} program region is too small for the Mach215 cipher")
    })?;
    for low_byte in encrypted.iter_mut().skip(1).step_by(2) {
        let cipher = *low_byte;
        *low_byte = CONTRIBUTIONS
            .iter()
            .filter(|&&(mask, when_set, _)| (cipher & mask != 0) == when_set)
            .fold(0, |plain, &(_, _, pattern)| plain ^ pattern);
    }
    Ok(())
}

fn assemble_regions(
    layout: &CpsLayout,
    files: &HashMap<String, ArchiveRomFile>,
) -> Result<HashMap<RomRegion, RegionImage>, String> {
    let mut regions = HashMap::new();
    for spec in layout.regions {
        if regions
            .insert(
                spec.region,
                RegionImage {
                    bytes: vec![spec.fill; spec.len],
                    written: vec![false; spec.len],
                },
            )
            .is_some()
        {
            return Err(format!(
                "CPS layout {} declares region {:?} more than once",
                layout.id, spec.region
            ));
        }
    }

    for spec in layout.files {
        let file = find_unique_file(layout, files, spec)?;
        validate_file(spec, file, layout.id)?;
        for span in spec.loads {
            let region = regions.get_mut(&span.region).ok_or_else(|| {
                format!(
                    "CPS layout {} loads {} into undeclared region {:?}",
                    layout.id, spec.name, span.region
                )
            })?;
            copy_span(layout.id, spec.name, &file.data, span, region)?;
        }
    }
    Ok(regions)
}

fn find_unique_file<'a>(
    layout: &CpsLayout,
    files: &'a HashMap<String, ArchiveRomFile>,
    spec: &RomFileSpec,
) -> Result<&'a ArchiveRomFile, String> {
    let mut matches = files
        .iter()
        .filter(|(name, _)| layout_member_matches(layout, spec.name, name));
    let (_, file) = matches.next().ok_or_else(|| {
        format!(
            "CPS layout {} is missing required ROM {}",
            layout.id, spec.name
        )
    })?;
    if matches.next().is_some() {
        return Err(format!(
            "CPS layout {} has ambiguous duplicate basename {}",
            layout.id, spec.name
        ));
    }
    Ok(file)
}

fn validate_file(spec: &RomFileSpec, file: &ArchiveRomFile, layout_id: &str) -> Result<(), String> {
    if file.data.len() != spec.len {
        return Err(format!(
            "CPS layout {layout_id} ROM {} has {} bytes; expected {}",
            spec.name,
            file.data.len(),
            spec.len
        ));
    }
    if spec.crc32 != 0 && file.crc32 != spec.crc32 {
        return Err(format!(
            "CPS layout {layout_id} ROM {} CRC32 is {:08x}; expected {:08x}",
            spec.name, file.crc32, spec.crc32
        ));
    }
    if let Some(expected) = spec.sha1 {
        let expected = parse_sha1(expected).map_err(|error| {
            format!(
                "CPS layout {layout_id} ROM {} has invalid manifest SHA-1: {error}",
                spec.name
            )
        })?;
        let actual = Sha1::digest(&file.data);
        if actual[..] != expected {
            return Err(format!(
                "CPS layout {layout_id} ROM {} SHA-1 does not match the declared media contract",
                spec.name
            ));
        }
    }
    Ok(())
}

fn parse_sha1(value: &str) -> Result<[u8; 20], String> {
    if value.len() != 40 {
        return Err(format!(
            "expected 40 hexadecimal characters, got {}",
            value.len()
        ));
    }
    let mut bytes = [0u8; 20];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let offset = index * 2;
        *byte = u8::from_str_radix(&value[offset..offset + 2], 16)
            .map_err(|_| format!("non-hexadecimal byte at offset {offset}"))?;
    }
    Ok(bytes)
}

fn copy_span(
    layout_id: &str,
    file_name: &str,
    source: &[u8],
    span: &LoadSpan,
    target: &mut RegionImage,
) -> Result<(), String> {
    if span.group == 0 || span.stride < span.group || !span.len.is_multiple_of(span.group) {
        return Err(format!(
            "CPS layout {layout_id} ROM {file_name} has invalid load geometry"
        ));
    }
    let source_end = span
        .source_offset
        .checked_add(span.len)
        .ok_or_else(|| format!("CPS layout {layout_id} ROM {file_name} source range overflow"))?;
    if source_end > source.len() {
        return Err(format!(
            "CPS layout {layout_id} ROM {file_name} load exceeds its source bytes"
        ));
    }
    let groups = span.len / span.group;
    let target_end = span
        .target_offset
        .checked_add(
            groups
                .saturating_sub(1)
                .checked_mul(span.stride)
                .and_then(|value| value.checked_add(span.group))
                .ok_or_else(|| {
                    format!("CPS layout {layout_id} ROM {file_name} target range overflow")
                })?,
        )
        .ok_or_else(|| format!("CPS layout {layout_id} ROM {file_name} target range overflow"))?;
    if target_end > target.bytes.len() {
        return Err(format!(
            "CPS layout {layout_id} ROM {file_name} load exceeds region {:?}",
            span.region
        ));
    }

    for group_index in 0..groups {
        let source_base = span.source_offset + group_index * span.group;
        let target_base = span.target_offset + group_index * span.stride;
        for byte_index in 0..span.group {
            let target_index = target_base + byte_index;
            if target.written[target_index] {
                return Err(format!(
                    "CPS layout {layout_id} ROM {file_name} overlaps region {:?} at {target_index:#x}",
                    span.region
                ));
            }
            let source_index = if span.reverse_group {
                source_base + span.group - 1 - byte_index
            } else {
                source_base + byte_index
            };
            target.bytes[target_index] = source[source_index];
            target.written[target_index] = true;
        }
    }
    Ok(())
}

fn take_region(
    regions: &mut HashMap<RomRegion, RegionImage>,
    region: RomRegion,
    layout_id: &str,
) -> Result<Vec<u8>, String> {
    regions
        .remove(&region)
        .map(|image| image.bytes)
        .ok_or_else(|| format!("CPS layout {layout_id} does not declare region {region:?}"))
}

fn reject_declared_region(
    regions: &HashMap<RomRegion, RegionImage>,
    region: RomRegion,
    layout_id: &str,
) -> Result<(), String> {
    if regions.contains_key(&region) {
        return Err(format!(
            "CPS layout {layout_id} declares {region:?} for an incompatible audio board"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romdb::{
        CpsArchiveMemberScope, CpsAudioBoardProfile, CpsRuntimeProfile,
        DEFAULT_CPS_RUNTIME_PROFILE, RegionSpec, RomFileSpec, SF2_LAYOUT, SF2UA_LAYOUT,
    };

    fn archive_file(data: &[u8]) -> ArchiveRomFile {
        ArchiveRomFile {
            data: data.to_vec(),
            crc32: 0,
        }
    }

    fn one_file_layout(
        region_len: usize,
        file_len: usize,
        crc32: u32,
        loads: &'static [LoadSpan],
    ) -> CpsLayout {
        CpsLayout {
            id: "geometry-test",
            title: "Geometry test",
            parent: None,
            board: "test",
            member_scope: CpsArchiveMemberScope::UniqueBasename,
            runtime_profile: DEFAULT_CPS_RUNTIME_PROFILE,
            regions: Box::leak(Box::new([RegionSpec {
                region: RomRegion::Program,
                len: region_len,
                fill: 0,
            }])),
            files: Box::leak(Box::new([RomFileSpec {
                name: "chip.bin",
                len: file_len,
                crc32,
                sha1: None,
                loads,
            }])),
        }
    }

    fn qsound_layout_with_optional_oki(include_oki: bool) -> CpsLayout {
        let mut regions = vec![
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
                region: RomRegion::QSoundSamples,
                len: 1,
                fill: 0,
            },
        ];
        if include_oki {
            regions.push(RegionSpec {
                region: RomRegion::Oki,
                len: 1,
                fill: 0,
            });
        }
        let mut files = Vec::new();
        for (name, region) in [
            ("program.bin", RomRegion::Program),
            ("gfx.bin", RomRegion::Gfx),
            ("audio.bin", RomRegion::AudioCpu),
            ("samples.bin", RomRegion::QSoundSamples),
        ] {
            files.push(RomFileSpec {
                name,
                len: 1,
                crc32: 0,
                sha1: None,
                loads: Box::leak(Box::new([LoadSpan {
                    region,
                    source_offset: 0,
                    target_offset: 0,
                    len: 1,
                    group: 1,
                    stride: 1,
                    reverse_group: false,
                }])),
            });
        }
        if include_oki {
            files.push(RomFileSpec {
                name: "oki.bin",
                len: 1,
                crc32: 0,
                sha1: None,
                loads: Box::leak(Box::new([LoadSpan {
                    region: RomRegion::Oki,
                    source_offset: 0,
                    target_offset: 0,
                    len: 1,
                    group: 1,
                    stride: 1,
                    reverse_group: false,
                }])),
            });
        }
        CpsLayout {
            id: "qsound-audio-test",
            title: "QSound audio test",
            parent: None,
            board: "test",
            member_scope: CpsArchiveMemberScope::UniqueBasename,
            runtime_profile: CpsRuntimeProfile {
                audio_board: CpsAudioBoardProfile::QSound,
                ..DEFAULT_CPS_RUNTIME_PROFILE
            },
            regions: Box::leak(regions.into_boxed_slice()),
            files: Box::leak(files.into_boxed_slice()),
        }
    }

    #[test]
    fn load16_byte_interleaves_one_byte_lanes() {
        let layout = one_file_layout(
            8,
            4,
            0,
            &[LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: 0,
                len: 4,
                group: 1,
                stride: 2,
                reverse_group: false,
            }],
        );
        let files = HashMap::from([("chip.bin".to_owned(), archive_file(&[0, 2, 4, 6]))]);
        let regions = assemble_regions(&layout, &files).unwrap();

        assert_eq!(regions[&RomRegion::Program].bytes, [0, 0, 2, 0, 4, 0, 6, 0]);
    }

    #[test]
    fn load64_word_places_two_byte_groups_at_eight_byte_stride() {
        let layout = one_file_layout(
            16,
            4,
            0,
            &[LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: 2,
                len: 4,
                group: 2,
                stride: 8,
                reverse_group: false,
            }],
        );
        let files = HashMap::from([("chip.bin".to_owned(), archive_file(&[2, 3, 10, 11]))]);
        let regions = assemble_regions(&layout, &files).unwrap();

        assert_eq!(
            regions[&RomRegion::Program].bytes,
            [0, 0, 2, 3, 0, 0, 0, 0, 0, 0, 10, 11, 0, 0, 0, 0]
        );
    }

    #[test]
    fn multiple_spans_preserve_continue_gap() {
        let layout = one_file_layout(
            6,
            4,
            0,
            &[
                LoadSpan {
                    region: RomRegion::Program,
                    source_offset: 0,
                    target_offset: 0,
                    len: 2,
                    group: 1,
                    stride: 1,
                    reverse_group: false,
                },
                LoadSpan {
                    region: RomRegion::Program,
                    source_offset: 2,
                    target_offset: 4,
                    len: 2,
                    group: 1,
                    stride: 1,
                    reverse_group: false,
                },
            ],
        );
        let files = HashMap::from([(
            "chip.bin".to_owned(),
            archive_file(&[0x10, 0x11, 0x12, 0x13]),
        )]);
        let regions = assemble_regions(&layout, &files).unwrap();

        assert_eq!(
            regions[&RomRegion::Program].bytes,
            [0x10, 0x11, 0, 0, 0x12, 0x13]
        );
    }

    #[test]
    fn rejects_wrong_size_crc_overlap_and_ambiguous_basename() {
        let loads: &'static [LoadSpan] = &[
            LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: 0,
                len: 2,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::Program,
                source_offset: 2,
                target_offset: 1,
                len: 2,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ];
        let layout = one_file_layout(4, 4, 0, loads);
        let mut files = HashMap::from([("chip.bin".to_owned(), archive_file(&[1, 2, 3]))]);
        assert!(
            assemble_regions(&layout, &files)
                .unwrap_err()
                .contains("expected 4")
        );

        files.insert(
            "chip.bin".to_owned(),
            ArchiveRomFile {
                data: vec![1, 2, 3, 4],
                crc32: 2,
            },
        );
        let crc_layout = one_file_layout(4, 4, 1, loads);
        assert!(
            assemble_regions(&crc_layout, &files)
                .unwrap_err()
                .contains("CRC32")
        );

        assert!(
            assemble_regions(&layout, &files)
                .unwrap_err()
                .contains("overlaps")
        );

        files.insert("nested/CHIP.BIN".to_owned(), archive_file(&[1, 2, 3, 4]));
        assert!(
            assemble_regions(&layout, &files)
                .unwrap_err()
                .contains("ambiguous")
        );
    }

    #[test]
    fn validates_manifest_sha1_when_present() {
        let loads: &'static [LoadSpan] = &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0,
            target_offset: 0,
            len: 3,
            group: 1,
            stride: 1,
            reverse_group: false,
        }];
        let mut layout = one_file_layout(3, 3, 0, loads);
        layout.files = Box::leak(Box::new([RomFileSpec {
            name: "chip.bin",
            len: 3,
            crc32: 0,
            sha1: Some("a9993e364706816aba3e25717850c26c9cd0d89d"),
            loads,
        }]));
        let files = HashMap::from([("chip.bin".to_owned(), archive_file(b"abc"))]);
        assert!(assemble_regions(&layout, &files).is_ok());

        let files = HashMap::from([("chip.bin".to_owned(), archive_file(b"abd"))]);
        assert!(
            assemble_regions(&layout, &files)
                .unwrap_err()
                .contains("SHA-1")
        );
    }

    #[test]
    fn qsound_media_keeps_samples_separate_from_the_oki_path() {
        let layout = qsound_layout_with_optional_oki(false);
        let files = layout
            .files
            .iter()
            .enumerate()
            .map(|(index, spec)| (spec.name.to_owned(), archive_file(&[index as u8])))
            .collect();

        let cartridge = assemble_layout(&layout, &files, "QSound test").unwrap();
        assert!(cartridge.oki_rom.is_empty());
        assert_eq!(cartridge.qsound_samples.as_ref(), &[3]);
    }

    #[test]
    fn qsound_media_rejects_an_oki_region_in_the_same_layout() {
        let layout = qsound_layout_with_optional_oki(true);
        let files = layout
            .files
            .iter()
            .enumerate()
            .map(|(index, spec)| (spec.name.to_owned(), archive_file(&[index as u8])))
            .collect();

        let error = assemble_layout(&layout, &files, "QSound test").unwrap_err();
        assert!(error.contains("incompatible audio board"));
    }

    #[test]
    fn production_sf2_manifests_have_non_overlapping_declared_geometry() {
        for production in [&SF2_LAYOUT, &SF2UA_LAYOUT] {
            let file_specs: Vec<RomFileSpec> = production
                .files
                .iter()
                .map(|spec| RomFileSpec {
                    crc32: 0,
                    sha1: None,
                    ..*spec
                })
                .collect();
            let fixture_layout = CpsLayout {
                files: Box::leak(file_specs.into_boxed_slice()),
                ..*production
            };
            let files = fixture_layout
                .files
                .iter()
                .map(|spec| (spec.name.to_owned(), archive_file(&vec![0; spec.len])))
                .collect();

            let regions = assemble_regions(&fixture_layout, &files).unwrap();
            assert!(
                regions[&RomRegion::Program].written[..0x100000]
                    .iter()
                    .all(|written| *written)
            );
            assert!(
                regions[&RomRegion::Program].written[0x100000..]
                    .iter()
                    .all(|written| !*written)
            );
            assert!(
                regions[&RomRegion::Gfx]
                    .written
                    .iter()
                    .all(|written| *written)
            );
            assert!(
                regions[&RomRegion::AudioCpu].written[..0x8000]
                    .iter()
                    .all(|written| *written)
            );
            assert!(
                regions[&RomRegion::AudioCpu].written[0x8000..0x10000]
                    .iter()
                    .all(|written| !*written)
            );
            assert!(
                regions[&RomRegion::AudioCpu].written[0x10000..]
                    .iter()
                    .all(|written| *written)
            );
            assert!(
                regions[&RomRegion::Oki]
                    .written
                    .iter()
                    .all(|written| *written)
            );
        }
    }
}
