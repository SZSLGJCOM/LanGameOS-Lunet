//! Exercise the generated Steam tool and Wine shim together, including on Windows with Git Bash.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::guest_scripts::WINE_SHIM;

fn executable(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

struct Guest(PathBuf);

impl Guest {
    fn new() -> Self {
        let dir = crate::tests::scratch();
        for path in ["run", "prefix", "wine/bin", "wine/lib/wine/i386-windows"] {
            fs::create_dir_all(dir.join(path)).unwrap();
        }
        let tool = super::proton_script()
            .replace("/opt/lunet/bin/lunet-wine", "./lunet-wine")
            .replace("/run/lunet", "./run");
        let shim = WINE_SHIM
            .replace("/run/lunet", "./run")
            .replace(r"Z:\\run\\lunet\\", "./run/")
            .replace("/home/lunet", "./home")
            .replace("/usr/lib/lunet/", "./lib/")
            .replace("/opt/steam", "./steam");
        executable(&dir.join("lunet-proton"), &tool);
        executable(&dir.join("lunet-wine"), &shim);
        executable(
            &dir.join("wine/bin/wineserver"),
            r#"#!/bin/sh
printf 'server %s\n' "$*" >> events
exit "${SERVER_RC:-0}"
"#,
        );
        executable(
            &dir.join("wine/bin/wine"),
            r#"#!/bin/sh
case "$1" in
    *lunet-steam-agent.exe)
        [ -n "${AGENT_REPLY:-}" ] || exit 2
        printf '%s\n' "$AGENT_REPLY" > "$2"
        exit 0
        ;;
esac
printf 'wine %s %s %s\n' "${SteamAppId:-none}" "${SteamGameId:-none}" "${LC_ALL:-unset}" >> events
printf '[%s]\n' "$@" >> events
exit 37
"#,
        );
        Self(dir)
    }

    // Make all normal bridge preconditions true without connecting to a client.
    fn install_bridge(&self) {
        for dir in ["lib", "steam/linuxarm64"] {
            fs::create_dir_all(self.0.join(dir)).unwrap();
        }
        for path in [
            "run/lunet-steamclient64.dll",
            "run/lunet-steam-agent.exe",
            "steam/linuxarm64/steamclient.so",
            "steam_api64.dll",
        ] {
            fs::write(self.0.join(path), "fixture").unwrap();
        }
        executable(
            &self.0.join("lib/lunet-steam-bridge"),
            r#"#!/bin/sh
printf 'bridge %s\n' "$SteamAppId" >> events
printf 'LUNET_STEAM_BRIDGE_PORT=12345\n' > "$2"
# Keep the fixture alive until the launcher cleans up, even on a busy build host.
while [ -s "$2" ] && kill -0 "$PPID" 2>/dev/null; do sleep 1; done
"#,
        );
    }

    fn tool(&self, verb: &str, target: &str) -> Command {
        let mut cmd = Command::new(if cfg!(windows) {
            // The Git launcher in bin/ prepends host tools ahead of the test's PATH.
            r"C:\Program Files\Git\usr\bin\bash.exe"
        } else {
            "/bin/sh"
        });
        cmd.current_dir(&self.0)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LUNET_WINE_DIR", "./wine")
            .env("LUNET_WINE", "./wine/bin/wine")
            .env("WINEPREFIX", "./prefix")
            .env("LUNET_WINE_BOOTSTRAPPING", "1")
            .env("XDG_RUNTIME_DIR", "./run")
            .env("LUNET_NO_D3DQUERY_CACHE", "1")
            .env("STEAM_COMPAT_APP_ID", "570")
            .args(["lunet-proton", verb, target]);
        cmd
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn proton(&self, bin: &str, verb: &str, target: &str) -> Command {
        let mut cmd = self.tool(verb, target);
        cmd.env("LUNET_WINE_DIR", "./Test Proton")
            .env("LUNET_WINE", format!("./Test Proton/files/{bin}/wine"));
        cmd
    }

    fn dual_arch_proton(&self) {
        for name in ["bin", "bin-arm64"] {
            let bin = self.0.join("Test Proton/files").join(name);
            fs::create_dir_all(&bin).unwrap();
            executable(
                &bin.join("wineserver"),
                "#!/bin/sh\nprintf '%s %s\\n' \"$0\" \"$*\" >> events\n",
            );
            executable(
                &bin.join("wine"),
                r#"#!/bin/sh
printf '%s\n' "$WINELOADER" "$WINESERVER" "${PATH%%:*}" >> events
printf '%s\n' "$WINELOADER"
"#,
            );
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn steam_keeps_other_tools_out_of_lunets_prefix_and_restores_the_game_environment() {
    let guest = Guest::new();
    let mut env = vec![
        ("WINEPREFIX".into(), "./prefix".into()),
        ("WINEDLLOVERRIDES".into(), "dxgi=n,b".into()),
        ("STEAM_COMPAT_DATA_PATH".into(), "./steam data/570".into()),
        ("FEX_ROOTFS".into(), "./linux".into()),
    ];
    super::scope_wine_env_for_steam(&mut env);
    assert!(
        !env.iter()
            .any(|(k, _)| matches!(k.as_str(), "WINEPREFIX" | "WINEDLLOVERRIDES"))
    );
    executable(
        &guest.0.join("wine/bin/wine"),
        r#"#!/bin/sh
printf '%s\n' "$WINEPREFIX" "$WINEDLLOVERRIDES" "$STEAM_COMPAT_DATA_PATH" "$FEX_ROOTFS" "$SteamVirtualGamepadInfo"
"#,
    );
    for explicit in [None, Some("assigned"), Some("")] {
        let mut cmd = guest.tool("run", "play.exe");
        cmd.envs(env.iter().map(|(k, v)| (k, v)))
            .env("WINEPREFIX", "./other tool")
            .env("WINEDLLOVERRIDES", "custom=b")
            .env("SteamVirtualGamepadInfo_Proton", "controller zero");
        if let Some(value) = explicit {
            cmd.env("SteamVirtualGamepadInfo", value);
        }
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let mut lines = stdout.lines();
        assert_eq!(lines.next(), Some("./prefix"));
        assert!(lines.next().unwrap().starts_with("dxgi=n,b;custom=b;"));
        assert_eq!(lines.next(), Some("./steam data/570"));
        assert_eq!(lines.next(), Some("./linux"));
        assert_eq!(lines.next(), Some(explicit.unwrap_or("controller zero")));
    }
    assert!(!guest.0.join("other tool").exists());
}

#[test]
fn steam_game_waits_for_prefix_before_wine_and_keeps_argv_and_exit_status() {
    let guest = Guest::new();
    let output = guest
        .tool("waitforexitandrun", "/games/A B/Game.exe")
        .env("LC_ALL", "C")
        .env("HOST_LC_ALL", "C.UTF-8")
        .args(["-windowed", "a b", "$(literal)"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    assert_eq!(
        guest.read("events"),
        "server -w\nwine 570 570 C.UTF-8\n[/games/A B/Game.exe]\n[-windowed]\n[a b]\n[$(literal)]\n"
    );
    let log = guest.read("run/lunet-proton.log");
    assert!(
        log.contains("wine-exit appid=570") && log.contains("rc=37"),
        "{log}"
    );
    assert!(!log.contains("literal"));
}

#[test]
fn steam_helpers_run_without_game_desktop_or_wait() {
    let guest = Guest::new();
    guest.install_bridge();
    for (verb, target) in [
        ("run", "/Steam/legacycompat/iscriptevaluator.exe"),
        (
            "waitforexitandrun",
            "/Steam/legacycompat/IScriptEvaluator.EXE",
        ),
        ("run", "/Steam/D3DDriverQuery64.exe"),
        ("runinprefix", "utility.exe"),
    ] {
        let output = guest
            .tool(verb, target)
            .env("LUNET_RESOLUTION", "1280x720")
            .arg("--test")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(37), "{output:?}");
        let events = guest.read("events");
        assert!(
            events.ends_with(&format!("[{target}]\n[--test]\n")),
            "{events}"
        );
        assert!(
            !events.contains("explorer")
                && !events.contains("server -w")
                && !events.contains("bridge"),
            "{events}"
        );
    }
}

#[test]
fn steam_run_preserves_explicit_ids_and_records_wine_result_in_trace_mode() {
    let guest = Guest::new();
    let output = guest
        .tool("run", "play.exe")
        .env("SteamAppId", "480")
        .env("SteamGameId", "12345678901234")
        .env("LUNET_WINE_MEDIA_TRACE", "1")
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    assert_eq!(
        guest.read("events"),
        "wine 480 12345678901234 unset\n[play.exe]\n"
    );
    let log = guest.read("run/lunet-proton.log");
    assert!(
        log.contains("wine-exit appid=480") && log.contains("rc=37"),
        "{log}"
    );
}

#[test]
fn steam_does_not_launch_after_failed_prefix_wait() {
    let guest = Guest::new();
    guest.install_bridge();
    let output = guest
        .tool("waitforexitandrun", "play.exe")
        .env("SERVER_RC", "12")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(12), "{output:?}");
    assert_eq!(guest.read("events"), "server -w\n");
    let log = guest.read("run/lunet-proton.log");
    assert!(
        log.contains("prefix-wait appid=570") && log.contains("rc=12"),
        "{log}"
    );
}

#[test]
fn steam_bridge_starts_after_wait_and_keeps_account_fields_out_of_logs() {
    let guest = Guest::new();
    guest.install_bridge();
    fs::write(guest.0.join("steam_appid.txt"), "480").unwrap();
    let output = guest
        .tool("waitforexitandrun", "play.exe")
        .env_remove("STEAM_COMPAT_APP_ID")
        .env("AGENT_REPLY", "ok pid=71 user=321 steamid=999999999")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    assert_eq!(
        guest.read("events"),
        "server -w\nbridge 480\nwine 480 480 unset\n[play.exe]\n"
    );
    let log = guest.read("run/lunet-proton.log");
    assert!(
        log.contains("wine-start appid=480") && log.contains("bridge=ok"),
        "{log}"
    );
    let logs = format!("{log}{}", String::from_utf8_lossy(&output.stderr));
    for private in ["user=", "steamid=", "999999999", "port="] {
        assert!(!logs.contains(private), "{logs}");
    }
    for entry in fs::read_dir(guest.0.join("run")).unwrap() {
        let path = entry.unwrap().path();
        assert!(
            !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("env" | "ready")
            ),
            "{path:?}"
        );
    }
}

#[test]
fn steam_agent_exit_is_reported_without_losing_wine_status() {
    let guest = Guest::new();
    guest.install_bridge();
    let output = guest.tool("run", "play.exe").output().unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    let log = guest.read("run/lunet-proton.log");
    assert!(
        log.contains("bridge=agent-exited") && log.contains("rc=37"),
        "{log}"
    );
}

#[test]
fn steam_bridge_rejects_malformed_file_ids_instead_of_extracting_digits() {
    let guest = Guest::new();
    guest.install_bridge();
    for bad in ["12a3\n", "4294967296\n"] {
        fs::write(guest.0.join("steam_appid.txt"), bad).unwrap();
        let output = guest
            .tool("run", "play.exe")
            .env_remove("STEAM_COMPAT_APP_ID")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(37), "{output:?}");
        let events = guest.read("events");
        assert!(
            !events.contains("bridge") && events.ends_with("wine none none unset\n[play.exe]\n"),
            "{events}"
        );
    }
}

#[test]
fn steam_uses_the_selected_translator_for_both_proton_server_and_game() {
    let guest = Guest::new();
    let bin = guest.0.join("translated/files/bin");
    fs::create_dir_all(&bin).unwrap();
    // Git Bash uses the suffix for executable bits on foreign binaries. The shim
    // detects the ELF class and machine from the bytes, not the name.
    let x86_64 = "\x7fELF\x02\x01\0\0\0\0\0\0\0\0\0\0\0\0\x3e\0";
    executable(&bin.join("wine.exe"), x86_64);
    executable(&bin.join("wineserver"), "#!/bin/sh\nexit 1\n");
    executable(
        &guest.0.join("interpreter"),
        r#"#!/bin/sh
printf '%s %s\n' "$1" "$2" >> events
case "$1" in
    */wineserver) exit 0 ;;
    */wine.exe) exit 37 ;;
    *) exit 1 ;;
esac
"#,
    );
    let output = guest
        .tool("waitforexitandrun", "play.exe")
        .env("LUNET_WINE_DIR", "./translated")
        .env("LUNET_WINE", "./translated/files/bin/wine.exe")
        .env("LUNET_X86_TRANSLATOR", "fex")
        .env("LUNET_X86_EMULATOR", "./interpreter")
        .env("FEX_ROOTFS", "./translated")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    assert_eq!(
        guest.read("events"),
        "./translated/files/bin/wineserver -w\n./translated/files/bin/wine.exe play.exe\n"
    );
}

