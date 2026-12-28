use crate::launch_status;
use lunet_guest_launcher::{GuestExit, ProotSpec};
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) struct StageProbe {
    runtime: PathBuf,
    handle: u64,
    session: u64,
    generation: u64,
    pub(super) guest_pid: u32,
    start: Instant,
    last_stage: &'static str,
    last_emit: Instant,
    enabled_cache: bool,
    enabled_checked_at: Instant,
}

impl StageProbe {
    pub(super) fn new(
        runtime: PathBuf,
        handle: u64,
        session: u64,
        generation: u64,
        guest_pid: u32,
        start: Instant,
    ) -> Self {
        let enabled_cache = Self::probe_enabled(&runtime);
        Self {
            runtime,
            handle,
            session,
            generation,
            guest_pid,
            start,
            last_stage: "spawn",
            last_emit: start,
            enabled_cache,
            enabled_checked_at: start,
        }
    }

    fn probe_enabled(runtime: &Path) -> bool {
        std::env::var_os("LUNET_GUEST_STAGE").is_some()
            || runtime.join("guest-stage.enable").exists()
    }

    fn enabled(&mut self, now: Instant) -> bool {
        // Recheck at most once per second so idle/active compositor loops do not run
        // 9 `stat` + `getenv` syscalls every 8 ms tick when stage probing is off.
        if now.saturating_duration_since(self.enabled_checked_at) >= Duration::from_secs(1) {
            self.enabled_cache = Self::probe_enabled(&self.runtime);
            self.enabled_checked_at = now;
        }
        self.enabled_cache
    }

    pub(super) fn note(&mut self, stage: &'static str, extra: &str, force: bool) {
        let now = Instant::now();
        let prev = self.last_stage;
        self.last_stage = stage;
        if force {
            self.enabled_cache = Self::probe_enabled(&self.runtime);
            self.enabled_checked_at = now;
        }
        if !self.enabled(now) {
            return;
        }
        let t_ms = now.saturating_duration_since(self.start).as_millis();
        let line = format!(
            "lunet-guest-stage t_ms={t_ms} stage={stage} prev={prev} handle={} session={} generation={} tid={:?} host_pid={} guest_pid={} {extra}",
            self.handle,
            self.session,
            self.generation,
            std::thread::current().id(),
            std::process::id(),
            self.guest_pid
        );
        let _ = std::fs::write(self.runtime.join("guest-stage.last"), format!("{line}\n"));
        let heartbeat =
            now.saturating_duration_since(self.last_emit) >= Duration::from_millis(1000);
        if !force && !heartbeat {
            return;
        }
        self.last_emit = now;
        append_stage_log(&self.runtime.join("guest-stage.log"), &line);
        #[cfg(target_os = "android")]
        lunet_wl_compositor::android::log::info(&line);
        #[cfg(not(target_os = "android"))]
        let _ = line;
    }
}

fn append_stage_log(path: &Path, line: &str) {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<&str> = existing.lines().collect();
    lines.push(line);
    let start = lines.len().saturating_sub(64);
    let out = lines[start..].join("\n") + "\n";
    let _ = std::fs::write(path, out);
}

pub(super) fn emit_stop_stage(
    runtime: &Path,
    stage: &'static str,
    handle: u64,
    session: u64,
    generation: u64,
    extra: &str,
) {
    if std::env::var_os("LUNET_GUEST_STAGE").is_none()
        && !runtime.join("guest-stage.enable").exists()
    {
        return;
    }
    let line = format!(
        "lunet-guest-stage t_ms=na stage={stage} prev=stop handle={handle} session={session} generation={generation} tid={:?} host_pid={} guest_pid=na {extra}",
        std::thread::current().id(),
        std::process::id()
    );
    let _ = std::fs::write(runtime.join("guest-stage.last"), format!("{line}\n"));
    append_stage_log(&runtime.join("guest-stage.log"), &line);
    #[cfg(target_os = "android")]
    lunet_wl_compositor::android::log::info(&line);
}

static PANIC_HOOK_ONCE: std::sync::Once = std::sync::Once::new();

