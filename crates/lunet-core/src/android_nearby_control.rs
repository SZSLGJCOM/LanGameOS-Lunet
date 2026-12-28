//! Authenticated pairing operations against a manually entered host address, invoked off
//! Android's UI thread. Lunet has no discovery: the user supplies endpoint and host fingerprint.
use base64::{Engine, engine::general_purpose::STANDARD};
use jni::{
    EnvUnowned,
    objects::{JByteArray, JClass},
    sys::jbyteArray,
};
use lunet_stream_protocol::nearby_session::{
    NearbyActiveSession, NearbyPairingConfirmation, NearbyPairingRequest, NearbyPairingResponse,
    NearbyPlaybackRequest,
};
use lunet_stream_protocol::{PairingOperation, PairingResponseStatus};
use lunet_stream_transport::{PairingRequest, SofaLinkClientIdentity, SofaLinkIdentitySecret};
use serde_json::{Value, json};
use std::net::SocketAddr;
use uuid::Uuid;

/// Certificate pin wire form: exactly 64 lowercase SHA-256 hex characters (the rule of the
/// former member-transfer `MemberCertificateFingerprint::from_wire_digest`).
#[derive(Clone, Debug, Eq, PartialEq)]
struct WireFingerprint(String);

impl WireFingerprint {
    fn from_wire_digest(value: &str) -> Result<Self, String> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(
                "member device certificate fingerprint must be 64 lowercase SHA-256 hex characters"
                    .to_owned(),
            );
        }
        Ok(Self(value.to_owned()))
    }

    fn wire_digest(&self) -> &str {
        &self.0
    }
}

/// UUIDv5 namespace of the former `NearbyDeviceId::from_certificate`; kept so saved pairings
/// and hosts see the same client device id.
const NEARBY_DEVICE_NAMESPACE: Uuid = Uuid::from_u128(0x985d9b4f_0cc8_57da_85fd_14bf29bf2068);

struct NearbyIdentity {
    device_id: Uuid,
    certificate_fingerprint: WireFingerprint,
}

impl NearbyIdentity {
    fn new(certificate_fingerprint: WireFingerprint) -> Self {
        Self {
            device_id: Uuid::new_v5(
                &NEARBY_DEVICE_NAMESPACE,
                certificate_fingerprint.wire_digest().as_bytes(),
            ),
            certificate_fingerprint,
        }
    }

    fn device_id(&self) -> Uuid {
        self.device_id
    }

    fn certificate_fingerprint(&self) -> &WireFingerprint {
        &self.certificate_fingerprint
    }
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing {key}"))
}

fn identity(value: &Value) -> Result<SofaLinkClientIdentity, String> {
    let decode = |key| {
        STANDARD
            .decode(field(value, key)?)
            .map_err(|_| "Invalid identity encoding".to_owned())
    };
    SofaLinkClientIdentity::from_secret(
        SofaLinkIdentitySecret::from_der(
            decode("clientCertificateDer")?,
            decode("clientPrivateKeyPkcs8Der")?,
        )
        .map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())
}

fn nearby_identity(identity: &SofaLinkClientIdentity) -> Result<NearbyIdentity, String> {
    Ok(NearbyIdentity::new(wire_fingerprint(
        identity.certificate_fingerprint(),
    )?))
}

fn wire_fingerprint(value: &str) -> Result<WireFingerprint, String> {
    WireFingerprint::from_wire_digest(value.strip_prefix("sha256:").unwrap_or(value))
}

fn transport_fingerprint(value: &str) -> Result<String, String> {
    Ok(format!("sha256:{}", wire_fingerprint(value)?.wire_digest()))
}

fn pairing_request(local: &NearbyIdentity, name: &str) -> NearbyPairingRequest {
    NearbyPairingRequest {
        client_device_id: local.device_id().to_string(),
        client_fingerprint: local.certificate_fingerprint().wire_digest().to_owned(),
        client_name: name.to_owned(),
    }
}

