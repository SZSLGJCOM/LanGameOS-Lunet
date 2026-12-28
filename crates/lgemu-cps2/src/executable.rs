//! CPS-2 physical-media to prepared-opcode boundary.
//!
//! Original CPS-2 program bytes remain the data view. Encrypted preparation
//! creates a second, opcode-only view from an explicit 20-byte key; it never
//! infers a key from an archive, selected set, or filename. This research
//! boundary still exposes no product launch route.

use crate::cipher::{
    CPS2_BSD3_FEISTEL_CIPHER_REVISION, Cps2CipherError, Cps2EncryptedOpcodeRange, decrypt_opcodes,
};
use crate::media::{CPS2_KEY_BYTES, Cps2Media};
use crate::profile::Cps2ApprovedSetProfile;
use crate::regions::{Cps2BoardMedia, Cps2ProgramProtection, Cps2RegionManifest, Cps2RegionSizes};
use sha2::{Digest, Sha256};
use std::fmt::{self, Display, Formatter};
use std::sync::Arc;
use zeroize::Zeroizing;

pub const CPS2_EXECUTABLE_MEDIA_CONTRACT_ID: &str = "langameos.cps2.executable-media.v1";
#[cfg(test)]
pub const CPS2_PLAINTEXT_FIXTURE_IMPLEMENTATION_REVISION: &str = "plaintext-fixture-passthrough";

/// Explicit, process-local CPS-2 key material.
///
/// The value is zeroized when dropped and has no byte accessor outside this
/// crate. Callers must provide it independently of `Cps2PhysicalMedia`; media
/// assembly does not retain or derive a reusable key.
pub struct Cps2OpcodeKey(Zeroizing<[u8; CPS2_KEY_BYTES]>);

impl Cps2OpcodeKey {
    pub fn new(bytes: [u8; CPS2_KEY_BYTES]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, Cps2OpcodeKeyError> {
        let actual = bytes.len();
        let key: [u8; CPS2_KEY_BYTES] = bytes
            .try_into()
            .map_err(|_| Cps2OpcodeKeyError::InvalidLength { actual })?;
        Ok(Self::new(key))
    }

    fn as_bytes(&self) -> &[u8; CPS2_KEY_BYTES] {
        &self.0
    }
}

impl fmt::Debug for Cps2OpcodeKey {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str("Cps2OpcodeKey(<redacted>)")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2OpcodeKeyError {
    InvalidLength { actual: usize },
}

impl Display for Cps2OpcodeKeyError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength { actual } => write!(
                formatter,
                "CPS-2 opcode key must be exactly {CPS2_KEY_BYTES} bytes; received {actual}"
            ),
        }
    }
}

impl std::error::Error for Cps2OpcodeKeyError {}

/// Explicit encrypted-opcode preparation input.
///
/// This type deliberately owns the key and does not implement `Debug` or
/// `Display`, preventing accidental logging while preparation is in flight.
pub struct Cps2OpcodePreparation {
    key: Cps2OpcodeKey,
}

impl Cps2OpcodePreparation {
    pub fn with_key(key: Cps2OpcodeKey) -> Self {
        Self { key }
    }

    pub fn from_key_bytes(key: [u8; CPS2_KEY_BYTES]) -> Self {
        Self::with_key(Cps2OpcodeKey::new(key))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2OpcodePreparationError {
    PlaintextProgramRequiresFixtureBoundary,
    ProgramLengthMustBeEven { bytes: usize },
}

impl Display for Cps2OpcodePreparationError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlaintextProgramRequiresFixtureBoundary => formatter.write_str(
                "CPS-2 plaintext program media can cross only the crate-controlled fixture boundary",
            ),
            Self::ProgramLengthMustBeEven { bytes } => write!(
                formatter,
                "CPS-2 encrypted opcode preparation requires an even program length; received {bytes} bytes"
            ),
        }
    }
}

impl std::error::Error for Cps2OpcodePreparationError {}

/// Fully assembled physical board regions admitted by an approved set profile.
///
/// This type intentionally has no accessor for `Cps2BoardMedia`: every
/// execution-capable view must cross the explicit opcode-preparation boundary.
pub struct Cps2PhysicalMedia {
    profile: Cps2ApprovedSetProfile,
    content_identity_sha256: [u8; 32],
    board_media: Cps2BoardMedia,
}

