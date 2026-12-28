use super::*;

#[test]
fn only_guest_content_confirms_the_pinned_session() {
    for commits in [0, 1, 37] {
        let root =
            std::env::temp_dir().join(format!("lunet-component-trial-{}", uuid::Uuid::new_v4()));
        let mut trial = ComponentTrial::default();
        let snapshot = SessionSnapshot {
            session: "guest-42".into(),
            profile: Default::default(),
            game: None,
            components: Vec::new(),
        };
        trial.begin(&root, &snapshot, "android-icd").unwrap();
        let mut unrelated = ComponentTrial::default();
        unrelated.observe_guest_commits(10).unwrap();
        trial.observe_guest_commits(0).unwrap();
        trial.observe_guest_commits(commits).unwrap();

        // Reopen the store. An unconfirmed release counts as a failed trial.
        let store = Store::open(&root).unwrap();
        let failure = store
            .release_last_good_combo(&snapshot.session, "exit")
            .unwrap();
        assert_eq!(failure.is_some(), commits == 0);
        if commits > 0 {
            // Later frames cannot write to the store after the trial has ended.
            trial.observe_guest_commits(commits + 1).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
