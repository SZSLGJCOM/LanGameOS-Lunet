use super::*;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn pe(machine: u16) -> Vec<u8> {
    let mut image = vec![0u8; 0x80];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    image[0x40..0x44].copy_from_slice(b"PE\0\0");
    image[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
    image
}

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lunet-titles-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, rel: &str, bytes: &[u8]) {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn item(&self, file: &str, value: serde_json::Value) {
        self.file(&format!("Manifests/{file}"), value.to_string().as_bytes());
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn code(r: Result<TitleLaunch, DirectLaunchError>) -> &'static str {
    r.unwrap_err().kind.code()
}

#[test]
fn local_folders_list_and_resolve_with_the_steam_exe_heuristic() {
    let t = Tmp::new("local");
    t.file("Hollow/Hollow.exe", &pe(0x8664));
    t.file("Hollow/UnityCrashHandler64.exe", &pe(0x8664));
    t.file("Old/bin/old.exe", &pe(0x014c));
    t.file("Empty/readme.txt", b"x");
    t.file("Guarded/EasyAntiCheat/x.txt", b"x");
    t.file("Guarded/Guarded.exe", &pe(0x8664));
    t.file(".hidden/x.exe", &pe(0x8664));
    t.file("loose.exe", &pe(0x8664));

    let scan = scan_local(&t.0);
    let ids: Vec<&str> = scan.games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["Empty", "Guarded", "Hollow", "Old"], "files and dot folders are not games");
    let hollow = &scan.games[2];
    assert!(hollow.launchable);
    assert_eq!(hollow.source, TitleSource::Local);
    assert_eq!(hollow.exe.as_deref(), Some("Hollow.exe"));
    assert_eq!(scan.games[3].machine, Some(PeMachine::I386), "32-bit is listed; Wine arch is checked at launch");
    assert_eq!(scan.games[0].error, Some("exe_not_found"));
    assert_eq!(scan.games[1].error, Some("anti_cheat"));

    let launch = resolve(TitleSource::Local, &t.0, "Hollow").unwrap();
    assert_eq!(launch.install_dir, t.0.join("Hollow").to_string_lossy());
    assert_eq!(launch.target.exe, "Hollow.exe");
    assert_eq!(code(resolve_local(&t.0, "Missing")), "app_not_installed");
    for bad in ["", "..", ".hidden", "a/b", "a\\b"] {
        assert_eq!(code(resolve_local(&t.0, bad)), "manifest_invalid", "{bad:?}");
    }
    assert!(scan_local(&t.0.join("none")).games.is_empty());
    let row = serde_json::to_value(hollow).unwrap();
    assert_eq!(row["source"], "local");
    assert!(row.get("namespace").is_none() && row.get("catalogItemId").is_none());
    assert_eq!(row["installDir"], json!(t.0.join("Hollow").to_string_lossy()));
}

fn nuclear() -> serde_json::Value {
    json!({
        "FormatVersion": 0,
        "bIsIncompleteInstall": false,
        "LaunchCommand": "",
        "LaunchExecutable": "Bin\\nuclearthrone.exe",
        "bIsApplication": true,
        "bIsExecutable": true,
        "bRequiresAuth": true,
        "bCanRunOffline": true,
        "AppName": "Turaco",
        "DisplayName": "Nuclear Throne",
        "InstallLocation": "D:\\Epic Games\\NuclearThrone",
        "MandatoryAppFolderName": "NuclearThrone",
        "OwnershipToken": "false"
    })
}

