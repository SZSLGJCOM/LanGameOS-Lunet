use super::*;

#[test]
fn codes_are_stable_and_unique() {
    let codes: Vec<&str> = LaunchError::ALL.iter().map(|e| e.code()).collect();
    assert_eq!(
        codes,
        [
            "app_not_installed",
            "install_incomplete",
            "manifest_invalid",
            "install_dir_missing",
            "exe_not_found",
            "anti_cheat",
            "exe_not_windows",
            "exe_arch_unsupported",
            "wine_missing",
            "wine_arch_missing",
            "steam_client_required",
            "exited_before_first_present",
            "no_first_present",
            "components_invalid",
            "spawn_failed",
            "presentation_lost",
            "steam_missing",
            "x86_launch_failed",
            "launcher_required",
            "desktop_not_installed",
            "desktop_exited",
            "space_insufficient",
            "steam_present_unavailable",
            "title_shadowed",
            "steam_client_crashed",
            "steamworks_bridge_missing",
            "library_dir_not_allowed",
            "game_volume_unavailable",
            "repeated_steam_direct_exit",
        ]
    );
    for code in &codes {
        assert!(
            code.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "{code}"
        );
    }
}

#[test]
fn direct_launch_kinds_keep_their_code() {
    use DirectLaunchErrorKind as K;
    for kind in [
        K::AppNotInstalled,
        K::InstallIncomplete,
        K::ManifestInvalid,
        K::InstallDirMissing,
        K::ExeNotFound,
        K::AntiCheat,
        K::LauncherRequired,
    ] {
        assert_eq!(LaunchError::from(kind).code(), kind.code());
    }
}

#[test]
fn failure_kinds_map_to_generic_codes() {
    assert_eq!(
        LaunchError::from(FailureKind::NoFrame),
        LaunchError::NoFirstPresent
    );
    assert_eq!(
        LaunchError::from(FailureKind::SpawnFailed).code(),
        "spawn_failed"
    );
    assert_eq!(
        LaunchError::from(FailureKind::ComponentsInvalid).code(),
        "components_invalid"
    );
}

#[test]
fn steam_client_is_only_suggested_for_direct_launches() {
    for error in LaunchError::ALL {
        assert!(!error.suggests_steam_client(false), "{error:?}");
    }
    assert!(LaunchError::AntiCheat.suggests_steam_client(true));
    assert!(LaunchError::SteamClientRequired.suggests_steam_client(true));
    assert!(LaunchError::WineArchMissing.suggests_steam_client(true));
    assert!(!LaunchError::AppNotInstalled.suggests_steam_client(true));
    assert!(!LaunchError::WineMissing.suggests_steam_client(true));
    assert!(!LaunchError::ComponentsInvalid.suggests_steam_client(true));
    assert!(!LaunchError::LauncherRequired.suggests_steam_client(true));
    assert!(!LaunchError::LibraryDirNotAllowed.suggests_steam_client(true));
    assert!(!LaunchError::GameVolumeUnavailable.suggests_steam_client(true));
}

#[test]
fn exit_before_first_present_next_to_steam_api_needs_the_client() {
    assert_eq!(
        LaunchError::exited_before_first_present(true),
        LaunchError::SteamClientRequired
    );
    assert_eq!(
        LaunchError::exited_before_first_present(false),
        LaunchError::ExitedBeforeFirstPresent
    );
}

#[test]
fn tokens_render_first_present_hint_and_first_error() {
    let mut marks = LaunchMarks::default();
    assert_eq!(marks.tokens(), "first_present=0");
    marks.mark_first_present(850);
    marks.mark_first_present(900);
    assert_eq!(marks.tokens(), "first_present=1 first_present_ms=850");

    let mut direct = LaunchMarks::direct(true);
    assert_eq!(direct.tokens(), "first_present=0 launch_hint=steam_api");
    direct.fail(LaunchError::SteamClientRequired);
    direct.fail(LaunchError::SpawnFailed);
    assert_eq!(
        direct.tokens(),
        "first_present=0 launch_hint=steam_api launch_error=steam_client_required launch_suggest=steam_client"
    );

    // Not a direct launch: no hint even with the flag, and no Steam suggestion.
    let mut imported = LaunchMarks {
        steam_api: true,
        ..LaunchMarks::default()
    };
    imported.fail(LaunchError::WineArchMissing);
    assert_eq!(
        imported.tokens(),
        "first_present=0 launch_error=wine_arch_missing"
    );
}

