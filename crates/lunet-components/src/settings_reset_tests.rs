//! 「恢复全部设置」 on the store side: reset, keep separate prefixes, undo, refuse during a session.

use std::fs;

use crate::error::ComponentError;
use crate::game_config::GameConfig;
use crate::input_profile;
use crate::session::GuestProfile;
use crate::store::Store;
use crate::tests::scratch;

#[test]
fn reset_moves_settings_aside_keeps_own_prefixes_and_can_be_undone() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let own = GameConfig { separate_prefix: true, dxvk: false, ..GameConfig::default() };
    let plain = GameConfig { vkd3d: false, ..GameConfig::default() };
    store.save_game_config(GuestProfile::Steam, "570", &own).unwrap();
    store.save_game_config(GuestProfile::Vkcube, "g1", &plain).unwrap();
    input_profile::save(&root, None, &input_profile::InputProfile::default()).unwrap();
    input_profile::save(&root, Some("570"), &input_profile::InputProfile::default()).unwrap();
    fs::create_dir_all(root.join("prefixes/steam.games/570")).unwrap();
    fs::write(root.join("prefixes/steam.games/570/save.dat"), b"save").unwrap();

    let report = store.reset_settings().unwrap();
    assert_eq!((report.game_configs, report.input_profiles, report.kept_prefixes), (2, 2, 1));
    // The game with its own prefix keeps only that, so its saves are still found.
    assert_eq!(
        store.game_config(GuestProfile::Steam, "570").unwrap(),
        Some(GameConfig { separate_prefix: true, ..GameConfig::default() })
    );
    assert_eq!(store.game_config(GuestProfile::Vkcube, "g1").unwrap(), None);
    assert!(!root.join("input").exists());
    assert_eq!(fs::read(root.join("prefixes/steam.games/570/save.dat")).unwrap(), b"save");
    assert!(store.settings_backup().unwrap().backup);

    assert!(store.restore_settings().unwrap());
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), Some(own));
    assert_eq!(store.game_config(GuestProfile::Vkcube, "g1").unwrap(), Some(plain));
    assert!(root.join("input/default.json").is_file() && root.join("input/570.json").is_file());
    assert!(!store.settings_backup().unwrap().backup);
    assert!(!store.restore_settings().unwrap());
}

#[test]
fn reset_with_nothing_stored_is_a_no_op_and_refuses_during_a_session() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    assert_eq!(store.reset_settings().unwrap(), Default::default());
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::write(root.join("sessions/guest-1.json"), b"{}").unwrap();
    assert!(matches!(store.reset_settings(), Err(ComponentError::SessionActive)));
    assert!(matches!(store.restore_settings(), Err(ComponentError::SessionActive)));
}

#[test]
fn retry_after_the_second_move_fails_preserves_the_first_restored_directory() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let own = GameConfig { separate_prefix: true, dxvk: false, ..GameConfig::default() };
    store.save_game_config(GuestProfile::Steam, "570", &own).unwrap();
    fs::create_dir(root.join("input")).unwrap();
    fs::write(root.join("input/570.json"), b"original layout").unwrap();
    let id = "a".repeat(64);
    store.reset_settings_with_id(Some(&id)).unwrap();

    // An unexpected file cannot be replaced with a directory. The games move has succeeded.
    fs::write(root.join("input"), b"keep this file").unwrap();
    assert!(store.restore_settings().is_err());
    assert_eq!(fs::read(root.join("input")).unwrap(), b"keep this file");
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), Some(own));
    assert!(store.settings_backup().unwrap().backup);

    fs::rename(root.join("input"), root.join("unrelated")).unwrap();
    fs::write(root.join("games/steam/after-restart.json"), b"new setting").unwrap();
    let reopened = Store::open(&root).unwrap();
    assert_eq!(reopened.settings_backup().unwrap().id.as_deref(), Some(id.as_str()));
    assert!(reopened.restore_settings().unwrap());
    assert_eq!(fs::read(root.join("games/steam/after-restart.json")).unwrap(), b"new setting");
    assert_eq!(fs::read(root.join("input/570.json")).unwrap(), b"original layout");
    assert!(!reopened.settings_backup().unwrap().backup);
}

