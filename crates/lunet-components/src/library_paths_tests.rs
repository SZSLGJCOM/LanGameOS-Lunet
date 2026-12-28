//! `libraryfolders.vdf` written by the Android session uses `/opt/steam` (where the session
//! binds the Steam directory); extra library folders under it must be scanned.

use std::fs;
use std::path::Path;

use crate::library;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn acf(appid: u64, name: &str) -> String {
    format!("\"AppState\" {{ \"appid\" \"{appid}\" \"name\" \"{name}\" \"StateFlags\" \"4\" \"installdir\" \"{name}\" }}")
}

#[test]
fn opt_steam_library_folders_map_back_to_the_host_dir() {
    let steam = crate::tests::scratch();
    let store = crate::tests::scratch();
    let apps = steam.join("steamapps");
    write(
        &apps.join("libraryfolders.vdf"),
        "\"libraryfolders\" { \"0\" { \"path\" \"/opt/steam\" } \"1\" { \"path\" \"/opt/steam/library2\" } \
         \"2\" { \"path\" \"/opt/steamx/evil\" } \"3\" { \"path\" \"/opt/steam/../etc\" } \"4\" { \"path\" \"/mnt/steam/old\" } }",
    );
    write(&apps.join("appmanifest_570.acf"), &acf(570, "Dota 2"));
    write(&steam.join("library2/steamapps/appmanifest_620.acf"), &acf(620, "Portal 2"));
    write(&steam.join("old/steamapps/appmanifest_440.acf"), &acf(440, "TF2"));

    let folders = library::library_folders(&steam);
    assert_eq!(
        folders,
        vec![apps.clone(), steam.join("library2/steamapps"), steam.join("old/steamapps")]
    );
    let mut ids: Vec<String> = library::scan(&steam, &store).unwrap().into_iter().map(|g| g.id).collect();
    ids.sort();
    assert_eq!(ids, ["440", "570", "620"]);
}

fn acf_with_build(appid: u64, name: &str, buildid: Option<&str>) -> String {
    let build = match buildid {
        Some(id) => format!(" \"buildid\" \"{id}\""),
        None => String::new(),
    };
    format!(
        "\"AppState\" {{ \"appid\" \"{appid}\" \"name\" \"{name}\" \"StateFlags\" \"4\" \"installdir\" \"{name}\"{build} }}"
    )
}

#[test]
fn parse_app_manifest_reads_buildid_when_present_and_ignores_blank() {
    let with_id = library::parse_app_manifest(&acf_with_build(620, "Portal 2", Some("8398072"))).unwrap();
    assert_eq!(with_id.app_id, 620);
    assert_eq!(with_id.build_id.as_deref(), Some("8398072"));

    let missing = library::parse_app_manifest(&acf_with_build(620, "Portal 2", None)).unwrap();
    assert_eq!(missing.build_id, None);

    let blank = library::parse_app_manifest(&acf_with_build(620, "Portal 2", Some("  \t "))).unwrap();
    assert_eq!(blank.build_id, None);
}

#[test]
fn find_app_manifest_returns_the_acf_buildid_for_a_known_app() {
    let steam = crate::tests::scratch();
    let apps = steam.join("steamapps");
    write(
        &apps.join("libraryfolders.vdf"),
        "\"libraryfolders\" { \"1\" { \"path\" \"/opt/steam/library2\" } }",
    );
    write(&apps.join("appmanifest_570.acf"), &acf_with_build(570, "Dota 2", Some("123")));
    write(
        &steam.join("library2/steamapps/appmanifest_620.acf"),
        &acf_with_build(620, "Portal 2", Some("8398072")),
    );
    write(&apps.join("appmanifest_440.acf"), &acf_with_build(440, "TF2", None));

    assert_eq!(
        library::find_app_manifest(&steam, 620)
            .and_then(|app| app.build_id)
            .as_deref(),
        Some("8398072")
    );
    assert_eq!(
        library::find_app_manifest(&steam, 570)
            .unwrap()
            .build_id
            .as_deref(),
        Some("123")
    );
    assert_eq!(library::find_app_manifest(&steam, 440).unwrap().build_id, None);
    assert!(library::find_app_manifest(&steam, 10).is_none());
}

