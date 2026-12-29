use super::{GuestInput, Shared, monotonic_ns, with_shared_ret};
use jni::sys::jlong;
use lunet_guest_launcher::{Bind, InputDevices};
use lunet_input_ring::evdev_model::{
    ABS_HAT0X, ABS_HAT0Y, ABS_RX, ABS_RY, ABS_RZ, ABS_X, ABS_Y, ABS_Z, BTN_A, BTN_B, BTN_SELECT,
    BTN_START, BTN_THUMBL, BTN_THUMBR, BTN_TL, BTN_TR, BTN_X, BTN_Y, DEFAULT_PRODUCT,
    DEFAULT_VENDOR,
};
use lunet_input_ring::{GamepadFeed, evdev_fs};
use lunet_ipc_ring::RingRegion;
use lunet_wl_compositor::guest_output::PointerMotion;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const INPUT_RING_BYTES: usize = 1 << 16;
/// Host-side device tree for the guest gamepads, under the runtime directory.
const EVDEV_FS_DIR: &str = "evdev-fs";
/// Every Android gamepad feeds slot 0 until `GamepadControls` reports a device id.
pub(super) const PAD_SLOT: u8 = 0;
/// `GamepadControls` button indices 0..=9; 10..=13 are the d-pad (up, down, left, right).
const PAD_BUTTONS: [u16; 10] = [
    BTN_A, BTN_B, BTN_X, BTN_Y, BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_THUMBL, BTN_THUMBR,
];
const DPAD_FIRST: i32 = 10;

/// The input-ring producer and the d-pad bits folded into the hat axes.
pub(super) struct GuestPad {
    pub(super) feed: GamepadFeed,
    dpad: u8,
    diagnostics: bool,
}

impl GuestPad {
    fn update_hat(&mut self, index: i32, pressed: bool) -> (i32, i32) {
        let bit = 1u8 << (index - DPAD_FIRST);
        self.dpad = if pressed {
            self.dpad | bit
        } else {
            self.dpad & !bit
        };
        let held = |b: u8| i32::from(self.dpad & (1 << b) != 0);
        (held(3) - held(2), held(1) - held(0))
    }
}

fn with_pad(handle: jlong, f: impl FnOnce(&mut GuestPad, u64) -> bool) -> bool {
    with_shared_ret(handle, false, |s| {
        if let Ok(mut pad) = s.gamepad.lock()
            && let Some(pad) = pad.as_mut()
        {
            let wrote = f(pad, monotonic_ns());
            if !wrote {
                // A full ring needs a resync even if there is no keyboard or pointer input.
                s.notify_worker();
            }
            wrote
        } else {
            false
        }
    })
}

/// Gamepad button from `NativeBridge.gamepadButton` (`GamepadControls` index order).
pub(crate) fn gamepad_button(handle: jlong, index: i32, pressed: bool) -> bool {
    with_pad(handle, |pad, now| {
        if let Some(&code) = usize::try_from(index).ok().and_then(|i| PAD_BUTTONS.get(i)) {
            if pad.diagnostics {
                eprintln!(
                    "lunet-pad-diag stage=android-send slot={PAD_SLOT} kind=button evdev={code} pressed={pressed} (no text recorded)"
                );
            }
            let wrote = pad.feed.button(PAD_SLOT, code, pressed, now);
            if pad.diagnostics {
                eprintln!(
                    "lunet-pad-diag stage=ring-write slot={PAD_SLOT} kind=button evdev={code} pressed={pressed} time_ns={now} ok={wrote} (no text recorded)"
                );
            }
            wrote
        } else if (DPAD_FIRST..DPAD_FIRST + 4).contains(&index) {
            let (hat_x, hat_y) = pad.update_hat(index, pressed);
            if pad.diagnostics {
                eprintln!(
                    "lunet-pad-diag stage=android-send slot={PAD_SLOT} kind=hat index={index} pressed={pressed} hat_x={hat_x} hat_y={hat_y} (no text recorded)"
                );
            }
            let wrote = pad
                .feed
                .axis_pair(PAD_SLOT, ABS_HAT0X, hat_x, ABS_HAT0Y, hat_y, now);
            if pad.diagnostics {
                eprintln!(
                    "lunet-pad-diag stage=ring-write slot={PAD_SLOT} kind=hat index={index} pressed={pressed} hat_x={hat_x} hat_y={hat_y} time_ns={now} ok={wrote} (no text recorded)"
                );
            }
            wrote
        } else {
            false
        }
    })
}

