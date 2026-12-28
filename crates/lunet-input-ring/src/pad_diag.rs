//! Opt-in gamepad path diagnostics shared by the Android producer and `lunet-evdevd`.
//!
//! Default off. When `LUNET_PAD_DIAG` is `1`/`true`, lines start with `lunet-pad-diag` and
//! never include text, account names, or screen contents. Receiving a ring frame is not the
//! same as Steam consuming an evdev event.

use std::collections::HashMap;
use std::ffi::OsStr;

use crate::{Frame, Kind};

/// Same prefix the Android producer already prints.
pub const PREFIX: &str = "lunet-pad-diag";
/// Analog-stick / trigger magnitude that may be logged; hats are never gated by this.
pub const AXIS_ABS_THRESHOLD: i32 = 8000;
/// Minimum spacing between analog axis log lines for one `(slot, code)`.
pub const AXIS_MIN_INTERVAL_NS: u64 = 100_000_000;

pub fn enabled_from_env(var: Option<&OsStr>) -> bool {
    match var.and_then(|value| value.to_str()) {
        Some("1") => true,
        Some(value) if value.eq_ignore_ascii_case("true") => true,
        _ => false,
    }
}

pub fn guest_env_pair(var: Option<&OsStr>) -> Option<(String, String)> {
    enabled_from_env(var).then(|| ("LUNET_PAD_DIAG".to_owned(), "1".to_owned()))
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Attach => "attach",
        Kind::Detach => "detach",
        Kind::Button => "button",
        Kind::Axis => "axis",
        Kind::Hat => "hat",
        Kind::State => "state",
    }
}

fn evdev_type_for(kind: Kind) -> Option<u16> {
    match kind {
        Kind::Button => Some(crate::evdev_model::EV_KEY),
        Kind::Axis | Kind::Hat => Some(crate::evdev_model::EV_ABS),
        Kind::Attach | Kind::Detach | Kind::State => None,
    }
}

/// Rate-limited listener used by `lunet-evdevd`. Disabled instances never format a line.
#[derive(Debug, Default)]
pub struct Listener {
    enabled: bool,
    recv_n: u64,
    disp_n: u64,
    last_axis_recv_ns: HashMap<(u8, u16), u64>,
    last_axis_disp_ns: HashMap<(u8, u16), u64>,
}

impl Listener {
    pub fn from_env() -> Self {
        Self::from_var(std::env::var_os("LUNET_PAD_DIAG").as_deref())
    }

    pub fn from_var(var: Option<&OsStr>) -> Self {
        Self {
            enabled: enabled_from_env(var),
            ..Self::default()
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn ready_line(&self) -> Option<String> {
        self.enabled
            .then(|| format!("{PREFIX} stage=evdevd-ready enabled=1 (no text recorded)"))
    }

    pub fn note_recv(&mut self, frame: &Frame) -> Option<String> {
        if !self.enabled || matches!(frame.kind, Kind::State) {
            return None;
        }
        if frame.kind == Kind::Axis
            && !Self::allow_axis_on(
                &mut self.last_axis_recv_ns,
                frame.slot,
                frame.code,
                frame.value,
                frame.time_ns,
            )
        {
            return None;
        }
        self.recv_n = self.recv_n.saturating_add(1);
        let type_field = match evdev_type_for(frame.kind) {
            Some(ty) => format!(" evdev_type={ty}"),
            None => String::new(),
        };
        Some(format!(
            "{PREFIX} stage=ring-recv slot={} seq={} ring_n={} kind={}{type_field} evdev_code={} evdev_value={} time_ns={} (no text recorded)",
            frame.slot,
            frame.seq,
            self.recv_n,
            kind_name(frame.kind),
            frame.code,
            frame.value,
            frame.time_ns
        ))
    }

    pub fn note_dispatch(
        &mut self,
        slot: u8,
        seq: u32,
        evdev_type: u16,
        evdev_code: u16,
        evdev_value: i32,
        time_ns: u64,
        clients: usize,
    ) -> Option<String> {
        if !self.enabled {
            return None;
        }
        if evdev_type == crate::evdev_model::EV_SYN && evdev_code == crate::evdev_model::SYN_REPORT
        {
            return None;
        }
        if evdev_type == crate::evdev_model::EV_ABS
            && evdev_code != crate::evdev_model::ABS_HAT0X
            && evdev_code != crate::evdev_model::ABS_HAT0Y
            && !Self::allow_axis_on(
                &mut self.last_axis_disp_ns,
                slot,
                evdev_code,
                evdev_value,
                time_ns,
            )
        {
            return None;
        }
        self.disp_n = self.disp_n.saturating_add(1);
        Some(format!(
            "{PREFIX} stage=evdev-dispatch slot={slot} seq={seq} disp_n={} clients={clients} evdev_type={evdev_type} evdev_code={evdev_code} evdev_value={evdev_value} time_ns={time_ns} (no text recorded)",
            self.disp_n
        ))
    }

    fn allow_axis_on(
        store: &mut HashMap<(u8, u16), u64>,
        slot: u8,
        code: u16,
        value: i32,
        time_ns: u64,
    ) -> bool {
        if value.abs() < AXIS_ABS_THRESHOLD && value != 0 {
            return false;
        }
        let key = (slot, code);
        if let Some(&prev) = store.get(&key)
            && time_ns.saturating_sub(prev) < AXIS_MIN_INTERVAL_NS
        {
            return false;
        }
        store.insert(key, time_ns);
        true
    }
}

#[cfg(test)]
#[path = "pad_diag_tests.rs"]
mod tests;
