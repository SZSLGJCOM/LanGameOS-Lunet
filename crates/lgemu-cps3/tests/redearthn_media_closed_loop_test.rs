use arcade_set_media::ArcadeSetResolveLimits;
use lgemu_cps3::{CPS3_REDEARTHN_RESEARCH_SET_ID, redearthn_research_board_manifest};
use std::path::PathBuf;

#[test]
fn redearthn_research_manifest_is_well_formed() {
    let manifest = redearthn_research_board_manifest().expect("redearthn manifest");
    assert_eq!(manifest.selected_set_id(), CPS3_REDEARTHN_RESEARCH_SET_ID);
    assert_eq!(
        manifest.arcade_set_manifest().selected_set_id,
        CPS3_REDEARTHN_RESEARCH_SET_ID
    );
    assert!(
        !manifest.arcade_set_manifest().roms.is_empty(),
        "redearthn must declare ROM members"
    );
}

#[test]
#[ignore = "requires LANGAMEOS_CPS3_MEDIA_ROOT; inbox redearth.zip currently lacks no-cd SIMMs"]
fn redearthn_resolve_from_inbox_reports_media_gap_or_assembles() {
    let root = PathBuf::from(std::env::var("LANGAMEOS_CPS3_MEDIA_ROOT").expect("media root"));
    let manifest = redearthn_research_board_manifest().expect("redearthn manifest");
    match manifest
        .resolve_from_media_root(&root, ArcadeSetResolveLimits::default(), |_, _, _| false)
    {
        Ok(installed) => {
            let _views = installed
                .prepare_program_views()
                .expect("redearthn program views");
            eprintln!("ok redearthn assembled from {}", root.display());
        }
        Err(error) => {
            let message = error.to_string();
            assert!(
                message.contains("missing")
                    || message.contains("SIMM")
                    || message.contains("member")
                    || message.contains("flash")
                    || message.contains("not found")
                    || message.contains("resolve")
                    || message.contains("Required")
                    || message.contains("absent"),
                "unexpected resolve error: {message}"
            );
            eprintln!("expected media gap for redearthn: {message}");
        }
    }
}
