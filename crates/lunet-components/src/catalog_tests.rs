use ed25519_dalek::{Signer, SigningKey};

use crate::error::ComponentError;
use crate::manifest::{Catalog, Slot, SourceConfig, dev_http_base};
use crate::session::guest_dir;
use crate::signature::{self, Verdict};
use crate::tests::{catalog, manifest};
use crate::tier::GpuTier;

#[test]
fn component_slots_round_trip_and_wine_requires_an_entry() {
    assert_eq!(Slot::ALL.len(), 13);
    for slot in Slot::ALL {
        assert_eq!(Slot::parse(slot.name()), Some(slot));
    }
    assert_eq!(Slot::parse("fexRootfs"), Some(Slot::FexRootfs));
    assert_eq!(Slot::parse("fexRootfsDir"), Some(Slot::FexRootfsDir));
    assert_eq!(Slot::parse("smokeHello"), Some(Slot::SmokeHello));
    assert_eq!(Slot::parse("fexDll"), Some(Slot::FexDll));
    assert_eq!(Slot::parse("fex-dll"), Some(Slot::FexDll));
    assert!(!Slot::FexRootfs.is_rootfs() && !Slot::Wine.is_rootfs() && !Slot::FexDll.is_rootfs());
    assert!(!Slot::FexRootfsDir.is_rootfs() && !Slot::SmokeHello.is_rootfs());
    assert_eq!(guest_dir(Slot::FexRootfs).unwrap(), "/opt/lunet/fex-rootfs");
    assert_eq!(
        guest_dir(Slot::FexRootfsDir).unwrap(),
        "/opt/lunet/fex-rootfs-dir"
    );
    assert_eq!(
        guest_dir(Slot::SmokeHello).unwrap(),
        "/opt/lunet/smoke-hello"
    );
    assert_eq!(guest_dir(Slot::Wine).unwrap(), "/opt/lunet/wine");
    assert_eq!(guest_dir(Slot::FexDll).unwrap(), "/opt/lunet/fex-dll");

    let mut wine = manifest("wine", Slot::Wine, b"w", vec![], 0);
    wine.entry = None;
    let json = serde_json::to_string(&catalog(vec![wine])).unwrap();
    assert!(
        Catalog::parse(&json, "arm64-v8a")
            .unwrap_err()
            .to_string()
            .contains("entry")
    );
}

#[test]
fn steam_proton_checks_the_launcher_and_guest_abi() {
    let mut tool = manifest("p11", Slot::SteamProton, b"tool", vec![], 0);
    let parse = |tool| {
        Catalog::parse(
            &serde_json::to_string(&catalog(vec![tool])).unwrap(),
            "arm64-v8a",
        )
    };
    tool.entry = Some("lunet-proton".into());
    assert!(matches!(
        parse(tool.clone()),
        Err(ComponentError::AbiMismatch { .. })
    ));
    tool.abi = "aarch64-linux".into();
    assert_eq!(
        parse(tool.clone()).unwrap().get("p11").unwrap().slot,
        Slot::SteamProton
    );
    for entry in [None, Some("bin/wine".into())] {
        tool.entry = entry;
        assert!(matches!(
            parse(tool.clone()),
            Err(ComponentError::InvalidManifest(_))
        ));
    }
}

#[test]
fn catalog_accepts_fex_foreign_abis_and_skips_unknown_slots() {
    let json = r#"{
      "schema": 1,
      "components": [
        {
          "id": "lunet-rootfs-m1",
          "slot": "rootfs",
          "version": "m1",
          "schema": 1,
          "abi": "arm64-v8a",
          "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          "size": 1,
          "file": "rootfs.tar.zst",
          "source": "local",
          "gpuTiers": [],
          "priority": 100
        },
        {
          "id": "lunet-panvk",
          "slot": "vulkanDriver",
          "version": "v1",
          "schema": 1,
          "abi": "arm64-v8a",
          "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
          "size": 1,
          "file": "panvk.tar.zst",
          "entry": "icd.json",
          "source": "local",
          "gpuTiers": ["mali"],
          "priority": 100
        },
        {
          "id": "lunet-fex-x86emulator-fex2610-armv8.2",
          "slot": "x86Emulator",
          "version": "fex-2610-armv8.2",
          "schema": 1,
          "abi": "arm64-v8a",
          "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
          "size": 1,
          "file": "fex.tar.zst",
          "entry": "bin/FEXInterpreter",
          "source": "local",
          "gpuTiers": [],
          "priority": 100
        },
        {
          "id": "lunet-fex-rootfs-ubuntu-24.04",
          "slot": "fexRootfs",
          "version": "ubuntu-24.04",
          "schema": 1,
          "abi": "x86_64-rootfs",
          "sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
          "size": 1,
          "file": "fex-rootfs.tar.zst",
          "entry": "Ubuntu_24_04.sqsh",
          "source": "local",
          "gpuTiers": [],
          "priority": 100
        },
        {
          "id": "lunet-fex-smoke-hello-x86_64-static",
          "slot": "smokeHello",
          "version": "smoke",
          "schema": 1,
          "abi": "x86_64-static",
          "sha256": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
          "size": 1,
          "file": "smoke.tar.zst",
          "entry": "hello-x86_64-static",
          "source": "local",
          "gpuTiers": [],
          "priority": 10
        },
        {
          "id": "future-aux",
          "slot": "totallyUnknownSlot",
          "version": "1",
          "schema": 1,
          "abi": "arm64-v8a",
          "sha256": "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
          "size": 1,
          "file": "aux.tar.zst",
          "source": "local",
          "gpuTiers": [],
          "priority": 1
        }
      ]
    }"#;
    let cat = Catalog::parse(json, "arm64-v8a").expect("FEX catalog must parse on arm64-v8a");
    assert_eq!(
        cat.components.len(),
        5,
        "unknown slot skipped; known FEX entries kept"
    );
    assert!(cat.get("lunet-fex-rootfs-ubuntu-24.04").is_ok());
    assert!(cat.get("lunet-fex-smoke-hello-x86_64-static").is_ok());
    assert!(cat.get("future-aux").is_err());

    let dir = r#"{
      "schema": 1,
      "components": [{
          "id": "lunet-fex-rootfs-dir",
          "slot": "fexRootfsDir",
          "version": "1",
          "schema": 1,
          "abi": "x86_64-rootfs-dir",
          "sha256": "1111111111111111111111111111111111111111111111111111111111111111",
          "size": 1,
          "file": "dir.tar.zst",
          "source": "local",
          "gpuTiers": [],
          "priority": 1
      }]
    }"#;
    assert!(Catalog::parse(dir, "arm64-v8a").is_ok());
}

