//! Record a working component combination only for an explicit local trial.

use crate::components_api::STORE_LOCK;
use lunet_components::{
    last_good_combo::ReadyEvidence, last_good_combo_store::ComboContext, session::SessionSnapshot,
    store::Store,
};
use std::path::Path;

#[derive(Default)]
pub(crate) struct ComponentTrial {
    pending: Option<(Store, String)>,
}

impl ComponentTrial {
    pub(crate) fn begin(
        &mut self,
        root: &Path,
        snapshot: &SessionSnapshot,
        android_icd: &str,
    ) -> Result<(), String> {
        let _serial = STORE_LOCK.lock().map_err(|_| "组件库锁异常".to_owned())?;
        let store = Store::open(root).map_err(|e| e.to_string())?;
        store
            .begin_last_good_combo(snapshot, ComboContext::new(android_icd, None))
            .map_err(|e| e.to_string())?;
        self.pending = Some((store, snapshot.session.clone()));
        Ok(())
    }

    /// A splash or host-export frame may be shown before the guest submits any content.
    pub(crate) fn observe_guest_commits(&mut self, count: u64) -> Result<(), String> {
        if count > 0
            && let Some((store, session)) = self.pending.take()
        {
            let _serial = STORE_LOCK.lock().map_err(|_| "组件库锁异常".to_owned())?;
            store
                .mark_last_good_combo_ready(&session, ReadyEvidence::LocalPresent)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "component_trial_tests.rs"]
mod tests;
