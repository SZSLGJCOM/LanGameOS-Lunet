use super::*;

/// Resolves one complete, ROM-only set from the caller's immutable ZIP reader.
/// Uses the same member verification and storage-independent identity as the
/// file-backed resolver; it never opens an archive path or searches a folder.
pub fn resolve_single_archive_for_binding<R, F>(
    reader: R,
    archive_bytes: u64,
    binding: &ArcadeSetBinding,
    manifest: &ArcadeSetManifest,
    mut should_cancel: F,
) -> Result<ResolvedArcadeSet, String>
where
    R: Read + Seek,
    F: FnMut(&str, VerificationProgress) -> bool,
{
    manifest.validate()?;
    manifest.require_binding(binding)?;
    if manifest.archives.len() != 1 || !manifest.disks.is_empty() {
        return Err(
            "A single Arcade ZIP requires exactly one archive and no disk dependencies".to_owned(),
        );
    }
    let spec = &manifest.archives[0];
    let mut archive = OpenSetArchive::from_reader(
        reader,
        archive_bytes,
        Path::new(&spec.file_name),
        &spec.archive_id,
        &mut should_cancel,
    )?;
    let mut roms = Vec::with_capacity(manifest.roms.len());
    for requirement in &manifest.roms {
        let mut failures = Vec::new();
        let mut resolved = None;
        for source in &requirement.sources {
            if source.archive_id != spec.archive_id {
                return Err("Single ZIP manifest references another archive".to_owned());
            }
            match archive.read_member(
                &source.member_path,
                requirement.size,
                requirement.expected_sha1.as_deref(),
                requirement.expected_sha256.as_deref(),
                &requirement.id,
                &mut should_cancel,
            ) {
                Ok(Some(member)) => {
                    resolved = Some(ResolvedRom {
                        id: requirement.id.clone(),
                        bytes: member.bytes,
                        sha256: member.sha256,
                        crc32: member.crc32,
                        source_archive_id: source.archive_id.clone(),
                        source_member_path: source.member_path.clone(),
                    });
                    break;
                }
                Ok(None) => failures.push(format!("{} is missing", source.member_path)),
                Err(ArchiveMemberReadError::Cancelled) => {
                    return Err(resolution_cancelled(&requirement.id));
                }
                Err(ArchiveMemberReadError::Failed(error)) => failures.push(error),
            }
        }
        roms.push(resolved.ok_or_else(|| {
            format!(
                "Arcade ROM {} could not be resolved: {}",
                requirement.id,
                failures.join("; ")
            )
        })?);
    }
    if cancellation_requested(
        &mut should_cancel,
        &manifest.selected_set_id,
        physical_file_progress(0, 0),
    ) {
        return Err(resolution_cancelled(&manifest.selected_set_id));
    }
    let result = ResolvedArcadeSet {
        selected_set_id: manifest.selected_set_id.clone(),
        board_id: manifest.board_id.clone(),
        content_identity_sha256: resolved_content_identity(manifest, &roms),
        roms,
        disks: Vec::new(),
    };
    require_resolved_set_binding(&result, binding)?;
    Ok(result)
}
