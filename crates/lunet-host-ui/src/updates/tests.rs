use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    download::{self, Response},
    install,
    manifest::{CURRENT, Channel, Package, Release},
    *,
};

struct Work(PathBuf);
impl Work {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("lunet-host-update-test-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn signing() -> SigningKey {
    SigningKey::from_bytes(&[11; 32])
}

fn config() -> Config {
    Config::parse(
        &serde_json::to_vec(&json!({
            "schema":1, "publicKey":hex::encode(signing().verifying_key().as_bytes()),
            "feeds":{"stable":["https://a.example/stable.json","https://b.example/stable.json"]},
            "trustedHosts":["a.example","b.example","mirror.example"]
        }))
        .unwrap(),
    )
    .unwrap()
}

fn document(revision: i64, version: &str) -> Value {
    json!({
        "schema":1, "channel":"stable", "revision":revision, "target":"windows-x64",
        "notes":"新版本", "app":{"version":version, "sha256":"00".repeat(32), "size":8,
        "urls":["https://a.example/app.zip","https://b.example/app.zip"]}
    })
}

fn envelope(doc: &Value) -> Vec<u8> {
    let text = doc.to_string();
    let sig = signing().sign(format!("lunet-update-v1\0{text}").as_bytes());
    serde_json::to_vec(&json!({"manifest":text,"signature":hex::encode(sig.to_bytes())})).unwrap()
}

fn verify(doc: &Value) -> Result<Release, String> {
    Release::verify(&config(), Channel::Stable, envelope(doc))
}

#[test]
fn only_trusted_https_and_safe_flat_files_are_accepted() {
    let config = config();
    for url in [
        "https://a.example:80/a",
        "http://a.example/a",
        "https://a.example.bad/a",
        "https://user@a.example/a",
        "https://a.example/a#f",
        "https://a.example\\@b.example/a",
    ] {
        assert!(config.url(url).is_err(), "{url}");
    }
    for name in ["a%2Fapp.zip", "CON.zip", ".zip", "a:b.zip", "x.zip.exe"] {
        assert!(filename(&format!("https://a.example/{name}"), ".zip").is_err());
    }
}

#[test]
fn signature_is_bound_to_exact_bytes_platform_channel_and_constraints() {
    let mut doc = document(3, "1.2.3");
    let mut bytes: Value = serde_json::from_slice(&envelope(&doc)).unwrap();
    bytes["manifest"] = format!(" {doc}").into();
    assert!(Release::verify(&config(), Channel::Stable, bytes.to_string().into_bytes()).is_err());
    assert!(verify(&doc).unwrap().newer());
    for version in ["0.0.0", CURRENT] {
        assert!(!verify(&document(4, version)).unwrap().newer(), "{version}");
    }
    for (key, value) in [
        ("channel", json!("beta")),
        ("target", json!("android")),
        ("revision", json!(0)),
    ] {
        let mut invalid = doc.clone();
        invalid[key] = value;
        assert!(verify(&invalid).is_err());
    }
    doc["app"]["urls"][0] = "https://other.example/x".into();
    assert!(verify(&doc).is_err());
    assert!(verify(&document(3, "1.0.0-beta.1")).is_err());
}

#[test]
fn persisted_revision_rejects_rollback_and_conflicts() {
    let tmp = Work::new();
    let cfg = config();
    let accepted = verify(&document(3, "1.1.0")).unwrap();
    accepted.remember(&cfg, &tmp.0).unwrap();
    accepted.remember(&cfg, &tmp.0).unwrap();
    for doc in [
        document(2, "1.0.0"),
        document(3, "1.2.0"),
        document(4, "1.0.0"),
    ] {
        assert!(verify(&doc).unwrap().remember(&cfg, &tmp.0).is_err());
    }
    let mut altered = document(4, "1.1.0");
    altered["app"]["sha256"] = "11".repeat(32).into();
    assert!(verify(&altered).unwrap().remember(&cfg, &tmp.0).is_err());
    // Retiring one mirror must not invalidate a previous signed revision floor.
    let mut rotated = cfg;
    rotated.feeds.stable[0] = "https://mirror.example/stable.json".into();
    let mut next = document(5, "1.3.0");
    next["app"]["urls"][0] = "https://mirror.example/app.zip".into();
    Release::verify(&rotated, Channel::Stable, envelope(&next))
        .unwrap()
        .remember(&rotated, &tmp.0)
        .unwrap();
}

fn selection(source: &str) -> Selection {
    Selection {
        channel: Channel::Stable,
        source: source.into(),
    }
}

#[test]
fn fresh_valid_mirror_wins_with_manual_fallback_custom_and_offline_check() {
    let tmp = Work::new();
    let cfg = config();
    let first = envelope(&document(1, "1.1.0"));
    let second = envelope(&document(2, "1.2.0"));
    let pending = check_sources(&cfg, &selection("0"), &tmp.0, |url| {
        Ok(if url.contains("a.example") {
            first.clone()
        } else {
            second.clone()
        })
    })
    .unwrap();
    assert_eq!(pending.urls[0], "https://b.example/app.zip");
    let pending = check_sources(&cfg, &selection("auto"), &tmp.0, |url| {
        Ok(if url.contains("a.example") {
            vec![]
        } else {
            second.clone()
        })
    })
    .unwrap();
    assert_eq!(pending.urls[0], "https://b.example/app.zip");
    let pending = check_sources(
        &cfg,
        &selection("https://mirror.example/test/stable.json"),
        &tmp.0,
        |_| Ok(second.clone()),
    )
    .unwrap();
    assert_eq!(pending.urls[0], "https://mirror.example/test/app.zip");
    fs::write(tmp.0.join("stable.json"), second).unwrap();
    let offline = check_sources(&cfg, &selection("offline"), &tmp.0, |_| {
        panic!("offline network")
    })
    .unwrap();
    assert_eq!(offline.offline.unwrap(), tmp.0.join("app.zip"));
    assert!(offline.urls.is_empty());
}

fn package(data: &[u8]) -> Package {
    Package {
        version: "1.0.0".into(),
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(data)),
        urls: vec!["a".into(), "b".into()],
    }
}

