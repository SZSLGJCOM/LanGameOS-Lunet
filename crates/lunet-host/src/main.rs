//! Lunet Windows streaming host.
//!
//! Subcommands:
//! * `serve` - pair receivers and stream the primary display, loopback audio and input;
//! * `probe-encoders` - measure the hardware and software video paths;
//! * `e2e-client` - loopback receiver built on the phone-side direct QUIC backend;
//! * `install` / `uninstall` / `start` / `stop` / `status` / `approve` / `reject` - run the
//!   host in the background of the signed-in Windows session (see `host_entry.rs`).

mod bitrate;
mod bitstream;
mod client;
mod command_line;
#[cfg(windows)]
mod control;
mod convert;
mod device_activity;
mod display_model;
mod gamepad;
#[cfg(windows)]
mod host_entry;
#[cfg(windows)]
mod host_identity;
mod host_state;
#[cfg(windows)]
mod host_status;
mod input_log;
mod input_map;
mod lan_addr;
#[cfg(windows)]
mod log_tail;
mod pairing_qr;
#[cfg(windows)]
mod probe;
#[cfg(windows)]
mod serve;
// Platform-independent rules; only the Windows host and CLI call it.
#[cfg_attr(not(windows), allow(dead_code))]
mod settings;
#[cfg(windows)]
mod settings_model;
mod state_store;
mod steam_launch;
#[cfg(windows)]
mod tray_model;
#[cfg(windows)]
mod ui_snapshot;
#[cfg(windows)]
mod win {
    pub mod audio;
    pub mod autostart;
    pub mod capture;
    pub mod clipboard;
    pub mod display;
    pub mod encoder;
    pub mod gamepad;
    pub mod gpu_convert;
    pub mod host_ui;
    pub mod inject;
    pub mod opus;
    pub mod settings;
    pub mod state_security;
    pub mod tray;
}

use std::{collections::HashMap, path::PathBuf, process::ExitCode, time::Duration};

