//! Out-of-band LAN discovery for Lunet's own stream host.
//!
//! A probe is not pairing approval and does not expand trust. The reply is a
//! [`PairingUri`]; the receiver still pins the host certificate, and the host
//! still requires a confirmation code.
//!
//! Host status (probe `lunet-discover/2`): a receiver may ask one host whether it is
//! serving or failed to start. The answer is a pairing-URI-shaped text with two more keys,
//! `phase=serving|failed` and, when failed, `err=<HostErrorCode kebab id>`; a failed host
//! includes `a`/`fp` only when it knows them. Only `lunet-discover/2` probes get this
//! answer, and a host that failed to start answers nothing else, so:
//!
//! * old receivers (probe `/1` only) never see a failed host and never parse the new keys;
//!   their parser would also reject a reply without `a`/`fp` and stop listening;
//! * old hosts ignore `/2` probes (they answer only the exact `/1` probe), so a new
//!   receiver simply gets no status from them and keeps its own diagnosis.

use std::{
    collections::VecDeque,
    net::SocketAddr,
    time::{Duration, Instant},
};

use tokio::net::UdpSocket;

use crate::pairing_uri::{PairingUri, PairingUriError};

/// UDP port the host listens on for probes. The QUIC session port remains 47990.
pub const DISCOVERY_PORT: u16 = 47989;
pub const DISCOVERY_PROBE: &[u8] = b"lunet-discover/1";
/// Host status probe; answered with a [`HostStatusReply`] (see the module docs).
pub const DISCOVERY_STATUS_PROBE: &[u8] = b"lunet-discover/2";
const MAX_ERROR_CODE_BYTES: usize = 64;
pub const DISCOVERY_MAX_DATAGRAM: usize = 512;
const MAX_REPLIES_PER_SECOND: usize = 8;
const MAX_PATH_REPLIES_PER_SECOND: usize = 24;
const PATH_PROBE: &str = "lunet-path/1 ";

fn path_probe(target: SocketAddr) -> Option<Vec<u8>> {
    matches!(target.ip(), std::net::IpAddr::V4(ip) if ip.is_private())
        .then(|| format!("{PATH_PROBE}{target}").into_bytes())
}

/// Some WLANs pass discovery but lose initial unicast packets until both peers
/// send on the actual session ports. Give normal QUIC a head start. The probe
/// contains only the intended LAN endpoint, never QUIC data or credentials.
/// The handshake owns the probe lifetime, including cancellation and timeout.
pub(crate) async fn with_path_probes<F: std::future::Future>(
    handshake: F,
    udp: Option<std::net::UdpSocket>,
    target: SocketAddr,
) -> F::Output {
    let (Some(udp), Some(probe)) = (udp, path_probe(target)) else {
        return handshake.await;
    };
    tokio::pin!(handshake);
    let probes = async {
        tokio::time::sleep(Duration::from_millis(450)).await;
        if udp.set_broadcast(true).is_err() {
            return;
        }
        let discovery = (std::net::Ipv4Addr::BROADCAST, DISCOVERY_PORT);
        // A short bounded train allowed both pairing and media to start on
        // the tested WLAN. One small unicast reply per probe, no retransmitter.
        for _ in 0..30 {
            if udp.send_to(&probe, discovery).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    };
    tokio::select! {
        biased;
        result = &mut handshake => result,
        _ = probes => handshake.await,
    }
}

pub fn is_probe(bytes: &[u8]) -> bool {
    bytes.trim_ascii() == DISCOVERY_PROBE
}

pub fn decode_reply(bytes: &[u8]) -> Result<PairingUri, PairingUriError> {
    if bytes.len() > DISCOVERY_MAX_DATAGRAM {
        return Err(PairingUriError::TooLong);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| PairingUriError::Malformed)?;
    PairingUri::parse(text)
}

pub fn encode_reply(uri: &PairingUri) -> Result<Vec<u8>, PairingUriError> {
    let bytes = uri.to_string().into_bytes();
    if bytes.len() > DISCOVERY_MAX_DATAGRAM {
        return Err(PairingUriError::TooLong);
    }
    Ok(bytes)
}

pub fn is_status_probe(bytes: &[u8]) -> bool {
    bytes.trim_ascii() == DISCOVERY_STATUS_PROBE
}

/// Startup phase a host reports to a status probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostDiscoveryPhase {
    /// Listening for sessions.
    Serving,
    /// Startup failed; the host is not listening and stays in its failed phase.
    Failed,
}

