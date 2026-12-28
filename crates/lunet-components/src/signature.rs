//! Catalog signature policy.
//!
//! The catalog JSON may be accompanied by a detached Ed25519 signature (lowercase hex) over
//! [`signed_message`]. Trusted public keys (64 lowercase hex characters each) come from
//! configuration, never from the catalog. When at least one key is configured, a catalog is
//! accepted only if its signature verifies against one of them; without configured keys the
//! signature is not enforced (sha256 per payload still applies) and [`Verdict::Unsigned`] says
//! so, so the UI can show it.
//!
//! [`check_ed25519`] applies the policy with the real Ed25519 check ([`ed25519_verify`],
//! `ed25519-dalek`, strict verification: small-order keys and non-canonical signatures are
//! rejected). [`check`] keeps the arithmetic injectable for tests of the policy alone.

use ed25519_dalek::{Signature, VerifyingKey};

/// The Ed25519 implementation in use (for callers' tests that need to sign a catalog).
#[doc(hidden)]
pub use ed25519_dalek;

use crate::error::{ComponentError, Result};

/// Domain separation prefix of the signed bytes.
pub const SIGNING_CONTEXT: &[u8] = b"lunet-catalog-v1\0";

/// Ed25519 check: `(public key hex, message, signature hex) -> verified`.
pub type Verifier<'a> = &'a dyn Fn(&str, &[u8], &str) -> bool;

/// Outcome of an accepted catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No trusted key configured; the signature was not checked.
    Unsigned,
    /// Verified with the trusted key at this index.
    Verified(usize),
}

/// Bytes the signature covers: context + exact catalog text.
pub fn signed_message(catalog_json: &str) -> Vec<u8> {
    let mut message = SIGNING_CONTEXT.to_vec();
    message.extend_from_slice(catalog_json.as_bytes());
    message
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Parse the trusted-keys configuration: a JSON array of hex public keys.
pub fn parse_trusted_keys(json: &str) -> Result<Vec<String>> {
    let keys: Vec<String> = serde_json::from_str(json).map_err(|e| ComponentError::Signature(format!("公钥配置无效：{e}")))?;
    if let Some(bad) = keys.iter().find(|k| !is_hex(k, 64)) {
        return Err(ComponentError::Signature(format!("公钥不是 64 位小写十六进制：{bad:?}")));
    }
    Ok(keys)
}

/// Apply the policy above to `catalog_json`.
pub fn check(catalog_json: &str, signature: Option<&str>, trusted: &[String], verify: Verifier<'_>) -> Result<Verdict> {
    if trusted.is_empty() {
        return Ok(Verdict::Unsigned);
    }
    let signature = signature.map(str::trim).ok_or_else(|| ComponentError::Signature("已配置公钥，但清单没有签名".into()))?;
    if !is_hex(signature, 128) {
        return Err(ComponentError::Signature("签名不是 128 位小写十六进制".into()));
    }
    let message = signed_message(catalog_json);
    trusted
        .iter()
        .position(|key| verify(key, &message, signature))
        .map(Verdict::Verified)
        .ok_or_else(|| ComponentError::Signature("签名与任何受信公钥都不匹配".into()))
}

/// Decode lowercase hex of exactly `N` bytes.
fn hex_array<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if !is_hex(hex, N * 2) {
        return None;
    }
    let mut out = [0u8; N];
    let digit = |c: u8| if c.is_ascii_digit() { c - b'0' } else { c - b'a' + 10 };
    let bytes = hex.as_bytes();
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = (digit(bytes[2 * i]) << 4) | digit(bytes[2 * i + 1]);
    }
    Some(out)
}

/// Strict Ed25519 verification of `message` with a hex public key and a hex signature.
/// Malformed hex, an invalid key point or a bad signature all yield `false`.
pub fn ed25519_verify(public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool {
    let (Some(key), Some(signature)) = (hex_array::<32>(public_key_hex), hex_array::<64>(signature_hex)) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&key) else {
        return false;
    };
    key.verify_strict(message, &Signature::from_bytes(&signature)).is_ok()
}

/// [`check`] with the real Ed25519 verifier.
pub fn check_ed25519(catalog_json: &str, signature: Option<&str>, trusted: &[String]) -> Result<Verdict> {
    check(catalog_json, signature, trusted, &ed25519_verify)
}
