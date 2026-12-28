//! One-shot pairing exchanges on the pairing endpoint.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use async_trait::async_trait;
use lunet_stream_protocol::{
    PAIRING_MAX_PAYLOAD_BYTES, PairingFrame, PairingOperation, PairingResponseStatus,
};
use quinn::VarInt;

use super::{
    client::bind_client_endpoint,
    tls::{
        LUNET_DIRECT_PAIRING_ALPN, LUNET_DIRECT_SERVER_NAME, client_config,
        peer_certificate_fingerprint,
    },
};
use crate::{PairingRemoteResponse, PairingRequest, TransportError};

const PAIRING_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const PAIRING_FRAME_MAX_BYTES: usize = PAIRING_MAX_PAYLOAD_BYTES + 10;
pub(crate) const PAIRING_MAX_CONCURRENT_CONNECTIONS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingRequestResult {
    pub status: PairingResponseStatus,
    pub payload: Vec<u8>,
}

impl PairingRequestResult {
    pub fn ok(payload: Vec<u8>) -> Self {
        Self {
            status: PairingResponseStatus::Ok,
            payload,
        }
    }

    pub fn rejected(payload: Vec<u8>) -> Self {
        Self {
            status: PairingResponseStatus::Rejected,
            payload,
        }
    }
}

#[async_trait]
pub trait PairingRequestHandler: Send + Sync {
    async fn handle_pairing_request(
        &self,
        context: PairingPeerContext,
        operation: PairingOperation,
        payload: Vec<u8>,
    ) -> PairingRequestResult;
}

#[derive(Clone, Debug)]
pub struct PairingPeerContext {
    pub address: SocketAddr,
    /// Derived from the TLS handshake, never from request JSON. Present only for a client
    /// certificate that is already allowlisted on the host.
    pub certificate_fingerprint: Option<String>,
}

pub(crate) async fn request(
    request: PairingRequest,
) -> Result<PairingRemoteResponse, TransportError> {
    let (endpoint, udp) = bind_client_endpoint(request.server_addr)?;
    let config = client_config(
        &request.expected_server_fingerprint,
        request.client_identity.as_ref(),
        &[LUNET_DIRECT_PAIRING_ALPN],
    )?;
    let operation = request.operation;
    let encoded = PairingFrame::request(operation, request.payload)
        .map_err(|_| TransportError::Pairing("invalid request frame".to_owned()))?
        .encode()
        .map_err(|_| TransportError::Pairing("invalid request frame".to_owned()))?;
    tokio::time::timeout(PAIRING_REQUEST_TIMEOUT, async {
        let connecting = endpoint
            .connect_with(config, request.server_addr, LUNET_DIRECT_SERVER_NAME)
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let connection = crate::discovery::with_path_probes(connecting, udp, request.server_addr)
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let (mut send, mut receive) = connection
            .open_bi()
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        send.write_all(&encoded)
            .await
            .map_err(|error| TransportError::Pairing(error.to_string()))?;
        send.finish()
            .map_err(|error| TransportError::Pairing(error.to_string()))?;
        let encoded = receive
            .read_to_end(PAIRING_FRAME_MAX_BYTES)
            .await
            .map_err(|error| TransportError::Pairing(error.to_string()))?;
        connection.close(VarInt::from_u32(0), b"pairing-request-complete");
        let response = PairingFrame::decode(&encoded)
            .map_err(|_| TransportError::Pairing("invalid response frame".to_owned()))?;
        if response.operation != operation {
            return Err(TransportError::Pairing(
                "pairing response operation mismatch".to_owned(),
            ));
        }
        Ok(PairingRemoteResponse {
            status: response.status,
            payload: response.payload,
        })
    })
    .await
    .map_err(|_| TransportError::Timeout)?
}

pub(crate) async fn serve_pairing_connection(
    connection: quinn::Connection,
    handler: Arc<dyn PairingRequestHandler>,
    _slot: tokio::sync::OwnedSemaphorePermit,
) {
    let result = tokio::time::timeout(PAIRING_REQUEST_TIMEOUT, async {
        let (mut send, mut receive) = connection.accept_bi().await.map_err(|_| ())?;
        let encoded = receive
            .read_to_end(PAIRING_FRAME_MAX_BYTES)
            .await
            .map_err(|_| ())?;
        let request = PairingFrame::decode(&encoded).map_err(|_| ())?;
        if request.status != PairingResponseStatus::Ok {
            return Err(());
        }
        let handled = handler
            .handle_pairing_request(
                PairingPeerContext {
                    address: connection.remote_address(),
                    certificate_fingerprint: peer_certificate_fingerprint(&connection),
                },
                request.operation,
                request.payload,
            )
            .await;
        let response = PairingFrame::response(request.operation, handled.status, handled.payload)
            .map_err(|_| ())?
            .encode()
            .map_err(|_| ())?;
        send.write_all(&response).await.map_err(|_| ())?;
        send.finish().map_err(|_| ())?;
        let _ = send.stopped().await;
        Ok::<(), ()>(())
    })
    .await;
    let (code, reason) = if matches!(result, Ok(Ok(()))) {
        (0, b"pairing-request-complete".as_slice())
    } else {
        (3, b"invalid-pairing-request".as_slice())
    };
    connection.close(VarInt::from_u32(code), reason);
}
