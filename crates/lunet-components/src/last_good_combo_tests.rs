//! Last-good combo contract: keep on local ready, roll back after consecutive
//! not-ready, retain the reason, and never swap components mid-session.

use crate::last_good_combo::{
    CONSECUTIVE_NOT_READY_LIMIT, ComboIdentity, LastGoodComboMachine, ReadyEvidence, Selection,
    TrialError, UNKNOWN_GAME_VERSION, game_label,
};

fn selection(driver: &str) -> Selection {
    let mut selected = Selection::new();
    selected.insert("vulkanDriver".into(), driver.into());
    selected.insert("x86Emulator".into(), "fex".into());
    selected
}

fn combo(android_icd: &str, guest_icd: &str, game_version: Option<&str>) -> ComboIdentity {
    ComboIdentity::new(android_icd, guest_icd, "fex@1.0", "vkcube", game_version)
}

fn machine(driver: &str) -> LastGoodComboMachine {
    LastGoodComboMachine::new(selection(driver))
}

fn promote_good(machine: &mut LastGoodComboMachine, session: &str, driver: &str) {
    let identity = combo("android-icd-a", "guest-icd-a", Some("1.2.3"));
    machine
        .begin(session, identity, selection(driver))
        .unwrap();
    machine
        .mark_ready(session, ReadyEvidence::LocalPresent)
        .unwrap();
    machine.release(session, "unused").unwrap();
}

#[test]
fn combo_identity_uses_android_guest_translator_and_game_version() {
    let known = combo("android-icd-a", "guest-icd-a", Some("1.2.3"));
    assert_eq!(known.android_icd, "android-icd-a");
    assert_eq!(known.guest_icd, "guest-icd-a");
    assert_eq!(known.translator, "fex@1.0");
    assert_eq!(known.game, "vkcube@1.2.3");
    assert_eq!(
        known.label(),
        "android_icd=android-icd-a guest_icd=guest-icd-a translator=fex@1.0 game=vkcube@1.2.3"
    );
    assert_eq!(
        game_label("vkcube", None),
        format!("vkcube@{UNKNOWN_GAME_VERSION}")
    );
    assert_eq!(game_label("vkcube", Some("  ")), "vkcube@unknown");
    assert!(!game_label("vkcube", None).contains("vkcube@unknown@"));
}

#[test]
fn local_present_ready_keeps_the_new_combo_as_last_good() {
    let mut machine = machine("turnip-a");
    let identity = combo("android-icd-a", "guest-icd-a", Some("1.2.3"));
    machine
        .begin("s-good", identity.clone(), selection("turnip-a"))
        .unwrap();
    let kept = machine
        .mark_ready("s-good", ReadyEvidence::LocalPresent)
        .unwrap()
        .clone();
    assert_eq!(kept, identity);
    let good = machine.last_known_good().expect("promoted");
    assert_eq!(good.identity, identity);
    assert_eq!(good.selected, selection("turnip-a"));
    assert_eq!(machine.store_selected(), &selection("turnip-a"));
}

#[test]
fn stream_or_single_frame_must_not_promote_a_combo() {
    let mut machine = machine("turnip-a");
    machine
        .begin(
            "s-trial",
            combo("android-icd-a", "guest-icd-a", Some("1.2.3")),
            selection("turnip-a"),
        )
        .unwrap();
    assert_eq!(
        machine.mark_ready("s-trial", ReadyEvidence::StreamSuccess),
        Err(TrialError::ReadyEvidenceRejected)
    );
    assert_eq!(
        machine.mark_ready("s-trial", ReadyEvidence::SingleFrame),
        Err(TrialError::ReadyEvidenceRejected)
    );
    assert!(machine.last_known_good().is_none());
    assert_eq!(machine.pending_session(), Some("s-trial"));
}

#[test]
fn single_not_ready_does_not_roll_back_the_combo() {
    let mut machine = machine("turnip-a");
    promote_good(&mut machine, "s-good", "turnip-a");
    machine
        .begin(
            "s-bad",
            combo("android-icd-b", "guest-icd-b", Some("1.2.3")),
            selection("turnip-b"),
        )
        .unwrap();
    let result = machine
        .record_not_ready("s-bad", "present stall")
        .unwrap();
    assert_eq!(result.count, 1);
    assert!(result.rollback.is_none());
    assert_eq!(CONSECUTIVE_NOT_READY_LIMIT, 2);
    assert_eq!(machine.consecutive_not_ready(), 1);
    assert_eq!(machine.store_selected(), &selection("turnip-b"));
    assert_eq!(
        machine.lease_selected("s-bad"),
        Some(&selection("turnip-b"))
    );
    assert!(machine.last_rollback().is_none());
    assert_eq!(
        machine.last_known_good().unwrap().identity,
        combo("android-icd-a", "guest-icd-a", Some("1.2.3"))
    );
}