const USAGE: &str = "usage:
  lunet-host serve [--bind 0.0.0.0:47990] [--state-dir DIR] [--auto-approve] [--fps 240]
                   [--max-width 3840] [--max-height 2160] [--bitrate 150000000] [--fec-parity 20]
                   [--encoder auto|hardware|software] [--codec auto|h264|h265|av1] [--hdr]
                   [--encoder-quality latency|balanced|quality]
                   [--allow-clipboard] [--display primary|virtual-preferred|NAME]
                   [--match-client-mode] [--no-audio] [--opus-frame-ms 2.5|5|10|20]
                   [--no-gamepad] [--render-silence]
                   [--exit-after-session] [--advertise IP[:PORT]] [--input-log FILE]
                   [--report FILE] [--ready-file FILE] [--tray]
  lunet-host probe-encoders [--width 1920] [--height 1080] [--fps 60] [--bitrate 12000000]
                   [--encoder-quality latency|balanced|quality]
                   [--codec h264|h265|av1|all] [--hdr] [--require-d3d11] [--frames 120] [--out FILE]
  lunet-host displays
  lunet-host e2e-client (--pairing lunet://pair?... | --addr HOST:PORT --host-fingerprint sha256:HEX)
                   [--codec h264|h265|av1] [--clipboard-test] [--frames 180] [--audio-packets 50]
                   [--require-d3d11] [--timeout-secs 60] [--out FILE]
  lunet-host clients [--state-dir DIR]
  lunet-host steam-games list|allow APPID|revoke APPID [--state-dir DIR]
  lunet-host revoke --fingerprint sha256:HEX [--state-dir DIR]
  lunet-host probe-gamepad
  While serving: clients | clients page OFFSET | revoke sha256:HEX | disconnect sha256:HEX
                 | keyframe [sha256:HEX] | stats | approve CODE | reject CODE
                 | approve-request ID | reject-request ID | quit
                 | autostart enable | autostart disable | settings …

后台运行（Windows，当前用户登录后自动启动，无需管理员）：
  lunet-host install [--no-start] [serve 选项]   登记登录自启动，并立即在后台启动
  lunet-host start [--no-wait] [serve 选项]      不开控制台窗口启动主机（带托盘图标），打印配对串和二维码
  lunet-host status [--state-dir DIR]            是否在运行、自启动命令、配对串、文件位置
  lunet-host approve --code 完整核验码 [--state-dir DIR]   批准手机上显示的配对请求
  lunet-host reject --code 完整核验码 [--state-dir DIR]    拒绝该配对请求；已批准的请求不能撤回
  lunet-host disconnect --fingerprint sha256:HEX [--state-dir DIR]  断开该手机当前的串流；不撤销信任，手机可重新连接
  lunet-host keyframe [--fingerprint sha256:HEX] [--state-dir DIR]  让编码器立即发关键帧（不指定时对所有串流）
  lunet-host stats [--state-dir DIR]             运行状态快照（JSON，带 version）：阶段、启动错误/警告、每秒更新的码率/RTT/丢包/编码耗时/帧数
  lunet-host log [--lines 200] [--bytes 65536] [--state-dir DIR]  host.log 末尾（有上限，已隐藏核验码和凭据）
  lunet-host stop [--state-dir DIR]              停止后台主机（包括启动失败、托盘显示失败状态的主机）
  lunet-host uninstall [--state-dir DIR]         删除自启动并停止主机；保留主机身份和已信任设备
  lunet-host autostart enable [serve 选项]       只登记登录自启动（同 install --no-start），输出回读的 autostartDetails
  lunet-host autostart disable                   只删除登录自启动（不停止主机），输出回读的 autostartDetails
  （运行中主机的控制命令 autostart enable 只登记 start，不带串流参数；串流设置在 settings.json）
  lunet-host settings get|validate JSON|set REVISION JSON|reset REVISION [键…] [--state-dir DIR]
                                                 读取/校验/修改状态目录下的 settings.json（JSON 输出；优先级 命令行 > 文件 > 默认）
  lunet-host settings migrate-autostart preview|apply REVISION SHA256|undo|resume [--state-dir DIR]
                                                 经确认把自启动命令行里的串流参数迁入 settings.json；失败自动回滚
  主机运行时 clients / revoke 会转给它执行。配对信息：%LOCALAPPDATA%\\LanGame\\LunetHost\\pairing.txt，
  日志：同目录 host.log。后台主机在通知区域显示 Lunet 图标：查看状态、配对二维码，批准或拒绝配对请求、停止主机；
  「打开设置…」窗口汇总状态、配对信息、已配对设备（可撤销）和启动参数。
  登录自启动经同目录的 lunet-hostw.exe（无控制台窗口）运行 start。";

struct Args {
    values: HashMap<String, String>,
    flags: Vec<String>,
}

impl Args {
    fn parse(raw: &[String]) -> Result<Self, String> {
        let mut values = HashMap::new();
        let mut flags = Vec::new();
        for (word, value) in command_line::options(raw) {
            let name = word
                .strip_prefix("--")
                .ok_or_else(|| format!("unexpected argument {word:?}"))?;
            match value {
                Some(value) => {
                    values.insert(name.to_owned(), value.to_owned());
                }
                None if command_line::FLAGS.contains(&name) => flags.push(name.to_owned()),
                None => return Err(format!("--{name} needs a value")),
            }
        }
        Ok(Self { values, flags })
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|flag| flag == name)
    }

    fn get<T: std::str::FromStr>(&self, name: &str, default: T) -> Result<T, String> {
        match self.values.get(name) {
            None => Ok(default),
            Some(value) => value
                .parse()
                .map_err(|_| format!("invalid --{name} {value:?}")),
        }
    }

    fn required(&self, name: &str) -> Result<String, String> {
        self.values
            .get(name)
            .cloned()
            .ok_or_else(|| format!("--{name} is required"))
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        self.values.get(name).map(PathBuf::from)
    }
}

