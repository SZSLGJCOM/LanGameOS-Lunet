use super::{
    GUEST_LSOF_REL, InstallError, InstallOutcome, install_lsof, install_transitional_bundle,
    missing_table_helper_error, sha256_hex,
};
use std::fs;

#[test]
fn rejects_wrong_payload_hash_without_writing() {
    let dir = std::env::temp_dir().join(format!(
        "lunet-lsof-hash-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("temp rootfs");
    let payload = b"not-an-elf-just-payload-bytes";
    let real = sha256_hex(payload);
    let wrong = "0".repeat(64);
    let err = install_lsof(&dir, payload, &wrong).expect_err("must reject");
    match err {
        InstallError::HashMismatch { expected, actual } => {
            assert_eq!(expected, wrong);
            assert_eq!(actual, real);
        }
        other => panic!("unexpected {other}"),
    }
    assert!(!dir.join(GUEST_LSOF_REL).exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_empty_payload() {
    let dir = std::env::temp_dir().join("lunet-lsof-empty-payload");
    let _ = fs::create_dir_all(&dir);
    let err = install_lsof(&dir, b"", &"ab".repeat(32)).expect_err("empty");
    assert!(matches!(err, InstallError::EmptyPayload));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn writes_then_is_idempotent() {
    let dir = std::env::temp_dir().join(format!(
        "lunet-lsof-idemp-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let payload = b"lunet-lsof-test-payload-v1";
    let pin = sha256_hex(payload);
    let first = install_lsof(&dir, payload, &pin).expect("write");
    assert_eq!(first, InstallOutcome::Wrote);
    let dest = dir.join(GUEST_LSOF_REL);
    assert_eq!(fs::read(&dest).expect("read back"), payload);
    let second = install_lsof(&dir, payload, &pin).expect("again");
    assert_eq!(second, InstallOutcome::Unchanged);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pin_is_not_a_verified_device_fingerprint_format_check() {
    // Device Verified ICD pins live elsewhere; this helper only accepts a 64-char payload hash.
    assert!(matches!(
        super::install::normalized_pin(
            "df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0dX"
        ),
        Err(InstallError::InvalidPin)
    ));
    assert!(
        super::install::normalized_pin(
            "DF3793E8F7B4766C2BBA45D44872E7B9B65DFBFF23E87F42F1F7CBEDCFD6ED0D"
        )
        .is_ok()
    );
}

#[test]
fn installs_bundle_then_is_idempotent() {
    let dir = std::env::temp_dir().join(format!(
        "lunet-lsof-bundle-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let payload = b"lunet-lsof-transitional-elf-bytes";
    let pin = sha256_hex(payload);
    let bash = b"#!/bin/sh\necho recovery\n";
    let (first, wrote_bash) =
        install_transitional_bundle(&dir, payload, &pin, bash).expect("bundle");
    assert_eq!(first, InstallOutcome::Wrote);
    assert!(wrote_bash);
    assert_eq!(
        std::fs::read(dir.join(GUEST_LSOF_REL)).expect("elf"),
        payload
    );
    assert_eq!(
        std::fs::read(dir.join("usr/local/bin/lsof.bash")).expect("bash"),
        bash
    );
    let (second, wrote_bash_again) =
        install_transitional_bundle(&dir, payload, &pin, bash).expect("again");
    assert_eq!(second, InstallOutcome::Unchanged);
    assert!(!wrote_bash_again);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bundle_rejects_wrong_hash_before_writing_either_file() {
    let dir = std::env::temp_dir().join(format!(
        "lunet-lsof-bundle-bad-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let payload = b"payload-bytes";
    let err = install_transitional_bundle(&dir, payload, &"0".repeat(64), b"#!/bin/sh\n")
        .expect_err("hash");
    assert!(matches!(err, InstallError::HashMismatch { .. }));
    assert!(!dir.join(GUEST_LSOF_REL).exists());
    assert!(!dir.join("usr/local/bin/lsof.bash").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_table_helper_error_refuses_forged_identity() {
    let error = std::io::Error::new(std::io::ErrorKind::NotFound, "program not found");
    let message = missing_table_helper_error("bash", &error);
    assert!(message.contains("required table helper `bash`"));
    assert!(message.contains("refusing to invent socket identity"));
}
