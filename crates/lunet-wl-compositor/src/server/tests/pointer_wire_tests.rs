use super::{Harness, has, request, u32_at};
use crate::guest_output::PointerMotion::{Absolute, Relative};

#[test]
fn direct_contact_repositions_a_locked_client_before_press_without_replaying_the_jump() {
    let mut h = Harness::new("pointer-contact");
    h.server.set_guest_output_override(Some((960, 600)));
    h.server.set_output_size(2608, 1200);
    let compositor = h.bind("wl_compositor", 4);
    let wm = h.bind("xdg_wm_base", 2);
    let seat = h.bind("wl_seat", 5);
    let constraints = h.bind("zwp_pointer_constraints_v1", 1);
    let manager = h.bind("zwp_relative_pointer_manager_v1", 1);
    let pointer = h.client.new_id();
    h.client.send(&request(seat, 0, &[pointer]));
    let relative = h.client.new_id();
    h.client.send(&request(manager, 1, &[relative, pointer]));
    let surface = h.client.new_id();
    h.client.send(&request(compositor, 0, &[surface]));
    let xdg = h.client.new_id();
    h.client.send(&request(wm, 2, &[xdg, surface]));
    let toplevel = h.client.new_id();
    h.client.send(&request(xdg, 1, &[toplevel]));
    h.client.send(&request(surface, 6, &[]));
    h.roundtrip();

    h.server.inject_pointer_motion(2182.0, 184.0, Absolute);
    let initial = h.roundtrip();
    let enter = initial.iter().find(|e| e.0 == pointer && e.1 == 0).unwrap();
    assert!(!has(&initial, relative, 0));
    // A self-drawn cursor: set_cursor(NULL), then lock_pointer(PERSISTENT).
    h.client.send(&request(pointer, 0, &[u32_at(&enter.2, 0), 0, 0, 0]));
    let lock = h.client.new_id();
    h.client.send(&request(constraints, 1, &[lock, surface, pointer, 0, 2]));
    h.roundtrip();
    assert!(h.server.state().cursor_hidden());

    h.server.inject_pointer_motion(1304.0, 600.0, Absolute);
    h.server.inject_pointer_button(0x110, true);
    let events = h.roundtrip();
    let index = |op| events.iter().position(|e| e.0 == pointer && e.1 == op).unwrap();
    assert!(index(1) < index(0) && index(0) < index(3)); // leave, enter, button
    let coords = &events[index(0)].2;
    assert_eq!((u32_at(coords, 2), u32_at(coords, 3)), (480 * 256, 300 * 256));
    assert!(!has(&events, relative, 0));
    assert!(h.server.state().cursor_hidden());

    // Drag motion and a subsequent stick move stay continuous.
    h.server.inject_pointer_motion(1324.0, 600.0, Absolute);
    h.server.inject_pointer_button(0x110, false);
    let drag = h.roundtrip();
    assert!(!has(&drag, pointer, 1));
    let delta = drag.iter().find(|e| e.0 == relative && e.1 == 0).unwrap();
    assert_eq!(u32_at(&delta.2, 2), 10 * 256);
    h.server.inject_pointer_motion(1344.0, 600.0, Relative);
    let stick = h.roundtrip();
    assert!(!has(&stick, pointer, 1) && has(&stick, relative, 0));

    h.client.send(&request(lock, 0, &[]));
    let cursor = h.client.new_id();
    h.client.send(&request(compositor, 0, &[cursor]));
    h.client.send(&request(pointer, 0, &[u32_at(coords, 0), cursor, 0, 0]));
    h.roundtrip();
    assert!(!h.server.state().cursor_hidden());
    h.server.inject_pointer_motion(1304.0, 600.0, Absolute);
    let ordinary = h.roundtrip();
    assert!(!has(&ordinary, pointer, 1) && has(&ordinary, pointer, 2));
}