pub(super) fn install_android_panic_hook(runtime_dir: &str) {
    let crash_file = Path::new(runtime_dir)
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(|app| app.join("no_backup/diagnostics/runtime-last-crash.txt"));
    PANIC_HOOK_ONCE.call_once(move || {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let msg = panic_payload_message(info.payload());
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".into());
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let thread_name = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_owned();
            let body = format!(
                "timestampMs={ts}\nkind=rust_panic\nthread={thread_name}\nlocation={loc}\nmessage={msg}\npanicked at {loc}: {msg}\n"
            );
            #[cfg(target_os = "android")]
            lunet_wl_compositor::android::log::error(&format!(
                "lunet-rust-panic thread={thread_name} at {loc}: {msg}"
            ));
            if let Some(ref out) = crash_file {
                if let Some(parent) = out.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let tmp = out.with_extension("txt.tmp");
                if std::fs::write(&tmp, &body).is_ok() {
                    let _ = std::fs::rename(&tmp, out);
                }
            }
            prev(info);
        }));
    });
}

pub(super) fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

fn posix_signal_name(sig: u8) -> &'static str {
    match sig {
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        15 => "SIGTERM",
        _ => "SIGNAL",
    }
}

pub(super) fn format_wine_midgame_crash_detail(
    exit: GuestExit,
    presented: u64,
    tail: &str,
) -> String {
    let summary = match exit {
        GuestExit::Failed { code: Some(c) } => match launch_status::signal_of_exit_code(c) {
            Some(sig) => format!(
                "game_crashed exit_code={c} signal={sig} ({}) presented={presented}",
                posix_signal_name(sig)
            ),
            None => format!("game_crashed exit_code={c} presented={presented}"),
        },
        GuestExit::Failed { code: None } => {
            format!("game_crashed exit_code=signal presented={presented}")
        }
        GuestExit::Clean => format!("guest exited {exit:?}"),
    };
    if tail.is_empty() {
        summary
    } else {
        format!("{summary}\n{tail}")
    }
}

/// Records the guest stderr tail into application.log after the guest process is stopped.
pub(super) struct GuestStderrRecorder {
    tail: Option<Arc<Mutex<VecDeque<String>>>>,
    reason: Cell<&'static str>,
    recorded: Cell<bool>,
    runtime_dir: PathBuf,
}

impl GuestStderrRecorder {
    pub(super) fn new(runtime_dir: PathBuf) -> Self {
        Self {
            tail: None,
            reason: Cell::new("session_end"),
            recorded: Cell::new(false),
            runtime_dir,
        }
    }

    pub(super) fn attach(&mut self, tail: Arc<Mutex<VecDeque<String>>>) {
        self.tail = Some(tail);
    }

    pub(super) fn set_reason(&self, reason: &'static str) {
        self.reason.set(reason);
    }
}

impl Drop for GuestStderrRecorder {
    fn drop(&mut self) {
        if self.recorded.replace(true) {
            return;
        }
        let Some(tail) = &self.tail else {
            return;
        };
        record_guest_stderr_on_session_end(tail, self.reason.get(), &self.runtime_dir);
    }
}

fn write_stderr_tail_file(
    runtime_dir: &Path,
    reason: &str,
    lines: &[String],
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(runtime_dir)?;
    let path = runtime_dir.join("stderr_tail");
    let tmp = runtime_dir.join("stderr_tail.tmp");
    let mut file = std::fs::File::create(&tmp)?;
    use std::io::Write;
    writeln!(file, "reason={reason}")?;
    writeln!(file, "---")?;
    for line in lines {
        writeln!(file, "{line}")?;
    }
    file.flush()?;
    file.sync_all()?;
    drop(file);
    match std::fs::rename(&tmp, &path) {
        Ok(()) => {}
        Err(_) => {
            std::fs::copy(&tmp, &path)?;
            let _ = std::fs::remove_file(&tmp);
            if let Ok(f) = std::fs::File::options().write(true).open(&path) {
                let _ = f.sync_all();
            }
        }
    }
    Ok(path)
}

fn record_guest_stderr_on_session_end(
    tail: &Mutex<VecDeque<String>>,
    reason: &str,
    runtime_dir: &Path,
) {
    let lines: Vec<String> = tail
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|line| langameos_support::sanitize_diagnostic_text(line, 4096))
        .collect();
    let _ = write_stderr_tail_file(runtime_dir, reason, &lines);
    crate::android_diagnostics::record_application_persistent(
        serde_json::json!({
            "event": "guest_stderr_tail",
            "reason": reason,
            "empty": lines.iter().all(|line| line.is_empty()),
            "stderr_tail": lines.join("\n"),
        }),
        std::time::Duration::from_millis(800),
    );
}

