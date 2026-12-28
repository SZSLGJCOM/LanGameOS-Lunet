//! The receiver pins the server certificate. The host checks each client
//! certificate against the list of paired devices.

use std::{
    collections::HashSet,
    sync::{Arc, RwLock},
    time::Duration,
};

use quinn::{
    ClientConfig, ServerConfig, TransportConfig,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use rustls::{
    DigitallySignedStruct, DistinguishedName, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
};

use crate::{
    SofaLinkClientIdentity, SofaLinkHostIdentity, TransportError, certificate_fingerprint,
};

pub(crate) const LUNET_DIRECT_SESSION_ALPN: &[u8] = b"lunet-direct/1";
/// Version 2 session (capability negotiation). Offered before version 1 by new receivers and
/// preferred by new hosts; a peer that only knows version 1 never sees it selected.
pub(crate) const LUNET_DIRECT_SESSION_ALPN_V2: &[u8] = b"lunet-direct/2";
pub(crate) const LUNET_DIRECT_PAIRING_ALPN: &[u8] = b"lunet-pairing/1";
/// Host-side TLS server name. Trust comes from the certificate pin, never from this name.
pub(crate) const LUNET_DIRECT_SERVER_NAME: &str = "localhost";

const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(2);
const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const DATAGRAM_BUFFER_BYTES: usize = 1 << 20;
// The host uses send_datagram_wait for both media channels. Keep at most
// roughly six MTU-sized shards queued inside Quinn ahead of audio/control.
// This is not a socket buffer or a limit on in-flight, unacknowledged bytes.
const HOST_DATAGRAM_SEND_BYTES: usize = 8 * 1024;
/// Control plus clipboard streams opened by the receiver.
const MAX_BIDI_STREAMS: u32 = 4;
/// Concurrent media frames in flight from the host; the host blocks beyond this.
pub(crate) const MAX_UNI_STREAMS: u32 = 64;

pub(crate) fn transport_config() -> TransportConfig {
    let mut transport = TransportConfig::default();
    transport.max_concurrent_bidi_streams(MAX_BIDI_STREAMS.into());
    transport.max_concurrent_uni_streams(MAX_UNI_STREAMS.into());
    transport.datagram_receive_buffer_size(Some(DATAGRAM_BUFFER_BYTES));
    transport.datagram_send_buffer_size(DATAGRAM_BUFFER_BYTES);
    transport.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));
    transport.max_idle_timeout(Some(
        MAX_IDLE_TIMEOUT
            .try_into()
            .expect("valid Lunet direct idle timeout"),
    ));
    transport
}

fn quic_error(error: impl std::fmt::Display) -> TransportError {
    TransportError::Quic(error.to_string())
}

pub(crate) fn client_config(
    expected_fingerprint: &str,
    client_identity: Option<&SofaLinkClientIdentity>,
    alpns: &[&[u8]],
) -> Result<ClientConfig, TransportError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = CertificateFingerprintVerifier::new(expected_fingerprint, provider.clone())?;
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(quic_error)?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let mut rustls_config = match client_identity {
        Some(identity) => builder
            .with_client_auth_cert(vec![identity.certificate_der()], identity.private_key_der())
            .map_err(quic_error)?,
        None => builder.with_no_client_auth(),
    };
    rustls_config.alpn_protocols = alpns.iter().map(|alpn| alpn.to_vec()).collect();
    rustls_config.enable_early_data = false;
    let mut config = ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(rustls_config).map_err(quic_error)?,
    ));
    config.transport_config(Arc::new(transport_config()));
    Ok(config)
}

/// One server config for both ALPNs. Client certificates are optional at the TLS layer so that
/// first-time pairing works; when presented they must be allowlisted. The session ALPN
/// additionally requires a verified client certificate after the handshake. With
/// `negotiate`, the version 2 session ALPN is listed first: rustls picks the first server
/// protocol the client also offered, so a version 1 client still gets version 1.
pub(crate) fn server_config(
    identity: &SofaLinkHostIdentity,
    allowlist: Arc<TrustedClientCertificateAllowlist>,
    pairing_enabled: bool,
    negotiate: bool,
) -> Result<ServerConfig, TransportError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut rustls_config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(quic_error)?
        .with_client_cert_verifier(AllowlistClientCertVerifier::new(allowlist))
        .with_single_cert(vec![identity.certificate_der()], identity.private_key_der())
        .map_err(quic_error)?;
    rustls_config.alpn_protocols = Vec::new();
    if negotiate {
        rustls_config
            .alpn_protocols
            .push(LUNET_DIRECT_SESSION_ALPN_V2.to_vec());
    }
    rustls_config
        .alpn_protocols
        .push(LUNET_DIRECT_SESSION_ALPN.to_vec());
    if pairing_enabled {
        rustls_config
            .alpn_protocols
            .push(LUNET_DIRECT_PAIRING_ALPN.to_vec());
    }
    rustls_config.max_early_data_size = 0;
    let mut config = ServerConfig::with_crypto(Arc::new(
        QuicServerConfig::try_from(rustls_config).map_err(quic_error)?,
    ));
    let mut transport = transport_config();
    transport.datagram_send_buffer_size(HOST_DATAGRAM_SEND_BYTES);
    config.transport_config(Arc::new(transport));
    Ok(config)
}