fn runtime_builder() -> tokio::runtime::Builder {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(4).enable_all();
    builder
}

fn e2e_client(args: &Args) -> Result<bool, String> {
    let (addr, host_fingerprint) = match args.values.get("pairing") {
        Some(text) => {
            let pairing = lunet_stream_transport::PairingUri::parse(text)
                .map_err(|error| format!("invalid --pairing: {error}"))?;
            (
                pairing.addresses()[0],
                pairing.host_fingerprint().to_owned(),
            )
        }
        None => (
            args.required("addr")?
                .parse()
                .map_err(|_| "invalid --addr")?,
            args.required("host-fingerprint")?,
        ),
    };
    let preferred_codec = match args
        .values
        .get("codec")
        .map(|s| s.trim().to_ascii_lowercase())
    {
        None => None,
        Some(v) if v == "h264" || v == "avc" => Some(lunet_stream_protocol::SofaVideoCodec::H264),
        Some(v) if v == "h265" || v == "hevc" => Some(lunet_stream_protocol::SofaVideoCodec::H265),
        Some(v) if v == "av1" || v == "av01" => Some(lunet_stream_protocol::SofaVideoCodec::Av1),
        Some(other) => return Err(format!("invalid --codec {other:?}")),
    };
    let options = client::ClientOptions {
        addr,
        host_fingerprint,
        video_frames: args.get("frames", 180u64)?,
        audio_packets: args.get("audio-packets", 50u64)?,
        timeout: Duration::from_secs(args.get("timeout-secs", 60u64)?),
        out: args.path("out"),
        preferred_codec,
        test_clipboard: args.flag("clipboard-test"),
        require_d3d11: args.flag("require-d3d11"),
    };
    let report = runtime_builder()
        .build()
        .map_err(|error| error.to_string())?
        .block_on(client::run(options));
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
    );
    Ok(report.passed)
}

/// The explicit `serve` options as settings values (CLI > settings.json > default).
#[cfg(windows)]
fn cli_settings(args: &Args) -> settings::Values {
    settings::cli_values(
        args.values
            .iter()
            .map(|(name, value)| (name.as_str(), Some(value.as_str())))
            .chain(args.flags.iter().map(|flag| (flag.as_str(), None))),
    )
}

