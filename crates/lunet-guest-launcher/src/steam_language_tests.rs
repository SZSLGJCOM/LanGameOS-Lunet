use super::*;

#[test]
fn device_tags_map_to_steam_ui_languages() {
    for (tag, name) in [
        ("zh-Hans-CN", "schinese"), ("zh-CN", "schinese"), ("zh", "schinese"), ("zh_SG", "schinese"),
        ("zh-Hant-TW", "tchinese"), ("zh-TW", "tchinese"), ("zh-HK", "tchinese"), ("zh-Hant", "tchinese"),
        ("zh-Hans-HK", "schinese"), ("en-US", "english"), ("en", "english"), ("ja-JP", "japanese"),
        ("ko-KR", "koreana"), ("pt-BR", "brazilian"), ("pt-PT", "portuguese"), ("es-ES", "spanish"),
        ("es-419", "latam"), ("es-MX", "latam"), ("es", "spanish"), ("nb-NO", "norwegian"), ("in-ID", "indonesian"),
        ("de-DE-u-co-phonebk", "german"), ("TH-th", "thai"), ("vi_VN", "vietnamese"), ("uk-UA", "ukrainian"),
    ] {
        assert_eq!(steam_language(tag), Some(name), "{tag}");
    }
    for tag in ["ar-EG", "he-IL", "", "-", "x"] {
        assert_eq!(steam_language(tag), None, "{tag}");
    }
}

const WITH_LANGUAGE: &str = r#"
"Registry"
{
	"HKLM" { "Software" { "Valve" { "Steam" { "SteamPID" "0" "language" "german" } } } }
	"HKCU"
	{
		"Software"
		{
			"Valve"
			{
				"Steam"
				{
					"AutoLoginUser"		"someone \"quoted\""
					"Language"		"schinese"
					"Apps" { "570" { "language" "english" } }
				}
			}
		}
	}
}
"#;

#[test]
fn only_the_hkcu_steam_language_key_counts() {
    assert_eq!(registry_language_set(WITH_LANGUAGE), Some(true));
    let without = WITH_LANGUAGE.replace("\"Language\"\t\t\"schinese\"", "");
    // HKLM's and per-app language keys do not count; neither does an account field.
    assert_eq!(registry_language_set(&without), Some(false));
    assert_eq!(registry_language_set(&WITH_LANGUAGE.replace("\"schinese\"", "\"  \"")), Some(false));
    // What the client writes before any login: no HKCU at all.
    assert_eq!(registry_language_set("\"Registry\" { \"HKLM\" { \"Software\" { } } } // c"), Some(false));
    assert_eq!(registry_language_set("\u{feff}Registry { HKCU { Software { Valve { Steam { language english } } } } }"), Some(true));
}

#[test]
fn malformed_registries_are_unknown() {
    for bad in ["\"Registry\" {", "\"Registry\" { \"HKCU\" }", "}", "{ }", "\"Registry\" { \"a\" ", "\"unterminated"] {
        assert_eq!(registry_language_set(bad), None, "{bad:?}");
    }
}

#[test]
fn the_device_language_is_passed_only_when_no_choice_was_made() {
    let none: Vec<String> = Vec::new();
    let missing = RegistryState::Missing;
    let unset = RegistryState::Parsed { language_set: false };
    assert_eq!(language_to_pass(Some("zh-Hans-CN"), missing, &none), Some("schinese"));
    assert_eq!(language_to_pass(Some("ja-JP"), unset, &none), Some("japanese"));
    assert_eq!(language_to_pass(Some("zh-CN"), RegistryState::Parsed { language_set: true }, &none), None);
    assert_eq!(language_to_pass(Some("zh-CN"), RegistryState::Unknown, &none), None);
    assert_eq!(language_to_pass(None, missing, &none), None);
    assert_eq!(language_to_pass(Some("ar-EG"), missing, &none), None);
    assert_eq!(language_to_pass(Some("zh-CN"), missing, &["-Language".to_owned()]), None);
}

