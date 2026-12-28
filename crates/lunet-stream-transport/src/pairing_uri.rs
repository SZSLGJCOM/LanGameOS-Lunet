//! Out-of-band pairing string for Lunet direct QUIC, shown by `lunet-host serve` as a QR code
//! and as copyable text. It is not part of the wire protocol: it only carries what an operator
//! would otherwise type on the receiver (host address and pinned certificate fingerprint).
//! Trust is unchanged: the receiver pins the fingerprint in the TLS handshake and both ends
//! still show the pairing confirmation code.
//!
//! Format (version 1):
//!
//! ```text
//! lunet://pair?v=1&a=<ip>:<port>[&a=<ip>:<port>...]&fp=sha256:<64 hex>[&n=<name>]
//! ```
//!
//! * `a`: one to four IP-literal socket addresses, best first (IPv6 as `[addr]:port`).
//! * `fp`: SHA-256 of the host certificate DER, the same text as [`crate::certificate_fingerprint`].
//! * `n`: optional display name, at most 64 characters.
//!
//! Values are percent-encoded UTF-8 (`+` is a literal plus). Scheme and host are
//! case-insensitive, unknown parameters are ignored, and a repeated `v`, `fp` or `n` is rejected.

use std::{fmt, net::SocketAddr};

pub const PAIRING_URI_PREFIX: &str = "lunet://pair?";
pub const PAIRING_URI_VERSION: &str = "1";
const MAX_URI_BYTES: usize = 512;
const MAX_ADDRESSES: usize = 4;
const MAX_NAME_CHARS: usize = 64;
const FINGERPRINT_PREFIX: &str = "sha256:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingUri {
    addresses: Vec<SocketAddr>,
    host_fingerprint: String,
    host_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingUriError {
    #[error("not a Lunet pairing string")]
    NotPairingUri,
    #[error("pairing string is too long")]
    TooLong,
    #[error("unsupported pairing string version")]
    UnsupportedVersion,
    #[error("pairing string has no usable host address")]
    MissingAddress,
    #[error("pairing string has too many host addresses")]
    TooManyAddresses,
    #[error("invalid host address in pairing string")]
    InvalidAddress,
    #[error("invalid certificate fingerprint in pairing string")]
    InvalidFingerprint,
    #[error("invalid host name in pairing string")]
    InvalidName,
    #[error("malformed pairing string")]
    Malformed,
}

impl PairingUri {
    pub fn new(
        addresses: Vec<SocketAddr>,
        host_fingerprint: &str,
        host_name: Option<&str>,
    ) -> Result<Self, PairingUriError> {
        if addresses.is_empty() {
            return Err(PairingUriError::MissingAddress);
        }
        if addresses.len() > MAX_ADDRESSES {
            return Err(PairingUriError::TooManyAddresses);
        }
        if !addresses.iter().all(|address| usable_address(*address)) {
            return Err(PairingUriError::InvalidAddress);
        }
        let host_name = match host_name.map(str::trim) {
            None | Some("") => None,
            Some(name) => Some(validate_name(name)?),
        };
        Ok(Self {
            addresses,
            host_fingerprint: normalize_fingerprint(host_fingerprint)?,
            host_name,
        })
    }

    pub fn addresses(&self) -> &[SocketAddr] {
        &self.addresses
    }

    /// `sha256:` followed by 64 lowercase hex digits.
    pub fn host_fingerprint(&self) -> &str {
        &self.host_fingerprint
    }

    pub fn host_name(&self) -> Option<&str> {
        self.host_name.as_deref()
    }

