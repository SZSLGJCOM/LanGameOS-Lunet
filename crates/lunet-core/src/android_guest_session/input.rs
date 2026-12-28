use super::{GuestKind, Shared, XimHostGate, monotonic_ns, with_shared, with_shared_ret};
use crate::guest_text::{DeliveryStep, keys::GameTextKeys};
use jni::sys::jlong;
use lunet_wl_compositor::guest_output::PointerMotion;
use lunet_wl_compositor::server::Server;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub(super) enum GuestInput {
    Key {
        evdev: u32,
        pressed: bool,
    },
    Text(Vec<DeliveryStep>),
    FormInput(bool),
    Detach,
    PointerPosition {
        x: f64,
        y: f64,
        motion: PointerMotion,
    },
    PointerButton {
        button: u32,
        pressed: bool,
    },
    PointerAxis {
        steps_x: i32,
        steps_y: i32,
    },
}

pub(crate) fn pointer_move(handle: jlong, dx: i32, dy: i32) -> i64 {
    with_shared_ret(handle, crate::guest_pointer::SEAT_NONE, |s| {
        s.enqueue_pointer(PointerMotion::Relative, f64::from(dx), f64::from(dy))
    })
}

pub(crate) fn pointer_move_absolute(handle: jlong, x: i32, y: i32) -> i64 {
    with_shared_ret(handle, crate::guest_pointer::SEAT_NONE, |s| {
        s.enqueue_pointer(PointerMotion::Absolute, f64::from(x), f64::from(y))
    })
}

/// `scrollPointer` convention: wheel detents, positive y scrolls down, positive x scrolls right.
pub(crate) fn pointer_axis(handle: jlong, steps_x: i32, steps_y: i32) {
    with_shared(handle, |s| {
        s.push_input(GuestInput::PointerAxis { steps_x, steps_y });
    });
}

/// `mouseButton` convention: button 0 left / 1 right; state 0 press, 1 release, 2 click.
pub(crate) fn pointer_button(handle: jlong, button: i32, state: i32) {
    const BTN_LEFT: u32 = 0x110;
    const BTN_RIGHT: u32 = 0x111;
    let code = match button {
        0 => BTN_LEFT,
        1 => BTN_RIGHT,
        _ => return,
    };
    let edges: &[bool] = match state {
        0 => &[true],
        1 => &[false],
        2 => &[true, false],
        _ => return,
    };
    with_shared(handle, |s| {
        for &pressed in edges {
            s.push_input(GuestInput::PointerButton {
                button: code,
                pressed,
            });
        }
    });
}

/// Keyboard from `NativeBridge.keyboardKey`: set-1 scan codes, extended keys mapped to evdev.
pub(crate) fn key(handle: jlong, scan_code: u16, extended: bool, pressed: bool) {
    if let Some(evdev) = scan_to_evdev(scan_code, extended) {
        with_shared(handle, |s| {
            s.push_input(GuestInput::Key { evdev, pressed });
        });
    }
}

/// A mode change must not overtake edits already waiting for the compositor.
pub(crate) fn set_form_input(handle: jlong, enabled: bool) {
    with_shared(handle, |s| {
        s.push_input(GuestInput::FormInput(enabled));
    });
}

fn text_edge_log(line: &str) {
    #[cfg(target_os = "android")]
    lunet_wl_compositor::android::log::info(line);
    #[cfg(not(target_os = "android"))]
    let _ = line;
}

fn enqueue_text_actions(
    shared: &Shared,
    actions: Vec<crate::guest_text::GuestTextAction>,
) -> Result<(), String> {
    // Keep keymap allocation and enqueue ordered. A click between two commits is a
    // field boundary, even when all three arrive before the next compositor tick.
    let mut table = shared
        .unicode_slots
        .lock()
        .map_err(|_| "guest keymap unavailable")?;
    let plan = crate::guest_text::plan_delivery_with_slots(&actions, &mut table);
    if plan.rejected {
        let assigned = table.assigned();
        let message = format!(
            "guest text rejected capacity cap={} assigned={} unsent_scalars={}",
            crate::guest_text::UNICODE_SLOT_COUNT,
            assigned,
            plan.unsent_unicode
        );
        text_edge_log(&format!(
            "lunet-text-edge stage=capacity-reject cap={} assigned={} unsent_scalars={} (no text recorded)",
            crate::guest_text::UNICODE_SLOT_COUNT,
            assigned,
            plan.unsent_unicode
        ));
        return Err(message);
    }
    if !plan.steps.is_empty() && !shared.push_input(GuestInput::Text(plan.steps)) {
        return Err("guest keyboard unavailable".into());
    }
    Ok(())
}

