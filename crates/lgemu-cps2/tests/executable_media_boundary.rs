use lgemu_cps2::{
    CPS2_REGION_CONTRACT_ID, Cps2ApprovedSetProfile, Cps2BoardMedia, Cps2BoardRevision,
    Cps2ContentManifest, Cps2InputCapabilities, Cps2LoadTransform, Cps2Media, Cps2PhysicalMedia,
    Cps2ProgramProtection, Cps2Region, Cps2RegionManifest, Cps2RegionSizes, Cps2RequiredRegions,
    Cps2RomLoad, Cps2RomMember,
};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions as FileOptions;

const PROGRAM_BYTES: usize = 0x400;

#[test]
fn public_assembly_keeps_plaintext_manifest_media_physical_only() {
    let fixture = Fixture::new(Cps2ProgramProtection::PlaintextOpcodes, false);

    let board = Cps2BoardMedia::assemble(&fixture.media, &fixture.manifest).unwrap();

    assert_eq!(board.selected_set_id(), "fixture");
    assert_eq!(
        board.program_protection(),
        Cps2ProgramProtection::PlaintextOpcodes
    );
    assert_eq!(board.region_sizes().main_cpu, PROGRAM_BYTES);
    assert!(!board.has_opcode_view());
    assert_ne!(board.identity_sha256(), [0; 32]);
}

#[test]
fn approved_profile_rejects_substituted_candidate_media() {
    let approved = Fixture::new(Cps2ProgramProtection::EncryptedOpcodes, false);
    let substituted = Fixture::new(Cps2ProgramProtection::EncryptedOpcodes, true);

    let error =
        Cps2PhysicalMedia::assemble(&substituted.media, &substituted.manifest, &approved.profile)
            .unwrap_err();

    assert!(error.contains("identity does not match"), "{error}");
}

#[test]
fn approved_path_requires_complete_graphics_audio_and_qsound_coverage() {
    let fixture = Fixture::new(Cps2ProgramProtection::PlaintextOpcodes, false);
    for (member_index, label) in [
        (1, "graphics region"),
        (2, "audio CPU region"),
        (3, "QSound samples region"),
    ] {
        let mut incomplete = fixture.manifest.clone();
        incomplete.members[member_index].loads[0].length = 2;

        Cps2BoardMedia::assemble(&fixture.media, &incomplete).unwrap();
        let error =
            Cps2PhysicalMedia::assemble(&fixture.media, &incomplete, &fixture.profile).unwrap_err();

        assert!(error.contains(label), "{error}");
        assert!(error.contains("undeclared byte"), "{error}");
    }
}

#[test]
fn physical_media_debug_never_exposes_key_material() {
    let fixture = Fixture::new(Cps2ProgramProtection::EncryptedOpcodes, false);
    let debug = format!("{:?}", fixture.physical());

    assert!(!debug.contains("key_material"));
    assert!(!debug.contains("selected_key"));
    assert!(!debug.contains("90, 90, 90"));
}

struct Fixture {
    media: Cps2Media,
    manifest: Cps2RegionManifest,
    profile: Cps2ApprovedSetProfile,
}

impl Fixture {
    fn new(protection: Cps2ProgramProtection, change_content: bool) -> Self {
        let mut program = vec![0xff; PROGRAM_BYTES];
        if change_content {
            program[0x302] ^= 1;
        }
        let graphics = [0x20, 0x21, 0x22, 0x23];
        let audio = [0x30, 0x31, 0x32, 0x33];
        let qsound = [0x40, 0x41, 0x42, 0x43];
        let archive = archive(&[
            ("fixture.key", &[0x5a; 20]),
            ("program.03", &program),
            ("graphics.13m", &graphics),
            ("audio.01", &audio),
            ("qsound.11m", &qsound),
        ]);
        let content_manifest = Cps2ContentManifest::new(
            "fixture",
            archive.len() as u64,
            Sha256::digest(&archive).into(),
        )
        .unwrap();
        let media = Cps2Media::parse_candidate_from_reader(Cursor::new(archive), &content_manifest)
            .unwrap();
        let sizes = Cps2RegionSizes {
            main_cpu: program.len(),
            graphics: graphics.len(),
            audio_cpu: audio.len(),
            qsound_samples: qsound.len(),
        };
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "fixture".to_owned(),
            program_protection: protection,
            sizes,
            members: vec![
                member("program.03", &program, Cps2Region::MainCpu),
                member("graphics.13m", &graphics, Cps2Region::Graphics),
                member("audio.01", &audio, Cps2Region::AudioCpu),
                member("qsound.11m", &qsound, Cps2Region::QSoundSamples),
            ],
        };
        let profile = profile(protection, 1, media.identity().identity_sha256());
        Self {
            media,
            manifest,
            profile,
        }
    }

    fn physical(&self) -> Cps2PhysicalMedia {
        Cps2PhysicalMedia::assemble(&self.media, &self.manifest, &self.profile).unwrap()
    }
}

fn profile(
    protection: Cps2ProgramProtection,
    revision: u32,
    approved_content_identity_sha256: [u8; 32],
) -> Cps2ApprovedSetProfile {
    Cps2ApprovedSetProfile::new(
        "fixture.profile",
        revision,
        "fixture",
        approved_content_identity_sha256,
        Cps2BoardRevision::new("fixture-b-board").unwrap(),
        Cps2InputCapabilities::new(2, 6, 2, true, true).unwrap(),
        protection,
        Cps2RequiredRegions::complete(Cps2RegionSizes {
            main_cpu: PROGRAM_BYTES,
            graphics: 4,
            audio_cpu: 4,
            qsound_samples: 4,
        }),
    )
    .unwrap()
}

fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer.start_file(*name, FileOptions::default()).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn member(path: &str, bytes: &[u8], region: Cps2Region) -> Cps2RomMember {
    Cps2RomMember {
        member_path: path.to_owned(),
        bytes: bytes.len() as u64,
        sha256: Sha256::digest(bytes).into(),
        loads: vec![Cps2RomLoad {
            source_offset: 0,
            length: bytes.len() as u64,
            region,
            destination_offset: 0,
            transform: Cps2LoadTransform::Direct,
        }],
    }
}