#[test]
fn installed_title_uses_only_real_complete_games_from_the_selected_library() {
    let steam = crate::tests::scratch();
    let apps = steam.join("steamapps");
    write(&apps.join("libraryfolders.vdf"), r#""libraryfolders" { "1" { "path" "/opt/steam/second" } }"#);
    write(&apps.join("appmanifest_620.acf"), &acf(570, "Wrong"));
    let second = steam.join("second/steamapps");
    let install = second.join("common/Portal 2");
    write(&second.join("appmanifest_620.acf"), &acf_with_build(620, "Portal 2", Some("8398072")));
    assert!(library::installed_game(&steam, 620).is_none());
    fs::create_dir_all(&install).unwrap();
    let (path, app) = library::installed_game(&steam, 620).unwrap();
    assert_eq!(path, install.canonicalize().unwrap());
    assert_eq!(app.build_id.as_deref(), Some("8398072"));
    write(&second.join("appmanifest_620.acf"), &acf(620, "Portal 2").replace("\"4\"", "\"2\""));
    assert!(library::installed_game(&steam, 620).is_none());
    write(&second.join("appmanifest_620.acf"), &acf(620, "../outside"));
    assert!(library::installed_game(&steam, 620).is_none());
}

fn client(steam: &Path, transfers_only: bool) -> serde_json::Value {
    serde_json::to_value(library::client_snapshot(steam, &steam.join("store"), transfers_only)).unwrap()
}

#[test]
fn client_scan_uses_one_manifest_for_shelf_and_progress_across_volumes() {
    let steam = crate::tests::scratch();
    let apps = steam.join("steamapps");
    let card = steam.join("card");
    let extra = steam.join("extra");
    let local = steam.join("local");
    let paths = format!(
        r#"libraryfolders {{ 0 {{ path /opt/steam/card }} 1 {{ path "/mnt/steam/extra" }}
            2 {{ path "/opt/steam/../outside" }} 3 "{}" }}"#,
        local.to_string_lossy().replace('\\', "\\\\")
    );
    write(&apps.join("libraryfolders.vdf"), &paths);
    let manifest = |root: &Path, id: u32, flags: &str, fields: &str| {
        write(&root.join(format!("steamapps/appmanifest_{id}.acf")),
            &format!(r#"AppState {{ appid {id} name "Game {id}" StateFlags {flags} {fields} }}"#));
    };
    manifest(&steam, 11, "1026", "BytesToDownload 5000000000 BytesDownloaded 2500000000");
    manifest(&steam, 12, "1030", "LastUpdated 1700000000 BytesToDownload 400 BytesDownloaded 100 BytesToStage 900 BytesStaged 33");
    manifest(&card, 12, "1030", "BytesToDownload 400 BytesDownloaded 10");
    manifest(&card, 13, "4", "BytesToDownload 200 BytesDownloaded 200");
    manifest(&extra, 13, "6", "BytesToDownload 50 BytesDownloaded 2");
    manifest(&extra, 14, "6", "");
    manifest(&local, 15, "1", "");
    manifest(&steam, 16, "x", "BytesDownloaded -1 BytesStaged 99999999999999999999");
    manifest(&steam, 228980, "1026", "");
    manifest(&steam, 1628350, "4", "");
    manifest(&steam, 1493710, "4", "");
    manifest(&steam, 17, "6", &" ".repeat(1024 * 1024));
    write(&apps.join("appmanifest_50.acf"), "AppState { appid 51 StateFlags 1026 }");
    write(&apps.join("appmanifest_52.acf"), r#"AppState { appid 52 StateFlags 1026 name "Proton Experimental" }"#);
    let snapshot = client(&steam, false);
    let ids = |key: &str| snapshot[key].as_array().unwrap().iter()
        .map(|row| row["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(ids("games"), ["12", "13", "14"]);
    assert_eq!(ids("transfers"), ["11", "12", "14"]);
    assert_eq!(snapshot["games"][0]["lastUpdatedSeconds"], 1_700_000_000);
    let progress = &snapshot["transfers"];
    assert_eq!(progress[0]["phase"], "Downloading");
    assert_eq!(progress[0]["done"], 2_500_000_000u64);
    assert_eq!(progress[0]["total"], 5_000_000_000u64);
    assert_eq!(progress[0]["installed"], false);
    assert_eq!(progress[1]["installed"], true);
    assert_eq!(progress[1]["phase"], "Downloading");
    assert_eq!(progress[1]["name"], "Game 12");
    assert_eq!(progress[1]["done"], 100);
    assert_eq!(progress[1]["total"], 400);
    assert_eq!(progress[2]["phase"], "Pending");
    assert!(progress[2]["done"].is_null());
    let poll = client(&steam, true);
    assert_eq!(poll["transfers"], *progress);
    assert!(poll["games"].as_array().unwrap().is_empty());
    write(&steam.join("store/library/recent.json"), "{");
    let damaged = client(&steam, false);
    assert_eq!(damaged["recentUnavailable"], true);
    assert_eq!(damaged["games"], snapshot["games"]);
    fs::remove_dir_all(steam).unwrap();
}

#[test]
fn download_poll_reports_only_the_current_phase_and_ignores_stale_counters() {
    let steam = crate::tests::scratch();
    let manifest = steam.join("steamapps/appmanifest_42.acf");
    let transfers = |fields: &str| {
        write(&manifest, &format!("AppState {{ appid 42 {fields} }}"));
        client(&steam, true)["transfers"].clone()
    };
    for fields in [
        "StateFlags 4 BytesDownloaded 0 BytesToDownload 100",
        "StateFlags 1 BytesDownloaded 0 BytesToDownload 100",
        "BytesDownloaded 0 BytesToDownload 100",
        "StateFlags x BytesDownloaded 0 BytesToDownload 100",
        "StateFlags 16",
    ] {
        assert_eq!(transfers(fields), serde_json::json!([]));
    }
    let disk = transfers("StateFlags 1030 BytesDownloaded 350 BytesToDownload 350 BytesStaged 240 BytesToStage 800");
    assert_eq!(disk[0]["phase"], "Staging");
    assert_eq!(disk[0]["done"], 240);
    assert_eq!(disk[0]["total"], 800);
    for fields in ["BytesDownloaded 75 BytesToDownload 0", "BytesDownloaded 200 BytesToDownload 100",
        "BytesDownloaded 350 BytesToDownload 350 BytesStaged 800 BytesToStage 800"] {
        let row = transfers(&format!("StateFlags 1026 {fields}"));
        assert_eq!(row[0]["phase"], "Pending");
        assert!(row[0]["done"].is_null());
    }
    let unknown = transfers("StateFlags 1026 BytesToDownload 100 BytesDownloaded -1");
    assert_eq!(unknown[0]["phase"], "Downloading");
    assert!(unknown[0]["done"].is_null());
    let invalid = library::parse_app_manifest("AppState { appid 42 BytesDownloaded -1 BytesStaged 99999999999999999999 }").unwrap();
    assert_eq!((invalid.bytes_downloaded, invalid.bytes_staged), (None, None));
    fs::remove_dir_all(steam).unwrap();
}

#[test]
fn client_profile_is_a_hint_without_login_names_or_credentials() {
    let steam = crate::tests::scratch();
    let path = steam.join("config/loginusers.vdf");
    assert!(client(&steam, false)["account"].is_null());
    write(&path, r#"users {
        76561198000000001 { PersonaName One Timestamp 111 }
        76561198000000002 { AccountName Hidden PersonaName "潮汐 \"二\"" MostRecent 1 Timestamp 100 }
        76561198000000003 { PersonaName Three Timestamp 222 }
    }"#);
    let account = client(&steam, false)["account"].clone();
    assert_eq!(account, serde_json::json!({"steamId64": "76561198000000002", "personaName": "潮汐 \"二\""}));
    assert!(client(&steam, true)["account"].is_null());
    write(&path, "users { abc { MostRecent 1 } 12345678901234567 { MostRecent 1 }
        76561198000000001 { Timestamp 111 PersonaName Older }
        76561198000000002 { timestamp 222 AccountName Hidden } }");
    assert_eq!(client(&steam, false)["account"], serde_json::json!({"steamId64": "76561198000000002", "personaName": null}));
    for invalid in ["users { 76561198000000001 { PersonaName One } }", "users { 76561198000000001 { MostRecent 1 }"] {
        write(&path, invalid);
        assert!(client(&steam, false)["account"].is_null());
    }
    write(&path, &format!("users {{ 76561198000000001 {{ MostRecent 1 }} }}{}", " ".repeat(1024 * 1024)));
    assert!(client(&steam, false)["account"].is_null());
    fs::remove_dir_all(steam).unwrap();
}

#[test]
fn client_vdf_parsing_keeps_quoted_braces_and_checks_the_installed_bit() {
    let app = library::parse_app_manifest("\u{feff}AppState\u{2003}{ // comment\n APPID 44 name \"}\" StateFlags 4 }").unwrap();
    assert_eq!(app.app_id, 44);
    assert_eq!(app.name, "}");
    assert_eq!(library::parse_vdf("name \"a // b\"").unwrap().str("name"), Some("a // b"));
    let paths = library::parse_vdf(r#"libraryfolders { 0 { path "C:\\Steam" } 1 { path "D:\\Games" } }"#).unwrap();
    let folders = paths.get("libraryfolders").unwrap();
    assert_eq!(folders.get("0").unwrap().str("path"), Some(r"C:\Steam"));
    assert_eq!(folders.get("1").unwrap().str("path"), Some(r"D:\Games"));
    for tail in ["", " name", " name \"test", " } }", " name }"] {
        assert!(library::parse_app_manifest(&format!("AppState {{ appid 42 StateFlags 4{tail}")).is_err());
    }
    for (expected, flags) in [(true, &["4", "6", "1028", "1030", "4100", "1542"][..]), (false, &["0", "1", "2", "1024", "1026", "x"])] {
        for flag in flags {
            let app = library::parse_app_manifest(&format!("AppState {{ appid 42 StateFlags {flag} }}")).unwrap();
            assert_eq!(app.fully_installed, expected, "{flag}");
        }
    }
    assert!(!library::parse_app_manifest("AppState { appid 42 }").unwrap().fully_installed);
    for id in ["../42", "041", "+1", "0"] {
        assert!(library::parse_app_manifest(&format!("AppState {{ appid {id} }}")).is_err());
    }
}

#[cfg(any(unix, windows))]
#[test]
fn client_ignores_linked_manifests_and_account_directories() {
    let base = crate::tests::scratch();
    let steam = base.join("steam");
    let outside = base.join("outside");
    write(&outside.join("loginusers.vdf"), "users { 76561198000000001 { MostRecent 1 } }");
    write(&outside.join("appmanifest_8.acf"), &acf(8, "Outside"));
    write(&steam.join("steamapps/appmanifest_9.acf"), &acf(9, "Inside"));
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};
    if let Err(e) = symlink_dir(&outside, steam.join("config")) {
        if cfg!(windows) && e.raw_os_error() == Some(1314) {
            fs::remove_dir_all(base).unwrap();
            return;
        }
        panic!("{e}");
    }
    symlink_file(outside.join("appmanifest_8.acf"), steam.join("steamapps/appmanifest_8.acf")).unwrap();
    let snapshot = client(&steam, false);
    assert!(snapshot["account"].is_null());
    assert!(snapshot["transfers"].as_array().unwrap().is_empty());
    assert_eq!(snapshot["games"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["games"][0]["id"], "9");
    assert!(library::find_app_manifest(&steam, 8).is_none());
    fs::remove_dir_all(base).unwrap();
}
