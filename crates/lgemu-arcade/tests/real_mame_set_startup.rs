use lgemu_arcade::{ArcadeMedia, verify_sf2_playability_evidence};
use std::path::PathBuf;

#[test]
#[ignore = "requires a legally supplied LANGAME_CPS1_MAME_ROM_ROOT containing sf2.zip"]
fn registered_real_sf2_mame_set_reaches_active_fight_evidence() {
    let root = PathBuf::from(
        std::env::var_os("LANGAME_CPS1_MAME_ROM_ROOT")
            .expect("LANGAME_CPS1_MAME_ROM_ROOT must name the real CPS-1 MAME-set directory"),
    );
    let media = ArcadeMedia::from_mame_set(&root, "sf2")
        .unwrap_or_else(|error| panic!("real SF2 MAME-compatible set failed admission: {error}"));
    let mut machine = media
        .into_machine()
        .unwrap_or_else(|error| panic!("real SF2 set failed machine construction: {error}"));

    let evidence = verify_sf2_playability_evidence(&mut machine).unwrap_or_else(|error| {
        panic!("real SF2 MAME-compatible set failed active-fight evidence: {error}")
    });

    assert_eq!(machine.media_layout_id(), Some("sf2"));
    assert!(evidence.coin_changed_guest_observation);
    assert!(evidence.start_changed_guest_observation);
    assert!(evidence.action_changed_guest_observation);
    assert_eq!(evidence.active_fight_frames, 180);
    assert!(evidence.gameplay_frame_hashes >= 30);
    assert!(evidence.audio_active_frames >= 30);
}