#[test]
fn catalog_accepts_arm64x_wine_and_dxvk_with_arm64ec_fex_dlls() {
    let json = r#"{
      "schema": 1,
      "components": [
        {
          "id": "wine-arm64ec",
          "slot": "wine",
          "version": "11.0-arm64x",
          "schema": 1,
          "abi": "arm64x-linux",
          "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          "size": 1,
          "file": "wine.tar.zst",
          "entry": "bin/wine",
          "source": "local",
          "gpuTiers": [],
          "priority": 100
        },
        {
          "id": "dxvk-arm64x",
          "slot": "dxvk",
          "version": "3.1",
          "schema": 1,
          "abi": "win-dll-arm64x",
          "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
          "size": 1,
          "file": "dxvk.tar.zst",
          "source": "local",
          "gpuTiers": [],
          "priority": 100
        },
        {
          "id": "fex-dll-2610",
          "slot": "fexDll",
          "version": "2610",
          "schema": 1,
          "abi": "win-dll-arm64ec",
          "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
          "size": 1,
          "file": "fexdll.tar.zst",
          "source": "local",
          "gpuTiers": [],
          "priority": 100
        }
      ]
    }"#;
    let cat = Catalog::parse(json, "arm64-v8a").expect("ARM64EC/ARM64X catalog must parse");
    assert_eq!(cat.components.len(), 3);
    assert_eq!(cat.get("fex-dll-2610").unwrap().slot, Slot::FexDll);
}

fn sources(base: &str) -> SourceConfig {
    SourceConfig {
        sources: [("dev".to_owned(), base.to_owned())].into_iter().collect(),
        ..SourceConfig::default()
    }
}

#[test]
fn dev_http_accepts_only_emulator_host_and_loopback() {
    for ok in [
        "http://10.0.2.2:8765",
        "http://10.0.2.2",
        "http://127.0.0.1:80/c",
        "http://localhost:8765/a/b",
    ] {
        assert!(dev_http_base(ok), "{ok}");
    }
    for bad in [
        "https://10.0.2.2",
        "http://10.0.2.3:8765",
        "http://example.com",
        "http://10.0.2.2.example.com",
        "http://user@10.0.2.2",
        "http://10.0.2.2:",
        "http://10.0.2.2:99999x",
        "http://10.0.2.2:123456",
        "ftp://10.0.2.2",
    ] {
        assert!(!dev_http_base(bad), "{bad}");
    }
}

#[test]
fn cleartext_source_needs_the_dev_flag() {
    let mut c = manifest("dxvk-test", Slot::Dxvk, b"x", vec![], 0);
    c.source = "dev".into();
    c.file = "dxvk-test-1.tar.zst".into();
    let dev = sources("http://10.0.2.2:8765/");
    assert!(dev.url_for(&c).is_err());
    assert!(dev.url_for_with(&c, false).is_err());
    assert_eq!(
        dev.url_for_with(&c, true).unwrap(),
        "http://10.0.2.2:8765/dxvk-test-1.tar.zst"
    );
    // The flag never opens other cleartext hosts, and https keeps working either way.
    assert!(
        sources("http://192.168.1.2:8765")
            .url_for_with(&c, true)
            .is_err()
    );
    assert!(
        sources("http://10.0.2.2 :1")
            .url_for_with(&c, true)
            .is_err()
    );
    assert_eq!(
        sources("https://m.invalid/c")
            .url_for_with(&c, true)
            .unwrap(),
        "https://m.invalid/c/dxvk-test-1.tar.zst"
    );
}