#[test]
fn proton_pairs_each_loader_with_its_own_server_and_search_path() {
    let guest = Guest::new();
    guest.dual_arch_proton();
    for name in ["bin-arm64", "bin"] {
        let output = guest
            .proton(name, "waitforexitandrun", "play.exe")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let bin = format!("./Test Proton/files/{name}");
        let events = guest.read("events");
        assert!(
            events.ends_with(&format!(
                "{bin}/wineserver -w\n{bin}/wine\n{bin}/wineserver\n{bin}\n"
            )),
            "{events}"
        );
    }
}

#[test]
fn incomplete_arm64_proton_does_not_run_the_x86_server() {
    let guest = Guest::new();
    guest.dual_arch_proton();
    fs::remove_file(guest.0.join("Test Proton/files/bin-arm64/wineserver")).unwrap();
    let output = guest
        .proton("bin-arm64", "waitforexitandrun", "play.exe")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(126), "{output:?}");
    assert!(!guest.0.join("events").exists());
}

#[test]
fn arm64_proton_uses_bundled_media_plugins_and_registers_both_decoders() {
    let guest = Guest::new();
    guest.dual_arch_proton();
    // The test host runs shell stand-ins. Give the shim an ARM64 ELF header
    // for its architecture probe while leaving the rest of the script intact.
    fs::create_dir(guest.0.join("probe")).unwrap();
    let mut header = [0u8; 20];
    header[..6].copy_from_slice(b"\x7fELF\x02\x01");
    header[18] = 183;
    fs::write(guest.0.join("probe/arm64"), header).unwrap();
    executable(
        &guest.0.join("probe/od"),
        "#!/bin/sh\n/usr/bin/od \"$1\" \"$2\" \"$3\" probe/arm64\n",
    );
    let lib = guest.0.join("Test Proton/files/lib/wine");
    for part in ["aarch64-windows", "i386-windows", "gstreamer-1.0", "media"] {
        fs::create_dir_all(lib.join(part)).unwrap();
    }
    for arch in ["aarch64-windows", "i386-windows"] {
        fs::write(lib.join(arch).join("winegstreamer.dll"), arch).unwrap();
    }
    for part in ["system32", "syswow64"] {
        fs::create_dir_all(guest.0.join("prefix/drive_c/windows").join(part)).unwrap();
    }
    fs::write(guest.0.join("prefix/.update-timestamp"), "ready").unwrap();
    for tool in ["regsvr32.exe", "kernel32.dll"] {
        fs::write(
            guest.0.join("prefix/drive_c/windows/syswow64").join(tool),
            "test",
        )
        .unwrap();
    }
    executable(
        &guest.0.join("Test Proton/files/bin-arm64/wine"),
        r#"#!/bin/sh
printf '%s\n' "$*" >> events
printf '%s\n' "$GST_PLUGIN_SYSTEM_PATH_1_0" "$LD_LIBRARY_PATH" > media
"#,
    );
    let output = guest
        .proton("bin-arm64", "run", "play.exe")
        .env_remove("LUNET_WINE_BOOTSTRAPPING")
        .env("PATH", "./probe:/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        guest.read("media"),
        "./Test Proton/files/lib/wine/gstreamer-1.0\n./Test Proton/files/lib/wine/media\n"
    );
    assert_eq!(
        guest.read("prefix/drive_c/windows/system32/winegstreamer.dll"),
        "aarch64-windows"
    );
    assert_eq!(
        guest.read("prefix/drive_c/windows/syswow64/winegstreamer.dll"),
        "i386-windows"
    );
    assert_eq!(
        guest.read("events"),
        "regsvr32 /s winegstreamer.dll\nC:\\windows\\syswow64\\regsvr32.exe /s winegstreamer.dll\nplay.exe\n"
    );
}

