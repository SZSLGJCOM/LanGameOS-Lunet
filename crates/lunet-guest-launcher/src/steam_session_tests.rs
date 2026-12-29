use super::*;
use crate::{EVDEV_SHIM_PATH, PROOT_COMPAT_FLAGS, build};

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|a| (*a).to_owned()).collect()
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("lunet-steam-session-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn prepare_host_dir_requires_an_absolute_directory_and_preserves_contents() {
    assert_eq!(
        prepare_host_dir(Path::new(".")).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    let root = scratch("host-dir");
    let install = root.join("steam");
    prepare_host_dir(&install).unwrap();
    assert!(std::fs::read_dir(&install).unwrap().next().is_none());

    let file = install.join("existing");
    std::fs::write(&file, b"keep").unwrap();
    prepare_host_dir(&install).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    assert!(prepare_host_dir(&file).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_plan_has_gamepadui_and_cef_gpu_off() {
    let p = SteamSessionProfile::default();
    assert_eq!(
        p.args(),
        s(&[
            "-gamepadui",
            "-cef-disable-gpu",
            "-cef-disable-gpu-compositing"
        ])
    );
    assert_eq!(
        p.client_argv(),
        s(&[
            "/opt/steam/steamrtarm64/steam",
            "-no-cef-sandbox",
            "-nocrashmonitor",
            "-gamepadui",
            "-cef-disable-gpu",
            "-cef-disable-gpu-compositing",
        ])
    );
    assert_eq!(
        p.plan_text(),
        "-gamepadui\n-cef-disable-gpu\n-cef-disable-gpu-compositing\n"
    );
}

#[test]
fn missing_or_empty_args_file_keeps_the_cef_flags() {
    let root = scratch("missing");
    let o = SteamOverrides::from_rootfs(&root);
    assert_eq!(o, SteamOverrides::default());
    let args = SteamSessionProfile::new(o).args();
    for f in CEF_GPU_OFF_ARGS {
        assert!(
            args.iter().any(|a| a == f),
            "{f} dropped without an args file"
        );
    }
    let file = root.join(USER_ARGS_FILE.trim_start_matches('/'));
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    std::fs::write(&file, "").expect("write");
    let args = SteamSessionProfile::new(SteamOverrides::from_rootfs(&root)).args();
    assert!(CEF_GPU_OFF_ARGS.iter().all(|f| args.iter().any(|a| a == f)));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn user_args_only_extend() {
    let root = scratch("extend");
    let file = root.join(USER_ARGS_FILE.trim_start_matches('/'));
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    // The old dev file format (the full list) and a new extra, with a comment line.
    std::fs::write(
        &file,
        "# dev\n-gamepadui,-cef-disable-gpu\n-steamdeck -no-cef-sandbox\n",
    )
    .expect("write");
    let p = SteamSessionProfile::new(SteamOverrides::from_rootfs(&root));
    assert_eq!(
        p.args(),
        s(&[
            "-gamepadui",
            "-cef-disable-gpu",
            "-cef-disable-gpu-compositing",
            "-steamdeck"
        ])
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn only_the_explicit_opt_out_removes_the_cef_flags() {
    let root = scratch("optout");
    let opt = root.join(CEF_GPU_OPT_OUT_FILE.trim_start_matches('/'));
    std::fs::create_dir_all(opt.parent().expect("parent")).expect("dir");
    std::fs::write(&opt, "").expect("write");
    let p = SteamSessionProfile::new(SteamOverrides::from_rootfs(&root));
    assert!(p.overrides.cef_gpu);
    assert_eq!(p.args(), s(&["-gamepadui"]));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cef_gpu_failed_marker_keeps_the_cef_flags() {
    let root = scratch("gpufailed");
    let opt = root.join(CEF_GPU_OPT_OUT_FILE.trim_start_matches('/'));
    std::fs::create_dir_all(opt.parent().expect("parent")).expect("dir");
    std::fs::write(&opt, "").expect("write");
    std::fs::write(root.join(CEF_GPU_FAILED_FILE.trim_start_matches('/')), "").expect("write");
    let p = SteamSessionProfile::new(SteamOverrides::from_rootfs(&root));
    assert!(!p.overrides.cef_gpu);
    assert_eq!(
        p.args(),
        s(&["-gamepadui", "-cef-disable-gpu", "-cef-disable-gpu-compositing"])
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cef_gpu_env_opts_in_unless_failed_marker() {
    let root = scratch("gpuenv");
    std::fs::create_dir_all(root.join("var/lib/lunet")).expect("dir");
    let on = SteamOverrides::from_rootfs_and_env(&root, Some("1"));
    assert!(on.cef_gpu);
    assert_eq!(SteamSessionProfile::new(on.clone()).args(), s(&["-gamepadui"]));
    assert!(
        SteamSessionProfile::new(on)
            .env()
            .iter()
            .any(|(k, v)| k == CEF_GPU_ENV && v == "1")
    );
    std::fs::write(root.join(CEF_GPU_FAILED_FILE.trim_start_matches('/')), "").expect("write");
    let failed = SteamOverrides::from_rootfs_and_env(&root, Some("1"));
    assert!(!failed.cef_gpu);
    assert_eq!(
        SteamSessionProfile::new(failed).args(),
        s(&["-gamepadui", "-cef-disable-gpu", "-cef-disable-gpu-compositing"])
    );
    let file_only = SteamOverrides::from_rootfs(&root);
    assert!(!file_only.cef_gpu);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn parse_keeps_flags_only_and_is_bounded() {
    assert_eq!(
        SteamOverrides::parse_user_args(" -a, b ,-,--c\n#-x\n"),
        s(&["-a", "--c"])
    );
    let many = "-z ".repeat(MAX_USER_ARGS + 8);
    assert_eq!(SteamOverrides::parse_user_args(&many).len(), MAX_USER_ARGS);
}

#[test]
fn plan_file_is_written_whole() {
    let dir = scratch("plan");
    let path = SteamSessionProfile::default()
        .write_plan(&dir)
        .expect("plan");
    assert_eq!(path, dir.join(PLAN_FILE_NAME));
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        SteamSessionProfile::default().plan_text()
    );
    assert!(!dir.join(format!("{PLAN_FILE_NAME}.tmp")).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn steam_client_profile_keeps_gamepad_ui_with_user_flags() {
    let root = scratch("game-ui");
    let args = root.join(USER_ARGS_FILE.trim_start_matches('/'));
    std::fs::create_dir_all(args.parent().unwrap()).unwrap();
    std::fs::write(args, "-gamepadui -BigPicture -tenfoot -steamdeck -dev").unwrap();
    let profile = SteamSessionProfile::prepare(&root, &root, Some("0")).unwrap();
    let plan = std::fs::read_to_string(root.join(PLAN_FILE_NAME)).unwrap();
    assert_eq!(plan, profile.plan_text());
    assert!(plan.contains("-cef-disable-gpu\n") && plan.contains("-dev\n"));
    assert!(plan.starts_with("-gamepadui\n") && !plan.contains("-silent"));
    assert_eq!(plan.matches("-gamepadui").count(), 1);
    assert!(profile.env().contains(&("STEAMOS".to_owned(), "1".to_owned())));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn session_preparation_preserves_the_previous_plan_on_write_failure() {
    let root = scratch("prepare-plan");
    let rootfs = root.join("rootfs");
    let runtime = root.join("run");
    std::fs::create_dir(&rootfs).unwrap();
    std::fs::create_dir(&runtime).unwrap();
    let plan = runtime.join(PLAN_FILE_NAME);
    let tmp = runtime.join(format!("{PLAN_FILE_NAME}.tmp"));
    std::fs::write(&plan, b"previous\n").unwrap();
    std::fs::create_dir(&tmp).unwrap();
    assert!(SteamSessionProfile::prepare(&rootfs, &runtime, None).is_err());
    assert_eq!(std::fs::read(&plan).unwrap(), b"previous\n");

    std::fs::remove_dir(&tmp).unwrap();
    for (env, expected_gpu) in [(None, true), (Some("0"), false)] {
        let profile = SteamSessionProfile::prepare(&rootfs, &runtime, env).unwrap();
        assert_eq!(profile.overrides.cef_gpu, expected_gpu);
        assert_eq!(std::fs::read_to_string(&plan).unwrap(), profile.plan_text());
        assert!(!tmp.exists());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn launcher_script_matches_the_profile() {
    let sh = LAUNCHER_SCRIPT;
    assert!(sh.starts_with("#!/bin/bash\n"));
    assert!(sh.contains(&format!("S={STEAM_ROOT}\n")));
    assert!(sh.contains(&format!(
        "PLAN={}/{PLAN_FILE_NAME}\n",
        crate::GUEST_RUNTIME_DIR
    )));
    assert!(sh.contains(&format!("USER_ARGS_FILE={USER_ARGS_FILE}\n")));
    assert!(sh.contains(&format!("CEF_GPU_OPT_OUT={CEF_GPU_OPT_OUT_FILE}\n")));
    assert!(sh.contains(&format!("CEF_GPU_FAILED={CEF_GPU_FAILED_FILE}\n")));
    assert!(sh.contains(&format!("export HOME={STEAM_HOME};")));
    let client = STEAM_CLIENT.replacen(STEAM_ROOT, "$S", 1);
    assert!(sh.contains(&format!(
        "{client} {} \"${{ARGS[@]}}\"",
        CLIENT_ARGS.join(" ")
    )));
    assert!(sh.contains(&format!("add {UI_ARG}\n")));
    assert!(sh.contains(&format!("add {}\n", CEF_GPU_OFF_ARGS.join(" "))));
    let lib = SteamSessionProfile::client_library_path().replace(STEAM_ROOT, "$S");
    assert!(sh.contains(&format!("LD_LIBRARY_PATH={lib}$")));
    assert!(sh.contains("STEAM_RUNTIME=0 STEAMOS=1 SteamDeck=${SteamDeck:-1}"));
    assert!(sh.contains("Xwayland :1 -ac"));
    assert!(sh.contains("export DISPLAY=:1"));
    assert!(sh.contains(r#"[ -S "/tmp/.X11-unix/X$n" ]"#));
    assert!(sh.contains("unset DISPLAY\n  start_xwayland"));
    // Limit retries to the current client startup, even after a large update.
    assert!(sh.contains("post-verify handoff re-exec"));
    assert!(sh.contains("steam_no_post_verify_handoff"));
    assert!(sh.contains("last_startup_block"));
    assert!(sh.contains("HANDOFF_BLOCK=/run/lunet/handoff-last-startup.txt"));
    assert!(sh.contains("trigger verify-ok-no-webhelper"));
    assert!(sh.contains("skip steam-not-started"));
    assert!(sh.contains("/dev/dri/card"));
    assert!(sh.contains("attempts exhausted"));
    assert!(sh.contains("start_xwayland || true\n    lunet_steam_gl"));
    assert!(sh.contains("gamescope-backend-failed"));
    assert!(!sh.contains("log_since"));
    assert!(sh.contains("fallback last150"));
    assert!(sh.contains("block_has"));
    assert!(sh.contains("STDERR_FULL=/run/lunet/steam-stderr-full.log"));
    assert!(sh.contains("POST_VERIFY_GAP=/run/lunet/post-verify-gap.txt"));
    assert!(sh.contains(r#"capture_post_verify_gap "$i" "$rc""#));
    assert!(sh.contains(r#": > "$STDERR_FULL""#));
    assert!(sh.contains("steam_no_stderr_full"));
    // The ARM64 client loads vgui2 from bin/ and launches the browser through taskset.
    assert!(sh.contains(r#"lunet_steam_link "$S/bin/vgui2_s.so" ../steamrtarm64/vgui2_s.so"#));
    assert!(sh.contains("steam_no_vgui2_bin_link"));
    assert!(sh.contains("steam_no_taskset_ensure"));
    assert!(sh.contains("cp -a /var/lib/lunet/bin/taskset /usr/bin/taskset"));
    assert!(sh.contains("steam_no_nss_ensure"));
    assert!(sh.contains("NSS_STASH=/var/lib/lunet/lib/nss"));
    assert!(sh.contains(r#"cp -f "$NSS_STASH/$n" "/usr/lib/$n""#));
    assert!(sh.contains("steam_no_atk_cups_ensure"));
    assert!(sh.contains("ATK_CUPS_STASH=/var/lib/lunet/lib/atk-cups"));
    assert!(sh.contains(r#"cp -f "$ATK_CUPS_STASH/$n" "/usr/lib/$n""#));
    assert!(sh.contains("steam_no_nm_ensure"));
    assert!(sh.contains("NM_STASH=/var/lib/lunet/lib/nm"));
    assert!(sh.contains(r#"cp -f "$NM_STASH/libnm.so.0" /usr/lib/libnm.so.0"#));
    assert!(sh.contains("steam_no_system_dbus"));
    assert!(sh.contains(r#"dbus-daemon --config-file="$SYS_DBUS_CONF" --nofork"#));
    assert!(sh.contains("/run/dbus/system_bus_socket"));
    assert!(sh.contains("dbus-system-lunet.conf"));
    assert!(sh.contains("dbus-launch-wrap"));
    assert!(sh.contains("/var/lib/lunet/lib/dbus-k"));
    // Never removes anything outside its own temp paths, never handles account data.
    assert!(!sh.contains("rm -rf"));
    for word in ["password", "userdata", "loginusers", "config.vdf"] {
        assert!(!sh.to_lowercase().contains(word), "{word}");
    }
}

#[test]
fn launcher_checks_client_links_on_each_attempt() {
    let sh = LAUNCHER_SCRIPT;
    let loop_start = sh.find("for ((i=1; i<=attempt_limit; i++)); do").unwrap();
    let client = sh.find("$S/steamrtarm64/steam -no-cef-sandbox").unwrap();
    assert!(sh[loop_start..client].contains("\n  lunet_steam_client_links\n"));
    assert!(sh.contains(r#"lunet_steam_link "$HOME/.steam/sdkarm64" "$S/linuxarm64""#));
    assert!(sh.contains(r#"export PATH="$PATH:$S/steamrtarm64/pv-runtime/steam-runtime-steamrt/bin""#));
}

#[test]
fn proot_spec_runs_the_launcher_with_preload_flags_and_dns() {
    let dirs = SessionDirs {
        native_lib_dir: "/n/arm64".into(),
        rootfs: "/data/g/rootfs".into(),
        runtime_dir: "/data/g/run".into(),
        tmp_dir: "/data/g/tmp".into(),
    };
    let input = InputDevices { binds: vec![] };
    let spec = SteamSessionProfile::default().proot_spec(
        &dirs,
        "wayland-lunet",
        Some("/data/g/run/resolv.conf"),
        vec![("LUNET_AUDIO_RING".into(), "/run/lunet/audio.ring".into())],
        Some(input),
    );
    let plan = build(&spec).expect("plan");
    let argv: Vec<&str> = plan.argv.iter().map(String::as_str).collect();
    for f in PROOT_COMPAT_FLAGS {
        assert!(argv.contains(&f));
    }
    assert!(argv.contains(&"/data/g/run:/run/lunet"));
    assert!(argv.contains(&"/data/g/run/shm:/dev/shm"));
    assert!(argv.contains(&"/data/g/run/resolv.conf:/etc/resolv.conf"));
    let preload = format!("LD_PRELOAD={EVDEV_SHIM_PATH}");
    assert!(argv.contains(&preload.as_str()));
    assert!(!plan.env.contains_key("LD_PRELOAD") && !plan.env.contains_key("LD_LIBRARY_PATH"));
    assert_eq!(argv.last(), Some(&LAUNCHER_PATH));
    assert_eq!(plan.env["HOME"], "/root"); // the script switches to STEAM_HOME
    assert_eq!(plan.env["STEAM_RUNTIME"], "0");
    assert_eq!(plan.env["LUNET_AUDIO_RING"], "/run/lunet/audio.ring");
    assert!(!plan.env.keys().any(|k| k.starts_with("BOX64_")));
    assert!(SteamSessionProfile::binds(None).is_empty());
}

#[test]
fn engineering_cef_exp_env_is_optional_and_sourced_when_present() {
    let sh = LAUNCHER_SCRIPT;
    assert!(sh.contains("CEF_EXP_ENV=/var/lib/lunet/cef_exp.env\n"));
    assert!(
        sh.contains("if [ -f \"$CEF_EXP_ENV\" ]; then"),
        "opt-in source must be gated on the file existing"
    );
    assert!(sh.contains(". \"$CEF_EXP_ENV\""));
    // Default Xwayland size stays 1280x800; the geometry string follows BL_*.
    assert!(sh.contains("export BL_WIDTH=\"${BL_WIDTH:-1280}\""));
    assert!(sh.contains("export BL_HEIGHT=\"${BL_HEIGHT:-800}\""));
    assert!(sh.contains("Xwayland :1 -ac -geometry \"${BL_WIDTH}x${BL_HEIGHT}\" >/run/lunet/xwayland.log"));
    assert!(
        !sh.lines().any(|l| {
            let trimmed = l.trim_start();
            !trimmed.starts_with('#') && trimmed.contains("Xwayland") && trimmed.contains("-retro")
        }),
        "Xwayland must not pass -retro (checkerboard stipple causes artifacted SteamOS background)"
    );
}


const GL_GATE_SCRIPT: &str = include_str!("../guest/lunet-gl-gate");

fn bash_command() -> std::process::Command {
    let candidates = [
        "/bin/bash",
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files\Git\usr\bin\bash.exe",
    ];
    let path = candidates
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .expect("bash is required to execute lunet-gl-gate");
    std::process::Command::new(path)
}

fn run_gl_gate(tag: &str, preamble: &str) -> String {
    let dir = scratch(tag);
    std::fs::write(dir.join("lunet-gl-gate"), GL_GATE_SCRIPT.replace("\r\n", "\n"))
        .unwrap();
    let mut runner = format!(
        "#!/bin/bash\nset -e\ndate() {{ printf 0; }}\nexport LUNET_GUEST_GL=zink\n{preamble}\n. ./lunet-gl-gate\nLUNET_GL_LOG=./gl-gate.jsonl\nmkdir -p ./run\nlunet_gl_gate steam >/dev/null\n"
    );
    runner.push_str(
        r#"if [ -n "${MESA_VK_WSI_DEBUG+x}" ]; then
  printf 'MESA_VK_WSI_DEBUG=%s\n' "$MESA_VK_WSI_DEBUG"
else
  printf 'MESA_VK_WSI_DEBUG_UNSET\n'
fi
printf 'GALLIUM_DRIVER=%s\n' "${GALLIUM_DRIVER-}"
printf 'LIBGL_KOPPER_DRI2=%s\n' "${LIBGL_KOPPER_DRI2-}"
"#,
    );
    std::fs::write(dir.join("run.sh"), runner).unwrap();
    let out = bash_command()
        .arg("./run.sh")
        .current_dir(&dir)
        .output()
        .expect("run lunet-gl-gate");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "lunet-gl-gate failed: status={:?} stdout={stdout} stderr={stderr}",
        out.status
    );
    stdout.replace("\r\n", "\n")
}

#[test]
fn gl_gate_refreshes_only_the_requested_turnip_manifest() {
    let dir = scratch("turnip-report");
    let gate = GL_GATE_SCRIPT.replace("\r\n", "\n").replace("/run/lunet/", "./run/");
    std::fs::write(dir.join("gate"), gate).unwrap();
    let script = r#"set -eu
. ./gate
mkdir -p run
touch icd.json bridge.json
LUNET_GL_PROBE=/bin/bash
LUNET_GUEST_GL=zink
VK_DRIVER_FILES=icd.json:bridge.json
unset VK_ICD_FILENAMES LUNET_VK_COLLECT_FORCE LUNET_TURNIP_COLLECT_ICD
timeout() { printf '%s\n' "$5 $6 $7" >> calls; }
echo stale > run/turnip-collect.txt
lunet_gl_gate steam
test ! -e calls
LUNET_TURNIP_COLLECT_ICD=icd.json
lunet_gl_gate steam
test "$(cat calls)" = 'vkcollect icd.json ./run/turnip-collect.txt'
VK_DRIVER_FILES=bridge.json
lunet_gl_gate steam
test "$(wc -l < calls)" -eq 1
"#;
    let output = bash_command().arg("-c").arg(script).current_dir(&dir).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn gl_gate_default_still_exports_sw_wsi() {
    let sh = GL_GATE_SCRIPT;
    assert!(
        sh.contains("LUNET_EXP_KEEP_MESA_VK_WSI_DEBUG"),
        "opt-in keep switch must exist"
    );
    assert!(
        sh.contains("export MESA_VK_WSI_DEBUG=sw\n"),
        "product default must still force sw when nothing is set"
    );
    assert!(
        !sh.contains("export GALLIUM_DRIVER=zink LIBGL_KOPPER_DRI2=1 MESA_VK_WSI_DEBUG=sw\n"),
        "unconditional sw export must not remain"
    );
    // lunet-steam sources cef_exp.env before the gate so a keep flag or WSI value can win.
    assert!(LAUNCHER_SCRIPT.contains("LUNET_EXP_KEEP_MESA_VK_WSI_DEBUG=1"));
    assert!(
        LAUNCHER_SCRIPT.find("CEF_EXP_ENV=/var/lib/lunet/cef_exp.env")
            < LAUNCHER_SCRIPT.find(". /usr/lib/lunet/lunet-gl-gate")
    );

    let out = run_gl_gate("gl-gate-default", "");
    assert!(
        out.contains("MESA_VK_WSI_DEBUG=sw\n"),
        "default must still export sw, got {out:?}"
    );
    assert!(out.contains("GALLIUM_DRIVER=zink\n"));
    assert!(out.contains("LIBGL_KOPPER_DRI2=1\n"));
}

#[test]
fn gl_gate_preserves_cef_exp_wsi_debug_and_keep_switch() {
    let already = run_gl_gate("gl-gate-noshm", "export MESA_VK_WSI_DEBUG=noshm\n");
    assert!(
        already.contains("MESA_VK_WSI_DEBUG=noshm\n"),
        "already-set value must win over gl-gate, got {already:?}"
    );
    assert!(already.contains("GALLIUM_DRIVER=zink\n"));

    let empty = run_gl_gate("gl-gate-empty", "export MESA_VK_WSI_DEBUG=\n");
    assert!(
        empty.contains("MESA_VK_WSI_DEBUG=\n"),
        "empty but set value must not be replaced with sw, got {empty:?}"
    );

    let unset_without_keep = run_gl_gate("gl-gate-unset", "unset MESA_VK_WSI_DEBUG\n");
    assert!(
        unset_without_keep.contains("MESA_VK_WSI_DEBUG=sw\n"),
        "unset without the keep switch still gets the product default, got {unset_without_keep:?}"
    );

    let keep_unset = run_gl_gate(
        "gl-gate-keep-unset",
        "export LUNET_EXP_KEEP_MESA_VK_WSI_DEBUG=1\nunset MESA_VK_WSI_DEBUG\n",
    );
    assert!(
        keep_unset.contains("MESA_VK_WSI_DEBUG_UNSET\n"),
        "keep switch must let unset stick, got {keep_unset:?}"
    );
    assert!(keep_unset.contains("GALLIUM_DRIVER=zink\n"));
}

/// Runs lunet-steam's CEF GPU block and GL gate call (as laid out in the script) with a stub
/// `lunet_steam_gl` that sources the real gate; prints the WSI value seen right after the gate
/// and at the end of the section.
fn run_steam_gpu_then_gate(tag: &str, gpu_wanted: bool) -> String {
    const START: &str = "# When the CEF GPU path is on, Mesa software WSI";
    const END: &str = "ARGS=()\n";
    let launcher = LAUNCHER_SCRIPT.replace("\r\n", "\n");
    let start = launcher.find(START).expect("cef gpu block start");
    let end = start + launcher[start..].find(END).expect("ARGS=() after the gate call");
    let section = &launcher[start..end];
    assert!(
        section.contains("[ \"$LUNET_STEAM_GS\" = 1 ] || lunet_steam_gl\n"),
        "gate call must follow the CEF GPU block, got {section:?}"
    );
    let dir = scratch(tag);
    std::fs::write(dir.join("lunet-gl-gate"), GL_GATE_SCRIPT.replace("\r\n", "\n")).unwrap();
    let wanted = if gpu_wanted { 0 } else { 1 };
    let runner = format!(
        "#!/bin/bash\nset -e\ndate() {{ printf 0; }}\nexport LUNET_GUEST_GL=zink\nunset MESA_VK_WSI_DEBUG LUNET_EXP_KEEP_MESA_VK_WSI_DEBUG LUNET_STEAM_CEF_GPU GALLIUM_DRIVER\nLUNET_STEAM_GS=0\nmkdir -p ./run\nlunet_cef_gpu_wanted() {{ return {wanted}; }}\nlunet_steam_gl() {{\n  . ./lunet-gl-gate\n  LUNET_GL_LOG=./gl-gate.jsonl\n  lunet_gl_gate steam >/dev/null 2>&1\n  printf 'AT_GATE=%s\\n' \"${{MESA_VK_WSI_DEBUG-unset}}\"\n}}\n{section}printf 'FINAL=%s\\n' \"${{MESA_VK_WSI_DEBUG-unset}}\"\n"
    );
    std::fs::write(dir.join("run.sh"), runner).unwrap();
    let out = bash_command()
        .arg("./run.sh")
        .current_dir(&dir)
        .output()
        .expect("run lunet-steam gpu/gate section");
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(
        out.status.success(),
        "section failed: status={:?} stdout={stdout} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

#[test]
fn steam_gpu_on_gate_never_writes_sw_wsi() {
    let out = run_steam_gpu_then_gate("steam-gpu-on-gate", true);
    assert!(
        out.contains("AT_GATE=unset\n"),
        "with CEF GPU on, the gate must see the keep switch and not export sw, got {out:?}"
    );
    assert!(out.contains("FINAL=unset\n"), "got {out:?}");
}

#[test]
fn steam_gpu_off_gate_still_exports_sw_wsi() {
    let out = run_steam_gpu_then_gate("steam-gpu-off-gate", false);
    assert!(out.contains("AT_GATE=sw\n"), "GPU-off default unchanged, got {out:?}");
    assert!(out.contains("FINAL=sw\n"), "got {out:?}");
}

fn extract_webhelper_shim() -> String {
    let (_, body) = LAUNCHER_SCRIPT.split_once("<<'SHIM'").expect("webhelper shim");
    let (_, body) = body.split_once('\n').expect("webhelper script");
    let (script, _) = body.split_once("\nSHIM\n").expect("webhelper heredoc terminator");
    assert!(script.starts_with("#!/bin/bash\n"));
    script.to_string()
}

fn run_webhelper_shim(tag: &str, preamble: &str) -> String {
    run_webhelper_shim_args(tag, preamble, "")
}

const FAKE_TASKSET_ARGV: &str = "#!/bin/bash\nif [ \"$#\" -eq 2 ] && [ \"$2\" = true ]; then exit 0; fi\nprintf 'ARGV:'; printf ' <%s>' \"$@\"; printf '\\n'\n";

fn run_webhelper_shim_args(tag: &str, preamble: &str, extra_helper_args: &str) -> String {
    run_webhelper_shim_fake(tag, preamble, extra_helper_args, FAKE_TASKSET_ARGV).0
}

fn run_webhelper_shim_fake(
    tag: &str,
    preamble: &str,
    extra_helper_args: &str,
    fake_taskset: &str,
) -> (String, PathBuf) {
    let dir = scratch(tag);
    let shim = extract_webhelper_shim();
    assert!(
        shim.contains("LUNET_EXP_OZONE_WAYLAND"),
        "shim must honor the ozone opt-in"
    );
    std::fs::create_dir_all(dir.join("usr/bin")).unwrap();
    let fake = dir.join("usr/bin/taskset");
    std::fs::write(&fake, fake_taskset).unwrap();
    // Point the shim's hardcoded real=/usr/bin/taskset at our fake.
    let real = fake.to_string_lossy().replace('\\', "/");
    let shim = shim.replace("real=/usr/bin/taskset", &format!("real={real}"));
    std::fs::write(dir.join("taskset-shim"), shim.replace("\r\n", "\n")).unwrap();
    std::fs::write(
        dir.join("run.sh"),
        format!(
            "#!/bin/bash\nset -e\nchmod 755 ./usr/bin/taskset ./taskset-shim\n{preamble}\n./taskset-shim 0x7c ./steamwebhelper --type=gpu-process {extra_helper_args}\n"
        ),
    )
    .unwrap();
    let out = bash_command()
        .arg("./run.sh")
        .current_dir(&dir)
        .output()
        .expect("run webhelper shim");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "webhelper shim failed: status={:?} stdout={stdout} stderr={stderr}",
        out.status
    );
    (stdout.replace("\r\n", "\n"), dir)
}

#[test]
fn webhelper_shim_ozone_wayland_is_opt_in() {
    assert!(LAUNCHER_SCRIPT.contains("LUNET_EXP_OZONE_WAYLAND=1"));
    assert!(
        LAUNCHER_SCRIPT.contains("--ozone-platform=wayland"),
        "shim must append the ozone flag only when the opt-in is set"
    );

    let off = run_webhelper_shim(
        "shim-ozone-off",
        "unset LUNET_EXP_OZONE_WAYLAND\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        off.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process>\n"),
        "default must not add ozone, got {off:?}"
    );
    assert!(
        !off.contains("--ozone-platform=wayland"),
        "default must not add ozone, got {off:?}"
    );

    let on = run_webhelper_shim(
        "shim-ozone-on",
        "export LUNET_EXP_OZONE_WAYLAND=1\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        on.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland>\n"),
        "opt-in must append ozone after existing args, got {on:?}"
    );

    let native_on = run_webhelper_shim(
        "shim-ozone-native-direct",
        "unset LUNET_EXP_OZONE_WAYLAND\nexport LUNET_VFS_ROOTFS=/rootfs\nexport WAYLAND_DISPLAY=wayland-lunet\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        native_on.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland>\n"),
        "NativeDirect with WAYLAND_DISPLAY must route CEF through Ozone/Wayland, got {native_on:?}"
    );

    let native_opt_out = run_webhelper_shim(
        "shim-ozone-native-opt-out",
        "unset LUNET_EXP_OZONE_WAYLAND\nexport LUNET_VFS_ROOTFS=/rootfs\nexport WAYLAND_DISPLAY=wayland-lunet\nexport LUNET_STEAM_CEF_OZONE=0\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        !native_opt_out.contains("--ozone-platform=wayland"),
        "LUNET_STEAM_CEF_OZONE=0 must still suppress Ozone/Wayland under NativeDirect, got {native_opt_out:?}"
    );
}


#[test]
fn webhelper_shim_cef_angle_vulkan_is_opt_in() {
    assert!(LAUNCHER_SCRIPT.contains("LUNET_EXP_CEF_ANGLE_VULKAN=1"));
    assert!(LAUNCHER_SCRIPT.contains("--use-angle=vulkan"));
    assert!(LAUNCHER_SCRIPT.contains("lunet_chrome_merge_argv"));

    let off = run_webhelper_shim(
        "shim-angle-off",
        "unset LUNET_EXP_CEF_ANGLE_VULKAN\nexport LUNET_EXP_OZONE_WAYLAND=1\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        off.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland>\n"),
        "ozone-only must not add angle/vulkan, got {off:?}"
    );
    assert!(!off.contains("--use-angle=vulkan"), "ozone-only must not add angle, got {off:?}");

    let on = run_webhelper_shim(
        "shim-angle-on",
        "export LUNET_EXP_OZONE_WAYLAND=1\nexport LUNET_EXP_CEF_ANGLE_VULKAN=1\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        on.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland> <--use-gl=angle> <--use-angle=vulkan> <--enable-features=Vulkan>\n"),
        "both opt-ins must append ozone then angle, got {on:?}"
    );
}

#[test]
fn webhelper_shim_gpu_gate_uses_angle_gles_and_ozone() {
    let on = run_webhelper_shim(
        "shim-gpu-gles",
        "export LUNET_STEAM_CEF_GPU=1\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        on.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland> <--use-gl=angle> <--use-angle=gles>\n"),
        "GPU gate must use ANGLE-GLES + ozone, got {on:?}"
    );
    assert!(!on.contains("--use-angle=vulkan"), "default GPU path must not use ANGLE-Vulkan, got {on:?}");

    let no_ozone = run_webhelper_shim(
        "shim-gpu-no-ozone",
        "export LUNET_STEAM_CEF_GPU=1\nexport LUNET_STEAM_CEF_OZONE=0\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        no_ozone.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--use-gl=angle> <--use-angle=gles>\n"),
        "LUNET_STEAM_CEF_OZONE=0 must suppress ozone, got {no_ozone:?}"
    );
    assert!(!no_ozone.contains("--ozone-platform=wayland"), "got {no_ozone:?}");

    let direct_egl = run_webhelper_shim(
        "shim-gpu-egl",
        "export LUNET_STEAM_CEF_GPU=1\nexport LUNET_STEAM_CEF_GL=egl\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        direct_egl.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland> <--use-gl=egl> <--use-cmd-decoder=validating> <--disable-gpu-shader-disk-cache>\n"),
        "LUNET_STEAM_CEF_GL=egl must select direct Mesa EGL with validating decoder, got {direct_egl:?}"
    );

    let angle_gl = run_webhelper_shim(
        "shim-gpu-angle-gl",
        "export LUNET_STEAM_CEF_GPU=1\nexport LUNET_STEAM_CEF_GL=angle-gl\nexport LUNET_WEBHELPER_MASK=0xf0\n",
    );
    assert!(
        angle_gl.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland> <--use-gl=angle> <--use-angle=gl> <--disable-gpu-shader-disk-cache>\n"),
        "LUNET_STEAM_CEF_GL=angle-gl must select ANGLE desktop GL, got {angle_gl:?}"
    );
}

#[test]
fn webhelper_shim_merges_enable_features_instead_of_overriding() {
    let on = run_webhelper_shim_args(
        "shim-merge-features",
        "export LUNET_EXP_OZONE_WAYLAND=1\nexport LUNET_EXP_CEF_ANGLE_VULKAN=1\nexport LUNET_WEBHELPER_MASK=0xf0\n",
        "--enable-features=UseOzonePlatform,Foo",
    );
    assert!(
        on.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--ozone-platform=wayland> <--use-gl=angle> <--use-angle=vulkan> <--enable-features=UseOzonePlatform,Foo,Vulkan>\n"),
        "Vulkan must merge into Steam's feature list, got {on:?}"
    );
    assert_eq!(
        on.matches("--enable-features=").count(),
        1,
        "must leave a single --enable-features, got {on:?}"
    );
}

// ---- Engineering webhelper debug channel (LUNET_STEAM_USER_ARGS / WAYLAND_DEBUG / EGL_LOG_LEVEL) ----

const FAKE_TASKSET_DEBUG: &str = "#!/bin/bash\nif [ \"$#\" -eq 2 ] && [ \"$2\" = true ]; then exit 0; fi\nprintf 'ARGV:'; printf ' <%s>' \"$@\"; printf '\\n'\nprintf 'ENV WAYLAND_DEBUG=%s EGL_LOG_LEVEL=%s\\n' \"${WAYLAND_DEBUG-unset}\" \"${EGL_LOG_LEVEL-unset}\"\necho WLDEBUG-LINE-0123456789 >&2\n";

fn flag_fn_body(script: &str) -> String {
    let start = script
        .find("lunet_wh_debug_flag_ok() {")
        .expect("lunet_wh_debug_flag_ok");
    let mut body = Vec::new();
    for line in script[start..].lines().map(str::trim) {
        body.push(line);
        if line == "}" {
            return body.join("\n");
        }
    }
    panic!("end of lunet_wh_debug_flag_ok not found");
}

#[test]
fn webhelper_debug_flag_whitelist_is_the_same_in_lunet_steam_and_shim() {
    let shim = extract_webhelper_shim();
    let (outer, _) = LAUNCHER_SCRIPT.split_once("<<'SHIM'").unwrap();
    assert_eq!(flag_fn_body(outer), flag_fn_body(&shim));
}

fn route_user_args(tag: &str, user_args: &str) -> String {
    let start = LAUNCHER_SCRIPT
        .find("# Engineering webhelper debug flags")
        .expect("user args routing block");
    let rest = &LAUNCHER_SCRIPT[start..];
    let end = rest.find("export LUNET_WH_DEBUG_ARGS\n").expect("routing block end");
    let block = &rest[..end];
    let dir = scratch(tag);
    let mut runner = String::from(
        "#!/bin/bash\nset -e\nARGS=()\nadd() { local a; for a in \"$@\"; do case \" ${ARGS[*]} \" in *\" $a \"*) ;; *) ARGS+=(\"$a\");; esac; done; }\n",
    );
    runner.push_str(&format!("export LUNET_STEAM_USER_ARGS='{user_args}'\n"));
    runner.push_str(block);
    runner.push_str("printf 'ARGS:'; printf ' <%s>' \"${ARGS[@]}\"; printf '\\n'\nprintf 'WH:%s\\n' \"$LUNET_WH_DEBUG_ARGS\"\n");
    std::fs::write(dir.join("run.sh"), runner.replace("\r\n", "\n")).unwrap();
    let out = bash_command()
        .arg("./run.sh")
        .current_dir(&dir)
        .output()
        .expect("run user args routing");
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(
        out.status.success(),
        "routing failed: {stdout} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

#[test]
fn steam_user_args_route_whitelisted_flags_to_webhelper_only() {
    let out = route_user_args(
        "route-user-args",
        "--in-process-gpu,--v=1 --vmodule=*/gpu/*=2,viz*=1 -console --enable-logging=stderr",
    );
    assert!(out.contains("ARGS: <-console>\n"), "{out:?}");
    assert!(
        out.contains("WH:--in-process-gpu --v=1 --vmodule=*/gpu/*=2,viz*=1 --enable-logging=stderr\n"),
        "{out:?}"
    );
    let off = route_user_args("route-user-args-off", "");
    assert!(off.contains("ARGS:\n") || off.contains("ARGS: <>\n"), "{off:?}");
    assert!(off.contains("WH:\n"), "default must pass nothing to webhelper: {off:?}");
}

#[test]
fn webhelper_shim_debug_channel_is_off_by_default() {
    let (out, dir) = run_webhelper_shim_fake(
        "shim-debug-off",
        "unset LUNET_WH_DEBUG_ARGS LUNET_DEBUG_WAYLAND_DEBUG LUNET_DEBUG_EGL_LOG_LEVEL WAYLAND_DEBUG EGL_LOG_LEVEL\nexport LUNET_WEBHELPER_MASK=0xf0\nexport LUNET_WH_WAYLAND_DEBUG_LOG=./wl.log\n",
        "",
        FAKE_TASKSET_DEBUG,
    );
    assert!(
        out.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process>\n"),
        "{out:?}"
    );
    assert!(out.contains("ENV WAYLAND_DEBUG=unset EGL_LOG_LEVEL=unset\n"), "{out:?}");
    assert!(!dir.join("wl.log").exists(), "no wayland debug log by default");
}

#[test]
fn webhelper_shim_debug_channel_accepts_whitelisted_values() {
    let (out, dir) = run_webhelper_shim_fake(
        "shim-debug-on",
        "export LUNET_WEBHELPER_MASK=0xf0\nexport LUNET_WH_DEBUG_ARGS='--in-process-gpu --v=1 --vmodule=*/gpu/*=2'\nexport LUNET_DEBUG_WAYLAND_DEBUG=client\nexport LUNET_DEBUG_EGL_LOG_LEVEL=debug\nexport LUNET_WH_WAYLAND_DEBUG_LOG=./wl.log\nexport LUNET_WH_WAYLAND_DEBUG_MAX=100000\n",
        "",
        FAKE_TASKSET_DEBUG,
    );
    assert!(
        out.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--in-process-gpu> <--v=1> <--vmodule=*/gpu/*=2>\n"),
        "{out:?}"
    );
    assert!(out.contains("ENV WAYLAND_DEBUG=client EGL_LOG_LEVEL=debug\n"), "{out:?}");
    let log = wait_for_log(&dir.join("wl.log"), |b| {
        String::from_utf8_lossy(b).contains("WLDEBUG-LINE-0123456789")
    });
    assert!(
        String::from_utf8_lossy(&log).contains("WLDEBUG-LINE-0123456789"),
        "webhelper stderr must land in the wayland debug log: {log:?}"
    );
}

/// stderr reaches the log through an async `head -c`; poll briefly.
fn wait_for_log(path: &std::path::Path, done: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    for _ in 0..100 {
        let got = std::fs::read(path).unwrap_or_default();
        if done(&got) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    std::fs::read(path).unwrap_or_default()
}

#[test]
fn webhelper_shim_wayland_debug_log_is_capped() {
    let (_, dir) = run_webhelper_shim_fake(
        "shim-debug-cap",
        "export LUNET_WEBHELPER_MASK=0xf0\nexport LUNET_DEBUG_WAYLAND_DEBUG=1\nexport LUNET_WH_WAYLAND_DEBUG_LOG=./wl.log\nexport LUNET_WH_WAYLAND_DEBUG_MAX=10\n",
        "",
        FAKE_TASKSET_DEBUG,
    );
    let log = wait_for_log(&dir.join("wl.log"), |b| b.len() >= 10);
    assert_eq!(log.len(), 10, "log must stop at LUNET_WH_WAYLAND_DEBUG_MAX: {log:?}");

    let (out, dir) = run_webhelper_shim_fake(
        "shim-debug-full",
        "export LUNET_WEBHELPER_MASK=0xf0\nexport LUNET_DEBUG_WAYLAND_DEBUG=1\nexport LUNET_WH_WAYLAND_DEBUG_LOG=./wl.log\nexport LUNET_WH_WAYLAND_DEBUG_MAX=10\nprintf 0123456789 > ./wl.log\n",
        "",
        FAKE_TASKSET_DEBUG,
    );
    assert!(
        out.contains("ENV WAYLAND_DEBUG=unset"),
        "a full log must turn WAYLAND_DEBUG off for this launch: {out:?}"
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(std::fs::read(dir.join("wl.log")).unwrap(), b"0123456789");
}

#[test]
fn webhelper_shim_debug_channel_rejects_other_values() {
    let (out, dir) = run_webhelper_shim_fake(
        "shim-debug-reject",
        "export LUNET_WEBHELPER_MASK=0xf0\nexport LUNET_WH_DEBUG_ARGS='--no-sandbox --remote-debugging-port=9222 --v=12 --in-process-gpu'\nexport LUNET_DEBUG_WAYLAND_DEBUG=all\nexport LUNET_DEBUG_EGL_LOG_LEVEL=verbose\nexport LUNET_WH_WAYLAND_DEBUG_LOG=./wl.log\n",
        "",
        FAKE_TASKSET_DEBUG,
    );
    assert!(
        out.contains("ARGV: <0xf0> <./steamwebhelper> <--type=gpu-process> <--in-process-gpu>\n"),
        "only whitelisted flags may reach webhelper: {out:?}"
    );
    assert!(!out.contains("--no-sandbox") && !out.contains("9222"), "{out:?}");
    assert!(out.contains("ENV WAYLAND_DEBUG=unset EGL_LOG_LEVEL=unset\n"), "{out:?}");
    assert!(!dir.join("wl.log").exists());
}

#[test]
fn wayland_debug_log_is_reset_per_session() {
    assert!(LAUNCHER_SCRIPT.contains(
        "LUNET_WH_WAYLAND_DEBUG_LOG=/run/lunet/webhelper-wayland-debug.log\nrm -f \"$LUNET_WH_WAYLAND_DEBUG_LOG\""
    ));
}

#[test]
fn guest_uses_identical_client_ui_for_game_and_library_even_without_a_plan() {
    let script = LAUNCHER_SCRIPT;
    let env = &script[script.find("export STEAM_RUNTIME=0 STEAMOS=1").unwrap()..script.find("# Engineering-only optional env").unwrap()];
    let args = &script[script.find("\nARGS=()\n").unwrap()..script.find("# Plan or env may disagree").unwrap()];
    let dir = scratch("game-args");
    let runner = format!(r#"
set -eu
PLAN=./plan
USER_ARGS_FILE=./user
CEF_GPU_OPT_OUT=./gpu
CEF_GPU_FAILED=./failed
LUNET_STEAM_USER_ARGS="-console -BigPicture"
launch() {{
  export STEAMOS=1 SteamDeck=1
  {env}
  {args}
  [[ "${{ARGS[0]}}" == -gamepadui ]]
}}
echo '-gamepadui,-steamdeck' > "$USER_ARGS_FILE"
for request in "" steam://open/downloads steam://install/4185400 steam://controllerconfig/620/123 steam://rungameid/620; do
  launch "$request"
  [[ "${{ARGS[*]}}" == '-gamepadui -cef-disable-gpu -cef-disable-gpu-compositing -steamdeck -console -BigPicture' ]]
  [[ "$STEAMOS" == 1 && "$SteamDeck" == 1 && "$STEAM_RUNTIME" == 0 ]]
done
printf '%s\n' -gamepadui -language schinese > "$PLAN"
launch steam://rungameid/620
[[ "${{ARGS[*]}}" == '-gamepadui -language schinese -console -BigPicture' ]]
"#);
    std::fs::write(dir.join("run.sh"), runner.replace("\r\n", "\n")).unwrap();
    let out = bash_command().arg("./run.sh").current_dir(&dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn launcher_allows_one_completed_update_restart_beyond_verify_retries() {
    // Run the real handoff checks and client loop without starting the display or URI watcher.
    let script = LAUNCHER_SCRIPT;
    let checks = script.find("HANDOFF_OPT_OUT=").unwrap()..script.find("OPEN_URI=").unwrap();
    let launch = script.find("STDERR_FULL_MAX=").unwrap();
    let fixture = r#"
S=.
mkdir -p logs
unset LUNET_STEAM_NO_POST_VERIFY_HANDOFF LUNET_STEAM_NO_STDERR_FULL LUNET_STEAM_STDERR_MAX
LUNET_STEAM_GS=0
STEAM_EXEC=(client)
cef_gpu_check() { :; }
actions=("$@")
calls=0
client() {
  local action="${actions[calls++]}"
  echo "$action" >> trace
  echo "Steam Client launched"
  [[ "$action" == 42 ]] || echo "Startup - updater" >> "$BOOTSTRAP_LOG"
  case "$action" in
    254) echo "Verification complete" >> "$BOOTSTRAP_LOG"; return 254 ;;
    update|stale)
      echo "[2026-12-28 16:17:41] Update complete, launching..."
      echo "Update complete, launching..." >> "$BOOTSTRAP_LOG"
      [[ "$action" == stale ]] && return 254
      return 42 ;;
    42) return 42 ;;
    0) echo "steamwebhelper" >> "$BOOTSTRAP_LOG"; return 0 ;;
    *) exit 99 ;;
  esac
}
"#;
    let runner = [fixture, &script[checks], &script[launch..]]
        .concat()
        .replace("\r\n", "\n")
        .replace("/run/lunet", "./run")
        .replace("/var/lib/lunet", "./var");
    for (sequence, rc, calls) in [
        ("254 254 update 0", 0, 4),
        ("254 254 254 0", 254, 3),
        ("254 254 42 0", 42, 3),
        ("254 stale 42 0", 42, 3),
        ("0", 0, 1),
        ("42 42 42 0", 42, 3),
        ("update update update update 0", 42, 4),
        ("update 254 254 254 0", 254, 4),
    ] {
        let dir = scratch("client-restarts");
        std::fs::write(dir.join("run.sh"), &runner).unwrap();
        let out = bash_command()
            .arg("./run.sh")
            .args(sequence.split_whitespace())
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(rc),
            "{sequence}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let trace = std::fs::read_to_string(dir.join("trace")).unwrap();
        assert_eq!(trace.lines().count(), calls, "{sequence}: {trace}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn launcher_routes_only_supported_client_requests_at_start_and_from_the_runtime_dir() {
    let script = LAUNCHER_SCRIPT;
    assert!(script.contains(&format!("OPEN_URI=/run/lunet/{OPEN_URI_FILE}")));
    assert!(script.contains(&format!("OPEN_READY=/run/lunet/{OPEN_READY_FILE}")));
    assert!(script.contains("rm -f \"$OPEN_READY\" \"$OPEN_URI\"' EXIT"));
    // The watcher starts before the client loop, so a ready marker means it can take requests.
    let watch = script.find("lunet_open_watch &").unwrap();
    let client = script.find("lunet_run_stderr_capped gamescope").unwrap();
    assert!(watch < client);
    let log_bytes = script.find("steam_log_bytes() {").unwrap()..script.find("steam_update_since() {").unwrap();
    let start = script.find("lunet_steam_request_allowed() {").unwrap();
    let end = script.find("if ! lunet_steam_launch_request \"$@\"; then").unwrap();
    assert!(end < watch);
    let dir = scratch("client-requests");
    let mut runner = [&script[log_bytes], &script[start..end]].concat().replace("\r\n", "\n");
    runner.push_str(r#"
set -eu
trap 'echo "client request test failed at line $LINENO" >&2' ERR
unset LUNET_STEAM_NO_DEFER_URI LUNET_STEAM_COMPAT_TOOL LUNET_VFS_ROOTFS LUNET_STEAM_INSTALLED_GAME
S=./fixture
mkdir -p "$S"/{steamapps,logs}
# The selected compatibility tool, not the application ID or its install
# state, determines whether Steam needs to finish the ARM64 cold start.
for id in 620 12345678 4294967295; do
  uri="steam://rungameid/$id"
  echo '"StateFlags" "4"' > "$S/steamapps/appmanifest_$id.acf"
  lunet_steam_launch_request "$uri"
  [[ -z "$DEFERRED_STEAM_URI" && "${LAUNCH_PASSTHROUGH_ARGS[*]}" == "$uri" && -z "$WAIT_LUNET_PROTON" ]]
  LUNET_STEAM_COMPAT_TOOL=proton-lunet-arm64 lunet_steam_launch_request "$uri"
  [[ "$DEFERRED_STEAM_URI" == "$uri" && "${#LAUNCH_PASSTHROUGH_ARGS[@]}" == 0 && "$WAIT_LUNET_PROTON" == 1 ]]
  LUNET_STEAM_COMPAT_TOOL=proton-lunet-mobile-arm64 lunet_steam_launch_request "$uri"
  [[ "$DEFERRED_STEAM_URI" == "$uri" && "$WAIT_LUNET_PROTON" == mobile && "$LUNET_STEAM_SHADER_BASE" == 0 ]]
  LUNET_VFS_ROOTFS="$PWD/root" LUNET_STEAM_COMPAT_TOOL=proton-lunet-mobile-arm64 lunet_steam_launch_request "$uri"
  [[ -z "$DEFERRED_STEAM_URI" && "${LAUNCH_PASSTHROUGH_ARGS[*]}" == "$uri" && -z "$WAIT_LUNET_PROTON" ]]
  for tool in proton_11-arm64 proton-lunet-arm64-custom proton-lunet-mobile-arm64-custom; do
    LUNET_STEAM_COMPAT_TOOL=$tool lunet_steam_launch_request "$uri"
    [[ -z "${LUNET_STEAM_SHADER_BASE+x}" ]]
    [[ -z "$DEFERRED_STEAM_URI" && "${LAUNCH_PASSTHROUGH_ARGS[*]}" == "$uri" && -z "$WAIT_LUNET_PROTON" ]]
  done
done
for uri in steam://install/620 steam://controllerconfig/620/1 steam://open/downloads; do
  LUNET_STEAM_COMPAT_TOOL=proton-lunet-arm64 lunet_steam_launch_request "$uri"
  [[ "$DEFERRED_STEAM_URI" == "$uri" && -z "$WAIT_LUNET_PROTON" ]]
done
OPEN_URI=./request
CONSOLE_LOG=./console
mkdir -p "$S"/{steamapps,steamrtarm64,logs}
cat > "$S/steamrtarm64/steam" <<'STUB'
#!/bin/bash
printf '%s %s\n' "$#" "$*" >> ./calls
STUB
chmod +x "$S/steamrtarm64/steam"
lunet_sleep() { :; }
(
  # No app manifests for Valve Proton or the runtime. Only new login and UI
  # markers are required. A mobile launch must not enter a 120/300s wait.
  export LUNET_STEAM_COMPAT_TOOL=proton-lunet-mobile-arm64
  echo "old" > "$S/logs/shader_log.txt"
  lunet_steam_launch_request steam://rungameid/730
  [[ "$LUNET_STEAM_SHADER_BASE" == 4 && "$WAIT_LUNET_PROTON" == mobile ]]
  echo "SetLoginState: Success - OK" > "$S/logs/steamui_login.txt"
  echo "async ControllerConfigInterstitialStore" > "$S/logs/webhelper_js.txt"
  lunet_arm64_runtime_ready() { exit 11; }
  lunet_arm64_probe_finished() { exit 12; }
  lunet_defer_uri_after_logon "$DEFERRED_STEAM_URI" 0 0 0 4
  [[ "$(cat "$OPEN_URI")" == steam://rungameid/730 ]]
  echo "new" >> "$S/logs/shader_log.txt"
  LUNET_VFS_ROOTFS="$PWD/root" lunet_steam_launch_request steam://rungameid/620
  [[ "$LUNET_STEAM_SHADER_BASE" == 8 && "${LAUNCH_PASSTHROUGH_ARGS[*]}" == steam://rungameid/620 ]]
  lunet_steam_launch_request
  [[ -z "${LUNET_STEAM_SHADER_BASE+x}" ]]
  rm "$OPEN_URI" "$S/logs/"{steamui_login.txt,webhelper_js.txt,shader_log.txt}
)
lunet_steam_launch_request
[[ -z "$DEFERRED_STEAM_URI" && "${#LAUNCH_PASSTHROUGH_ARGS[@]}" == 0 ]]
lunet_steam_launch_request steam://rungameid/620
[[ -z "$DEFERRED_STEAM_URI" && "${LAUNCH_PASSTHROUGH_ARGS[*]}" == steam://rungameid/620 ]]
for uri in steam://install/620 steam://install/4294967295 steam://open/downloads steam://rungameid/570 steam://controllerconfig/620/18446744073709551615; do
  lunet_steam_launch_request "$uri"
  [[ "$DEFERRED_STEAM_URI" == "$uri" && "${#LAUNCH_PASSTHROUGH_ARGS[@]}" == 0 ]]
  if [[ "$uri" == steam://open/downloads ]]; then
    echo 'SetLoginState: Success - OK' > "$S/logs/steamui_login.txt"
  else
    echo 'roaming config store loaded successfully' > "$CONSOLE_LOG"
  fi
  lunet_defer_uri_after_logon "$DEFERRED_STEAM_URI" 0 0
  : > "$CONSOLE_LOG"
  : > "$S/logs/steamui_login.txt"
  lunet_forward_request
  wait
  [[ ! -e "$OPEN_URI" && "$(cat ./calls)" == "1 $uri" ]]
  : > ./calls
done
# A previous session's ready marker is not enough on a cold Big Picture launch.
LUNET_STEAM_COMPAT_TOOL=proton-lunet-arm64
game_uri=steam://rungameid/12345678
runtime="$S/steamapps/appmanifest_4185400.acf"
python="$S/steamapps/common/SteamLinuxRuntime_4-arm64/steamrt4_platform_test/files/bin/python3.13"
mkdir -p "${python%/*}"
printf '#!/bin/sh\nexit 0\n' > "$python"
chmod +x "$python"
(
  # Only an already installed NativeDirect launch can use the initial argv.
  # The client can silently ignore second-instance requests in this mode.
  export LUNET_VFS_ROOTFS="$PWD/native-root"
  proton="$S/steamapps/appmanifest_4628740.acf"
  echo '"StateFlags" "4"' > "$runtime"
  lunet_steam_launch_request "$game_uri"
  [[ "$DEFERRED_STEAM_URI" == "$game_uri" && -n "$WAIT_LUNET_PROTON" ]]
  echo '"StateFlags" "4"' > "$proton"
  for uri in steam://rungameid/620 "$game_uri"; do
    lunet_steam_launch_request "$uri"
    [[ "${LAUNCH_PASSTHROUGH_ARGS[*]}" == "$uri" && -z "$DEFERRED_STEAM_URI" && -z "$WAIT_LUNET_PROTON" ]]
  done
  lunet_steam_launch_request steam://rungameid/987654
  [[ -n "$WAIT_LUNET_PROTON" && "${#LAUNCH_PASSTHROUGH_ARGS[@]}" == 0 ]]
  # Android found the installed game in a mapped library or with an update pending.
  # Only the same game's initial request can use this hint. Tool readiness stays strict.
  LUNET_STEAM_INSTALLED_GAME=987654
  for flags in missing 6; do
    if [[ "$flags" == 6 ]]; then echo '"StateFlags" "6"' > "$S/steamapps/appmanifest_987654.acf"; fi
    lunet_steam_launch_request steam://rungameid/987654
    [[ "${LAUNCH_PASSTHROUGH_ARGS[*]}" == steam://rungameid/987654 && -z "$DEFERRED_STEAM_URI" ]]
    lunet_steam_launch_request steam://rungameid/987655
    [[ -n "$WAIT_LUNET_PROTON" && "${#LAUNCH_PASSTHROUGH_ARGS[@]}" == 0 ]]
  done
  unset LUNET_STEAM_INSTALLED_GAME
  # Git Bash also infers executability from the shebang on Windows.
  printf 'partial download\n' > "$python"
  chmod -x "$python"
  [[ -s "$python" && ! -x "$python" ]]
  lunet_steam_launch_request "$game_uri"
  [[ "$DEFERRED_STEAM_URI" == "$game_uri" && "${#LAUNCH_PASSTHROUGH_ARGS[@]}" == 0 ]]
  printf '#!/bin/sh\nexit 0\n' > "$python"
  chmod +x "$python"
  echo '"StateFlags" "6"' > "$runtime"
  lunet_steam_launch_request "$game_uri"
  [[ "$DEFERRED_STEAM_URI" == "$game_uri" && "${#LAUNCH_PASSTHROUGH_ARGS[@]}" == 0 ]]
  rm "$proton" "$runtime"
)
echo '"StateFlags" "4"' > "$runtime"
lunet_steam_launch_request "$game_uri"
ui_log="$S/logs/webhelper_js.txt"
shader_log="$S/logs/shader_log.txt"
probe_finished='base directory: /opt/steam/shader_cache_temp_dir_d3d12_64/fozpipelinesv6'
echo "$probe_finished" > "$shader_log"
shader_bytes=$(wc -c < "$shader_log")
echo 'roaming config store loaded successfully' > "$CONSOLE_LOG"
echo 'async ControllerConfigInterstitialStore' > "$ui_log"
ui_bytes=$(wc -c < "$ui_log")
ticks=0
lunet_sleep() {
  [[ ! -e "$OPEN_URI" ]]
  ticks=$((ticks + $1))
  if [[ $ticks == 65 ]]; then echo 'SetLoginState: Success - OK' >> "$S/logs/steamui_login.txt"; fi
  if [[ $ticks == 66 ]]; then echo '"StateFlags" "6"' > "$runtime"; fi
  if [[ $ticks == 68 ]]; then echo 'async ControllerConfigInterstitialStore' >> "$ui_log"; fi
  if [[ $ticks == 70 ]]; then echo 'CGetCompatToolBucketJob for proton-lunet-arm64 starting.' >> "$shader_log"; fi
  if [[ $ticks == 72 ]]; then echo "$probe_finished" >> "$shader_log"; fi
  if [[ $ticks == 76 ]]; then rm "$python"; echo '"StateFlags" "4"' > "$runtime"; fi
  if [[ $ticks == 78 ]]; then printf '#!/bin/sh\nexit 0\n' > "$python"; chmod +x "$python"; fi
}
lunet_defer_uri_after_logon "$DEFERRED_STEAM_URI" 0 0 "$ui_bytes" "$shader_bytes"
[[ "$ticks" == 78 && "$(cat "$OPEN_URI")" == "$game_uri" ]]
rm "$OPEN_URI"
echo "Error: YieldingRunTestProgram: process exit code 1: '/opt/steam/compatibilitytools.d/proton-lunet-arm64'/lunet-proton run /opt/steam/bin/d3ddriverquery64.exe -d3d12" > "$shader_log"
lunet_arm64_probe_finished 0
# If Steam stops emitting that diagnostic, a successful login still leads to a launch.
ticks=0
lunet_defer_uri_after_logon "$DEFERRED_STEAM_URI" 0 0 "$(wc -c < "$ui_log")"
[[ "$ticks" == 47 && "$(cat "$OPEN_URI")" == "$game_uri" ]]
rm "$OPEN_URI"
ticks=0
lunet_sleep() { ticks=$((ticks + $1)); }
rm "$shader_log"
lunet_defer_uri_after_logon "$DEFERRED_STEAM_URI" 0 0 0
[[ "$ticks" == 122 && "$(cat "$OPEN_URI")" == "$game_uri" ]]
rm "$OPEN_URI"
# A session that starts during depot installation waits for a unique,
# executable interpreter, even after the manifest says Fully Installed.
rm "$runtime" "$python"
lunet_steam_launch_request "$game_uri"
echo "$probe_finished" > "$shader_log"
other="${python/steamrt4_platform_test/steamrt4_platform_other}"
mkdir -p "${other%/*}"
ticks=0
lunet_sleep() {
  [[ ! -e "$OPEN_URI" ]]
  ticks=$((ticks + $1))
  if [[ $ticks == 4 ]]; then echo '"StateFlags" "4"' > "$runtime"; fi
  if [[ $ticks == 6 ]]; then : > "$python"; chmod +x "$python"; fi
  if [[ $ticks == 8 ]]; then printf '#!/bin/sh\nexit 0\n' > "$python"; cp "$python" "$other"; chmod +x "$other"; fi
  if [[ $ticks == 10 ]]; then rm "$other"; fi
}
lunet_defer_uri_after_logon "$DEFERRED_STEAM_URI" 0 0
[[ "$ticks" == 10 && "$(cat "$OPEN_URI")" == "$game_uri" ]]
rm "$OPEN_URI" "$python"
lunet_steam_launch_request "$game_uri"
lunet_sleep() { :; }
if lunet_defer_uri_after_logon "$DEFERRED_STEAM_URI" 0 0 0; then exit 1; fi
[[ ! -e "$OPEN_URI" ]]
LUNET_STEAM_NO_DEFER_URI=1
lunet_steam_launch_request "$game_uri"
[[ -z "$WAIT_LUNET_PROTON" && -z "$DEFERRED_STEAM_URI" && "${LAUNCH_PASSTHROUGH_ARGS[*]}" == "$game_uri" ]]
lunet_steam_launch_request steam://install/1
[[ -z "$DEFERRED_STEAM_URI" && "${LAUNCH_PASSTHROUGH_ARGS[*]}" == steam://install/1 ]]
if lunet_steam_launch_request steam://install/1 -dev; then exit 1; fi
for uri in -dev steam://open/console steam://open/downloads/ steam://install/{,0,01,+1,4294967296,62x} \
           steam://controllerconfig/{0/1,1/00,1/18446744073709551616,4294967296/1,1/2/3} \
           steam://rungameid/1/2 'steam://install/620 -dev' $'steam://open/downloads\n-dev'; do
  if lunet_steam_launch_request "$uri"; then exit 1; fi
  printf '%s\n' "$uri" > "$OPEN_URI"
  lunet_forward_request
done
printf 'steam://install/620\0-dev' > "$OPEN_URI"
lunet_forward_request
wait
[[ ! -s ./calls ]]
"#);
    std::fs::write(dir.join("run.sh"), runner).unwrap();
    let out = bash_command().arg("./run.sh").current_dir(&dir).output().unwrap();
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn device_language_goes_after_the_defaults_and_before_user_args() {
    let p = SteamSessionProfile::new(SteamOverrides {
        user_args: s(&["-dev"]),
        cef_gpu: false,
        language: Some("schinese".into()),
        quiet_usb: QuietUsb::Off,
    });
    assert_eq!(
        p.args(),
        s(&["-gamepadui", "-cef-disable-gpu", "-cef-disable-gpu-compositing", "-language", "schinese", "-dev"])
    );
    assert!(p.plan_text().contains("-language\nschinese\n"));
    assert!(!SteamSessionProfile::default().args().iter().any(|a| a == "-language"));
}

#[test]
fn device_language_is_used_only_until_steam_has_a_language() {
    let root = scratch("language");
    let o = SteamOverrides::from_rootfs(&root);
    assert_eq!(o.language, None, "from_rootfs stays env-free");
    let o = o.with_device_language(&root, Some("zh-Hans-CN"));
    assert_eq!(o.language.as_deref(), Some("schinese"));
    let registry = root.join(steam_language::REGISTRY_FILE.trim_start_matches('/'));
    std::fs::create_dir_all(registry.parent().expect("parent")).expect("dir");
    std::fs::write(&registry, "\"Registry\" { \"HKCU\" { \"Software\" { \"Valve\" { \"Steam\" { \"language\" \"english\" } } } } }")
        .expect("write");
    let o = SteamOverrides::from_rootfs(&root).with_device_language(&root, Some("zh-Hans-CN"));
    assert_eq!(o.language, None, "the user's Steam language is never overridden");
    let _ = std::fs::remove_dir_all(&root);
}

// Quiet-USB A/B switch (default off).

fn quiet_dirs(root: &Path) -> SessionDirs {
    let run = root.join("run");
    std::fs::create_dir_all(&run).unwrap();
    SessionDirs {
        native_lib_dir: "/n/arm64".into(),
        rootfs: "/data/g/rootfs".into(),
        runtime_dir: run.to_string_lossy().into_owned(),
        tmp_dir: "/data/g/tmp".into(),
    }
}

fn profile_with(quiet_usb: QuietUsb) -> SteamSessionProfile {
    SteamSessionProfile::new(SteamOverrides { quiet_usb, ..SteamOverrides::default() })
}

#[test]
fn quiet_usb_parse_and_decide() {
    for on in ["1", "true", "YES", " on "] {
        assert_eq!(QuietUsb::parse(on), QuietUsb::On, "{on}");
    }
    assert_eq!(QuietUsb::parse("probe"), QuietUsb::Probe);
    for off in ["", "0", "off", "no", "2"] {
        assert_eq!(QuietUsb::parse(off), QuietUsb::Off, "{off}");
    }
    assert_eq!(QuietUsb::from_file_text(""), QuietUsb::On);
    assert_eq!(QuietUsb::from_file_text("probe\n"), QuietUsb::Probe);
    assert_eq!(QuietUsb::Off.resolve(None, None), QuietUsb::Off);
    assert_eq!(QuietUsb::Off.resolve(Some("1"), None), QuietUsb::On);
    // A set env wins over the file, also to turn it off.
    assert_eq!(QuietUsb::Off.resolve(Some(""), Some("0")), QuietUsb::Off);
    assert_eq!(QuietUsb::Off.resolve(Some(""), Some("probe")), QuietUsb::Probe);
    assert_eq!(QuietUsb::default(), QuietUsb::Off);
}

#[test]
fn quiet_usb_file_flag_is_read_from_the_rootfs() {
    let root = scratch("quiet-usb-file");
    assert_eq!(SteamOverrides::from_rootfs(&root).quiet_usb, QuietUsb::Off);
    let flag = root.join(QUIET_USB_FILE.trim_start_matches('/'));
    std::fs::create_dir_all(flag.parent().unwrap()).unwrap();
    std::fs::write(&flag, "").unwrap();
    assert_eq!(SteamOverrides::from_rootfs(&root).quiet_usb, QuietUsb::On);
    std::fs::write(&flag, "probe\n").unwrap();
    assert_eq!(SteamOverrides::from_rootfs(&root).quiet_usb, QuietUsb::Probe);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quiet_usb_off_spec_is_exactly_the_pre_switch_spec() {
    // Off must produce what proot_spec produced before the switch existed:
    // session_spec(dirs, display, [LAUNCHER_PATH], binds(resolv), env + extra, input).
    let root = scratch("quiet-usb-off");
    let dirs = quiet_dirs(&root);
    let input = InputDevices { binds: vec![] };
    let extra = vec![("LUNET_AUDIO_RING".to_owned(), "/run/lunet/audio.ring".to_owned())];
    for p in [SteamSessionProfile::default(), profile_with(QuietUsb::Off)] {
        let got = p.proot_spec(&dirs, "wayland-lunet", Some("/data/g/run/resolv.conf"), extra.clone(), Some(input.clone()));
        let mut env = p.env();
        env.extend(extra.clone());
        let want = session_spec(
            &dirs,
            "wayland-lunet",
            vec![LAUNCHER_PATH.to_owned()],
            SteamSessionProfile::binds(Some("/data/g/run/resolv.conf")),
            env,
            Some(input.clone()),
        );
        assert_eq!(got, want);
        assert!(!got.extra_env.iter().any(|(k, _)| k == QUIET_USB_ENV));
        assert!(!got.binds.iter().any(|b| b.guest.starts_with("/sys/bus/usb")));
    }
    // Off creates nothing on disk.
    assert!(!Path::new(&dirs.runtime_dir).join(QUIET_USB_RUNTIME_DIR).exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quiet_usb_probe_sets_env_only() {
    let root = scratch("quiet-usb-probe");
    let dirs = quiet_dirs(&root);
    let off = profile_with(QuietUsb::Off).proot_spec(&dirs, "wayland-lunet", None, vec![], None);
    let probe = profile_with(QuietUsb::Probe).proot_spec(&dirs, "wayland-lunet", None, vec![], None);
    assert_eq!(probe.binds, off.binds);
    assert_eq!(probe.extra_env.last(), Some(&(QUIET_USB_ENV.to_owned(), "probe".to_owned())));
    assert_eq!(probe.extra_env[..probe.extra_env.len() - 1], off.extra_env[..]);
    assert!(!Path::new(&dirs.runtime_dir).join(QUIET_USB_RUNTIME_DIR).exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quiet_usb_on_binds_empty_dirs_over_sys_bus_usb_only() {
    let root = scratch("quiet-usb-on");
    let dirs = quiet_dirs(&root);
    // A stale entry from an earlier session must not survive.
    let stale = Path::new(&dirs.runtime_dir).join("quiet-usb/sys-bus-usb/devices/1-1");
    std::fs::create_dir_all(&stale).unwrap();
    let off = profile_with(QuietUsb::Off).proot_spec(&dirs, "wayland-lunet", None, vec![], None);
    let on = profile_with(QuietUsb::On).proot_spec(&dirs, "wayland-lunet", None, vec![], None);
    assert_eq!(on.binds.len(), off.binds.len() + 1);
    assert_eq!(on.binds[..off.binds.len()], off.binds[..]);
    let b = on.binds.last().unwrap();
    assert_eq!(b.guest, "/sys/bus/usb");
    let host = Path::new(&b.host);
    assert_eq!(host, Path::new(&dirs.runtime_dir).join("quiet-usb").join("sys-bus-usb"));
    let mut names: Vec<String> = std::fs::read_dir(host)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["devices", "drivers"]);
    assert_eq!(std::fs::read_dir(host.join("devices")).unwrap().count(), 0);
    assert!(!stale.exists());
    assert_eq!(on.extra_env.last(), Some(&(QUIET_USB_ENV.to_owned(), "1".to_owned())));
    // Input and the rest of the session are untouched.
    for g in ["/dev/input", "/sys/class/input", "/run/udev", "/dev", "/sys"] {
        assert!(!on.binds.iter().any(|b| b.guest == g), "{g}");
    }
    assert_eq!(on.program, off.program);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quiet_usb_on_without_a_writable_runtime_dir_binds_nothing_and_says_so() {
    let root = scratch("quiet-usb-fail");
    let dirs = quiet_dirs(&root);
    // A file where the quiet-usb dir would go: mkdir fails.
    std::fs::write(Path::new(&dirs.runtime_dir).join(QUIET_USB_RUNTIME_DIR), b"x").unwrap();
    let off = profile_with(QuietUsb::Off).proot_spec(&dirs, "wayland-lunet", None, vec![], None);
    let on = profile_with(QuietUsb::On).proot_spec(&dirs, "wayland-lunet", None, vec![], None);
    assert_eq!(on.binds, off.binds);
    assert_eq!(on.extra_env.last(), Some(&(QUIET_USB_ENV.to_owned(), "mkdir-failed".to_owned())));
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn quiet_usb_on_bind_reaches_the_proot_argv() {
    let root = scratch("quiet-usb-argv");
    let dirs = quiet_dirs(&root);
    let spec = profile_with(QuietUsb::On).proot_spec(&dirs, "wayland-lunet", None, vec![], None);
    let plan = build(&spec).expect("plan");
    let want = format!("{}/quiet-usb/sys-bus-usb:/sys/bus/usb", dirs.runtime_dir);
    assert!(plan.argv.windows(2).any(|w| w[0] == "-b" && w[1] == want), "{:?}", plan.argv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn launcher_script_knows_the_quiet_usb_contract() {
    let sh = LAUNCHER_SCRIPT;
    assert!(sh.contains(&format!("case \"${{{QUIET_USB_ENV}:-0}}\" in")));
    assert!(sh.contains("0) echo \"lunet-steam: quiet_usb=0\""));
    assert!(sh.contains("rm -f /run/lunet/steam-quiet-usb.marker"));
    assert!(sh.contains(QUIET_USB_FILE));
    assert!(sh.contains(">/run/lunet/steam-quiet-usb.marker"));
    for (guest, _, _) in QUIET_USB_GUEST_DIRS {
        assert!(sh.contains(guest), "{guest}");
    }
    // The block only reads the input paths; it never writes or removes them.
    for p in ["/dev/input", "/sys/class/input", "/run/udev"] {
        assert!(!sh.contains(&format!("rm -f {p}")) && !sh.contains(&format!(">{p}")), "{p}");
    }
}

#[test]
fn quiet_usb_decide_session_defaults_on_and_honors_explicit_opt_out() {
    assert_eq!(QuietUsb::On.resolve(None, None), QuietUsb::On);
    assert_eq!(QuietUsb::On.resolve(None, Some("0")), QuietUsb::Off);
    assert_eq!(QuietUsb::On.resolve(None, Some("probe")), QuietUsb::Probe);
    assert_eq!(QuietUsb::On.resolve(Some("probe\n"), None), QuietUsb::Probe);
    assert_eq!(QuietUsb::On.resolve(Some(""), Some("0")), QuietUsb::Off);
}

#[test]
fn launcher_uses_zero_fork_sleep_and_gl_gate_caches_and_skips_pbuffer_by_default() {
    let sh = LAUNCHER_SCRIPT;
    assert!(sh.contains("lunet_sleep_init() {"));
    assert!(sh.contains("lunet_sleep() {"));
    assert!(sh.contains("lunet_sleep 1"), "open watcher should use zero-fork sleep");
    assert!(
        !sh.contains("while true; do\n    sleep 1"),
        "open watcher must not fork /usr/bin/sleep every second under PRoot"
    );

    let gate = GL_GATE_SCRIPT;
    assert!(gate.contains("LUNET_GL_GATE_PROBE_PBUFFER"));
    assert!(gate.contains("LUNET_GL_GATE_CACHE"));
    assert!(gate.contains("cached-present-ok"));
}

#[test]
fn webhelper_shim_scales_sw_raster_threads_and_xwayland_pins_big_cores() {
    assert!(LAUNCHER_SCRIPT.contains("lunet_big_core_mask() {"));
    assert!(LAUNCHER_SCRIPT.contains("\"$_xw_ts\" -p \"$_xw_mask\" \"$XW_PID\""));

    let run_browser = |tag: &str, preamble: &str, helper_args: &str| -> String {
        let dir = scratch(tag);
        let shim = extract_webhelper_shim();
        std::fs::create_dir_all(dir.join("usr/bin")).unwrap();
        let fake = dir.join("usr/bin/taskset");
        std::fs::write(&fake, FAKE_TASKSET_ARGV).unwrap();
        let real = fake.to_string_lossy().replace('\\', "/");
        let shim = shim.replace("real=/usr/bin/taskset", &format!("real={real}"));
        std::fs::write(dir.join("taskset-shim"), shim.replace("\r\n", "\n")).unwrap();
        std::fs::write(
            dir.join("run.sh"),
            format!(
                "#!/bin/bash\nset -e\nchmod 755 ./usr/bin/taskset ./taskset-shim\n{preamble}\n./taskset-shim 0x7c ./steamwebhelper {helper_args}\n"
            ),
        )
        .unwrap();
        let out = bash_command()
            .arg("./run.sh")
            .current_dir(&dir)
            .output()
            .expect("run browser shim");
        assert!(out.status.success(), "{:?}", out);
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
    };

    let four_big = run_browser(
        "shim-sw-raster-4",
        "export LUNET_WEBHELPER_MASK=0xf0\n",
        "-nocrashdialog -lang=schinese --valve-enable-site-isolation",
    );
    assert!(
        four_big.contains("ARGV: <0xf0> <./steamwebhelper> <-nocrashdialog> <-lang=schinese> <--no-zygote> <--renderer-process-limit=1> <--disable-site-isolation-trials> <--js-flags=--max-old-space-size=256> <--disable-dev-shm-usage> <--num-raster-threads=4> <--disable-features=AudioServiceOutOfProcess,SitePerProcess>\n"),
        "4 big cores must set lean process flags + memory caps + --num-raster-threads=4, got {four_big:?}"
    );
    assert!(
        !four_big.contains("--valve-enable-site-isolation"),
        "low-proc mode must strip --valve-enable-site-isolation, got {four_big:?}"
    );

    let two_big = run_browser(
        "shim-sw-raster-2",
        "export LUNET_WEBHELPER_MASK=0xc0\n",
        "-nocrashdialog",
    );
    assert!(
        two_big.contains("<--num-raster-threads=2>"),
        "2 big cores must clamp --num-raster-threads=2, got {two_big:?}"
    );

    let explicit = run_browser(
        "shim-sw-raster-explicit",
        "export LUNET_WEBHELPER_MASK=0xf0\n",
        "--num-raster-threads=1",
    );
    assert_eq!(
        explicit.matches("--num-raster-threads").count(),
        1,
        "explicit --num-raster-threads must not be duplicated, got {explicit:?}"
    );

    let gpu_on = run_browser(
        "shim-sw-raster-gpu",
        "export LUNET_STEAM_CEF_GPU=1\nexport LUNET_WEBHELPER_MASK=0xf0\n",
        "-nocrashdialog",
    );
    assert!(
        !gpu_on.contains("--num-raster-threads"),
        "GPU CEF path must not force software raster threads, got {gpu_on:?}"
    );
    assert!(
        gpu_on.contains("<--no-zygote>"),
        "GPU CEF browser still keeps lean process flags under Android 32-phantom cap, got {gpu_on:?}"
    );
}

#[test]
fn webhelper_shim_angle_vulkan_bypasses_vk_bridge_and_uses_50pct_big_core_mask() {
    let sh = LAUNCHER_SCRIPT;
    assert!(
        sh.contains("export LUNET_CLEAN_HOST_EXPORT=\"${LUNET_HOST_EXPORT-}\""),
        "lunet-steam must snapshot LUNET_HOST_EXPORT before disabling it for Steam UI"
    );
    assert!(
        sh.contains("export LUNET_HOST_EXPORT=0"),
        "lunet-steam must isolate Steam client windows from host-export.sock"
    );
    assert!(
        sh.contains("Failed to initialize GrContext for Vulkan"),
        "cef_gpu_check must detect Vulkan GrContext failures for safe fallback"
    );

    // 1. ANGLE-Vulkan strips Dual-ICD vk-bridge strictly inside steamwebhelper.
    let dir = scratch("shim-angle-vk-icd");
    let shim = extract_webhelper_shim();
    std::fs::create_dir_all(dir.join("usr/bin")).unwrap();
    let fake = dir.join("usr/bin/taskset");
    std::fs::write(
        &fake,
        "#!/bin/bash\nprintf 'ICD=%s DRIVER=%s ARGV:' \"${VK_ICD_FILENAMES:-}\" \"${VK_DRIVER_FILES:-}\"\nfor a in \"$@\"; do printf ' <%s>' \"$a\"; done\nprintf '\\n'\n",
    )
    .unwrap();
    let real = fake.to_string_lossy().replace('\\', "/");
    let shim = shim.replace("real=/usr/bin/taskset", &format!("real={real}"));
    std::fs::write(dir.join("taskset-shim"), shim.replace("\r\n", "\n")).unwrap();
    std::fs::write(
        dir.join("run.sh"),
        "#!/bin/bash\nset -e\nchmod 755 ./usr/bin/taskset ./taskset-shim\nexport LUNET_STEAM_CEF_GPU=1\nexport LUNET_STEAM_CEF_OZONE=0\nexport LUNET_STEAM_CEF_GL=angle-vulkan\nexport LUNET_WEBHELPER_MASK=0xf0\nexport VK_ICD_FILENAMES=/run/lunet/vk-bridge/icd.json:/opt/lunet/vulkan/icd.json\nexport VK_DRIVER_FILES=/run/lunet/vk-bridge/icd.json:/opt/lunet/vulkan/icd.json\n./taskset-shim 0x7c ./steamwebhelper -nocrashdialog\n",
    )
    .unwrap();
    let out = bash_command()
        .arg("./run.sh")
        .current_dir(&dir)
        .output()
        .expect("run angle-vulkan shim");
    assert!(out.status.success(), "{:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(
        stdout.contains("ICD=/opt/lunet/vulkan/icd.json DRIVER=/opt/lunet/vulkan/icd.json"),
        "ANGLE-Vulkan must strip vk-bridge from Dual-ICD inside steamwebhelper, got {stdout:?}"
    );
    assert!(
        stdout.contains("<--use-gl=angle>") && stdout.contains("<--use-angle=vulkan>"),
        "ANGLE-Vulkan must pass --use-gl=angle --use-angle=vulkan, got {stdout:?}"
    );
    assert!(
        stdout.contains("<--enable-features=Vulkan>"),
        "ANGLE-Vulkan must enable Chromium Vulkan feature, got {stdout:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // 2. Big-core mask >= 50% unlocks all 8 Oryon cores on SM8850 (6x762 + 2x1024 -> 0xff)
    //    while still excluding little cores on Dimensity 9000 (4x200 + 3x838 + 1x1024 -> 0xf0).
    let mask_dir = scratch("big-core-mask-50pct");
    let fn_start = sh.find("lunet_big_core_mask() {").expect("lunet_big_core_mask def");
    let fn_end = sh[fn_start..].find("\n}\n").expect("lunet_big_core_mask end") + fn_start + 3;
    let fn_src = sh[fn_start..fn_end].replace(
        "/sys/devices/system/cpu/cpu[0-9]*/cpu_capacity",
        "$FAKE_CPU/cpu[0-9]*/cpu_capacity",
    );
    let fn_src = fn_src.replace("/sys/devices/system/cpu/cpu", "$FAKE_CPU/cpu");
    let fn_src = fn_src.replace("/run/lunet/webhelper-mask", "$FAKE_MASK_FILE");
    let eval_topology = |name: &str, caps: &[u32]| -> String {
        let topo = mask_dir.join(name);
        for (i, cap) in caps.iter().enumerate() {
            let cpu = topo.join(format!("cpu{i}"));
            std::fs::create_dir_all(&cpu).unwrap();
            std::fs::write(cpu.join("cpu_capacity"), format!("{cap}\n")).unwrap();
        }
        let script = mask_dir.join(format!("eval-{name}.sh"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/bash\nset -e\nexport FAKE_CPU=./{name}\nexport FAKE_MASK_FILE=./{name}.mask\nunset LUNET_WEBHELPER_MASK\n{fn_src}\nlunet_big_core_mask\n"
            )
            .replace("\r\n", "\n"),
        )
        .unwrap();
        let out = bash_command()
            .arg(&script)
            .current_dir(&mask_dir)
            .output()
            .expect("eval big core mask");
        assert!(out.status.success(), "{:?}", out);
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    assert_eq!(
        eval_topology("sm8850", &[762, 762, 762, 762, 762, 762, 1024, 1024]),
        "0xff",
        "SM8850 (6x762 + 2x1024) must select all 8 Oryon cores"
    );
    assert_eq!(
        eval_topology("dimensity9000", &[200, 200, 200, 200, 838, 838, 838, 1024]),
        "0xf0",
        "Dimensity 9000 (4x200 + 3x838 + 1x1024) must exclude little cores"
    );
    let _ = std::fs::remove_dir_all(&mask_dir);
}
