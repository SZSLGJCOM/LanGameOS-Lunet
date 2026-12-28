//! Store and session wiring for [`crate::last_good_combo`].
//!
//! These tests cover persistence, consecutive not-ready rollback, and the
//! requirement that `Store::recover` must not settle a last-good trial.

use crate::last_good_combo::{ReadyEvidence, CONSECUTIVE_NOT_READY_LIMIT};
use crate::last_good_combo_store::{ComboContext, LAST_GOOD_COMBO_FILE};
use crate::manifest::Slot;
use crate::session::{GuestProfile, SessionSnapshot};
use crate::session_tests::full_store;
use crate::store::Store;
use crate::tier::GpuTier;

const ANDROID_ICD: &str = "unknown";
const GAME_VERSION: &str = "1.2.3";
const TIER: GpuTier = GpuTier::AdrenoA7xx;
const REASON: &str = "会话在组合就绪前结束";

fn context<'a>(game_version: Option<&'a str>) -> ComboContext<'a> {
    ComboContext::new(ANDROID_ICD, game_version)
}

fn selected_driver(store: &Store) -> String {
    store.state().unwrap().selected[&Slot::VulkanDriver].clone()
}

fn lease_driver(root: &std::path::Path, session: &str) -> String {
    let bytes = std::fs::read(root.join(format!("sessions/{session}.json"))).unwrap();
    let snapshot: SessionSnapshot = serde_json::from_slice(&bytes).unwrap();
    snapshot.get(Slot::VulkanDriver).unwrap().id.clone()
}

fn reopen(root: &std::path::Path) -> Store {
    Store::open(root).unwrap()
}

#[test]
fn combo_identity_uses_android_guest_translator_and_game_version() {
    let (_root, store, cat) = full_store();
    let snapshot = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-id")
        .unwrap();
    let identity = store
        .begin_last_good_combo(&snapshot, context(Some(GAME_VERSION)))
        .unwrap();
    assert_eq!(identity.android_icd, ANDROID_ICD);
    assert_eq!(identity.guest_icd, "turnip-a@1.0");
    assert_eq!(identity.translator, "fex@1.0,dxvk@1.0,vkd3d@1.0");
    assert_eq!(identity.game, format!("vkcube@{GAME_VERSION}"));
    let missing = crate::last_good_combo_store::combo_identity_from_snapshot(
        &snapshot,
        context(None),
    );
    assert_eq!(missing.game, "vkcube@unknown");
}

#[test]
fn local_present_ready_persists_the_new_combo_as_last_good() {
    let (root, store, cat) = full_store();
    let snapshot = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-good")
        .unwrap();
    store
        .begin_last_good_combo(&snapshot, context(Some(GAME_VERSION)))
        .unwrap();
    store
        .mark_last_good_combo_ready("s-good", ReadyEvidence::LocalPresent)
        .unwrap();
    store.release_session("s-good").unwrap();
    assert_eq!(selected_driver(&store), "turnip-a");

    let store = reopen(&root);
    store
        .select(&cat, TIER, Slot::VulkanDriver, "turnip-b")
        .unwrap();
    let trial = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-next")
        .unwrap();
    assert_eq!(trial.get(Slot::VulkanDriver).unwrap().id, "turnip-b");
    store
        .begin_last_good_combo(&trial, context(Some(GAME_VERSION)))
        .unwrap();
    let first = store
        .record_last_good_combo_not_ready("s-next", REASON)
        .unwrap();
    assert_eq!(first.count, 1);
    assert!(first.rollback.is_none());
    assert_eq!(selected_driver(&store), "turnip-b");
    let second = store
        .record_last_good_combo_not_ready("s-next", REASON)
        .unwrap();
    assert_eq!(second.count, CONSECUTIVE_NOT_READY_LIMIT);
    let rollback = second.rollback.expect("restored last-good");
    assert_eq!(rollback.failed.guest_icd, "turnip-b@1.0");
    let restored = rollback.restored.as_ref().expect("last-known-good");
    assert_eq!(restored.guest_icd, "turnip-a@1.0");
    assert_eq!(restored.game, "vkcube@1.2.3");
    let message = rollback.to_string();
    assert!(message.contains("已还原到上次可用组合"), "{message}");
    assert!(message.contains(REASON), "{message}");
    assert_eq!(selected_driver(&store), "turnip-a");

    store.release_session("s-next").unwrap();
    let again = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-again")
        .unwrap();
    assert_eq!(again.get(Slot::VulkanDriver).unwrap().id, "turnip-a");
}

#[test]
fn stream_or_single_frame_must_not_promote_or_change_store() {
    let (_root, store, cat) = full_store();
    let snapshot = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-frame")
        .unwrap();
    store
        .begin_last_good_combo(&snapshot, context(Some(GAME_VERSION)))
        .unwrap();
    let stream = store.mark_last_good_combo_ready("s-frame", ReadyEvidence::StreamSuccess);
    assert!(stream.is_err(), "{stream:?}");
    let frame = store.mark_last_good_combo_ready("s-frame", ReadyEvidence::SingleFrame);
    assert!(frame.is_err(), "{frame:?}");
    assert_eq!(selected_driver(&store), "turnip-a");
    assert!(store.latest_last_good_combo_rollback().unwrap().is_none());
}