fn map_guest_axis(index: i32, value: i32) -> Option<(u16, i32)> {
    let trigger = |v: i32| v.clamp(0, 32767) * 255 / 32767;
    Some(match index {
        0 => (ABS_X, value),
        1 => (ABS_Y, value.saturating_neg()),
        2 => (ABS_RX, value),
        3 => (ABS_RY, value.saturating_neg()),
        4 => (ABS_Z, trigger(value)),
        5 => (ABS_RZ, trigger(value)),
        _ => return None,
    })
}

/// Gamepad axis from `NativeBridge.gamepadAxis`: sticks in ±32767 with Y up, triggers 0..=32767.
pub(crate) fn gamepad_axis(handle: jlong, index: i32, value: i32) -> bool {
    let Some((code, value)) = map_guest_axis(index, value) else {
        return false;
    };
    with_pad(handle, |pad, now| {
        if pad.diagnostics && value.abs() >= lunet_input_ring::pad_diag::AXIS_ABS_THRESHOLD {
            eprintln!(
                "lunet-pad-diag stage=android-send slot={PAD_SLOT} kind=axis evdev={code} value={value} (no text recorded)"
            );
        }
        let wrote = pad.feed.axis(PAD_SLOT, code, value, now);
        if pad.diagnostics && value.abs() >= lunet_input_ring::pad_diag::AXIS_ABS_THRESHOLD {
            eprintln!(
                "lunet-pad-diag stage=ring-write slot={PAD_SLOT} kind=axis evdev={code} value={value} time_ns={now} ok={wrote} (no text recorded)"
            );
        }
        wrote
    })
}

/// Paired gamepad stick axes written atomically with a single `SYN_REPORT`.
pub(crate) fn gamepad_axis_pair(
    handle: jlong,
    index_a: i32,
    value_a: i32,
    index_b: i32,
    value_b: i32,
) {
    let (Some((code_a, val_a)), Some((code_b, val_b))) = (
        map_guest_axis(index_a, value_a),
        map_guest_axis(index_b, value_b),
    ) else {
        return;
    };
    with_pad(handle, |pad, now| {
        let wrote = pad
            .feed
            .axis_pair(PAD_SLOT, code_a, val_a, code_b, val_b, now);
        if pad.diagnostics
            && (val_a.abs() >= lunet_input_ring::pad_diag::AXIS_ABS_THRESHOLD
                || val_b.abs() >= lunet_input_ring::pad_diag::AXIS_ABS_THRESHOLD)
        {
            eprintln!(
                "lunet-pad-diag stage=ring-write slot={PAD_SLOT} kind=stick evdev=({code_a},{code_b}) value=({val_a},{val_b}) time_ns={now} ok={wrote} (no text recorded)"
            );
        }
        wrote
    });
}

/// Input ring, device tree and slot 0 for the guest gamepad daemon.
pub(super) fn start_gamepad(
    runtime: &Path,
    ring_path: &Path,
    shared: &Shared,
) -> Result<InputDevices, String> {
    let fs_root = runtime.join(EVDEV_FS_DIR);
    evdev_fs::prepare(&fs_root).map_err(|e| format!("evdev fs: {e}"))?;
    evdev_fs::attach(&fs_root, PAD_SLOT, DEFAULT_VENDOR, DEFAULT_PRODUCT)
        .map_err(|e| format!("evdev fs: {e}"))?;
    reset_gamepad_feed(ring_path, &shared.gamepad)?;
    let binds = evdev_fs::BINDS
        .iter()
        .map(|(dir, guest)| Bind {
            host: fs_root.join(dir).to_string_lossy().into_owned(),
            guest: (*guest).to_owned(),
        })
        .collect();
    Ok(InputDevices { binds })
}

/// Each evdevd consumes the handshake and ATTACH exactly once. After stopping
/// the previous reader, replace the mapping and producer, keeping the same binds.
pub(super) fn reset_gamepad_feed(
    ring_path: &Path,
    gamepad: &Mutex<Option<GuestPad>>,
) -> Result<(), String> {
    let mut pad = gamepad.lock().map_err(|_| "gamepad lock poisoned")?;
    *pad = None;
    if let Err(e) = std::fs::remove_file(ring_path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("replace input ring: {e}"));
    }
    let ring = RingRegion::create_file(ring_path, INPUT_RING_BYTES)
        .map_err(|e| format!("input ring: {e:?}"))?;
    let mut feed =
        GamepadFeed::new(ring.into_producer()).ok_or_else(|| "input ring handshake".to_owned())?;
    if !feed.attach(PAD_SLOT, DEFAULT_VENDOR, DEFAULT_PRODUCT, monotonic_ns()) {
        return Err("input ring attach".into());
    }
    let diagnostics =
        lunet_input_ring::pad_diag::enabled_from_env(std::env::var_os("LUNET_PAD_DIAG").as_deref());
    *pad = Some(GuestPad {
        feed,
        dpad: 0,
        diagnostics,
    });
    Ok(())
}

