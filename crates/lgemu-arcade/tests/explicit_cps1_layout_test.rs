use lgemu_arcade::{ArcadeBoardId, ArcadeMedia};
use std::fs::File;
use std::io::Cursor;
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
    path
}

#[test]
#[ignore = "requires a legally supplied LANGAMEOS_CPS_MERGED_ROM merged CPS-1 ZIP"]
fn product_cps1_route_inspects_and_loads_sf2ua_without_using_sf2_archive_identity() {
    let path = merged_cps1_archive_path();
    assert_eq!(
        path.file_stem().and_then(|stem| stem.to_str()),
        Some("sf2"),
        "this evidence fixture must preserve the sf2 ZIP identity"
    );

    let layouts = ArcadeMedia::inspect_verified_cps1_zip_layouts(&path)
        .expect("product CPS-1 inspection must complete");
    assert_eq!(
        layouts.iter().map(|layout| layout.id).collect::<Vec<_>>(),
        vec!["sf2", "sf2ua"]
    );

    let media = ArcadeMedia::from_cps1_zip_with_layout(&path, "sf2ua")
        .expect("explicit product CPS-1 route must admit verified sf2ua media");
    assert_eq!(media.board_id(), ArcadeBoardId::CapcomCps1);
    assert_eq!(media.layout_id(), Some("sf2ua"));

    let file = File::open(&path).expect("merged CPS-1 archive must open");
    let archive_bytes = file
        .metadata()
        .expect("merged CPS-1 archive metadata must be readable")
        .len();
    let reader_media =
        ArcadeMedia::from_cps1_zip_reader_with_layout(&path, "sf2ua", file, archive_bytes)
            .expect("explicit product reader route must admit verified sf2ua media");
    assert_eq!(reader_media.board_id(), ArcadeBoardId::CapcomCps1);
    assert_eq!(reader_media.layout_id(), Some("sf2ua"));

    let error = ArcadeMedia::from_cps1_zip_reader_with_layout(
        &path,
        "SF2UA",
        Cursor::new(Vec::<u8>::new()),
        0,
    )
    .expect_err("non-canonical explicit layout IDs must fail before reader parsing");
    assert_eq!(
        error,
        "Requested CPS layout must use a registered canonical lowercase layout ID"
    );
}