pub(crate) fn set_preedit(handle: jlong, text: String) -> Result<(), String> {
    with_shared_ret(handle, Err("no-handle".into()), |s| {
        let flushed = s
            .text
            .lock()
            .ok()
            .and_then(|mut engine| engine.set_preedit_accepted(&text));
        if let Some(accepted) = flushed {
            deliver_accepted_text(s, accepted)?;
        }
        if s.xim_control.is_some() {
            let error = "xim unsupported preedit".to_string();
            s.set_status(error.clone());
            return Err(error);
        }
        let chars = crate::guest_text::scalar_count(&text);
        s.set_status(format!("guest text preedit chars={chars}"));
        Ok(())
    })
}

pub(crate) fn commit_text(handle: jlong, text: String) -> Result<(), String> {
    let chars = crate::guest_text::scalar_count(&text);
    with_shared_ret(handle, Err("no-handle".into()), |s| {
        if let Some(gate) = &s.xim_control {
            let accepted = s
                .text
                .lock()
                .ok()
                .and_then(|mut engine| engine.commit_accepted(&text));
            let Some(accepted) = accepted else {
                s.set_status("guest text commit echo-suppressed");
                return Ok(());
            };
            return queue_xim_commit_text(s, gate, accepted);
        }
        let actions = s
            .text
            .lock()
            .map(|mut engine| engine.commit(&text))
            .unwrap_or_default();
        let action_count = actions.len();
        match enqueue_text_actions(s, actions) {
            Ok(()) => {
                s.set_status(format!(
                    "guest text commit chars={chars} actions={action_count} unsent_scalars=0"
                ));
                Ok(())
            }
            Err(error) => {
                s.set_status(error.clone());
                Err(error)
            }
        }
    })
}

pub(crate) fn finish_composing(handle: jlong) -> Result<(), String> {
    with_shared_ret(handle, Ok(()), |s| {
        let accepted = s
            .text
            .lock()
            .ok()
            .and_then(|mut engine| engine.finish_accepted());
        match accepted {
            None => s.set_status("guest text finish actions=0 unsent_scalars=0"),
            Some(text) => {
                if let Err(error) = deliver_accepted_text(s, text) {
                    s.set_status(error.clone());
                    return Err(error);
                }
                s.set_status("guest text finish actions=1 unsent_scalars=0");
            }
        }
        Ok(())
    })
}

// A cursor move or deletion expands into two keyboard events per character.
fn edit_text(
    handle: jlong,
    count: u32,
    edit: impl FnOnce(
        &mut crate::guest_text::GuestTextEngine,
    ) -> Vec<crate::guest_text::GuestTextAction>,
) -> Result<(), String> {
    if count > 4096 {
        return Err("guest edit too large".into());
    }
    with_shared_ret(handle, Err("no-handle".into()), |s| {
        if s.xim_control.is_some() {
            return Err("xim unsupported surrounding edit".into());
        }
        let actions = {
            let mut engine = s.text.lock().map_err(|_| "guest keyboard unavailable")?;
            edit(&mut engine)
        };
        enqueue_text_actions(s, actions)
    })
}

pub(crate) fn delete_surrounding(handle: jlong, before: u32, after: u32) -> Result<(), String> {
    edit_text(handle, before.saturating_add(after), |engine| {
        engine.delete(before, after)
    })
}

pub(crate) fn move_text_cursor(handle: jlong, steps: i32) -> Result<(), String> {
    edit_text(handle, steps.unsigned_abs(), |engine| {
        engine.move_cursor(steps)
    })
}

pub(crate) fn begin_text_batch(handle: jlong) {
    with_shared(handle, |s| {
        if let Ok(mut engine) = s.text.lock() {
            engine.begin_batch();
        }
    });
}

