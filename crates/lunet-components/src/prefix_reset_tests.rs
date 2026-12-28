//! Reset of a game's own Wine prefix: a Steam AppID clears both session types; other games stay
//! single-directory; a partial failure is reported as an error and does not look like success.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::ComponentError;
use crate::game_config::reset_game_prefix_dirs;
use crate::maintenance::PrefixReset;
use crate::session::GuestProfile;
use crate::store::Store;
use crate::tests::scratch;

fn plant_prefix(root: &Path, profile: GuestProfile, game: &str) -> PathBuf {
    let dir = root.join("prefixes").join(format!("{}.games", profile.name())).join(game);
    fs::create_dir_all(dir.join("drive_c")).unwrap();
    fs::write(dir.join("save.dat"), format!("{}-{}", profile.name(), game).as_bytes()).unwrap();
    dir
}

fn open(root: &Path) -> Store {
    Store::open(root).unwrap()
}

fn labels(profiles: &[GuestProfile]) -> Vec<String> {
    profiles.iter().map(|p| p.name().to_string()).collect()
}

#[test]
fn steam_app_id_resets_both_own_prefixes_when_both_exist() {
    let root = scratch();
    let store = open(&root);
    let steam = plant_prefix(&root, GuestProfile::Steam, "570");
    let direct = plant_prefix(&root, GuestProfile::Vkcube, "570");
    let shared = root.join("prefixes/steam");
    fs::create_dir_all(shared.join("drive_c")).unwrap();
    fs::write(shared.join("system.reg"), b"shared").unwrap();

    let report = store.reset_prefix(GuestProfile::Steam, Some("570")).unwrap();
    assert_eq!(
        report,
        PrefixReset { reset: true, cleared: labels(&[GuestProfile::Steam, GuestProfile::Vkcube]), skipped: vec![] }
    );
    assert!(!steam.exists() && !direct.exists());
    assert_eq!(fs::read(shared.join("system.reg")).unwrap(), b"shared");
    assert!(!root.join("prefixes/.trash").exists());

    // The same rule applies when the caller is the direct-launch session type.
    let steam = plant_prefix(&root, GuestProfile::Steam, "570");
    let direct = plant_prefix(&root, GuestProfile::Vkcube, "570");
    let report = store.reset_prefix(GuestProfile::Vkcube, Some("570")).unwrap();
    assert_eq!(report.cleared, labels(&[GuestProfile::Steam, GuestProfile::Vkcube]));
    assert!(report.reset && !steam.exists() && !direct.exists());
}

#[test]
fn steam_app_id_skips_a_missing_side_and_clears_the_one_that_exists() {
    let root = scratch();
    let store = open(&root);
    let steam = plant_prefix(&root, GuestProfile::Steam, "440");
    let report = store.reset_prefix(GuestProfile::Steam, Some("440")).unwrap();
    assert_eq!(
        report,
        PrefixReset {
            reset: true,
            cleared: labels(&[GuestProfile::Steam]),
            skipped: labels(&[GuestProfile::Vkcube]),
        }
    );
    assert!(!steam.exists());
    assert!(!root.join("prefixes/vkcube.games/440").exists());

    let direct = plant_prefix(&root, GuestProfile::Vkcube, "440");
    let report = store.reset_prefix(GuestProfile::Vkcube, Some("440")).unwrap();
    assert_eq!(
        report,
        PrefixReset {
            reset: true,
            cleared: labels(&[GuestProfile::Vkcube]),
            skipped: labels(&[GuestProfile::Steam]),
        }
    );
    assert!(!direct.exists());

    let report = store.reset_prefix(GuestProfile::Steam, Some("440")).unwrap();
    assert_eq!(
        report,
        PrefixReset {
            reset: false,
            cleared: vec![],
            skipped: labels(&[GuestProfile::Steam, GuestProfile::Vkcube]),
        }
    );
}