/// A host's answer to [`DISCOVERY_STATUS_PROBE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostStatusReply {
    pub phase: HostDiscoveryPhase,
    /// `HostErrorCode` kebab-case id (`port-in-use`, ...) when failed.
    pub error_code: Option<String>,
    /// Host certificate fingerprint (`sha256:<hex>`) when the host knows it.
    pub host_fingerprint: Option<String>,
    pub host_name: Option<String>,
}

fn valid_error_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= MAX_ERROR_CODE_BYTES
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

impl HostStatusReply {
    /// Reply of a serving host: its pairing URI plus `phase=serving`. Still a valid pairing
    /// URI for any parser that ignores unknown keys.
    pub fn encode_serving(uri: &PairingUri) -> Result<Vec<u8>, PairingUriError> {
        let bytes = format!("{uri}&phase=serving").into_bytes();
        if bytes.len() > DISCOVERY_MAX_DATAGRAM {
            return Err(PairingUriError::TooLong);
        }
        Ok(bytes)
    }

    /// Reply of a host whose startup failed with `error_code`.
    pub fn encode_failed(
        error_code: &str,
        host_name: Option<&str>,
    ) -> Result<Vec<u8>, PairingUriError> {
        if !valid_error_code(error_code) {
            return Err(PairingUriError::Malformed);
        }
        let mut text = format!(
            "{}v={}",
            crate::PAIRING_URI_PREFIX,
            crate::PAIRING_URI_VERSION
        );
        if let Some(name) = host_name.filter(|name| {
            !name.is_empty()
                && name.chars().count() <= 64
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        }) {
            text.push_str("&n=");
            text.push_str(name);
        }
        text.push_str("&phase=failed&err=");
        text.push_str(error_code);
        let bytes = text.into_bytes();
        if bytes.len() > DISCOVERY_MAX_DATAGRAM {
            return Err(PairingUriError::TooLong);
        }
        Ok(bytes)
    }

    /// Lenient: unknown keys are ignored; a reply without `phase` (an older host answering
    /// the pairing URI only) is not a status reply.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > DISCOVERY_MAX_DATAGRAM {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?.trim();
        let query = text
            .get(..crate::PAIRING_URI_PREFIX.len())
            .filter(|prefix| prefix.eq_ignore_ascii_case(crate::PAIRING_URI_PREFIX))
            .map(|_| &text[crate::PAIRING_URI_PREFIX.len()..])?;
        let (mut version, mut phase, mut error_code, mut fingerprint, mut name) =
            (None, None, None, None, None);
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=')?;
            match key {
                "v" => version = Some(value),
                "phase" => phase = Some(value),
                "err" => error_code = Some(value),
                "fp" => fingerprint = Some(value),
                "n" => name = Some(value),
                _ => continue,
            }
        }
        if version != Some(crate::PAIRING_URI_VERSION) {
            return None;
        }
        let phase = match phase? {
            "serving" => HostDiscoveryPhase::Serving,
            "failed" => HostDiscoveryPhase::Failed,
            _ => return None,
        };
        let error_code = error_code.filter(|code| valid_error_code(code));
        if phase == HostDiscoveryPhase::Failed && error_code.is_none() {
            return None;
        }
        // A serving reply must be a complete pairing URI; take its normalised fields.
        let (host_fingerprint, host_name) = match phase {
            HostDiscoveryPhase::Serving => {
                let uri = PairingUri::parse(text).ok()?;
                (
                    Some(uri.host_fingerprint().to_owned()),
                    uri.host_name().map(str::to_owned),
                )
            }
            HostDiscoveryPhase::Failed => (fingerprint.map(str::to_owned), name.map(str::to_owned)),
        };
        Some(Self {
            phase,
            error_code: error_code
                .filter(|_| phase == HostDiscoveryPhase::Failed)
                .map(str::to_owned),
            host_fingerprint,
            host_name,
        })
    }
}

