use super::{AXIS_ABS_THRESHOLD, Listener, enabled_from_env, guest_env_pair};
use crate::{Frame, Kind};
use std::ffi::OsStr;

fn frame(kind: Kind, seq: u32, code: u16, value: i32, time_ns: u64) -> Frame {
    Frame {
        kind,
        slot: 0,
        syn: true,
        seq,
        time_ns,
        code,
        value,
        arg: 0,
    }
}

#[test]
fn default_and_unknown_values_are_off() {
    assert!(!enabled_from_env(None));
    assert!(!enabled_from_env(Some(OsStr::new("0"))));
    assert!(!enabled_from_env(Some(OsStr::new("false"))));
    assert!(!enabled_from_env(Some(OsStr::new("yes"))));
    assert!(enabled_from_env(Some(OsStr::new("1"))));
    assert!(enabled_from_env(Some(OsStr::new("TRUE"))));
    assert!(guest_env_pair(None).is_none());
    assert_eq!(
        guest_env_pair(Some(OsStr::new("1"))),
        Some(("LUNET_PAD_DIAG".to_owned(), "1".to_owned()))
    );
}

#[test]
fn disabled_listener_emits_nothing() {
    let mut diag = Listener::from_var(None);
    assert!(diag.ready_line().is_none());
    assert!(
        diag.note_recv(&frame(Kind::Button, 1, 0x130, 1, 1_000))
            .is_none()
    );
}

#[test]
fn press_and_release_are_pairable_and_omit_secrets() {
    let mut diag = Listener::from_var(Some(OsStr::new("1")));
    let ready = diag.ready_line().expect("ready");
    assert!(ready.starts_with("lunet-pad-diag stage=evdevd-ready"));
    assert!(ready.contains("(no text recorded)"));
    let down = diag
        .note_recv(&frame(Kind::Button, 4, 0x130, 1, 2_000))
        .expect("down");
    let up = diag
        .note_recv(&frame(Kind::Button, 5, 0x130, 0, 3_000))
        .expect("up");
    assert!(down.contains("stage=ring-recv"));
    assert!(down.contains("evdev_value=1"));
    assert!(down.contains("seq=4"));
    assert!(up.contains("evdev_value=0"));
    assert!(up.contains("seq=5"));
    assert!(!down.contains("account"));
    assert!(!down.contains("password"));
    let dispatch = diag
        .note_dispatch(0, 4, crate::evdev_model::EV_KEY, 0x130, 1, 2_000, 1)
        .expect("dispatch");
    assert!(dispatch.contains("stage=evdev-dispatch"));
    assert!(dispatch.contains("clients=1"));
    assert!(dispatch.contains("evdev_type=1"));
}

#[test]
fn analog_threshold_and_rate_limit_do_not_hide_hat() {
    let mut diag = Listener::from_var(Some(OsStr::new("1")));
    assert!(
        diag.note_recv(&frame(Kind::Axis, 1, 0x00, AXIS_ABS_THRESHOLD - 1, 10_000))
            .is_none()
    );
    let first = diag
        .note_recv(&frame(Kind::Axis, 2, 0x00, 20_000, 20_000))
        .expect("first axis");
    assert!(first.contains("kind=axis"));
    assert!(
        diag.note_recv(&frame(Kind::Axis, 3, 0x00, 21_000, 20_000 + 1_000_000))
            .is_none()
    );
    let hat = diag
        .note_recv(&frame(
            Kind::Hat,
            4,
            crate::evdev_model::ABS_HAT0Y,
            1,
            20_000 + 2_000_000,
        ))
        .expect("hat during axis flood");
    assert!(hat.contains("kind=hat"));
    assert!(hat.contains("evdev_value=1"));
    let later = diag
        .note_recv(&frame(
            Kind::Axis,
            5,
            0x00,
            22_000,
            20_000 + super::AXIS_MIN_INTERVAL_NS,
        ))
        .expect("axis after interval");
    assert!(later.contains("kind=axis"));
}
