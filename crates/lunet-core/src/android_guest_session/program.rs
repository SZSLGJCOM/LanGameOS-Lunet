use super::audio::AUDIO_FORMAT;
use super::rootfs::{X11_ECHO_LAUNCHER, XIM_LAUNCHER};
use super::{GuestKind, SessionConfig, Shared, WorkerFailure, invalid};
use crate::guest_components::{self, X86Translator};
use lunet_audio_relay::mixer::guest_audio_env;
use lunet_components::desktop as desktop_session;
use lunet_guest_launcher::steam_session::{self, SteamSessionProfile};
use lunet_guest_launcher::{Bind, InputDevices, ProotSpec, SessionDirs, session_spec};
use lunet_wl_compositor::socket::DISPLAY_NAME;
use std::path::Path;

pub(super) fn build_spec(
    config: &SessionConfig,
    dirs: &SessionDirs,
    shared: &Shared,
    input: InputDevices,
    translator: &X86Translator,
    mixer_bound: bool,
) -> Result<ProotSpec, WorkerFailure> {
    let runtime = Path::new(&dirs.runtime_dir);
    let mut env = guest_audio_env(mixer_bound, AUDIO_FORMAT.sample_rate);
    let mut binds = Vec::new();
    let program = match &config.kind {
        GuestKind::Desktop => {
            // A previous desktop session may have left ready, quit or end markers.
            desktop_session::clear_protocol_files(runtime)
                .map_err(|e| invalid(format!("desktop protocol files: {e}")))?;
            vec![desktop_session::PROGRAM.to_owned()]
        }
        GuestKind::Vkcube { program } => {
            guest_components::vkcube_program(Path::new(&dirs.rootfs), program.clone())
        }
        GuestKind::D3d11 { program } => program.clone(),
        GuestKind::WineApp(app) | GuestKind::LinuxApp(app) => {
            let program = match &config.kind {
                GuestKind::WineApp(_) => app.wine_program(&format!(
                    "{}/{}",
                    lunet_components::guest_scripts::GUEST_SCRIPT_DIR,
                    lunet_components::guest_scripts::WINE_SHIM_NAME
                )),
                _ => app.linux_program(translator).map_err(invalid)?,
            };
            // Direct-launched Steam games bypass the Steam client/CEF, so export standard Steam
            // AppID variables up front (prevents SteamAPI_RestartAppIfNecessary false exits on
            // DRM-free/offline-capable titles).
            if app.root == crate::local_app::LocalRoot::SteamLibrary
                && app.game_id.bytes().all(|b| b.is_ascii_digit())
                && !app.game_id.is_empty()
            {
                for key in [
                    "SteamAppId",
                    "SteamGameId",
                    "STEAM_COMPAT_APP_ID",
                    "SteamOverlayGameId",
                ] {
                    env.push((key.to_owned(), app.game_id.clone()));
                }
                if config.launch.steam_api {
                    env.push(("LUNET_STEAM_API".to_owned(), "1".to_owned()));
                }
            }
            let (host, guest) = app.bind();
            binds.push(library_bind(dirs, &host, guest)?);
            if let Some(ref host_steam_dir) = config.direct_steam_dir
                && Path::new(host_steam_dir).is_dir()
            {
                binds.push(library_bind(
                    dirs,
                    host_steam_dir,
                    steam_session::STEAM_ROOT.to_owned(),
                )?);
                env.push((
                    "LUNET_STEAM_DIR".to_owned(),
                    steam_session::STEAM_ROOT.to_owned(),
                ));
                if let Ok(usb_binds) = steam_session::quiet_usb_binds(runtime) {
                    binds.extend(usb_binds);
                }
            }
            program
        }
        GuestKind::Steam { host_steam_dir } => {
            return steam_spec(dirs, host_steam_dir, env, input);
        }
        GuestKind::X11Echo { .. } => {
            env.extend([
                (
                    "LUNET_X11_ECHO_PATH".into(),
                    "/run/lunet/x11-echo.utf8".into(),
                ),
                (
                    "LUNET_X11_EVIDENCE_PATH".into(),
                    "/run/lunet/x11-evidence.jsonl".into(),
                ),
                (
                    "LUNET_X11_READY_PATH".into(),
                    "/run/lunet/x11-echo-ready".into(),
                ),
                ("LUNET_X11_QUIT_PATH".into(), "/run/lunet/x11-quit".into()),
                ("LUNET_X11_GRAB_KEYBOARD".into(), "1".into()),
                (
                    "LUNET_X11_SHM_ANIM".into(),
                    std::env::var("LUNET_X11_SHM_ANIM").unwrap_or_else(|_| "0".into()),
                ),
                (
                    "LUNET_X11_ANIM_WIDTH".into(),
                    std::env::var("LUNET_X11_ANIM_WIDTH").unwrap_or_else(|_| "1280".into()),
                ),
                (
                    "LUNET_X11_ANIM_HEIGHT".into(),
                    std::env::var("LUNET_X11_ANIM_HEIGHT").unwrap_or_else(|_| "800".into()),
                ),
                (
                    "LUNET_X11_ANIM_INTERVAL_MS".into(),
                    std::env::var("LUNET_X11_ANIM_INTERVAL_MS").unwrap_or_else(|_| "8".into()),
                ),
                (
                    "LUNET_OFFICIAL_OPENTTD".into(),
                    std::env::var("LUNET_OFFICIAL_OPENTTD").unwrap_or_else(|_| "0".into()),
                ),
                (
                    "LUNET_OFFICIAL_OPENTTD_DIR".into(),
                    std::env::var("LUNET_OFFICIAL_OPENTTD_DIR")
                        .unwrap_or_else(|_| "/home/lunet/openttd-official".into()),
                ),
                (
                    crate::guest_gl::GUEST_GL_ENV.into(),
                    crate::guest_gl::guest_gl_mode(
                        std::env::var(crate::guest_gl::GUEST_GL_ENV).ok().as_deref(),
                    )
                    .into(),
                ),
                (
                    crate::guest_gl::OPENTTD_VIDEO_ENV.into(),
                    crate::guest_gl::openttd_video(
                        std::env::var(crate::guest_gl::OPENTTD_VIDEO_ENV)
                            .ok()
                            .as_deref(),
                    )
                    .into(),
                ),
            ]);
            // Echo ELF is copied into the rootfs (ensure_x11_echo_binary). Do not
            // bind the host path: a run-as-created inode is unreadable here and
            // would shadow the app-owned copy.
            if let Some(host) = Path::new(&dirs.runtime_dir)
                .parent()
                .and_then(Path::parent)
                .map(|files| files.join("games").join("openttd-official"))
            {
                if host.is_dir() {
                    binds.push(Bind {
                        host: host.to_string_lossy().into_owned(),
                        guest: "/home/lunet/openttd-official".to_owned(),
                    });
                }
            }
            vec![X11_ECHO_LAUNCHER.to_owned()]
        }
        GuestKind::XimEcho { .. } => {
            let gate = shared
                .xim_control
                .as_ref()
                .ok_or_else(|| invalid("missing XIM session".to_owned()))?;
            env.extend([
                ("LUNET_XIM_RUNTIME".into(), "/run/lunet".into()),
                ("LUNET_XIM_SESSION".into(), gate.session.to_string()),
                ("LUNET_XIM_GENERATION".into(), gate.generation.to_string()),
                ("LUNET_XIM_READY".into(), "/run/lunet/xim-ready".into()),
                (
                    "LUNET_XIM_CLIENT_READY".into(),
                    "/run/lunet/xim-client-ready".into(),
                ),
                (
                    "LUNET_XIM_FOCUS_LOG".into(),
                    "/run/lunet/xim-focus.jsonl".into(),
                ),
                (
                    "LUNET_XIM_EVIDENCE".into(),
                    "/run/lunet/xim-evidence.jsonl".into(),
                ),
                ("LUNET_XIM_CLOSED".into(), "/run/lunet/xim-closed".into()),
                ("LUNET_XIM_FIXTURE_LOG".into(), "1".into()),
                ("LUNET_X11_QUIT_PATH".into(), "/run/lunet/x11-quit".into()),
                ("XMODIFIERS".into(), "@im=lunet".into()),
            ]);
            vec![XIM_LAUNCHER.to_owned()]
        }
    };
    Ok(session_spec(
        dirs,
        DISPLAY_NAME,
        program,
        binds,
        env,
        Some(input),
    ))
}

