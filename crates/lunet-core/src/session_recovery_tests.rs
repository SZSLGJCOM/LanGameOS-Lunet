use crate::session_recovery::{SessionGeneration, SessionRecoveryMachine};
use lunet_pc_runtime::session::FailureKind;

#[test]
fn clean_exit_and_non_present_failures_allow_reentry() {
    for result in [
        None,
        Some(FailureKind::ComponentsInvalid),
        Some(FailureKind::SpawnFailed),
        Some(FailureKind::SteamMissing),
        Some(FailureKind::X86LaunchFailed),
        Some(FailureKind::ClientCrashed),
    ] {
        let mut session = SessionRecoveryMachine::for_session(SessionGeneration(42));
        session.finish_guest(result);
        session.finish_guest(Some(FailureKind::PresentationLost));
        assert_eq!(
            session.status_tokens(),
            " recovery_generation=42 recovery_surface=reenterable",
            "{result:?}"
        );
    }
}

#[test]
fn guest_present_fault_survives_later_stop_cleanup() {
    for failure in [FailureKind::NoFrame, FailureKind::PresentationLost] {
        let mut session = SessionRecoveryMachine::for_session(SessionGeneration(42));
        session.finish_guest(Some(failure));
        session.finish_guest(None);
        assert_eq!(
            session.status_tokens(),
            " recovery_generation=42 recovery_surface=presentation_fault",
            "{failure:?}"
        );
    }
}

#[test]
fn guest_old_worker_completion_cannot_mutate_replacement_handle() {
    let mut old = SessionRecoveryMachine::for_session(SessionGeneration(41));
    let replacement = SessionRecoveryMachine::for_session(SessionGeneration(42));
    old.finish_guest(Some(FailureKind::PresentationLost));
    assert_eq!(
        old.status_tokens(),
        " recovery_generation=41 recovery_surface=presentation_fault"
    );
    assert_eq!(
        replacement.status_tokens(),
        " recovery_generation=42 recovery_surface=in_session"
    );
}

#[test]
fn android_gamepad_has_a_consumer_before_native_launch_and_on_proot_retry() {
    // Android-only startup cannot execute in the host test binary. Guard the
    // order of both production paths here; the Android test reads the real ring.
    let src = include_str!("android_guest_session.rs");
    let startup = src
        .split_once("match EvdevdHostGuard::spawn(")
        .unwrap()
        .1
        .split_once("native_guest::build_native(")
        .unwrap()
        .0;
    let reset = "reset_gamepad_feed(&input_path, &shared.gamepad)";
    let failure = startup.split_once("Err(e) =>").unwrap().1;
    let ready = "if spec.input.is_none() || evdevd_host.is_some()";
    assert!(failure.find(reset).unwrap() < failure.find(ready).unwrap());

    let retry = src
        .split_once("native_direct_sigsys_fallback")
        .unwrap()
        .1
        .split_once("guest = GuestProcess::spawn(")
        .unwrap()
        .0;
    let stop = retry.find("drop(evdevd_host.take())").unwrap();
    let replace = retry.find(reset).unwrap();
    assert!(stop < replace && replace < retry.find("build(&spec)").unwrap());
}
