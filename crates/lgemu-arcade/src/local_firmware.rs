//! Board-owned companion names and validation for relocating local game media.

use crate::ArcadeBoardId;
use std::path::Path;

/// A same-directory firmware candidate already supported by the board runtime.
/// This never embeds firmware or changes the board's global firmware settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeLocalFirmware {
    Cps2QSoundArchive,
    Cps2QSoundDump,
    NeoGeoMvsArchive,
    NeoGeoAesArchive,
}

impl ArcadeLocalFirmware {
    /// Candidates are ordered as in the runtime. The first present file wins.
    pub fn candidates(board: ArcadeBoardId) -> &'static [Self] {
        match board {
            ArcadeBoardId::CapcomCps2 => &[Self::Cps2QSoundArchive, Self::Cps2QSoundDump],
            ArcadeBoardId::SnkNeoGeoMvs => &[Self::NeoGeoMvsArchive, Self::NeoGeoAesArchive],
            _ => &[],
        }
    }

    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Cps2QSoundArchive => lgemu_cps2::QSOUND_DEVICE_ZIP_NAME,
            Self::Cps2QSoundDump => lgemu_cps2::QSOUND_DEVICE_MEMBER_NAME,
            Self::NeoGeoMvsArchive => "neogeo.zip",
            Self::NeoGeoAesArchive => lgemu_neogeo::NEOGEO_AES_CONSOLE_ARCHIVE_FILE_NAME,
        }
    }

    pub const fn max_bytes(self) -> u64 {
        match self {
            Self::Cps2QSoundArchive => 256 * 1024,
            Self::Cps2QSoundDump => lgemu_cps2::CPS2_QSOUND_DSP_DUMP_BYTES as u64,
            Self::NeoGeoMvsArchive | Self::NeoGeoAesArchive => arcade_set_media::MAX_ARCHIVE_BYTES,
        }
    }

    /// Validate a relocated candidate through its existing firmware loader.
    /// The caller must retain a pinned handle while validating file-backed media.
    pub fn validate(self, path: &Path) -> Result<(), String> {
        if path.file_name().and_then(|name| name.to_str()) != Some(self.file_name()) {
            return Err("Arcade firmware path does not match its board-owned filename".to_owned());
        }
        match self {
            Self::Cps2QSoundArchive | Self::Cps2QSoundDump => {
                lgemu_cps2::load_qsound_firmware_from_path(path)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
            Self::NeoGeoMvsArchive => {
                let root = path
                    .parent()
                    .ok_or("NeoGeo MVS firmware has no directory")?;
                lgemu_neogeo::neo_geo_mvs_system_firmware_manifest()
                    .resolve_from_media_root(root)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
            Self::NeoGeoAesArchive => {
                let root = path
                    .parent()
                    .ok_or("NeoGeo AES firmware has no directory")?;
                lgemu_neogeo::NeoGeoAesConsoleBios::resolve_from_media_root(root)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
        }
    }
}