fn reply(bytes: &'static [u8], range: Option<&str>) -> Response {
    Response {
        status: if range.is_some() { 206 } else { 200 },
        length: None,
        range: range.map(String::from),
        body: Box::new(Cursor::new(bytes)),
    }
}

#[test]
fn interrupted_download_resumes_on_other_source_with_exact_range() {
    let tmp = Work::new();
    let path = tmp.0.join("part");
    let pkg = package(b"abcdef");
    download::download(
        &path,
        &pkg,
        &pkg.urls,
        &AtomicBool::new(false),
        |url, offset| {
            if url == "a" {
                assert_eq!(offset, 0);
                Ok(reply(b"abc", None))
            } else {
                assert_eq!(offset, 3);
                Ok(reply(b"def", Some("bytes 3-5/6")))
            }
        },
        |_| {},
    )
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"abcdef");
}

#[test]
fn bad_resume_refused_full_restart_and_corrupt_prefix_recovered() {
    let tmp = Work::new();
    let path = tmp.0.join("part");
    let pkg = package(b"abcdef");
    fs::write(&path, b"xyz").unwrap();
    assert!(
        download::download(
            &path,
            &pkg,
            &pkg.urls,
            &AtomicBool::new(false),
            |_, _| { Ok(reply(b"def", Some("bytes 1-3/6"))) },
            |_| {}
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"xyz");
    download::download(
        &path,
        &pkg,
        &pkg.urls,
        &AtomicBool::new(false),
        |_, offset| {
            Ok(if offset == 3 {
                reply(b"def", Some("bytes 3-5/6"))
            } else {
                reply(b"abcdef", None)
            })
        },
        |_| {},
    )
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"abcdef");
    fs::write(&path, b"ab").unwrap();
    download::download(
        &path,
        &pkg,
        &pkg.urls,
        &AtomicBool::new(false),
        |_, _| Ok(reply(b"abcdef", None)),
        |_| {},
    )
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"abcdef");
}

