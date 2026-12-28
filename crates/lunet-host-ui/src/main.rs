//! `lunet-host-ui`: the Lunet host window, a separate process from `lunet-host`.
//!
//! It never links into the host: the tray (in lunet-host) starts it on demand, it reads the
//! snapshot the host publishes in its state directory and sends commands through the existing
//! `state-dir\control\` request files. No TCP port is opened; the frontend is embedded and
//! served over Tauri's custom protocol with a strict CSP. Closing the window ends only this
//! process; streaming continues. Exit codes: 0 ok, 2 bad arguments or missing frontend,
//! 3 WebView2 runtime unavailable. The tray checks for Evergreen before launching this process.
#![cfg_attr(windows, windows_subsystem = "windows")]
// The stub entry (no Windows, or no ui/dist) keeps the tested modules but uses little of them.
#![cfg_attr(any(not(windows), lunet_ui_missing_dist), allow(dead_code))]

mod args;
mod bridge;
#[cfg(any(test, all(windows, not(lunet_ui_missing_dist))))]
mod command_list;
mod control;
mod update_config;
mod updates;
#[cfg(all(windows, not(lunet_ui_missing_dist)))]
mod commands;
#[cfg(windows)]
mod platform;
#[cfg(all(windows, not(lunet_ui_missing_dist)))]
mod windows;

#[cfg(any(not(windows), lunet_ui_missing_dist))]
fn main() -> std::process::ExitCode {
    eprintln!(
        "lunet-host-ui: 这个构建不含界面（只支持 Windows，且需要先在 crates/lunet-host-ui/ui 执行 \
         npm ci && npm run build 再编译）"
    );
    std::process::ExitCode::from(2)
}

#[cfg(all(windows, not(lunet_ui_missing_dist)))]
fn main() -> std::process::ExitCode {
    if let Some(code) = updates::windows::installer_entry() {
        return code;
    }
    app::run()
}

#[cfg(all(windows, not(lunet_ui_missing_dist)))]
mod app {
    use std::{process::ExitCode, time::Duration};

    use tauri::{Emitter, Manager};

    use crate::{
        args::{Args, Request},
        bridge::{self, Siblings},
        commands::{self, App},
        platform,
    };

    const EXIT_NO_WEBVIEW: u8 = 3;
    const WATCH_INTERVAL: Duration = Duration::from_millis(250);

    fn activation_file(key: &str) -> std::path::PathBuf {
        platform::data_directory().join(format!("activate-{key}.json"))
    }