#[test]
fn session_tokens_carry_the_kind_and_the_first_end() {
    let mut desktop = LaunchMarks::default().with_kind("desktop");
    desktop.mark_first_present(9000);
    assert_eq!(desktop.session_tokens(), " session_kind=desktop");
    // The launch tokens are unchanged by the session tokens.
    assert_eq!(desktop.tokens(), "first_present=1 first_present_ms=9000");
    desktop.end(SessionEnd::UserLogout);
    desktop.end(SessionEnd::Crash);
    assert_eq!(desktop.session_tokens(), " session_kind=desktop session_end=user_logout");

    let mut crashed = LaunchMarks::default().with_kind("desktop");
    crashed.fail(LaunchError::DesktopExited);
    crashed.end(SessionEnd::Crash);
    assert_eq!(crashed.tokens(), "first_present=0 launch_error=desktop_exited");
    assert_eq!(crashed.session_tokens(), " session_kind=desktop session_end=crash");

    // Other session types carry their kind and never an end; no kind, no tokens.
    assert_eq!(LaunchMarks::direct(true).with_kind("wineapp").session_tokens(), " session_kind=wineapp");
    assert_eq!(LaunchMarks::default().session_tokens(), "");
}

#[test]
fn session_tokens_do_not_emit_end_without_a_kind() {
    let mut early = LaunchMarks::default();
    early.end(SessionEnd::Crash);
    // A lone session_end= would not satisfy the app's sessionEnd() (needs session_kind=desktop).
    assert_eq!(early.session_tokens(), "");
    // The end is kept and appears once the kind is known, including after an early crash.
    let early = early.with_kind("desktop");
    assert_eq!(early.session_tokens(), " session_kind=desktop session_end=crash");

    let mut host = LaunchMarks::default();
    host.end(SessionEnd::HostStop);
    let host = host.with_kind("desktop");
    assert_eq!(host.session_tokens(), " session_kind=desktop session_end=host_stop");

    // A kind the app does not treat as desktop still carries both tokens; sessionEnd() ignores it.
    let mut other = LaunchMarks::default().with_kind("steam");
    other.end(SessionEnd::Timeout);
    assert_eq!(other.session_tokens(), " session_kind=steam session_end=timeout");
}

#[test]
fn steam_present_unavailable_is_a_session_error_without_a_client_suggestion() {
    let mut marks = LaunchMarks::default().with_kind("steam");
    marks.mark_first_present(8_000);
    marks.fail(LaunchError::SteamPresentUnavailable);
    assert_eq!(
        marks.tokens(),
        "first_present=1 first_present_ms=8000 launch_error=steam_present_unavailable"
    );
    assert_eq!(marks.session_tokens(), " session_kind=steam");
    assert!(!LaunchError::SteamPresentUnavailable.suggests_steam_client(false));
    assert!(!LaunchError::SteamPresentUnavailable.suggests_steam_client(true));
}

#[test]
fn start_failure_prefixes_the_detail_with_tokens() {
    assert_eq!(
        start_failure(LaunchError::AntiCheat, true, "带有反作弊"),
        "launch_error=anti_cheat launch_suggest=steam_client 带有反作弊"
    );
    assert_eq!(
        start_failure(LaunchError::AppNotInstalled, true, "没有找到"),
        "launch_error=app_not_installed 没有找到"
    );
}

#[test]
fn steam_client_crash_reports_its_signal_without_a_client_suggestion() {
    let mut marks = LaunchMarks::default().with_kind("steam");
    marks.mark_first_present(5_000);
    marks.crashed(11);
    marks.crashed(6);
    marks.fail(LaunchError::SpawnFailed);
    assert_eq!(
        marks.tokens(),
        "first_present=1 first_present_ms=5000 launch_error=steam_client_crashed exit_signal=11"
    );
    assert_eq!(marks.session_tokens(), " session_kind=steam");
    assert!(!LaunchError::SteamClientCrashed.suggests_steam_client(true));
    let mut earlier = LaunchMarks::default();
    earlier.fail(LaunchError::SteamPresentUnavailable);
    earlier.crashed(11);
    assert_eq!(
        earlier.tokens(),
        "first_present=0 launch_error=steam_present_unavailable"
    );
}

#[test]
fn only_shell_signal_exit_codes_name_a_signal() {
    assert_eq!(signal_of_exit_code(139), Some(11));
    assert_eq!(signal_of_exit_code(134), Some(6));
    assert_eq!(signal_of_exit_code(129), Some(1));
    assert_eq!(signal_of_exit_code(159), Some(31));
    for code in [0, 1, 42, 126, 127, 128, 160, 255, -1] {
        assert_eq!(signal_of_exit_code(code), None, "{code}");
    }
}

#[test]
fn submit_tail_is_bounded_and_only_tracks_the_latest_wayland_route() {
    let mut times = PresentLatency::new();
    assert!(times.route_token().is_empty());
    times.record_route("cpu", Duration::from_millis(70));
    for us in 1..=20 {
        times.record_route("dmabuf-vk", Duration::from_micros(us));
    }
    assert_eq!(times.route_token(),
        " wl_submit_route=dmabuf-vk wl_submit_n=20 wl_submit_p95_us=19 wl_submit_p99_us=20");
    for _ in 0..PRESENT_LATENCY_WINDOW {
        times.record_route("cpu", Duration::from_micros(9));
    }
    assert_eq!(times.route_token(),
        " wl_submit_route=cpu wl_submit_n=60 wl_submit_p95_us=9 wl_submit_p99_us=9");
}

