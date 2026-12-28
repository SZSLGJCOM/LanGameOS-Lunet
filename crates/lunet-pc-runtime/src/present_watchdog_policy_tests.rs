use crate::present_watchdog_policy::LocalSessionClass;
use crate::session::{FailureKind, SessionEvent};

const LOST: Option<SessionEvent> = Some(SessionEvent::FallbackToStream(
    FailureKind::PresentationLost,
));

#[test]
fn a_new_frame_after_a_slow_poll_refreshes_the_deadline() {
    let mut watch = LocalSessionClass::Vkcube.stall_watchdog().unwrap();
    assert_eq!(watch.observe_surface(0, Some(1), true), None);
    assert_eq!(watch.observe_surface(6_000, Some(1), true), None);
    assert_eq!(watch.observe_surface(10_999, Some(1), false), None);
    assert_eq!(watch.observe_surface(11_000, Some(1), false), LOST);
}

#[test]
fn replacing_or_reattaching_a_surface_resets_silence_after_the_first_frame() {
    let mut watch = LocalSessionClass::Vkcube.stall_watchdog().unwrap();
    assert_eq!(watch.observe_surface(0, Some(1), false), None);
    assert_eq!(watch.observe_surface(9_000, Some(2), false), None);
    assert_eq!(watch.observe_surface(14_000, Some(2), false), None);
    assert_eq!(watch.observe_surface(15_000, Some(2), true), None);
    assert_eq!(watch.observe_surface(20_000, Some(3), false), None);
    assert_eq!(watch.observe_surface(24_999, Some(3), false), None);
    assert_eq!(watch.observe_surface(25_000, None, false), None);
    assert_eq!(watch.observe_surface(25_000, Some(3), false), None);
    assert_eq!(watch.observe_surface(29_999, Some(3), false), None);
    assert_eq!(watch.observe_surface(30_000, Some(3), false), LOST);
}

#[test]
fn a_detached_submission_cannot_start_the_local_silence_clock() {
    let mut watch = LocalSessionClass::Vkcube.stall_watchdog().unwrap();
    assert_eq!(watch.observe_surface(0, None, true), None);
    assert_eq!(watch.observe_surface(10_000, Some(1), false), None);
    assert_eq!(watch.observe_surface(30_000, Some(1), false), None);
}

#[test]
fn static_windows_have_a_startup_deadline_without_a_redraw_requirement() {
    use LocalSessionClass::*;
    assert_eq!(Vkcube.first_frame_ms(), 5_000);
    for (class, deadline) in [
        (D3d11OrWine, 300_000),
        (Steam, 180_000),
        (
            StartupOnly {
                first_frame_ms: 90_000,
            },
            90_000,
        ),
    ] {
        assert_eq!(class.first_frame_ms(), deadline);
        assert!(class.stall_watchdog().is_none());
    }
}
