//! Local launcher-bundle install for the guest `lsof` ELF.
//!
//! This is not a catalog Slot and is not a device Verified ICD fingerprint.
//! The pin is the SHA-256 of the payload bytes that will be written to
//! `usr/local/bin/lsof` inside an already-imported rootfs.

use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

/// Path relative to the imported guest rootfs.
pub const GUEST_LSOF_REL: &str = "usr/local/bin/lsof";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallOutcome {
    Wrote,
    Unchanged,
}

#[derive(Debug)]
pub enum InstallError {
    HashMismatch { expected: String, actual: String },
    EmptyPayload,
    InvalidPin,
    Io(io::Error),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HashMismatch { expected, actual } => {
                write!(f, "payload sha256 {actual} does not match pin {expected}")
            }
            Self::EmptyPayload => write!(f, "refusing to install an empty lunet-lsof payload"),
            Self::InvalidPin => write!(f, "payload pin must be 64 lowercase hex characters"),
            Self::Io(error) => write!(f, "install i/o: {error}"),
        }
    }
}

impl std::error::Error for InstallError {}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn normalized_pin(pin: &str) -> Result<String, InstallError> {
    let pin = pin.trim().to_ascii_lowercase();
    if pin.len() != 64 || !pin.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(InstallError::InvalidPin);
    }
    Ok(pin)
}

/// Verify `payload` against `expected_sha256` and write it to `rootfs/usr/local/bin/lsof`.
/// Idempotent when the destination already contains the same bytes.
pub fn install_lsof(
    rootfs: &Path,
    payload: &[u8],
    expected_sha256: &str,
) -> Result<InstallOutcome, InstallError> {
    if payload.is_empty() {
        return Err(InstallError::EmptyPayload);
    }
    let expected = normalized_pin(expected_sha256)?;
    let actual = sha256_hex(payload);
    if actual != expected {
        return Err(InstallError::HashMismatch { expected, actual });
    }
    let dest = rootfs.join(GUEST_LSOF_REL);
    // `payload` already matched `expected`, so byte equality avoids hashing the on-disk copy again.
    if fs::metadata(&dest).ok().is_some_and(|m| m.len() == payload.len() as u64)
        && fs::read(&dest).ok().is_some_and(|existing| existing == payload)
    {
        return Ok(InstallOutcome::Unchanged);
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(InstallError::Io)?;
    }
    let tmp = dest.with_extension("partial");
    fs::write(&tmp, payload).map_err(InstallError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = fs::metadata(&tmp).map_err(InstallError::Io)?;
        let mut perms = metadata.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&tmp, perms).map_err(InstallError::Io)?;
    }
    fs::rename(&tmp, &dest).map_err(InstallError::Io)?;
    Ok(InstallOutcome::Wrote)
}

/// Write the transitional guest `lsof` ELF and the bash recovery sibling.
/// The ELF payload must match `expected_sha256`. This is a launcher-bundle
/// install, not a catalog Slot and not a device Verified ICD fingerprint.
pub fn install_transitional_bundle(
    rootfs: &Path,
    payload: &[u8],
    expected_sha256: &str,
    bash_recovery: &[u8],
) -> Result<(InstallOutcome, bool), InstallError> {
    let elf = install_lsof(rootfs, payload, expected_sha256)?;
    if bash_recovery.is_empty() {
        return Err(InstallError::EmptyPayload);
    }
    let recovery = rootfs.join("usr/local/bin/lsof.bash");
    if let Some(parent) = recovery.parent() {
        fs::create_dir_all(parent).map_err(InstallError::Io)?;
    }
    let unchanged = recovery.is_file()
        && fs::read(&recovery)
            .ok()
            .is_some_and(|existing| existing == bash_recovery);
    if !unchanged {
        fs::write(&recovery, bash_recovery).map_err(InstallError::Io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = fs::metadata(&recovery).map_err(InstallError::Io)?;
            let mut perms = metadata.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&recovery, perms).map_err(InstallError::Io)?;
        }
    }
    Ok((elf, !unchanged))
}