#[test]
fn reset_failure_keeps_live_settings_and_the_previous_undo() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let original = GameConfig { dxvk: false, ..GameConfig::default() };
    store.save_game_config(GuestProfile::Steam, "570", &original).unwrap();
    store.reset_settings().unwrap();
    fs::create_dir_all(root.join("games/steam")).unwrap();
    fs::write(root.join("games/steam/570.json"), b"truncated").unwrap();
    assert!(matches!(store.reset_settings(), Err(ComponentError::InvalidGameConfig(_))));
    assert_eq!(fs::read(root.join("games/steam/570.json")).unwrap(), b"truncated");
    assert!(store.restore_settings().unwrap());
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), Some(original));
}

#[test]
fn a_completed_reset_replaces_the_previous_undo() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    store.save_game_config(GuestProfile::Steam, "570", &GameConfig::default()).unwrap();
    store.reset_settings().unwrap();
    let latest = GameConfig { dxvk: false, ..GameConfig::default() };
    store.save_game_config(GuestProfile::Steam, "570", &latest).unwrap();
    store.reset_settings().unwrap();
    assert!(store.restore_settings().unwrap());
    assert_eq!(store.game_config(GuestProfile::Steam, "570").unwrap(), Some(latest));
    assert!(!store.restore_settings().unwrap());
}

#[test]
fn interrupted_reset_can_be_undone_before_another_reset() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    // Simulate an interruption after moving games and before moving input.
    let pending = root.join(super::SETTINGS_WORK).join("pending");
    fs::create_dir_all(pending.join("games/steam")).unwrap();
    fs::write(pending.join("games/steam/570.json"), b"original game").unwrap();
    fs::create_dir(root.join("input")).unwrap();
    fs::write(root.join("input/default.json"), b"original layout").unwrap();
    assert!(store.settings_backup().unwrap().interrupted);
    assert!(store.reset_settings().is_err());
    assert!(store.restore_settings().unwrap());
    assert_eq!(fs::read(root.join("games/steam/570.json")).unwrap(), b"original game");
    assert_eq!(fs::read(root.join("input/default.json")).unwrap(), b"original layout");
    assert!(!store.settings_backup().unwrap().backup);
}

#[test]
fn interrupted_reset_leaves_the_previous_backup_for_a_separate_undo() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let previous = "a".repeat(64);
    fs::create_dir(root.join("input")).unwrap();
    fs::write(root.join("input/game.json"), b"first").unwrap();
    store.reset_settings_with_id(Some(&previous)).unwrap();

    let work = root.join(super::SETTINGS_WORK);
    fs::create_dir_all(work.join("pending/input")).unwrap();
    fs::write(work.join("pending/input/game.json"), b"second").unwrap();
    fs::write(work.join("pending").join(super::SETTINGS_ID), "b".repeat(64)).unwrap();
    fs::rename(root.join(super::SETTINGS_BACKUP), work.join("previous")).unwrap();

    let reopened = Store::open(&root).unwrap();
    let state = reopened.settings_backup().unwrap();
    assert!(state.backup && state.interrupted && state.id.is_none());
    assert!(reopened.restore_settings().unwrap());
    assert_eq!(fs::read(root.join("input/game.json")).unwrap(), b"second");
    let state = reopened.settings_backup().unwrap();
    assert!(!state.interrupted);
    assert_eq!(state.id, Some(previous));
    assert!(reopened.restore_settings().unwrap());
    assert_eq!(fs::read(root.join("input/game.json")).unwrap(), b"first");
}

#[test]
fn invalid_settings_id_never_consumes_live_settings_or_the_previous_backup() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    fs::create_dir(root.join("input")).unwrap();
    fs::write(root.join("input/game.json"), b"original").unwrap();
    assert!(store.reset_settings_with_id(Some("../input")).is_err());
    assert_eq!(fs::read(root.join("input/game.json")).unwrap(), b"original");

    store.reset_settings().unwrap();
    let backup = root.join(super::SETTINGS_BACKUP);
    fs::write(backup.join(super::SETTINGS_ID), "z".repeat(64)).unwrap();
    assert!(store.settings_backup().is_err());
    assert!(store.restore_settings().is_err());
    assert_eq!(fs::read(backup.join("input/game.json")).unwrap(), b"original");
}
