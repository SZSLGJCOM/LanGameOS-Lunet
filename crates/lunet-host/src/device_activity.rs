//! When each receiver last connected, kept in the state directory next to (never inside)
//! `trusted-clients.json`.
//!
//! A separate file because the trust file is parsed with `deny_unknown_fields`: adding a field
//! there would make an older host refuse to start with a newer state directory, and writing
//! it on every connection would put the trust list at risk for bookkeeping. This file is
//! lenient both ways: missing fields default, unknown fields are ignored, and an unreadable
//! file only loses the timestamps.

use std::{
    collections::BTreeMap,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

pub const DEVICE_ACTIVITY_FILE: &str = "device-activity.json";
const VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceActivity {
    #[serde(default)]
    pub last_connected_unix_ms: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceActivityFile {
    #[serde(default)]
    version: u32,
    /// Keyed by the receiver certificate fingerprint (`sha256:<hex>`, public).
    #[serde(default)]
    devices: BTreeMap<String, DeviceActivity>,
}

pub type DeviceActivityMap = BTreeMap<String, DeviceActivity>;

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// The recorded activity; a missing file is empty.
pub fn load(directory: &Path) -> Result<DeviceActivityMap, String> {
    let path = directory.join(DEVICE_ACTIVITY_FILE);
    crate::state_store::reject_link(&path)?;
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<DeviceActivityFile>(&bytes)
            .map(|file| file.devices)
            .map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub fn save(directory: &Path, devices: &DeviceActivityMap) -> Result<(), String> {
    let file = DeviceActivityFile {
        version: VERSION,
        devices: devices.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|error| error.to_string())?;
    crate::state_store::write_atomic(&directory.join(DEVICE_ACTIVITY_FILE), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("lunet-activity-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn missing_fields_unknown_fields_and_missing_file_still_read() {
        let directory = directory();
        assert!(load(&directory).unwrap().is_empty(), "no file yet");
        crate::state_store::private_directory(&directory).unwrap();
        let path = directory.join(DEVICE_ACTIVITY_FILE);
        std::fs::write(&path, br#"{"devices":{"sha256:aa":{}}}"#).unwrap();
        assert_eq!(
            load(&directory).unwrap()["sha256:aa"].last_connected_unix_ms,
            None
        );
        std::fs::write(
            &path,
            br#"{"version":7,"future":1,"devices":{"sha256:aa":{"lastConnectedUnixMs":5,"lastAddress":"x"}}}"#,
        )
        .unwrap();
        assert_eq!(
            load(&directory).unwrap()["sha256:aa"].last_connected_unix_ms,
            Some(5)
        );
        std::fs::write(&path, b"{}").unwrap();
        assert!(load(&directory).unwrap().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn save_round_trips_with_a_version() {
        let directory = directory();
        let mut devices = DeviceActivityMap::new();
        devices.insert(
            "sha256:bb".to_owned(),
            DeviceActivity {
                last_connected_unix_ms: Some(now_unix_ms()),
            },
        );
        save(&directory, &devices).unwrap();
        assert_eq!(load(&directory).unwrap(), devices);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(directory.join(DEVICE_ACTIVITY_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["version"], VERSION);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
