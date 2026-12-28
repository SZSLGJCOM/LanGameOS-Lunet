//! Explicit, non-launchable CPS-3 research media binding.
//!
//! This boundary accepts only an already resolved Arcade set and a caller-supplied
//! explicit manifest. It never discovers archives, opens paths, decodes CHD media,
//! prepares opcodes, or creates a CPU board. A resolved set with any disk media is
//! rejected before ROM binding, so CHD media is never silently omitted. The result
//! intentionally keeps installed bytes private so successful media binding cannot
//! be mistaken for an executable or product-ready CPS-3 session.

use std::{fmt, num::NonZeroU32};

use arcade_set_media::ResolvedArcadeSet;

use crate::{
    Cps3InstallMode, Cps3InstalledMedia, Cps3InstalledMediaError, Cps3InstalledMediaManifest,
};

/// The fixed research identity accepted by an explicit research manifest.
///
/// This is deliberately not a product board identifier: CPS-3 has no
/// registered product board or launch route. A separate source-owned research
/// profile may declare one exact local media layout without changing that fact.
pub const CPS3_RESEARCH_BOARD_ID: &str = "capcom_cps3";

/// A caller-supplied, explicit media selection for one CPS-3 research board revision.
///
/// The revision is non-zero so a caller cannot accidentally use an omitted or
/// default board profile. `selected_set_id` is an opaque, stable manifest
/// identity; it is never inferred from an archive name or member path.
/// Construction proves only the shape of this research declaration. It does
/// not authenticate provenance, register a CPS-3 set, or authorize a launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps3ExplicitResearchManifest {
    selected_set_id: String,
    board_revision: NonZeroU32,
    installed_media: Cps3InstalledMediaManifest,
}

impl Cps3ExplicitResearchManifest {
    /// Creates a structural research declaration from caller-supplied facts.
    ///
    /// The caller remains responsible for obtaining any future provenance or
    /// source approval. This constructor intentionally does not register a
    /// CPS-3 set or create a product admission route.
    pub fn from_explicit_parts(
        selected_set_id: impl Into<String>,
        board_revision: NonZeroU32,
        installed_media: Cps3InstalledMediaManifest,
    ) -> Result<Self, Cps3ExplicitResearchManifestError> {
        let selected_set_id = selected_set_id.into();
        validate_selected_set_id(&selected_set_id)?;

        Ok(Self {
            selected_set_id,
            board_revision,
            installed_media,
        })
    }

    pub const fn board_id(&self) -> &'static str {
        CPS3_RESEARCH_BOARD_ID
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn board_revision(&self) -> NonZeroU32 {
        self.board_revision
    }

    pub fn installed_media(&self) -> &Cps3InstalledMediaManifest {
        &self.installed_media
    }

    /// Structurally binds this declaration to a caller-supplied resolved Arcade set.
    ///
    /// Both board and set identity must match before disk-free status and the
    /// existing exact boot-flash/SIMM member and lane binder run. This checks no
    /// provenance, set registration, physical archive identity, or product
    /// admission. A successful result has no conversion to program views or a CPU
    /// board.
    pub fn bind(
        &self,
        resolved_set: ResolvedArcadeSet,
    ) -> Result<Cps3ResearchMediaBinding, Cps3ResearchMediaBindingError> {
        if resolved_set.board_id != CPS3_RESEARCH_BOARD_ID {
            return Err(Cps3ResearchMediaBindingError::BoardIdMismatch {
                expected: CPS3_RESEARCH_BOARD_ID,
                actual: resolved_set.board_id,
            });
        }
        if resolved_set.selected_set_id != self.selected_set_id {
            return Err(Cps3ResearchMediaBindingError::SelectedSetIdMismatch {
                expected: self.selected_set_id.clone(),
                actual: resolved_set.selected_set_id,
            });
        }
        reject_disk_media(resolved_set.disks.len())?;

        let content_identity_sha256 = resolved_set.content_identity_sha256;
        let installed_media =
            Cps3InstalledMedia::from_resolved_set(resolved_set, &self.installed_media)
                .map_err(Cps3ResearchMediaBindingError::InstalledMedia)?;

        Ok(Cps3ResearchMediaBinding {
            selected_set_id: self.selected_set_id.clone(),
            board_revision: self.board_revision,
            content_identity_sha256,
            installed_media,
        })
    }
}