#[test]
fn epic_manifest_maps_install_location_to_the_copied_folder() {
    let t = Tmp::new("epic");
    t.item("0B5B.item", nuclear());
    t.file("NuclearThrone/Bin/nuclearthrone.exe", &pe(0x8664));
    t.file("NuclearThrone/Bin/other_bigger_game.exe", &pe(0x8664));
    let launch = resolve(TitleSource::Epic, &t.0, "Turaco").unwrap();
    assert_eq!(launch.title, "Nuclear Throne");
    assert_eq!(launch.target.exe, "Bin/nuclearthrone.exe", "LaunchExecutable wins over the heuristic");
    assert_eq!(launch.install_dir, t.0.join("NuclearThrone").to_string_lossy());
    let scan = scan_epic(&t.0);
    assert_eq!(scan.games.len(), 1);
    assert!(scan.games[0].launchable);
    assert_eq!(serde_json::to_value(&scan.games[0]).unwrap()["source"], "epic");
    assert_eq!(code(resolve_epic(&t.0, "Other")), "app_not_installed");
    assert!(scan_epic(&t.0.join("none")).games.is_empty());
}

#[test]
fn epic_catalog_identity_stays_with_the_selected_manifest() {
    let t = Tmp::new("epic-identity");
    t.file("NuclearThrone/Bin/nuclearthrone.exe", &pe(0x8664));
    let mut first = nuclear();
    first["CatalogNamespace"] = json!("studio");
    first["CatalogItemId"] = json!("base");
    first["bCanRunOffline"] = json!(false);
    t.item("a.item", first.clone());
    let mut other = first.clone();
    other["CatalogItemId"] = json!("other");
    t.item("b.item", other);
    let scan = scan_epic(&t.0);
    assert_eq!(scan.games.len(), 1);
    let row = serde_json::to_value(&scan.games[0]).unwrap();
    assert_eq!(row["id"], "Turaco");
    assert_eq!(row["namespace"], "studio");
    assert_eq!(row["catalogItemId"], "base");
    assert_eq!(row["error"], "launcher_required");

    first["bCanRunOffline"] = json!(true);
    first["CatalogItemId"] = json!(42);
    t.item("a.item", first);
    let scan = scan_epic(&t.0);
    assert!(scan.games[0].launchable);
    assert!(scan.games[0].namespace.is_none() && scan.games[0].catalog_item_id.is_none());
}

#[test]
fn epic_falls_back_to_the_mandatory_folder_and_the_heuristic() {
    let t = Tmp::new("epic-fallback");
    let mut item = nuclear();
    item["InstallLocation"] = json!("E:/Games/Renamed");
    item["LaunchExecutable"] = json!("data.bundle");
    t.item("a.item", item);
    t.file("NuclearThrone/data.bundle", b"not a pe");
    t.file("NuclearThrone/NuclearThrone.exe", &pe(0x8664));
    let launch = resolve_epic(&t.0, "Turaco").unwrap();
    assert_eq!(launch.target.exe, "NuclearThrone.exe");
}

#[test]
fn epic_refusals_carry_stable_codes() {
    let cases: Vec<(&str, serde_json::Value, &str)> = vec![
        ("incomplete", json!({"bIsIncompleteInstall": true}), "install_incomplete"),
        ("online", json!({"bCanRunOffline": false}), "launcher_required"),
        ("token", json!({"OwnershipToken": "true"}), "launcher_required"),
        ("traversal", json!({"LaunchExecutable": "..\\..\\evil.exe"}), "manifest_invalid"),
        ("missing-exe", json!({"LaunchExecutable": "Bin/gone.exe"}), "exe_not_found"),
        ("bad-folder", json!({"InstallLocation": "D:\\..", "MandatoryAppFolderName": ""}), "manifest_invalid"),
        ("absent", json!({"InstallLocation": "D:\\Epic\\Elsewhere", "MandatoryAppFolderName": "Elsewhere"}), "install_dir_missing"),
        ("bad-id", json!({"AppName": "../x"}), "manifest_invalid"),
    ];
    for (tag, patch, expected) in cases {
        let t = Tmp::new(&format!("epic-{tag}"));
        let mut item = nuclear();
        for (k, v) in patch.as_object().unwrap() {
            item[k] = v.clone();
        }
        t.file("NuclearThrone/Bin/nuclearthrone.exe", &pe(0x8664));
        let parsed = EpicItem::parse(&item.to_string()).unwrap();
        assert_eq!(code(resolve_epic_item(&t.0, &parsed)), expected, "{tag}");
    }
    let t = Tmp::new("epic-eac");
    t.item("a.item", nuclear());
    t.file("NuclearThrone/Bin/nuclearthrone.exe", &pe(0x8664));
    t.file("NuclearThrone/EasyAntiCheat/Settings.json", b"{}");
    assert_eq!(code(resolve_epic(&t.0, "Turaco")), "anti_cheat");
}

