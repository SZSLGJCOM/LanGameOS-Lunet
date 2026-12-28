//! Component manifest: every downloadable piece (rootfs, FEX, Proton, DXVK, VKD3D, Turnip)
//! is pinned by size and SHA-256 before it is unpacked.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    BaseRuntime,
    Fex,
    Proton,
    Dxvk,
    Vkd3dProton,
    VulkanDriver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sha256Digest(pub [u8; 32]);

impl std::fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Sha256Digest {
    pub fn from_hex(hex: &str) -> Result<Self, ManifestError> {
        let bytes = hex.as_bytes();
        if bytes.len() != 64 {
            return Err(ManifestError::BadDigest);
        }
        let mut out = [0u8; 32];
        for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
            let hi = hex_value(pair[0]).ok_or(ManifestError::BadDigest)?;
            let lo = hex_value(pair[1]).ok_or(ManifestError::BadDigest)?;
            out[i] = (hi << 4) | lo;
        }
        Ok(Self(out))
    }
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentEntry {
    pub id: String,
    pub kind: ComponentKind,
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentManifest {
    pub schema_version: u32,
    pub entries: Vec<ComponentEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    UnsupportedSchema(u32),
    DuplicateId(String),
    InsecureUrl(String),
    EmptySize(String),
    BadDigest,
    MissingBaseRuntime,
    SizeMismatch {
        id: String,
        expected: u64,
        actual: u64,
    },
    DigestMismatch {
        id: String,
    },
}

pub const SUPPORTED_SCHEMA: u32 = 1;

impl ComponentManifest {
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version != SUPPORTED_SCHEMA {
            return Err(ManifestError::UnsupportedSchema(self.schema_version));
        }
        let mut seen = std::collections::HashSet::new();
        for e in &self.entries {
            if !seen.insert(e.id.as_str()) {
                return Err(ManifestError::DuplicateId(e.id.clone()));
            }
            if !e.url.starts_with("https://") {
                return Err(ManifestError::InsecureUrl(e.id.clone()));
            }
            if e.size == 0 {
                return Err(ManifestError::EmptySize(e.id.clone()));
            }
        }
        if !self
            .entries
            .iter()
            .any(|e| e.kind == ComponentKind::BaseRuntime)
        {
            return Err(ManifestError::MissingBaseRuntime);
        }
        Ok(())
    }

    pub fn find(&self, kind: ComponentKind) -> impl Iterator<Item = &ComponentEntry> {
        self.entries.iter().filter(move |e| e.kind == kind)
    }
}

/// Hashing is done by the platform layer (streaming); this only compares results.
pub trait DownloadVerifier {
    fn verify(
        &self,
        entry: &ComponentEntry,
        actual_size: u64,
        actual: &Sha256Digest,
    ) -> Result<(), ManifestError> {
        if actual_size != entry.size {
            return Err(ManifestError::SizeMismatch {
                id: entry.id.clone(),
                expected: entry.size,
                actual: actual_size,
            });
        }
        if actual != &entry.sha256 {
            return Err(ManifestError::DigestMismatch {
                id: entry.id.clone(),
            });
        }
        Ok(())
    }
}

/// Default verifier with the pinned-size-then-digest policy.
pub struct PinnedVerifier;
impl DownloadVerifier for PinnedVerifier {}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "d3240c1531531615b0dd06b6ad56e92db9015a8641eb18c3a613835ae45992e7";

    fn entry(id: &str, kind: ComponentKind) -> ComponentEntry {
        ComponentEntry {
            id: id.into(),
            kind,
            version: "1".into(),
            url: format!("https://example.invalid/{id}.tar.zst"),
            size: 10,
            sha256: Sha256Digest::from_hex(HEX).expect("valid hex"),
        }
    }

    fn manifest(entries: Vec<ComponentEntry>) -> ComponentManifest {
        ComponentManifest {
            schema_version: SUPPORTED_SCHEMA,
            entries,
        }
    }

    #[test]
    fn digest_parsing_rejects_bad_input() {
        let digest = Sha256Digest::from_hex(HEX).unwrap();
        assert_eq!(digest.0[0], 0xd3);
        assert_eq!(digest.to_string(), HEX.to_ascii_lowercase());
        assert_eq!(Sha256Digest::from_hex("abc"), Err(ManifestError::BadDigest));
        assert_eq!(
            Sha256Digest::from_hex(&"zz".repeat(32)),
            Err(ManifestError::BadDigest)
        );
    }

    #[test]
    fn validation_rules() {
        assert_eq!(
            manifest(vec![entry("base", ComponentKind::BaseRuntime)]).validate(),
            Ok(())
        );
        assert_eq!(
            manifest(vec![entry("fex", ComponentKind::Fex)]).validate(),
            Err(ManifestError::MissingBaseRuntime)
        );
        let dup = manifest(vec![
            entry("a", ComponentKind::BaseRuntime),
            entry("a", ComponentKind::Fex),
        ]);
        assert_eq!(dup.validate(), Err(ManifestError::DuplicateId("a".into())));
        let mut http = entry("base", ComponentKind::BaseRuntime);
        http.url = "http://x".into();
        assert_eq!(
            manifest(vec![http]).validate(),
            Err(ManifestError::InsecureUrl("base".into()))
        );
        let mut wrong = manifest(vec![entry("base", ComponentKind::BaseRuntime)]);
        wrong.schema_version = 2;
        assert_eq!(wrong.validate(), Err(ManifestError::UnsupportedSchema(2)));
    }

    #[test]
    fn verifier_checks_size_then_digest() {
        let e = entry("base", ComponentKind::BaseRuntime);
        let good = e.sha256;
        assert_eq!(PinnedVerifier.verify(&e, 10, &good), Ok(()));
        assert!(matches!(
            PinnedVerifier.verify(&e, 9, &good),
            Err(ManifestError::SizeMismatch { .. })
        ));
        let bad = Sha256Digest([0; 32]);
        assert_eq!(
            PinnedVerifier.verify(&e, 10, &bad),
            Err(ManifestError::DigestMismatch { id: "base".into() })
        );
    }
}