pub(crate) fn end_text_batch(handle: jlong) -> Result<(), String> {
    with_shared_ret(handle, Err("no-handle".into()), |s| {
        let accepted = s
            .text
            .lock()
            .map_err(|_| "guest keyboard unavailable")?
            .end_batch_accepted();
        match accepted {
            Some(text) => deliver_accepted_text(s, text),
            None => Ok(()),
        }
    })
}

pub(crate) fn editor_enter(handle: jlong) -> Result<(), String> {
    with_shared_ret(handle, Err("no-handle".into()), |s| {
        let actions = if s.xim_control.is_some() {
            // The echo fixture delivers its accepted text exclusively through XIM.
            vec![crate::guest_text::GuestTextAction::Enter]
        } else {
            s.text
                .lock()
                .map_err(|_| "guest keyboard unavailable")?
                .enter()
        };
        enqueue_text_actions(s, actions)?;
        s.set_status("guest text enter");
        Ok(())
    })
}

fn pulse_key(server: &mut lunet_wl_compositor::server::Server, evdev: u32) {
    server.inject_key(evdev, true);
    server.inject_key(evdev, false);
}

fn publish_keymap_expect(generation: u64) {
    if let Some(path) = std::env::var_os("LUNET_XKB_EXPECT_PATH") {
        let _ = std::fs::write(path, format!("{generation}\n"));
    }
}

fn keymap_generation_acked(generation: u64) -> bool {
    let Some(path) = std::env::var_os("LUNET_XKB_ACK_PATH") else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    text.trim().parse::<u64>() == Ok(generation)
}

fn pulse_stroke(server: &mut lunet_wl_compositor::server::Server, evdev: u32, shift: bool) {
    if shift {
        server.inject_key(crate::guest_text::KEY_LEFTSHIFT, true);
    }
    pulse_key(server, evdev);
    if shift {
        server.inject_key(crate::guest_text::KEY_LEFTSHIFT, false);
    }
}

fn test_keymap_ack_enabled() -> bool {
    std::env::var_os("LUNET_XKB_ACK_PATH").is_some()
}

fn release_modifiers(server: &mut lunet_wl_compositor::server::Server) {
    for evdev in [
        crate::guest_text::KEY_LEFTSHIFT,
        54,  // KEY_RIGHTSHIFT
        29,  // KEY_LEFTCTRL
        97,  // KEY_RIGHTCTRL
        56,  // KEY_LEFTALT
        100, // KEY_RIGHTALT
    ] {
        server.inject_key(evdev, false);
    }
}

/// Owned by the compositor thread. Each return crosses a real Wayland flush before
/// the next advance, including when a keymap change follows a key release.
#[derive(Default)]
pub(super) struct InputDelivery {
    pending: VecDeque<GuestInput>,
    pad_resync: bool,
    steps: VecDeque<DeliveryStep>,
    game: Option<GameTextKeys>,
    steam: bool,
    batch_generation: u64,
}

impl InputDelivery {
    pub(super) fn new(kind: &GuestKind) -> Self {
        let game = matches!(
            kind,
            GuestKind::Steam { .. } | GuestKind::WineApp(_) | GuestKind::LinuxApp(_)
        )
        .then(GameTextKeys::default);
        Self {
            game,
            steam: matches!(kind, GuestKind::Steam { .. }),
            ..Self::default()
        }
    }