/// A successful structural research-only media binding.
///
/// Success proves only exact declaration-to-resolved-ROM matching; it does not
/// establish provenance, set registration, or executable status. Installed media
/// remains private. The type exposes identity facts only and cannot be converted
/// into [`crate::Cps3ProgramViews`] or [`crate::Cps3MainCpuBoard`].
pub struct Cps3ResearchMediaBinding {
    selected_set_id: String,
    board_revision: NonZeroU32,
    content_identity_sha256: [u8; 32],
    installed_media: Cps3InstalledMedia,
}

impl Cps3ResearchMediaBinding {
    pub const fn board_id(&self) -> &'static str {
        CPS3_RESEARCH_BOARD_ID
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn board_revision(&self) -> NonZeroU32 {
        self.board_revision
    }

    pub const fn content_identity_sha256(&self) -> &[u8; 32] {
        &self.content_identity_sha256
    }

    pub const fn install_mode(&self) -> Cps3InstallMode {
        self.installed_media.mode()
    }

    pub fn simm_lane_count(&self) -> usize {
        self.installed_media.simm_lanes().len()
    }
}

impl fmt::Debug for Cps3ResearchMediaBinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3ResearchMediaBinding")
            .field("board_id", &CPS3_RESEARCH_BOARD_ID)
            .field("selected_set_id", &self.selected_set_id)
            .field("board_revision", &self.board_revision)
            .field("content_identity_sha256", &"retained")
            .field("install_mode", &self.install_mode())
            .field("simm_lane_count", &self.simm_lane_count())
            .finish()
    }
}

/// A malformed explicit CPS-3 research declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3ExplicitResearchManifestError {
    InvalidSelectedSetId { selected_set_id: String },
}

impl fmt::Display for Cps3ExplicitResearchManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSelectedSetId { selected_set_id } => write!(
                formatter,
                "CPS-3 explicit research selected-set identity is invalid: {selected_set_id}"
            ),
        }
    }
}

impl std::error::Error for Cps3ExplicitResearchManifestError {}

/// A failed structural binding between an explicit CPS-3 research declaration and media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3ResearchMediaBindingError {
    BoardIdMismatch {
        expected: &'static str,
        actual: String,
    },
    SelectedSetIdMismatch {
        expected: String,
        actual: String,
    },
    DiskMediaRejected {
        disk_count: usize,
    },
    InstalledMedia(Cps3InstalledMediaError),
}

impl fmt::Display for Cps3ResearchMediaBindingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BoardIdMismatch { expected, actual } => write!(
                formatter,
                "CPS-3 explicit research manifest requires board {expected}, but resolved media declares {actual}"
            ),
            Self::SelectedSetIdMismatch { expected, actual } => write!(
                formatter,
                "CPS-3 explicit research manifest requires selected set {expected}, but resolved media declares {actual}"
            ),
            Self::DiskMediaRejected { disk_count } => write!(
                formatter,
                "CPS-3 explicit research binding rejects {disk_count} disk media item(s); this boundary has no CHD declaration or decoder"
            ),
            Self::InstalledMedia(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Cps3ResearchMediaBindingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InstalledMedia(error) => Some(error),
            Self::BoardIdMismatch { .. }
            | Self::SelectedSetIdMismatch { .. }
            | Self::DiskMediaRejected { .. } => None,
        }
    }
}

