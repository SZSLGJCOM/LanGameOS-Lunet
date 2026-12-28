//! Strict inference for an unmerged CPS-2 physical-chip ZIP.
//!
//! This is deliberately narrower than a compatibility database. It accepts one selected key and
//! one unambiguous inventory following CPS-2 socket-label conventions. Merged/clone archives,
//! SIMM boards, alternate revisions, and unknown payloads require an explicit region manifest.

use crate::{
    CPS2_REGION_CONTRACT_ID, Cps2LoadTransform, Cps2Media, Cps2ProgramProtection, Cps2Region,
    Cps2RegionManifest, Cps2RegionSizes, Cps2RomLoad, Cps2RomMember,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read};
use zip::ZipArchive;

const PROGRAM_CHIP_BYTES: u64 = 0x80000;
const AUDIO_CHIP_BYTES: u64 = 0x20000;
const AUDIO_FIXED_BYTES: u64 = 0x8000;
const AUDIO_BANKED_DESTINATION: u64 = 0x10000;
const AUDIO_SECOND_DESTINATION: u64 = 0x28000;
const MIN_MASK_ROM_BYTES: u64 = 0x80000;
const MAX_MASK_ROM_BYTES: u64 = 0x800000;
const GFX_LANE_STRIDE: u8 = 8;

#[derive(Clone, Debug)]
struct InventoryMember {
    path: String,
    bytes: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SocketLabel {
    ProgramOrAudio(u8),
    MaskRom(u8),
    Key,
}

pub fn infer_unmerged_region_manifest(media: &Cps2Media) -> Result<Cps2RegionManifest, String> {
    let inventory = inspect_inventory(media)?;
    let mut program = BTreeMap::new();
    let mut audio = BTreeMap::new();
    let mut mask = BTreeMap::new();
    let mut key_count = 0usize;

    for (label, member) in inventory {
        match label {
            SocketLabel::Key => key_count += 1,
            SocketLabel::ProgramOrAudio(slot @ 1..=2) => {
                insert_unique(&mut audio, slot, member, "audio")?;
            }
            SocketLabel::ProgramOrAudio(slot @ 3..=10) => {
                insert_unique(&mut program, slot, member, "program")?;
            }
            SocketLabel::MaskRom(slot @ 11..=20) => {
                insert_unique(&mut mask, slot, member, "mask ROM")?;
            }
            _ => return Err("CPS-2 ZIP contains an unsupported physical socket label".to_owned()),
        }
    }
    if key_count != 1 {
        return Err("unmerged CPS-2 inference requires exactly one key entry".to_owned());
    }

    validate_program_inventory(&program)?;
    validate_audio_inventory(&audio)?;
    validate_mask_inventory(&mask)?;

    let mut members = Vec::new();
    let mut main_cpu_bytes = 0u64;
    for (expected_slot, (slot, member)) in (3u8..).zip(&program) {
        if *slot != expected_slot {
            return Err("CPS-2 program sockets must be contiguous from 03".to_owned());
        }
        members.push(member_with_loads(
            member,
            vec![Cps2RomLoad {
                source_offset: 0,
                length: member.bytes,
                region: Cps2Region::MainCpu,
                destination_offset: main_cpu_bytes,
                transform: Cps2LoadTransform::WordSwap16,
            }],
        ));
        main_cpu_bytes = main_cpu_bytes
            .checked_add(member.bytes)
            .ok_or_else(|| "CPS-2 main program size overflow".to_owned())?;
    }

    let audio_cpu_bytes = append_audio_members(&mut members, &audio)?;
    let (graphics_bytes, qsound_sample_bytes) = append_mask_members(&mut members, &mask)?;

    Ok(Cps2RegionManifest {
        contract: CPS2_REGION_CONTRACT_ID.to_owned(),
        selected_set_id: media.selected_set_id().to_owned(),
        program_protection: Cps2ProgramProtection::EncryptedOpcodes,
        sizes: Cps2RegionSizes {
            main_cpu: usize::try_from(main_cpu_bytes)
                .map_err(|_| "CPS-2 main CPU region is too large for this platform".to_owned())?,
            graphics: usize::try_from(graphics_bytes)
                .map_err(|_| "CPS-2 graphics region is too large for this platform".to_owned())?,
            audio_cpu: usize::try_from(audio_cpu_bytes)
                .map_err(|_| "CPS-2 audio CPU region is too large for this platform".to_owned())?,
            qsound_samples: usize::try_from(qsound_sample_bytes)
                .map_err(|_| "CPS-2 QSound region is too large for this platform".to_owned())?,
        },
        members,
    })
}

fn inspect_inventory(media: &Cps2Media) -> Result<Vec<(SocketLabel, InventoryMember)>, String> {
    let mut archive = ZipArchive::new(Cursor::new(media.archive_snapshot()))
        .map_err(|error| format!("verified CPS-2 snapshot is no longer a ZIP: {error}"))?;
    let mut inventory = Vec::with_capacity(archive.len());
    let mut paths = HashSet::with_capacity(archive.len());
    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|error| format!("failed to inspect CPS-2 entry {index}: {error}"))?;
        if file.is_dir() {
            continue;
        }
        let path = file.name().replace('\\', "/");
        let normalized = path.to_ascii_lowercase();
        if !paths.insert(normalized.clone()) {
            return Err(format!("CPS-2 ZIP repeats path {path}"));
        }
        let label = parse_socket_label(&normalized)
            .ok_or_else(|| format!("CPS-2 unmerged ZIP has unknown payload {path}"))?;
        let bytes_len = file.size();
        let capacity = usize::try_from(bytes_len)
            .map_err(|_| format!("CPS-2 member {path} is too large for this platform"))?;
        let mut bytes = Vec::with_capacity(capacity);
        file.take(bytes_len.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| format!("failed to read CPS-2 member {path}: {error}"))?;
        if bytes.len() as u64 != bytes_len {
            return Err(format!(
                "CPS-2 member {path} extracted to {} bytes; expected {bytes_len}",
                bytes.len()
            ));
        }
        inventory.push((
            label,
            InventoryMember {
                path,
                bytes: bytes_len,
                sha256: Sha256::digest(&bytes).into(),
            },
        ));
    }
    Ok(inventory)
}

