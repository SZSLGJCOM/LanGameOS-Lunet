use super::*;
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
        let dir = std::env::temp_dir().join(format!("lunet-direct-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, rel: &str, bytes: &[u8]) {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn pe_machine_reads_amd64_i386_arm64_and_rejects_non_pe() {
    assert_eq!(pe_machine(&pe(0x8664)), Some(PeMachine::X86_64));
    assert_eq!(pe_machine(&pe(0x014c)), Some(PeMachine::I386));
    assert_eq!(pe_machine(&pe(0xaa64)), Some(PeMachine::Arm64));
    assert_eq!(pe_machine(&pe(0x01c4)), Some(PeMachine::Other(0x01c4)));
    assert_eq!(pe_machine(b"\x7fELF"), None);
    assert_eq!(pe_machine(b"MZ"), None);
    let mut bad = pe(0x8664);
    bad[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(pe_machine(&bad), None);
    assert_eq!(PeMachine::I386.wine_pe_dir(), Some("i386-windows"));
    assert_eq!(PeMachine::Other(1).wine_pe_dir(), None);
}

#[test]
fn ue_shipping_binary_wins_over_launcher_redist_and_crash_handler() {
    let t = Tmp::new("ue");
    let game = t.0.join("Proj");
    t.file("Proj/Proj.exe", &pe(0x8664)); // UE bootstrap stub next to the real binary
    t.file("Proj/Proj/Binaries/Win64/Proj-Win64-Shipping.exe", &pe(0x8664));
    t.file("Proj/Proj/Binaries/Win64/steam_api64.dll", b"x");
    t.file("Proj/Engine/Binaries/Win64/CrashReportClient.exe", &pe(0x8664));
    t.file("Proj/_CommonRedist/vcredist/vc_redist.x64.exe", &pe(0x8664));
    t.file("Proj/ProjLauncher.exe", &pe(0x8664));
    let target = find_target(&game).unwrap();
    assert_eq!(target.exe, "Proj/Binaries/Win64/Proj-Win64-Shipping.exe");
    assert_eq!(target.machine, PeMachine::X86_64);
    assert!(target.steam_api);
}

#[test]
fn exe_named_like_the_install_dir_wins_and_i386_is_reported() {
    let t = Tmp::new("named");
    let game = t.0.join("Cool Game");
    t.file("Cool Game/CoolGame.exe", &pe(0x014c));
    t.file("Cool Game/UnityCrashHandler32.exe", &pe(0x014c));
    t.file("Cool Game/tools/editor.exe", &pe(0x014c));
    t.file("Cool Game/readme.exe", b"not a pe");
    let target = find_target(&game).unwrap();
    assert_eq!(target.exe, "CoolGame.exe");
    assert_eq!(target.machine, PeMachine::I386);
    assert!(!target.steam_api);
}

#[test]
fn equivalent_game_builds_prefer_arm64_without_promoting_helpers() {
    let t = Tmp::new("native");
    let game = t.0.join("Orbit");
    t.file("Orbit/bin/Win64/Orbit.exe", &pe(0x8664));
    t.file("Orbit/bin/Arm64/Launcher.exe", &pe(0xaa64));
    assert_eq!(find_target(&game).unwrap().machine, PeMachine::X86_64);
    t.file("Orbit/bin/Arm64/Orbit.exe", &pe(0xaa64));
    let target = find_target(&game).unwrap();
    assert_eq!(target.exe, "bin/Arm64/Orbit.exe");
    assert_eq!(target.machine, PeMachine::Arm64);
    assert_eq!(target_at(&game, "bin/Win64/Orbit.exe").unwrap().machine, PeMachine::X86_64);
}

#[test]
fn no_pe_executable_means_no_target() {
    let t = Tmp::new("none");
    t.file("Game/data.pak", b"x");
    t.file("Game/fake.exe", b"MZ");
    t.file("Game/Redist/setup.exe", &pe(0x8664));
    assert_eq!(find_target(&t.0.join("Game")), None);
}

fn manifest(app_id: u64, dir: &str, flags: u32) -> String {
    format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{app_id}\"\n\t\"name\"\t\t\"Test Game\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{dir}\"\n}}\n"
    )
}

#[test]
fn resolve_finds_the_manifest_install_dir_and_target() {
    let t = Tmp::new("resolve");
    t.file("steamapps/appmanifest_620.acf", manifest(620, "Portal 2", 4).as_bytes());
    t.file("steamapps/common/Portal 2/portal2.exe", &pe(0x8664));
    t.file("steamapps/appmanifest_10.acf", manifest(10, "Half", 1026).as_bytes());
    t.file("steamapps/appmanifest_30.acf", manifest(30, "..", 4).as_bytes());
    t.file("steamapps/appmanifest_40.acf", manifest(40, "Empty", 4).as_bytes());
    fs::create_dir_all(t.0.join("steamapps/common/Empty")).unwrap();
    let launch = resolve(&t.0, 620).unwrap();
    assert_eq!(launch.title, "Test Game");
    assert_eq!(launch.target.exe, "portal2.exe");
    assert!(launch.install_dir.ends_with("Portal 2"));
    let kind = |id| resolve(&t.0, id).unwrap_err().kind;
    assert_eq!(kind(10), DirectLaunchErrorKind::InstallIncomplete);
    assert_eq!(kind(30), DirectLaunchErrorKind::ManifestInvalid);
    assert_eq!(kind(40), DirectLaunchErrorKind::ExeNotFound);
    assert_eq!(kind(50), DirectLaunchErrorKind::AppNotInstalled);
    assert!(resolve(&t.0, 10).unwrap_err().detail.contains("没有安装完成"));
    assert!(resolve(&t.0, 40).unwrap_err().detail.contains("没有可直接启动"));
    assert!(launch.target.anti_cheat.is_none());
}

#[test]
fn resolve_reports_a_missing_install_dir() {
    let t = Tmp::new("nodir");
    t.file("steamapps/appmanifest_70.acf", manifest(70, "Gone", 4).as_bytes());
    let err = resolve(&t.0, 70).unwrap_err();
    assert_eq!(err.kind, DirectLaunchErrorKind::InstallDirMissing);
    assert_eq!(err.kind.code(), "install_dir_missing");
}

#[test]
fn anti_cheat_runtimes_are_detected_and_refused() {
    let t = Tmp::new("ac");
    t.file("steamapps/appmanifest_80.acf", manifest(80, "Eac", 4).as_bytes());
    t.file("steamapps/common/Eac/Eac.exe", &pe(0x8664));
    t.file("steamapps/common/Eac/start_protected_game.exe", &pe(0x8664));
    t.file("steamapps/common/Eac/EasyAntiCheat/Settings.json", b"{}");
    t.file("steamapps/appmanifest_90.acf", manifest(90, "Be", 4).as_bytes());
    t.file("steamapps/common/Be/Bin/Be.exe", &pe(0x8664));
    t.file("steamapps/common/Be/Bin/BEService_x64.exe", &pe(0x8664));
    let eac = t.0.join("steamapps/common/Eac");
    let target = find_target(&eac).unwrap();
    assert_eq!(target.exe, "Eac.exe", "the anti-cheat launcher is never the target");
    assert_eq!(target.anti_cheat, Some(AntiCheat::EasyAntiCheat));
    let err = resolve(&t.0, 80).unwrap_err();
    assert_eq!(err.kind, DirectLaunchErrorKind::AntiCheat);
    assert_eq!(err.kind.code(), "anti_cheat");
    let be = t.0.join("steamapps/common/Be");
    assert_eq!(detect_anti_cheat(&be, &be.join("Bin")), Some(AntiCheat::BattlEye));
    assert_eq!(detect_anti_cheat(&be, &be), None);
    assert_eq!(resolve(&t.0, 90).unwrap_err().kind, DirectLaunchErrorKind::AntiCheat);

    // Offline single-player EAC bypass allows EasyAntiCheat games with a separate
    // start_protected_game.exe launcher sibling, while still refusing BattlEye.
    let offline = resolve_with_eac_offline(&t.0, 80, true).expect("eac offline direct");
    assert_eq!(offline.target.exe, "Eac.exe");
    assert_eq!(offline.target.anti_cheat, Some(AntiCheat::EasyAntiCheat));
    assert_eq!(
        resolve_with_eac_offline(&t.0, 90, true).unwrap_err().kind,
        DirectLaunchErrorKind::AntiCheat
    );
}

#[test]
fn error_codes_are_stable() {
    use DirectLaunchErrorKind as K;
    let codes: Vec<_> = [K::AppNotInstalled, K::InstallIncomplete, K::ManifestInvalid, K::InstallDirMissing, K::ExeNotFound, K::AntiCheat]
        .iter()
        .map(|k| k.code())
        .collect();
    assert_eq!(
        codes,
        ["app_not_installed", "install_incomplete", "manifest_invalid", "install_dir_missing", "exe_not_found", "anti_cheat"]
    );
}

fn unity_short_hike(t: &Tmp, plugin: Option<&str>) {
    // Simulated layout of a Unity x86-64 Steam install (names assumed, not read from a real copy).
    let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"1055540\"\n\t\"universe\"\t\t\"1\"\n\t\"name\"\t\t\"A Short Hike\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"A Short Hike\"\n\t\"SizeOnDisk\"\t\t\"400000000\"\n}\n";
    t.file("steamapps/appmanifest_1055540.acf", acf.as_bytes());
    t.file("steamapps/appmanifest_228980.acf", manifest(228980, "Steamworks Shared", 4).as_bytes());
    t.file("steamapps/common/Steamworks Shared/_CommonRedist/vcredist/vc_redist.x64.exe", &pe(0x8664));
    let game = "steamapps/common/A Short Hike";
    t.file(&format!("{game}/AShortHike.exe"), &pe(0x8664));
    t.file(&format!("{game}/UnityCrashHandler64.exe"), &pe(0x8664));
    t.file(&format!("{game}/UnityPlayer.dll"), &pe(0x8664));
    t.file(&format!("{game}/MonoBleedingEdge/EmbedRuntime/mono-2.0-bdwgc.dll"), &pe(0x8664));
    t.file(&format!("{game}/AShortHike_Data/globalgamemanagers"), b"x");
    if let Some(rel) = plugin {
        t.file(&format!("{game}/AShortHike_Data/Plugins/{rel}"), b"x");
    }
}

#[test]
fn unity_game_resolves_its_player_and_finds_steam_api_in_plugins() {
    for (tag, plugin, steam_api) in [
        ("unity64", Some("x86_64/steam_api64.dll"), true),
        ("unityflat", Some("steam_api64.dll"), true),
        ("unity32", Some("x86/steam_api.dll"), true),
        ("unitynone", None, false),
    ] {
        let t = Tmp::new(tag);
        unity_short_hike(&t, plugin);
        let launch = resolve(&t.0, 1_055_540).unwrap();
        assert_eq!(launch.title, "A Short Hike");
        assert_eq!(launch.target.exe, "AShortHike.exe", "{tag}");
        assert_eq!(launch.target.machine, PeMachine::X86_64);
        assert_eq!(launch.target.steam_api, steam_api, "{tag}");
        assert!(launch.target.anti_cheat.is_none());
        assert!(launch.install_dir.ends_with("A Short Hike"));
        // The library lists the game (not the Steamworks redistributable) with its run URI.
        let store = t.0.join("store");
        let games = crate::library::scan(&t.0, &store).unwrap();
        assert_eq!(games.len(), 1, "{tag}");
        assert_eq!(games[0].id, "1055540");
        assert_eq!(games[0].launch_uri, "steam://rungameid/1055540");
        assert_eq!(crate::library::steam_launch_args(Some("1055540")), ["steam://rungameid/1055540"]);
    }
}

#[test]
fn steam_api_in_another_players_data_dir_does_not_count() {
    let t = Tmp::new("unityother");
    t.file("Game/Game.exe", &pe(0x8664));
    t.file("Game/Other_Data/Plugins/x86_64/steam_api64.dll", b"x");
    assert!(!find_target(&t.0.join("Game")).unwrap().steam_api);
}

#[test]
fn steamworks_bridge_is_found_only_in_the_wine_tree_or_the_prefix_for_the_game_machine() {
    let t = Tmp::new("bridge");
    let wine = t.0.join("wine");
    let prefix = t.0.join("prefix");
    fs::create_dir_all(wine.join("lib/wine/x86_64-windows")).unwrap();
    fs::create_dir_all(prefix.join("drive_c/windows/system32")).unwrap();
    assert_eq!(steamworks_bridge(&wine, Some(&prefix), PeMachine::X86_64), None);
    // Another machine's directory, or a directory named like the DLL, is no bridge.
    t.file("wine/lib/wine/i386-windows/lsteamclient.dll", b"x");
    fs::create_dir_all(wine.join("lib/wine/x86_64-windows/lsteamclient.dll")).unwrap();
    assert_eq!(steamworks_bridge(&wine, Some(&prefix), PeMachine::X86_64), None);
    assert_eq!(
        steamworks_bridge(&wine, None, PeMachine::I386),
        Some(wine.join("lib/wine/i386-windows/lsteamclient.dll"))
    );
    // The prefix counts in system32 (64-bit) / syswow64 (32-bit).
    t.file("prefix/drive_c/windows/system32/lsteamclient.dll", b"x");
    assert_eq!(
        steamworks_bridge(&wine, Some(&prefix), PeMachine::X86_64),
        Some(prefix.join("drive_c/windows/system32/lsteamclient.dll"))
    );
    assert_eq!(steamworks_bridge(&wine, None, PeMachine::X86_64), None);
    let wine32 = t.0.join("wine32");
    assert_eq!(steamworks_bridge(&wine32, Some(&prefix), PeMachine::I386), None);
    t.file("prefix/drive_c/windows/syswow64/lsteamclient.dll", b"x");
    assert_eq!(
        steamworks_bridge(&wine32, Some(&prefix), PeMachine::I386),
        Some(prefix.join("drive_c/windows/syswow64/lsteamclient.dll"))
    );
    // A bundled ARM64EC bridge can host x64 games, but an exact x64 match wins across layouts.
    t.file("wine/lib/wine/aarch64-windows/lsteamclient.dll", b"arm64ec");
    assert_eq!(
        steamworks_bridge(&wine, Some(&prefix), PeMachine::X86_64),
        Some(wine.join("lib/wine/aarch64-windows/lsteamclient.dll"))
    );
    t.file("wine/files/lib/wine/x86_64-windows/lsteamclient.dll", b"x64");
    assert_eq!(
        steamworks_bridge(&wine, Some(&prefix), PeMachine::X86_64),
        Some(wine.join("files/lib/wine/x86_64-windows/lsteamclient.dll"))
    );
    assert_eq!(steamworks_bridge(&wine, Some(&prefix), PeMachine::Other(0x1c0)), None);
}