#[test]
fn epic_scan_skips_dlc_reports_bad_manifests_and_never_follows_the_windows_path() {
    let t = Tmp::new("epic-scan");
    t.item("1.item", nuclear());
    let mut dlc = nuclear();
    dlc["AppName"] = json!("TuracoDlc");
    dlc["bIsExecutable"] = json!(false);
    t.item("2.item", dlc);
    t.item("3.item", nuclear()); // duplicate AppName: first file wins
    t.file("Manifests/4.item", b"{not json");
    t.file("Manifests/notes.txt", b"x");
    let mut bom = String::from("\u{feff}");
    let mut other = nuclear();
    other["AppName"] = json!("Other");
    other["InstallLocation"] = json!("/abs/elsewhere/NuclearThrone");
    bom.push_str(&other.to_string());
    t.file("Manifests/5.ITEM", bom.as_bytes());
    let scan = scan_epic(&t.0);
    let ids: Vec<&str> = scan.games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["Turaco", "Other"]);
    assert_eq!(scan.invalid.len(), 1, "{:?}", scan.invalid);
    assert!(scan.invalid[0].starts_with("4.item"));
    // No copy of the game: listed, not launchable, and the manifest's own path is not used.
    assert_eq!(scan.games[1].error, Some("install_dir_missing"));
    assert_eq!(scan.games[1].install_dir, t.0.join("NuclearThrone").to_string_lossy());
}

#[test]
fn target_at_refuses_non_pe_and_symlinked_or_unsafe_paths() {
    let t = Tmp::new("target-at");
    t.file("G/bin/g.exe", &pe(0x014c));
    t.file("G/bin/text.exe", b"hello");
    let g = t.0.join("G");
    assert_eq!(crate::direct_launch::target_at(&g, "bin/g.exe").map(|x| x.machine), Some(PeMachine::I386));
    for rel in ["bin/text.exe", "bin/none.exe", "../G/bin/g.exe", "bin//g.exe", "bin"] {
        assert!(crate::direct_launch::target_at(&g, rel).is_none(), "{rel}");
    }
}

/// The exact file Kotlin `LaunchArgsFile.encode` writes for [`fixture_args`] (LocalGameImportTest).
const ARGS_FILE: &str = r#"{"args":["-windowed","C:\\Games\\My \"Best\" Game","--name=a b","$(rm -rf /);`x`",""]}"#;