#[test]
fn cancel_keeps_the_partial_and_does_not_contact_another_mirror() {
    let tmp = Work::new();
    let path = tmp.0.join("part");
    let pkg = package(b"abcdef");
    let cancelled = AtomicBool::new(false);
    let result = download::download(
        &path,
        &pkg,
        &pkg.urls,
        &cancelled,
        |url, _| {
            assert_eq!(url, "a");
            Ok(reply(b"abc", None))
        },
        |n| cancelled.store(n > 0, Ordering::Release),
    );
    assert!(result.unwrap_err().contains("取消"));
    assert_eq!(fs::read(path).unwrap(), b"abc");
}

#[test]
fn installer_rejects_wrong_digest_extra_entries_paths_and_non_pe_files() {
    for case in ["valid", "digest", "extra", "path", "format"] {
        let tmp = Work::new();
        let path = tmp.0.join("package.zip");
        let mut zip = zip::ZipWriter::new(File::create_new(&path).unwrap());
        let mut entries = install::FILES.to_vec();
        if case == "extra" {
            entries.push("extra.txt");
        }
        if case == "path" {
            entries[0] = "../lunet-host.exe";
        }
        for name in entries {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            let mut data = [0; 100];
            data[..2].copy_from_slice(b"MZ");
            data[60] = 64;
            data[64..70].copy_from_slice(b"PE\0\0\x64\x86");
            if case != "format" {
                data[88..90].copy_from_slice(b"\x0b\x02");
            }
            zip.write_all(&data).unwrap();
        }
        drop(zip.finish().unwrap());
        let mut pkg = package(&fs::read(&path).unwrap());
        if case == "digest" {
            pkg.sha256 = "00".repeat(32);
        }
        let result = install::unpack(File::open(path).unwrap(), &pkg, &tmp.0.join("new"));
        assert_eq!(result.is_ok(), case == "valid", "{case}: {result:?}");
        assert!(!tmp.0.join("lunet-host.exe").exists());
    }
}

