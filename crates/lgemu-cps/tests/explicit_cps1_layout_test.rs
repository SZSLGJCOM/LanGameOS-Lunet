use lgemu_cps::CpsCartridge;
use std::fs::File;
use std::path::PathBuf;

fn merged_cps1_archive_path() -> PathBuf {
    let path =
        PathBuf::from(std::env::var_os("LANGAMEOS_CPS_MERGED_ROM").expect(
            "LANGAMEOS_CPS_MERGED_ROM must name a legally supplied merged CPS-1 ZIP archive",
        ));
    assert!(
        path.is_file(),
        "LANGAMEOS_CPS_MERGED_ROM must name an existing archive: {}",
        path.display()
    );
    assert_eq!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("zip"),
        "LANGAMEOS_CPS_MERGED_ROM must name a ZIP archive"
    );
    path
}

#[test]
#[ignore = "requires a legally supplied LANGAMEOS_CPS_MERGED_ROM merged CPS-1 ZIP"]
fn merged_sf2_named_archive_reports_both_verified_layouts_and_loads_sf2ua_explicitly() {
    let path = merged_cps1_archive_path();
    assert_eq!(
        path.file_stem().and_then(|stem| stem.to_str()),
        Some("sf2"),
        "this evidence fixture must preserve the sf2 ZIP identity"
    );

    let layouts = CpsCartridge::inspect_verified_zip_layouts(&path)
        .expect("merged CPS-1 archive inspection must complete");
    let layout_ids = layouts.iter().map(|layout| layout.id).collect::<Vec<_>>();
    assert_eq!(layout_ids, vec!["sf2", "sf2ua"]);

    let cartridge = CpsCartridge::from_zip_with_layout(&path, "sf2ua")
        .expect("explicit sf2ua selection must not use sf2 archive identity");
    assert_eq!(cartridge.layout_id.as_deref(), Some("sf2ua"));
    assert_eq!(cartridge.board.as_deref(), Some("90629B-2"));

    let file = File::open(&path).expect("merged CPS-1 archive must open");
    let archive_bytes = file
        .metadata()
        .expect("merged CPS-1 archive metadata must be readable")
        .len();
    let from_reader =
        CpsCartridge::from_zip_reader_with_layout(&path, "sf2ua", file, archive_bytes)
            .expect("explicit reader selection must preserve the canonical sf2ua layout");
    assert_eq!(from_reader.layout_id.as_deref(), Some("sf2ua"));
    assert_eq!(from_reader.identity_digest(), cartridge.identity_digest());
}