impl Cps2PhysicalMedia {
    pub fn assemble(
        media: &Cps2Media,
        manifest: &Cps2RegionManifest,
        profile: &Cps2ApprovedSetProfile,
    ) -> Result<Self, String> {
        profile.validate_manifest(manifest)?;
        if profile.selected_set_id() != media.selected_set_id() {
            return Err(format!(
                "CPS-2 approved profile selects {}, but candidate media selects {}",
                profile.selected_set_id(),
                media.selected_set_id()
            ));
        }
        let content_identity_sha256 = media.identity().identity_sha256();
        if profile.approved_content_identity_sha256() != content_identity_sha256 {
            return Err(
                "CPS-2 candidate media identity does not match its approved set profile".to_owned(),
            );
        }
        let board_media =
            Cps2BoardMedia::assemble_approved(media, manifest, profile.required_regions())?;
        Ok(Self {
            profile: profile.clone(),
            content_identity_sha256,
            board_media,
        })
    }

    pub fn profile(&self) -> &Cps2ApprovedSetProfile {
        &self.profile
    }

    pub const fn content_identity_sha256(&self) -> [u8; 32] {
        self.content_identity_sha256
    }

    pub fn region_sizes(&self) -> Cps2RegionSizes {
        Cps2RegionSizes {
            main_cpu: self.board_media.main_cpu_data.len(),
            graphics: self.board_media.graphics.len(),
            audio_cpu: self.board_media.audio_cpu.len(),
            qsound_samples: self.board_media.qsound_samples.len(),
        }
    }
}

impl fmt::Debug for Cps2PhysicalMedia {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2PhysicalMedia")
            .field("profile", &self.profile)
            .field("content_identity_sha256", &self.content_identity_sha256)
            .field("region_sizes", &self.region_sizes())
            .finish_non_exhaustive()
    }
}

/// Prepared CPS-2 data/opcode views bound to one physical-media identity.
#[derive(Clone)]
pub struct Cps2ExecutableMedia {
    profile: Cps2ApprovedSetProfile,
    content_identity_sha256: [u8; 32],
    cipher_implementation_revision: String,
    data_sha256: [u8; 32],
    opcode_sha256: [u8; 32],
    encrypted_opcode_range: Cps2EncryptedOpcodeRange,
    execution_identity_sha256: [u8; 32],
    board_media: Cps2BoardMedia,
}

impl Cps2ExecutableMedia {
    /// Prepares an opcode-only view for encrypted CPS-2 physical media.
    ///
    /// The key must be passed explicitly for each preparation. This creates no
    /// product registration, CPU/video/audio runtime, or public launch bridge.
    pub fn prepare(
        physical: Cps2PhysicalMedia,
        preparation: Cps2OpcodePreparation,
    ) -> Result<Self, Cps2OpcodePreparationError> {
        if physical.profile.program_protection() != Cps2ProgramProtection::EncryptedOpcodes {
            return Err(Cps2OpcodePreparationError::PlaintextProgramRequiresFixtureBoundary);
        }
        let result = decrypt_opcodes(
            &physical.board_media.main_cpu_data,
            preparation.key.as_bytes(),
        )
        .map_err(map_cipher_error)?;
        Self::from_opcode_view(
            physical,
            Arc::from(result.opcodes),
            CPS2_BSD3_FEISTEL_CIPHER_REVISION,
            result.encrypted_range,
        )
    }

    #[cfg(test)]
    pub(crate) fn prepare_plaintext_fixture(
        physical: Cps2PhysicalMedia,
    ) -> Result<Self, Cps2OpcodePreparationError> {
        if physical.profile.program_protection() != Cps2ProgramProtection::PlaintextOpcodes {
            return Err(Cps2OpcodePreparationError::PlaintextProgramRequiresFixtureBoundary);
        }
        let opcodes = Arc::clone(&physical.board_media.main_cpu_data);
        Self::from_opcode_view(
            physical,
            opcodes,
            CPS2_PLAINTEXT_FIXTURE_IMPLEMENTATION_REVISION,
            Cps2EncryptedOpcodeRange::new(0, 0),
        )
    }