fn execute(value: Value) -> Result<Value, String> {
    let operation = field(&value, "operation")?;
    if operation == "identity" {
        let identity = SofaLinkClientIdentity::generate().map_err(|error| error.to_string())?;
        let nearby = nearby_identity(&identity)?;
        return Ok(identity.export_secret().expose_der(|certificate, key| {
            json!({
                "clientCertificateDer": STANDARD.encode(certificate),
                "clientPrivateKeyPkcs8Der": STANDARD.encode(key),
                "clientDeviceId": nearby.device_id().to_string(),
                "clientFingerprint": nearby.certificate_fingerprint().wire_digest(),
            })
        }));
    }
    let identity = identity(&value["identity"])?;
    let local = nearby_identity(&identity)?;
    let runtime = crate::android_session::runtime()?;
    let endpoint: SocketAddr = field(&value, "endpoint")?
        .parse()
        .map_err(|_| "Invalid host endpoint")?;
    let fingerprint = transport_fingerprint(field(&value, "fingerprint")?)?;
    let (request_operation, payload) = match operation {
        "pair" => (
            PairingOperation::Exchange,
            serde_json::to_vec(&pairing_request(&local, field(&value, "clientName")?)),
        ),
        "confirm" => (
            PairingOperation::Confirm,
            serde_json::to_vec(&NearbyPairingConfirmation {
                request_id: field(&value, "requestId")?.to_owned(),
            }),
        ),
        "active" => {
            let request: NearbyPlaybackRequest = serde_json::from_value(value["profile"].clone())
                .map_err(|error| error.to_string())?;
            (
                PairingOperation::ActiveSession,
                serde_json::to_vec(&request),
            )
        }
        "currentVideoMode" => (PairingOperation::CurrentVideoMode, Ok(Vec::new())),
        _ => return Err("Unknown Nearby operation".to_owned()),
    };
    let payload = payload.map_err(|error| error.to_string())?;
    let client_identity = matches!(
        request_operation,
        PairingOperation::ActiveSession | PairingOperation::CurrentVideoMode
    )
    .then(|| identity.clone());
    let connector = crate::default_stream_connector();
    let response = runtime
        .block_on(connector.pairing_request(PairingRequest {
            server_addr: endpoint,
            expected_server_fingerprint: fingerprint.clone(),
            client_identity,
            operation: request_operation,
            payload,
        }))
        .map_err(|error| error.to_string())?;
    if response.status != PairingResponseStatus::Ok {
        return Err(String::from_utf8_lossy(&response.payload)
            .chars()
            .take(512)
            .collect());
    }
    if operation == "pair" || operation == "confirm" {
        let reply: NearbyPairingResponse =
            serde_json::from_slice(&response.payload).map_err(|error| error.to_string())?;
        let expected = lunet_stream_transport::pairing_confirmation_code(
            &fingerprint,
            identity.certificate_fingerprint(),
        );
        if reply.confirmation_code != expected {
            return Err("主机核验码与本机证书不一致，配对已停止".to_owned());
        }
    }
    if operation == "active" {
        let accepted: NearbyActiveSession =
            serde_json::from_slice(&response.payload).map_err(|error| error.to_string())?;
        let requested: NearbyPlaybackRequest =
            serde_json::from_value(value["profile"].clone()).map_err(|error| error.to_string())?;
        accepted.negotiate(&requested)?;
    }
    if operation == "currentVideoMode" {
        let mode: lunet_stream_protocol::SofaVideoMode =
            serde_json::from_slice(&response.payload).map_err(|error| error.to_string())?;
        mode.validate()?;
    }
    serde_json::from_slice(&response.payload).map_err(|error| error.to_string())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_langame_lunet_NativeBridge_nearbyControl(
    unowned_env: EnvUnowned<'_>,
    _: JClass<'_>,
    request: JByteArray<'_>,
) -> jbyteArray {
    crate::android_jni::native_entry(unowned_env, |env| {
        let result = (|| {
            let count = request.len(env).map_err(|error| error.to_string())?;
            if !(1..=131_072).contains(&count) {
                return Err("Nearby request size is invalid".to_owned());
            }
            let mut bytes = env
                .convert_byte_array(request)
                .map_err(|error| error.to_string())?;
            let request = serde_json::from_slice(&bytes).map_err(|error| error.to_string());
            bytes.fill(0);
            let mut encoded =
                serde_json::to_vec(&execute(request?)?).map_err(|error| error.to_string())?;
            let result = env
                .byte_array_from_slice(&encoded)
                .map(|array| array.into_raw())
                .map_err(|error| error.to_string());
            encoded.fill(0);
            result
        })();
        match result {
            Ok(array) => array,
            Err(error) => {
                crate::android_jni::throw_state(env, error);
                std::ptr::null_mut()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_identity_round_trips_into_pairing_wire() {
        let saved = execute(json!({"operation":"identity"})).unwrap();
        let identity = identity(&saved).unwrap();
        let nearby = nearby_identity(&identity).unwrap();
        let request = pairing_request(&nearby, "Lunet phone");
        assert_eq!(request.client_fingerprint.len(), 64);
        assert_eq!(request.client_fingerprint, saved["clientFingerprint"]);
        assert_eq!(request.client_device_id, saved["clientDeviceId"]);
        assert_eq!(
            transport_fingerprint(&request.client_fingerprint).unwrap(),
            identity.certificate_fingerprint()
        );
    }

    #[test]
    fn discovered_pin_is_normalized_for_active_session_tls_and_confirmation() {
        let host = SofaLinkClientIdentity::generate().unwrap();
        let client = SofaLinkClientIdentity::generate().unwrap();
        let raw = wire_fingerprint(host.certificate_fingerprint()).unwrap();
        assert_eq!(
            transport_fingerprint(raw.wire_digest()).unwrap(),
            host.certificate_fingerprint()
        );
        assert_eq!(
            transport_fingerprint(host.certificate_fingerprint()).unwrap(),
            host.certificate_fingerprint()
        );
        assert_eq!(
            lunet_stream_transport::pairing_confirmation_code(
                raw.wire_digest(),
                client.certificate_fingerprint()
            ),
            lunet_stream_transport::pairing_confirmation_code(
                host.certificate_fingerprint(),
                client.certificate_fingerprint()
            )
        );
        assert!(transport_fingerprint("sha256:invalid").is_err());
    }

    #[test]
    fn device_id_matches_the_former_nearby_uuid_v5_derivation() {
        // Vector computed with Python uuid.uuid5 over the same namespace and digest bytes.
        let identity = NearbyIdentity::new(WireFingerprint::from_wire_digest(&"a".repeat(64)).unwrap());
        assert_eq!(
            identity.device_id().to_string(),
            "0444fb15-3661-50c4-85a3-9d25fc07268b"
        );
        assert!(WireFingerprint::from_wire_digest(&"A".repeat(64)).is_err());
        assert!(WireFingerprint::from_wire_digest(&"a".repeat(63)).is_err());
    }
}
