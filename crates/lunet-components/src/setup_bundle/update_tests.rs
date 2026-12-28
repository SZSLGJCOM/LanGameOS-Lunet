use super::*;
use crate::manifest::ComponentManifest;
use crate::session_tests::install;
use crate::signature::signed_message;
use crate::store::{Recovery, Step};
use crate::tests::{ABI, catalog, manifest, scratch};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn signed_setup(c: ComponentManifest) -> (String, Vec<String>) {
    let key = SigningKey::from_bytes(&[15; 32]);
    let text = serde_json::to_string(&catalog(vec![c])).unwrap();
    let signature = hex(&key.sign(&signed_message(&text)).to_bytes());
    let raw = json!({
        "schema":1, "catalog":text, "signature":signature,
        "sources": json!({"sources":{"primary":"https://downloads.example.org/app"}}).to_string()
    }).to_string();
    (raw, vec![hex(key.verifying_key().as_bytes())])
}

fn old_driver() -> (Store, String, Vec<String>) {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    let old = manifest("gpu", Slot::VulkanDriver, b"driver 1", vec![], 0);
    let (raw, keys) = signed_setup(old.clone());
    import_update(&store, &raw, ABI, &keys).unwrap();
    assert!(!has_rollback(&store).unwrap());
    install(&root, &store, &old, b"driver 1");
    (store, raw, keys)
}

#[test]
fn signed_update_retains_prior_build_until_explicit_rollback() {
    let (store, old, keys) = old_driver();
    let original = store.state().unwrap();
    let mut next = manifest("gpu", Slot::VulkanDriver, b"driver 2", vec![], 0);
    next.version = "2".into();
    let (raw, _) = signed_setup(next.clone());
    let old_path = store.payload_path("gpu").unwrap();
    let prefix = store.root().join("prefixes/steam/save");
    fs::create_dir_all(prefix.parent().unwrap()).unwrap();
    fs::write(&prefix, b"player").unwrap();
    store.hold("gpu").unwrap();
    assert!(matches!(import_update(&store, &raw, ABI, &keys), Err(ComponentError::Held(_))));
    store.unhold("gpu").unwrap();
    assert!(import_update(&store, &raw, ABI, &[]).is_err());
    import_update(&store, &raw, ABI, &keys).unwrap();
    install(store.root(), &store, &next, b"driver 2");
    // Importing an identical catalog twice must not consume the one usable recovery point.
    import_update(&store, &raw, ABI, &keys).unwrap();
    store.collect().unwrap();
    assert_eq!(fs::read(&old_path).unwrap(), b"driver 1");
    assert_eq!(fs::read(store.payload_path("gpu").unwrap()).unwrap(), b"driver 2");
    assert!(has_rollback(&store).unwrap());
    store.hold("gpu").unwrap();
    assert!(matches!(rollback(&store, ABI, &keys), Err(ComponentError::Held(_))));
    store.unhold("gpu").unwrap();
    let lease = store.root().join("sessions/live.json");
    fs::create_dir_all(lease.parent().unwrap()).unwrap();
    fs::write(&lease, b"{}").unwrap();
    assert!(matches!(rollback(&store, ABI, &keys), Err(ComponentError::SessionActive)));
    fs::remove_file(lease).unwrap();
    assert!(rollback(&store, ABI, &["f".repeat(64)]).is_err());
    fs::write(&old_path, b"tampered").unwrap();
    assert!(rollback(&store, ABI, &keys).is_err());
    assert_eq!(fs::read_to_string(store.root().join(FILE_NAME)).unwrap(), raw);
    assert_eq!(store.state().unwrap().installed["gpu"].version, "2");
    fs::write(&old_path, b"driver 1").unwrap();
    rollback(&store, ABI, &keys).unwrap();
    assert_eq!(store.state().unwrap(), original);
    assert_eq!(fs::read_to_string(store.root().join(FILE_NAME)).unwrap(), old);
    assert_eq!(fs::read(prefix).unwrap(), b"player");
    assert!(!has_rollback(&store).unwrap());
    assert!(rollback(&store, ABI, &keys).is_err());
}

#[test]
fn restored_driver_selection_follows_the_previous_signed_setup() {
    let (store, old, keys) = old_driver();
    let new = manifest("gpu-next", Slot::VulkanDriver, b"driver 2", vec![], 0);
    let (raw, _) = signed_setup(new.clone());
    import_update(&store, &raw, ABI, &keys).unwrap();
    install(store.root(), &store, &new, b"driver 2");
    store.select(&catalog(vec![new]), crate::tier::GpuTier::Mali, Slot::VulkanDriver, "gpu-next").unwrap();
    assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "gpu-next");
    rollback(&store, ABI, &keys).unwrap();
    assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "gpu");
    assert_eq!(fs::read_to_string(store.root().join(FILE_NAME)).unwrap(), old);
    // Rolling back never deletes the new build or its data.
    assert_eq!(fs::read(store.payload_path("gpu-next").unwrap()).unwrap(), b"driver 2");
}

#[test]
fn interrupted_catalog_transaction_restores_files_and_state_together() {
    for step in [Step::AfterJournal, Step::AfterPlace, Step::WriteState, Step::AfterState] {
        let (store, _, keys) = old_driver();
        let new = manifest("gpu", Slot::VulkanDriver, b"driver 2", vec![], 0);
        let (raw, _) = signed_setup(new);
        import_update(&store, &raw, ABI, &keys).unwrap();
        let before = SetupFiles::read(&store).unwrap();
        let mut state = store.state().unwrap();
        let mut next = state.clone();
        next.selected.clear();
        let after = SetupFiles { setup: Some("replacement".into()), backup: None };
        let outcome = store.replace_setup(&mut state, next.clone(), after, &|s| {
            if s == step { Fault::Crash } else { Fault::None }
        });
        assert!(matches!(outcome, Err(ComponentError::Crashed)));
        let result = store.recover().unwrap();
        if step == Step::AfterState {
            assert_eq!(result, Recovery::RolledForward);
            assert_eq!(store.state().unwrap(), next);
            assert_eq!(SetupFiles::read(&store).unwrap().setup.unwrap(), "replacement");
            assert!(!has_rollback(&store).unwrap());
        } else {
            assert_eq!(result, Recovery::RolledBack);
            assert_eq!(store.state().unwrap().selected[&Slot::VulkanDriver], "gpu");
            assert_eq!(SetupFiles::read(&store).unwrap(), before);
            assert!(has_rollback(&store).unwrap());
        }
    }
}

#[test]
fn signed_catalog_rejects_ambiguous_and_unaddressable_volume_sizes() {
    let mut item = manifest("root", Slot::Rootfs, b"abc", vec![], 0);
    item.size = 10_000;
    let mut doc = serde_json::to_value(catalog(vec![item])).unwrap();
    for invalid in [json!(0), json!(null), json!(1), json!(-1), json!(1.2), json!(10000)] {
        doc["components"][0]["partSize"] = invalid;
        assert!(Catalog::parse(&doc.to_string(), ABI).is_err());
    }
    doc["components"][0]["partSize"] = json!(4);
    let catalog = Catalog::parse(&doc.to_string(), ABI).unwrap();
    let last = crate::download::Volume::at(&catalog.components[0], 10_000).unwrap();
    assert_eq!(last.suffix, ".part2500");
    assert_eq!(last.size, 4);
    assert!(crate::download::Volume::at(&catalog.components[0], 10_001).is_err());
}
