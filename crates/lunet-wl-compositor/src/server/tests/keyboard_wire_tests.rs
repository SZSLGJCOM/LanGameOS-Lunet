//! Wayland keymap state and keyboard focus across window changes.

use pretty_assertions::assert_eq;

use super::{Harness, request, u32_at};

const KEY_A: u32 = 30; // evdev KEY_A
const XKB_A: u32 = 38; // evdev + 8

fn us_keymap() -> String {
    r#"xkb_keymap {
xkb_keycodes "evdev+aliases(qwerty)" { include "evdev+aliases(qwerty)" };
xkb_types "complete" { include "complete" };
xkb_compat "complete" { include "complete" };
xkb_symbols "lunet_unicode_slots" {
    include "pc+us+inet(evdev)"
};
};
"#
    .to_owned()
}

#[test]
fn keymap_install_tracks_pressed_xkb_codes_without_duplicate_entries() {
    let mut h = Harness::new("keymap");
    assert!(h.server.pressed_xkb_codes().is_empty());

    h.server
        .set_keyboard_keymap(us_keymap())
        .expect("install keymap");
    assert!(h.server.set_keyboard_keymap("not-a-keymap".into()).is_err());

    h.server.inject_key(KEY_A, true);
    assert_eq!(h.server.pressed_xkb_codes(), vec![XKB_A]);

    h.server.inject_key(KEY_A, true);
    assert_eq!(h.server.pressed_xkb_codes(), vec![XKB_A]);

    h.server.inject_key(KEY_A, false);
    assert!(h.server.pressed_xkb_codes().is_empty());

    h.server.inject_key(KEY_A, true);
    h.server.inject_key(KEY_A, false);
    assert!(h.server.pressed_xkb_codes().is_empty());
}

#[test]
fn new_toplevel_moves_keyboard_focus_and_destroy_restores_prior_toplevel() {
    let mut h = Harness::new("kbd-focus");
    let compositor = h.bind("wl_compositor", 4);
    let wm_base = h.bind("xdg_wm_base", 2);
    let seat = h.bind("wl_seat", 5);
    let kbd = h.client.new_id();
    // wl_seat::get_keyboard (opcode 1)
    h.client.send(&request(seat, 1, &[kbd]));
    h.roundtrip();

    let s1 = h.client.new_id();
    let xs1 = h.client.new_id();
    let t1 = h.client.new_id();
    h.client.send(&request(compositor, 0, &[s1]));
    h.client.send(&request(wm_base, 2, &[xs1, s1]));
    h.client.send(&request(xs1, 1, &[t1]));
    let ev1 = h.roundtrip();
    // wl_keyboard::enter is opcode 1: args[0..4]=serial, args[4..8]=surface
    assert!(
        ev1.iter().any(|e| e.0 == kbd && e.1 == 1 && u32_at(&e.2, 1) == s1),
        "first toplevel did not receive keyboard enter: {ev1:?}"
    );

    // An idle client may wait for input without sending a sync request. Both
    // edges must reach it in this dispatch, with no extra Wayland round trip.
    h.server.dispatch_with_input(|server| {
        server.inject_key(KEY_A, true);
        server.inject_key(KEY_A, false);
    }).expect("deliver input");
    let edges = std::iter::from_fn(|| h.client.next_event())
        .filter(|event| event.0 == kbd && event.1 == 3)
        .map(|event| (u32_at(&event.2, 2), u32_at(&event.2, 3)))
        .collect::<Vec<_>>();
    assert_eq!(edges, [(KEY_A, 1), (KEY_A, 0)]);

    let s2 = h.client.new_id();
    let xs2 = h.client.new_id();
    let t2 = h.client.new_id();
    h.client.send(&request(compositor, 0, &[s2]));
    h.client.send(&request(wm_base, 2, &[xs2, s2]));
    h.client.send(&request(xs2, 1, &[t2]));
    let ev2 = h.roundtrip();
    assert!(
        ev2.iter().any(|e| e.0 == kbd && e.1 == 1 && u32_at(&e.2, 1) == s2),
        "second toplevel did not steal keyboard enter: {ev2:?}"
    );

    // xdg_toplevel::destroy (opcode 0) restores keyboard focus to s1
    h.client.send(&request(t2, 0, &[]));
    let ev3 = h.roundtrip();
    assert!(
        ev3.iter().any(|e| e.0 == kbd && e.1 == 1 && u32_at(&e.2, 1) == s1),
        "destroying second toplevel did not restore keyboard enter to first: {ev3:?}"
    );
}
