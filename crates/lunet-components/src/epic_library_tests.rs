use super::*;
use serde_json::json;
use std::path::PathBuf;

fn pe_x64() -> Vec<u8> {
    let mut image = vec![0u8; 0x80];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    image[0x40..0x44].copy_from_slice(b"PE\0\0");
    image[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
    image
}

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lunet-epic-lib-{tag}-{}", std::process::id()));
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

    fn game(&self, folder: &str) {
        self.file(&format!("{folder}/Game.exe"), &pe_x64());
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest(app: &str, folder: &str) -> serde_json::Value {
    json!({
        "AppName": app,
        "DisplayName": format!("{app} Game"),
        "InstallLocation": format!("C:\\Program Files\\Epic Games\\{folder}"),
        "LaunchExecutable": "Game.exe",
        "CatalogNamespace": "ns1",
        "CatalogItemId": "item1",
        "AppVersionString": "1.0.2",
        "InstallSize": 1234,
    })
}

#[test]
fn drm_free_title_starts_directly_with_catalog_fields() {
    let t = Tmp::new("direct");
    t.item("a.item", manifest("Turaco", "Turaco"));
    t.game("Turaco");
    let lib = library(&t.0, LauncherPresence::Missing);
    assert!(lib.invalid.is_empty());
    let c = &lib.cards[0];
    assert_eq!(c.app_name, "Turaco");
    assert_eq!(c.title, "Turaco Game");
    assert_eq!(c.launch, EpicLaunchMode::Direct);
    assert_eq!(c.namespace.as_deref(), Some("ns1"));
    assert_eq!(c.catalog_item_id.as_deref(), Some("item1"));
    assert_eq!(c.version.as_deref(), Some("1.0.2"));
    assert_eq!(c.install_size, Some(1234));
    assert!(c.install_dir.ends_with("Turaco"));
    assert_eq!((c.error, c.requires_auth), (None, false));
}

#[test]
fn launcher_titles_need_an_available_launcher() {
    let t = Tmp::new("launcher");
    let mut owned = manifest("Owned", "Owned");
    owned["OwnershipToken"] = json!("true");
    let mut online = manifest("Online", "Online");
    online["bCanRunOffline"] = json!(false);
    t.item("a.item", owned);
    t.item("b.item", online);
    t.game("Owned");
    t.game("Online");

    let without = library(&t.0, LauncherPresence::Missing);
    for c in &without.cards {
        assert_eq!(c.launch, EpicLaunchMode::Blocked, "{}", c.app_name);
        assert_eq!(c.error, Some("launcher_required"));
        assert!(c.detail.is_some());
        assert!(!c.install_dir.is_empty(), "install dir is still shown for a blocked title");
    }
    let with = library(&t.0, LauncherPresence::Available);
    assert!(with.cards.iter().all(|c| c.launch == EpicLaunchMode::ViaLauncher && c.error.is_none()));
}

#[test]
fn activation_uses_only_validated_catalog_ids_and_preserves_direct_refusal() {
    let t = Tmp::new("activation");
    let mut item = manifest("Game_X-2", "Installed");
    item["bCanRunOffline"] = json!(false);
    item["LaunchCommand"] = json!("-epicapp=Other -AUTH_TYPE=unused -windowed");
    t.item("a.item", item.clone());
    t.game("Installed");
    let activate = || activation(&t.0, "Game_X-2");
    assert_eq!(activate().unwrap().as_deref(), Some("com.epicgames.launcher://apps/ns1%3Aitem1%3AGame_X-2?action=launch"));
    assert_eq!(super::super::resolve_epic(&t.0, "Game_X-2").unwrap_err().kind, DirectLaunchErrorKind::LauncherRequired);
    assert!(activation(&t.0, "Other").is_err());
    t.file("Installed/BattlEye/BEService.exe", &pe_x64());
    assert!(activate().unwrap_err().contains("反作弊"));
    item["bIsIncompleteInstall"] = json!(true);
    t.item("a.item", item);
    assert!(activate().unwrap_err().contains("还没有安装完成"));
}

#[test]
fn activation_never_switches_manifests_or_interprets_untrusted_uri_parts() {
    let t = Tmp::new("activation-uri");
    t.game("First");
    t.game("Second");
    t.item("b.item", manifest("Game", "Second"));
    for bad in [json!("ns?x=y"), json!("ns%3A"), json!("ns&action=other"),
                json!("../path"), json!("ns:other"), json!(""), json!(null)] {
        let mut item = manifest("Game", "First");
        item["CatalogNamespace"] = bad;
        t.item("a.item", item);
        assert_eq!(activation(&t.0, "Game").unwrap(), None);
    }
    let mut item = manifest("Game", "First");
    item["LaunchExecutable"] = json!("../escape.exe");
    item["OwnershipToken"] = json!(true);
    t.item("a.item", item);
    assert!(activation(&t.0, "Game").is_err());
}

#[test]
fn eos_sign_in_titles_prefer_the_launcher_only_when_there_is_one() {
    let t = Tmp::new("auth");
    let mut m = manifest("Eos", "Eos");
    m["bRequiresAuth"] = json!(true);
    t.item("a.item", m);
    t.game("Eos");
    assert_eq!(library(&t.0, LauncherPresence::Missing).cards[0].launch, EpicLaunchMode::Direct);
    let c = library(&t.0, LauncherPresence::Available).cards.remove(0);
    assert_eq!((c.launch, c.requires_auth), (EpicLaunchMode::ViaLauncher, true));
}

#[test]
fn other_refusals_stay_blocked_even_with_a_launcher() {
    let t = Tmp::new("blocked");
    let mut incomplete = manifest("Half", "Half");
    incomplete["bIsIncompleteInstall"] = json!(true);
    t.item("a.item", incomplete);
    t.game("Half");
    t.item("b.item", manifest("Gone", "Gone")); // no install folder
    t.item("c.item", manifest("Ac", "Ac"));
    t.game("Ac");
    t.file("Ac/EasyAntiCheat/EasyAntiCheat_EOS_Setup.exe", &pe_x64());
    let lib = library(&t.0, LauncherPresence::Available);
    let code = |app: &str| lib.cards.iter().find(|c| c.app_name == app).map(|c| (c.launch, c.error)).unwrap();
    assert_eq!(code("Half"), (EpicLaunchMode::Blocked, Some("install_incomplete")));
    assert_eq!(code("Gone"), (EpicLaunchMode::Blocked, Some("install_dir_missing")));
    assert_eq!(lib.cards.iter().find(|c| c.app_name == "Gone").unwrap().install_dir, "");
    assert_eq!(code("Ac"), (EpicLaunchMode::Blocked, Some("anti_cheat")));
}

#[test]
fn odd_catalog_fields_do_not_hide_a_title_and_bad_manifests_are_listed() {
    let t = Tmp::new("odd");
    let mut m = manifest("Odd", "Odd");
    m["InstallSize"] = json!("big");
    m["CatalogNamespace"] = json!("  ");
    t.item("a.item", m);
    t.game("Odd");
    t.file("Manifests/b.item", b"{not json");
    let dlc = json!({"AppName": "Dlc", "bIsApplication": false, "InstallLocation": "C:\\X\\Odd"});
    t.item("c.item", dlc);
    t.item("d.item", manifest("Odd", "Odd")); // duplicate AppName: first wins
    let lib = library(&t.0, LauncherPresence::Missing);
    assert_eq!(lib.cards.len(), 1);
    let c = &lib.cards[0];
    assert_eq!((c.install_size, c.namespace.as_deref(), c.version.as_deref()), (None, None, None));
    assert_eq!(c.launch, EpicLaunchMode::Direct);
    assert_eq!(lib.invalid.len(), 1);
    assert!(lib.invalid[0].starts_with("b.item: "));
}

#[test]
fn a_missing_directory_is_an_empty_library() {
    let lib = library(Path::new("/nonexistent/lunet-epic"), LauncherPresence::Available);
    assert_eq!(lib, EpicLibrary::default());
}

#[test]
fn card_json_uses_camel_case_and_snake_case_modes() {
    let t = Tmp::new("json");
    t.item("a.item", manifest("Turaco", "Turaco"));
    t.game("Turaco");
    let v = serde_json::to_value(library(&t.0, LauncherPresence::Missing)).unwrap();
    let c = &v["cards"][0];
    assert_eq!(c["appName"], "Turaco");
    assert_eq!(c["launch"], "direct");
    assert_eq!(c["catalogItemId"], "item1");
    assert_eq!(c["installSize"], 1234);
    assert!(c["error"].is_null());
    assert_eq!(v["invalid"], json!([]));
    assert_eq!(serde_json::to_value(EpicLaunchMode::ViaLauncher).unwrap(), "via_launcher");
}

#[test]
fn error_codes_are_unique_snake_case_and_round_trip() {
    let mut seen = std::collections::HashSet::new();
    for kind in EpicErrorKind::ALL {
        let code = kind.code();
        assert!(seen.insert(code), "duplicate {code}");
        assert!(code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{code}");
        assert_eq!(EpicErrorKind::from_code(code), Some(kind));
    }
    assert_eq!(EpicErrorKind::from_code("nope"), None);
    // Shared with the direct-launch listing, so the UI keeps one mapping.
    for (kind, direct) in [
        (EpicErrorKind::LauncherRequired, DirectLaunchErrorKind::LauncherRequired),
        (EpicErrorKind::AntiCheat, DirectLaunchErrorKind::AntiCheat),
        (EpicErrorKind::InstallIncomplete, DirectLaunchErrorKind::InstallIncomplete),
    ] {
        assert_eq!(kind.code(), direct.code());
    }
}

#[test]
fn state_machine_happy_path() {
    use EpicEvent as E;
    use EpicLauncherState as S;
    let s = S::LauncherMissing.next(E::LauncherInstalled).unwrap();
    assert_eq!(s, S::SignedOut);
    assert!(s.launcher_enterable());
    let s = s.next(E::SignInStarted).unwrap();
    assert_eq!(s, S::SigningIn);
    let s = s.next(E::SignedIn { display_name: Some("p".into()) }).unwrap();
    assert_eq!(s, S::SignedIn { display_name: Some("p".into()) });
    let s = s.next(E::SyncStarted).unwrap().next(E::SyncDone { offline: false }).unwrap();
    assert_eq!(s, S::Ready { offline: false });
    let s = s
        .next(E::InstallProgress { app_name: "G".into(), percent: Some(250), done_bytes: Some(1), total_bytes: Some(4) })
        .unwrap();
    assert_eq!(s, S::Installing { app_name: "G".into(), percent: Some(100), done_bytes: Some(1), total_bytes: Some(4) });
    assert_eq!(s.next(E::InstallDone).unwrap(), S::Ready { offline: false });
    assert_eq!(s.next(E::SignedOut).unwrap(), S::SignedOut);
}

#[test]
fn state_machine_failures_and_ignored_events() {
    use EpicEvent as E;
    use EpicLauncherState as S;
    let failed = S::SigningIn.next(E::Failure { kind: EpicErrorKind::Network, detail: Some("dns".into()) }).unwrap();
    assert_eq!(failed, S::Failed { error: "epic_network", detail: Some("dns".into()), retryable: true });
    assert_eq!(failed.next(E::Retry).unwrap(), S::SignedOut);
    assert_eq!(failed.next(E::SignInStarted).unwrap(), S::SigningIn);
    let hard = S::failed(EpicErrorKind::TokenStoreUnavailable, None);
    assert_eq!(hard, S::Failed { error: "epic_token_store_unavailable", detail: None, retryable: false });

    assert_eq!(S::Unsupported.next(E::LauncherInstalled), None);
    assert!(!S::Unsupported.launcher_enterable());
    assert_eq!(S::LauncherMissing.next(E::SignInStarted), None);
    assert!(!S::LauncherMissing.launcher_enterable());
    assert_eq!(S::SignedOut.next(E::SyncStarted), None, "no library sync before sign-in");
    assert_eq!(S::SignedOut.next(E::InstallDone), None);
    assert_eq!(S::Ready { offline: true }.next(E::Retry), None);
}

#[test]
fn state_json_is_tagged_snake_case() {
    let v = serde_json::to_value(EpicLauncherState::Installing {
        app_name: "G".into(),
        percent: Some(5),
        done_bytes: None,
        total_bytes: Some(9),
    })
    .unwrap();
    assert_eq!(v, json!({"state": "installing", "appName": "G", "percent": 5, "doneBytes": null, "totalBytes": 9}));
    assert_eq!(serde_json::to_value(EpicLauncherState::LauncherMissing).unwrap(), json!({"state": "launcher_missing"}));
    assert_eq!(
        serde_json::to_value(EpicLauncherState::failed(EpicErrorKind::SignInCancelled, None)).unwrap(),
        json!({"state": "failed", "error": "epic_sign_in_cancelled", "detail": null, "retryable": true})
    );
}
