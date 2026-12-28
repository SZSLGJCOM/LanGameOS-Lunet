use arcade_chd_media::{open_verified_chd_v5, ChdVerificationLimits};
use std::path::{Path, PathBuf};

const OBSERVED_CHD_PATHS: [&str; 4] = [
    "sfiii/cap-sf3-3.chd",
    "sfiii2/cap-3ga000.chd",
    "sfiii3/cap-33s-1.chd",
    "sfiii3/cap-33s-2.chd",
];

#[test]
#[ignore = "requires LANGAME_ARCADE_ROM_ROOT and performs full real-CHD verification"]
fn observed_arcade_chds_verify_and_support_bounded_logical_reads() {
    let root = std::env::var_os("LANGAME_ARCADE_ROM_ROOT")
        .map(PathBuf::from)
        .expect("set LANGAME_ARCADE_ROM_ROOT to the read-only Arcade media root");
    assert!(root.is_absolute(), "Arcade media root must be absolute");

    for relative in OBSERVED_CHD_PATHS {
        verify_one(&root.join(Path::new(relative)));
    }
}

fn verify_one(path: &Path) {
    let mut media = open_verified_chd_v5(path, &[], ChdVerificationLimits::default(), None)
        .unwrap_or_else(|error| panic!("real CHD {} failed verification: {error}", path.display()));
    let report = media.report().clone();
    assert!(report.header.parent_sha1.is_none());
    assert_eq!(report.verified_hunks, report.header.hunk_count);
    assert!(report.physical.bytes > 0);

    let mut first = [0_u8; 64];
    assert_eq!(media.read_at(0, &mut first).unwrap(), first.len());
    let mut tail = [0_u8; 64];
    let tail_offset = report
        .header
        .logical_bytes
        .saturating_sub(tail.len() as u64);
    assert_eq!(media.read_at(tail_offset, &mut tail).unwrap(), tail.len());
    println!(
        "CHD_VERIFIED path={} physical_bytes={} logical_bytes={} hunks={} combined_sha1={} physical_sha256={}",
        path.display(),
        report.physical.bytes,
        report.header.logical_bytes,
        report.verified_hunks,
        report.header.combined_sha1,
        report.physical.sha256
    );
}
