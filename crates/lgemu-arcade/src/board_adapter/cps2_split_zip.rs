//! CPS-2 split / parent-clone ZIP completion for the arcade product facade.
//!
//! CPS-2 physical profiles already describe program-only clones that share
//! graphics, audio and QSound members with a parent set. The product parse
//! path historically admitted only the selected ZIP. This module unions a
//! sibling parent ZIP (clone members win on a case-insensitive basename)
//! before the existing single-archive binder runs. It does not change any
//! save-state layout.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use zip::ZipArchive;
use zip::ZipWriter;
use zip::write::SimpleFileOptions as FileOptions;

/// Parent ZIP stem for a program-only CPS-2 clone already described by
/// `lgemu_cps2` physical profiles. Parent stems themselves return `None`.
pub(crate) fn cps2_parent_zip_stem(layout_id: &str) -> Option<&'static str> {
    match layout_id {
        "1944j" | "1944u" => Some("1944"),
        "armwaru" => Some("armwar"),
        "avspj" | "avspu" => Some("avsp"),
        "batcira" | "batcirj" => Some("batcir"),
        "ddtodj" | "ddtodu" => Some("ddtod"),
        "dimahoou" => Some("dimahoo"),
        "dstlka" | "dstlku" => Some("dstlk"),
        "ecofghtru" => Some("ecofghtr"),
        "gigawingh" => Some("gigawing"),
        "hsf2a" => Some("hsf2"),
        "mmatrixj" => Some("mmatrix"),
        "mshvsfa" | "mshvsfu" => Some("mshvsf"),
        "mvscu" => Some("mvsc"),
        "pfghtj" | "sgemfa" => Some("sgemf"),
        "progeara" | "progearj" => Some("progear"),
        "ringdesta" | "ringdesth" => Some("ringdest"),
        "sfa3u" => Some("sfa3"),
        "ssf2ta" | "ssf2tu" => Some("ssf2t"),
        "vsava" | "vsavu" => Some("vsav"),
        "xmcotau" => Some("xmcota"),
        "xmvsfa" => Some("xmvsf"),
        _ => None,
    }
}

/// If `layout_id` is a known clone and `{parent}.zip` sits beside the selected
/// archive, merge the two ZIPs. Otherwise the selected bytes are returned
/// unchanged.
pub(crate) fn complete_cps2_split_zip(
    layout_id: &str,
    archive_identity: &Path,
    clone_bytes: &[u8],
) -> Result<Vec<u8>, String> {
    let Some(parent_stem) = cps2_parent_zip_stem(layout_id) else {
        return Ok(clone_bytes.to_vec());
    };
    let Some(parent_dir) = archive_identity.parent() else {
        return Ok(clone_bytes.to_vec());
    };
    let parent_path = parent_dir.join(format!("{parent_stem}.zip"));
    if !parent_path.is_file() {
        return Ok(clone_bytes.to_vec());
    }
    let parent_bytes = std::fs::read(&parent_path).map_err(|error| {
        format!(
            "CPS-2 parent archive '{}' could not be read: {error}",
            parent_path.display()
        )
    })?;
    merge_cps2_split_zip_archives(clone_bytes, &parent_bytes)
}

/// Unions `parent_bytes` with `clone_bytes`. Equal basenames (ASCII
/// case-insensitive) keep the clone payload, matching split-set layout.
pub(crate) fn merge_cps2_split_zip_archives(
    clone_bytes: &[u8],
    parent_bytes: &[u8],
) -> Result<Vec<u8>, String> {
    let mut members = zip_payload_members(parent_bytes, "parent")?;
    let clone_members = zip_payload_members(clone_bytes, "clone")?;
    members.extend(clone_members);
    write_stored_zip(members)
}

fn zip_payload_members(
    bytes: &[u8],
    role: &str,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|error| {
        format!("CPS-2 {role} archive is not a readable ZIP: {error}")
    })?;
    let mut members = BTreeMap::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).map_err(|error| {
            format!("CPS-2 {role} archive entry {index} could not be opened: {error}")
        })?;
        let raw_name = file.name().replace('\\', "/");
        if raw_name.ends_with('/') {
            continue;
        }
        let basename = raw_name
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| format!("CPS-2 {role} archive entry {index} has no basename"))?
            .to_ascii_lowercase();
        let mut payload = Vec::new();
        file.read_to_end(&mut payload).map_err(|error| {
            format!("CPS-2 {role} archive entry '{basename}' could not be read: {error}")
        })?;
        members.insert(basename, payload);
    }
    Ok(members)
}