/// `serve` options: each explicit CLI option as before (same parsing and errors), every other
/// editable one from `<state dir>\settings.json`, else the built-in default. Without a
/// settings.json the result is exactly the CLI/default one.
#[cfg(windows)]
fn serve_options(args: &Args) -> Result<serve::ServeOptions, String> {
    use settings::Key;
    use win::encoder::EncoderPreference;
    let state_dir = args
        .path("state-dir")
        .unwrap_or_else(state_store::default_directory);
    let live = settings::LiveSettings::load(state_dir.clone(), cli_settings(args));
    if let Some(raw) = args.values.get("encoder-quality") {
        win::encoder::EncoderQuality::parse(raw)?;
    }
    // Only reached for options not given on the command line; stored values are validated.
    let stored_u32 = |key: Key| live.value(key).as_u64().unwrap_or(0) as u32;
    let number = |name: &str, key: Key| -> Result<u32, String> {
        if args.values.contains_key(name) {
            args.get(name, 0u32)
        } else {
            Ok(stored_u32(key))
        }
    };
    let text = |name: &str, key: Key| -> Option<String> {
        args.values
            .get(name)
            .cloned()
            .or_else(|| live.value(key).as_str().map(str::to_owned))
    };
    let bind: std::net::SocketAddr = text("bind", Key::Bind)
        .unwrap_or_else(|| "0.0.0.0:47990".to_owned())
        .parse()
        .map_err(|_| "invalid --bind")?;
    let flag_or = |flag: &str, key: Key, when_flag: bool| {
        if args.flag(flag) {
            when_flag
        } else {
            live.value(key).as_bool().unwrap_or(!when_flag)
        }
    };
    let fec_parity: u8 = if args.values.contains_key("fec-parity") {
        args.get(
            "fec-parity",
            lunet_stream_transport::MediaFecConfig::DEFAULT_PARITY_PERCENT,
        )?
    } else {
        stored_u32(Key::FecParityPercent) as u8 // 0..=100 once validated
    };
    host_state::CodecPreference::parse(
        &text("codec", Key::Codec).unwrap_or_else(|| "auto".to_owned()),
    )?;
    EncoderPreference::parse(&text("encoder", Key::Encoder).unwrap_or_else(|| "auto".to_owned()))?;
    Ok(serve::ServeOptions {
        bind,
        state_dir,
        auto_approve: args.flag("auto-approve"),
        fps: number("fps", Key::Fps)?,
        max_size: (
            number("max-width", Key::MaxWidth)?,
            number("max-height", Key::MaxHeight)?,
        ),
        bitrate_bps: number("bitrate", Key::BitrateBps)?,
        // Percent of Reed-Solomon parity per media block; 0 sends media on reliable streams.
        media_fec: match fec_parity {
            0 => None,
            percent => Some(
                lunet_stream_transport::MediaFecConfig::new(percent)
                    .map_err(|error| format!("invalid --fec-parity: {error}"))?,
            ),
        },
        audio: flag_or("no-audio", Key::Audio, false),
        opus_frame_duration: args
            .values
            .get("opus-frame-ms")
            .map(|value| win::audio::parse_opus_frame_duration(value))
            .transpose()?
            .unwrap_or(lunet_stream_protocol::OpusFrameDuration::Millis5),
        gamepad: flag_or("no-gamepad", Key::Gamepad, false),
        exit_after_session: args.flag("exit-after-session"),
        advertise: text("advertise", Key::Advertise)
            .map(|text| lan_addr::parse_advertise(&text))
            .transpose()?,
        input_log: args.path("input-log"),
        report: args.path("report"),
        ready_file: args.path("ready-file"),
        tray: args.flag("tray"),
        // `--render-silence` and `--encoder` reach each session through `settings` (CLI still
        // wins), so a stored change applies to the next session. No CLI option for discovery.
        discovery: live.value(Key::Discovery).as_bool().unwrap_or(true),
        display: display_model::DisplaySelection::parse(
            &text("display", Key::Display).unwrap_or_else(|| "primary".to_owned()),
        )?,
        hdr: flag_or("hdr", Key::Hdr, true),
        settings: std::sync::Arc::new(live),
    })
}

#[cfg(windows)]
fn serve(args: &Args) -> Result<bool, String> {
    let options = serve_options(args)?;
    for warning in options.settings.startup_warnings() {
        eprintln!("lunet-host: settings: {}", warning.message);
    }
    // Parking is specific to the I/O workers. The thread-start hook would
    // also promote the blocking pool used for probes and file operations.
    runtime_builder()
        .on_thread_park(serve::prepare_stream_thread)
        .build()
        .map_err(|error| error.to_string())?
        .block_on(serve::serve(options))?;
    Ok(true)
}