    /// Hands this launch's request to the window that already runs, then exits.
    fn forward(key: &str, request: &Request) -> ExitCode {
        let directory = platform::data_directory();
        let path = activation_file(key);
        let temporary = directory.join(format!(".activate-{}.tmp", uuid::Uuid::new_v4()));
        let result = std::fs::create_dir_all(&directory)
            .and_then(|()| std::fs::write(&temporary, serde_json::to_vec(request).unwrap_or_default()))
            .and_then(|()| std::fs::rename(&temporary, &path));
        if let Err(error) = result {
            let _ = std::fs::remove_file(&temporary);
            eprintln!("lunet-host-ui: 无法通知已打开的窗口：{error}");
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }

    fn take_activation(key: &str) -> Option<Request> {
        let path = activation_file(key);
        let bytes = std::fs::read(&path).ok()?;
        let _ = std::fs::remove_file(&path);
        if bytes.len() > 4096 {
            return None;
        }
        let request: Request = serde_json::from_slice(&bytes).ok()?;
        // Re-check what another process wrote before it reaches a window URL.
        let approve = match request.approve {
            Some(id) => Some(bridge::request_id(&id).ok()?),
            None => None,
        };
        Some(Request { approve, ..request })
    }

    fn apply(handle: &tauri::AppHandle, request: &Request) {
        if let Some(id) = &request.approve
            && let Err(error) = crate::windows::open_approval(handle, id)
        {
            eprintln!("lunet-host-ui: {error}");
        }
        if let Some(page) = request.page {
            commands::navigate(handle, page);
        } else if request.approve.is_none() {
            commands::navigate(handle, crate::args::Page::Overview);
        }
    }

    /// Pushes a `snapshot` event whenever the host view changes (the host already merges
    /// statistics to 1 Hz) and picks up requests forwarded by a second launch.
    fn watch(handle: tauri::AppHandle, key: String) {
        std::thread::Builder::new()
            .name("lunet-host-ui-watch".to_owned())
            .spawn(move || {
                let mut last = None;
                loop {
                    let app = handle.state::<App>();
                    let view = app.view();
                    if last
                        .as_ref()
                        .is_none_or(|previous| view.changed_since(previous))
                    {
                        let view = view.for_window(last.take());
                        if handle.emit("snapshot", &view).is_ok() {
                            last = Some(view);
                        }
                    }
                    if let Some(request) = take_activation(&key) {
                        let target = handle.clone();
                        let _ = handle.run_on_main_thread(move || apply(&target, &request));
                    }
                    std::thread::sleep(WATCH_INTERVAL);
                }
            })
            .expect("watch thread");
    }

    pub fn run() -> ExitCode {
        let args = match Args::parse(std::env::args_os().skip(1)) {
            Ok(args) => args,
            Err(error) => {
                eprintln!("lunet-host-ui: {error}");
                return ExitCode::from(2);
            }
        };
        if !tauri::webview_version().is_ok_and(|version| bridge::webview_version_usable(&version)) {
            eprintln!("lunet-host-ui: 没有可用的 WebView2 运行时");
            return ExitCode::from(EXIT_NO_WEBVIEW);
        }
        let key = args.instance_key();
        let _instance = match platform::SingleInstance::acquire(&key) {
            Ok(Some(instance)) => instance,
            Ok(None) => return forward(&key, &args.request),
            Err(error) => {
                eprintln!("lunet-host-ui: {error}");
                return ExitCode::FAILURE;
            }
        };
        let _ = std::fs::remove_file(activation_file(&key));
        let siblings = Siblings {
            directory: std::env::current_exe()
                .ok()
                .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
                .unwrap_or_default(),
        };
        let state = App {
            default_state_dir: args.uses_default_state_dir(),
            state_dir: args.state_dir.clone(),
            siblings,
        };
        let request = args.request.clone();
        let built = tauri::Builder::default()
            .manage(state)
            .manage(crate::updates::windows::Updates::default())
            .invoke_handler(crate::command_list::host_commands!(dispatch))
            .setup(move |app| {
                let handle = app.handle().clone();
                apply(&handle, &request);
                if handle.get_webview_window("main").is_some() {
                    crate::updates::windows::announce_startup().map_err(std::io::Error::other)?;
                }
                watch(handle, key.clone());
                Ok(())
            })
            .build(tauri::generate_context!());
        match built {
            Ok(app) => {
                app.run(|_, _| {});
                ExitCode::SUCCESS
            }
            Err(error) => {
                // Typically a broken WebView2 install: report it like a missing runtime.
                eprintln!("lunet-host-ui: 窗口无法创建：{error}");
                ExitCode::from(EXIT_NO_WEBVIEW)
            }
        }
    }
}

#[cfg(test)]
mod manifest_tests {
    use crate::command_list::host_commands;

    const COMMAND_NAMES: &[&str] = host_commands!(names);
    const CAPABILITY: &str = include_str!("../capabilities/lunet-host-ui.json");
    const CONFIG: &str = include_str!("../tauri.conf.json");