fn write_stored_zip(members: BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, String> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, payload) in members {
        let options = FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file(&name, options).map_err(|error| {
            format!("CPS-2 merged archive could not start member '{name}': {error}")
        })?;
        writer.write_all(&payload).map_err(|error| {
            format!("CPS-2 merged archive could not write member '{name}': {error}")
        })?;
    }
    let cursor = writer
        .finish()
        .map_err(|error| format!("CPS-2 merged archive could not be finished: {error}"))?;
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn archive_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut members = BTreeMap::new();
        for (name, payload) in entries {
            members.insert((*name).to_ascii_lowercase(), payload.to_vec());
        }
        write_stored_zip(members).expect("synthetic ZIP")
    }

    fn member(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
        zip_payload_members(bytes, "test")
            .expect("readable ZIP")
            .remove(&name.to_ascii_lowercase())
    }

    #[test]
    fn cps2_parent_zip_stem_maps_program_only_clones() {
        assert_eq!(cps2_parent_zip_stem("sgemfa"), Some("sgemf"));
        assert_eq!(cps2_parent_zip_stem("pfghtj"), Some("sgemf"));
        assert_eq!(cps2_parent_zip_stem("1944j"), Some("1944"));
        assert_eq!(cps2_parent_zip_stem("1944u"), Some("1944"));
        assert_eq!(cps2_parent_zip_stem("ssf2tu"), Some("ssf2t"));
        assert_eq!(cps2_parent_zip_stem("progeara"), Some("progear"));
        assert_eq!(cps2_parent_zip_stem("progearj"), Some("progear"));
        assert_eq!(cps2_parent_zip_stem("sgemf"), None);
        assert_eq!(cps2_parent_zip_stem("ssf2"), None);
        assert_eq!(cps2_parent_zip_stem("progear"), None);
        assert_eq!(cps2_parent_zip_stem("unknown"), None);
    }

    #[test]
    fn cps2_split_zip_merge_fills_missing_clone_members_from_parent() {
        let clone = archive_bytes(&[("sgemfa.key", b"0123456789abcdefghij"), ("pcfa.03", b"CLONE")]);
        let parent = archive_bytes(&[("pcf.13m", b"SHARED-GFX"), ("pcf.01", b"SHARED-AUD")]);

        assert_eq!(member(&clone, "pcf.13m"), None, "old clone-only ZIP lacks parent graphics");

        let merged = merge_cps2_split_zip_archives(&clone, &parent).expect("merge");
        assert_eq!(member(&merged, "sgemfa.key").as_deref(), Some(&b"0123456789abcdefghij"[..]));
        assert_eq!(member(&merged, "pcfa.03").as_deref(), Some(&b"CLONE"[..]));
        assert_eq!(member(&merged, "pcf.13m").as_deref(), Some(&b"SHARED-GFX"[..]));
        assert_eq!(member(&merged, "pcf.01").as_deref(), Some(&b"SHARED-AUD"[..]));
    }

    #[test]
    fn cps2_split_zip_merge_lets_clone_members_override_parent() {
        let clone = archive_bytes(&[("pcf.04", b"CLONE-LANE")]);
        let parent = archive_bytes(&[("pcf.04", b"PARENT-LANE"), ("pcf.05", b"PARENT-ONLY")]);
        let merged = merge_cps2_split_zip_archives(&clone, &parent).expect("merge");
        assert_eq!(member(&merged, "pcf.04").as_deref(), Some(&b"CLONE-LANE"[..]));
        assert_eq!(member(&merged, "pcf.05").as_deref(), Some(&b"PARENT-ONLY"[..]));
    }

    #[test]
    fn complete_cps2_split_zip_reads_a_sibling_parent_archive() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "cps2-split-zip-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let clone_path = dir.join("sgemfa.zip");
        let parent_path = dir.join("sgemf.zip");
        let clone = archive_bytes(&[("sgemfa.key", b"0123456789abcdefghij"), ("pcfa.03", b"CLONE")]);
        let parent = archive_bytes(&[("pcf.13m", b"SHARED-GFX")]);
        fs::write(&clone_path, &clone).expect("write clone");
        fs::write(&parent_path, &parent).expect("write parent");

        let without_parent = complete_cps2_split_zip("sgemfa", &dir.join("missing-parent/sgemfa.zip"), &clone)
            .expect("clone-only path");
        assert_eq!(member(&without_parent, "pcf.13m"), None);

        let completed = complete_cps2_split_zip("sgemfa", &clone_path, &clone).expect("sibling parent");
        assert_eq!(member(&completed, "pcfa.03").as_deref(), Some(&b"CLONE"[..]));
        assert_eq!(member(&completed, "pcf.13m").as_deref(), Some(&b"SHARED-GFX"[..]));

        let _ = fs::remove_dir_all(&dir);
    }
}