fn validate_selected_set_id(
    selected_set_id: &str,
) -> Result<(), Cps3ExplicitResearchManifestError> {
    if selected_set_id.is_empty()
        || selected_set_id.len() > 48
        || !selected_set_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(Cps3ExplicitResearchManifestError::InvalidSelectedSetId {
            selected_set_id: selected_set_id.to_owned(),
        });
    }
    Ok(())
}

/// Enforces the preinstalled-media-only boundary before any ROM binding.
///
/// `ResolvedArcadeSet` owns verified disk handles, but this research manifest
/// has no disk declaration or CHD consumer. Rejecting by count avoids exposing
/// disk paths or identities while ensuring none can be silently discarded.
fn reject_disk_media(disk_count: usize) -> Result<(), Cps3ResearchMediaBindingError> {
    if disk_count == 0 {
        return Ok(());
    }

    Err(Cps3ResearchMediaBindingError::DiskMediaRejected { disk_count })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};

    use super::{
        CPS3_RESEARCH_BOARD_ID, Cps3ExplicitResearchManifest, Cps3ExplicitResearchManifestError,
        Cps3ResearchMediaBindingError, reject_disk_media,
    };
    use crate::{
        Cps3ArchiveMember, Cps3InstallMode, Cps3InstalledMediaError, Cps3InstalledMediaManifest,
        Cps3SimmLaneMember, Cps3SimmLocation,
    };

    fn member(member_path: &str) -> Cps3ArchiveMember {
        Cps3ArchiveMember::new("selected", member_path)
            .expect("synthetic member path is explicit and safe")
    }

    fn lane(slot: u8, lane: u8, member_path: &str) -> Cps3SimmLaneMember {
        Cps3SimmLaneMember::new(
            Cps3SimmLocation::new(slot, lane).expect("synthetic SIMM location is valid"),
            member(member_path),
        )
    }

    fn manifest(
        selected_set_id: &str,
        lanes: Vec<Cps3SimmLaneMember>,
    ) -> Cps3ExplicitResearchManifest {
        Cps3ExplicitResearchManifest::from_explicit_parts(
            selected_set_id,
            NonZeroU32::new(7).expect("research board revision is non-zero"),
            Cps3InstalledMediaManifest::preinstalled(member("boot/flash.bin"), lanes),
        )
        .expect("synthetic research manifest is valid")
    }

    fn resolved_rom(id: &str, member_path: &str, bytes: &[u8]) -> ResolvedRom {
        ResolvedRom {
            id: id.to_owned(),
            bytes: bytes.to_vec(),
            sha256: "synthetic-sha256".to_owned(),
            crc32: 0,
            source_archive_id: "selected".to_owned(),
            source_member_path: member_path.to_owned(),
        }
    }

    fn resolved_set(
        board_id: &str,
        selected_set_id: &str,
        roms: Vec<ResolvedRom>,
    ) -> ResolvedArcadeSet {
        ResolvedArcadeSet {
            selected_set_id: selected_set_id.to_owned(),
            board_id: board_id.to_owned(),
            roms,
            disks: Vec::new(),
            content_identity_sha256: [0x5a; 32],
        }
    }

    #[test]
    fn manifest_requires_an_explicit_safe_selected_set_id() {
        let error = Cps3ExplicitResearchManifest::from_explicit_parts(
            "sfiii3/guessed",
            NonZeroU32::new(1).expect("non-zero revision"),
            Cps3InstalledMediaManifest::preinstalled(
                member("boot.bin"),
                vec![lane(1, 0, "simm1.0")],
            ),
        )
        .unwrap_err();

        assert_eq!(
            error,
            Cps3ExplicitResearchManifestError::InvalidSelectedSetId {
                selected_set_id: "sfiii3/guessed".to_owned(),
            }
        );
    }

    #[test]
    fn binding_rejects_a_resolved_set_for_another_board() {
        let manifest = manifest("approved_set", vec![lane(1, 0, "simm1.0")]);
        let error = manifest
            .bind(resolved_set("another_board", "approved_set", Vec::new()))
            .unwrap_err();

        assert_eq!(
            error,
            Cps3ResearchMediaBindingError::BoardIdMismatch {
                expected: CPS3_RESEARCH_BOARD_ID,
                actual: "another_board".to_owned(),
            }
        );
    }

    #[test]
    fn binding_rejects_a_resolved_set_for_another_selected_set() {
        let manifest = manifest("approved_set", vec![lane(1, 0, "simm1.0")]);
        let error = manifest
            .bind(resolved_set(
                CPS3_RESEARCH_BOARD_ID,
                "other_set",
                Vec::new(),
            ))
            .unwrap_err();

        assert_eq!(
            error,
            Cps3ResearchMediaBindingError::SelectedSetIdMismatch {
                expected: "approved_set".to_owned(),
                actual: "other_set".to_owned(),
            }
        );
    }

    #[test]
    fn disk_media_boundary_is_failure_closed() {
        assert!(reject_disk_media(0).is_ok());
        assert_eq!(
            reject_disk_media(1),
            Err(Cps3ResearchMediaBindingError::DiskMediaRejected { disk_count: 1 })
        );
    }

    #[test]
    fn binding_rejects_missing_full_member_and_duplicate_lane_assignments() {
        let missing_member_manifest = manifest("approved_set", vec![lane(1, 0, "simm/one.bin")]);
        let missing_member = missing_member_manifest
            .bind(resolved_set(
                CPS3_RESEARCH_BOARD_ID,
                "approved_set",
                vec![
                    resolved_rom("boot", "boot/flash.bin", &[1, 2, 3, 4]),
                    resolved_rom("wrong_path", "other/one.bin", &[5, 6, 7, 8]),
                ],
            ))
            .unwrap_err();
        assert_eq!(
            missing_member,
            Cps3ResearchMediaBindingError::InstalledMedia(
                Cps3InstalledMediaError::MissingSimmMember {
                    location: Cps3SimmLocation::new(1, 0).expect("valid synthetic location"),
                    source: member("simm/one.bin"),
                }
            )
        );

        let duplicate_lane_manifest = manifest(
            "approved_set",
            vec![lane(1, 0, "simm/one.bin"), lane(1, 0, "simm/two.bin")],
        );
        let duplicate_lane = duplicate_lane_manifest
            .bind(resolved_set(
                CPS3_RESEARCH_BOARD_ID,
                "approved_set",
                Vec::new(),
            ))
            .unwrap_err();
        assert_eq!(
            duplicate_lane,
            Cps3ResearchMediaBindingError::InstalledMedia(
                Cps3InstalledMediaError::DuplicateSimmLocation {
                    location: Cps3SimmLocation::new(1, 0).expect("valid synthetic location"),
                }
            )
        );
    }

    #[test]
    fn successful_binding_retains_identity_without_creating_an_execution_surface() {
        let manifest = manifest("approved_set", vec![lane(1, 0, "simm/one.bin")]);
        let binding = manifest
            .bind(resolved_set(
                CPS3_RESEARCH_BOARD_ID,
                "approved_set",
                vec![
                    resolved_rom("boot", "boot/flash.bin", &[1, 2, 3, 4]),
                    resolved_rom("simm1_lane0", "simm/one.bin", &[5, 6, 7, 8]),
                ],
            ))
            .expect("exact synthetic media binds to the explicit manifest");

        assert_eq!(binding.board_id(), CPS3_RESEARCH_BOARD_ID);
        assert_eq!(binding.selected_set_id(), "approved_set");
        assert_eq!(binding.board_revision().get(), 7);
        assert_eq!(binding.content_identity_sha256(), &[0x5a; 32]);
        assert_eq!(binding.install_mode(), Cps3InstallMode::Preinstalled);
        assert_eq!(binding.simm_lane_count(), 1);
        assert!(!format!("{binding:?}").contains("[1, 2, 3, 4]"));
    }
}
