use super::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lunet-bind-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        tag
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn encode_leaves_plain_ids_unchanged_and_round_trips_colons() {
    assert_eq!(encode_bind_id("Hollow Knight"), "Hollow Knight");
    assert_eq!(encode_bind_id("620"), "620");
    assert_eq!(encode_bind_id("0123456789abcdef"), "0123456789abcdef");
    let encoded = encode_bind_id("Game: Edition");
    assert_eq!(encoded, ".id.Game%3A Edition");
    assert!(!encoded.contains(':'));
    assert_eq!(decode_bind_id(&encoded), "Game: Edition");
    // A literal folder whose name looks encoded is not decoded (no prefix collision).
    assert_eq!(decode_bind_id(".id.Game%3A Edition"), "Game: Edition");
    assert_eq!(decode_bind_id("Game%3A Edition"), "Game%3A Edition");
    // `%` inside an encoded id is itself escaped, so it does not collide with `%3A`.
    let mixed = encode_bind_id("100% : cool");
    assert_eq!(mixed, ".id.100%25 %3A cool");
    assert_eq!(decode_bind_id(&mixed), "100% : cool");
    assert!(!bind_id_too_long("Game: Edition"));
}

#[test]
fn planned_bind_host_aliases_only_when_host_has_a_colon() {
    let runtime = "/data/user/0/com.langame.lunet/files/guest/run";
    assert_eq!(
        planned_bind_host("/data/user/0/com.langame.lunet/files/games/Hollow Knight", runtime)
            .unwrap(),
        "/data/user/0/com.langame.lunet/files/games/Hollow Knight"
    );
    let host = "/storage/12:34/Android/data/com.langame.lunet/files/games/Title";
    let alias = planned_bind_host(host, runtime).unwrap();
    assert_eq!(
        alias,
        "/data/user/0/com.langame.lunet/files/guest/run/bind-hosts/game"
    );
    assert!(!alias.contains(':'));
    let guest = format!("/mnt/lunet/games/{}", encode_bind_id("Title"));
    let arg = proot_bind_arg(&alias, &guest).unwrap();
    assert_eq!(arg.chars().filter(|c| *c == ':').count(), 1);
    assert!(proot_bind_arg(host, &guest).is_err());
    // A runtime dir that itself contains `:` cannot host a colon-free alias.
    assert!(planned_bind_host(host, "/c:/tmp/run").is_err());
}

#[test]
fn allow_library_dir_accepts_files_dir_and_storage_roots() {
    let files = "/data/user/0/com.langame.lunet/files";
    allow_library_dir(&format!("{files}/games"), files, LibraryKind::Games).unwrap();
    allow_library_dir(&format!("{files}/epic"), files, LibraryKind::Epic).unwrap();
    allow_library_dir(
        "/storage/emulated/0/Android/data/com.langame.lunet/files/games",
        files,
        LibraryKind::Games,
    )
    .unwrap();
    allow_library_dir(
        "/storage/ABCD-EF01/Android/data/com.langame.lunet/files/epic",
        files,
        LibraryKind::Epic,
    )
    .unwrap();
}

#[test]
fn allow_library_dir_rejects_relative_dotdot_and_foreign_paths() {
    let files = "/data/user/0/com.langame.lunet/files";
    let denied = |dir: &str, kind: LibraryKind| {
        let err = allow_library_dir(dir, files, kind).unwrap_err();
        assert_eq!(err.error, LaunchError::LibraryDirNotAllowed, "{dir}");
    };
    denied("games", LibraryKind::Games);
    denied("/data/user/0/com.langame.lunet/files/../files/games", LibraryKind::Games);
    denied("/storage/../tmp/Android/data/com.langame.lunet/files/games", LibraryKind::Games);
    denied("/data/media/0/games", LibraryKind::Games);
    denied(
        "/storage/emulated/0/Android/data/other.pkg/files/games",
        LibraryKind::Games,
    );
    denied(
        "/storage/self/Android/data/com.langame.lunet/files/games",
        LibraryKind::Games,
    );
    denied(
        "/storage/emulated/0/Android/data/com.langame.lunet/files/games/Title",
        LibraryKind::Games,
    );
    denied(&format!("{files}/epic"), LibraryKind::Games);
    // Without a `/files` suffix there is no package name, so /storage/... is refused.
    let err = allow_library_dir(
        "/storage/ABCD-EF01/Android/data/com.langame.lunet/files/games",
        "/tmp/lunet-files",
        LibraryKind::Games,
    )
    .unwrap_err();
    assert_eq!(err.error, LaunchError::LibraryDirNotAllowed);
}