/// Opt-in app-private virtual gamepad & input script driver (`LUNET_PLAYTEST_INPUT=1`, default off).
/// Polls `<runtime_dir>/playtest-input.cmd` (0700 app-private dir) and feeds the exact same
/// `GuestPad` / `GuestInput` pipeline as a physical controller or on-screen touch pad.
pub(super) struct PlaytestInputGuard {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl PlaytestInputGuard {
    pub(super) fn spawn_if_enabled(runtime: &Path, shared: Arc<Shared>) -> Option<Self> {
        let on = std::env::var("LUNET_PLAYTEST_INPUT")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"));
        if !on {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let cmd_path = runtime.join("playtest-input.cmd");
        let running_path = runtime.join("playtest-input.running");
        let done_path = runtime.join("playtest-input.done");
        let _ = std::fs::remove_file(&cmd_path);
        let _ = std::fs::remove_file(&running_path);
        let _ = std::fs::remove_file(&done_path);
        let handle = std::thread::Builder::new()
            .name("lunet-playtest-in".into())
            .spawn(move || {
                #[cfg(target_os = "android")]
                lunet_wl_compositor::android::log::info(&format!(
                    "lunet-playtest-in: active cmd={}",
                    cmd_path.display()
                ));
                while !stop_flag.load(Ordering::Acquire) && !shared.stop.load(Ordering::Acquire) {
                    if std::fs::rename(&cmd_path, &running_path).is_ok() {
                        if let Ok(script) = std::fs::read_to_string(&running_path) {
                            let mut executed = 0usize;
                            for raw in script.lines() {
                                if stop_flag.load(Ordering::Acquire)
                                    || shared.stop.load(Ordering::Acquire)
                                {
                                    break;
                                }
                                let line = raw.trim();
                                if line.is_empty() || line.starts_with('#') {
                                    continue;
                                }
                                run_playtest_cmd(&shared, line);
                                executed += 1;
                            }
                            let _ = std::fs::write(&done_path, format!("ok lines={executed}\n"));
                        }
                        let _ = std::fs::remove_file(&running_path);
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
            })
            .ok()?;
        Some(Self {
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for PlaytestInputGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn parse_playtest_button(name: &str) -> Option<i32> {
    match name.to_ascii_lowercase().as_str() {
        "a" | "south" => Some(0),
        "b" | "east" => Some(1),
        "x" | "west" => Some(2),
        "y" | "north" => Some(3),
        "lb" | "l1" | "tl" => Some(4),
        "rb" | "r1" | "tr" => Some(5),
        "select" | "back" | "view" => Some(6),
        "start" | "menu" => Some(7),
        "ls" | "l3" | "thumbl" => Some(8),
        "rs" | "r3" | "thumbr" => Some(9),
        "up" | "dpad_up" => Some(DPAD_FIRST),
        "down" | "dpad_down" => Some(DPAD_FIRST + 1),
        "left" | "dpad_left" => Some(DPAD_FIRST + 2),
        "right" | "dpad_right" => Some(DPAD_FIRST + 3),
        _ => None,
    }
}

fn apply_playtest_button(shared: &Shared, index: i32, pressed: bool) {
    if let Ok(mut guard) = shared.gamepad.lock()
        && let Some(pad) = guard.as_mut()
    {
        let now = monotonic_ns();
        if let Some(&code) = usize::try_from(index).ok().and_then(|i| PAD_BUTTONS.get(i)) {
            let _ = pad.feed.button(PAD_SLOT, code, pressed, now);
        } else if (DPAD_FIRST..DPAD_FIRST + 4).contains(&index) {
            let (hat_x, hat_y) = pad.update_hat(index, pressed);
            let _ = pad
                .feed
                .axis_pair(PAD_SLOT, ABS_HAT0X, hat_x, ABS_HAT0Y, hat_y, now);
        }
        if !pad.feed.flush(now) {
            shared.notify_worker();
        }
    }
}

fn apply_playtest_axis_pair(shared: &Shared, idx_a: i32, val_a: i32, idx_b: i32, val_b: i32) {
    let (Some((code_a, a)), Some((code_b, b))) =
        (map_guest_axis(idx_a, val_a), map_guest_axis(idx_b, val_b))
    else {
        return;
    };
    if let Ok(mut guard) = shared.gamepad.lock()
        && let Some(pad) = guard.as_mut()
    {
        let now = monotonic_ns();
        let _ = pad.feed.axis_pair(PAD_SLOT, code_a, a, code_b, b, now);
        if !pad.feed.flush(now) {
            shared.notify_worker();
        }
    }
}

fn apply_playtest_axis(shared: &Shared, idx: i32, val: i32) {
    let Some((code, mapped)) = map_guest_axis(idx, val) else {
        return;
    };
    if let Ok(mut guard) = shared.gamepad.lock()
        && let Some(pad) = guard.as_mut()
    {
        let now = monotonic_ns();
        let _ = pad.feed.axis(PAD_SLOT, code, mapped, now);
        if !pad.feed.flush(now) {
            shared.notify_worker();
        }
    }
}

fn run_playtest_cmd(shared: &Shared, line: &str) {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let Some(&op) = parts.first() else {
        return;
    };
    match op {
        "tap" => {
            if let Some(idx) = parts.get(1).and_then(|s| parse_playtest_button(s)) {
                let hold_ms = parts
                    .get(2)
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(120)
                    .clamp(20, 5000);
                apply_playtest_button(shared, idx, true);
                std::thread::sleep(Duration::from_millis(hold_ms));
                apply_playtest_button(shared, idx, false);
            }
        }
        "down" => {
            if let Some(idx) = parts.get(1).and_then(|s| parse_playtest_button(s)) {
                apply_playtest_button(shared, idx, true);
            }
        }
        "up" => {
            if let Some(idx) = parts.get(1).and_then(|s| parse_playtest_button(s)) {
                apply_playtest_button(shared, idx, false);
            }
        }
        "stick" => {
            if let (Some(&side), Some(x), Some(y)) = (
                parts.get(1),
                parts.get(2).and_then(|s| s.parse::<i32>().ok()),
                parts.get(3).and_then(|s| s.parse::<i32>().ok()),
            ) {
                let (ia, ib) = if side.eq_ignore_ascii_case("r") {
                    (2, 3)
                } else {
                    (0, 1)
                };
                apply_playtest_axis_pair(
                    shared,
                    ia,
                    x.clamp(-32767, 32767),
                    ib,
                    y.clamp(-32767, 32767),
                );
                if let Some(ms) = parts.get(4).and_then(|s| s.parse::<u64>().ok()) {
                    std::thread::sleep(Duration::from_millis(ms.min(15000)));
                    apply_playtest_axis_pair(shared, ia, 0, ib, 0);
                }
            }
        }
        "trigger" => {
            if let (Some(&side), Some(val)) = (
                parts.get(1),
                parts.get(2).and_then(|s| s.parse::<i32>().ok()),
            ) {
                let idx = if side.eq_ignore_ascii_case("r") { 5 } else { 4 };
                apply_playtest_axis(shared, idx, val.clamp(0, 32767));
                if let Some(ms) = parts.get(3).and_then(|s| s.parse::<u64>().ok()) {
                    std::thread::sleep(Duration::from_millis(ms.min(5000)));
                    apply_playtest_axis(shared, idx, 0);
                }
            }
        }
        "key" => {
            if let Some(code) = parts.get(1).and_then(|s| s.parse::<u32>().ok()) {
                let hold_ms = parts
                    .get(2)
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(100)
                    .clamp(20, 15000);
                shared.push_input(GuestInput::Key {
                    evdev: code,
                    pressed: true,
                });
                std::thread::sleep(Duration::from_millis(hold_ms));
                shared.push_input(GuestInput::Key {
                    evdev: code,
                    pressed: false,
                });
            }
        }
        "key_down" => {
            if let Some(code) = parts.get(1).and_then(|s| s.parse::<u32>().ok()) {
                shared.push_input(GuestInput::Key {
                    evdev: code,
                    pressed: true,
                });
            }
        }
        "key_up" => {
            if let Some(code) = parts.get(1).and_then(|s| s.parse::<u32>().ok()) {
                shared.push_input(GuestInput::Key {
                    evdev: code,
                    pressed: false,
                });
            }
        }
        "move" => {
            if let (Some(dx), Some(dy)) = (
                parts.get(1).and_then(|s| s.parse::<f64>().ok()),
                parts.get(2).and_then(|s| s.parse::<f64>().ok()),
            ) {
                let steps = parts
                    .get(3)
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(1)
                    .clamp(1, 200);
                let step_ms = parts
                    .get(4)
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(16)
                    .clamp(8, 200);
                for _ in 0..steps {
                    shared.enqueue_pointer(PointerMotion::Relative, dx, dy);
                    std::thread::sleep(Duration::from_millis(step_ms));
                }
            }
        }
        "click" => {
            if let (Some(x), Some(y)) = (
                parts.get(1).and_then(|s| s.parse::<f64>().ok()),
                parts.get(2).and_then(|s| s.parse::<f64>().ok()),
            ) {
                shared.enqueue_pointer(PointerMotion::Absolute, x, y);
                std::thread::sleep(Duration::from_millis(40));
                shared.push_input(GuestInput::PointerButton {
                    button: 0x110,
                    pressed: true,
                });
                std::thread::sleep(Duration::from_millis(80));
                shared.push_input(GuestInput::PointerButton {
                    button: 0x110,
                    pressed: false,
                });
            }
        }
        "fg" => {
            if let Some(&mode) = parts.get(1) {
                let m = lunet_wl_compositor::framegen_policy::parse_frame_gen_mode(Some(mode));
                lunet_wl_compositor::session_effects::update_generation(m);
                #[cfg(target_os = "android")]
                lunet_wl_compositor::android::log::info(&format!(
                    "lunet-playtest-in: live fg={}",
                    m.label()
                ));
            }
        }
        "sleep" => {
            if let Some(ms) = parts.get(1).and_then(|s| s.parse::<u64>().ok()) {
                std::thread::sleep(Duration::from_millis(ms.min(30000)));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BTN_A, DPAD_FIRST, Mutex, PAD_SLOT, RingRegion, monotonic_ns, parse_playtest_button,
        reset_gamepad_feed,
    };
    use lunet_guest_launcher::INPUT_RING_NAME;

    #[test]
    fn proot_retry_gets_fresh_handshake_slot_and_button_delivery() {
        use lunet_input_ring::{InputReader, Kind};

        let dir = std::env::temp_dir().join(format!(
            "lunet-pad-retry-{}-{}",
            std::process::id(),
            monotonic_ns()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(INPUT_RING_NAME);
        let gamepad = Mutex::new(None);
        for _ in 0..2 {
            reset_gamepad_feed(&path, &gamepad).expect("new producer");
            let reader =
                InputReader::attach(RingRegion::attach_file(&path).unwrap().into_consumer())
                    .expect("evdevd reads its own handshake");
            let attach = reader.recv().unwrap().unwrap();
            assert_eq!(
                (attach.kind, attach.slot, attach.seq),
                (Kind::Attach, PAD_SLOT, 0)
            );
            assert_eq!(reader.recv().unwrap().unwrap().kind, Kind::State);
            while let Some(frame) = reader.recv().unwrap() {
                assert_eq!(frame.value, 0, "stale controls from previous consumer");
            }
            let mut guard = gamepad.lock().unwrap();
            let pad = guard.as_mut().unwrap();
            assert_eq!(pad.dpad, 0);
            assert_eq!(pad.update_hat(DPAD_FIRST, true), (0, -1));
            assert_eq!(pad.update_hat(DPAD_FIRST + 1, true), (0, 0));
            assert_eq!(pad.update_hat(DPAD_FIRST + 1, false), (0, -1));
            assert_eq!(pad.update_hat(DPAD_FIRST + 3, true), (1, -1));
            assert_eq!(pad.update_hat(DPAD_FIRST + 3, false), (0, -1));
            assert_eq!(pad.dpad, 1);
            assert!(pad.feed.button(PAD_SLOT, BTN_A, true, monotonic_ns()));
            let press = reader.recv().unwrap().unwrap();
            assert_eq!(
                (press.kind, press.code, press.value),
                (Kind::Button, BTN_A, 1)
            );
        }
        drop(gamepad);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn playtest_button_aliases_parse_consistently() {
        assert_eq!(parse_playtest_button("a"), Some(0));
        assert_eq!(parse_playtest_button("SOUTH"), Some(0));
        assert_eq!(parse_playtest_button("b"), Some(1));
        assert_eq!(parse_playtest_button("x"), Some(2));
        assert_eq!(parse_playtest_button("y"), Some(3));
        assert_eq!(parse_playtest_button("lb"), Some(4));
        assert_eq!(parse_playtest_button("r1"), Some(5));
        assert_eq!(parse_playtest_button("start"), Some(7));
        assert_eq!(parse_playtest_button("up"), Some(DPAD_FIRST));
        assert_eq!(parse_playtest_button("dpad_right"), Some(DPAD_FIRST + 3));
        assert_eq!(parse_playtest_button("unknown_btn"), None);
    }
    // steam_present_usable / steam_present_watch_tick / steam_note_present / the marker writer:
    // tested on the host in lunet-pc-runtime session.rs (steam_present_* tests).
}