fn parse_socket_label(path: &str) -> Option<SocketLabel> {
    let basename = path.rsplit('/').next()?;
    if basename.ends_with(".key") {
        return Some(SocketLabel::Key);
    }
    let (_, suffix) = basename.rsplit_once('.')?;
    let bytes = suffix.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_digit() || !bytes[1].is_ascii_digit() {
        return None;
    }
    let slot = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
    let revision = &suffix[2..];
    if revision.eq_ignore_ascii_case("m") {
        Some(SocketLabel::MaskRom(slot))
    } else if revision
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        Some(SocketLabel::ProgramOrAudio(slot))
    } else {
        None
    }
}

fn insert_unique(
    target: &mut BTreeMap<u8, InventoryMember>,
    slot: u8,
    member: InventoryMember,
    region: &str,
) -> Result<(), String> {
    if let Some(previous) = target.insert(slot, member) {
        return Err(format!(
            "CPS-2 {region} socket {slot:02} is ambiguous; first member was {}",
            previous.path
        ));
    }
    Ok(())
}

fn validate_program_inventory(program: &BTreeMap<u8, InventoryMember>) -> Result<(), String> {
    if program.len() < 2 || program.len() > 8 {
        return Err("CPS-2 unmerged ZIP must contain 2-8 program sockets".to_owned());
    }
    for (slot, member) in program {
        if member.bytes != PROGRAM_CHIP_BYTES {
            return Err(format!(
                "CPS-2 program socket {slot:02} is {} bytes; expected {PROGRAM_CHIP_BYTES}",
                member.bytes
            ));
        }
    }
    Ok(())
}

fn validate_audio_inventory(audio: &BTreeMap<u8, InventoryMember>) -> Result<(), String> {
    if !audio.contains_key(&1) || audio.len() > 2 {
        return Err("CPS-2 unmerged ZIP requires audio socket 01 and optional 02".to_owned());
    }
    for (slot, member) in audio {
        if member.bytes != AUDIO_CHIP_BYTES {
            return Err(format!(
                "CPS-2 audio socket {slot:02} is {} bytes; expected {AUDIO_CHIP_BYTES}",
                member.bytes
            ));
        }
    }
    Ok(())
}