/// Background entry commands; `None` when `command` is not one of them.
#[cfg(windows)]
fn host_entry_command(
    command: &str,
    args: &Args,
    words: &[String],
    raw: &[String],
) -> Option<Result<bool, String>> {
    let state_dir = host_entry::state_dir(args);
    let value = &win::autostart::RUN_VALUE;
    let result = match command {
        // Written directly by this process (the same user); a running host accepts the same
        // `autostart enable|disable` on its control channel for a settings UI.
        "autostart" => (|| {
            let executable = std::env::current_exe().map_err(|error| error.to_string())?;
            let change = match words.first().map(String::as_str) {
                Some("enable") => host_entry::autostart_enable(args, raw, &executable, value)?,
                Some("disable") => host_entry::autostart_disable(value, Some(&executable))?,
                other => {
                    return Err(format!(
                        "用法：lunet-host autostart enable [serve 选项] | disable（收到：{}）",
                        other.unwrap_or("未给出动作")
                    ));
                }
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&change).map_err(|error| error.to_string())?
            );
            Ok(true)
        })(),
        // Forwarded to a running host (also a failed one); otherwise run here under host.lock.
        "settings" => host_entry::settings(&state_dir, &words.join(" ")).map(|(ok, reply)| {
            println!("{reply}");
            ok
        }),
        "steam-games" => (|| {
            let request = words.join(" ");
            if request == "list" {
                // Read-only, outside the live control loop and its 64 KiB reply limit.
                println!("{}", steam_launch::games::list(&state_dir)?);
                return Ok(true);
            }
            let (ok, reply) = if host_entry::running(&state_dir)? {
                host_entry::send(&state_dir, &format!("steam-games {request}"))?
            } else {
                let _owner = state_store::lock(&state_dir)?;
                steam_launch::games::change(&state_dir, &request)
            };
            println!("{reply}");
            Ok(ok)
        })(),
        "install" => (|| {
            let executable = std::env::current_exe().map_err(|error| error.to_string())?;
            let line = host_entry::install(args, raw, &executable, value)?;
            println!("已登记登录自启动（HKCU\\{}\\{}）：{line}", value.key, value.name);
            if host_entry::launcher(&executable).is_none() {
                println!(
                    "提示：{} 旁边没有 {}，登录时会短暂闪出控制台窗口；\
                     把它与 lunet-host.exe 放在同一目录后重新 install。",
                    executable.display(),
                    host_entry::LAUNCHER_FILE
                );
            }
            let in_build_output = executable
                .parent()
                .and_then(std::path::Path::file_name)
                .is_some_and(|name| name == "debug" || name == "release");
            if in_build_output {
                println!(
                    "提示：自启动指向构建目录中的 exe；重新构建前先运行 lunet-host stop，\
                     或把 lunet-host.exe 和 lunet-hostw.exe 复制到固定位置后在那里重新 install。"
                );
            }
            if args.flag("no-start") {
                println!("未立即启动（--no-start）；下次登录时启动，或运行 lunet-host start");
                Ok(true)
            } else {
                host_entry::start(args, raw, true).map(|()| true)
            }
        })(),
        "uninstall" => host_entry::uninstall(&state_dir, value).map(|outcome| {
            println!(
                "{}；{}",
                if outcome.autostart_removed { "已删除登录自启动" } else { "未登记登录自启动" },
                if outcome.host_stopped { "后台主机已停止" } else { "没有正在运行的主机" }
            );
            println!(
                "已保留主机身份、已信任设备和日志：{}（需要彻底清除时，确认主机已停止后手动删除该目录）",
                state_dir.display()
            );
            true
        }),
        "start" => host_entry::start(args, raw, !args.flag("no-wait")).map(|()| true),
        "stop" => host_entry::stop(&state_dir).map(|stopped| {
            println!("{}", if stopped { "后台主机已停止" } else { "没有正在运行的主机" });
            true
        }),
        "status" => host_entry::status(&state_dir, value).and_then(|status| {
            println!(
                "{}",
                serde_json::to_string_pretty(&status).map_err(|error| error.to_string())?
            );
            Ok(true)
        }),
        // Both decide a waiting request by its full confirmation code in the running host,
        // through the same `HostState` decision the tray uses.
        "approve" | "reject" => args.required("code").and_then(|code| {
            let (decided, reply) = host_entry::send(&state_dir, &format!("{command} {code}"))?;
            match (command, decided) {
                ("approve", true) => println!("已批准配对：{reply}"),
                ("approve", false) => {
                    println!("没有批准任何请求：核验码不完整、不匹配，或请求已过期（{reply}）")
                }
                (_, true) => println!("已拒绝配对，手机下次查询时会收到拒绝：{reply}"),
                (_, false) => println!(
                    "没有拒绝任何请求：核验码不完整、不匹配、请求已过期，\
                     或请求已批准（批准后不能撤回，需要时用 revoke）（{reply}）"
                ),
            }
            Ok(decided)
        }),
        "disconnect" => args.required("fingerprint").and_then(|fingerprint| {
            let (ok, reply) = host_entry::send(&state_dir, &format!("disconnect {fingerprint}"))?;
            println!("{reply}");
            Ok(ok)
        }),
        "keyframe" => {
            let line = match args.values.get("fingerprint") {
                Some(fingerprint) => format!("keyframe {fingerprint}"),
                None => "keyframe".to_owned(),
            };
            host_entry::send(&state_dir, &line).map(|(ok, reply)| {
                println!("{reply}");
                ok
            })
        }
        // Exit 0 with a snapshot (also `stopped`/`failed`), 1 when the host answered with an
        // error, 2 when it could not be asked or did not answer with a snapshot.
        "stats" => host_entry::stats(&state_dir).and_then(|(ok, value)| {
            println!(
                "{}",
                serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
            );
            Ok(ok)
        }),
        "log" => (|| {
            let tail = host_entry::log(
                &state_dir,
                args.get("lines", log_tail::DEFAULT_LINES)?,
                args.get("bytes", log_tail::DEFAULT_BYTES)?,
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&tail).map_err(|error| error.to_string())?
            );
            Ok(true)
        })(),
        "clients" if host_entry::running(&state_dir).unwrap_or(false) => {
            host_entry::clients(&state_dir).map(|(ok, reply)| {
                println!("{reply}");
                ok
            })
        }
        "revoke" if host_entry::running(&state_dir).unwrap_or(false) => args
            .required("fingerprint")
            .and_then(|fingerprint| host_entry::send(&state_dir, &format!("revoke {fingerprint}")))
            .map(|(ok, reply)| {
                println!("{reply}");
                ok
            }),
        _ => return None,
    };
    Some(result)
}

