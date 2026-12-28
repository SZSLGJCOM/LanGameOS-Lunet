//! One per-game record per Steam AppID, shared by the Steam client (`steam`) and the direct
//! launch (`steamDirect`, a `vkcube` session), with the old direct-launch record read and carried.

use std::fs;
use std::path::Path;

use crate::game_config::{GameConfig, TranslatorChoice, TranslatorPreset};
use crate::manifest::Slot;
use crate::session::GuestProfile;
use crate::store::Store;
use crate::tests::scratch;

/// Writes `games/<profile>/<game>.json` the way the store did before the AppID record was shared.
fn write_legacy(root: &Path, profile: &str, game: &str, config: &GameConfig) {
    let dir = root.join("games").join(profile);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{game}.json")), serde_json::to_vec_pretty(config).unwrap()).unwrap();
}

fn direct_settings() -> GameConfig {
    GameConfig {
        translator: TranslatorChoice::Box64,
        dxvk: false,
        separate_prefix: true,
        env: [("DXVK_HUD".to_owned(), "fps".to_owned())].into(),
        resolution: Some("1280x720".to_owned()),
        ..GameConfig::default()
    }
}

#[test]
fn steam_card_and_direct_launch_read_the_same_record() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let card = GameConfig { preset: TranslatorPreset::Performance, separate_prefix: true, ..GameConfig::default() };
    store.save_game_config(GuestProfile::Steam, "570", &card).unwrap();
    assert_eq!(store.game_config(GuestProfile::Vkcube, "570").unwrap(), Some(card.clone()));
    assert!(root.join("games/steam/570.json").is_file());
    assert!(!root.join("games/vkcube/570.json").exists());

    // A save through the direct-launch side lands in the same single record.
    let direct = GameConfig { vkd3d: false, ..card };
    store.save_game_config(GuestProfile::Vkcube, "570", &direct).unwrap();
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), Some(direct.clone()));
    assert_eq!(store.game_config(GuestProfile::Vkcube, "570").unwrap(), Some(direct));
    assert!(!root.join("games/vkcube/570.json").exists());
}

#[test]
fn legacy_direct_record_is_read_by_both_until_saved() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    write_legacy(&root, "vkcube", "620", &direct_settings());
    // Fallback read from both entries; reading never moves or rewrites anything.
    assert_eq!(store.game_config(GuestProfile::Steam, "620").unwrap(), Some(direct_settings()));
    assert_eq!(store.game_config(GuestProfile::Vkcube, "620").unwrap(), Some(direct_settings()));
    assert!(root.join("games/vkcube/620.json").is_file());
    assert!(!root.join("games/steam/620.json").exists());
}

#[test]
fn saving_migrates_the_legacy_record_without_losing_fields() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    write_legacy(&root, "vkcube", "620", &direct_settings());
    // GameSettingsSheet's read-modify-write from the Steam card.
    let mut config = store.game_config(GuestProfile::Steam, "620").unwrap().unwrap();
    config.preset = TranslatorPreset::Stable;
    store.save_game_config(GuestProfile::Steam, "620", &config).unwrap();

    let expected = GameConfig { preset: TranslatorPreset::Stable, ..direct_settings() };
    assert_eq!(store.game_config(GuestProfile::Vkcube, "620").unwrap(), Some(expected.clone()));
    assert_eq!(store.game_config(GuestProfile::Steam, "620").unwrap(), Some(expected));
    assert!(root.join("games/steam/620.json").is_file());
    assert!(!root.join("games/vkcube/620.json").exists());
}