/// Asks the host at `host` (its discovery port) for its status; `None` without a status
/// answer in `timeout` (old host, host not running, firewall). Only replies from that
/// address are considered.
pub async fn probe_host_status(
    host: std::net::IpAddr,
    timeout: Duration,
) -> Option<HostStatusReply> {
    let bind: SocketAddr = if host.is_ipv6() {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    } else {
        (std::net::Ipv4Addr::UNSPECIFIED, 0).into()
    };
    probe_host_status_at(bind, SocketAddr::new(host, DISCOVERY_PORT), timeout).await
}

async fn probe_host_status_at(
    bind: SocketAddr,
    target: SocketAddr,
    timeout: Duration,
) -> Option<HostStatusReply> {
    let socket = UdpSocket::bind(bind).await.ok()?;
    socket.send_to(DISCOVERY_STATUS_PROBE, target).await.ok()?;
    let mut buf = vec![0u8; DISCOVERY_MAX_DATAGRAM + 1];
    tokio::time::timeout(timeout, async {
        loop {
            let (length, from) = socket.recv_from(&mut buf).await.ok()?;
            if from.ip() != target.ip() {
                continue;
            }
            if let Some(reply) = HostStatusReply::decode(&buf[..length]) {
                return Some(reply);
            }
        }
    })
    .await
    .ok()
    .flatten()
}

/// Decides whether a datagram should get a unicast pairing-URI reply.
pub fn consider_probe(bytes: &[u8], replies_in_last_second: usize) -> bool {
    bytes.len() <= DISCOVERY_MAX_DATAGRAM
        && is_probe(bytes)
        && replies_in_last_second < MAX_REPLIES_PER_SECOND
}

fn consider_status_probe(bytes: &[u8], replies_in_last_second: usize) -> bool {
    bytes.len() <= DISCOVERY_MAX_DATAGRAM
        && is_status_probe(bytes)
        && replies_in_last_second < MAX_REPLIES_PER_SECOND
}

/// Bound UDP responder. A serving host answers `/1` probes with its pairing URI (exactly as
/// before) and `/2` probes with that URI plus `phase=serving`; a host whose startup failed
/// ([`DiscoveryBeacon::bind_failed`]) answers only `/2` probes, with `phase=failed`.
pub struct DiscoveryBeacon {
    socket: UdpSocket,
    session_socket: Option<std::net::UdpSocket>,
    default: DiscoveryReplies,
    alternates: Vec<(std::net::IpAddr, DiscoveryReplies)>,
}

struct DiscoveryReplies {
    /// `None` for a failed host: `/1` probes get no answer.
    reply: Option<Vec<u8>>,
    status_reply: Option<Vec<u8>>,
    path: Option<Vec<u8>>,
}

impl DiscoveryReplies {
    fn serving(uri: &PairingUri) -> Result<Self, String> {
        Ok(Self {
            reply: Some(encode_reply(uri).map_err(|error| error.to_string())?),
            status_reply: HostStatusReply::encode_serving(uri).ok(),
            path: path_probe(uri.addresses()[0]),
        })
    }
}

impl DiscoveryBeacon {
    pub async fn bind(addr: SocketAddr, uri: &PairingUri) -> Result<Self, String> {
        Self::bind_with_alternates(addr, uri, &[], None).await
    }

    /// Only advertise an alternative when it is the OS-selected return path to
    /// this receiver. The main pairing URI and explicit host overrides stay fixed.
    pub(crate) async fn bind_with_alternates(
        addr: SocketAddr,
        uri: &PairingUri,
        addresses: &[SocketAddr],
        session_socket: Option<std::net::UdpSocket>,
    ) -> Result<Self, String> {
        let socket = UdpSocket::bind(addr)
            .await
            .map_err(|error| error.to_string())?;
        let mut alternates = Vec::new();
        for &address in addresses {
            let alternate = PairingUri::new(vec![address], uri.host_fingerprint(), uri.host_name())
                .map_err(|error| error.to_string())?;
            alternates.push((address.ip(), DiscoveryReplies::serving(&alternate)?));
        }
        Ok(Self {
            socket,
            session_socket,
            default: DiscoveryReplies::serving(uri)?,
            alternates,
        })
    }