    /// Returns whether the next dispatch should check for a keyboard focus change.
    pub(super) fn dispatch(
        &mut self,
        server: &mut Server,
        shared: &Shared,
        focus_changed: bool,
    ) -> bool {
        if focus_changed {
            self.cancel_before(server, self.pending.len());
        }
        if let Ok(mut queue) = shared.input.lock()
            && !queue.is_empty()
        {
            if self.pending.is_empty() {
                std::mem::swap(&mut self.pending, &mut *queue);
            } else {
                self.pending.append(&mut queue);
            }
        }
        // Detach is cancellation, even when a keymap flush is blocking the queue.
        if let Some(end) = self.pending.iter().rposition(|i| matches!(i, GuestInput::Detach)) {
            self.cancel_before(server, end);
        }
        let mut sent_form_keys = false;
        loop {
            let form = self.game.as_ref().is_some_and(GameTextKeys::form);
            // A subsequent click or raw key may switch fields. Finish the preceding
            // edit first. Keep later input queued across any required Wayland flush.
            if sent_form_keys && matches!(self.steps.front(), Some(DeliveryStep::InstallKeymap { .. })) {
                break;
            }
            if form && !self.steps.is_empty() && !matches!(self.pending.front(), Some(GuestInput::Text(_))) {
                self.advance(server, shared);
                if !self.steps.is_empty() {
                    break;
                }
                sent_form_keys = true;
            }
            let Some(input) = self.pending.pop_front() else {
                if !form {
                    self.advance(server, shared);
                }
                break;
            };
            match input {
                GuestInput::Key { evdev, pressed } => {
                    sent_form_keys |= form;
                    if let Some(keys) = &mut self.game {
                        keys.raw_key(evdev, pressed, |code, down| server.inject_key(code, down));
                    } else {
                        server.inject_key(evdev, pressed);
                    }
                }
                GuestInput::Text(steps) => self.steps.extend(steps),
                GuestInput::FormInput(enabled) => {
                    if self.steam && let Some(keys) = &mut self.game {
                        keys.set_form(enabled, |code, down| server.inject_key(code, down));
                    }
                }
                GuestInput::Detach => self.cancel_game_text(server),
                GuestInput::PointerPosition { x, y, motion } => {
                    server.inject_pointer_motion(x, y, motion);
                }
                GuestInput::PointerButton { button, pressed } => {
                    if pressed {
                        self.cancel_game_text(server);
                    }
                    server.inject_pointer_button(button, pressed)
                }
                GuestInput::PointerAxis { steps_x, steps_y } => {
                    server.inject_pointer_axis(steps_x, steps_y)
                }
            }
        }

        self.pad_resync = shared.gamepad.lock().is_ok_and(|mut pad| {
            pad.as_mut()
                .is_some_and(|pad| !pad.feed.flush(monotonic_ns()))
        });

        self.game
            .as_ref()
            .is_some_and(|keys| keys.holding() || !self.steps.is_empty())
    }

    /// Only unfinished text sequences or a full gamepad ring need a short retry.
    pub(super) fn needs_tick(&self) -> bool {
        self.pad_resync
            || !self.pending.is_empty()
            || !self.steps.is_empty()
            || self.game.as_ref().is_some_and(GameTextKeys::holding)
    }

    fn cancel_before(&mut self, server: &mut Server, end: usize) {
        if self.game.is_some() {
            self.cancel_game_text(server);
            for input in self.pending.iter_mut().take(end) {
                if let GuestInput::Text(steps) = input {
                    steps.retain(|step| !matches!(step, DeliveryStep::PulseEvdev { .. }));
                }
            }
        }
    }

    fn cancel_game_text(&mut self, server: &mut Server) {
        if let Some(keys) = &mut self.game {
            keys.cancel(&mut self.steps, |code, down| server.inject_key(code, down));
        }
    }

    fn advance(&mut self, server: &mut Server, shared: &Shared) {
        let mut released_mods = false;
        loop {
            if let Some(keys) = &mut self.game
                && !keys.advance(Instant::now(), &mut self.steps, |code, down| {
                    server.inject_key(code, down)
                })
            {
                return;
            }
            let Some(step) = self.steps.pop_front() else {
                return;
            };
            match step {
                DeliveryStep::InstallKeymap { text, generation } => {
                    publish_keymap_expect(generation);
                    self.batch_generation = generation;
                    let bytes = text.len();
                    if server.set_keyboard_keymap(text).is_ok() {
                        shared.set_status("guest text keymap installed".to_owned());
                        text_edge_log(&format!(
                            "lunet-text-edge stage=keymap-install batchgen={generation} bytes={bytes} (no text recorded)"
                        ));
                    } else {
                        text_edge_log(&format!(
                            "lunet-text-edge stage=keymap-install-fail batchgen={generation} bytes={bytes} (no text recorded)"
                        ));
                    }
                    return;
                }
                DeliveryStep::FlushBarrier => {
                    text_edge_log(&format!(
                        "lunet-text-edge stage=flush-barrier batchgen={} (no text recorded)",
                        self.batch_generation
                    ));
                    return;
                }
                DeliveryStep::WaitKeymap { generation } => {
                    if test_keymap_ack_enabled() && !keymap_generation_acked(generation) {
                        self.steps.push_front(step);
                        return;
                    }
                }
                DeliveryStep::PulseEvdev { evdev, shift } => {
                    // Desktop and echo clients retain their event-driven delivery.
                    let unicode_slot = (232..=247).contains(&evdev);
                    if unicode_slot && !released_mods {
                        release_modifiers(server);
                        released_mods = true;
                    }
                    pulse_stroke(server, evdev, shift && !unicode_slot);
                    if matches!(
                        self.steps.front(),
                        Some(DeliveryStep::InstallKeymap { .. } | DeliveryStep::FlushBarrier)
                    ) {
                        return;
                    }
                }
            }
        }
    }
}