    pub fn parse(text: &str) -> Result<Self, PairingUriError> {
        let text = text.trim();
        if text.len() > MAX_URI_BYTES {
            return Err(PairingUriError::TooLong);
        }
        let query = text
            .get(..PAIRING_URI_PREFIX.len())
            .filter(|prefix| prefix.eq_ignore_ascii_case(PAIRING_URI_PREFIX))
            .map(|_| &text[PAIRING_URI_PREFIX.len()..])
            .ok_or(PairingUriError::NotPairingUri)?;
        let (mut version, mut fingerprint, mut name) = (None, None, None);
        let mut addresses = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').ok_or(PairingUriError::Malformed)?;
            let value = percent_decode(value)?;
            let slot = match key {
                "v" => &mut version,
                "fp" => &mut fingerprint,
                "n" => &mut name,
                "a" => {
                    if addresses.len() == MAX_ADDRESSES {
                        return Err(PairingUriError::TooManyAddresses);
                    }
                    let address: SocketAddr =
                        value.parse().map_err(|_| PairingUriError::InvalidAddress)?;
                    addresses.push(address);
                    continue;
                }
                _ => continue,
            };
            if slot.replace(value).is_some() {
                return Err(PairingUriError::Malformed);
            }
        }
        if version.as_deref() != Some(PAIRING_URI_VERSION) {
            return Err(PairingUriError::UnsupportedVersion);
        }
        Self::new(
            addresses,
            fingerprint
                .as_deref()
                .ok_or(PairingUriError::InvalidFingerprint)?,
            name.as_deref(),
        )
    }
}

impl fmt::Display for PairingUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{PAIRING_URI_PREFIX}v={PAIRING_URI_VERSION}")?;
        for address in &self.addresses {
            write!(f, "&a={}", percent_encode(&address.to_string()))?;
        }
        write!(f, "&fp={}", self.host_fingerprint)?;
        if let Some(name) = &self.host_name {
            write!(f, "&n={}", percent_encode(name))?;
        }
        Ok(())
    }
}

/// Loopback stays valid for single-machine tests (`lunet-host e2e-client`).
fn usable_address(address: SocketAddr) -> bool {
    let ip = address.ip();
    let broadcast = matches!(address, SocketAddr::V4(v4) if v4.ip().is_broadcast());
    address.port() != 0 && !ip.is_unspecified() && !ip.is_multicast() && !broadcast
}

fn normalize_fingerprint(text: &str) -> Result<String, PairingUriError> {
    let text = text.trim();
    let hex = text
        .get(..FINGERPRINT_PREFIX.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(FINGERPRINT_PREFIX))
        .map_or(text, |_| &text[FINGERPRINT_PREFIX.len()..]);
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(PairingUriError::InvalidFingerprint);
    }
    Ok(format!("{FINGERPRINT_PREFIX}{}", hex.to_ascii_lowercase()))
}

fn validate_name(name: &str) -> Result<String, PairingUriError> {
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(PairingUriError::InvalidName);
    }
    Ok(name.to_owned())
}

