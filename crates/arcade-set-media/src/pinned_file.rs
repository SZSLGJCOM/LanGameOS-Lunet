use std::fs::{File, OpenOptions};
use std::path::Path;

/// Opens one media file through a handle that remains stable for bounded preflight and parsing.
///
/// LanGame OS is a Windows product. On Windows the handle denies concurrent write/delete sharing
/// and opens the final component itself rather than following a reparse point. Callers must retain
/// this exact handle through every parser that consumes the admitted bytes. Other platforms retain
/// the existing read-only behavior for development tooling but cannot provide Windows share-mode
/// pinning.
pub fn open_pinned_media_file(path: &Path, label: &str) -> Result<File, String> {
    let before = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Inspecting {label} {} failed: {error}", path.display()))?;
    if before.file_type().is_symlink() || is_windows_reparse(&before) || !before.is_file() {
        return Err(format!("{label} is not a real file: {}", path.display()));
    }

    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_SHARE_READ: u32 = 0x0000_0001;

        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    };

    #[cfg(not(windows))]
    let file = OpenOptions::new().read(true).open(path);

    let file =
        file.map_err(|error| format!("Opening {label} {} failed: {error}", path.display()))?;
    let opened = file
        .metadata()
        .map_err(|error| format!("Inspecting open {label} {} failed: {error}", path.display()))?;
    if !opened.is_file() || is_windows_reparse(&opened) || opened.len() != before.len() {
        return Err(format!("{label} changed while opening: {}", path.display()));
    }
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn is_windows_reparse(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn is_windows_reparse(_metadata: &std::fs::Metadata) -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use zip::write::SimpleFileOptions as FileOptions;
    use zip::{ZipArchive, ZipWriter};

    use super::open_pinned_media_file;
    use crate::preflight_zip_archive;

    struct TestArchive(PathBuf);

    impl TestArchive {
        fn create() -> Self {
            let path = std::env::temp_dir().join(format!(
                "langameos-arcade-zip-pin-{}-{}.zip",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system time after epoch")
                    .as_nanos()
            ));
            let file = File::create(&path).expect("create ZIP pin fixture");
            let mut writer = ZipWriter::new(file);
            writer
                .start_file("program.bin", FileOptions::default())
                .expect("start ZIP member");
            writer.write_all(b"program").expect("write ZIP member");
            writer.finish().expect("finish ZIP pin fixture");
            Self(path)
        }
    }

    impl Drop for TestArchive {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn pinned_handle_denies_mutation_through_preflight_and_parser_construction() {
        let fixture = TestArchive::create();
        let mut pinned =
            open_pinned_media_file(&fixture.0, "ZIP pin fixture").expect("pin ZIP fixture");
        let archive_bytes = pinned.metadata().expect("inspect pin").len();

        assert!(OpenOptions::new().write(true).open(&fixture.0).is_err());
        assert!(fs::remove_file(&fixture.0).is_err());

        let facts = preflight_zip_archive(&mut pinned, archive_bytes, 4)
            .expect("preflight the pinned handle");
        let archive = ZipArchive::new(pinned).expect("parse the same pinned handle");
        assert_eq!(archive.len(), facts.entries());
        assert!(OpenOptions::new().write(true).open(&fixture.0).is_err());
        assert!(fs::remove_file(&fixture.0).is_err());

        drop(archive);
        fs::remove_file(&fixture.0).expect("remove fixture after releasing pin");
    }
}
