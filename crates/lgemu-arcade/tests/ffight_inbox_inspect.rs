use lgemu_arcade::{ArcadeBoardId, ArcadeMedia};
use std::path::PathBuf;

fn ffight_archive_path() -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os("LANGAMEOS_CPS_FFIGHT_ROM")
            .expect("LANGAMEOS_CPS_FFIGHT_ROM must name a Final Fight ZIP archive"),
    );
    assert!(
        path.is_file(),
        "LANGAMEOS_CPS_FFIGHT_ROM must name an existing archive: {}",
        path.display()
    );
    path
}

#[test]
#[ignore = "requires LANGAMEOS_CPS_FFIGHT_ROM pointing at a legally supplied ffight ZIP"]
fn inbox_ffight_zip_inspects_and_loads_registered_layout() {
    let path = ffight_archive_path();
    let layouts = ArcadeMedia::inspect_verified_cps1_zip_layouts(&path)
        .expect("ffight CPS-1 inspection must complete");
    let ids: Vec<_> = layouts.iter().map(|layout| layout.id).collect();
    assert!(
        ids.contains(&"ffight"),
        "expected ffight among verified layouts, got {ids:?}"
    );

    let media = ArcadeMedia::from_cps1_zip_with_layout(&path, "ffight")
        .expect("explicit ffight layout must load from verified media");
    assert_eq!(media.board_id(), ArcadeBoardId::CapcomCps1);
    assert_eq!(media.layout_id(), Some("ffight"));
}