    fn from_opcode_view(
        physical: Cps2PhysicalMedia,
        opcodes: Arc<[u8]>,
        cipher_implementation_revision: &'static str,
        encrypted_opcode_range: Cps2EncryptedOpcodeRange,
    ) -> Result<Self, Cps2OpcodePreparationError> {
        if opcodes.len() != physical.board_media.main_cpu_data.len() {
            return Err(Cps2OpcodePreparationError::ProgramLengthMustBeEven {
                bytes: physical.board_media.main_cpu_data.len(),
            });
        }
        let data_sha256: [u8; 32] = Sha256::digest(&physical.board_media.main_cpu_data).into();
        let opcode_sha256: [u8; 32] = Sha256::digest(&opcodes).into();
        let execution_identity_sha256 = execution_identity_sha256(
            physical.content_identity_sha256,
            &physical.profile,
            cipher_implementation_revision,
            opcode_sha256,
            physical.board_media.identity_sha256,
        );
        let board_media = Cps2BoardMedia {
            selected_set_id: physical.board_media.selected_set_id.clone(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: Arc::clone(&physical.board_media.main_cpu_data),
            main_cpu_opcodes: Some(opcodes),
            graphics: Arc::clone(&physical.board_media.graphics),
            audio_cpu: Arc::clone(&physical.board_media.audio_cpu),
            qsound_samples: Arc::clone(&physical.board_media.qsound_samples),
            identity_sha256: execution_identity_sha256,
        };
        Ok(Self {
            profile: physical.profile,
            content_identity_sha256: physical.content_identity_sha256,
            cipher_implementation_revision: cipher_implementation_revision.to_owned(),
            data_sha256,
            opcode_sha256,
            encrypted_opcode_range,
            execution_identity_sha256,
            board_media,
        })
    }

    pub fn profile(&self) -> &Cps2ApprovedSetProfile {
        &self.profile
    }

    pub const fn content_identity_sha256(&self) -> [u8; 32] {
        self.content_identity_sha256
    }

    pub fn cipher_implementation_revision(&self) -> &str {
        &self.cipher_implementation_revision
    }

    pub const fn data_sha256(&self) -> [u8; 32] {
        self.data_sha256
    }

    pub const fn opcode_sha256(&self) -> [u8; 32] {
        self.opcode_sha256
    }

    pub const fn encrypted_opcode_range(&self) -> Cps2EncryptedOpcodeRange {
        self.encrypted_opcode_range
    }

    pub const fn execution_identity_sha256(&self) -> [u8; 32] {
        self.execution_identity_sha256
    }

    /// Prepared board view for bounded research probes only.
    ///
    /// This exposes neither the key nor a product launch capability. Callers
    /// remain subject to the incomplete CPU/video/audio research boundary.
    pub fn as_board_media(&self) -> &Cps2BoardMedia {
        &self.board_media
    }

    #[cfg(test)]
    pub(crate) fn into_board_media(self) -> Cps2BoardMedia {
        self.board_media
    }
}

fn map_cipher_error(error: Cps2CipherError) -> Cps2OpcodePreparationError {
    match error {
        Cps2CipherError::OddProgramLength { bytes } => {
            Cps2OpcodePreparationError::ProgramLengthMustBeEven { bytes }
        }
    }
}

impl fmt::Debug for Cps2ExecutableMedia {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2ExecutableMedia")
            .field("profile", &self.profile)
            .field("content_identity_sha256", &self.content_identity_sha256)
            .field(
                "cipher_implementation_revision",
                &self.cipher_implementation_revision,
            )
            .field("data_sha256", &self.data_sha256)
            .field("opcode_sha256", &self.opcode_sha256)
            .field("encrypted_opcode_range", &self.encrypted_opcode_range)
            .field("execution_identity_sha256", &self.execution_identity_sha256)
            .finish_non_exhaustive()
    }
}

