//! Client and host identities. Certificate fingerprints use SHA-256 over DER bytes.

use std::fmt;

use rcgen::generate_simple_self_signed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::TransportError;

const SOFALINK_IDENTITY_CERTIFICATE_MAX_BYTES: usize = 64 * 1024;
const SOFALINK_IDENTITY_PRIVATE_KEY_MAX_BYTES: usize = 64 * 1024;

pub fn certificate_fingerprint(certificate_der: &[u8]) -> String {
    let digest = Sha256::digest(certificate_der);
    let mut hex = String::with_capacity("sha256:".len() + digest.len() * 2);
    hex.push_str("sha256:");
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Opaque certificate and private-key material for encrypted persistence.
///
/// The private key is zeroed on drop and neither this type nor the identities
/// containing it expose secret contents through `Debug` or Serde.
pub struct SofaLinkIdentitySecret {
    cert_der: Vec<u8>,
    key_pkcs8_der: Zeroizing<Vec<u8>>,
}

impl SofaLinkIdentitySecret {
    pub fn from_der(cert_der: Vec<u8>, key_pkcs8_der: Vec<u8>) -> Result<Self, TransportError> {
        let key_pkcs8_der = Zeroizing::new(key_pkcs8_der);
        if cert_der.is_empty()
            || cert_der.len() > SOFALINK_IDENTITY_CERTIFICATE_MAX_BYTES
            || key_pkcs8_der.is_empty()
            || key_pkcs8_der.len() > SOFALINK_IDENTITY_PRIVATE_KEY_MAX_BYTES
        {
            return Err(TransportError::InvalidIdentity);
        }
        let secret = Self {
            cert_der,
            key_pkcs8_der,
        };
        validate_identity_secret(&secret)?;
        Ok(secret)
    }

    pub fn expose_der<R>(&self, expose: impl FnOnce(&[u8], &[u8]) -> R) -> R {
        expose(&self.cert_der, self.key_pkcs8_der.as_slice())
    }
}

impl fmt::Debug for SofaLinkIdentitySecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SofaLinkIdentitySecret([REDACTED])")
    }
}

fn validate_identity_secret(secret: &SofaLinkIdentitySecret) -> Result<(), TransportError> {
    let cert_der = CertificateDer::from(secret.cert_der.clone());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(secret.key_pkcs8_der.as_slice()));
    let signing_key = rustls::crypto::ring::sign::any_supported_type(&key_der)
        .map_err(|_| TransportError::InvalidIdentity)?;
    rustls::sign::CertifiedKey::new(vec![cert_der], signing_key)
        .keys_match()
        .map_err(|_| TransportError::InvalidIdentity)
}

/// Host TLS identity (self-signed). The private key is zeroed on drop and never printed.
pub struct SofaLinkHostIdentity {
    cert_der: CertificateDer<'static>,
    key_pkcs8_der: Zeroizing<Vec<u8>>,
    cert_fingerprint: String,
}

impl SofaLinkHostIdentity {
    pub fn generate() -> Result<Self, TransportError> {
        let cert = generate_simple_self_signed(vec!["localhost".to_owned()])
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let cert_der = CertificateDer::from(cert.cert.der().to_vec());
        let cert_fingerprint = certificate_fingerprint(cert_der.as_ref());
        Ok(Self {
            cert_der,
            key_pkcs8_der: Zeroizing::new(cert.signing_key.serialize_der()),
            cert_fingerprint,
        })
    }

    pub fn from_secret(secret: SofaLinkIdentitySecret) -> Result<Self, TransportError> {
        let cert_der = CertificateDer::from(secret.cert_der);
        let cert_fingerprint = certificate_fingerprint(cert_der.as_ref());
        Ok(Self {
            cert_der,
            key_pkcs8_der: secret.key_pkcs8_der,
            cert_fingerprint,
        })
    }

    pub fn export_secret(&self) -> SofaLinkIdentitySecret {
        SofaLinkIdentitySecret {
            cert_der: self.cert_der.as_ref().to_vec(),
            key_pkcs8_der: self.key_pkcs8_der.clone(),
        }
    }

    pub fn certificate_fingerprint(&self) -> &str {
        &self.cert_fingerprint
    }

    pub fn certificate_der(&self) -> CertificateDer<'static> {
        self.cert_der.clone()
    }

    pub(crate) fn private_key_der(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            self.key_pkcs8_der.as_slice().to_vec(),
        ))
    }
}

impl fmt::Debug for SofaLinkHostIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SofaLinkHostIdentity")
            .field("cert_fingerprint", &self.cert_fingerprint)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct SofaLinkClientIdentity {
    cert_der: CertificateDer<'static>,
    key_pkcs8_der: Zeroizing<Vec<u8>>,
    cert_fingerprint: String,
}

impl SofaLinkClientIdentity {
    pub fn generate() -> Result<Self, TransportError> {
        let cert = generate_simple_self_signed(vec!["sofa-client".to_owned()])
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let cert_der = CertificateDer::from(cert.cert.der().to_vec());
        let cert_fingerprint = certificate_fingerprint(cert_der.as_ref());

        Ok(Self {
            cert_der,
            key_pkcs8_der: Zeroizing::new(cert.signing_key.serialize_der()),
            cert_fingerprint,
        })
    }

    pub fn from_secret(secret: SofaLinkIdentitySecret) -> Result<Self, TransportError> {
        let cert_der = CertificateDer::from(secret.cert_der);
        let cert_fingerprint = certificate_fingerprint(cert_der.as_ref());
        Ok(Self {
            cert_der,
            key_pkcs8_der: secret.key_pkcs8_der,
            cert_fingerprint,
        })
    }

    pub fn export_secret(&self) -> SofaLinkIdentitySecret {
        SofaLinkIdentitySecret {
            cert_der: self.cert_der.as_ref().to_vec(),
            key_pkcs8_der: self.key_pkcs8_der.clone(),
        }
    }

    pub fn certificate_fingerprint(&self) -> &str {
        &self.cert_fingerprint
    }

    pub fn certificate_der(&self) -> CertificateDer<'static> {
        self.cert_der.clone()
    }

    pub fn private_key_der(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            self.key_pkcs8_der.as_slice().to_vec(),
        ))
    }
}
