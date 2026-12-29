use super::*;

fn mapped_motion(axis: i32, value: f32) -> Vec<PadEvent> {
    motion_events(axis, value).into_iter().collect()
}

#[test]
fn face_shoulder_and_dpad_keys_map_to_guest_buttons() {
    assert_eq!(
        key_event(96, true),
        Some(PadEvent::Button {
            index: pad::A,
            pressed: true
        })
    );
    assert_eq!(
        key_event(100, false),
        Some(PadEvent::Button {
            index: pad::Y,
            pressed: false
        })
    );
    assert_eq!(
        key_event(103, true),
        Some(PadEvent::Button {
            index: pad::TR,
            pressed: true
        })
    );
    assert_eq!(
        key_event(108, true),
        Some(PadEvent::Button {
            index: pad::START,
            pressed: true
        })
    );
    assert_eq!(
        key_event(21, true),
        Some(PadEvent::Button {
            index: pad::DPAD_LEFT,
            pressed: true
        })
    );
}

#[test]
fn digital_triggers_drive_trigger_axes() {
    assert_eq!(
        key_event(104, true),
        Some(PadEvent::Axis {
            index: pad::AXIS_LT,
            value: 32_767
        })
    );
    assert_eq!(
        key_event(105, false),
        Some(PadEvent::Axis {
            index: pad::AXIS_RT,
            value: 0
        })
    );
}

#[test]
fn non_pad_keys_are_left_to_the_activity() {
    assert_eq!(key_event(4, true), None); // BACK
    assert_eq!(key_event(29, true), None); // A on a keyboard
    assert_eq!(key_event(110, true), None); // MODE opens the menu
}

#[test]
fn sticks_flip_y_to_guest_up() {
    assert_eq!(
        mapped_motion(0, 1.0),
        vec![PadEvent::Axis {
            index: pad::AXIS_LX,
            value: 32_767
        }]
    );
    assert_eq!(
        mapped_motion(1, 1.0),
        vec![PadEvent::Axis {
            index: pad::AXIS_LY,
            value: -32_767
        }]
    );
    assert_eq!(
        mapped_motion(14, -0.5),
        vec![PadEvent::Axis {
            index: pad::AXIS_RY,
            value: 16_384
        }]
    );
    assert_eq!(
        mapped_motion(11, 2.0),
        vec![PadEvent::Axis {
            index: pad::AXIS_RX,
            value: 32_767
        }]
    );
    assert_eq!(
        mapped_motion(0, f32::NAN),
        vec![PadEvent::Axis {
            index: pad::AXIS_LX,
            value: 0
        }]
    );
}

#[test]
fn triggers_are_one_sided() {
    assert_eq!(
        mapped_motion(17, 1.0),
        vec![PadEvent::Axis {
            index: pad::AXIS_LT,
            value: 32_767
        }]
    );
    assert_eq!(
        mapped_motion(22, -1.0),
        vec![PadEvent::Axis {
            index: pad::AXIS_RT,
            value: 0
        }]
    );
}

#[test]
fn hat_becomes_dpad_buttons_and_releases_on_center() {
    assert_eq!(
        mapped_motion(15, -1.0),
        vec![
            PadEvent::Button {
                index: pad::DPAD_LEFT,
                pressed: true
            },
            PadEvent::Button {
                index: pad::DPAD_RIGHT,
                pressed: false
            },
        ]
    );
    assert_eq!(
        mapped_motion(16, 0.0),
        vec![
            PadEvent::Button {
                index: pad::DPAD_UP,
                pressed: false
            },
            PadEvent::Button {
                index: pad::DPAD_DOWN,
                pressed: false
            },
        ]
    );
    assert!(mapped_motion(99, 1.0).is_empty());
}

#[test]
fn suspend_clock_excludes_time_without_surface() {
    let mut clock = SuspendClock::default();
    assert_eq!(clock.tick(100, true), 100);
    assert_eq!(clock.tick(200, false), 200);
    assert_eq!(
        clock.tick(5_000, false),
        200,
        "detached time must not advance the session"
    );
    // Reattach is observed at 5_100: the whole 200..5_100 span was without a Surface.
    assert_eq!(clock.tick(5_100, true), 200);
    assert_eq!(clock.tick(5_200, true), 300);
}

#[test]
fn replacing_a_surface_preserves_startup_time_and_restarts_the_redraw_budget() {
    use lunet_pc_runtime::present_watchdog_policy::LocalSessionClass;
    use lunet_pc_runtime::session::{FailureKind, SessionEvent};

    let mut clock = SuspendClock::default();
    let mut watch = LocalSessionClass::Vkcube.stall_watchdog().unwrap();
    let mut observe = |wall_ms, surface: Option<u64>, shown| {
        let now = clock.tick(wall_ms, surface.is_some());
        (now, watch.observe_surface(now, surface, shown))
    };
    assert_eq!(observe(100, Some(1), true), (100, None));
    assert_eq!(observe(5_000, None, false), (5_000, None));
    assert_eq!(observe(80_000, Some(2), false), (5_000, None));
    assert_eq!(observe(84_999, Some(2), false), (9_999, None));
    assert_eq!(
        observe(85_000, Some(2), false),
        (
            10_000,
            Some(SessionEvent::FallbackToStream(
                FailureKind::PresentationLost
            ))
        )
    );
}

#[test]
fn stick_axis_pair_maps_left_and_right_sticks_with_inverted_y() {
    assert_eq!(
        stick_axis_pair(0, 0.5, 1, -1.0),
        Some(((pad::AXIS_LX, 16_384), (pad::AXIS_LY, 32_767)))
    );
    assert_eq!(
        stick_axis_pair(11, -1.0, 14, 1.0),
        Some(((pad::AXIS_RX, -32_767), (pad::AXIS_RY, -32_767)))
    );
    assert_eq!(
        stick_axis_pair(0, f32::NAN, 1, 2.0),
        Some(((pad::AXIS_LX, 0), (pad::AXIS_LY, -32_767)))
    );
    assert_eq!(stick_axis_pair(17, 1.0, 18, 1.0), None);
}