fn execution_identity_sha256(
    content_identity_sha256: [u8; 32],
    profile: &Cps2ApprovedSetProfile,
    cipher_implementation_revision: &str,
    opcode_sha256: [u8; 32],
    physical_region_identity_sha256: [u8; 32],
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(CPS2_EXECUTABLE_MEDIA_CONTRACT_ID.as_bytes());
    digest.update([0]);
    digest.update(content_identity_sha256);
    digest.update((profile.profile_id().len() as u64).to_le_bytes());
    digest.update(profile.profile_id().as_bytes());
    digest.update(profile.profile_revision().to_le_bytes());
    digest.update(profile.profile_identity_sha256());
    digest.update((cipher_implementation_revision.len() as u64).to_le_bytes());
    digest.update(cipher_implementation_revision.as_bytes());
    digest.update(opcode_sha256);
    digest.update(physical_region_identity_sha256);
    digest.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CPS2_REGION_CONTRACT_ID, Cps2BoardRevision, Cps2ContentManifest, Cps2ExecutionProbe,
        Cps2InputCapabilities, Cps2LoadTransform, Cps2Media, Cps2Region, Cps2RegionManifest,
        Cps2RequiredRegions, Cps2RomLoad, Cps2RomMember,
    };
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions as FileOptions;

    const PROGRAM_BYTES: usize = 0x400;
    const IRQ2_VECTOR: usize = (24 + 2) * 4;

    #[test]
    fn encrypted_preparation_keeps_data_and_opcode_views_separate() {
        let fixture = fixture(Cps2ProgramProtection::EncryptedOpcodes);

        let executable = Cps2ExecutableMedia::prepare(
            fixture.physical(),
            Cps2OpcodePreparation::from_key_bytes([0; CPS2_KEY_BYTES]),
        )
        .unwrap();

        assert_eq!(
            executable.cipher_implementation_revision(),
            CPS2_BSD3_FEISTEL_CIPHER_REVISION
        );
        assert_ne!(executable.data_sha256(), executable.opcode_sha256());
        assert_eq!(executable.encrypted_opcode_range().first_word(), 0);
        assert!(executable.as_board_media().has_opcode_view());
        assert_ne!(
            executable.as_board_media().main_cpu_data,
            executable
                .as_board_media()
                .main_cpu_opcodes
                .as_ref()
                .unwrap()
                .clone(),
        );
    }

    #[test]
    fn encrypted_preparation_is_deterministic_for_identical_media_and_key() {
        let first = Cps2ExecutableMedia::prepare(
            fixture(Cps2ProgramProtection::EncryptedOpcodes).physical(),
            Cps2OpcodePreparation::from_key_bytes([0; CPS2_KEY_BYTES]),
        )
        .unwrap();
        let second = Cps2ExecutableMedia::prepare(
            fixture(Cps2ProgramProtection::EncryptedOpcodes).physical(),
            Cps2OpcodePreparation::from_key_bytes([0; CPS2_KEY_BYTES]),
        )
        .unwrap();

        assert_eq!(first.data_sha256(), second.data_sha256());
        assert_eq!(first.opcode_sha256(), second.opcode_sha256());
        assert_eq!(
            first.encrypted_opcode_range(),
            second.encrypted_opcode_range()
        );
        assert_eq!(
            first.execution_identity_sha256(),
            second.execution_identity_sha256()
        );
    }

    #[test]
    fn invalid_key_length_is_rejected_before_opcode_preparation() {
        let error = Cps2OpcodeKey::from_slice(&[0; CPS2_KEY_BYTES - 1]).unwrap_err();

        assert_eq!(
            error,
            Cps2OpcodeKeyError::InvalidLength {
                actual: CPS2_KEY_BYTES - 1
            }
        );
    }

    #[test]
    fn plaintext_media_cannot_select_the_encrypted_preparation_path() {
        let error = Cps2ExecutableMedia::prepare(
            fixture(Cps2ProgramProtection::PlaintextOpcodes).physical(),
            Cps2OpcodePreparation::from_key_bytes([0; CPS2_KEY_BYTES]),
        )
        .unwrap_err();

        assert_eq!(
            error,
            Cps2OpcodePreparationError::PlaintextProgramRequiresFixtureBoundary
        );
    }

    #[test]
    fn self_authored_plaintext_fixture_can_cross_the_crate_controlled_boundary() {
        let executable = Cps2ExecutableMedia::prepare_plaintext_fixture(
            fixture(Cps2ProgramProtection::PlaintextOpcodes).physical(),
        )
        .unwrap();

        assert_eq!(
            executable.cipher_implementation_revision(),
            CPS2_PLAINTEXT_FIXTURE_IMPLEMENTATION_REVISION
        );
        assert_eq!(executable.data_sha256(), executable.opcode_sha256());
        Cps2ExecutionProbe::new(executable.as_board_media()).unwrap();

        let board = executable.into_board_media();
        assert!(board.has_opcode_view());
    }

    struct Fixture {
        media: Cps2Media,
        manifest: Cps2RegionManifest,
        profile: Cps2ApprovedSetProfile,
    }

    impl Fixture {
        fn physical(&self) -> Cps2PhysicalMedia {
            Cps2PhysicalMedia::assemble(&self.media, &self.manifest, &self.profile).unwrap()
        }
    }

    fn fixture(protection: Cps2ProgramProtection) -> Fixture {
        let program = executable_program();
        let graphics = vec![0x20; crate::video::CPS2_GRAPHICS_BANK_BYTES];
        let audio = [0x30, 0x31, 0x32, 0x33];
        let qsound = [0x40, 0x41, 0x42, 0x43];
        let archive = archive(&[
            ("self_authored_fixture.key", &[0x5a; CPS2_KEY_BYTES]),
            ("program.03", &program),
            ("graphics.13m", &graphics),
            ("audio.01", &audio),
            ("qsound.11m", &qsound),
        ]);
        let content_manifest = Cps2ContentManifest::new(
            "self_authored_fixture",
            archive.len() as u64,
            Sha256::digest(&archive).into(),
        )
        .unwrap();
        let media = Cps2Media::parse_candidate_from_reader(Cursor::new(archive), &content_manifest)
            .unwrap();
        let sizes = Cps2RegionSizes {
            main_cpu: program.len(),
            graphics: graphics.len(),
            audio_cpu: audio.len(),
            qsound_samples: qsound.len(),
        };
        let manifest = Cps2RegionManifest {
            contract: CPS2_REGION_CONTRACT_ID.to_owned(),
            selected_set_id: "self_authored_fixture".to_owned(),
            program_protection: protection,
            sizes,
            members: vec![
                member("program.03", &program, Cps2Region::MainCpu),
                member("graphics.13m", &graphics, Cps2Region::Graphics),
                member("audio.01", &audio, Cps2Region::AudioCpu),
                member("qsound.11m", &qsound, Cps2Region::QSoundSamples),
            ],
        };
        let profile = Cps2ApprovedSetProfile::new(
            "self-authored-fixture.profile",
            1,
            "self_authored_fixture",
            media.identity().identity_sha256(),
            Cps2BoardRevision::new("self-authored-fixture-board").unwrap(),
            Cps2InputCapabilities::new(2, 6, 2, true, true).unwrap(),
            protection,
            Cps2RequiredRegions::complete(sizes),
        )
        .unwrap();
        Fixture {
            media,
            manifest,
            profile,
        }
    }

    fn executable_program() -> Vec<u8> {
        let mut program = vec![0; PROGRAM_BYTES];
        for (index, byte) in program.iter_mut().enumerate() {
            *byte = index.wrapping_mul(37).wrapping_add(11) as u8;
        }
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[IRQ2_VECTOR..IRQ2_VECTOR + 4].copy_from_slice(&0x0000_0200_u32.to_be_bytes());
        program[0x100..0x102].copy_from_slice(&[0x60, 0xfe]);
        program[0x200..0x202].copy_from_slice(&[0x60, 0xfe]);
        program
    }

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        // `zip` 0.6 defaults to the current time when its `time` feature is
        // enabled. The archive bytes participate in media identity, so the
        // self-authored fixture must pin its metadata before comparing two
        // otherwise identical preparations.
        let options = FileOptions::default().last_modified_time(zip::DateTime::default());
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn member(path: &str, bytes: &[u8], region: Cps2Region) -> Cps2RomMember {
        Cps2RomMember {
            member_path: path.to_owned(),
            bytes: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
            loads: vec![Cps2RomLoad {
                source_offset: 0,
                length: bytes.len() as u64,
                region,
                destination_offset: 0,
                transform: Cps2LoadTransform::Direct,
            }],
        }
    }
}