#[test]
fn release_before_ready_is_one_not_ready_not_an_immediate_rollback() {
    let (root, store, cat) = full_store();
    let good = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-good")
        .unwrap();
    store
        .begin_last_good_combo(&good, context(Some(GAME_VERSION)))
        .unwrap();
    store
        .mark_last_good_combo_ready("s-good", ReadyEvidence::LocalPresent)
        .unwrap();
    store.release_session("s-good").unwrap();

    store
        .select(&cat, TIER, Slot::VulkanDriver, "turnip-b")
        .unwrap();
    let trial = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-bad")
        .unwrap();
    store
        .begin_last_good_combo(&trial, context(Some(GAME_VERSION)))
        .unwrap();
    store.release_session("s-bad").unwrap();
    assert_eq!(selected_driver(&store), "turnip-b");
    assert!(store.latest_last_good_combo_rollback().unwrap().is_none());

    let store = reopen(&root);
    let again = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-bad-2")
        .unwrap();
    assert_eq!(again.get(Slot::VulkanDriver).unwrap().id, "turnip-b");
    store
        .begin_last_good_combo(&again, context(Some(GAME_VERSION)))
        .unwrap();
    store.release_session("s-bad-2").unwrap();
    assert_eq!(selected_driver(&store), "turnip-a");
    let rollback = store
        .latest_last_good_combo_rollback()
        .unwrap()
        .expect("consecutive not-ready");
    assert!(rollback.to_string().contains("已还原到上次可用组合"));
    let restored = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-restored")
        .unwrap();
    assert_eq!(restored.get(Slot::VulkanDriver).unwrap().id, "turnip-a");
}

#[test]
fn recover_does_not_roll_back_a_pending_trial() {
    let (_root, store, cat) = full_store();
    let good = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-good")
        .unwrap();
    store
        .begin_last_good_combo(&good, context(Some(GAME_VERSION)))
        .unwrap();
    store
        .mark_last_good_combo_ready("s-good", ReadyEvidence::LocalPresent)
        .unwrap();
    store.release_session("s-good").unwrap();
    store
        .select(&cat, TIER, Slot::VulkanDriver, "turnip-b")
        .unwrap();
    let trial = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-pending")
        .unwrap();
    store
        .begin_last_good_combo(&trial, context(Some(GAME_VERSION)))
        .unwrap();
    store.recover().unwrap();
    assert_eq!(selected_driver(&store), "turnip-b");
    assert!(store.latest_last_good_combo_rollback().unwrap().is_none());
    assert!(_root.join(LAST_GOOD_COMBO_FILE).is_file());
}

#[test]
fn mid_session_select_does_not_rewrite_the_lease() {
    let (root, store, cat) = full_store();
    let snapshot = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-live")
        .unwrap();
    store
        .begin_last_good_combo(&snapshot, context(Some(GAME_VERSION)))
        .unwrap();
    assert_eq!(lease_driver(&root, "s-live"), "turnip-a");
    store
        .select(&cat, TIER, Slot::VulkanDriver, "turnip-b")
        .unwrap();
    assert_eq!(selected_driver(&store), "turnip-b");
    assert_eq!(lease_driver(&root, "s-live"), "turnip-a");
    assert!(root.join("sessions/s-live.json").is_file());
}

#[test]
fn abandon_keeps_the_current_selection() {
    let (_root, store, cat) = full_store();
    let good = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-good")
        .unwrap();
    store
        .begin_last_good_combo(&good, context(Some(GAME_VERSION)))
        .unwrap();
    store
        .mark_last_good_combo_ready("s-good", ReadyEvidence::LocalPresent)
        .unwrap();
    store.release_session("s-good").unwrap();
    store
        .select(&cat, TIER, Slot::VulkanDriver, "turnip-b")
        .unwrap();
    let trial = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-abandon")
        .unwrap();
    store
        .begin_last_good_combo(&trial, context(Some(GAME_VERSION)))
        .unwrap();
    store.abandon_last_good_combo("s-abandon").unwrap();
    store.release_session("s-abandon").unwrap();
    assert_eq!(selected_driver(&store), "turnip-b");
    assert!(store.latest_last_good_combo_rollback().unwrap().is_none());
}

#[test]
fn first_combo_failure_without_last_good_keeps_selection() {
    let (_root, store, cat) = full_store();
    store
        .select(&cat, TIER, Slot::VulkanDriver, "turnip-b")
        .unwrap();
    let trial = store
        .pin_session(&cat, TIER, GuestProfile::Vkcube, "s-first")
        .unwrap();
    store
        .begin_last_good_combo(&trial, context(Some(GAME_VERSION)))
        .unwrap();
    let first = store
        .record_last_good_combo_not_ready("s-first", REASON)
        .unwrap();
    let second = store
        .record_last_good_combo_not_ready("s-first", REASON)
        .unwrap();
    assert_eq!(first.count, 1);
    assert!(first.rollback.is_none());
    let rollback = second.rollback.expect("reason kept");
    assert!(rollback.restored.is_none());
    assert!(
        rollback
            .to_string()
            .contains("没有可还原的上次可用组合"),
        "{}",
        rollback
    );
    assert_eq!(selected_driver(&store), "turnip-b");
}
