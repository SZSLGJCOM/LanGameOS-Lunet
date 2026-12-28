use std::fs;

use super::*;
use crate::session::{GuestProfile, SetupProfile};
use crate::store::{GuestReadiness, Store, resolve, setup_readiness};
use crate::tests::{catalog, manifest, scratch};
use crate::tier::GpuTier;

#[test]
fn session_end_follows_the_end_mark_and_the_way_the_guest_stopped() {
    use EndMark::{HostStop, Logout};
    use Stopped::{ByHost, ExitedClean, ExitedFailed, ReadyTimeout};
    let cases = [
        (None, ReadyTimeout, SessionEnd::Timeout),
        (Some(Logout), ReadyTimeout, SessionEnd::Timeout),
        (None, ByHost, SessionEnd::HostStop),
        (Some(Logout), ByHost, SessionEnd::HostStop),
        (Some(HostStop), ExitedClean, SessionEnd::HostStop),
        (Some(HostStop), ExitedFailed, SessionEnd::HostStop),
        (Some(Logout), ExitedClean, SessionEnd::UserLogout),
        (Some(Logout), ExitedFailed, SessionEnd::UserLogout),
        (None, ExitedClean, SessionEnd::UserLogout),
        (None, ExitedFailed, SessionEnd::Crash),
    ];
    let got: Vec<_> = cases
        .iter()
        .map(|(mark, stopped, _)| (*mark, *stopped, session_end(*mark, *stopped)))
        .collect();
    let want: Vec<_> = cases.to_vec();
    assert_eq!(got, want);
    assert_eq!(
        SessionEnd::ALL.map(SessionEnd::code),
        ["user_logout", "host_stop", "crash", "timeout"]
    );
}

#[test]
fn protocol_files_round_trip() {
    let runtime = scratch();
    assert!(!ready(&runtime));
    assert_eq!(read_end(&runtime), None);
    fs::write(
        runtime.join(READY_FILE),
        "ready_ms=1\nsignal=org.kde.plasmashell\n",
    )
    .unwrap();
    fs::write(runtime.join(END_FILE), "host_stop\n").unwrap();
    request_logout(&runtime).unwrap();
    assert!(ready(&runtime));
    assert_eq!(read_end(&runtime), Some(EndMark::HostStop));
    assert_eq!(
        fs::read_to_string(runtime.join(QUIT_FILE)).unwrap(),
        "logout\n"
    );
    fs::write(runtime.join(END_FILE), "garbage").unwrap();
    assert_eq!(read_end(&runtime), None);
    clear_protocol_files(&runtime).unwrap();
    clear_protocol_files(&runtime).unwrap();
    for name in [READY_FILE, QUIT_FILE, END_FILE] {
        assert!(!runtime.join(name).exists(), "{name}");
    }
}

#[test]
fn space_rule_covers_every_stage() {
    let mut c = manifest("plasma", Slot::RootfsDesktop, b"payload", Vec::new(), 0);
    c.size = 300;
    c.unpacked_size = Some(1_000);
    let m = SPACE_MARGIN;
    assert_eq!(
        space_needed(Stage::Download, &c, 100, Tree::Missing),
        200 + 1_000 + m
    );
    assert_eq!(
        space_needed(Stage::Download, &c, 0, Tree::Present),
        300 + 300 + m
    );
    assert_eq!(
        space_needed(Stage::Install, &c, 300, Tree::Missing),
        1_000 + m
    );
    assert_eq!(
        space_needed(Stage::Prepare, &c, 0, Tree::Missing),
        1_000 + m
    );
    assert_eq!(space_needed(Stage::Launch, &c, 0, Tree::Missing), 1_000 + m);
    assert_eq!(space_needed(Stage::Prepare, &c, 0, Tree::Present), 0);
    assert_eq!(space_needed(Stage::Launch, &c, 0, Tree::Present), 0);
    c.unpacked_size = None;
    assert_eq!(unpacked_bytes(&c), 1_200);
    assert!(check_space(10, None).is_ok());
    assert!(check_space(10, Some(10)).is_ok());
    let err = check_space(11, Some(10)).unwrap_err();
    assert!(matches!(
        err,
        ComponentError::SpaceInsufficient {
            needed: 11,
            free: 10
        }
    ));
    assert!(err.to_string().starts_with("space_insufficient"), "{err}");
    assert!(space_checked(Slot::RootfsDesktop));
    assert!(!space_checked(Slot::Rootfs) && !space_checked(Slot::RootfsSteam));
}

#[test]
fn prepare_job_tracks_progress_cancel_and_outcome() {
    let tree = scratch().join("trees").join("plasma").join("abc");
    assert_eq!(prepare_status(&tree), PrepareStatus::Idle);
    assert!(!cancel_prepare(&tree));
    let job = PrepareJob::begin(&tree).unwrap();
    assert!(preparing(&tree));
    assert!(
        PrepareJob::begin(&tree).is_err(),
        "a second import of the same tree is refused"
    );
    assert!(job.report(PreparePhase::Unpack, 25, 100));
    assert_eq!(
        prepare_status(&tree),
        PrepareStatus::Running {
            phase: PreparePhase::Unpack,
            done: 25,
            total: 100
        }
    );
    assert_eq!(prepare_status(&tree).percent(), Some(25));
    assert!(cancel_prepare(&tree));
    assert!(job.cancelled());
    assert!(!job.report(PreparePhase::Unpack, 26, 100));
    job.finish(PrepareStatus::Cancelled);
    assert!(!preparing(&tree));
    assert_eq!(prepare_status(&tree), PrepareStatus::Cancelled);

    let dropped = PrepareJob::begin(&tree).unwrap();
    drop(dropped);
    assert!(matches!(
        prepare_status(&tree),
        PrepareStatus::Failed {
            code: "unpack_failed",
            ..
        }
    ));
    let done = PrepareJob::begin(&tree).unwrap();
    done.finish(PrepareStatus::Done);
    assert_eq!(prepare_status(&tree).percent(), Some(100));
    assert_eq!(
        staging_target(&tree.with_file_name("abc.importing")),
        Some(tree.clone())
    );
    assert_eq!(staging_target(&tree), None);
}