#[cfg(windows)]
fn probe_encoders(args: &Args) -> Result<bool, String> {
    use lunet_stream_protocol::{SofaMediaProfile, SofaVideoCodec, SofaVideoMode};
    let fps = args.get("fps", 60u32)?;
    let width = args.get("width", 1920u32)? & !1;
    let height = args.get("height", 1080u32)? & !1;
    let bitrate_bps = args.get("bitrate", 12_000_000u32)?;
    let frames = args.get("frames", 120u32)?;
    let quality = win::encoder::EncoderQuality::parse(
        args.values
            .get("encoder-quality")
            .map_or("balanced", String::as_str),
    )?;
    let require_d3d11 = args.flag("require-d3d11");
    if !(2..=3840).contains(&width)
        || !(2..=2160).contains(&height)
        || !(u32::from(SofaVideoMode::MIN_FPS)..=u32::from(SofaVideoMode::MAX_FPS)).contains(&fps)
        || frames < 2
        || bitrate_bps == 0
    {
        return Err("probe requires even dimensions up to 3840×2160, 15–360 fps, at least two frames and a positive bitrate".to_owned());
    }
    let hdr = args.flag("hdr");
    let codec_arg = args
        .values
        .get("codec")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "h264".to_owned());
    let (report, any_works) = if codec_arg == "all" {
        let report = probe::run_all(width, height, fps, bitrate_bps, frames, hdr, quality)?;
        let works = report["results"].as_array().is_some_and(|rows| {
            !rows.is_empty()
                && if require_d3d11 {
                    rows.iter().all(|row| probe::path_works(row, true))
                } else {
                    rows.iter().any(|row| probe::path_works(row, false))
                }
        });
        (report, works)
    } else {
        let codec = match codec_arg.as_str() {
            "h264" | "avc" => SofaVideoCodec::H264,
            "h265" | "hevc" => SofaVideoCodec::H265,
            "av1" | "av01" => SofaVideoCodec::Av1,
            other => return Err(format!("invalid --codec {other:?} (h264|h265|av1|all)")),
        };
        let media_profile = if hdr {
            if !matches!(codec, SofaVideoCodec::H265 | SofaVideoCodec::Av1) {
                return Err(
                    "--hdr with single codec requires --codec h265 or --codec av1".to_owned(),
                );
            }
            SofaMediaProfile::hdr10_main10_bt2020_pq_full_420()
        } else {
            SofaMediaProfile::sdr8_bt709_limited_420()
        };
        let config = win::encoder::EncoderConfig {
            quality,
            width,
            height,
            fps,
            bitrate_bps,
            gop_frames: fps * 4,
            codec,
            media_profile,
        };
        let report = probe::run(config, frames)?;
        let ok = probe::path_works(&report, require_d3d11);
        (report, ok)
    };
    let text = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    if let Some(path) = args.path("out") {
        std::fs::write(&path, &text).map_err(|error| error.to_string())?;
    }
    println!("{text}");
    Ok(any_works)
}

