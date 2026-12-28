//! Component version parsing and "latest compatible" resolution.
//!
//! Upstream component versions look like `3.1.1`, `2.3`, `gplasync-3.1`, `25.1.0`. We parse a
//! leading optional label, then a dotted numeric release. Resolution picks the highest version of
//! a kind that satisfies a [`Requirement`], so the manifest can pin a floor/ceiling without naming
//! an exact build.

use crate::manifest::{ComponentEntry, ComponentKind, ComponentManifest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub label: Option<String>,
    pub release: Vec<u64>,
}

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        // Split an optional `label-` prefix from the numeric tail.
        let numeric_start = s.rfind(|c: char| !(c.is_ascii_digit() || c == '.'));
        let (label, digits) = match numeric_start {
            Some(i) => {
                // keep only a trailing dotted-number run; the separator char is dropped.
                let tail = &s[i + 1..];
                let label = s[..i].trim_end_matches(['-', '_', ' ']);
                (
                    if label.is_empty() {
                        None
                    } else {
                        Some(label.to_string())
                    },
                    tail,
                )
            }
            None => (None, s),
        };
        if digits.is_empty() {
            return None;
        }
        let mut release = Vec::new();
        for part in digits.split('.') {
            if part.is_empty() {
                return None;
            }
            release.push(part.parse::<u64>().ok()?);
        }
        Some(Version { label, release })
    }

    fn cmp_release(&self, other: &Version) -> std::cmp::Ordering {
        let n = self.release.len().max(other.release.len());
        for i in 0..n {
            let a = self.release.get(i).copied().unwrap_or(0);
            let b = other.release.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                std::cmp::Ordering::Equal => {}
                non_eq => return non_eq,
            }
        }
        std::cmp::Ordering::Equal
    }
}

/// Inclusive floor, exclusive ceiling; `None` means unbounded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Requirement {
    pub min_inclusive: Option<Version>,
    pub max_exclusive: Option<Version>,
}

impl Requirement {
    pub fn matches(&self, v: &Version) -> bool {
        if let Some(min) = &self.min_inclusive
            && v.cmp_release(min) == std::cmp::Ordering::Less
        {
            return false;
        }
        if let Some(max) = &self.max_exclusive
            && v.cmp_release(max) != std::cmp::Ordering::Less
        {
            return false;
        }
        true
    }
}

/// Highest-version entry of `kind` whose version parses and satisfies `req`.
pub fn resolve_latest<'a>(
    manifest: &'a ComponentManifest,
    kind: ComponentKind,
    req: &Requirement,
) -> Option<&'a ComponentEntry> {
    let mut best: Option<(&ComponentEntry, Version)> = None;
    for e in manifest.find(kind) {
        let Some(v) = Version::parse(&e.version) else {
            continue;
        };
        if !req.matches(&v) {
            continue;
        }
        let better = match &best {
            None => true,
            Some((_, bv)) => v.cmp_release(bv) == std::cmp::Ordering::Greater,
        };
        if better {
            best = Some((e, v));
        }
    }
    best.map(|(e, _)| e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{SUPPORTED_SCHEMA, Sha256Digest};

    const HEX: &str = "d3240c1531531615b0dd06b6ad56e92db9015a8641eb18c3a613835ae45992e7";

    #[test]
    fn parses_labels_and_dotted_releases() {
        assert_eq!(
            Version::parse("3.1.1"),
            Some(Version {
                label: None,
                release: vec![3, 1, 1]
            })
        );
        assert_eq!(
            Version::parse("gplasync-3.1"),
            Some(Version {
                label: Some("gplasync".into()),
                release: vec![3, 1]
            })
        );
        assert!(Version::parse("").is_none());
        assert!(Version::parse("nightly").is_none());
    }

    #[test]
    fn ordering_pads_missing_components_with_zero() {
        let a = Version::parse("3.1").unwrap();
        let b = Version::parse("3.1.1").unwrap();
        assert_eq!(a.cmp_release(&b), std::cmp::Ordering::Less);
        assert_eq!(a.cmp_release(&a.clone()), std::cmp::Ordering::Equal);
    }

    fn dxvk(version: &str) -> ComponentEntry {
        ComponentEntry {
            id: format!("dxvk-{version}"),
            kind: ComponentKind::Dxvk,
            version: version.into(),
            url: "https://example.invalid/x.tar.zst".into(),
            size: 1,
            sha256: Sha256Digest::from_hex(HEX).unwrap(),
        }
    }

    #[test]
    fn resolve_latest_respects_floor_and_ceiling() {
        let m = ComponentManifest {
            schema_version: SUPPORTED_SCHEMA,
            entries: vec![
                dxvk("2.3"),
                dxvk("3.1.1"),
                dxvk("gplasync-3.1"),
                dxvk("4.0"),
            ],
        };
        let req = Requirement {
            min_inclusive: Version::parse("3.0"),
            max_exclusive: Version::parse("4.0"),
        };
        let got = resolve_latest(&m, ComponentKind::Dxvk, &req).expect("match");
        assert_eq!(got.version, "3.1.1");

        let unbounded = Requirement::default();
        assert_eq!(
            resolve_latest(&m, ComponentKind::Dxvk, &unbounded).map(|e| e.version.as_str()),
            Some("4.0")
        );
    }
}