#[test]
fn steam_app_id_partial_failure_is_an_error_and_keeps_the_failed_side() {
    let root = scratch();
    let store = open(&root);
    let steam = plant_prefix(&root, GuestProfile::Steam, "570");
    let direct = plant_prefix(&root, GuestProfile::Vkcube, "570");
    let _hold = hold_against_rename(&direct);

    let err = store.reset_prefix(GuestProfile::Steam, Some("570")).unwrap_err();
    assert!(matches!(err, ComponentError::PrefixReset(_)), "{err:?}");
    let text = err.to_string();
    assert!(text.contains("未能完成前缀重置"), "{text}");
    assert!(text.contains("已清除经 Steam 启动的前缀"), "{text}");
    assert!(text.contains("未能清除直接启动的前缀"), "{text}");
    assert!(!steam.exists(), "the successful side must stay cleared");
    assert!(direct.exists(), "the failed side must remain");
    assert_eq!(fs::read(direct.join("save.dat")).unwrap(), b"vkcube-570");
}

#[test]
fn non_app_id_game_still_resets_only_that_profile_prefix() {
    let root = scratch();
    let store = open(&root);
    let steam = plant_prefix(&root, GuestProfile::Steam, "g1");
    let direct = plant_prefix(&root, GuestProfile::Vkcube, "g1");
    assert_eq!(
        reset_game_prefix_dirs(&root, GuestProfile::Steam, "g1")
            .into_iter()
            .map(|(p, _)| p)
            .collect::<Vec<_>>(),
        vec![GuestProfile::Steam]
    );

    let report = store.reset_prefix(GuestProfile::Steam, Some("g1")).unwrap();
    assert_eq!(report, PrefixReset { reset: true, cleared: labels(&[GuestProfile::Steam]), skipped: vec![] });
    assert!(!steam.exists());
    assert_eq!(fs::read(direct.join("save.dat")).unwrap(), b"vkcube-g1");

    let report = store.reset_prefix(GuestProfile::Steam, Some("g1")).unwrap();
    assert_eq!(report, PrefixReset { reset: false, cleared: vec![], skipped: labels(&[GuestProfile::Steam]) });
    assert!(direct.exists());
}

#[test]
fn shared_prefix_reset_and_session_refusal_are_unchanged() {
    let root = scratch();
    let store = open(&root);
    let shared = root.join("prefixes/steam");
    fs::create_dir_all(shared.join("drive_c")).unwrap();
    fs::write(shared.join("system.reg"), b"shared").unwrap();
    let own = plant_prefix(&root, GuestProfile::Steam, "570");

    let report = store.reset_prefix(GuestProfile::Steam, None).unwrap();
    assert!(report.reset && !shared.exists() && own.exists());

    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::write(root.join("sessions/guest-1.json"), b"{}").unwrap();
    assert!(matches!(store.reset_prefix(GuestProfile::Steam, Some("570")), Err(ComponentError::SessionActive)));
    assert!(own.exists());
    assert!(store.reset_prefix(GuestProfile::Steam, Some("../x")).is_err());
}

/// Prevent `rename` of `dir` for the lifetime of the returned guard.
fn hold_against_rename(dir: &Path) -> RenameHold {
    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(dir.join("lock.bin"))
            .unwrap();
        RenameHold { _file: Some(file) }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let parent = dir.parent().expect("prefix has parent").to_path_buf();
        let before = fs::metadata(&parent).unwrap().permissions();
        let mut locked = before.clone();
        locked.set_mode(0o555);
        fs::set_permissions(&parent, locked).unwrap();
        RenameHold { parent: Some(parent), before: Some(before) }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = dir;
        panic!("no portable way to force a prefix rename failure on this platform");
    }
}

struct RenameHold {
    #[cfg(windows)]
    _file: Option<fs::File>,
    #[cfg(unix)]
    parent: Option<PathBuf>,
    #[cfg(unix)]
    before: Option<fs::Permissions>,
}

#[cfg(unix)]
impl Drop for RenameHold {
    fn drop(&mut self) {
        if let (Some(parent), Some(before)) = (self.parent.take(), self.before.take()) {
            let _ = fs::set_permissions(parent, before);
        }
    }
}