#[test]
fn shared_record_wins_and_the_legacy_one_is_kept_until_removed() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let card = GameConfig { preset: TranslatorPreset::Compatibility, ..GameConfig::default() };
    store.save_game_config(GuestProfile::Steam, "570", &card).unwrap();
    write_legacy(&root, "vkcube", "570", &direct_settings());
    assert_eq!(store.game_config(GuestProfile::Vkcube, "570").unwrap(), Some(card.clone()));

    // A save over an existing shared record does not touch the legacy file.
    let changed = GameConfig { vkd3d: false, ..card };
    store.save_game_config(GuestProfile::Vkcube, "570", &changed).unwrap();
    assert!(root.join("games/vkcube/570.json").is_file());
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), Some(changed));

    // 「恢复默认」 removes both, so the old record does not come back.
    store.remove_game_config(GuestProfile::Steam, "570").unwrap();
    assert!(!root.join("games/steam/570.json").exists());
    assert!(!root.join("games/vkcube/570.json").exists());
    assert_eq!(store.game_config(GuestProfile::Vkcube, "570").unwrap(), None);
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), None);
}

#[test]
fn rootfs_pins_stay_with_their_session_type() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let legacy = GameConfig { components: [(Slot::Rootfs, "rootfs-b".to_owned())].into(), ..GameConfig::default() };
    write_legacy(&root, "vkcube", "620", &legacy);
    // The Steam client boots its own rootfs variant: the direct launch's pin is not in its view.
    let steam = store.game_config(GuestProfile::Steam, "620").unwrap().unwrap();
    assert!(steam.components.is_empty());

    // Saved from the Steam side, the record still carries the direct launch's pin.
    let card = GameConfig { components: [(Slot::RootfsSteam, "steam-b".to_owned())].into(), ..steam };
    store.save_game_config(GuestProfile::Steam, "620", &card).unwrap();
    assert_eq!(store.game_config(GuestProfile::Steam, "620").unwrap(), Some(card));
    let direct = store.game_config(GuestProfile::Vkcube, "620").unwrap().unwrap();
    assert_eq!(direct.components, [(Slot::Rootfs, "rootfs-b".to_owned())].into());
}

#[test]
fn ids_that_are_not_app_ids_stay_per_session_type() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let config = GameConfig { preset: TranslatorPreset::Performance, ..GameConfig::default() };
    for game in ["Hollow", "0570", "0", "570x"] {
        store.save_game_config(GuestProfile::Vkcube, game, &config).unwrap();
        assert_eq!(store.game_config(GuestProfile::Steam, game).unwrap(), None, "{game}");
        assert!(root.join(format!("games/vkcube/{game}.json")).is_file(), "{game}");
    }
    // The desktop session type never shares a record.
    store.save_game_config(GuestProfile::Desktop, "730", &config).unwrap();
    assert_eq!(store.game_config(GuestProfile::Steam, "730").unwrap(), None);
    assert!(root.join("games/desktop/730.json").is_file());
}

#[test]
fn sub_native_render_scale_pairs_cas_sharpening_unless_overridden() {
    let sub = GameConfig { render_scale: Some(75), ..GameConfig::default() };
    let env: std::collections::BTreeMap<_, _> = sub.env_for(None).into_iter().collect();
    assert_eq!(env.get("LUNET_GUEST_RENDER_SCALE").map(String::as_str), Some("0.75"));
    assert_eq!(env.get("LUNET_PRESENT_SHARPEN").map(String::as_str), Some("0.55"));

    let native = GameConfig { render_scale: Some(100), ..GameConfig::default() };
    let env_native: std::collections::BTreeMap<_, _> = native.env_for(None).into_iter().collect();
    assert_eq!(env_native.get("LUNET_GUEST_RENDER_SCALE").map(String::as_str), Some("1.00"));
    assert_eq!(env_native.get("LUNET_PRESENT_SHARPEN"), None);

    let custom = GameConfig {
        render_scale: Some(75),
        env: [("LUNET_PRESENT_SHARPEN".to_owned(), "0".to_owned())].into(),
        ..GameConfig::default()
    };
    let env_custom: std::collections::BTreeMap<_, _> = custom.env_for(None).into_iter().collect();
    assert_eq!(env_custom.get("LUNET_PRESENT_SHARPEN").map(String::as_str), Some("0"));
}