// PRoot splits bind arguments at colons. Resolve aliases before checking the final argument.
fn library_bind(dirs: &SessionDirs, host: &str, guest: String) -> Result<Bind, WorkerFailure> {
    let host = crate::local_app::library_bind::colon_free_bind_host(host, &dirs.runtime_dir)
        .map_err(invalid)?;
    crate::local_app::library_bind::proot_bind_arg(&host, &guest).map_err(invalid)?;
    Ok(Bind { host, guest })
}

fn steam_spec(
    dirs: &SessionDirs,
    host_steam_dir: &str,
    audio_env: Vec<(String, String)>,
    input: InputDevices,
) -> Result<ProotSpec, WorkerFailure> {
    let runtime = Path::new(&dirs.runtime_dir);
    let cef_gpu = std::env::var(steam_session::CEF_GPU_ENV).ok();
    let steam_plan =
        SteamSessionProfile::prepare(Path::new(&dirs.rootfs), runtime, cef_gpu.as_deref())
            .map_err(|error| invalid(format!("Steam session plan: {error}")))?;
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "steam_session_plan",
        "args": steam_plan.args().len(),
        "user_args": steam_plan.overrides.user_args.len(),
        "cef_gpu_off": !steam_plan.overrides.cef_gpu,
        "written": "ok",
    }));
    let mut spec = steam_plan.proot_spec(dirs, DISPLAY_NAME, None, audio_env, Some(input));
    spec.binds.push(library_bind(
        dirs,
        host_steam_dir,
        steam_session::STEAM_ROOT.to_owned(),
    )?);
    spec.extra_env.push((
        crate::guest_gl::GUEST_GL_ENV.into(),
        crate::guest_gl::guest_gl_mode(
            std::env::var(crate::guest_gl::GUEST_GL_ENV).ok().as_deref(),
        )
        .into(),
    ));
    for key in [
        "LUNET_STEAM_CEF_GL",
        "LUNET_STEAM_CEF_GPU_RASTER",
        "LUNET_STEAM_CEF_UNCAP_FPS",
        "LUNET_STEAM_CEF_EGL_HEXP",
        "LUNET_STEAM_CEF_OZONE",
        "LUNET_VK_MAX_VRAM_MB",
        "LUNET_VK_DMAHEAP_MIN_MB",
        "LUNET_VK_DMAHEAP_MAX_MB",
        "LUNET_VK_BC_LOWMEM_ALIAS",
    ] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                spec.extra_env.push((key.into(), trimmed.to_owned()));
            }
        }
    }
    if steam_plan.overrides.cef_gpu {
        apply_cef_defaults(&mut spec.extra_env);
    }
    if !spec.extra_env.iter().any(|(k, _)| k == "BL_REFRESH")
        && let Ok(hz) = std::env::var("LUNET_DISPLAY_REFRESH_HZ")
        && let Ok(v) = hz.trim().parse::<u32>()
        && (60..=240).contains(&v)
    {
        spec.extra_env.push(("BL_REFRESH".into(), v.to_string()));
    }
    Ok(spec)
}