pub(super) struct MediaTraceGuard(Option<Arc<AtomicBool>>);
impl Drop for MediaTraceGuard {
    fn drop(&mut self) {
        if let Some(flag) = self.0.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

pub(super) fn trace_media(spec: &mut ProotSpec, runtime: &Path) -> MediaTraceGuard {
    if std::env::var("LUNET_WINE_MEDIA_TRACE").as_deref() == Ok("1") {
        spec.extra_env
            .push(("LUNET_WINE_MEDIA_TRACE".into(), "1".into()));
        let trace_path = runtime.join("wine-media-trace.log");
        let vk_host_path = runtime.join("vk-bridge-host.log");
        let _ = std::fs::remove_file(&trace_path);
        let _ = std::fs::remove_file(&vk_host_path);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_flag);
        let _ = std::thread::Builder::new()
            .name("lunet-media-trace".into())
            .spawn(move || {
                use std::io::{Read, Seek, SeekFrom};
                let mut offset: u64 = 0;
                let mut emitted: usize = 0;
                let mut partial = String::new();
                let mut vk_offset: u64 = 0;
                let mut vk_emitted: usize = 0;
                let mut vk_partial = String::new();
                let drain_log = |path: &Path,
                                 off: &mut u64,
                                 part: &mut String,
                                 prefix: &str,
                                 count: &mut usize,
                                 limit: usize| {
                    if *count >= limit {
                        return;
                    }
                    if let Ok(mut f) = std::fs::File::open(path) {
                        if f.metadata().map(|m| m.len()).unwrap_or(0) < *off {
                            *off = 0;
                            part.clear();
                        }
                        if f.seek(SeekFrom::Start(*off)).is_ok() {
                            let mut buf = Vec::new();
                            if let Ok(n) = f.read_to_end(&mut buf)
                                && n > 0
                            {
                                *off += n as u64;
                                part.push_str(&String::from_utf8_lossy(&buf));
                                while let Some(nl) = part.find('\n') {
                                    let line = part[..nl].trim_end_matches('\r').to_owned();
                                    part.drain(..=nl);
                                    if !line.is_empty() && *count < limit {
                                        lunet_wl_compositor::android::log::info(&format!(
                                            "{prefix}: {line}"
                                        ));
                                        *count += 1;
                                    }
                                }
                            }
                        }
                    }
                };
                while !stop_bg.load(Ordering::Relaxed) && (emitted < 2500 || vk_emitted < 500) {
                    drain_log(
                        &trace_path,
                        &mut offset,
                        &mut partial,
                        "lunet-media-trace",
                        &mut emitted,
                        2500,
                    );
                    drain_log(
                        &vk_host_path,
                        &mut vk_offset,
                        &mut vk_partial,
                        "lunet-vk-host-trace",
                        &mut vk_emitted,
                        500,
                    );
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
        MediaTraceGuard(Some(stop_flag))
    } else {
        MediaTraceGuard(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GuestExit, format_wine_midgame_crash_detail, panic_payload_message, write_stderr_tail_file,
    };

    #[test]
    fn stderr_tail_file_is_flushed_with_reason_and_lines() {
        let dir = std::env::temp_dir().join(format!("lunet-stderr-tail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path =
            write_stderr_tail_file(&dir, "no_first_frame", &["line-a".into(), "line-b".into()])
                .expect("write");
        assert_eq!(path, dir.join("stderr_tail"));
        let body = std::fs::read_to_string(&path).expect("read");
        assert!(body.contains("reason=no_first_frame"), "{body}");
        assert!(body.contains("line-a"), "{body}");
        assert!(body.contains("line-b"), "{body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn midgame_wine_crash_detail_decodes_signals_and_exit_codes() {
        let segv = format_wine_midgame_crash_detail(
            GuestExit::Failed { code: Some(139) },
            420,
            "wine: Unhandled page fault",
        );
        assert!(
            segv.contains("game_crashed exit_code=139 signal=11 (SIGSEGV) presented=420"),
            "{segv}"
        );
        assert!(segv.contains("wine: Unhandled page fault"), "{segv}");

        let nonzero = format_wine_midgame_crash_detail(GuestExit::Failed { code: Some(1) }, 90, "");
        assert_eq!(nonzero, "game_crashed exit_code=1 presented=90");
    }

    #[test]
    fn panic_payload_message_extracts_str_and_string() {
        let a: Box<dyn std::any::Any + Send> = Box::new("boom");
        let b: Box<dyn std::any::Any + Send> = Box::new(String::from("owned boom"));
        assert_eq!(panic_payload_message(a.as_ref()), "boom");
        assert_eq!(panic_payload_message(b.as_ref()), "owned boom");
    }
}