pub(crate) fn negotiated_alpn(connection: &quinn::Connection) -> Option<Vec<u8>> {
    connection
        .handshake_data()?
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .ok()?
        .protocol
}

/// Taken from the TLS handshake, never from application payloads.
pub(crate) fn peer_certificate_fingerprint(connection: &quinn::Connection) -> Option<String> {
    let identity = connection.peer_identity()?;
    let certificates = identity.downcast_ref::<Vec<CertificateDer<'static>>>()?;
    let certificate = certificates.first()?;
    Some(certificate_fingerprint(certificate.as_ref()))
}

#[derive(Debug)]
struct CertificateFingerprintVerifier {
    expected_fingerprint: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl CertificateFingerprintVerifier {
    fn new(
        expected_fingerprint: &str,
        provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Arc<Self>, TransportError> {
        let expected_fingerprint = expected_fingerprint.trim().to_ascii_lowercase();
        if expected_fingerprint.is_empty() {
            return Err(TransportError::Quic(
                "missing expected certificate fingerprint".to_owned(),
            ));
        }
        Ok(Arc::new(Self {
            expected_fingerprint,
            provider,
        }))
    }
}

impl ServerCertVerifier for CertificateFingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual_fingerprint = certificate_fingerprint(end_entity.as_ref()).to_ascii_lowercase();
        if actual_fingerprint == self.expected_fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Client certificates the host has paired with. Fingerprints use the `sha256:<hex>` form.
#[derive(Debug, Default)]
pub struct TrustedClientCertificateAllowlist {
    fingerprints: RwLock<HashSet<String>>,
}

impl TrustedClientCertificateAllowlist {
    pub fn new(fingerprints: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let allowlist = Self::default();
        allowlist.replace(fingerprints);
        allowlist
    }

    pub fn replace(&self, fingerprints: impl IntoIterator<Item = impl Into<String>>) {
        let mut set = HashSet::new();
        for fingerprint in fingerprints {
            let value = fingerprint.into().trim().to_ascii_lowercase();
            if !value.is_empty() {
                set.insert(value);
            }
        }
        if let Ok(mut guard) = self.fingerprints.write() {
            *guard = set;
        }
    }

    pub fn insert(&self, fingerprint: impl Into<String>) {
        let value = fingerprint.into().trim().to_ascii_lowercase();
        if !value.is_empty()
            && let Ok(mut guard) = self.fingerprints.write()
        {
            guard.insert(value);
        }
    }

    pub fn contains(&self, fingerprint: &str) -> bool {
        self.fingerprints
            .read()
            .ok()
            .is_some_and(|guard| guard.contains(&fingerprint.trim().to_ascii_lowercase()))
    }

    pub fn is_empty(&self) -> bool {
        self.fingerprints
            .read()
            .map_or(true, |guard| guard.is_empty())
    }
}

#[derive(Debug)]
struct AllowlistClientCertVerifier {
    allowlist: Arc<TrustedClientCertificateAllowlist>,
    provider: Arc<rustls::crypto::CryptoProvider>,
    root_hint_subjects: Vec<DistinguishedName>,
}

impl AllowlistClientCertVerifier {
    fn new(allowlist: Arc<TrustedClientCertificateAllowlist>) -> Arc<Self> {
        Arc::new(Self {
            allowlist,
            provider: Arc::new(rustls::crypto::ring::default_provider()),
            root_hint_subjects: Vec::new(),
        })
    }
}

impl ClientCertVerifier for AllowlistClientCertVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &self.root_hint_subjects
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        if self
            .allowlist
            .contains(&certificate_fingerprint(end_entity.as_ref()))
        {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }

    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }
}
