#[cfg(windows)]
use std::{fs, path::Component};
use std::{
    fs::File,
    path::{Path, PathBuf},
};

use crate::{ChdMediaError, ChdMediaResult, ChdVerificationLimits};

pub(crate) struct OpenedMedia {
    pub canonical_path: PathBuf,
    pub file: File,
    pub physical_bytes: u64,
}

pub(crate) fn open_pinned_chd(
    path: &Path,
    limits: ChdVerificationLimits,
) -> ChdMediaResult<OpenedMedia> {
    #[cfg(not(windows))]
    {
        let _ = (path, limits);
        Err(ChdMediaError::UnsupportedPlatform)
    }

    #[cfg(windows)]
    {
        validate_lexical_path(path)?;
        reject_reparse_components(path)?;
        let canonical_path = fs::canonicalize(path)
            .map_err(|source| ChdMediaError::io("canonicalize", path, source))?;
        validate_lexical_path(&canonical_path)?;
        reject_reparse_components(&canonical_path)?;

        use std::os::windows::fs::OpenOptionsExt;

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_SHARE_READ: u32 = 0x0000_0001;

        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&canonical_path)
            .map_err(|source| ChdMediaError::io("open read-only", &canonical_path, source))?;
        let metadata = file.metadata().map_err(|source| {
            ChdMediaError::io("inspect open handle for", &canonical_path, source)
        })?;
        if !metadata.is_file() {
            return Err(rejected(&canonical_path, "path is not a regular file"));
        }
        if is_reparse(&metadata) {
            return Err(rejected(
                &canonical_path,
                "open handle resolves to a reparse point",
            ));
        }
        if metadata.len() > limits.max_file_bytes {
            return Err(ChdMediaError::LimitExceeded {
                path: canonical_path,
                field: "physical byte",
                actual: metadata.len(),
                maximum: limits.max_file_bytes,
            });
        }

        Ok(OpenedMedia {
            canonical_path,
            file,
            physical_bytes: metadata.len(),
        })
    }
}

#[cfg(windows)]
fn validate_lexical_path(path: &Path) -> ChdMediaResult<()> {
    if !path.is_absolute() {
        return Err(rejected(path, "path must be absolute"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err(rejected(path, "path contains relative navigation"));
    }

    use std::path::Prefix;

    let local_drive = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    );
    if !local_drive {
        return Err(rejected(path, "path must reside on a local drive"));
    }

    let is_chd = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("chd"));
    if !is_chd {
        return Err(rejected(path, "file extension must be .chd"));
    }
    Ok(())
}

#[cfg(windows)]
fn reject_reparse_components(path: &Path) -> ChdMediaResult<()> {
    for component in path.ancestors() {
        let metadata = fs::symlink_metadata(component)
            .map_err(|source| ChdMediaError::io("inspect path component", component, source))?;
        if is_reparse(&metadata) {
            return Err(rejected(
                path,
                format!(
                    "path component '{}' is a symlink or reparse point",
                    component.display()
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(windows)]
fn rejected(path: &Path, reason: impl Into<String>) -> ChdMediaError {
    ChdMediaError::PathRejected {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::open_pinned_chd;
    use crate::ChdVerificationLimits;

    struct TestFile(PathBuf);

    impl TestFile {
        fn create() -> Self {
            let path = std::env::temp_dir().join(format!(
                "langameos-chd-pin-{}-{}.chd",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system time after epoch")
                    .as_nanos()
            ));
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .expect("create CHD pin fixture");
            file.write_all(&[0_u8; 124]).expect("write CHD pin fixture");
            drop(file);
            Self(path)
        }
    }

    impl Drop for TestFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn pinned_handle_denies_concurrent_write_and_delete() {
        let fixture = TestFile::create();
        let pinned =
            open_pinned_chd(&fixture.0, ChdVerificationLimits::default()).expect("pin CHD fixture");

        assert!(OpenOptions::new().write(true).open(&fixture.0).is_err());
        assert!(fs::remove_file(&fixture.0).is_err());

        drop(pinned);
        fs::remove_file(&fixture.0).expect("remove fixture after pin release");
    }
}
