use super::*;
use std::fs;

struct Libs {
    root: PathBuf,
    internal: PathBuf,
    external: PathBuf,
}

impl Libs {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("lunet-title-shadow-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let libs = Self { internal: root.join("files/games"), external: root.join("ext/files/games"), root };
        fs::create_dir_all(&libs.internal).unwrap();
        fs::create_dir_all(&libs.external).unwrap();
        libs
    }

    fn game(dir: &Path, id: &str) {
        fs::create_dir_all(dir.join(id)).unwrap();
        fs::write(dir.join(id).join("Game.exe"), b"MZ").unwrap();
    }

    fn manifest(dir: &Path, file: &str, app: &str, folder: Option<&str>) {
        fs::create_dir_all(dir.join("Manifests")).unwrap();
        let item = serde_json::json!({
            "AppName": app,
            "DisplayName": app,
            "InstallLocation": format!("C:\\Program Files\\Epic Games\\{app}"),
        });
        fs::write(dir.join("Manifests").join(file), item.to_string()).unwrap();
        if let Some(folder) = folder {
            Self::game(dir, folder);
        }
    }
}

impl Drop for Libs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn internal_library_follows_the_runtime_dir() {
    let run = "/data/user/0/com.langame.lunet/files/guest/run";
    assert_eq!(
        internal_library(run, TitleSource::Local),
        Some(PathBuf::from("/data/user/0/com.langame.lunet/files/games"))
    );
    assert_eq!(
        internal_library(&format!("{run}/"), TitleSource::Epic),
        Some(PathBuf::from("/data/user/0/com.langame.lunet/files/epic"))
    );
    assert_eq!(internal_library("/tmp/run", TitleSource::Local), None);
    assert_eq!(internal_library("files/guest/run", TitleSource::Local), None);
    // Unknown internal library: nothing to compare against, the launch is not refused here.
    assert_eq!(refuse_shadowed(TitleSource::Local, "/ext/games", "G", "/tmp/run"), Ok(()));
}

#[test]
fn local_copy_outside_filesdir_is_shadowed_only_when_filesdir_lists_the_id() {
    let libs = Libs::new("local");
    let (int, ext) = (&libs.internal, &libs.external);
    Libs::game(ext, "Both");
    Libs::game(int, "Both");
    Libs::game(ext, "OnlyExternal");
    Libs::game(int, "OnlyInternal");
    Libs::game(ext, "FileInside");
    fs::write(int.join("FileInside"), b"not a folder").unwrap();
    let shadow = |dir: &Path, id: &str| shadowing_copy(TitleSource::Local, dir, id, int);

    // Title points at the external copy, filesDir has the same id: shadowed by that copy.
    assert_eq!(shadow(ext, "Both"), Some(int.join("Both")));
    assert_eq!(shadow(ext, "OnlyExternal"), None);
    // A plain file is not listed by title_library, so it shadows nothing.
    assert_eq!(shadow(ext, "FileInside"), None);
    // Title explicitly names filesDir: the player picked the internal copy.
    assert_eq!(shadow(int, "Both"), None);
    assert_eq!(shadow(int, "OnlyInternal"), None);
    assert_eq!(shadow(&int.join("."), "Both"), None);
}

#[test]
fn epic_copy_outside_filesdir_is_shadowed_by_any_listed_manifest() {
    let libs = Libs::new("epic");
    let int = libs.root.join("files/epic");
    let ext = libs.root.join("ext/files/epic");
    Libs::manifest(&ext, "A.item", "Hades", Some("Hades"));
    Libs::manifest(&int, "OLD.item", "Hades", Some("Hades"));
    Libs::manifest(&ext, "B.item", "Turaco", Some("Turaco"));
    Libs::manifest(&ext, "C.item", "Broken", Some("Broken"));
    // Listed by the app but not launchable: its install folder is missing.
    Libs::manifest(&int, "D.item", "Broken", None);
    Libs::manifest(&int, "E.item", "InternalOnly", Some("InternalOnly"));
    let shadow = |dir: &Path, id: &str| shadowing_copy(TitleSource::Epic, dir, id, &int);

    // Listed internally (its fake exe makes it unlaunchable, which still shadows).
    assert!(shadow(&ext, "Hades").is_some());
    assert_eq!(shadow(&ext, "Broken"), Some(int.join("Manifests")));
    assert_eq!(shadow(&ext, "Turaco"), None);
    assert_eq!(shadow(&int, "Hades"), None);
    assert_eq!(shadow(&int, "InternalOnly"), None);
    // No internal library at all.
    assert_eq!(shadowing_copy(TitleSource::Epic, &ext, "Hades", &libs.root.join("missing")), None);
}

#[test]
fn refusal_is_a_stable_start_failure() {
    let libs = Libs::new("refuse");
    let ext = libs.external.to_string_lossy().into_owned();
    let message = start_failure(
        LaunchError::TitleShadowed,
        false,
        &shadowed_detail("Both", &libs.internal.join("Both"), &ext),
    );
    assert!(message.starts_with("launch_error=title_shadowed "), "{message}");
    assert!(!message.contains("launch_suggest"), "{message}");
    assert!(message.contains("Both") && message.contains(&ext), "{message}");
}