fn validate_mask_inventory(mask: &BTreeMap<u8, InventoryMember>) -> Result<(), String> {
    for (slot, member) in mask {
        if member.bytes < MIN_MASK_ROM_BYTES
            || member.bytes > MAX_MASK_ROM_BYTES
            || !member.bytes.is_power_of_two()
        {
            return Err(format!(
                "CPS-2 mask socket {slot:02} has unsupported size {}",
                member.bytes
            ));
        }
    }
    if !mask.contains_key(&11) || !mask.contains_key(&12) {
        return Err("CPS-2 unmerged ZIP requires QSound sample sockets 11m and 12m".to_owned());
    }
    for quartet in [[13, 15, 17, 19], [14, 16, 18, 20]] {
        let present = quartet
            .iter()
            .filter(|slot| mask.contains_key(slot))
            .count();
        if present != 0 && present != quartet.len() {
            return Err(format!(
                "CPS-2 graphics lane quartet {:?} is incomplete",
                quartet
            ));
        }
        if present == quartet.len() {
            let first = mask[&quartet[0]].bytes;
            if quartet.iter().any(|slot| mask[slot].bytes != first) {
                return Err(format!(
                    "CPS-2 graphics lane quartet {:?} has unequal chip sizes",
                    quartet
                ));
            }
        }
    }
    if ![13, 15, 17, 19].iter().all(|slot| !mask.contains_key(slot))
        && ![14, 16, 18, 20].iter().all(|slot| !mask.contains_key(slot))
    {
        return Ok(());
    }
    if [13, 15, 17, 19, 14, 16, 18, 20]
        .iter()
        .all(|slot| !mask.contains_key(slot))
    {
        return Err("CPS-2 unmerged ZIP contains no complete graphics lane quartet".to_owned());
    }
    Ok(())
}

fn append_audio_members(
    members: &mut Vec<Cps2RomMember>,
    audio: &BTreeMap<u8, InventoryMember>,
) -> Result<u64, String> {
    let first = &audio[&1];
    members.push(member_with_loads(
        first,
        vec![
            Cps2RomLoad {
                source_offset: 0,
                length: AUDIO_FIXED_BYTES,
                region: Cps2Region::AudioCpu,
                destination_offset: 0,
                transform: Cps2LoadTransform::Direct,
            },
            Cps2RomLoad {
                source_offset: AUDIO_FIXED_BYTES,
                length: first.bytes - AUDIO_FIXED_BYTES,
                region: Cps2Region::AudioCpu,
                destination_offset: AUDIO_BANKED_DESTINATION,
                transform: Cps2LoadTransform::Direct,
            },
        ],
    ));
    let mut end = AUDIO_BANKED_DESTINATION + first.bytes - AUDIO_FIXED_BYTES;
    if let Some(second) = audio.get(&2) {
        members.push(member_with_loads(
            second,
            vec![Cps2RomLoad {
                source_offset: 0,
                length: second.bytes,
                region: Cps2Region::AudioCpu,
                destination_offset: AUDIO_SECOND_DESTINATION,
                transform: Cps2LoadTransform::Direct,
            }],
        ));
        end = AUDIO_SECOND_DESTINATION + second.bytes;
    }
    Ok(end)
}