/// Keeps RFC 3986 unreserved characters and `:`; everything else becomes `%XX` of its UTF-8.
fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b':') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn percent_decode(value: &str) -> Result<String, PairingUriError> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = value
                .get(index + 1..index + 3)
                .ok_or(PairingUriError::Malformed)?;
            decoded.push(u8::from_str_radix(hex, 16).map_err(|_| PairingUriError::Malformed)?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| PairingUriError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "4c450b4be328f51c8c05b5e95525ccfe319ff59742edf4d186e6a91812dacb23";

    fn lan() -> SocketAddr {
        "192.168.31.150:47990".parse().unwrap()
    }

    #[test]
    fn round_trips_addresses_fingerprint_and_name() {
        let v6: SocketAddr = "[fe80::1%3]:47990".parse().unwrap();
        let uri = PairingUri::new(
            vec![lan(), v6],
            &format!("SHA256:{}", HEX.to_ascii_uppercase()),
            Some(" PC \u{684c}\u{9762} "),
        )
        .unwrap();
        let text = uri.to_string();
        assert_eq!(
            text,
            format!(
                "lunet://pair?v=1&a=192.168.31.150:47990&a=%5Bfe80::1%253%5D:47990\
                 &fp=sha256:{HEX}&n=PC%20%E6%A1%8C%E9%9D%A2"
            )
        );
        let parsed = PairingUri::parse(&text).unwrap();
        assert_eq!(parsed, uri);
        assert_eq!(parsed.addresses(), &[lan(), v6]);
        assert_eq!(parsed.host_fingerprint(), format!("sha256:{HEX}"));
        assert_eq!(parsed.host_name(), Some("PC \u{684c}\u{9762}"));
    }

    #[test]
    fn parse_is_lenient_where_harmless() {
        let parsed = PairingUri::parse(&format!(
            "  LUNET://PAIR?future=x&v=1&fp={HEX}&a=192.168.31.150:47990&&n=  \n"
        ))
        .unwrap();
        assert_eq!(parsed.addresses(), &[lan()]);
        assert_eq!(parsed.host_fingerprint(), format!("sha256:{HEX}"));
        assert_eq!(parsed.host_name(), None);
    }

    #[test]
    fn parse_rejects_bad_input() {
        let ok = format!("a=192.168.31.150:47990&fp=sha256:{HEX}");
        for (text, error) in [
            (
                format!("https://pair?v=1&{ok}"),
                PairingUriError::NotPairingUri,
            ),
            (
                format!("lunet://pair?{ok}"),
                PairingUriError::UnsupportedVersion,
            ),
            (
                format!("lunet://pair?v=2&{ok}"),
                PairingUriError::UnsupportedVersion,
            ),
            (
                format!("lunet://pair?v=1&v=1&{ok}"),
                PairingUriError::Malformed,
            ),
            (
                format!("lunet://pair?v=1&{ok}&fp=sha256:{HEX}"),
                PairingUriError::Malformed,
            ),
            (
                format!("lunet://pair?v=1&fp=sha256:{HEX}"),
                PairingUriError::MissingAddress,
            ),
            (
                "lunet://pair?v=1&a=192.168.31.150:47990&fp=sha256:1234".to_owned(),
                PairingUriError::InvalidFingerprint,
            ),
            (
                format!(
                    "lunet://pair?v=1&a=192.168.31.150:47990&fp=sha256:{}",
                    "g".repeat(64)
                ),
                PairingUriError::InvalidFingerprint,
            ),
            (
                format!("lunet://pair?v=1&a=pcod.local:47990&fp={HEX}"),
                PairingUriError::InvalidAddress,
            ),
            (
                format!("lunet://pair?v=1&a=0.0.0.0:47990&fp={HEX}"),
                PairingUriError::InvalidAddress,
            ),
            (
                format!("lunet://pair?v=1&a=192.168.31.150:0&fp={HEX}"),
                PairingUriError::InvalidAddress,
            ),
            (
                format!("lunet://pair?v=1&{ok}&n=%E6%A1"),
                PairingUriError::Malformed,
            ),
            (
                format!("lunet://pair?v=1&{ok}&n=%zz"),
                PairingUriError::Malformed,
            ),
            (
                format!("lunet://pair?v=1&{ok}&n=a%0Ab"),
                PairingUriError::InvalidName,
            ),
            (
                format!("lunet://pair?v=1&{ok}&n={}", "x".repeat(65)),
                PairingUriError::InvalidName,
            ),
            (
                format!("lunet://pair?v=1&{ok}&broken"),
                PairingUriError::Malformed,
            ),
            (
                format!("lunet://pair?v=1&{ok}&x={}", "y".repeat(MAX_URI_BYTES)),
                PairingUriError::TooLong,
            ),
            (
                format!("lunet://pair?v=1&fp={HEX}{}", "&a=10.0.0.1:1".repeat(5)),
                PairingUriError::TooManyAddresses,
            ),
        ] {
            assert_eq!(PairingUri::parse(&text), Err(error), "{text}");
        }
    }

    #[test]
    fn loopback_is_allowed_for_local_tests() {
        let local: SocketAddr = "127.0.0.1:47990".parse().unwrap();
        let uri = PairingUri::new(vec![local], HEX, None).unwrap();
        assert_eq!(
            PairingUri::parse(&uri.to_string()).unwrap().addresses(),
            &[local]
        );
    }
}