#[test]
fn present_latency_is_the_p50_of_the_last_window_and_absent_before_a_frame() {
    let mut latency = PresentLatency::new();
    assert_eq!(latency.p50_us(), None);
    assert_eq!(latency.token(), "");
    latency.record(Duration::from_micros(8_000));
    assert_eq!(latency.token(), " present_latency_ms=8.0");
    latency.record(Duration::from_micros(2_000));
    latency.record(Duration::from_micros(50_000));
    // One 50 ms hitch does not move the median.
    assert_eq!(latency.p50_us(), Some(8_000));
    latency.record(Duration::from_micros(4_240));
    // Even count: the lower median.
    assert_eq!(latency.token(), " present_latency_ms=4.2");
    // A full window of 3 ms pushes every earlier sample out.
    for _ in 0..PRESENT_LATENCY_WINDOW {
        latency.record(Duration::from_micros(3_000));
    }
    assert_eq!(latency.p50_us(), Some(3_000));
    latency.record(Duration::from_secs(10_000));
    assert_eq!(latency.p50_us(), Some(3_000));
}

#[test]
fn steamworks_bridge_is_probed_not_required_before_start() {
    let root = std::env::temp_dir().join(format!("lunet-bridge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let wine = root.join("wine");
    let prefix = root.join("prefix");
    std::fs::create_dir_all(wine.join("lib/wine/x86_64-windows")).unwrap();
    assert_eq!(find_steamworks_bridge(false, &wine, Some(&prefix), PeMachine::X86_64), None);
    assert_eq!(find_steamworks_bridge(true, &wine, Some(&prefix), PeMachine::X86_64), None);
    // Offered the Steam client route on a direct launch only.
    assert!(LaunchError::SteamworksBridgeMissing.suggests_steam_client(true));
    assert!(!LaunchError::SteamworksBridgeMissing.suggests_steam_client(false));
    let mut marks = LaunchMarks::direct(true);
    marks.fail(LaunchError::SteamworksBridgeMissing);
    assert_eq!(
        marks.tokens(),
        "first_present=0 launch_hint=steam_api launch_error=steamworks_bridge_missing launch_suggest=steam_client"
    );
    let bridge = wine.join("lib/wine/x86_64-windows/lsteamclient.dll");
    std::fs::write(&bridge, b"x").unwrap();
    assert_eq!(find_steamworks_bridge(true, &wine, None, PeMachine::X86_64), Some(bridge));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn wine_app_zero_frame_error_uses_the_bridge_only_when_steam_api_is_present_and_the_bridge_is_missing() {
    // steam_api + missing bridge + 0 frames → steamworks_bridge_missing
    assert_eq!(
        LaunchError::wine_app_zero_frame_error(true, true, false),
        LaunchError::SteamworksBridgeMissing
    );
    // steam_api + bridge present → original classification (needs the client)
    assert_eq!(
        LaunchError::wine_app_zero_frame_error(true, true, true),
        LaunchError::SteamClientRequired
    );
    // no steam_api + 0 frames → original classification, even if the bridge is absent
    assert_eq!(
        LaunchError::wine_app_zero_frame_error(true, false, false),
        LaunchError::ExitedBeforeFirstPresent
    );
    assert_eq!(
        LaunchError::wine_app_zero_frame_error(false, false, false),
        LaunchError::ExitedBeforeFirstPresent
    );
}

#[test]
fn wine_app_early_post_present_error_catches_splash_then_steam_quit_only() {
    assert_eq!(
        LaunchError::wine_app_early_post_present_error(true, true, false, 8_000),
        Some(LaunchError::SteamworksBridgeMissing)
    );
    assert_eq!(
        LaunchError::wine_app_early_post_present_error(
            true,
            true,
            false,
            LaunchError::EARLY_STEAMWORKS_EXIT_AFTER_PRESENT_MS
        ),
        Some(LaunchError::SteamworksBridgeMissing)
    );
    // Exiting after the grace window (normal play & quit) stays quiet.
    assert_eq!(
        LaunchError::wine_app_early_post_present_error(
            true,
            true,
            false,
            LaunchError::EARLY_STEAMWORKS_EXIT_AFTER_PRESENT_MS + 1
        ),
        None
    );
    // Bridge present, non-direct, or non-steam_api games stay quiet.
    assert_eq!(LaunchError::wine_app_early_post_present_error(true, true, true, 2_000), None);
    assert_eq!(LaunchError::wine_app_early_post_present_error(false, true, false, 2_000), None);
    assert_eq!(LaunchError::wine_app_early_post_present_error(true, false, false, 2_000), None);
}
