//! A host keeps its certificate across restarts; only its public fingerprint is exposed.

use lunet_stream_transport::{SofaLinkHostIdentity, SofaLinkIdentitySecret};
use std::{fs, path::Path};
use zeroize::Zeroizing;

const FILE_NAME: &str = "host-identity.dpapi";
const MAGIC: &[u8; 4] = b"LHI1";
const MAX_FILE_BYTES: u64 = 256 * 1024;

pub fn load_or_create(directory: &Path) -> Result<SofaLinkHostIdentity, String> {
    crate::state_store::private_directory(directory)?;
    let path = directory.join(FILE_NAME);
    crate::state_store::reject_link(&path)?;
    match fs::metadata(&path) {
        Ok(metadata) => {
            if metadata.len() > MAX_FILE_BYTES {
                return Err("Host identity file is too large".to_owned());
            }
            let encrypted = fs::read(&path).map_err(|error| error.to_string())?;
            let secret = crate::win::state_security::unprotect(&encrypted)?;
            decode(&secret)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let identity = SofaLinkHostIdentity::generate().map_err(|error| error.to_string())?;
            let secret = identity.export_secret().expose_der(|cert, key| {
                let mut bytes = Zeroizing::new(Vec::with_capacity(8 + cert.len() + key.len()));
                bytes.extend_from_slice(MAGIC);
                bytes.extend_from_slice(&(cert.len() as u32).to_le_bytes());
                bytes.extend_from_slice(cert);
                bytes.extend_from_slice(key);
                bytes
            });
            let encrypted = crate::win::state_security::protect(&secret)?;
            crate::state_store::write_atomic(&path, &encrypted)?;
            Ok(identity)
        }
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn decode(bytes: &[u8]) -> Result<SofaLinkHostIdentity, String> {
    if bytes.len() < 9 || bytes.get(..4) != Some(MAGIC) {
        return Err("Invalid stored host identity".to_owned());
    }
    let certificate_length = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if certificate_length == 0 || certificate_length >= bytes.len() - 8 {
        return Err("Invalid stored host identity lengths".to_owned());
    }
    let secret = SofaLinkIdentitySecret::from_der(
        bytes[8..8 + certificate_length].to_vec(),
        bytes[8 + certificate_length..].to_vec(),
    )
    .map_err(|error| error.to_string())?;
    SofaLinkHostIdentity::from_secret(secret).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_survives_restart_and_corruption_never_rotates_it_silently() {
        let directory =
            std::env::temp_dir().join(format!("lunet-identity-{}", uuid::Uuid::new_v4()));
        let first = load_or_create(&directory).unwrap();
        let second = load_or_create(&directory).unwrap();
        assert_eq!(
            first.certificate_fingerprint(),
            second.certificate_fingerprint()
        );
        let path = directory.join(FILE_NAME);
        let encrypted = fs::read(&path).unwrap();
        first
            .export_secret()
            .expose_der(|_, key| assert!(!encrypted.windows(key.len()).any(|part| part == key)));
        fs::write(&path, b"corrupt").unwrap();
        assert!(load_or_create(&directory).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"corrupt");
        fs::remove_dir_all(directory).unwrap();
    }
}