#[test]
fn tier_names_round_trip() {
    for tier in GpuTier::ALL {
        assert_eq!(GpuTier::parse(tier.name()), Some(tier));
    }
    assert_eq!(GpuTier::parse("adreno"), None);
}

#[test]
fn signature_policy_requires_a_trusted_signature_once_keys_exist() {
    let key = "a".repeat(64);
    let good = "b".repeat(128);
    let verify = |k: &str, m: &[u8], s: &str| {
        k == key && s == good && m.starts_with(signature::SIGNING_CONTEXT)
    };
    let json = r#"{"schema":1,"components":[]}"#;
    assert_eq!(
        signature::check(json, None, &[], &verify).unwrap(),
        Verdict::Unsigned
    );
    let trusted =
        signature::parse_trusted_keys(&format!("[\"{}\",\"{key}\"]", "c".repeat(64))).unwrap();
    assert_eq!(
        signature::check(json, Some(&good), &trusted, &verify).unwrap(),
        Verdict::Verified(1)
    );
    assert!(matches!(
        signature::check(json, None, &trusted, &verify),
        Err(ComponentError::Signature(_))
    ));
    assert!(signature::check(json, Some(&"d".repeat(128)), &trusted, &verify).is_err());
    assert!(signature::check(json, Some("zz"), &trusted, &verify).is_err());
    assert!(signature::parse_trusted_keys("[\"ABC\"]").is_err());
    assert!(signature::signed_message(json).ends_with(json.as_bytes()));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn keypair(seed: u8) -> (SigningKey, String) {
    let key = SigningKey::from_bytes(&[seed; 32]);
    let public = hex(key.verifying_key().as_bytes());
    (key, public)
}

fn sign(key: &SigningKey, catalog: &str) -> String {
    hex(&key.sign(&signature::signed_message(catalog)).to_bytes())
}

const CATALOG: &str = r#"{"schema":1,"components":[]}"#;

#[test]
fn ed25519_signature_over_the_exact_catalog_is_accepted() {
    let (key, public) = keypair(7);
    let (_, other) = keypair(9);
    let sig = sign(&key, CATALOG);
    assert!(signature::ed25519_verify(
        &public,
        &signature::signed_message(CATALOG),
        &sig
    ));
    let trusted = vec![other.clone(), public.clone()];
    assert_eq!(
        signature::check_ed25519(CATALOG, Some(&sig), &trusted).unwrap(),
        Verdict::Verified(1)
    );
    // Surrounding whitespace of the signature file is tolerated.
    assert_eq!(
        signature::check_ed25519(CATALOG, Some(&format!("{sig}\n")), &trusted).unwrap(),
        Verdict::Verified(1)
    );
    assert_eq!(
        signature::check_ed25519(CATALOG, None, &[]).unwrap(),
        Verdict::Unsigned
    );
}

#[test]
fn tampered_unknown_key_missing_or_malformed_signatures_are_refused() {
    let (key, public) = keypair(7);
    let (stranger, stranger_public) = keypair(11);
    let trusted = vec![public.clone()];
    let sig = sign(&key, CATALOG);
    let refused = |r: crate::error::Result<Verdict>| matches!(r, Err(ComponentError::Signature(_)));
    // Tampered content (one byte changed) and a signature without the context prefix.
    let tampered = CATALOG.replace("[]", "[ ]");
    assert!(refused(signature::check_ed25519(
        &tampered,
        Some(&sig),
        &trusted
    )));
    let raw = hex(&key.sign(CATALOG.as_bytes()).to_bytes());
    assert!(refused(signature::check_ed25519(
        CATALOG,
        Some(&raw),
        &trusted
    )));
    // Signed by a key that is not trusted.
    assert!(refused(signature::check_ed25519(
        CATALOG,
        Some(&sign(&stranger, CATALOG)),
        &trusted
    )));
    assert!(
        signature::check_ed25519(CATALOG, Some(&sign(&stranger, CATALOG)), &[stranger_public])
            .is_ok()
    );
    // Missing, malformed, flipped-bit signatures.
    assert!(refused(signature::check_ed25519(CATALOG, None, &trusted)));
    assert!(refused(signature::check_ed25519(
        CATALOG,
        Some("zz"),
        &trusted
    )));
    assert!(refused(signature::check_ed25519(
        CATALOG,
        Some(&sig.to_uppercase()),
        &trusted
    )));
    let mut flipped = sig.clone().into_bytes();
    flipped[0] = if flipped[0] == b'0' { b'1' } else { b'0' };
    assert!(refused(signature::check_ed25519(
        CATALOG,
        Some(&String::from_utf8(flipped).unwrap()),
        &trusted
    )));
    // A trusted key that is not a curve point never verifies.
    assert!(!signature::ed25519_verify(
        &"f".repeat(64),
        &signature::signed_message(CATALOG),
        &sig
    ));
}
