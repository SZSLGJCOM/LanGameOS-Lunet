use std::fs;

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};

use super::*;
use crate::tests::{ABI, scratch};

fn catalog() -> Value {
    json!({"schema": 1, "components": [{
        "id": "root", "slot": "rootfs", "version": "1", "schema": 1,
        "abi": ABI, "sha256": "0".repeat(64), "size": 3,
        "file": "root.tar.zst", "source": "main"
    }]})
}

fn bundle() -> Value {
    json!({"schema": 1, "catalog": catalog().to_string(),
        "sources": json!({"sources": {"main": "https://downloads.example/root"},
            "mirrors": {"main": ["https://mirror.example", "https://downloads.example/root"]}}).to_string()})
}

fn check(value: &Value) -> Result<Preview> {
    preview(&value.to_string(), ABI, false, &[])
}

#[test]
fn preview_reports_counts_hosts_and_existing_unsigned_policy() {
    let preview = check(&bundle()).unwrap();
    assert_eq!(preview.component_count, 1);
    assert_eq!(preview.download_bytes, 3);
    assert_eq!(preview.hosts, ["downloads.example", "mirror.example"]);
    assert_eq!(preview.signature, "unsigned");
    assert_eq!(preview.proxy_host, None);
}

#[test]
fn invalid_catalog_cannot_be_imported() {
    for (key, value) in [
        ("abi", json!("x86_64")),
        ("sha256", json!("bad")),
        ("file", json!("../escape")),
    ] {
        let mut cat = catalog();
        cat["components"][0][key] = value;
        let mut b = bundle();
        b["catalog"] = cat.to_string().into();
        assert!(check(&b).is_err(), "{key}");
    }
    let mut b = bundle();
    b["catalog"] = json!({"schema": 1, "components": []}).to_string().into();
    assert!(check(&b).is_err());
}

#[test]
fn bundle_cannot_install_trust_keys_or_unknown_fields() {
    for key in ["trustedKeys", "trusted_keys", "somethingNew"] {
        let mut b = bundle();
        b[key] = json!(["0".repeat(64)]);
        assert!(check(&b).is_err(), "{key}");
    }
    let mut b = bundle();
    b["schema"] = 2.into();
    assert!(matches!(
        check(&b),
        Err(ComponentError::UnsupportedSchema(2))
    ));
    assert!(preview(&" ".repeat(MAX_BYTES + 1), ABI, false, &[]).is_err());
}

#[test]
fn every_payload_source_and_mirror_is_validated_without_exposing_credentials() {
    for url in [
        "http://downloads.example",
        "https:///path",
        "https://user:secret@downloads.example",
        "https://downloads.example:0",
        "https://downloads.example:bad",
        "https://downloads.example?token=secret",
        "https://downloads.example#fragment",
        "https://downloads.example\\other",
    ] {
        for mirror in [false, true] {
            let mut sources = json!({"sources": {"main": "https://downloads.example"}});
            if mirror {
                sources["mirrors"] = json!({"main": [url]});
            } else {
                sources["sources"]["main"] = url.into();
            }
            let mut b = bundle();
            b["sources"] = sources.to_string().into();
            let error = check(&b).unwrap_err().to_string();
            assert!(!error.contains("secret"), "{error}");
        }
    }
    let mut b = bundle();
    b["sources"] = json!({"sources": {}}).to_string().into();
    assert!(matches!(
        check(&b),
        Err(ComponentError::SourceNotConfigured(_))
    ));
}

#[test]
fn debug_loopback_and_proxy_follow_existing_source_policy() {
    let mut b = bundle();
    b["sources"] = json!({"sources": {"main": "http://127.0.0.1:8765"},
        "proxy": "http://[::1]:8080"})
    .to_string()
    .into();
    assert!(check(&b).is_err());
    let p = preview(&b.to_string(), ABI, true, &[]).unwrap();
    assert_eq!(p.hosts, ["127.0.0.1"]);
    assert_eq!(p.proxy_host.as_deref(), Some("::1"));
    b["sources"] = json!({"sources": {"main": "http://192.168.1.2:8765"}})
        .to_string()
        .into();
    assert!(preview(&b.to_string(), ABI, true, &[]).is_err());
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn signature_uses_exact_catalog_bytes_and_only_external_trust() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let trusted = [hex(key.verifying_key().as_bytes())];
    let mut b = bundle();
    let exact_catalog = format!("{}\n", catalog());
    b["catalog"] = exact_catalog.clone().into();
    b["signature"] = hex(&key
        .sign(&signature::signed_message(&exact_catalog))
        .to_bytes())
    .into();
    assert_eq!(
        preview(&b.to_string(), ABI, false, &trusted)
            .unwrap()
            .signature,
        "verified"
    );
    let stranger = hex(SigningKey::from_bytes(&[9; 32]).verifying_key().as_bytes());
    assert!(preview(&b.to_string(), ABI, false, &[stranger]).is_err());
    b["catalog"] = exact_catalog.trim_end().into();
    assert!(preview(&b.to_string(), ABI, false, &trusted).is_err());
    b.as_object_mut().unwrap().remove("signature");
    assert!(preview(&b.to_string(), ABI, false, &trusted).is_err());
}

#[test]
fn import_replaces_one_config_and_preserves_installs_and_failed_imports() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    fs::write(root.join("catalog.json"), b"legacy").unwrap();
    fs::write(root.join("state.json"), b"existing state").unwrap();
    fs::write(root.join(FILE_NAME), b"previous setup").unwrap();
    let mut bad = bundle();
    bad["schema"] = 2.into();
    assert!(import(&store, &bad.to_string(), ABI, false, &[]).is_err());
    assert_eq!(fs::read(root.join(FILE_NAME)).unwrap(), b"previous setup");
    let raw = format!("{}\n", bundle());
    import(&store, &raw, ABI, false, &[]).unwrap();
    assert_eq!(fs::read_to_string(root.join(FILE_NAME)).unwrap(), raw);
    assert_eq!(fs::read(root.join("catalog.json")).unwrap(), b"legacy");
    assert_eq!(
        fs::read(root.join("state.json")).unwrap(),
        b"existing state"
    );
    assert!(!root.join("setup.json.tmp").exists());
}

#[test]
fn import_refuses_a_session_but_preview_stays_available() {
    let root = scratch();
    let store = Store::open(&root).unwrap();
    fs::create_dir(root.join("sessions")).unwrap();
    fs::write(root.join("sessions/live.json"), b"not even valid json").unwrap();
    let raw = bundle().to_string();
    assert!(preview(&raw, ABI, false, &[]).is_ok());
    assert!(matches!(
        import(&store, &raw, ABI, false, &[]),
        Err(ComponentError::SessionActive)
    ));
    assert!(!root.join(FILE_NAME).exists());
}