/// Set-1 scan codes equal evdev key codes for the non-extended block; extended (E0) keys differ.
fn scan_to_evdev(scan: u16, extended: bool) -> Option<u32> {
    if !extended {
        return (1..=0x58).contains(&scan).then_some(u32::from(scan));
    }
    Some(match scan {
        0x1C => 96,  // KP Enter
        0x1D => 97,  // Right Ctrl
        0x35 => 98,  // KP /
        0x38 => 100, // Right Alt
        0x47 => 102, // Home
        0x48 => 103, // Up
        0x49 => 104, // Page Up
        0x4B => 105, // Left
        0x4D => 106, // Right
        0x4F => 107, // End
        0x50 => 108, // Down
        0x51 => 109, // Page Down
        0x52 => 110, // Insert
        0x53 => 111, // Delete
        0x5B => 125, // Left Meta
        0x5C => 126, // Right Meta
        0x5D => 127, // Menu
        _ => return None,
    })
}

fn xim_ready_matches(runtime: &std::path::Path, session: u64, generation: u64) -> bool {
    lunet_xim_bridge::xim_ready_matches(runtime, session, generation)
}

fn write_xim_host_status(runtime: &std::path::Path, status: &str, reason: &str) {
    lunet_xim_bridge::write_xim_host_status(runtime, status, reason);
}

fn deliver_accepted_text(shared: &Arc<Shared>, text: String) -> Result<(), String> {
    if let Some(gate) = &shared.xim_control {
        return queue_xim_commit_text(shared, gate, text);
    }
    let actions = crate::guest_text::GuestTextEngine::actions_from_accepted_text(&text);
    enqueue_text_actions(shared, actions)
}

fn queue_xim_commit_text(
    shared: &Arc<Shared>,
    gate: &XimHostGate,
    text: String,
) -> Result<(), String> {
    if shared.stop.load(Ordering::Acquire) {
        let error = "xim cancelled".to_string();
        shared.set_status(error.clone());
        write_xim_host_status(&gate.runtime_dir, "rejected", "xim cancelled");
        return Err(error);
    }
    if !xim_ready_matches(&gate.runtime_dir, gate.session, gate.generation) {
        let error = "xim not-ready".to_string();
        shared.set_status(error.clone());
        write_xim_host_status(&gate.runtime_dir, "rejected", "xim not-ready");
        return Err(error);
    }
    let chars = crate::guest_text::scalar_count(&text);
    let bytes = text.len();
    let mut queue = gate.commits.lock().map_err(|_| "xim busy")?;
    let start = queue.enqueue(text).inspect_err(|error| {
        shared.set_status(*error);
        write_xim_host_status(&gate.runtime_dir, "busy", "commit-busy");
    })?;
    shared.set_status("xim busy");
    write_xim_host_status(&gate.runtime_dir, "busy", "commit-queued");
    if start {
        let worker = Arc::clone(shared);
        if let Err(err) = std::thread::Builder::new()
            .name("lunet-xim-commit".into())
            .spawn(move || pump_xim_commits(worker))
        {
            queue.cancel();
            let error = format!("xim commit worker: {err}");
            shared.set_status(error.clone());
            write_xim_host_status(&gate.runtime_dir, "rejected", "worker-unavailable");
            return Err(error);
        }
    }
    text_edge_log(&format!(
        "lunet-xim host-commit queued=1 utf8_len={bytes} scalars={chars}"
    ));
    Ok(())
}