#[test]
fn consecutive_not_ready_restores_last_good_and_keeps_the_reason() {
    let mut machine = machine("turnip-a");
    promote_good(&mut machine, "s-good", "turnip-a");
    let failed = combo("android-icd-b", "guest-icd-b", Some("1.2.3"));
    machine
        .begin("s-bad", failed.clone(), selection("turnip-b"))
        .unwrap();
    machine
        .record_not_ready("s-bad", "session not ready")
        .unwrap();
    let result = machine
        .record_not_ready("s-bad", "session not ready again")
        .unwrap();
    let rollback = result.rollback.expect("consecutive not-ready rolls back");
    assert_eq!(rollback.failed, failed);
    assert_eq!(rollback.reason, "session not ready again");
    assert_eq!(
        rollback.restored.as_ref(),
        Some(&combo("android-icd-a", "guest-icd-a", Some("1.2.3")))
    );
    let message = rollback.to_string();
    assert!(message.contains("已还原到上次可用组合"), "{message}");
    assert!(message.contains("session not ready again"), "{message}");
    assert!(message.contains("android_icd=android-icd-a"), "{message}");
    assert_eq!(machine.store_selected(), &selection("turnip-a"));
    // Mid-session components stay on the trial lease even after store rollback.
    assert_eq!(
        machine.lease_selected("s-bad"),
        Some(&selection("turnip-b"))
    );
    assert_eq!(machine.last_rollback(), Some(&rollback));
    machine.release("s-bad", "unused").unwrap();
    assert!(machine.lease_selected("s-bad").is_none());
    assert_eq!(machine.store_selected(), &selection("turnip-a"));
}

#[test]
fn mid_session_selection_change_does_not_rewrite_the_lease() {
    let mut machine = machine("turnip-a");
    machine
        .begin(
            "s-live",
            combo("android-icd-a", "guest-icd-a", Some("1.2.3")),
            selection("turnip-a"),
        )
        .unwrap();
    machine
        .mark_ready("s-live", ReadyEvidence::LocalPresent)
        .unwrap();
    let before = machine.lease_selected("s-live").unwrap().clone();
    machine.mid_session_select(selection("turnip-b"));
    assert_eq!(machine.store_selected(), &selection("turnip-b"));
    assert_eq!(machine.lease_selected("s-live"), Some(&before));
    assert_eq!(
        machine.record_not_ready("s-live", "should not apply"),
        Err(TrialError::AlreadyReady)
    );
    assert_eq!(machine.lease_selected("s-live"), Some(&before));
}

#[test]
fn abandon_does_not_restore_previous_combo() {
    let mut machine = machine("turnip-a");
    promote_good(&mut machine, "s-good", "turnip-a");
    machine
        .begin(
            "s-cancel",
            combo("android-icd-b", "guest-icd-b", Some("1.2.3")),
            selection("turnip-b"),
        )
        .unwrap();
    machine.abandon("s-cancel").unwrap();
    machine.release("s-cancel", "unused").unwrap();
    assert_eq!(machine.store_selected(), &selection("turnip-b"));
    assert!(machine.last_rollback().is_none());
}

#[test]
fn first_combo_failure_without_last_good_keeps_selection() {
    let mut machine = machine("turnip-a");
    machine
        .begin(
            "s0",
            combo("android-icd-a", "guest-icd-a", None),
            selection("turnip-a"),
        )
        .unwrap();
    machine.record_not_ready("s0", "启动失败").unwrap();
    let result = machine.record_not_ready("s0", "启动失败").unwrap();
    let rollback = result.rollback.expect("consecutive failure is recorded");
    assert!(rollback.restored.is_none());
    assert!(rollback.to_string().contains("没有可还原的上次可用组合"));
    assert_eq!(machine.store_selected(), &selection("turnip-a"));
}

#[test]
fn presentation_from_another_title_or_build_never_restores_its_components() {
    for (id, version) in [("other", "1.2.3"), ("vkcube", "2.0")] {
        let mut machine = machine("turnip-a");
        promote_good(&mut machine, "probe", "turnip-a");
        let identity = ComboIdentity::new("android", "driver-b", "fex", id, Some(version));
        machine.begin("game", identity, selection("turnip-b")).unwrap();
        machine.record_not_ready("game", "zero").unwrap();
        let rollback = machine.record_not_ready("game", "zero").unwrap().rollback.unwrap();
        assert!(rollback.restored.is_none());
    }
}

#[test]
fn release_before_ready_counts_as_one_not_ready_not_an_immediate_rollback() {
    let mut machine = machine("turnip-a");
    promote_good(&mut machine, "s-good", "turnip-a");
    machine
        .begin(
            "s-bad",
            combo("android-icd-b", "guest-icd-b", Some("1.2.3")),
            selection("turnip-b"),
        )
        .unwrap();
    let result = machine
        .release("s-bad", "released before ready")
        .unwrap()
        .expect("pending release is one not-ready");
    assert_eq!(result.count, 1);
    assert!(result.rollback.is_none());
    assert_eq!(machine.store_selected(), &selection("turnip-b"));
}

#[test]
fn trial_machine_has_no_local_support_or_recover_api() {
    // Qualification and Store::recover stay outside this machine. A passing
    // trial must not be treated as A6xx/A8xx or Adreno device qualification.
    let names = ["LocalSupport", "AdrenoA6xx", "AdrenoA8xx", "fn recover("];
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/last_good_combo.rs"
    ));
    for name in names {
        assert!(
            !source.contains(name),
            "{name} must not appear in the last-good combo machine"
        );
    }
}