#[test]
fn external_volume_paths_and_unavailable_error() {
    let files = "/data/user/0/com.langame.lunet/files";
    assert!(is_external_volume_path(
        "/storage/ABCD-EF01/Android/data/com.langame.lunet/files/games/Title",
        files
    ));
    assert!(is_external_volume_path(
        "/storage/emulated/0/Android/data/com.langame.lunet/files/games/Title",
        files
    ));
    assert!(!is_external_volume_path(&format!("{files}/games/Title"), files));
    assert!(!is_external_volume_path("/tmp/games/Title", files));
    assert_eq!(
        unavailable_host_error(
            Path::new("/storage/ABCD-EF01/Android/data/com.langame.lunet/files/games/T"),
            Some(files)
        ),
        LaunchError::GameVolumeUnavailable
    );
    assert_eq!(
        unavailable_host_error(Path::new(&format!("{files}/games/T")), Some(files)),
        LaunchError::InstallDirMissing
    );
}

#[test]
fn missing_or_removed_dir_is_not_accessible() {
    let root = tmp("gone");
    let dir = root.join("game");
    fs::create_dir(&dir).unwrap();
    assert!(host_dir_accessible(&dir));
    fs::remove_dir_all(&dir).unwrap();
    assert!(!host_dir_accessible(&dir));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn colon_free_bind_host_creates_a_symlink_and_symlink_escape_is_refused() {
    let root = tmp("unix");
    // Host path with a colon, runtime without one (Unix temp paths).
    let host = root.join("games:dir");
    fs::create_dir(&host).unwrap();
    fs::write(host.join("marker"), b"ok").unwrap();
    let runtime = root.join("guest").join("run");
    fs::create_dir_all(&runtime).unwrap();
    let alias = colon_free_bind_host(
        &host.to_string_lossy().replace('\\', "/"),
        &runtime.to_string_lossy().replace('\\', "/"),
    )
    .unwrap();
    assert!(!alias.contains(':'));
    assert_eq!(fs::read(Path::new(&alias).join("marker")).unwrap(), b"ok");

    // A library dir that is a symlink pointing outside the allowed root is refused.
    let files = root.join("files");
    let games = files.join("games");
    fs::create_dir_all(&files).unwrap();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &games).unwrap();
    let err = allow_library_dir(
        &games.to_string_lossy().replace('\\', "/"),
        &files.to_string_lossy().replace('\\', "/"),
        LibraryKind::Games,
    )
    .unwrap_err();
    assert_eq!(err.error, LaunchError::LibraryDirNotAllowed);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn steam_library_roots_are_allowed_like_games_and_epic() {
    let files = "/data/user/0/com.langame.lunet/files";
    for root in [
        format!("{files}/steam"),
        "/storage/emulated/0/Android/data/com.langame.lunet/files/steam".to_string(),
        "/storage/ABCD-EF01/Android/data/com.langame.lunet/files/steam".to_string(),
    ] {
        allow_library_dir(&root, files, LibraryKind::Steam).unwrap();
    }
    // A Steam root is not a games/epic root, and the reverse is refused too.
    assert_eq!(
        allow_library_dir(&format!("{files}/steam"), files, LibraryKind::Games)
            .unwrap_err()
            .error,
        LaunchError::LibraryDirNotAllowed
    );
    assert_eq!(
        allow_library_dir(&format!("{files}/games"), files, LibraryKind::Steam)
            .unwrap_err()
            .error,
        LaunchError::LibraryDirNotAllowed
    );
    // Legacy / test-only path used by play_session validate() is not an app library root.
    assert_eq!(
        allow_library_dir("/storage/emulated/0/Steam", files, LibraryKind::Steam)
            .unwrap_err()
            .error,
        LaunchError::LibraryDirNotAllowed
    );
    assert_eq!(
        allow_library_dir(
            "/storage/self/Android/data/com.langame.lunet/files/steam",
            files,
            LibraryKind::Steam,
        )
        .unwrap_err()
        .error,
        LaunchError::LibraryDirNotAllowed
    );
}

#[test]
fn steam_external_volume_and_colon_host_follow_the_same_rules() {
    let files = "/data/user/0/com.langame.lunet/files";
    let steam = "/storage/ABCD-EF01/Android/data/com.langame.lunet/files/steam";
    assert!(is_external_volume_path(steam, files));
    assert!(is_external_volume_path(
        &format!("{steam}/steamapps/common/Game"),
        files
    ));
    assert!(!is_external_volume_path(&format!("{files}/steam"), files));
    assert_eq!(
        unavailable_host_error(Path::new(steam), Some(files)),
        LaunchError::GameVolumeUnavailable
    );
    assert_eq!(
        unavailable_host_error(Path::new(&format!("{files}/steam")), Some(files)),
        LaunchError::InstallDirMissing
    );

    // A host Steam dir whose path contains ':' is aliased under the runtime dir.
    let host = "/storage/ABCD-EF01/Android/data/com.langame.lunet/files/steam:lib";
    let alias = planned_bind_host(host, "/data/user/0/com.langame.lunet/files/guest/run").unwrap();
    assert!(!alias.contains(':'));
    assert!(alias.ends_with("/bind-hosts/game"));
    let arg = proot_bind_arg(&alias, "/opt/steam").unwrap();
    assert_eq!(arg.chars().filter(|c| *c == ':').count(), 1);
}
