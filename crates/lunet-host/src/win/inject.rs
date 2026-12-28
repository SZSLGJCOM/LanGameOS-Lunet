//! Injects mouse packets and UTF-16 text batches with SendInput.

use lunet_stream_protocol::MouseButton;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_MOVE_NOCOALESCE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    SendInput, VIRTUAL_KEY,
};

use super::display::PointerTarget;
use crate::input_map::InjectAction;

const XBUTTON1: u32 = 1;
const XBUTTON2: u32 = 2;

fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn keyboard(scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

// Convert the captured display's normalized coordinate to the centre of a physical pixel.
// A normalized 65535 at a shared edge must stay on the captured side of that edge.
fn virtual_axis(value: u16, start: i32, end: i32, origin: i32, limit: i32) -> i32 {
    let offset = i64::from(start) - i64::from(origin);
    let local = i64::from(value) * (i64::from(end) - i64::from(start)) / 65536;
    let span = i64::from(limit) - i64::from(origin);
    // Round to the nearest address, breaking ties down at the 65536-pixel limit.
    (((offset + local) * 65536 + 32768 + (span - 1) / 2) / span) as i32
}

fn packets(action: &InjectAction, target: Option<PointerTarget>) -> Result<Vec<INPUT>, String> {
    Ok(match action {
        InjectAction::MouseMove { dx, dy } => vec![mouse(
            *dx,
            *dy,
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_MOVE_NOCOALESCE,
        )],
        InjectAction::MouseAbsolute { x, y } => {
            let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
            vec![
                match target.ok_or("Captured display unavailable for direct touch")? {
                    PointerTarget::Primary => mouse(i32::from(*x), i32::from(*y), 0, flags),
                    PointerTarget::Virtual { display, desktop } => mouse(
                        virtual_axis(*x, display.left, display.right, desktop.left, desktop.right),
                        virtual_axis(*y, display.top, display.bottom, desktop.top, desktop.bottom),
                        0,
                        flags | MOUSEEVENTF_VIRTUALDESK,
                    ),
                },
            ]
        }
        // A press follows its absolute move on the ordered stream. Never click at the
        // previous position if the captured display disappeared. Still allow releases.
        InjectAction::MouseButton { down: true, .. } | InjectAction::Wheel { .. }
            if target.is_none() =>
        {
            return Err("Captured display unavailable for mouse input".to_owned());
        }
        InjectAction::MouseButton { button, down } => {
            let (press, release, data) = match button {
                MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                MouseButton::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
                MouseButton::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
            };
            vec![mouse(0, 0, data, if *down { press } else { release })]
        }
        InjectAction::Wheel { horizontal, amount } => vec![mouse(
            0,
            0,
            *amount as u32,
            if *horizontal {
                MOUSEEVENTF_HWHEEL
            } else {
                MOUSEEVENTF_WHEEL
            },
        )],
        InjectAction::Key {
            scan_code,
            extended,
            down,
        } => {
            let mut flags = KEYEVENTF_SCANCODE;
            if *extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !*down {
                flags |= KEYEVENTF_KEYUP;
            }
            vec![keyboard(*scan_code, flags)]
        }
        InjectAction::Text(text) => text
            .encode_utf16()
            .flat_map(|unit| {
                [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP]
                    .map(|flags| keyboard(unit, flags))
            })
            .collect(),
        InjectAction::Gamepad(_) => Vec::new(),
    })
}

/// Sends one action as a single SendInput batch. Returns the number of packets accepted.
pub fn inject(action: &InjectAction, target: Option<PointerTarget>) -> Result<usize, String> {
    if matches!(action, InjectAction::Gamepad(_)) {
        return Err("Gamepad input requires the session's virtual gamepad owner".to_owned());
    }
    let inputs = packets(action, target)?;
    if inputs.is_empty() {
        return Ok(0);
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) } as usize;
    if sent == inputs.len() {
        return Ok(sent);
    }
    if let InjectAction::Text(_) = action
        && sent % 2 == 1
    {
        // Never leave a UTF-16 unit pressed after a partial batch.
        let mut release = inputs[sent - 1];
        unsafe {
            release.Anonymous.ki.dwFlags |= KEYEVENTF_KEYUP;
        }
        let _ = unsafe { SendInput(&[release], std::mem::size_of::<INPUT>() as i32) };
    }
    Err(format!(
        "SendInput accepted {sent} of {} packets: {}",
        inputs.len(),
        windows::core::Error::from_thread()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RECT;

    #[test]
    fn absolute_mouse_preserves_primary_and_maps_the_capture_in_virtual_desktop_pixels() {
        let at = |target, x, y| {
            let inputs = packets(&InjectAction::MouseAbsolute { x, y }, Some(target)).unwrap();
            assert_eq!(inputs.len(), 1);
            unsafe { inputs[0].Anonymous.mi }
        };
        let primary = at(PointerTarget::Primary, 0, 65535);
        let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
        assert_eq!(primary.dwFlags, flags);
        assert_eq!((primary.dx, primary.dy), (0, 65535));

        // The secondary display starts above and to the left of a 2560×1440 primary.
        // Verify actual destination pixels, including the last one next to the primary.
        let desktop = RECT {
            left: -1920,
            top: -300,
            right: 2560,
            bottom: 1440,
        };
        let display = RECT {
            left: -1920,
            top: -300,
            right: 0,
            bottom: 780,
        };
        let secondary = PointerTarget::Virtual { display, desktop };
        for (point, expected) in [(0, (-1920, -300)), (32768, (-960, 240)), (65535, (-1, 779))] {
            let mi = at(secondary, point, point);
            assert_eq!(mi.dwFlags, flags | MOUSEEVENTF_VIRTUALDESK);
            assert_eq!(
                (mi.dx * 4480 / 65536 - 1920, mi.dy * 1740 / 65536 - 300),
                expected
            );
        }

        // An offset monitor on the right must never land on the primary's last column.
        let desktop = RECT {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 1440,
        };
        let display = RECT {
            left: 2560,
            top: 360,
            right: 3840,
            bottom: 1080,
        };
        let mi = at(PointerTarget::Virtual { display, desktop }, 0, 0);
        assert_eq!((mi.dx * 3840 / 65536, mi.dy * 1440 / 65536), (2560, 360));
        assert_eq!(virtual_axis(65535, 63488, 65536, 0, 65536), 65535);
        let edge = virtual_axis(0, 1920, 3840, 0, 60000);
        assert_eq!(i64::from(edge) * 60000 / 65536, 1920);
    }

    #[test]
    fn a_missing_screen_blocks_absolute_clicks_but_still_releases_held_buttons() {
        let button = |down| InjectAction::MouseButton {
            button: MouseButton::Left,
            down,
        };
        assert!(packets(&InjectAction::MouseAbsolute { x: 10, y: 20 }, None).is_err());
        assert!(packets(&button(true), None).is_err());
        let release = packets(&button(false), None).unwrap();
        assert_eq!(
            unsafe { release[0].Anonymous.mi.dwFlags },
            MOUSEEVENTF_LEFTUP
        );
    }

    #[test]
    fn packets_match_sofa_windows_mapping() {
        let packets = |action| super::packets(action, Some(PointerTarget::Primary)).unwrap();
        let moved = packets(&InjectAction::MouseMove { dx: 0, dy: 0 });
        assert_eq!(moved.len(), 1);
        let mi = unsafe { moved[0].Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_MOVE | MOUSEEVENTF_MOVE_NOCOALESCE);
        assert_eq!((mi.dx, mi.dy), (0, 0));

        let back = packets(&InjectAction::MouseButton {
            button: MouseButton::Back,
            down: true,
        });
        let mi = unsafe { back[0].Anonymous.mi };
        assert_eq!((mi.dwFlags, mi.mouseData), (MOUSEEVENTF_XDOWN, XBUTTON1));

        let wheel = packets(&InjectAction::Wheel {
            horizontal: false,
            amount: -120,
        });
        let mi = unsafe { wheel[0].Anonymous.mi };
        assert_eq!((mi.dwFlags, mi.mouseData as i32), (MOUSEEVENTF_WHEEL, -120));

        let key = packets(&InjectAction::Key {
            scan_code: 0x1d,
            extended: true,
            down: false,
        });
        let ki = unsafe { key[0].Anonymous.ki };
        assert_eq!(
            ki.dwFlags,
            KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP
        );

        // A surrogate pair stays as ordered down/up pairs per UTF-16 unit.
        let text = packets(&InjectAction::Text("a😀".into()));
        assert_eq!(text.len(), 6);
        let flags: Vec<_> = text
            .iter()
            .map(|input| unsafe { input.Anonymous.ki.dwFlags })
            .collect();
        assert_eq!(flags[0], KEYEVENTF_UNICODE);
        assert_eq!(flags[1], KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
    }
}