#[test]
fn steam_does_not_reuse_the_x86_driver_query_for_an_arm64_loader_of_equal_size() {
    let guest = Guest::new();
    guest.dual_arch_proton();
    for (name, headless) in [
        ("bin", "0"),
        ("bin-arm64", "0"),
        ("bin-arm64", "0"),
        ("bin", "1"),
        ("bin-arm64", "1"),
    ] {
        let output = guest
            .proton(name, "run", "D3DDriverQuery64.exe")
            .env_remove("LUNET_NO_D3DQUERY_CACHE")
            .env("LUNET_D3DQUERY_CACHE_DIR", "./query")
            .env("LUNET_STEAM_HEADLESS", headless)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("./Test Proton/files/{name}/wine\n")
        );
    }
    assert_eq!(
        guest
            .read("events")
            .lines()
            .filter(|l| l.ends_with("/wine"))
            .count(),
        2
    );
}

#[test]
fn unusable_media_log_never_prevents_wine_from_launching() {
    let guest = Guest::new();
    fs::create_dir(guest.0.join("run/wine-media-trace.log")).unwrap();
    let output = guest
        .tool("run", "play.exe")
        .env("LUNET_WINE_MEDIA_TRACE", "1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    assert!(guest.read("events").contains("[play.exe]"));
    assert!(guest.read("run/lunet-proton.log").contains("rc=37"));
}

#[test]
fn media_trace_does_not_import_stale_unity_logs_from_the_shared_prefix() {
    let guest = Guest::new();
    let unrelated = guest
        .0
        .join("prefix/drive_c/users/lunet/AppData/LocalLow/Other/Game");
    fs::create_dir_all(&unrelated).unwrap();
    fs::write(unrelated.join("Player.log"), "old private session\n").unwrap();
    let output = guest
        .tool("run", "different.exe")
        .env("LUNET_WINE_MEDIA_TRACE", "1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    let log = guest.read("run/wine-media-trace.log");
    assert!(log.contains("lunet-wine launch"), "{log}");
    assert!(
        !log.contains("private") && !log.contains("Other/Game"),
        "{log}"
    );
}