#[test]
fn registry_state_reads_only_the_registry_file() {
    let root = std::env::temp_dir().join(format!("lunet-steam-lang-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let file = root.join(REGISTRY_FILE.trim_start_matches('/'));
    assert_eq!(registry_state(&root), RegistryState::Missing);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, WITH_LANGUAGE).unwrap();
    assert_eq!(registry_state(&root), RegistryState::Parsed { language_set: true });
    std::fs::write(&file, "\"Registry\" { }").unwrap();
    assert_eq!(registry_state(&root), RegistryState::Parsed { language_set: false });
    std::fs::write(&file, "\"Registry\" {").unwrap();
    assert_eq!(registry_state(&root), RegistryState::Unknown);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(registry_state(&root), RegistryState::Unknown);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_new_device_language_is_followed_while_no_choice_was_made() {
    // Each start maps the current device tag, so a device language change is followed
    // as long as Steam's registry has no language; unknown languages pass nothing (Steam default).
    let none: Vec<String> = Vec::new();
    for state in [RegistryState::Missing, RegistryState::Parsed { language_set: false }] {
        for (tag, want) in [
            ("zh-CN", Some("schinese")),
            ("zh-TW", Some("tchinese")),
            ("zh-HK", Some("tchinese")),
            ("ja-JP", Some("japanese")),
            ("ko-KR", Some("koreana")),
            ("en-GB", Some("english")),
            ("sw-KE", None),
        ] {
            assert_eq!(language_to_pass(Some(tag), state, &none), want, "{tag} {state:?}");
        }
    }
}
fn lang_root(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("lunet-steam-lang-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn host(root: &std::path::Path, guest: &str) -> std::path::PathBuf {
    root.join(guest.trim_start_matches('/'))
}

/// Fake registry.vdf (no account data) with or without an HKCU language value.
fn write_registry(root: &std::path::Path, language: Option<&str>) {
    let file = host(root, REGISTRY_FILE);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let text = match language {
        Some(l) => WITH_LANGUAGE.replace("\"schinese\"", &format!("\"{l}\"")),
        None => "\"Registry\" { }".to_owned(),
    };
    std::fs::write(file, text).unwrap();
}

/// One session start: the language the plan passes.
fn start(root: &std::path::Path, tag: &str) -> Option<String> {
    crate::steam_session::SteamOverrides::default().with_device_language(root, Some(tag)).language
}

#[test]
fn registry_language_returns_only_the_hkcu_value() {
    assert_eq!(registry_language(WITH_LANGUAGE), Some(Some("schinese".to_owned())));
    assert_eq!(registry_language("\"Registry\" { }"), Some(None));
    assert_eq!(registry_language("\"Registry\" {"), None);
}

#[test]
fn steam_writing_back_our_value_still_follows_the_device() {
    let root = lang_root("writeback");
    assert_eq!(start(&root, "zh-CN").as_deref(), Some("schinese"));
    assert_eq!(last_passed(&root).as_deref(), Some("schinese"));
    // Steam persisted the passed -language.
    write_registry(&root, Some("schinese"));
    assert_eq!(registry_state(&root), RegistryState::Parsed { language_set: false });
    assert_eq!(start(&root, "ja-JP").as_deref(), Some("japanese"));
    assert_eq!(last_passed(&root).as_deref(), Some("japanese"));
    write_registry(&root, Some("Japanese"));
    assert_eq!(start(&root, "ko-KR").as_deref(), Some("koreana"));
    write_registry(&root, Some("koreana"));
    assert_eq!(start(&root, "ko-KR").as_deref(), Some("koreana"));
    assert_eq!(start(&root, "zh-HK").as_deref(), Some("tchinese"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_different_value_set_in_steam_is_the_users_choice() {
    let root = lang_root("userpick");
    assert_eq!(start(&root, "zh-CN").as_deref(), Some("schinese"));
    // The user changed the language in Steam's settings.
    write_registry(&root, Some("english"));
    assert_eq!(registry_state(&root), RegistryState::Parsed { language_set: true });
    assert_eq!(start(&root, "ja-JP"), None);
    assert_eq!(start(&root, "zh-CN"), None);
    assert_eq!(last_passed(&root).as_deref(), Some("schinese"), "nothing passed, nothing recorded");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_missing_or_bad_state_file_never_overrides_a_set_language() {
    let root = lang_root("badstate");
    write_registry(&root, Some("schinese"));
    let state = host(&root, PASSED_FILE);
    assert_eq!(last_passed(&root), None);
    assert_eq!(start(&root, "ja-JP"), None, "missing state: the registry value counts as chosen");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    let long = "a".repeat(MAX_PASSED + 1);
    for bad in ["", "\n", "Schinese", "schinese!", "sch inese", "schinese\nenglish", long.as_str()] {
        std::fs::write(&state, bad).unwrap();
        assert_eq!(last_passed(&root), None, "{bad:?}");
        assert_eq!(start(&root, "ja-JP"), None, "{bad:?}");
    }
    std::fs::write(&state, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(last_passed(&root), None, "binary");
    assert_eq!(start(&root, "ja-JP"), None, "binary");
    std::fs::remove_file(&state).unwrap();
    std::fs::create_dir(&state).unwrap();
    assert_eq!(last_passed(&root), None, "a directory is not a state file");
    assert_eq!(start(&root, "ja-JP"), None);
    // No registry: the device language is still passed; the failed record is best effort.
    std::fs::remove_file(host(&root, REGISTRY_FILE)).unwrap();
    assert_eq!(start(&root, "ja-JP").as_deref(), Some("japanese"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn record_passed_is_atomic_and_checked() {
    let root = lang_root("record");
    record_passed(&root, "tchinese").unwrap();
    let state = host(&root, PASSED_FILE);
    assert_eq!(std::fs::read_to_string(&state).unwrap(), "tchinese\n");
    let names: Vec<_> = std::fs::read_dir(state.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from("steam_language_passed")], "no temp file left");
    record_passed(&root, "tchinese").unwrap();
    assert!(record_passed(&root, "../x").is_err());
    assert!(record_passed(&root, "").is_err());
    assert_eq!(last_passed(&root).as_deref(), Some("tchinese"));
    let _ = std::fs::remove_dir_all(&root);
}
#[cfg(unix)]
#[test]
fn record_passed_rejects_a_preexisting_temp_symlink() {
    use std::os::unix::fs::symlink;

    let root = lang_root("temp-symlink");
    let state = host(&root, PASSED_FILE);
    let dir = state.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let sentinel = root.join("outside-sentinel");
    std::fs::write(&sentinel, "unchanged sentinel\n").unwrap();
    let tmp = dir.join(".steam_language_passed.tmp");
    symlink(&sentinel, &tmp).unwrap();

    let result = record_passed(&root, "schinese");
    assert_eq!(
        std::fs::read_to_string(&sentinel).unwrap(),
        "unchanged sentinel\n"
    );
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read_link(&tmp).unwrap(), sentinel);
    assert!(!state.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn record_passed_preserves_a_preexisting_temp_file() {
    let root = lang_root("temp-collision");
    let state = host(&root, PASSED_FILE);
    let dir = state.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(&state, "english\n").unwrap();
    let tmp = dir.join(".steam_language_passed.tmp");
    std::fs::write(&tmp, "another writer\n").unwrap();

    assert_eq!(
        record_passed(&root, "schinese").unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read_to_string(&tmp).unwrap(), "another writer\n");
    assert_eq!(std::fs::read_to_string(&state).unwrap(), "english\n");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn record_passed_cleans_only_its_created_temp_after_rename_failure() {
    let root = lang_root("temp-rename-failure");
    let state = host(&root, PASSED_FILE);
    std::fs::create_dir_all(&state).unwrap();
    let sentinel = state.join("sentinel");
    std::fs::write(&sentinel, "keep\n").unwrap();

    assert!(record_passed(&root, "schinese").is_err());
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep\n");
    assert!(!state
        .parent()
        .unwrap()
        .join(".steam_language_passed.tmp")
        .exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn record_passed_preserves_a_temp_directory_on_creation_failure() {
    let root = lang_root("temp-create-failure");
    let state = host(&root, PASSED_FILE);
    let tmp = state.parent().unwrap().join(".steam_language_passed.tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let sentinel = tmp.join("sentinel");
    std::fs::write(&sentinel, "keep\n").unwrap();

    assert!(record_passed(&root, "schinese").is_err());
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep\n");
    assert!(!state.exists());
    std::fs::remove_dir_all(root).unwrap();
}