    #[test]
    fn capability_grants_only_registered_commands() {
        let capability: serde_json::Value = serde_json::from_str(CAPABILITY).unwrap();
        let main: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main-window.json")).unwrap();
        let main_only = main["permissions"].as_array().unwrap();
        let permissions: Vec<&str> = capability["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        for name in COMMAND_NAMES {
            let permission = format!("allow-{}", name.replace('_', "-"));
            if name.starts_with("update_") || name.starts_with("steam_") {
                assert!(main_only.contains(&serde_json::json!(permission)), "only main allows {name}");
                assert!(!permissions.contains(&permission.as_str()), "approval cannot {name}");
            } else {
                assert!(permissions.contains(&permission.as_str()), "capability allows {name}");
            }
        }
        let app_permissions = permissions.iter().filter(|p| !p.contains(':')).count();
        let main_commands = main_only.iter().filter(|p| !p.as_str().unwrap().contains(':')).count();
        assert_eq!(app_permissions + main_commands, COMMAND_NAMES.len(), "no extra app permissions");
    }

    #[test]
    fn window_controls_are_scoped_to_resizable_main_window() {
        let shared: serde_json::Value = serde_json::from_str(CAPABILITY).unwrap();
        let main: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main-window.json")).unwrap();
        let config: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
        let enabled = config["app"]["security"]["capabilities"].as_array().unwrap();
        assert!(enabled.contains(&shared["identifier"]) && enabled.contains(&main["identifier"]));
        assert_eq!(main["windows"], serde_json::json!(["main"]));
        let common = shared["permissions"].as_array().unwrap();
        for action in ["close", "start-dragging", "internal-toggle-maximize"] {
            assert!(common.contains(&format!("core:window:allow-{action}").into()));
        }
        let sizing = main["permissions"].as_array().unwrap();
        assert_eq!(sizing.iter().filter(|p| p.as_str().unwrap().contains(':')).count(), 3);
        for action in ["minimize", "toggle-maximize", "is-maximized"] {
            let permission = serde_json::Value::String(format!("core:window:allow-{action}"));
            assert!(sizing.contains(&permission) && !common.contains(&permission));
        }
    }

    #[test]
    fn capability_grants_no_fs_shell_http_or_process() {
        let capability: serde_json::Value = serde_json::from_str(CAPABILITY).unwrap();
        assert_eq!(capability["windows"], serde_json::json!(["main", "approval"]));
        for permission in capability["permissions"].as_array().unwrap() {
            let permission = permission.as_str().unwrap();
            for forbidden in [
                "fs:", "shell:", "http:", "clipboard", "dialog:", "notification:", "os:",
                "process:", "opener:", "core:default", "core:webview:", "core:app:", "core:path:",
            ] {
                assert!(!permission.starts_with(forbidden) && !permission.contains(forbidden),
                    "{permission} is not granted");
            }
            if let Some(core) = permission.strip_prefix("core:") {
                assert!(
                    core.starts_with("event:allow-") || core.starts_with("window:allow-"),
                    "{permission}"
                );
            }
        }
    }

    #[test]
    fn production_config_has_no_dev_server_and_a_strict_csp() {
        let config: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
        assert!(config["build"].get("devUrl").is_none(), "devUrl only in tauri.dev.conf.json");
        assert!(config["build"].get("beforeBuildCommand").is_none());
        assert_eq!(config["build"]["frontendDist"], "ui/dist");
        assert_eq!(config["bundle"]["active"], false);
        assert_eq!(config["app"]["withGlobalTauri"], false);
        let csp = config["app"]["security"]["csp"].as_str().unwrap();
        for required in [
            "default-src 'self'", "script-src 'self';", "style-src 'self';", "object-src 'none'",
            "base-uri 'none'", "form-action 'none'", "frame-ancestors 'none'",
        ] {
            assert!(csp.contains(required), "csp has {required}");
        }
        for forbidden in ["unsafe-inline", "unsafe-eval", "5173", "http://127.0.0.1", "ws:", "https:"] {
            assert!(!csp.contains(forbidden), "csp lacks {forbidden}");
        }
        let dev: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.dev.conf.json")).unwrap();
        assert_eq!(dev["build"]["devUrl"], "http://127.0.0.1:5173");
    }
}