fn append_mask_members(
    members: &mut Vec<Cps2RomMember>,
    mask: &BTreeMap<u8, InventoryMember>,
) -> Result<(u64, u64), String> {
    let mut qsound_end = 0u64;
    for slot in [11, 12] {
        let member = &mask[&slot];
        members.push(member_with_loads(
            member,
            vec![Cps2RomLoad {
                source_offset: 0,
                length: member.bytes,
                region: Cps2Region::QSoundSamples,
                destination_offset: qsound_end,
                transform: Cps2LoadTransform::WordSwap16,
            }],
        ));
        qsound_end = qsound_end
            .checked_add(member.bytes)
            .ok_or_else(|| "CPS-2 QSound sample size overflow".to_owned())?;
    }

    let mut graphics_end = 0u64;
    for quartet in [[13, 15, 17, 19], [14, 16, 18, 20]] {
        if !quartet.iter().all(|slot| mask.contains_key(slot)) {
            continue;
        }
        let lane_bytes = mask[&quartet[0]].bytes;
        for (lane, slot) in quartet.iter().enumerate() {
            let member = &mask[slot];
            members.push(member_with_loads(
                member,
                vec![Cps2RomLoad {
                    source_offset: 0,
                    length: member.bytes,
                    region: Cps2Region::Graphics,
                    destination_offset: graphics_end + (lane as u64) * 2,
                    transform: Cps2LoadTransform::InterleaveWord16 {
                        stride_bytes: GFX_LANE_STRIDE,
                    },
                }],
            ));
        }
        graphics_end = graphics_end
            .checked_add(lane_bytes.saturating_mul(4))
            .ok_or_else(|| "CPS-2 graphics size overflow".to_owned())?;
    }
    Ok((graphics_end, qsound_end))
}

fn member_with_loads(member: &InventoryMember, loads: Vec<Cps2RomLoad>) -> Cps2RomMember {
    Cps2RomMember {
        member_path: member.path.clone(),
        bytes: member.bytes,
        sha256: member.sha256,
        loads,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cps2ContentManifest;
    use std::io::Write;
    use zip::write::SimpleFileOptions as FileOptions;

    #[test]
    fn qndream_shape_builds_an_encrypted_explicit_region_manifest() {
        let mut entries = vec![
            ("qndream.key", vec![0x55; 20]),
            ("tqz.01", vec![0x11; AUDIO_CHIP_BYTES as usize]),
        ];
        for name in ["tqzj.03a", "tqzj.04", "tqzj.05", "tqzj.06"] {
            entries.push((name, vec![0x22; PROGRAM_CHIP_BYTES as usize]));
        }
        for name in [
            "tqz.11m", "tqz.12m", "tqz.14m", "tqz.16m", "tqz.18m", "tqz.20m",
        ] {
            entries.push((name, vec![0x33; 0x80000]));
        }
        let archive = archive(&entries);
        let media = candidate_media("qndream", &archive);

        let manifest = infer_unmerged_region_manifest(&media).unwrap();

        assert_eq!(
            manifest.program_protection,
            Cps2ProgramProtection::EncryptedOpcodes
        );
        assert_eq!(manifest.sizes.main_cpu, 0x200000);
        assert_eq!(manifest.sizes.graphics, 0x200000);
        assert_eq!(manifest.sizes.audio_cpu, 0x28000);
        assert_eq!(manifest.sizes.qsound_samples, 0x100000);
        assert_eq!(manifest.members.len(), 11);
    }

    #[test]
    fn alternate_program_revision_and_partial_graphics_are_rejected() {
        assert_eq!(
            parse_socket_label("nested/game.03a"),
            Some(SocketLabel::ProgramOrAudio(3))
        );
        assert_eq!(
            parse_socket_label("game.13m"),
            Some(SocketLabel::MaskRom(13))
        );
        assert_eq!(parse_socket_label("game.key"), Some(SocketLabel::Key));
        assert_eq!(parse_socket_label("game.simm1"), None);

        let mut mask = BTreeMap::new();
        mask.insert(
            11,
            InventoryMember {
                path: "game.11m".to_owned(),
                bytes: 0x80000,
                sha256: [0; 32],
            },
        );
        mask.insert(
            12,
            InventoryMember {
                path: "game.12m".to_owned(),
                bytes: 0x80000,
                sha256: [0; 32],
            },
        );
        mask.insert(
            13,
            InventoryMember {
                path: "game.13m".to_owned(),
                bytes: 0x80000,
                sha256: [0; 32],
            },
        );
        assert!(
            validate_mask_inventory(&mask)
                .unwrap_err()
                .contains("incomplete")
        );
    }

    fn archive(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn candidate_media(selected_set_id: &str, archive: &[u8]) -> Cps2Media {
        let manifest = Cps2ContentManifest::new(
            selected_set_id,
            archive.len() as u64,
            Sha256::digest(archive).into(),
        )
        .unwrap();
        Cps2Media::parse_candidate_from_reader(Cursor::new(archive), &manifest).unwrap()
    }
}