#[test]
fn desktop_profile_needs_only_its_rootfs_and_pins_only_rootfs_and_vulkan() {
    assert_eq!(GuestProfile::Desktop.rootfs_slot(), Slot::RootfsDesktop);
    assert_eq!(
        GuestProfile::Desktop.required_slots(),
        vec![Slot::RootfsDesktop]
    );
    assert_eq!(
        SetupProfile::Desktop.required_slots(None),
        vec![Slot::RootfsDesktop]
    );
    assert_eq!(
        SetupProfile::Desktop.optional_slots(),
        vec![Slot::VulkanDriver]
    );
    assert_eq!(SetupProfile::Desktop.guest_profile(), GuestProfile::Desktop);
    assert!(
        GuestProfile::Desktop.pins(Slot::VulkanDriver) && !GuestProfile::Desktop.pins(Slot::Wine)
    );
    assert!(GuestProfile::Steam.pins(Slot::Wine) && GuestProfile::Vkcube.pins(Slot::Dxvk));

    let root = scratch();
    let store = Store::open(root.join("store-root")).unwrap();
    let desktop = manifest(
        "plasma",
        Slot::RootfsDesktop,
        b"desktop-rootfs",
        Vec::new(),
        0,
    );
    let cat = catalog(vec![desktop.clone()]);
    let state = store.state().unwrap();
    let slots = resolve(&cat, &state, GpuTier::Mali);
    assert_eq!(
        setup_readiness(GpuTier::Mali, &slots, SetupProfile::Desktop),
        GuestReadiness::NeedsComponents
    );
}

#[test]
fn garbage_collection_keeps_a_tree_under_import() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let staging = root.join("trees").join("plasma").join("abc.importing");
    let stale = root.join("trees").join("plasma").join("old.importing");
    fs::create_dir_all(&staging).unwrap();
    fs::create_dir_all(&stale).unwrap();
    let job = PrepareJob::begin(&root.join("trees").join("plasma").join("abc")).unwrap();
    store.collect().unwrap();
    assert!(staging.is_dir(), "a running import keeps its staging tree");
    assert!(
        !stale.exists(),
        "a staging tree nobody imports is collected"
    );
    job.finish(PrepareStatus::Cancelled);
    store.collect().unwrap();
    assert!(!staging.exists());
}

fn journal(staging: &std::path::Path, bytes: u64) {
    fs::create_dir_all(staging).unwrap();
    let text = format!("lunet-import 1\nsha256 ab\nentries 9\ndone 4\nbytes {bytes}\n");
    fs::write(staging.join(IMPORT_JOURNAL), text).unwrap();
}

#[test]
fn a_paused_unpack_reports_its_bytes_and_lowers_the_space_needed() {
    let root = scratch();
    let staging = root.join("abc.importing");
    fs::create_dir_all(&staging).unwrap();
    assert!(!resumable(&staging));
    assert_eq!(staged_bytes(&staging), 0);
    journal(&staging, 3_000_000_000);
    assert!(resumable(&staging));
    assert_eq!(staged_bytes(&staging), 3_000_000_000);

    let mut c = manifest("plasma", Slot::RootfsDesktop, b"rootfs", vec![], 0);
    c.unpacked_size = Some(4_000_000_000);
    let full = space_needed(Stage::Prepare, &c, 0, Tree::Missing);
    assert_eq!(resume_space_needed(Stage::Prepare, &c, Tree::Missing, &staging), full - 3_000_000_000);
    // Never below the reserve, and nothing for a tree that is already there.
    journal(&staging, 9_000_000_000);
    assert_eq!(resume_space_needed(Stage::Launch, &c, Tree::Missing, &staging), SPACE_MARGIN);
    assert_eq!(resume_space_needed(Stage::Launch, &c, Tree::Present, &staging), 0);
    // Without a journal the full unpack is needed.
    let fresh = root.join("fresh.importing");
    assert_eq!(resume_space_needed(Stage::Launch, &c, Tree::Missing, &fresh), full);
}

#[test]
fn garbage_collection_keeps_a_paused_unpack_of_an_installed_tree_only() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let c = manifest("plasma", Slot::RootfsDesktop, b"rootfs v1", vec![], 0);
    crate::download::download(&root, &c, &mut crate::tests::FakeServer::new(b"rootfs v1")).unwrap();
    store.install(&c).unwrap();
    let trees = root.join("trees").join("plasma");
    let paused = trees.join(format!("{}{IMPORT_STAGING_SUFFIX}", c.sha256));
    let foreign = trees.join(format!("{}{IMPORT_STAGING_SUFFIX}", "0".repeat(64)));
    journal(&paused, 10);
    journal(&foreign, 10);
    fs::write(paused.join("half-written"), b"x").unwrap();

    store.collect().unwrap();
    assert!(paused.join("half-written").is_file(), "a paused unpack of an installed tree is kept");
    assert!(!foreign.exists(), "a paused unpack of a tree nobody wants is collected");

    // Without its journal it is a leftover, not a breakpoint.
    fs::remove_file(paused.join(IMPORT_JOURNAL)).unwrap();
    store.collect().unwrap();
    assert!(!paused.exists());
}