fn apply_cef_defaults(env: &mut Vec<(String, String)>) {
    for (key, value) in [
        ("LUNET_STEAM_CEF_OZONE", "0"),
        ("LUNET_STEAM_CEF_GPU_RASTER", "1"),
        ("LUNET_STEAM_CEF_GL", "angle-vulkan"),
    ] {
        if !env.iter().any(|(k, _)| k == key) {
            env.push((key.into(), value.into()));
        }
    }
}

pub(super) fn configure_steam(
    config: &SessionConfig,
    dirs: &SessionDirs,
    files_dir: Option<&str>,
    spec: &mut ProotSpec,
) -> Result<(), WorkerFailure> {
    // The component plan already carries the chosen child runtime, matching preset and game
    // variables. Do not reapply unfiltered variables or wrap the native Steam client here.
    if let GuestKind::Steam { host_steam_dir } = &config.kind {
        let host_steam = Path::new(host_steam_dir);
        let files = files_dir.map(Path::new);
        let play = files.and_then(|files| crate::steam_proton::steam_play(files, host_steam));
        if play.is_some() {
            crate::steam_proton::prepare_config(host_steam).map_err(invalid)?;
        }
        let overlay = files.and_then(|files| crate::steam_proton::tool_overlay(files, host_steam));
        let wine = guest_components::install_steam_compat(&spec.extra_env, host_steam).map_err(invalid)?;
        let default = play.as_ref().map(|plan| plan.default_tool)
            .or(wine.then_some(lunet_pc_runtime::steam_library::compat_mapping::LUNET_TOOL));
        let mobile = match play.zip(files) {
            Some((plan, files)) => plan.mobile_binds(files)
                .map_err(|e| invalid(format!("无法校验 Steam 图形运行库：{e}")))?,
            None => None,
        };
        let scripts = mobile
            .as_ref()
            .map(|_| crate::steam_proton::mobile_scripts(Path::new(&dirs.runtime_dir)))
            .transpose()
            .map_err(|e| invalid(format!("无法准备 Steam 运行环境：{e}")))?;
        let overrides = mobile
            .into_iter()
            .flatten()
            .chain(scripts.into_iter().flatten())
            .chain(overlay.into_iter().flatten());
        spec.binds.extend(overrides.map(|(host, relative)| Bind {
            host,
            guest: format!("{}/{relative}", steam_session::STEAM_ROOT),
        }));
        if let Some(tool) = default {
            let compat_state = Path::new(&dirs.runtime_dir)
                .parent()
                .unwrap_or_else(|| Path::new(&dirs.runtime_dir))
                .join("steam-compat");
            match guest_components::ensure_steam_compat_mapping(
                host_steam,
                Path::new(&dirs.rootfs),
                &compat_state,
                tool,
            ) {
                Ok(outcomes) => {
                    if !outcomes.is_empty() {
                        let summary: Vec<String> = outcomes
                            .iter()
                            .map(|(app, out)| format!("{app}:{out:?}"))
                            .collect();
                        lunet_wl_compositor::android::log::info(&format!(
                            "steam-compat-mapping candidate={tool} applied [{}]",
                            summary.join(",")
                        ));
                        crate::android_diagnostics::record_application(serde_json::json!({
                            "event": "steam_compat_mapping",
                            "outcomes": summary,
                        }));
                    }
                }
                Err(e) => {
                    lunet_wl_compositor::android::log::warn(&format!(
                        "steam-compat-mapping skipped: {e}"
                    ));
                    crate::android_diagnostics::record_application(serde_json::json!({
                        "event": "steam_compat_mapping_error",
                        "error": e,
                    }));
                }
            }
        }
        // Resolve the tool under the session lock, after applying Steam's mappings.
        // Install requests and client-only sessions must never enter the game wait.
        const TOOL_ENV: &str = "LUNET_STEAM_COMPAT_TOOL";
        const INSTALLED_ENV: &str = "LUNET_STEAM_INSTALLED_GAME";
        spec.extra_env.retain(|(key, _)| key != TOOL_ENV && key != INSTALLED_ENV);
        if let [uri] = config.steam_args.as_slice()
            && let Some(id) = uri.strip_prefix("steam://rungameid/")
            && let Ok(game) = id.parse::<u64>()
        {
            // Use the same install bit and mapped library folders as the game card. A
            // pending update does not make the installed game a first-time download.
            if lunet_components::library::installed_game(host_steam, game).is_some() {
                spec.extra_env.push((INSTALLED_ENV.to_owned(), id.to_owned()));
            }
            if let (Some(files), Ok(game)) = (files_dir, u32::try_from(game))
                && let Some(tool) =
                    crate::steam_proton::launch_tool(Path::new(files), host_steam, game)
            {
                spec.extra_env.push((TOOL_ENV.to_owned(), tool.to_owned()));
            }
        }
        lunet_components::steam_compat::scope_wine_env_for_steam(&mut spec.extra_env);
        spec.program.extend_from_slice(&config.steam_args);
    } else if let Some(ref host_steam_dir) = config.direct_steam_dir
        && Path::new(host_steam_dir).is_dir()
    {
        // Direct Steam launches start headless official Steam, which invokes
        // `compatibilitytools.d/lunet-wine/lunet-proton` (e.g. d3ddriverquery64.exe).
        // Keep the compatibility tool script fresh on direct launches too.
        if let Err(e) =
            guest_components::install_steam_compat(&spec.extra_env, Path::new(host_steam_dir))
        {
            lunet_wl_compositor::android::log::warn(&format!(
                "direct steam-compat refresh skipped: {e}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::apply_cef_defaults;

    #[test]
    fn cef_defaults_preserve_user_overrides() {
        let mut env = vec![("LUNET_STEAM_CEF_GL".to_owned(), "angle-gles".to_owned())];
        apply_cef_defaults(&mut env);
        assert_eq!(
            env,
            [
                ("LUNET_STEAM_CEF_GL".to_owned(), "angle-gles".to_owned()),
                ("LUNET_STEAM_CEF_OZONE".to_owned(), "0".to_owned()),
                ("LUNET_STEAM_CEF_GPU_RASTER".to_owned(), "1".to_owned()),
            ]
        );
    }
}
