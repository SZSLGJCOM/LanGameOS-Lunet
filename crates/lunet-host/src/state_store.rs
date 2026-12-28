//! Private, atomic host state writes. The lifetime lock keeps a second host or offline
//! management command from replacing trust state while the server owns it.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub fn default_directory() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|root| root.join("LanGame").join("LunetHost"))
        .unwrap_or_else(|| PathBuf::from("lunet-host-state"))
}

pub fn private_directory(directory: &Path) -> Result<(), String> {
    fs::create_dir_all(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    reject_link(directory)?;
    #[cfg(windows)]
    crate::win::state_security::restrict_access(directory, true)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn reject_link(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let mut link = metadata.file_type().is_symlink();
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                link |= metadata.file_attributes() & 0x400 != 0; // FILE_ATTRIBUTE_REPARSE_POINT
            }
            if link {
                return Err(format!(
                    "Host state cannot use a link or reparse point: {}",
                    path.display()
                ));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub fn lock(directory: &Path) -> Result<File, String> {
    private_directory(directory)?;
    let path = directory.join("host.lock");
    reject_link(&path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // A read-only status check can briefly overlap startup. Give it one scheduling
    // interval to release the lock. A real owner still excludes this process.
    let mut acquired = file.try_lock();
    if matches!(acquired, Err(fs::TryLockError::WouldBlock)) {
        std::thread::sleep(std::time::Duration::from_millis(25));
        acquired = file.try_lock();
    }
    acquired.map_err(|error| {
        format!("Host state is in use ({error}); use clients/revoke in the running host console")
    })?;
    Ok(file)
}

/// Whether a running host currently holds the lock of `directory`. Read-only: it creates
/// neither the directory nor the lock file.
pub fn in_use(directory: &Path) -> Result<bool, String> {
    let path = directory.join("host.lock");
    reject_link(&path)?;
    let file = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    match file.try_lock_shared() {
        Ok(()) => {
            file.unlock()
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Ok(false)
        }
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(error)) => Err(format!("{}: {error}", path.display())),
    }
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace(path, bytes, true)
}

/// Live status expires after a few heartbeats. It needs atomic visibility and the
/// same private permissions as durable state, but no disk flush on every tick.
#[cfg(windows)]
pub fn write_snapshot(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace(path, bytes, false)
}

fn replace(path: &Path, bytes: &[u8], durable: bool) -> Result<(), String> {
    let directory = path
        .parent()
        .ok_or("Host state file has no parent directory")?;
    private_directory(directory)?;
    reject_link(path)?;
    let temporary = directory.join(format!(".state-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(bytes).map_err(|error| error.to_string())?;
        if durable {
            file.sync_all().map_err(|error| error.to_string())?;
        }
        drop(file);
        #[cfg(windows)]
        crate::win::state_security::restrict_access(&temporary, false)?;
        fs::rename(&temporary, path).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary); // only the unique file created above
    }
    result.map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_status_reader_is_not_a_running_host() {
        let directory = std::env::temp_dir().join(format!("lunet-probe-{}", uuid::Uuid::new_v4()));
        drop(lock(&directory).unwrap());
        let reader = File::open(directory.join("host.lock")).unwrap();
        reader.try_lock_shared().unwrap();
        assert!(!in_use(&directory).unwrap());
        reader.unlock().unwrap();
        drop(reader);
        drop(lock(&directory).unwrap());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn state_lock_is_exclusive_and_atomic_write_replaces_only_the_destination() {
        let directory = std::env::temp_dir().join(format!("lunet-state-{}", uuid::Uuid::new_v4()));
        assert!(!in_use(&directory).unwrap());
        let owner = lock(&directory).unwrap();
        assert!(lock(&directory).is_err());
        assert!(in_use(&directory).unwrap());
        let path = directory.join("trust.json");
        write_atomic(&path, b"before").unwrap();
        write_atomic(&path, b"after").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"after");
        drop(owner);
        assert!(!in_use(&directory).unwrap());
        drop(lock(&directory).unwrap());
        fs::remove_dir_all(directory).unwrap();
    }
}
