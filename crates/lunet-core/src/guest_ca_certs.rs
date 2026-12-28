//! Guest TLS CA certificate bundle provisioning for Linux guest sessions.
//!
//! Freshly unpacked `lunet-rootfs-steamos-aarch64` trees ship Arch Linux's
//! `/etc/ssl/certs/ca-certificates.crt -> ../../ca-certificates/extracted/tls-ca-bundle.pem`
//! symlinks without pre-extracting `tls-ca-bundle.pem`. Without that file every HTTPS request
//! inside the guest (including Steam's first-run client bootstrap updater) fails immediately with
//! `CURLE_SSL_CACERT_BADFILE` / `http error 0` (`exit 254`).
//!
//! When the guest rootfs lacks a readable non-empty CA bundle, this module synthesizes one from
//! Android's read-only system trust store (`/apex/com.android.conscrypt/cacerts` on Android 14+,
//! falling back to `/system/etc/security/cacerts`) into `<runtime>/tls-ca-bundle.pem` and binds
//! it over the standard Linux CA bundle paths so both `NativeDirect` (zero-PRoot) and `PRoot`
//! verify HTTPS out of the box without mutating content-addressed rootfs trees.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// File name written inside the session runtime dir (bound at `/run/lunet`).
pub const CA_BUNDLE_NAME: &str = "tls-ca-bundle.pem";
/// Guest path inside `/run/lunet` for `SSL_CERT_FILE` / `CURL_CA_BUNDLE`.
pub const GUEST_RUNTIME_CA_BUNDLE: &str = "/run/lunet/tls-ca-bundle.pem";
/// Standard guest paths bound to the synthesized bundle when missing/dangling in the rootfs.
pub const GUEST_CA_BIND_TARGETS: &[&str] = &[
    "/etc/ca-certificates/extracted/tls-ca-bundle.pem",
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/ssl/certs/ca-bundle.crt",
    "/etc/ssl/cert.pem",
];

/// Android read-only system trust stores in preference order.
pub const ANDROID_SYSTEM_CACERT_DIRS: &[&str] = &[
    "/apex/com.android.conscrypt/cacerts",
    "/system/etc/security/cacerts",
];

const PEM_BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const PEM_END: &str = "-----END CERTIFICATE-----";
/// Minimum plausible CA bundle size (a single X.509 PEM cert is ~1 KiB).
const MIN_VALID_BUNDLE_BYTES: u64 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaBundleOutcome {
    /// Rootfs already contains a valid, non-empty CA bundle (no host synthesis needed).
    RootfsPresent,
    /// Reused or synthesized a bundle at `host_path` from `source_dir` (`cert_count` PEM blocks).
    Synthesized {
        host_path: PathBuf,
        source_dir: Option<PathBuf>,
        cert_count: usize,
        reused: bool,
    },
    /// Rootfs lacked a bundle and no readable system CA store was found.
    Unavailable,
}

fn is_bundle_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() >= MIN_VALID_BUNDLE_BYTES)
}

/// Check the usual distribution paths for a file large enough to hold a CA bundle.
pub fn rootfs_has_valid_ca_bundle(rootfs: &Path) -> bool {
    [
        "etc/ca-certificates/extracted/tls-ca-bundle.pem",
        "etc/ssl/certs/ca-certificates.crt",
    ]
    .iter()
    .any(|path| is_bundle_file(&rootfs.join(path)))
}

/// Extract all `-----BEGIN CERTIFICATE-----` ... `-----END CERTIFICATE-----` PEM blocks
/// from a single Android `.0` trust store file (which also contains human-readable OpenSSL
/// text headers outside the PEM markers).
pub fn extract_pem_blocks(raw: &str, out: &mut String) -> usize {
    let mut count = 0usize;
    let mut inside = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == PEM_BEGIN {
            inside = true;
            out.push_str(PEM_BEGIN);
            out.push('\n');
        } else if inside {
            out.push_str(trimmed);
            out.push('\n');
            if trimmed == PEM_END {
                inside = false;
                count += 1;
            }
        }
    }
    count
}

/// Collect PEM certificates from the first readable non-empty directory in `store_dirs`.
pub fn collect_pem_bundle(store_dirs: &[&Path]) -> Option<(PathBuf, String, usize)> {
    for &dir in store_dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        let mut bundle = String::new();
        let mut count = 0usize;
        for path in paths {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            count += extract_pem_blocks(&text, &mut bundle);
        }
        if count > 0 && bundle.len() as u64 >= MIN_VALID_BUNDLE_BYTES {
            return Some((dir.to_path_buf(), bundle, count));
        }
    }
    None
}