#[cfg(not(windows))]
fn serve(_: &Args) -> Result<bool, String> {
    Err("lunet-host serve requires Windows (DXGI, Media Foundation, WASAPI, SendInput)".to_owned())
}

#[cfg(not(windows))]
fn probe_encoders(_: &Args) -> Result<bool, String> {
    Err("lunet-host probe-encoders requires Windows Media Foundation".to_owned())
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = raw.first() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if matches!(command.as_str(), "--help" | "-h" | "help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    // `autostart enable|disable [serve options]`: the action word comes before the options;
    // `settings <words…> [--state-dir DIR]`: every word up to the first option.
    let command_end =
        if command == "autostart" && raw.get(1).is_some_and(|word| !word.starts_with("--")) {
            2
        } else if command == "settings" || command == "steam-games" {
            raw.iter()
                .skip(1)
                .position(|word| word.starts_with("--"))
                .map_or(raw.len(), |index| index + 1)
        } else {
            1
        };
    let result = Args::parse(&raw[command_end..]).and_then(|args| {
        #[cfg(windows)]
        if let Some(result) =
            host_entry_command(command, &args, &raw[1..command_end], &raw[command_end..])
        {
            return result;
        }
        run_command(command, &args)
    });
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("lunet-host: {error}");
            ExitCode::from(2)
        }
    }
}

fn run_command(command: &str, args: &Args) -> Result<bool, String> {
    match command {
        "serve" => serve(args),
        "probe-encoders" => probe_encoders(args),
        #[cfg(windows)]
        "displays" => {
            let displays = win::display::list_displays();
            println!(
                "{}",
                serde_json::to_string_pretty(&displays).map_err(|error| error.to_string())?
            );
            Ok(true)
        }
        #[cfg(windows)]
        "probe-gamepad" => {
            let report = win::gamepad::probe_neutral()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
            );
            Ok(true)
        }
        "e2e-client" => e2e_client(args),
        "clients" => {
            let directory = args
                .path("state-dir")
                .unwrap_or_else(state_store::default_directory);
            let clients = host_state::client_views_in(&directory)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&clients).map_err(|error| error.to_string())?
            );
            Ok(true)
        }
        "revoke" => {
            let directory = args
                .path("state-dir")
                .unwrap_or_else(state_store::default_directory);
            let _owner = state_store::lock(&directory)?;
            let removed = host_state::revoke_in(&directory, &args.required("fingerprint")?)?;
            println!("{}", serde_json::json!({"revoked": removed}));
            Ok(true)
        }
        _ => Err(format!("unknown command {command:?}\n{USAGE}")),
    }
}