    fn replies_for(&self, peer: SocketAddr) -> &DiscoveryReplies {
        if !self.alternates.is_empty()
            && let Ok(route) = std::net::UdpSocket::bind(if peer.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })
            // UDP connect selects a route without sending a datagram.
            && route.connect(peer).is_ok()
            && let Ok(local) = route.local_addr()
            && let Some((_, replies)) = self.alternates.iter().find(|(ip, _)| *ip == local.ip())
        {
            return replies;
        }
        &self.default
    }

    /// Responder of a host whose startup failed with `error_code` (a `HostErrorCode` id).
    pub async fn bind_failed(
        addr: SocketAddr,
        error_code: &str,
        host_name: Option<&str>,
    ) -> Result<Self, String> {
        let status_reply = HostStatusReply::encode_failed(error_code, host_name)
            .map_err(|error| error.to_string())?;
        let socket = UdpSocket::bind(addr)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self {
            socket,
            session_socket: None,
            default: DiscoveryReplies {
                reply: None,
                status_reply: Some(status_reply),
                path: None,
            },
            alternates: Vec::new(),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, String> {
        self.socket.local_addr().map_err(|error| error.to_string())
    }

    pub async fn serve(self, shutdown: impl std::future::Future<Output = ()>) {
        tokio::pin!(shutdown);
        let mut buf = vec![0u8; DISCOVERY_MAX_DATAGRAM + 1];
        let mut window: VecDeque<Instant> = VecDeque::new();
        let mut path_window: VecDeque<Instant> = VecDeque::new();
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                result = self.socket.recv_from(&mut buf) => {
                    let Ok((length, from)) = result else { continue };
                    let now = Instant::now();
                    while window.front().is_some_and(|sent| now.duration_since(*sent) > Duration::from_secs(1)) {
                        window.pop_front();
                    }
                    let datagram = &buf[..length];
                    if datagram.starts_with(PATH_PROBE.as_bytes()) {
                        while path_window.front().is_some_and(|sent| now.duration_since(*sent) > Duration::from_secs(1)) {
                            path_window.pop_front();
                        }
                        if let Some(socket) = &self.session_socket
                            && path_window.len() < MAX_PATH_REPLIES_PER_SECOND
                            && matches!(from.ip(), std::net::IpAddr::V4(ip) if ip.is_private())
                            && from.port() >= 1024
                            && self.replies_for(from).path.as_deref() == Some(datagram)
                        {
                            path_window.push_back(now);
                            // Too small to be a QUIC packet. Only reply to the source.
                            let _ = socket.send_to(&[0], from);
                        }
                        continue;
                    }
                    let reply = if self.default.reply.is_some() && consider_probe(datagram, window.len()) {
                        self.replies_for(from).reply.as_deref()
                    } else if consider_status_probe(datagram, window.len()) {
                        self.replies_for(from).status_reply.as_deref()
                    } else {
                        None
                    };
                    let Some(reply) = reply else { continue };
                    window.push_back(now);
                    let _ = self.socket.send_to(reply, from).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn sample_uri() -> PairingUri {
        PairingUri::new(
            vec!["192.168.31.150:47990".parse().unwrap()],
            "sha256:4c450b4be328f51c8c05b5e95525ccfe319ff59742edf4d186e6a91812dacb23",
            Some("PCOD"),
        )
        .unwrap()
    }

    #[test]
    fn path_probes_are_specific_to_one_private_ipv4_session_endpoint() {
        let probe = path_probe("192.168.31.150:47990".parse().unwrap()).unwrap();
        assert_eq!(probe, b"lunet-path/1 192.168.31.150:47990");
        assert!(!is_probe(&probe));
        assert!(!is_status_probe(&probe));
        let replies = DiscoveryReplies::serving(&sample_uri()).unwrap();
        assert_eq!(replies.path.as_ref(), Some(&probe));
        for address in ["192.168.31.150:47991", "192.168.31.151:47990"] {
            assert_ne!(path_probe(address.parse().unwrap()), replies.path);
        }
        for address in [
            "127.0.0.1:47990",
            "203.0.113.1:47990",
            "[::1]:47990",
            "255.255.255.255:47990",
        ] {
            assert!(path_probe(address.parse().unwrap()).is_none());
        }
    }

    #[tokio::test]
    async fn completed_handshake_never_enables_lan_broadcast() {
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let result = with_path_probes(
            std::future::ready(42),
            Some(udp.try_clone().unwrap()),
            "192.168.31.150:47990".parse().unwrap(),
        )
        .await;
        assert_eq!(result, 42);
        assert!(!udp.broadcast().unwrap());
    }

    #[test]
    fn only_the_exact_probe_is_answered_and_rate_limited() {
        assert!(is_probe(DISCOVERY_PROBE));
        assert!(is_probe(b"lunet-discover/1\n"));
        assert!(!is_probe(b"lunet-discover/2"));
        assert!(!is_probe(b""));
        assert!(consider_probe(DISCOVERY_PROBE, 0));
        assert!(consider_probe(DISCOVERY_PROBE, 7));
        assert!(!consider_probe(DISCOVERY_PROBE, 8));
        assert!(!consider_probe(&[0; DISCOVERY_MAX_DATAGRAM + 1], 0));
        let uri = sample_uri();
        let reply = encode_reply(&uri).unwrap();
        let parsed = decode_reply(&reply).unwrap();
        assert_eq!(parsed.host_fingerprint(), uri.host_fingerprint());
        assert_eq!(parsed.addresses(), uri.addresses());
        assert_eq!(parsed.host_name(), Some("PCOD"));
        assert!(decode_reply(b"not-a-uri").is_err());
        assert!(decode_reply(&vec![b'x'; DISCOVERY_MAX_DATAGRAM + 1]).is_err());
    }

    #[tokio::test]
    async fn loopback_probe_returns_the_pairing_uri() {
        let uri = sample_uri();
        let beacon =
            DiscoveryBeacon::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0), &uri)
                .await
                .unwrap();
        let server = beacon.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            beacon
                .serve(async {
                    let _ = stopped.await;
                })
                .await;
        });
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client.send_to(DISCOVERY_PROBE, server).await.unwrap();
        let mut buf = [0u8; DISCOVERY_MAX_DATAGRAM];
        let (length, _) = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buf))
            .await
            .expect("discovery reply")
            .unwrap();
        let parsed = decode_reply(&buf[..length]).unwrap();
        assert_eq!(parsed.to_string(), uri.to_string());
        client.send_to(b"garbage", server).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(200), client.recv_from(&mut buf))
                .await
                .is_err()
        );
        let _ = stop.send(());
        task.await.unwrap();
    }

    async fn serve_beacon(
        beacon: DiscoveryBeacon,
    ) -> (
        SocketAddr,
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let server = beacon.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            beacon
                .serve(async {
                    let _ = stopped.await;
                })
                .await;
        });
        (server, stop, task)
    }

    async fn ask(client: &UdpSocket, server: SocketAddr, probe: &[u8]) -> Option<Vec<u8>> {
        client.send_to(probe, server).await.unwrap();
        let mut buf = [0u8; DISCOVERY_MAX_DATAGRAM];
        tokio::time::timeout(Duration::from_millis(300), client.recv_from(&mut buf))
            .await
            .ok()
            .map(|result| buf[..result.unwrap().0].to_vec())
    }

    #[tokio::test]
    async fn serving_host_answers_v1_unchanged_and_v2_with_its_phase() {
        let uri = sample_uri();
        let beacon =
            DiscoveryBeacon::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0), &uri)
                .await
                .unwrap();
        let (server, stop, task) = serve_beacon(beacon).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        // An old receiver: byte-identical pairing URI.
        let v1 = ask(&client, server, DISCOVERY_PROBE).await.unwrap();
        assert_eq!(v1, encode_reply(&uri).unwrap());
        let v2 = ask(&client, server, DISCOVERY_STATUS_PROBE).await.unwrap();
        // Still a pairing URI for parsers that ignore unknown keys (Rust and Kotlin do).
        assert_eq!(decode_reply(&v2).unwrap().to_string(), uri.to_string());
        let status = HostStatusReply::decode(&v2).unwrap();
        assert_eq!(status.phase, HostDiscoveryPhase::Serving);
        assert_eq!(status.error_code, None);
        assert_eq!(
            status.host_fingerprint.as_deref(),
            Some(uri.host_fingerprint())
        );
        assert_eq!(status.host_name.as_deref(), Some("PCOD"));
        let _ = stop.send(());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn multi_homed_host_returns_the_interface_that_reaches_the_receiver() {
        let primary = sample_uri();
        let alternate = "127.0.0.1:47990".parse().unwrap();
        let beacon = DiscoveryBeacon::bind_with_alternates(
            "0.0.0.0:0".parse().unwrap(),
            &primary,
            &[alternate],
            None,
        )
        .await
        .unwrap();
        let (mut server, stop, task) = serve_beacon(beacon).await;
        server.set_ip(Ipv4Addr::LOCALHOST.into());
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        for probe in [DISCOVERY_PROBE, DISCOVERY_STATUS_PROBE] {
            let reply = ask(&client, server, probe).await.unwrap();
            let uri = decode_reply(&reply).unwrap();
            assert_eq!(uri.addresses(), &[alternate]);
            assert_eq!(uri.host_fingerprint(), primary.host_fingerprint());
            assert_eq!(uri.host_name(), primary.host_name());
        }
        let _ = stop.send(());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn failed_host_answers_only_the_status_probe() {
        let beacon = DiscoveryBeacon::bind_failed(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            "port-in-use",
            Some("PCOD"),
        )
        .await
        .unwrap();
        let (server, stop, task) = serve_beacon(beacon).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        // Old receivers never learn about a host that is not listening.
        assert_eq!(ask(&client, server, DISCOVERY_PROBE).await, None);
        let reply = ask(&client, server, DISCOVERY_STATUS_PROBE).await.unwrap();
        assert!(decode_reply(&reply).is_err(), "not a pairable URI");
        assert_eq!(
            HostStatusReply::decode(&reply),
            Some(HostStatusReply {
                phase: HostDiscoveryPhase::Failed,
                error_code: Some("port-in-use".to_owned()),
                host_fingerprint: None,
                host_name: Some("PCOD".to_owned()),
            })
        );
        let status = probe_host_status_at(
            "127.0.0.1:0".parse().unwrap(),
            server,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(status.error_code.as_deref(), Some("port-in-use"));
        let _ = stop.send(());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn old_host_gives_no_status_and_the_probe_times_out() {
        // An old host: same responder minus the status reply (it answers only `/1`).
        let uri = sample_uri();
        let mut beacon =
            DiscoveryBeacon::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0), &uri)
                .await
                .unwrap();
        beacon.default.status_reply = None;
        let (server, stop, task) = serve_beacon(beacon).await;
        assert_eq!(
            probe_host_status_at(
                "127.0.0.1:0".parse().unwrap(),
                server,
                Duration::from_millis(300)
            )
            .await,
            None
        );
        let _ = stop.send(());
        task.await.unwrap();
    }

    #[test]
    fn status_replies_are_validated_and_lenient() {
        assert_eq!(
            HostStatusReply::decode(&encode_reply(&sample_uri()).unwrap()),
            None,
            "no phase"
        );
        assert_eq!(
            HostStatusReply::decode(b"lunet://pair?v=1&phase=failed"),
            None,
            "no code"
        );
        assert_eq!(
            HostStatusReply::decode(b"lunet://pair?v=2&phase=failed&err=x"),
            None
        );
        assert_eq!(
            HostStatusReply::decode(b"lunet://pair?v=1&phase=failed&err=Bad_Code"),
            None
        );
        assert_eq!(
            HostStatusReply::decode(b"lunet://pair?v=1&phase=paused&err=x"),
            None
        );
        let later = HostStatusReply::decode(
            b"lunet://pair?v=1&phase=failed&err=capture-unavailable&since=5",
        )
        .unwrap();
        assert_eq!(later.error_code.as_deref(), Some("capture-unavailable"));
        assert!(HostStatusReply::encode_failed("Port In Use", None).is_err());
        let unnamed =
            HostStatusReply::encode_failed("startup-failed", Some("名字 带空格")).unwrap();
        assert_eq!(unnamed, b"lunet://pair?v=1&phase=failed&err=startup-failed");
        assert!(!is_probe(DISCOVERY_STATUS_PROBE));
        assert!(is_status_probe(b"lunet-discover/2\n"));
    }
}
