//! Confirmation codes and the request and response types shared by both endpoints.

use std::net::SocketAddr;

use lunet_stream_protocol::{PairingOperation, PairingResponseStatus};

use crate::SofaLinkClientIdentity;

/// Both screens derive this value independently. An untrusted responder cannot substitute
/// a short random code while relaying a pairing request for a different certificate.
pub fn pairing_confirmation_code(host_fingerprint: &str, client_fingerprint: &str) -> String {
    use sha2::{Digest, Sha256};
    let host = host_fingerprint.trim().to_ascii_lowercase();
    let client = client_fingerprint.trim().to_ascii_lowercase();
    let mut hash = Sha256::new();
    hash.update(b"sofalink-nearby-pairing-identities\0");
    hash.update(host.strip_prefix("sha256:").unwrap_or(&host));
    hash.update(b"\0");
    hash.update(client.strip_prefix("sha256:").unwrap_or(&client));
    hash.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingRemoteResponse {
    pub status: PairingResponseStatus,
    pub payload: Vec<u8>,
}

/// One pairing-channel request to a manually entered host address. The server certificate is
/// pinned to `expected_server_fingerprint`; `client_identity` is presented only when set.
#[derive(Clone)]
pub struct PairingRequest {
    pub server_addr: SocketAddr,
    pub expected_server_fingerprint: String,
    pub client_identity: Option<SofaLinkClientIdentity>,
    pub operation: PairingOperation,
    pub payload: Vec<u8>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn pairing_code_binds_both_identities_and_their_roles() {
        let host = "a".repeat(64);
        let client = "b".repeat(64);
        let code = crate::pairing_confirmation_code(&host, &client);
        assert_eq!(code.len(), 32);
        assert_ne!(code, crate::pairing_confirmation_code(&client, &host));
        assert_ne!(
            code,
            crate::pairing_confirmation_code(&host, &"c".repeat(64))
        );
        assert_eq!(
            code,
            crate::pairing_confirmation_code(&host.to_uppercase(), &client)
        );
        assert_eq!(
            code,
            crate::pairing_confirmation_code(
                &format!("sha256:{host}"),
                &format!("sha256:{client}")
            )
        );
    }
}