fn fixture_args() -> Vec<String> {
    ["-windowed", r#"C:\Games\My "Best" Game"#, "--name=a b", "$(rm -rf /);`x`", ""].map(String::from).to_vec()
}

#[test]
fn local_title_comes_from_the_exe_version_strings_then_the_folder_name() {
    use pe_version::tests::game_exe;
    let t = Tmp::new("pe-title");
    t.file("Celeste Folder/Celeste.exe", &game_exe(&[("ProductName", "Unity"), ("FileDescription", "Celeste")]));
    t.file("Plain/Plain.exe", &pe(0x8664));
    t.file("Generic/Game.exe", &game_exe(&[("ProductName", "Game")]));
    assert_eq!(resolve_local(&t.0, "Celeste Folder").unwrap().title, "Celeste");
    assert_eq!(resolve_local(&t.0, "Plain").unwrap().title, "Plain");
    assert_eq!(resolve_local(&t.0, "Generic").unwrap().title, "Generic");
    let scan = scan_local(&t.0);
    let rows: Vec<(&str, &str)> = scan.games.iter().map(|g| (g.id.as_str(), g.title.as_str())).collect();
    assert_eq!(rows, [("Celeste Folder", "Celeste"), ("Generic", "Generic"), ("Plain", "Plain")]);
}

#[test]
fn local_launch_args_come_from_the_import_file_and_bad_files_refuse() {
    let t = Tmp::new("args");
    t.file("G/g.exe", &pe(0x8664));
    let args = || launch_args(TitleSource::Local, &t.0, "G");
    assert_eq!(args(), Ok(Vec::new()));
    t.file(".lunet-launch/G.json", ARGS_FILE.as_bytes());
    assert_eq!(args(), Ok(fixture_args()));
    assert!(resolve_local(&t.0, "G").is_ok());
    let scan = scan_local(&t.0);
    assert_eq!(scan.games.len(), 1, "the argument folder is not a game");
    assert!(scan.games[0].launchable);
    let too_many = serde_json::json!({ "args": vec!["x"; MAX_ARGS + 1] }).to_string();
    let too_long = serde_json::json!({ "args": ["x".repeat(MAX_ARG_LEN + 1)] }).to_string();
    for bad in ["{", r#"{"args":"-x"}"#, r#"{"args":["a\u0000b"]}"#, too_many.as_str(), too_long.as_str()] {
        t.file(".lunet-launch/G.json", bad.as_bytes());
        assert_eq!(resolve_local(&t.0, "G").unwrap_err().kind, DirectLaunchErrorKind::ManifestInvalid, "{bad}");
        assert_eq!(args().unwrap_err().kind, DirectLaunchErrorKind::ManifestInvalid, "{bad}");
        assert_eq!(scan_local(&t.0).games[0].error, Some("manifest_invalid"));
    }
}

fn hollow_with_helper(tag: &str) -> Tmp {
    let t = Tmp::new(tag);
    t.file("Hollow/Hollow.exe", &pe(0x8664));
    t.file("Hollow/UnityCrashHandler64.exe", &pe(0x8664));
    t
}

#[test]
fn local_exe_choice_survives_rescan_and_preserves_launch_arguments() {
    let t = hollow_with_helper("explicit-rescan");
    t.file(".lunet-launch/Hollow.json", ARGS_FILE.as_bytes());
    t.file("Hollow/Bin/Game.exe", &pe(0x014c));
    t.file("Other/readme.txt", b"");
    assert_eq!(local_exe(&t.0, "Hollow").unwrap(), None);
    assert_eq!(resolve_local(&t.0, "Hollow").unwrap().target.exe, "Hollow.exe");
    set_local_exe(&t.0, "Hollow", r"Bin\Game.exe").unwrap();
    assert_eq!(fs::read_to_string(t.0.join(".lunet-launch/Hollow.exe.json")).unwrap(), r#"{"exe":"Bin/Game.exe"}"#);
    assert!(!t.0.join("Hollow/Hollow.exe.json").exists());
    let scan = scan_local(&t.0);
    assert_eq!(scan.games[0].exe.as_deref(), Some("Bin/Game.exe"));
    assert_eq!(scan.games[0].machine, Some(PeMachine::I386));
    assert!(scan.games[0].launchable);
    assert_eq!(scan.games[1].error, Some("exe_not_found"));
    assert_eq!(resolve_local(&t.0, "Hollow").unwrap().target.exe, "Bin/Game.exe");
    assert_eq!(launch_args(TitleSource::Local, &t.0, "Hollow").unwrap(), fixture_args());
    assert_eq!(fs::read(t.0.join(".lunet-launch/Hollow.json")).unwrap(), ARGS_FILE.as_bytes());
    t.file("Hollow/EasyAntiCheat/x.txt", b"");
    assert_eq!(scan_local(&t.0).games[0].error, Some("anti_cheat"));
}

#[test]
fn invalid_executable_choices_leave_the_library_untouched() {
    let t = hollow_with_helper("invalid-exe");
    t.file("Hollow/stub.exe", b"MZ");
    for (id, exe, expected) in [
        ("../x", "Hollow.exe", "manifest_invalid"),
        (".hidden", "Hollow.exe", "manifest_invalid"),
        ("Missing", "Hollow.exe", "app_not_installed"),
        ("Hollow", "../Hollow.exe", "manifest_invalid"),
        ("Hollow", "bin/../../outside.exe", "manifest_invalid"),
        ("Hollow", "plain.txt", "manifest_invalid"),
        ("Hollow", "gone.exe", "exe_not_found"),
        ("Hollow", "stub.exe", "exe_not_found"),
    ] {
        assert_eq!(set_local_exe(&t.0, id, exe).unwrap_err().kind.code(), expected, "{id}/{exe}");
    }
    assert!(!t.0.join(LOCAL_LAUNCH_DIR).exists());
    set_local_exe(&t.0, "Hollow", "UnityCrashHandler64.exe").unwrap();
    assert!(set_local_exe(&t.0, "Hollow", "stub.exe").is_err());
    assert_eq!(local_exe(&t.0, "Hollow").unwrap().as_deref(), Some("UnityCrashHandler64.exe"));
    fs::remove_file(t.0.join("Hollow/UnityCrashHandler64.exe")).unwrap();
    assert_eq!(code(resolve_local(&t.0, "Hollow")), "exe_not_found");
    assert_eq!(scan_local(&t.0).games[0].error, Some("exe_not_found"));
}

#[test]
fn windows_command_lines_split_like_command_line_to_argv() {
    assert_eq!(split_command_line(r#"-a "b c" d\"e"#), ["-a", "b c", "d\"e"]);
    assert_eq!(
        split_command_line(r#"  "C:\Program Files\x"  \\server\share "a\\" "" x"#),
        [r"C:\Program Files\x", r"\\server\share", "a\\", "", "x"]
    );
    assert_eq!(split_command_line(r#""say ""hi""" tail"#), [r#"say "hi""#, "tail"]);
    assert_eq!(split_command_line(r#"a\\\"b"#), [r#"a\"b"#]);
    assert!(split_command_line(" \t ").is_empty());
    assert_eq!(
        epic_args(r#"-SaveToUserDir -AUTH_PASSWORD=x -epicapp=Turaco -EpicPortal "-lang=zh CN""#).unwrap(),
        ["-SaveToUserDir", "-lang=zh CN"]
    );
    assert_eq!(epic_args(&"x ".repeat(MAX_ARGS + 1)), None);
}

#[test]
fn epic_launch_command_arguments_reach_the_title_launch() {
    let t = Tmp::new("epic-args");
    t.file("Turaco/Turaco.exe", &pe(0x8664));
    t.item("a.item", json!({
        "AppName": "Turaco", "DisplayName": "Nuclear Throne", "InstallLocation": "C:\\Epic\\Turaco",
        "LaunchExecutable": "Turaco.exe", "LaunchCommand": "-SaveToUserDir \"-name=a b\" -AUTH_TYPE=exchangecode",
    }));
    let launch = resolve_epic(&t.0, "Turaco").unwrap();
    assert_eq!(launch.title, "Nuclear Throne", "Epic keeps its DisplayName");
    assert_eq!(launch_args(TitleSource::Epic, &t.0, "Turaco").unwrap(), ["-SaveToUserDir", "-name=a b"]);
    assert_eq!(launch_args(TitleSource::Epic, &t.0, "Nope"), Ok(Vec::new()));
    t.item("b.item", json!({
        "AppName": "Long", "InstallLocation": "C:\\Epic\\Turaco", "LaunchCommand": "x ".repeat(MAX_ARGS + 1),
    }));
    assert_eq!(resolve_epic(&t.0, "Long").unwrap_err().kind, DirectLaunchErrorKind::ManifestInvalid);
}
