use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};

use lgemu_cps::research::cps1_1941::{
    Cps1ResearchProgramVectorObservation, assemble_1941_zip_reader_with_layout,
    inspect_1941_zip_reader_layouts,
};

fn research_archive_path() -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os("LANGAMEOS_CPS_1941_ROM")
            .expect("LANGAMEOS_CPS_1941_ROM must name a legally supplied CPS-1 research ZIP"),
    );
    assert!(
        path.is_file(),
        "LANGAMEOS_CPS_1941_ROM must name an existing archive: {}",
        path.display()
    );
    assert_eq!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("zip"),
        "LANGAMEOS_CPS_1941_ROM must name a ZIP archive"
    );
    path
}

fn archive_len(path: &Path) -> u64 {
    std::fs::metadata(path)
        .expect("research archive metadata must be readable")
        .len()
}

#[test]
#[ignore = "requires a legally supplied LANGAMEOS_CPS_1941_ROM local 1941 ZIP"]
fn local_1941_archive_strictly_verifies_all_research_labels_without_filename_selection() {
    let source_path = research_archive_path();
    let archive_bytes = archive_len(&source_path);

    let discovered = inspect_1941_zip_reader_layouts(
        File::open(&source_path).expect("research archive must open"),
        archive_bytes,
    )
    .expect("local archive discovery must finish");
    assert_eq!(
        discovered
            .iter()
            .map(|layout| layout.id())
            .collect::<Vec<_>>(),
        vec!["1941_e", "1941_em", "1941_u"]
    );
    assert!(
        discovered
            .iter()
            .all(|layout| layout.candidate_member_names().len() == 12),
        "each label must expose its current complete 12-member media contract"
    );

    let unrelated_identity = Path::new("unrelated-archive-name.zip");
    let mut assembled_region_digests = BTreeSet::new();
    for (layout_id, expected_vector) in [
        (
            "1941_e",
            Cps1ResearchProgramVectorObservation {
                reset_stack_pointer: 0x00ff_0cee,
                reset_program_counter: 0x0005_4c26,
            },
        ),
        (
            "1941_em",
            Cps1ResearchProgramVectorObservation {
                reset_stack_pointer: 0x00ff_0cee,
                reset_program_counter: 0x0005_7668,
            },
        ),
        (
            "1941_u",
            Cps1ResearchProgramVectorObservation {
                reset_stack_pointer: 0x00ff_0cee,
                reset_program_counter: 0x0005_7630,
            },
        ),
    ] {
        let assembly = assemble_1941_zip_reader_with_layout(
            unrelated_identity,
            layout_id,
            File::open(&source_path).expect("research archive must reopen"),
            archive_bytes,
        )
        .expect("explicit research label must not depend on the source filename");
        assert_eq!(assembly.selected_layout().id(), layout_id);
        assert_eq!(assembly.verified_member_count(), 12);
        assert_eq!(
            assembly.selected_layout().program_vector_observation(),
            expected_vector
        );
        assert_eq!(
            assembly
                .observed_program_vector()
                .expect("assembled research image must retain its reset vector"),
            expected_vector,
            "strictly assembled {layout_id} bytes must retain the audited first program-pair vector"
        );
        assembled_region_digests.insert(assembly.assembled_region_digest());
    }
    assert_eq!(
        assembled_region_digests.len(),
        3,
        "each explicit program-member group must produce distinct assembled region bytes"
    );

    let uppercase = assemble_1941_zip_reader_with_layout(
        unrelated_identity,
        "1941_E",
        File::open(&source_path).expect("research archive must reopen"),
        archive_bytes,
    )
    .expect_err("uppercase research labels must fail closed");
    assert!(uppercase.contains("canonical lowercase"), "{uppercase}");

    let unknown = assemble_1941_zip_reader_with_layout(
        unrelated_identity,
        "1941_unknown",
        File::open(&source_path).expect("research archive must reopen"),
        archive_bytes,
    )
    .expect_err("unknown research labels must fail closed");
    assert!(unknown.contains("not a known archive label"), "{unknown}");
}
