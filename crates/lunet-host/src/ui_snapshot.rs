//! Atomic `ui-snapshot.json` for the host window process. Rewritten about once a second
//! (heartbeat) and whenever status, pending pairings or the pairing string change. Not a
//! control-channel reply, so it is not bound by the 64 KiB cap.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;

use crate::{
    control::UI_SNAPSHOT_FILE,
    host_state::UiPendingPairing,
    host_status::{HostStatusSnapshot, StatusBoard},
};

pub const SNAPSHOT_VERSION: u32 = 1;
pub const HEARTBEAT: Duration = Duration::from_secs(1);

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    pub pairing_uri: Option<String>,
    pub ready: Option<Value>,
    pub pending_pairings: Vec<UiPendingPairing>,
    pub active_receivers: Vec<String>,
    pub trusted_clients: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct File<'a> {
    version: u32,
    written_unix_ms: u64,
    heartbeat_ms: u64,
    status: &'a HostStatusSnapshot,
    #[serde(flatten)]
    live: Live,
}

fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn write(
    state_dir: &std::path::Path,
    status: &HostStatusSnapshot,
    mut live: Live,
    now: SystemTime,
) {
    // Update trustedClients inside ready so the window's overview matches `lunet-host status`.
    if let (Some(Value::Object(object)), Some(count)) = (live.ready.as_mut(), live.trusted_clients)
    {
        object.insert("trustedClients".into(), Value::from(count));
    }
    let file = File {
        version: SNAPSHOT_VERSION,
        written_unix_ms: unix_ms(now),
        heartbeat_ms: HEARTBEAT.as_millis() as u64,
        status,
        live,
    };
    match serde_json::to_vec(&file) {
        Ok(bytes) => {
            if let Err(error) =
                crate::state_store::write_snapshot(&state_dir.join(UI_SNAPSHOT_FILE), &bytes)
            {
                eprintln!("lunet-host: cannot publish the host window snapshot: {error}");
            }
        }
        Err(error) => eprintln!("lunet-host: host window snapshot encoding failed: {error}"),
    }
}

/// Rewrites the snapshot whenever the board changes, and at least once per [`HEARTBEAT`].
pub fn spawn(
    state_dir: PathBuf,
    board: std::sync::Arc<StatusBoard>,
    live: impl Fn() -> Live + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let mut updates: watch::Receiver<HostStatusSnapshot> = board.subscribe();
    tokio::spawn(async move {
        loop {
            let status = updates.borrow_and_update().clone();
            write(&state_dir, &status, live(), SystemTime::now());
            tokio::select! {
                changed = updates.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                _ = tokio::time::sleep(HEARTBEAT) => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_status::HostPhase;

    #[test]
    fn snapshot_is_versioned_camel_case_and_refreshes_ready_counts() {
        let dir = std::env::temp_dir().join(format!("lunet-ui-snap-{}", uuid::Uuid::new_v4()));
        crate::state_store::private_directory(&dir).unwrap();
        let status = HostStatusSnapshot {
            phase: HostPhase::Serving,
            ..HostStatusSnapshot::default()
        };
        let live = Live {
            pairing_uri: Some("lunet://pair?v=1".into()),
            ready: Some(serde_json::json!({"trustedClients": 0, "address": "0.0.0.0:47990"})),
            pending_pairings: Vec::new(),
            active_receivers: vec!["Pixel".into()],
            trusted_clients: Some(2),
        };
        write(&dir, &status, Live::default(), UNIX_EPOCH);
        write(&dir, &status, live, UNIX_EPOCH + Duration::from_millis(42));
        let value: Value =
            serde_json::from_slice(&std::fs::read(dir.join(UI_SNAPSHOT_FILE)).unwrap()).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["writtenUnixMs"], 42);
        assert_eq!(value["heartbeatMs"], 1000);
        assert_eq!(value["pairingUri"], "lunet://pair?v=1");
        assert_eq!(value["status"]["phase"], "serving");
        assert_eq!(value["ready"]["trustedClients"], 2);
        assert_eq!(value["activeReceivers"][0], "Pixel");
        assert_eq!(value["pendingPairings"], serde_json::json!([]));
        assert_eq!(value["trustedClients"], 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
