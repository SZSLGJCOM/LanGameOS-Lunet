use lgemu_cps2::{
    CPS2_KEY_BYTES, CPS2_MAX_ARCHIVE_BYTES, Cps2ContentManifest, Cps2Media, Cps2MediaError,
};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions as FileOptions;

fn build_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn manifest(selected_set_id: &str, archive: &[u8]) -> Cps2ContentManifest {
    Cps2ContentManifest::new(
        selected_set_id,
        archive.len() as u64,
        Sha256::digest(archive).into(),
    )
    .unwrap()
}

#[test]
fn manifested_archive_produces_an_immutable_candidate_identity() {
    let key = [0x41_u8; CPS2_KEY_BYTES];
    let archive = build_archive(&[("fixture.key", &key), ("rom/program.bin", &[1, 2, 3, 4])]);
    let manifest = manifest("fixture", &archive);

    let media =
        Cps2Media::parse_candidate_from_reader(Cursor::new(archive.clone()), &manifest).unwrap();

    assert_eq!(media.selected_set_id(), "fixture");
    assert_eq!(media.selected_key_entry(), "fixture.key");
    assert_eq!(media.selected_key(), &key);
    assert_eq!(media.archive_snapshot(), archive.as_slice());
    assert_eq!(media.entry_count(), 2);
    assert_eq!(media.expanded_bytes(), 24);
    assert_eq!(media.identity().selected_set_id(), "fixture");
    assert_eq!(media.identity().archive_sha256(), manifest.archive_sha256());
    let expected_key_sha256: [u8; 32] = Sha256::digest(key).into();
    assert_eq!(media.identity().selected_key_sha256(), expected_key_sha256);
}

#[test]
fn merged_archive_selection_is_part_of_canonical_identity() {
    let parent_key = [0x11_u8; CPS2_KEY_BYTES];
    let clone_key = [0x22_u8; CPS2_KEY_BYTES];
    let archive = build_archive(&[
        ("keys/parent.key", &parent_key),
        ("keys/clone.key", &clone_key),
        ("shared/program.bin", &[0x4e, 0x71]),
    ]);

    let parent = Cps2Media::parse_candidate_from_reader(
        Cursor::new(archive.clone()),
        &manifest("parent", &archive),
    )
    .unwrap();
    let clone = Cps2Media::parse_candidate_from_reader(
        Cursor::new(archive.clone()),
        &manifest("clone", &archive),
    )
    .unwrap();

    assert_eq!(
        parent.identity().archive_sha256(),
        clone.identity().archive_sha256()
    );
    assert_ne!(
        parent.identity().identity_sha256(),
        clone.identity().identity_sha256()
    );
    assert_eq!(parent.selected_key(), &parent_key);
    assert_eq!(clone.selected_key(), &clone_key);
}

#[test]
fn unreferenced_clone_duplicate_basenames_do_not_block_parent_selection() {
    let key = [0x33_u8; CPS2_KEY_BYTES];
    let archive = build_archive(&[
        ("fixture.key", &key),
        ("one/program.bin", &[1]),
        ("two/PROGRAM.BIN", &[2]),
    ]);
    let media = Cps2Media::parse_candidate_from_reader(
        Cursor::new(archive.clone()),
        &manifest("fixture", &archive),
    )
    .unwrap();

    assert_eq!(media.selected_key_entry(), "fixture.key");
}

#[test]
fn duplicate_selected_key_basenames_are_rejected_case_insensitively() {
    let key = [0x33_u8; CPS2_KEY_BYTES];
    let archive = build_archive(&[
        ("one/fixture.key", &key),
        ("two/FIXTURE.KEY", &key),
        ("program.bin", &[1]),
    ]);
    let error = Cps2Media::parse_candidate_from_reader(
        Cursor::new(archive.clone()),
        &manifest("fixture", &archive),
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Cps2MediaError::DuplicateBasename { ref basename } if basename == "fixture.key"
    ));
}

#[test]
fn selected_set_requires_its_own_exact_twenty_byte_key() {
    let wrong_key = [0x55_u8; CPS2_KEY_BYTES - 1];
    let archive = build_archive(&[("fixture.key", &wrong_key), ("program.bin", &[1])]);
    let error = Cps2Media::parse_candidate_from_reader(
        Cursor::new(archive.clone()),
        &manifest("fixture", &archive),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Cps2MediaError::InvalidSelectedKeySize { actual: 19, .. }
    ));

    let key = [0x66_u8; CPS2_KEY_BYTES];
    let other_archive = build_archive(&[("other.key", &key), ("program.bin", &[1])]);
    let error = Cps2Media::parse_candidate_from_reader(
        Cursor::new(other_archive.clone()),
        &manifest("fixture", &other_archive),
    )
    .unwrap_err();
    assert!(matches!(error, Cps2MediaError::MissingSelectedKey { .. }));
}

#[test]
fn whole_archive_digest_is_checked_before_zip_parsing() {
    let bytes = b"not a zip";
    let manifest = Cps2ContentManifest::new("fixture", bytes.len() as u64, [0_u8; 32]).unwrap();

    let error = Cps2Media::parse_candidate_from_reader(Cursor::new(bytes), &manifest).unwrap_err();

    assert!(matches!(
        error,
        Cps2MediaError::ArchiveDigestMismatch { .. }
    ));
}

#[test]
fn manifest_rejects_noncanonical_selection_and_unbounded_sizes() {
    assert!(matches!(
        Cps2ContentManifest::new("Fixture", 1, [0_u8; 32]),
        Err(Cps2MediaError::InvalidSelectedSetId { .. })
    ));
    assert!(matches!(
        Cps2ContentManifest::new("fixture", CPS2_MAX_ARCHIVE_BYTES + 1, [0_u8; 32]),
        Err(Cps2MediaError::ManifestArchiveSizeOutOfRange { .. })
    ));
}