/// Ensure a valid TLS CA bundle is available for the guest session.
///
/// If `rootfs` already has a readable CA bundle, returns [`CaBundleOutcome::RootfsPresent`].
/// Otherwise reuses `<runtime>/tls-ca-bundle.pem` when already present and valid, or
/// synthesizes it atomically from `store_dirs`.
pub fn ensure_ca_bundle_from(
    rootfs: &Path,
    runtime: &Path,
    store_dirs: &[&Path],
) -> io::Result<CaBundleOutcome> {
    if rootfs_has_valid_ca_bundle(rootfs) {
        return Ok(CaBundleOutcome::RootfsPresent);
    }
    let dst = runtime.join(CA_BUNDLE_NAME);
    if is_bundle_file(&dst) {
        return Ok(CaBundleOutcome::Synthesized {
            host_path: dst,
            source_dir: None,
            cert_count: 0,
            reused: true,
        });
    }
    let Some((source_dir, bundle, cert_count)) = collect_pem_bundle(store_dirs) else {
        return Ok(CaBundleOutcome::Unavailable);
    };
    fs::create_dir_all(runtime)?;
    let tmp = runtime.join(format!(".{CA_BUNDLE_NAME}.tmp"));
    fs::write(&tmp, bundle.as_bytes())?;
    fs::rename(&tmp, &dst)?;
    Ok(CaBundleOutcome::Synthesized {
        host_path: dst,
        source_dir: Some(source_dir),
        cert_count,
        reused: false,
    })
}

/// Production entry point using [`ANDROID_SYSTEM_CACERT_DIRS`].
pub fn ensure_ca_bundle(rootfs: &Path, runtime: &Path) -> io::Result<CaBundleOutcome> {
    let dirs: Vec<&Path> = ANDROID_SYSTEM_CACERT_DIRS.iter().map(Path::new).collect();
    ensure_ca_bundle_from(rootfs, runtime, &dirs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lunet-ca-test-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_cert_file(tag: &str) -> String {
        let body = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA0123456789abcdef\n".repeat(12);
        format!(
            "Certificate:\n    Subject: CN={tag}\n{PEM_BEGIN}\n{body}{PEM_END}\nSHA1 Fingerprint=AA:BB\n"
        )
    }

    #[test]
    fn extract_pem_strips_android_metadata_lines() {
        let raw = format!("{}\n{}", fake_cert_file("RootA"), fake_cert_file("RootB"));
        let mut out = String::new();
        let count = extract_pem_blocks(&raw, &mut out);
        assert_eq!(count, 2);
        assert!(!out.contains("Subject:"));
        assert!(!out.contains("Fingerprint"));
        assert!(out.starts_with(PEM_BEGIN));
        assert!(out.trim_end().ends_with(PEM_END));
    }

    #[test]
    fn synthesizes_bundle_when_rootfs_missing_tls_bundle_and_reuses_it() {
        let root = temp_dir("synth");
        let rootfs = root.join("rootfs");
        let runtime = root.join("runtime");
        let store_empty = root.join("empty-store");
        let store_ok = root.join("conscrypt-store");
        fs::create_dir_all(rootfs.join("etc/ssl/certs")).unwrap();
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(&store_empty).unwrap();
        fs::create_dir_all(&store_ok).unwrap();
        fs::write(store_ok.join("01419da9.0"), fake_cert_file("DigiCert")).unwrap();
        fs::write(store_ok.join("04f60c28.0"), fake_cert_file("ISRG")).unwrap();

        let outcome =
            ensure_ca_bundle_from(&rootfs, &runtime, &[&store_empty, &store_ok]).unwrap();
        match outcome {
            CaBundleOutcome::Synthesized {
                host_path,
                source_dir,
                cert_count,
                reused,
            } => {
                assert_eq!(host_path, runtime.join(CA_BUNDLE_NAME));
                assert_eq!(source_dir.as_deref(), Some(store_ok.as_path()));
                assert_eq!(cert_count, 2);
                assert!(!reused);
                let text = fs::read_to_string(&host_path).unwrap();
                assert_eq!(text.matches(PEM_BEGIN).count(), 2);
            }
            other => panic!("expected Synthesized, got {other:?}"),
        }

        // Second call reuses the synthesized file immediately.
        let second =
            ensure_ca_bundle_from(&rootfs, &runtime, &[&store_empty, &store_ok]).unwrap();
        assert!(matches!(
            second,
            CaBundleOutcome::Synthesized { reused: true, .. }
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_synthesis_when_rootfs_already_has_valid_ca_bundle() {
        let root = temp_dir("present");
        let rootfs = root.join("rootfs");
        let runtime = root.join("runtime");
        let store = root.join("store");
        let extracted = rootfs.join("etc/ca-certificates/extracted");
        fs::create_dir_all(&extracted).unwrap();
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(&store).unwrap();
        fs::write(
            extracted.join("tls-ca-bundle.pem"),
            fake_cert_file("RootfsCert"),
        )
        .unwrap();
        fs::write(store.join("01.0"), fake_cert_file("HostCert")).unwrap();

        let outcome = ensure_ca_bundle_from(&rootfs, &runtime, &[&store]).unwrap();
        assert_eq!(outcome, CaBundleOutcome::RootfsPresent);
        assert!(!runtime.join(CA_BUNDLE_NAME).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unavailable_when_both_rootfs_and_system_stores_absent() {
        let root = temp_dir("unavail");
        let rootfs = root.join("rootfs");
        let runtime = root.join("runtime");
        fs::create_dir_all(&rootfs).unwrap();
        fs::create_dir_all(&runtime).unwrap();

        let missing = root.join("nope");
        let outcome = ensure_ca_bundle_from(&rootfs, &runtime, &[&missing]).unwrap();
        assert_eq!(outcome, CaBundleOutcome::Unavailable);
        let _ = fs::remove_dir_all(&root);
    }
}