#[test]
fn replaces_three_files_or_restores_previous_on_swap_or_startup_failure() {
    for case in ["swap", "trial", "success"] {
        let tmp = Work::new();
        let tx = tmp.0.join("transaction");
        fs::create_dir_all(tx.join("new")).unwrap();
        fs::write(tmp.0.join("settings.json"), b"unchanged").unwrap();
        for name in install::FILES {
            fs::write(tmp.0.join(name), b"old").unwrap();
            if case != "swap" || name != install::UI {
                fs::write(tx.join("new").join(name), b"new").unwrap();
            }
        }
        install::backup(&tmp.0, &tx.join("previous")).unwrap();
        let result = install::replace(&tmp.0, &tx, || {
            if case == "trial" {
                Err("startup refused".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(result.is_ok(), case == "success");
        for name in install::FILES {
            assert_eq!(
                fs::read(tmp.0.join(name)).unwrap(),
                if case == "success" { b"new" } else { b"old" }
            );
            assert_eq!(fs::read(tx.join("previous").join(name)).unwrap(), b"old");
        }
        assert_eq!(fs::read(tmp.0.join("settings.json")).unwrap(), b"unchanged");
    }
}

#[test]
#[cfg(windows)]
fn short_lived_windows_handles_clear_during_install_and_rollback() {
    use std::os::windows::fs::OpenOptionsExt;

    let tmp = Work::new();
    let tx = tmp.0.join("transaction");
    fs::create_dir_all(tx.join("new")).unwrap();
    for name in install::FILES {
        fs::write(tmp.0.join(name), b"old").unwrap();
        fs::write(tx.join("new").join(name), b"new").unwrap();
    }
    install::backup(&tmp.0, &tx.join("previous")).unwrap();
    let hold = |name: &str| {
        let file = File::options()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ, without FILE_SHARE_DELETE
            .open(tmp.0.join(name))
            .unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            drop(file);
        })
    };
    let before_swap = hold("lunet-host.exe");
    let mut before_restore = None;
    let failure = install::replace(&tmp.0, &tx, || {
        for name in install::FILES {
            assert_eq!(fs::read(tmp.0.join(name)).unwrap(), b"new");
        }
        before_restore = Some(hold(install::UI));
        Err("trial refused".into())
    })
    .unwrap_err();
    before_swap.join().unwrap();
    before_restore.expect("trial was reached").join().unwrap();
    assert!(failure.restored && failure.message.contains("trial refused"));
    for name in install::FILES {
        assert_eq!(fs::read(tmp.0.join(name)).unwrap(), b"old");
    }
}

#[test]
fn signed_offline_zip_flows_through_unpack_trial_and_three_file_recovery() {
    let dir = Work::new();
    let offline = dir.0.join("offline");
    let tx = dir.0.join("transaction");
    fs::create_dir(&offline).unwrap();
    fs::create_dir(&tx).unwrap();
    let file = offline.join("app.zip");
    let mut archive = zip::ZipWriter::new(File::create_new(&file).unwrap());
    for (index, name) in install::FILES.iter().enumerate() {
        fs::write(dir.0.join(name), format!("prior-{index}")).unwrap();
        archive
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        let mut header = [0u8; 100];
        header[..2].copy_from_slice(b"MZ");
        header[60] = 64;
        header[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        header[88..90].copy_from_slice(b"\x0b\x02");
        header[99] = index as u8;
        archive.write_all(&header).unwrap();
    }
    drop(archive.finish().unwrap());
    let data = package(&fs::read(&file).unwrap());
    let mut meta = document(15, "9.9.9");
    meta["app"]["size"] = data.size.into();
    meta["app"]["sha256"] = data.sha256.into();
    fs::write(offline.join("stable.json"), envelope(&meta)).unwrap();
    let cfg = config();
    let update = check_sources(&cfg, &selection("offline"), &offline, |_| {
        panic!("offline network")
    })
    .unwrap();
    assert!(update.check().newer);
    update.release.remember(&cfg, &dir.0).unwrap();
    let release = Release::verify(&cfg, Channel::Stable, update.release.envelope).unwrap();
    install::unpack(
        File::open(update.offline.unwrap()).unwrap(),
        &release.doc.app,
        &tx.join("new"),
    )
    .unwrap();
    install::backup(&dir.0, &tx.join("previous")).unwrap();
    let result = install::replace(&dir.0, &tx, || {
        for (index, name) in install::FILES.iter().enumerate() {
            assert_eq!(fs::read(dir.0.join(name)).unwrap()[99], index as u8);
        }
        Err("trial refused".into())
    });
    let error = result.unwrap_err();
    assert!(error.restored && error.message.contains("trial refused"));
    for (index, name) in install::FILES.iter().enumerate() {
        assert_eq!(
            fs::read_to_string(dir.0.join(name)).unwrap(),
            format!("prior-{index}")
        );
    }
}

#[test]
fn raw_feeds_pair_with_web_release_hosts_without_granting_implicit_trust() {
    let mut cfg = json!({
        "schema":1, "publicKey":hex::encode(signing().verifying_key().as_bytes()),
        "feeds":{"stable":["https://raw.githubusercontent.com/u/r/main/stable.json","https://api.gitcode.com/r/stable.json"]},
        "trustedHosts":["raw.githubusercontent.com","api.gitcode.com","github.com"]
    });
    let mut doc = document(1, "1.0.0");
    doc["app"]["urls"] = json!([
        "https://github.com/u/r/app.zip",
        "https://gitcode.com/u/r/app.zip"
    ]);
    let valid = |c: &Value| {
        let config = Config::parse(&serde_json::to_vec(c).unwrap()).unwrap();
        Release::verify(&config, Channel::Stable, envelope(&doc)).is_ok()
    };
    assert!(!valid(&cfg));
    cfg["trustedHosts"]
        .as_array_mut()
        .unwrap()
        .push("gitcode.com".into());
    assert!(valid(&cfg));
}