fn pump_xim_commits(shared: Arc<Shared>) {
    let Some(gate) = &shared.xim_control else {
        return;
    };
    loop {
        let Some(text) = gate.commits.lock().unwrap().take_next() else {
            break;
        };
        let _mailbox = gate.mailbox.lock().unwrap();
        if shared.stop.load(Ordering::Acquire) {
            gate.commits.lock().unwrap().cancel();
            write_xim_host_status(&gate.runtime_dir, "rejected", "xim cancelled");
            break;
        }
        if !xim_ready_matches(&gate.runtime_dir, gate.session, gate.generation) {
            shared.set_status("xim not-ready");
            write_xim_host_status(&gate.runtime_dir, "rejected", "xim not-ready");
            continue;
        }
        let request = lunet_xim_bridge::ControlRequest {
            op: lunet_xim_bridge::ControlOp::Commit,
            session: gate.session,
            generation: gate.generation,
            text,
        };
        match lunet_xim_bridge::exchange(
            &gate.runtime_dir,
            &request,
            std::time::Duration::from_secs(2),
        ) {
            Ok(reply) if reply.is_ok() => {
                shared.set_status(format!(
                    "guest xim commit im={} ic={} utf8_len={} scalars={}",
                    reply.im, reply.ic, reply.utf8_len, reply.scalars
                ));
                write_xim_host_status(&gate.runtime_dir, "ok", "commit");
            }
            Ok(reply) => {
                let error = format!("xim {}", reply.reason_label());
                shared.set_status(error.clone());
                write_xim_host_status(&gate.runtime_dir, "rejected", &error);
            }
            Err(error) => {
                let error = format!("xim control {error:?}");
                shared.set_status(error.clone());
                write_xim_host_status(&gate.runtime_dir, "rejected", &error);
            }
        }
    }
}

pub(super) fn poll_xim_focus(handle: jlong) -> String {
    with_shared_ret(handle, String::new(), |s| {
        let Some(gate) = s.xim_control.as_ref() else {
            return String::new();
        };
        let Ok(text) = std::fs::read_to_string(gate.runtime_dir.join("xim-focus.jsonl")) else {
            return String::new();
        };
        let last = gate.focus_last_seq.load(Ordering::Acquire);
        for line in text.lines() {
            let Some(event) = lunet_xim_bridge::parse_focus_json(line) else {
                continue;
            };
            if !lunet_xim_bridge::focus_event_is_current(
                &event,
                gate.session,
                gate.generation,
                last,
            ) {
                continue;
            }
            gate.focus_last_seq.store(event.seq, Ordering::Release);
            return lunet_xim_bridge::format_focus_line(&event);
        }
        String::new()
    })
}

pub(super) fn unique_xim_identity(handle: u64) -> (u64, u64) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut session = nanos ^ handle.rotate_left(17) ^ 0xA5A5_5A5A_C3C3_3C3C;
    let mut generation =
        nanos.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ handle.wrapping_add(0x1000_0001);
    if session == 0 {
        session = handle | 1;
    }
    if generation == 0 {
        generation = handle.wrapping_add(2).max(2);
    }
    (session, generation)
}

#[cfg(test)]
mod tests {
    use super::super::HANDLE_BASE;
    use super::{commit_text, jlong, scan_to_evdev, unique_xim_identity};

    #[test]
    fn scan_codes_map_to_evdev() {
        assert_eq!(scan_to_evdev(0x1E, false), Some(30)); // A
        assert_eq!(scan_to_evdev(0x48, true), Some(103)); // Up
        assert_eq!(scan_to_evdev(0x00, false), None);
    }

    #[test]
    fn xim_identity_is_not_the_fixed_handle_generation_pair() {
        let (session, generation) = unique_xim_identity(HANDLE_BASE);
        assert_ne!((session, generation), (HANDLE_BASE, 1));
        assert_ne!(session, 0);
        assert_ne!(generation, 0);
        let err = commit_text(HANDLE_BASE as jlong, "fixture".into()).expect_err("no session");
        assert_eq!(err, "no-handle");
    }
}
