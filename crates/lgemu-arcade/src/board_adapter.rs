//! Static adapters between board-owned implementations and the Arcade facade.
//!
//! The registry is deliberately compiled into the local runtime. It is not a
//! dynamic plug-in ABI and it does not probe unregistered MAME machines. Each
//! entry delegates admission and execution to one board-owned contract.

#[cfg(test)]
use crate::ARCADE_BOARD_DESCRIPTORS;
use crate::machine::{ArcadeCabinetButtons, ArcadeCabinetFrameInput, ArcadeMachineFrameSummary};
use crate::{
    ArcadeBoardId, ArcadeCartridge, ArcadeConsole, ArcadeDisplayRotation, ArcadeFrameInput,
    ArcadePad, LGARC_MAX_ARCHIVE_BYTES,
};
use arcade_set_media::preflight_zip_archive;
use lgemu_cps::{
    ArcadeButtons as CpsArcadeButtons, CpsCartridge, CpsConsole, CpsFrameInput,
    MAX_ROM_ARCHIVE_BYTES, require_cps1_local_launch_support,
};
use lgemu_cps2::{
    CPS2_EXECUTION_PROBE_RGBA_BYTES, Cps2ContentManifest, Cps2ExecutionProbeInput,
    Cps2ExecutionProbePlayerInput, Cps2ExtraPlayersInput, Cps2FramePresentation,
    Cps2MainAudioExecutionProbe, Cps2Media, Cps2QSoundProgram, Cps2ResearchBoundMedia,
    local_archive_research_board_manifest,
};
use lgemu_neogeo::{
    MVS_PRODUCT_FRAME_RGBA_BYTES, NeoGeoMvsBoardWiring, NeoGeoMvsCartridge,
    NeoGeoMvsExecutableMedia, NeoGeoMvsExecutionProbe, kof97_research_cartridge_manifest,
    mslug_research_cartridge_manifest,
};
use lgemu_system16::{
    SYSTEM16_PRODUCT_FRAME_RGBA_BYTES, System16ExecutionProbe, System16FrameInput,
    System16PlayerInput, System16ProductMedia,
};
use sha2::{Digest, Sha256};
use std::any::Any;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use zip::ZipArchive;
mod cps2_audio;
pub use cps2_audio::CPS1_QSOUND_AUDIO_SPEC;
mod cps2_split_zip;
mod cps3;
mod neogeo_firmware;
mod neogeo_input;
mod published_frame;
#[cfg(test)]
mod qsound_builtin_evidence;
mod saved_state;

use published_frame::PublishedFrame;

const MAX_ARCADE_ARCHIVE_PROBE_ENTRIES: usize = arcade_set_media::MAX_ARCHIVE_ENTRIES;
const MAX_ARCADE_ARCHIVE_PROBE_ENTRY_NAME_BYTES: usize = 1_024;
const MAX_ARCADE_ARCHIVE_PROBE_TOTAL_NAME_BYTES: usize =
    MAX_ARCADE_ARCHIVE_PROBE_ENTRIES * MAX_ARCADE_ARCHIVE_PROBE_ENTRY_NAME_BYTES;

pub(crate) trait ReadSeek: Read + Seek {}

impl<T: Read + Seek> ReadSeek for T {}

pub(crate) trait ArcadeMediaBackend: Send + Sync {
    fn board_id(&self) -> ArcadeBoardId;
    fn layout_id(&self) -> Option<&str>;
    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String>;
    /// Constructs a native core solely for local development diagnostics.
    ///
    /// The board's exact media parser and all core-side runtime-profile checks
    /// still apply. This path does not record development acceptance or make a
    /// release claim; product launch paths continue to use [`Self::into_runtime`].
    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String>;
}

#[derive(Debug)]
pub(crate) struct ArcadeArchiveProbe {
    entry_count: usize,
    single_entry: Option<ArcadeArchiveProbeEntry>,
    file_names: Vec<String>,
}

#[derive(Debug)]
struct ArcadeArchiveProbeEntry {
    name: String,
    is_dir: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ArcadeArchiveSelection {
    Candidate,
    Rejected(String),
}

type ArcadeArchiveSelector = fn(&Path, &ArcadeArchiveProbe) -> ArcadeArchiveSelection;
type ArcadeArchiveParser = fn(
    archive_identity: &Path,
    reader: &mut dyn ReadSeek,
    archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String>;

/// Builds one bounded immutable ZIP inventory shared by every cheap board
/// selector. Full board parsers run only after the selectors choose exactly one
/// candidate.
pub(crate) fn probe_arcade_archive(
    mut reader: &mut dyn ReadSeek,
    archive_bytes: u64,
    max_archive_bytes: u64,
) -> Result<ArcadeArchiveProbe, String> {
    if archive_bytes > max_archive_bytes {
        return Err(format!(
            "Arcade archive is {archive_bytes} bytes; registered selector limit is {max_archive_bytes}"
        ));
    }

    let preflight =
        preflight_zip_archive(&mut reader, archive_bytes, MAX_ARCADE_ARCHIVE_PROBE_ENTRIES)
            .map_err(|error| format!("Arcade ZIP selector failed bounded preflight: {error}"))?;
    let mut archive =
        ZipArchive::new(reader).map_err(|error| format!("Invalid Arcade ZIP: {error}"))?;
    if archive.len() != preflight.entries() {
        return Err(format!(
            "Arcade ZIP selector reported {} entries after preflight admitted {}",
            archive.len(),
            preflight.entries()
        ));
    }

    let entry_count = archive.len();
    let mut single_entry = None;
    let mut file_names = Vec::with_capacity(entry_count);
    let mut total_name_bytes = 0usize;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("Failed to inspect Arcade ZIP entry {index}: {error}"))?;
        let name = entry.name();
        if name.len() > MAX_ARCADE_ARCHIVE_PROBE_ENTRY_NAME_BYTES {
            return Err(format!(
                "Arcade ZIP entry name is {} bytes; selector limit is {MAX_ARCADE_ARCHIVE_PROBE_ENTRY_NAME_BYTES}",
                name.len()
            ));
        }
        total_name_bytes = total_name_bytes
            .checked_add(name.len())
            .ok_or_else(|| "Arcade ZIP selector entry-name size overflow".to_owned())?;
        if total_name_bytes > MAX_ARCADE_ARCHIVE_PROBE_TOTAL_NAME_BYTES {
            return Err(format!(
                "Arcade ZIP entry names exceed the {MAX_ARCADE_ARCHIVE_PROBE_TOTAL_NAME_BYTES} byte selector limit"
            ));
        }
        let probe_entry = ArcadeArchiveProbeEntry {
            name: name.to_owned(),
            is_dir: entry.is_dir(),
        };
        if index == 0 && entry_count == 1 {
            single_entry = Some(probe_entry);
        } else if !probe_entry.is_dir {
            file_names.push(probe_entry.name);
        }
    }
    if let Some(entry) = single_entry.as_ref().filter(|entry| !entry.is_dir) {
        file_names.push(entry.name.clone());
    }

    Ok(ArcadeArchiveProbe {
        entry_count,
        single_entry,
        file_names,
    })
}

pub(crate) trait ArcadeRuntimeBackend: Any + Send {
    fn audio_spec(&self) -> crate::ArcadeAudioSpec {
        crate::board_descriptor(self.board_id()).audio
    }
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend>;
    /// Overwrites `self` with a copy of `source`, reusing `self`'s allocations, when both are the
    /// same backend type; the result must equal `source.clone_box()`. Returns `false` (leaving
    /// `self` untouched) when the backend has no in-place copy or the types differ.
    fn clone_from_backend(&mut self, _source: &dyn ArcadeRuntimeBackend) -> bool {
        false
    }
    fn board_id(&self) -> ArcadeBoardId;
    fn game_title(&self) -> &str;
    fn media_layout_id(&self) -> Option<&str>;
    fn display_rotation(&self) -> ArcadeDisplayRotation;
    /// Presented width and height after [`Self::display_rotation`].
    /// The raw framebuffer returned by [`Self::framebuffer`] keeps its native size.
    fn display_size(&self) -> (u32, u32) {
        let video = crate::board_descriptor(self.board_id()).video;
        let (width, height) = self
            .display_rotation()
            .presented_size(video.width, video.height);
        (u32::from(width), u32::from(height))
    }
    fn frame(&self) -> u64;
    fn cpu_cycles(&self) -> u64;
    fn diagnostic_program_counter(&self) -> u32;
    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String>;
    /// Runs one frame without composing video, for rollback re-simulation of frames that are
    /// never presented. CPU, interrupt and audio timing are those of [`Self::run_frame`];
    /// only the framebuffer is left as it was. Boards without such a path run a normal frame.
    fn run_frame_without_presentation(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_frame(input)
    }
    fn framebuffer(&self) -> &[u8];
    fn drain_audio_samples(&mut self) -> Vec<f32>;
    fn save_state(&self) -> Result<Vec<u8>, String>;
    fn load_state(&mut self, state: &[u8]) -> Result<(), String>;
    /// Core emulation state digested by room peers: the save state without presentation (the
    /// published framebuffer, composed pixels, render reports) or undrained PCM. Never loaded.
    fn room_state_image(&self) -> Result<Vec<u8>, String> {
        Err(format!("{} has no room state image", self.board_id()))
    }
    /// SHA-256 of caller-supplied system firmware that is selected at runtime and is not part of
    /// the game media (for example which Neo Geo BIOS image was resolved). `None` when the board
    /// has no such choice.
    fn system_firmware_identity(&self) -> Option<[u8; 32]> {
        None
    }
    /// Table source of a QSound board's DSP (firmware or builtin), for
    /// diagnostics. `None` for boards without QSound or with a silent DSP.
    fn qsound_mode(&self) -> Option<lgemu_cps2::Cps2QSoundMode> {
        None
    }
    /// Persistent board NVRAM (EEPROM / battery SRAM / memory card) for a host
    /// `battery_save` directory. `None` when this set has no such store, or when
    /// the core does not yet expose one.
    fn export_nvram(&self) -> Option<Vec<u8>> {
        None
    }
    /// Restores a previously exported NVRAM image. Boards with no store reject
    /// every image, including an empty slice.
    fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        let _ = bytes;
        Err(format!("{} has no importable NVRAM image", self.board_id()))
    }
    /// Current cabinet DIP switch bytes. `None` when this board does not
    /// expose a DIP aperture.
    fn dip_switches(&self) -> Option<Vec<u8>> {
        None
    }
    /// Replaces cabinet DIP switches. Boards without a DIP aperture, or an
    /// image of the wrong length, reject the write and leave the live bytes
    /// unchanged.
    fn set_dip_switches(&mut self, bytes: &[u8]) -> Result<(), String> {
        let _ = bytes;
        Err(format!(
            "{} does not expose cabinet DIP switches",
            self.board_id()
        ))
    }
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

impl Clone for Box<dyn ArcadeRuntimeBackend> {
    fn clone(&self) -> Self {
        self.clone_box()
    }

    /// Rollback checkpoints are overwritten every corrected frame; copying in place avoids
    /// rebuilding a board (and its CPU dispatch tables) per frame.
    fn clone_from(&mut self, source: &Self) {
        if !self.clone_from_backend(source.as_ref()) {
            *self = source.clone_box();
        }
    }
}

pub(crate) struct ArcadeArchiveAdapter {
    pub label: &'static str,
    pub board_id: ArcadeBoardId,
    pub max_archive_bytes: u64,
    pub select: ArcadeArchiveSelector,
    pub parse: ArcadeArchiveParser,
}

pub(crate) const ARCADE_ARCHIVE_ADAPTERS: &[ArcadeArchiveAdapter] = &[
    ArcadeArchiveAdapter {
        label: "LGARC",
        board_id: ArcadeBoardId::LgarcM68kV1,
        max_archive_bytes: LGARC_MAX_ARCHIVE_BYTES,
        select: select_lgarc_archive,
        parse: parse_lgarc_archive,
    },
    ArcadeArchiveAdapter {
        label: "CPS-1",
        board_id: ArcadeBoardId::CapcomCps1,
        max_archive_bytes: MAX_ROM_ARCHIVE_BYTES,
        select: select_cps1_archive,
        parse: parse_cps1_archive,
    },
    ArcadeArchiveAdapter {
        label: "CPS-2",
        board_id: ArcadeBoardId::CapcomCps2,
        max_archive_bytes: MAX_ROM_ARCHIVE_BYTES,
        select: select_cps2_archive,
        parse: parse_cps2_archive,
    },
    ArcadeArchiveAdapter {
        label: "CPS-3",
        board_id: ArcadeBoardId::CapcomCps3,
        max_archive_bytes: MAX_ROM_ARCHIVE_BYTES,
        select: cps3::select,
        parse: cps3::parse,
    },
    ArcadeArchiveAdapter {
        label: "NeoGeo-MVS",
        board_id: ArcadeBoardId::SnkNeoGeoMvs,
        max_archive_bytes: MAX_ROM_ARCHIVE_BYTES,
        select: select_neogeo_mvs_archive,
        parse: parse_neogeo_mvs_archive,
    },
    ArcadeArchiveAdapter {
        label: "Sega-System16",
        board_id: ArcadeBoardId::SegaSystem16,
        max_archive_bytes: MAX_ROM_ARCHIVE_BYTES,
        select: select_sega_system16_archive,
        parse: parse_sega_system16_archive,
    },
];

/// Returns the largest bounded selector limit after verifying that every
/// static adapter still belongs to a product-registered board.
pub(crate) fn registered_adapter_probe_limit(
    adapters: &[ArcadeArchiveAdapter],
) -> Result<u64, String> {
    let mut max_archive_bytes: Option<u64> = None;
    for adapter in adapters {
        if crate::product_board_descriptor(adapter.board_id).is_none() {
            return Err(format!(
                "Arcade archive adapter {} declares unregistered board '{}'",
                adapter.label, adapter.board_id
            ));
        }
        if adapter.max_archive_bytes == 0 {
            return Err(format!(
                "Arcade archive adapter {} declares a zero-byte archive limit",
                adapter.label
            ));
        }
        max_archive_bytes = Some(
            max_archive_bytes
                .unwrap_or_default()
                .max(adapter.max_archive_bytes),
        );
    }
    max_archive_bytes.ok_or_else(|| "Arcade archive adapter registry is empty".to_owned())
}

pub(crate) struct LgarcMediaBackend(pub ArcadeCartridge);

impl ArcadeMediaBackend for LgarcMediaBackend {
    fn board_id(&self) -> ArcadeBoardId {
        self.0.board_id()
    }

    fn layout_id(&self) -> Option<&str> {
        None
    }

    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        ArcadeConsole::from_cartridge(self.0)
            .map(|console| Box::new(LgarcRuntimeBackend(console)) as Box<dyn ArcadeRuntimeBackend>)
    }

    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        self.into_runtime()
    }
}

pub(crate) struct Cps1MediaBackend(pub CpsCartridge, pub Option<PathBuf>);

impl ArcadeMediaBackend for Cps1MediaBackend {
    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::CapcomCps1
    }

    fn layout_id(&self) -> Option<&str> {
        self.0.layout_id.as_deref()
    }

    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        let layout_id = self.0.layout_id.as_deref().ok_or_else(|| {
            "CPS-1 product runtime requires a strict loader-derived exact-set layout".to_owned()
        })?;
        require_cps1_local_launch_support(layout_id).map_err(|error| {
            format!("CPS-1 product runtime cannot support '{layout_id}': {error}")
        })?;
        if let Some(key) = lgemu_cps::qsound_kabuki_key_for_layout(layout_id) {
            let program = cps2_audio::select_program(
                "CPS-1",
                "LANGAME_CPS1_QSOUND_FIRMWARE",
                self.1.as_deref(),
            )?;
            let runtime = lgemu_cps::research::cps1_qsound_runtime::Cps1QSoundResearchRuntime::from_verified_cartridge_with_firmware(self.0, key, program)?;
            Ok(Box::new(Cps1QSoundRuntimeBackend {
                runtime,
                audio: Vec::new(),
                audio_phase: 0,
            }) as Box<dyn ArcadeRuntimeBackend>)
        } else {
            CpsConsole::from_cartridge(self.0).map(|console| {
                Box::new(Cps1RuntimeBackend(console)) as Box<dyn ArcadeRuntimeBackend>
            })
        }
    }

    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        let layout_id = self.0.layout_id.clone().ok_or_else(|| {
            "CPS-1 local diagnostics require a strict loader-derived exact-set layout".to_owned()
        })?;
        if let Some(key) = lgemu_cps::qsound_kabuki_key_for_layout(&layout_id) {
            let runtime = lgemu_cps::research::cps1_qsound_runtime::Cps1QSoundResearchRuntime::from_verified_cartridge(self.0, key)
                .map_err(|error| {
                    format!(
                        "CPS-1 local diagnostic runtime could not construct layout '{layout_id}': {error}"
                    )
                })?;
            Ok(Box::new(Cps1QSoundRuntimeBackend {
                runtime,
                audio: Vec::new(),
                audio_phase: 0,
            }) as Box<dyn ArcadeRuntimeBackend>)
        } else {
            CpsConsole::from_cartridge(self.0)
                .map(|console| Box::new(Cps1RuntimeBackend(console)) as Box<dyn ArcadeRuntimeBackend>)
                .map_err(|error| {
                    format!(
                        "CPS-1 local diagnostic runtime could not construct layout '{layout_id}': {error}"
                    )
                })
        }
    }
}

#[derive(Clone)]
pub(crate) struct LgarcRuntimeBackend(pub ArcadeConsole);

impl ArcadeRuntimeBackend for LgarcRuntimeBackend {
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }

    fn board_id(&self) -> ArcadeBoardId {
        self.0.board_id()
    }

    fn game_title(&self) -> &str {
        self.0.game_title()
    }

    fn media_layout_id(&self) -> Option<&str> {
        None
    }

    fn display_rotation(&self) -> ArcadeDisplayRotation {
        ArcadeDisplayRotation::None
    }

    fn frame(&self) -> u64 {
        self.0.frame()
    }

    fn cpu_cycles(&self) -> u64 {
        self.0.cpu_cycles()
    }

    fn diagnostic_program_counter(&self) -> u32 {
        self.0.cpu.pc
    }

    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let summary = self.0.run_frame(lgarc_input(input))?;
        Ok(ArcadeMachineFrameSummary {
            board_id: self.0.board_id(),
            frame: summary.frame,
            cpu_cycles: summary.cpu_cycles,
            program_counter: self.0.cpu.pc,
            generated_audio_samples: summary.sound_sample_count,
            guest_instructions: Some(summary.guest_instructions),
            executed_instructions: Some(summary.executed_instructions as u64),
        })
    }

    fn framebuffer(&self) -> &[u8] {
        self.0.framebuffer()
    }

    fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.0.drain_audio_samples()
    }

    fn save_state(&self) -> Result<Vec<u8>, String> {
        self.0.save_state()
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), String> {
        self.0.load_state(state)
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[derive(Clone)]
pub(crate) struct Cps1RuntimeBackend(pub CpsConsole);

impl Cps1RuntimeBackend {
    fn cps1_frame_summary(&self, summary: lgemu_cps::CpsFrameSummary) -> ArcadeMachineFrameSummary {
        ArcadeMachineFrameSummary {
            board_id: ArcadeBoardId::CapcomCps1,
            frame: summary.frame,
            cpu_cycles: summary.cpu_cycles,
            program_counter: self.0.cpu().pc(),
            generated_audio_samples: summary.sound_sample_count,
            guest_instructions: None,
            executed_instructions: None,
        }
    }
}

impl ArcadeRuntimeBackend for Cps1RuntimeBackend {
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }

    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::CapcomCps1
    }

    fn game_title(&self) -> &str {
        self.0.game_title()
    }

    fn media_layout_id(&self) -> Option<&str> {
        self.0.layout_id()
    }

    fn display_rotation(&self) -> ArcadeDisplayRotation {
        match self.0.display_rotation() {
            lgemu_cps::romdb::CpsDisplayRotation::None => ArcadeDisplayRotation::None,
            lgemu_cps::romdb::CpsDisplayRotation::CounterClockwise90 => {
                ArcadeDisplayRotation::CounterClockwise90
            }
        }
    }

    fn frame(&self) -> u64 {
        self.0.frame()
    }

    fn cpu_cycles(&self) -> u64 {
        self.0.cpu_cycles()
    }

    fn diagnostic_program_counter(&self) -> u32 {
        self.0.cpu().pc()
    }

    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let summary = self.0.run_frame(cps1_input(input))?;
        Ok(self.cps1_frame_summary(summary))
    }

    /// The console's soak frame: the same CPU, Z80, audio and OBJ-latch steps without
    /// rendering the framebuffer.
    fn run_frame_without_presentation(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let summary = self.0.run_soak_frame(cps1_input(input))?;
        Ok(self.cps1_frame_summary(summary))
    }

    fn framebuffer(&self) -> &[u8] {
        self.0.framebuffer()
    }

    fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.0.drain_audio_samples()
    }

    fn save_state(&self) -> Result<Vec<u8>, String> {
        self.0.save_state()
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), String> {
        self.0.load_state(state)
    }

    fn export_nvram(&self) -> Option<Vec<u8>> {
        self.0.export_nvram()
    }

    fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.0.import_nvram(bytes)
    }

    fn dip_switches(&self) -> Option<Vec<u8>> {
        Some(self.0.dip_switches().to_vec())
    }

    fn set_dip_switches(&mut self, bytes: &[u8]) -> Result<(), String> {
        let switches: [u8; 3] = bytes.try_into().map_err(|_| {
            format!(
                "CPS-1 DIP switches have {} bytes, expected exactly 3",
                bytes.len()
            )
        })?;
        self.0.set_dip_switches(switches);
        Ok(())
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[derive(Clone)]
pub(crate) struct Cps1QSoundRuntimeBackend {
    runtime: lgemu_cps::research::cps1_qsound_runtime::Cps1QSoundResearchRuntime,
    audio: Vec<f32>,
    audio_phase: u64,
}

impl Cps1QSoundRuntimeBackend {
    /// Generates the frame's QSound PCM (rendered or not, a frame produces the same audio).
    fn finish_qsound_frame(
        &mut self,
        summary: lgemu_cps::research::cps1_qsound_runtime::Cps1QSoundResearchFrameSummary,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        if self.runtime.qsound_output_connected() {
            let (sample_frames, next_phase) = cps2_audio::cps1_sample_frames(self.audio_phase);
            let mut stereo = vec![[0_i16; 2]; sample_frames];
            self.runtime
                .render_qsound_samples(&mut stereo)
                .map_err(|error| format!("CPS-1 QSound PCM generation failed: {error}"))?;
            self.audio = stereo
                .iter()
                .flat_map(|frame| frame.iter().map(|sample| f32::from(*sample) / 32768.0))
                .collect();
            self.audio_phase = next_phase;
        } else {
            self.audio.clear();
        }
        Ok(ArcadeMachineFrameSummary {
            board_id: ArcadeBoardId::CapcomCps1,
            frame: summary.frame,
            cpu_cycles: summary.total_main_cpu_cycles,
            program_counter: summary.main_cpu_pc,
            generated_audio_samples: self.audio.len(),
            guest_instructions: None,
            executed_instructions: None,
        })
    }
}

impl ArcadeRuntimeBackend for Cps1QSoundRuntimeBackend {
    fn audio_spec(&self) -> crate::ArcadeAudioSpec {
        cps2_audio::CPS1_QSOUND_AUDIO_SPEC
    }
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }

    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::CapcomCps1
    }

    fn game_title(&self) -> &str {
        &self.runtime.cartridge().game_title
    }

    fn media_layout_id(&self) -> Option<&str> {
        self.runtime.cartridge().layout_id.as_deref()
    }

    fn display_rotation(&self) -> ArcadeDisplayRotation {
        cps1_layout_display_rotation(self.runtime.cartridge().layout_id.as_deref())
    }

    fn frame(&self) -> u64 {
        self.runtime.frame()
    }

    fn cpu_cycles(&self) -> u64 {
        self.runtime.total_main_cpu_cycles()
    }

    fn diagnostic_program_counter(&self) -> u32 {
        self.runtime.main_cpu_pc()
    }

    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let summary = self.runtime.run_frame(cps1_input(input))?;
        self.finish_qsound_frame(summary)
    }

    fn run_frame_without_presentation(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let summary = self
            .runtime
            .run_frame_without_presentation(cps1_input(input))?;
        self.finish_qsound_frame(summary)
    }

    fn framebuffer(&self) -> &[u8] {
        self.runtime.framebuffer()
    }

    fn drain_audio_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio)
    }

    /// Facade envelope around the board state. The core payload is the
    /// session audio phase (u64 LE, it decides each frame's PCM count) followed
    /// by the runtime's own versioned state.
    fn save_state(&self) -> Result<Vec<u8>, String> {
        let layout = self
            .media_layout_id()
            .ok_or("CPS-1 QSound runtime has no layout")?;
        let runtime = self.runtime.save_state()?;
        let mut core = Vec::with_capacity(8 + runtime.len());
        core.extend_from_slice(&self.audio_phase.to_le_bytes());
        core.extend_from_slice(&runtime);
        saved_state::BoardState::capture(
            ArcadeBoardId::CapcomCps1,
            layout,
            core,
            self.runtime.framebuffer(),
            &self.audio,
            saved_state::CpuTrace {
                pc: self.runtime.main_cpu_pc(),
                cycles: self.runtime.total_main_cpu_cycles(),
                instructions: None,
            },
        )
        .encode(ArcadeBoardId::CapcomCps1, layout)
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let layout = self
            .media_layout_id()
            .ok_or("CPS-1 QSound runtime has no layout")?
            .to_owned();
        let state = saved_state::BoardState::decode(bytes, ArcadeBoardId::CapcomCps1, &layout)?;
        let (phase, runtime) = state
            .core
            .split_first_chunk::<8>()
            .ok_or("CPS-1 QSound state is truncated")?;
        let audio_phase = u64::from_le_bytes(*phase);
        if audio_phase >= cps2_audio::CPS1_SAMPLE_PHASE_DENOMINATOR {
            return Err("CPS-1 QSound state has an invalid audio phase".to_owned());
        }
        let mut staged = self.clone();
        staged.runtime.load_state(runtime)?;
        staged.audio = state.audio;
        staged.audio_phase = audio_phase;
        *self = staged;
        Ok(())
    }

    fn system_firmware_identity(&self) -> Option<[u8; 32]> {
        self.runtime.qsound_program_identity_sha256()
    }

    fn qsound_mode(&self) -> Option<lgemu_cps2::Cps2QSoundMode> {
        self.runtime.qsound_mode()
    }

    fn export_nvram(&self) -> Option<Vec<u8>> {
        self.runtime.export_nvram()
    }

    fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.runtime.import_nvram(bytes)
    }

    fn dip_switches(&self) -> Option<Vec<u8>> {
        Some(self.runtime.dip_switches().to_vec())
    }

    fn set_dip_switches(&mut self, bytes: &[u8]) -> Result<(), String> {
        let switches: [u8; 3] = bytes.try_into().map_err(|_| {
            format!(
                "CPS-1 QSound DIP switches have {} bytes, expected exactly 3",
                bytes.len()
            )
        })?;
        self.runtime.set_dip_switches(switches);
        Ok(())
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

fn archive_stem(archive_identity: &Path) -> Option<&str> {
    archive_identity.file_stem().and_then(|stem| stem.to_str())
}

/// Maps a CPS-1 romdb layout to the facade orientation, used by the QSound
/// runtime which does not wrap [`CpsConsole`].
fn cps1_layout_display_rotation(layout_id: Option<&str>) -> ArcadeDisplayRotation {
    layout_id
        .and_then(crate::cps1_display_rotation_for_layout)
        .unwrap_or(ArcadeDisplayRotation::None)
}

fn select_named_zip_stem(
    archive_identity: &Path,
    probe: &ArcadeArchiveProbe,
    accepted: &[&str],
    board_label: &str,
) -> ArcadeArchiveSelection {
    let Some(stem) = archive_stem(archive_identity) else {
        return ArcadeArchiveSelection::Rejected(format!(
            "{board_label} archive identity must include a file stem"
        ));
    };
    let stem_l = stem.to_ascii_lowercase();
    if accepted.iter().any(|id| *id == stem_l) && !probe.file_names.is_empty() {
        return ArcadeArchiveSelection::Candidate;
    }
    ArcadeArchiveSelection::Rejected(format!(
        "Unsupported {board_label} archive identity '{stem}'; accepted product layouts: {}",
        accepted.join(", ")
    ))
}

pub const CPS2_SUPPORTED_LAYOUTS: &[&str] = &[
    "1944",
    "1944j",
    "1944u",
    "19xx",
    "armwar",
    "armwaru",
    "avsp",
    "avspj",
    "avspu",
    "batcir",
    "batcira",
    "batcirj",
    "choko",
    "csclub",
    "cybots",
    "ddsom",
    "ddtod",
    "ddtodj",
    "ddtodu",
    "dimahoo",
    "dimahoou",
    "dstlk",
    "dstlka",
    "dstlku",
    "ecofghtr",
    "ecofghtru",
    "gigawing",
    "gigawingh",
    "hsf2",
    "hsf2a",
    "jyangoku",
    "megaman2",
    "mmancp2u",
    "mmatrix",
    "mmatrixj",
    "mpang",
    "msh",
    "mshvsf",
    "mshvsfa",
    "mshvsfu",
    "mvsc",
    "mvscu",
    "nwarr",
    "pfghtj",
    "progear",
    "progeara",
    "progearj",
    "pzloop2",
    "qndream",
    "ringdest",
    "ringdesta",
    "ringdesth",
    "sfa",
    "sfa2",
    "sfa3",
    "sfa3u",
    "sfz2al",
    "sgemf",
    "sgemfa",
    "spf2t",
    "ssf2",
    "ssf2t",
    "ssf2ta",
    "ssf2tu",
    "vhunt2",
    "vsav",
    "vsav2",
    "vsava",
    "vsavu",
    "xmcota",
    "xmcotau",
    "xmvsf",
    "xmvsfa",
];

fn select_cps2_archive(
    archive_identity: &Path,
    probe: &ArcadeArchiveProbe,
) -> ArcadeArchiveSelection {
    select_named_zip_stem(archive_identity, probe, CPS2_SUPPORTED_LAYOUTS, "CPS-2")
}

fn select_neogeo_mvs_archive(
    archive_identity: &Path,
    probe: &ArcadeArchiveProbe,
) -> ArcadeArchiveSelection {
    let Some(stem) = archive_stem(archive_identity) else {
        return ArcadeArchiveSelection::Rejected(
            "NeoGeo MVS archive identity must include a file stem".to_owned(),
        );
    };
    if neogeo_product_layout_supported(&stem.to_ascii_lowercase()) && !probe.file_names.is_empty() {
        return ArcadeArchiveSelection::Candidate;
    }
    ArcadeArchiveSelection::Rejected(format!(
        "Unsupported NeoGeo MVS archive identity '{stem}'; accepted product layouts: mslug, kof97 and {} registered cartridge layouts",
        lgemu_neogeo::neogeo_generated_set_ids().count()
    ))
}

/// Hand-written research layouts (`mslug`, `kof97`) plus the generated
/// cartridge manifests selected by the board core.
fn neogeo_product_layout_supported(layout_id: &str) -> bool {
    matches!(layout_id, "mslug" | "kof97")
        || lgemu_neogeo::neogeo_generated_set(layout_id).is_some()
}

#[derive(Debug)]
struct Cps2ProductMediaBackend {
    layout_id: String,
    media: Cps2ResearchBoundMedia,
    firmware_root: std::path::PathBuf,
}

impl ArcadeMediaBackend for Cps2ProductMediaBackend {
    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::CapcomCps2
    }

    fn layout_id(&self) -> Option<&str> {
        Some(self.layout_id.as_str())
    }

    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        let program = cps2_audio::select_product_program(&self.firmware_root)?;
        self.open_runtime(Some(program))
    }

    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        self.open_runtime(None)
    }
}

impl Cps2ProductMediaBackend {
    fn open_runtime(
        self: Box<Self>,
        program: Option<Cps2QSoundProgram>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        // Media admission already verified and assembled the physical board. Opcode
        // decryption belongs to session creation, not library discovery.
        let prepared = self
            .media
            .prepare()
            .map_err(|error| format!("CPS-2 prepare for '{}': {error}", self.layout_id))?;
        let probe = match program {
            Some(program) => prepared.open_main_audio_probe_with_qsound_firmware(program),
            None => prepared.open_main_audio_probe(),
        }
        .map_err(|error| format!("CPS-2 main/audio probe for '{}': {error}", self.layout_id))?;
        Ok(Box::new(Cps2ProductRuntimeBackend {
            layout_id: self.layout_id,
            probe,
            audio: Vec::new(),
            published: PublishedFrame::placeholder(opaque_black_framebuffer(
                CPS2_EXECUTION_PROBE_RGBA_BYTES,
            )),
            last_pc: 0,
            last_cycles: 0,
            last_instructions: None,
        }) as Box<dyn ArcadeRuntimeBackend>)
    }
}

struct Cps2ProductRuntimeBackend {
    layout_id: String,
    probe: Cps2MainAudioExecutionProbe,
    audio: Vec<f32>,
    /// Borrows the core's RGBA output; see [`PublishedFrame`].
    published: PublishedFrame,
    last_pc: u32,
    last_cycles: u64,
    last_instructions: Option<u64>,
}

// Spelled out so `clone_from` reaches the probe's in-place copy; the exhaustive destructuring
// keeps both in step with the field list.
impl Clone for Cps2ProductRuntimeBackend {
    fn clone(&self) -> Self {
        Self {
            layout_id: self.layout_id.clone(),
            probe: self.probe.clone(),
            audio: self.audio.clone(),
            published: self.published.clone(),
            last_pc: self.last_pc,
            last_cycles: self.last_cycles,
            last_instructions: self.last_instructions,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        let Self {
            layout_id,
            probe,
            audio,
            published,
            last_pc,
            last_cycles,
            last_instructions,
        } = self;
        layout_id.clone_from(&source.layout_id);
        probe.clone_from(&source.probe);
        audio.clone_from(&source.audio);
        published.clone_from(&source.published);
        *last_pc = source.last_pc;
        *last_cycles = source.last_cycles;
        *last_instructions = source.last_instructions;
    }
}

fn opaque_black_framebuffer(bytes: usize) -> Vec<u8> {
    let mut framebuffer = vec![0; bytes];
    for alpha in framebuffer.iter_mut().skip(3).step_by(4) {
        *alpha = 0xff;
    }
    framebuffer
}

fn bind_cps2_product_media(
    layout_id: &str,
    archive_bytes: &[u8],
) -> Result<Cps2ResearchBoundMedia, String> {
    let archive_sha256: [u8; 32] = Sha256::digest(archive_bytes).into();
    let manifest = Cps2ContentManifest::new(layout_id, archive_bytes.len() as u64, archive_sha256)
        .map_err(|error| format!("CPS-2 content identity for '{layout_id}': {error}"))?;
    let media = Cps2Media::parse_candidate_from_reader(Cursor::new(archive_bytes), &manifest)
        .map_err(|error| format!("CPS-2 media parse for '{layout_id}': {error}"))?;
    let board = local_archive_research_board_manifest(&media)
        .map_err(|error| format!("CPS-2 board profile for '{layout_id}': {error}"))?;
    board
        .bind_media(&media)
        .map_err(|error| format!("CPS-2 bind for '{layout_id}': {error}"))
}

impl ArcadeRuntimeBackend for Cps2ProductRuntimeBackend {
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }

    fn clone_from_backend(&mut self, source: &dyn ArcadeRuntimeBackend) -> bool {
        let source: &dyn Any = source;
        match source.downcast_ref::<Self>() {
            Some(source) => {
                self.clone_from(source);
                true
            }
            None => false,
        }
    }

    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::CapcomCps2
    }

    fn game_title(&self) -> &str {
        self.layout_id.as_str()
    }

    fn media_layout_id(&self) -> Option<&str> {
        Some(self.layout_id.as_str())
    }

    fn display_rotation(&self) -> ArcadeDisplayRotation {
        crate::cps2_display_rotation_for_set(&self.layout_id)
    }

    fn frame(&self) -> u64 {
        self.probe.frame()
    }

    fn cpu_cycles(&self) -> u64 {
        self.last_cycles
    }

    fn diagnostic_program_counter(&self) -> u32 {
        self.last_pc
    }

    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_frame_with(input, Cps2FramePresentation::Compose)
    }

    fn run_frame_without_presentation(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_frame_with(input, Cps2FramePresentation::Skip)
    }

    fn framebuffer(&self) -> &[u8] {
        self.published.resolve(self.probe.main_cpu().output().rgba)
    }

    fn drain_audio_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio)
    }

    fn save_state(&self) -> Result<Vec<u8>, String> {
        saved_state::BoardState::capture(
            self.board_id(),
            &self.layout_id,
            self.probe.save_state()?,
            self.framebuffer(),
            &self.audio,
            saved_state::CpuTrace {
                pc: self.last_pc,
                cycles: self.last_cycles,
                instructions: self.last_instructions,
            },
        )
        .encode(self.board_id(), &self.layout_id)
    }

    fn room_state_image(&self) -> Result<Vec<u8>, String> {
        saved_state::RoomState::encode(
            self.board_id(),
            &self.layout_id,
            self.probe.save_room_state()?,
            self.last_pc,
            self.last_cycles,
            self.last_instructions,
        )
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let state = saved_state::BoardState::decode(bytes, self.board_id(), &self.layout_id)?;
        let mut staged = self.clone();
        staged.probe.load_state(&state.core)?;
        staged.published.restore(state.framebuffer);
        staged.audio = state.audio;
        staged.last_pc = state.last_pc;
        staged.last_cycles = state.last_cycles;
        staged.last_instructions = state.last_instructions;
        *self = staged;
        Ok(())
    }

    /// The QSound table source (firmware words or builtin revision) changes
    /// PCM output, so room peers must agree on it before comparing state.
    fn system_firmware_identity(&self) -> Option<[u8; 32]> {
        self.probe.qsound_program_identity_sha256()
    }

    fn qsound_mode(&self) -> Option<lgemu_cps2::Cps2QSoundMode> {
        self.probe.qsound_mode()
    }

    fn export_nvram(&self) -> Option<Vec<u8>> {
        Some(self.probe.export_eeprom_nvram())
    }

    fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.probe.import_eeprom_nvram(bytes)
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

impl Cps2ProductRuntimeBackend {
    fn run_frame_with(
        &mut self,
        input: ArcadeCabinetFrameInput,
        presentation: Cps2FramePresentation,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.probe.set_extra_player_input(Cps2ExtraPlayersInput {
            player3: cps2_player(input.player3),
            player4: cps2_player(input.player4),
        });
        let (summary, audio) =
            cps2_audio::run_frame(&mut self.probe, cps2_input(input), presentation)
                .map_err(|error| format!("CPS-2 run_frame for '{}': {error}", self.layout_id))?;
        // Runtime consumers drain once per frame. Retain only the latest frame
        // when a caller falls behind, matching the bounded video publication.
        self.audio = audio;
        self.last_pc = summary.main_cpu.pc;
        self.last_cycles = summary.main_cpu.total_executed_cycles;
        self.last_instructions = Some(summary.main_cpu.total_instructions);
        // A frame that composed nothing leaves the previous publication in place.
        if presentation == Cps2FramePresentation::Compose {
            self.published.core_completed_frame();
        }
        Ok(ArcadeMachineFrameSummary {
            board_id: ArcadeBoardId::CapcomCps2,
            frame: summary.frame,
            cpu_cycles: summary.main_cpu.total_executed_cycles,
            program_counter: summary.main_cpu.pc,
            generated_audio_samples: self.audio.len(),
            guest_instructions: None,
            executed_instructions: Some(summary.main_cpu.total_instructions),
        })
    }
}

fn cps2_input(input: ArcadeCabinetFrameInput) -> Cps2ExecutionProbeInput {
    Cps2ExecutionProbeInput {
        player1: cps2_player(input.player1),
        player2: cps2_player(input.player2),
        player1_paddle: 0,
        player2_paddle: 0,
        service_credit: input.service,
    }
}

fn cps2_player(input: ArcadeCabinetButtons) -> Cps2ExecutionProbePlayerInput {
    Cps2ExecutionProbePlayerInput {
        up: input.up,
        down: input.down,
        left: input.left,
        right: input.right,
        button_1: input.action1,
        button_2: input.action2,
        button_3: input.action3,
        button_4: input.action4,
        button_5: input.action5,
        button_6: input.action6,
        coin: input.coin,
        start: input.start,
    }
}

#[derive(Debug)]
struct NeoGeoProductMediaBackend {
    layout_id: String,
    cartridge: NeoGeoMvsCartridge,
    archive_bytes: Vec<u8>,
    /// Cartridge archive path: its merged MVS BIOS entries and its directory
    /// (for `aes.zip`) are firmware candidates.
    archive_path: Option<PathBuf>,
}

impl ArcadeMediaBackend for NeoGeoProductMediaBackend {
    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::SnkNeoGeoMvs
    }

    fn layout_id(&self) -> Option<&str> {
        Some(self.layout_id.as_str())
    }

    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        let cartridge = self.cartridge;
        match neogeo_firmware::load_neogeo_board_firmware(
            &cartridge,
            self.archive_path.as_deref(),
            &self.archive_bytes,
        ) {
            Ok((firmware, zoom_rom)) => {
                let media =
                    NeoGeoMvsExecutableMedia::new(cartridge, firmware).map_err(|error| {
                        format!(
                            "NeoGeo MVS executable media for '{}': {error}",
                            self.layout_id
                        )
                    })?;
                let wiring = NeoGeoMvsBoardWiring::new(media);
                // Power-on clears the LS259: the Z80 boots SM1 (see
                // `apply_power_on_latch_reset`); ADK carts need it.
                wiring.apply_power_on_latch_reset();
                let mut probe = NeoGeoMvsExecutionProbe::new(wiring).map_err(|error| {
                    format!(
                        "NeoGeo MVS execution probe for '{}': {error}",
                        self.layout_id
                    )
                })?;
                if let Some(zoom_rom) = zoom_rom {
                    probe.bind_zoom_y_rom(&zoom_rom).map_err(|error| {
                        format!("NeoGeo zoom ROM for '{}': {error}", self.layout_id)
                    })?;
                }
                probe.apply_main_cpu_reset().map_err(|error| {
                    format!("NeoGeo MVS reset for '{}': {error}", self.layout_id)
                })?;
                Ok(Box::new(NeoGeoProductRuntimeBackend {
                    layout_id: self.layout_id,
                    probe,
                    audio: Vec::new(),
                    published: PublishedFrame::placeholder(vec![0; MVS_PRODUCT_FRAME_RGBA_BYTES]),
                    last_pc: 0,
                    last_cycles: 0,
                }) as Box<dyn ArcadeRuntimeBackend>)
            }
            Err(firmware_error) => Err(format!(
                "NeoGeo MVS system firmware is required before starting '{}': {firmware_error}",
                self.layout_id
            )),
        }
    }

    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        self.into_runtime()
    }
}

fn assemble_neogeo_product_cartridge(
    layout_id: &str,
    archive_bytes: &[u8],
) -> Result<NeoGeoMvsCartridge, String> {
    let manifest = match layout_id {
        "mslug" => mslug_research_cartridge_manifest(),
        "kof97" => kof97_research_cartridge_manifest(),
        other => lgemu_neogeo::generated_cartridge_manifest(other).ok_or_else(|| {
            format!("NeoGeo MVS product assembly has no research layout for '{other}'")
        })?,
    };
    let binding = arcade_set_media::ArcadeSetBinding::new(
        lgemu_neogeo::NEOGEO_MVS_RESEARCH_PLATFORM_ID,
        manifest.selected_set_id().to_owned(),
    )?;
    let resolved = arcade_set_media::resolve_single_archive_for_binding(
        Cursor::new(archive_bytes),
        archive_bytes.len() as u64,
        &binding,
        &manifest.set_manifest,
        |_, _| false,
    )
    .map_err(|error| format!("NeoGeo MVS product resolve for '{layout_id}': {error}"))?;
    let assembled = manifest
        .assemble_resolved_set(resolved)
        .map_err(|error| format!("NeoGeo MVS product assemble for '{layout_id}': {error}"));
    // Apply only the transforms declared for this cartridge after validating the raw chips.
    assembled.map(lgemu_neogeo::apply_cartridge_decryption)
}

#[derive(Clone)]
struct NeoGeoProductRuntimeBackend {
    layout_id: String,
    probe: NeoGeoMvsExecutionProbe,
    audio: Vec<f32>,
    /// Borrows the core's RGBA output; see [`PublishedFrame`].
    published: PublishedFrame,
    last_pc: u32,
    last_cycles: u64,
}

impl ArcadeRuntimeBackend for NeoGeoProductRuntimeBackend {
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }

    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::SnkNeoGeoMvs
    }

    fn game_title(&self) -> &str {
        self.layout_id.as_str()
    }

    fn media_layout_id(&self) -> Option<&str> {
        Some(self.layout_id.as_str())
    }

    fn display_rotation(&self) -> ArcadeDisplayRotation {
        // lgemu-neogeo does not declare cabinet rotation metadata.
        ArcadeDisplayRotation::None
    }

    fn frame(&self) -> u64 {
        self.probe.frame()
    }

    fn cpu_cycles(&self) -> u64 {
        self.last_cycles
    }

    fn diagnostic_program_counter(&self) -> u32 {
        self.last_pc
    }

    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_frame_with(input, true)
    }

    fn run_frame_without_presentation(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_frame_with(input, false)
    }

    fn framebuffer(&self) -> &[u8] {
        self.published.resolve(self.probe.framebuffer_rgba())
    }

    fn drain_audio_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio)
    }

    fn save_state(&self) -> Result<Vec<u8>, String> {
        saved_state::BoardState::capture(
            self.board_id(),
            &self.layout_id,
            self.probe.save_state()?,
            self.framebuffer(),
            &self.audio,
            saved_state::CpuTrace {
                pc: self.last_pc,
                cycles: self.last_cycles,
                instructions: None,
            },
        )
        .encode(self.board_id(), &self.layout_id)
    }

    fn room_state_image(&self) -> Result<Vec<u8>, String> {
        saved_state::RoomState::encode(
            self.board_id(),
            &self.layout_id,
            self.probe.save_room_state()?,
            self.last_pc,
            self.last_cycles,
            None,
        )
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let state = saved_state::BoardState::decode(bytes, self.board_id(), &self.layout_id)?;
        let mut staged = self.clone();
        staged.probe.load_state(&state.core)?;
        staged.published.restore(state.framebuffer);
        staged.audio = state.audio;
        staged.last_pc = state.last_pc;
        staged.last_cycles = state.last_cycles;
        *self = staged;
        Ok(())
    }

    fn system_firmware_identity(&self) -> Option<[u8; 32]> {
        Some(
            *self
                .probe
                .wiring()
                .media()
                .firmware()
                .firmware_identity_sha256(),
        )
    }

    fn export_nvram(&self) -> Option<Vec<u8>> {
        self.probe.export_nvram().ok()
    }

    fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.probe
            .import_nvram(bytes)
            .map_err(|error| error.to_string())
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

impl NeoGeoProductRuntimeBackend {
    fn run_frame_with(
        &mut self,
        input: ArcadeCabinetFrameInput,
        present: bool,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let wiring = self.probe.wiring();
        wiring.set_input_snapshot(neogeo_input::latch(input, wiring.input_snapshot()));
        let summary = if present {
            self.probe.run_frame()
        } else {
            self.probe.run_frame_without_presentation()
        }
        .map_err(|error| format!("NeoGeo MVS run_frame for '{}': {error}", self.layout_id))?;
        self.audio = self.probe.drain_audio_samples();
        self.last_pc = summary.program_counter;
        self.last_cycles = summary.total_main_cycles;
        // A frame that composed nothing leaves the previous publication in place.
        if present {
            self.published.core_completed_frame();
        }
        Ok(ArcadeMachineFrameSummary {
            board_id: ArcadeBoardId::SnkNeoGeoMvs,
            frame: summary.frame,
            cpu_cycles: summary.total_main_cycles,
            program_counter: summary.program_counter,
            generated_audio_samples: self.audio.len(),
            guest_instructions: None,
            executed_instructions: None,
        })
    }
}

#[derive(Debug)]
struct System16ProductMediaBackend {
    layout_id: String,
    media: System16ProductMedia,
}

impl ArcadeMediaBackend for System16ProductMediaBackend {
    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::SegaSystem16
    }

    fn layout_id(&self) -> Option<&str> {
        Some(self.layout_id.as_str())
    }

    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        let mut probe = System16ExecutionProbe::try_new(self.media)
            .map_err(|error| format!("Sega System 16 runtime for '{}': {error}", self.layout_id))?;
        probe
            .apply_main_cpu_reset()
            .map_err(|error| format!("Sega System 16 reset for '{}': {error}", self.layout_id))?;
        Ok(Box::new(System16ProductRuntimeBackend {
            layout_id: self.layout_id,
            probe,
            published: PublishedFrame::placeholder(vec![0; SYSTEM16_PRODUCT_FRAME_RGBA_BYTES]),
            audio_samples: Vec::new(),
            last_pc: 0,
            last_cycles: 0,
        }) as Box<dyn ArcadeRuntimeBackend>)
    }

    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        self.into_runtime()
    }
}

#[derive(Clone)]
pub(crate) struct System16ProductRuntimeBackend {
    layout_id: String,
    pub(crate) probe: System16ExecutionProbe,
    /// Borrows the core's RGBA output; see [`PublishedFrame`].
    published: PublishedFrame,
    /// Last frame's mono samples at the descriptor rate (the CPS-1 contract:
    /// each frame replaces the previous frame's samples).
    audio_samples: Vec<f32>,
    last_pc: u32,
    last_cycles: u64,
}

impl ArcadeRuntimeBackend for System16ProductRuntimeBackend {
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }

    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::SegaSystem16
    }

    fn game_title(&self) -> &str {
        self.layout_id.as_str()
    }

    fn media_layout_id(&self) -> Option<&str> {
        Some(self.layout_id.as_str())
    }

    fn display_rotation(&self) -> ArcadeDisplayRotation {
        crate::system16_display_rotation_for_layout(&self.layout_id)
    }

    fn frame(&self) -> u64 {
        self.probe.frame()
    }

    fn cpu_cycles(&self) -> u64 {
        self.last_cycles
    }

    fn diagnostic_program_counter(&self) -> u32 {
        self.last_pc
    }

    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let summary = self
            .probe
            .run_frame(system16_input(input))
            .map_err(|error| {
                format!("Sega System 16 run_frame for '{}': {error}", self.layout_id)
            })?;
        self.last_pc = summary.program_counter;
        self.last_cycles = summary.total_main_cycles;
        self.published.core_completed_frame();
        self.audio_samples.clear();
        self.audio_samples
            .extend_from_slice(self.probe.audio_samples());
        Ok(ArcadeMachineFrameSummary {
            board_id: ArcadeBoardId::SegaSystem16,
            frame: summary.frame,
            cpu_cycles: summary.total_main_cycles,
            program_counter: summary.program_counter,
            generated_audio_samples: self.audio_samples.len(),
            guest_instructions: None,
            executed_instructions: None,
        })
    }

    fn framebuffer(&self) -> &[u8] {
        self.published.resolve(self.probe.framebuffer_rgba())
    }

    fn drain_audio_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio_samples)
    }

    fn save_state(&self) -> Result<Vec<u8>, String> {
        saved_state::BoardState::capture(
            self.board_id(),
            &self.layout_id,
            self.probe.save_state()?,
            self.framebuffer(),
            &self.audio_samples,
            saved_state::CpuTrace {
                pc: self.last_pc,
                cycles: self.last_cycles,
                instructions: None,
            },
        )
        .encode(self.board_id(), &self.layout_id)
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let state = saved_state::BoardState::decode(bytes, self.board_id(), &self.layout_id)?;
        let mut staged = self.clone();
        staged.probe.load_state(&state.core)?;
        staged.published.restore(state.framebuffer);
        staged.audio_samples = state.audio;
        staged.last_pc = state.last_pc;
        staged.last_cycles = state.last_cycles;
        *self = staged;
        Ok(())
    }

    fn dip_switches(&self) -> Option<Vec<u8>> {
        let switches = self.probe.dip_switches();
        Some(vec![switches.dsw1, switches.dsw2])
    }

    fn set_dip_switches(&mut self, bytes: &[u8]) -> Result<(), String> {
        let [dsw1, dsw2] = bytes.try_into().map_err(|_| {
            format!(
                "System 16 DIP switches have {} bytes, expected exactly 2",
                bytes.len()
            )
        })?;
        self.probe
            .set_dip_switches(lgemu_system16::System16DipSwitches { dsw1, dsw2 });
        Ok(())
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

fn parse_cps2_archive(
    archive_identity: &Path,
    reader: &mut dyn ReadSeek,
    archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    let layout_id = archive_stem(archive_identity)
        .ok_or_else(|| "CPS-2 archive identity missing file stem".to_owned())?
        .to_ascii_lowercase();
    if !CPS2_SUPPORTED_LAYOUTS.contains(&layout_id.as_str()) {
        return Err(format!(
            "Unsupported CPS-2 product layout '{layout_id}'; accepted product layouts: {}",
            CPS2_SUPPORTED_LAYOUTS.join(", ")
        ));
    }
    if archive_bytes == 0 {
        return Err("CPS-2 archive is empty".to_owned());
    }
    if archive_bytes > MAX_ROM_ARCHIVE_BYTES {
        return Err(format!(
            "CPS-2 archive is {archive_bytes} bytes; limit is {MAX_ROM_ARCHIVE_BYTES}"
        ));
    }
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| format!("CPS-2 archive read failed: {error}"))?;
    if bytes.len() as u64 != archive_bytes {
        return Err(format!(
            "CPS-2 archive length mismatch: declared {archive_bytes}, read {}",
            bytes.len()
        ));
    }
    let bytes = cps2_split_zip::complete_cps2_split_zip(&layout_id, archive_identity, &bytes)?;
    if bytes.len() as u64 > MAX_ROM_ARCHIVE_BYTES {
        return Err(format!(
            "CPS-2 merged split-ZIP archive is {} bytes; limit is {MAX_ROM_ARCHIVE_BYTES}",
            bytes.len()
        ));
    }
    let media = bind_cps2_product_media(&layout_id, &bytes)?;
    Ok(Box::new(Cps2ProductMediaBackend {
        layout_id,
        media,
        firmware_root: archive_identity
            .parent()
            .filter(|root| !root.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf(),
    }))
}

fn parse_neogeo_mvs_archive(
    archive_identity: &Path,
    reader: &mut dyn ReadSeek,
    archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    let layout_id = archive_stem(archive_identity)
        .ok_or_else(|| "NeoGeo MVS archive identity missing file stem".to_owned())?
        .to_ascii_lowercase();
    if !neogeo_product_layout_supported(&layout_id) {
        return Err(format!(
            "Unsupported NeoGeo MVS product layout '{layout_id}'; accepted: mslug, kof97 and registered cartridge layouts"
        ));
    }
    if archive_bytes == 0 {
        return Err("NeoGeo MVS archive is empty".to_owned());
    }
    if archive_bytes > MAX_ROM_ARCHIVE_BYTES {
        return Err(format!(
            "NeoGeo MVS archive is {archive_bytes} bytes; limit is {MAX_ROM_ARCHIVE_BYTES}"
        ));
    }
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| format!("NeoGeo MVS archive read failed: {error}"))?;
    if bytes.len() as u64 != archive_bytes {
        return Err(format!(
            "NeoGeo MVS archive length mismatch: declared {archive_bytes}, read {}",
            bytes.len()
        ));
    }
    let cartridge = assemble_neogeo_product_cartridge(&layout_id, &bytes)?;
    Ok(Box::new(NeoGeoProductMediaBackend {
        layout_id,
        cartridge,
        archive_bytes: bytes,
        archive_path: Some(archive_identity.to_path_buf()),
    }))
}

fn sega_system16_layout_supported(id: &str) -> bool {
    System16ProductMedia::recognizes_layout(id) && !System16ProductMedia::is_system18_layout(id)
}

fn select_sega_system16_archive(
    archive_identity: &Path,
    probe: &ArcadeArchiveProbe,
) -> ArcadeArchiveSelection {
    let Some(stem) = archive_stem(archive_identity) else {
        return ArcadeArchiveSelection::Rejected(
            "Sega System 16 archive identity must include a file stem".to_owned(),
        );
    };
    let stem_l = stem.to_ascii_lowercase();
    if sega_system16_layout_supported(&stem_l) && !probe.file_names.is_empty() {
        return ArcadeArchiveSelection::Candidate;
    }
    ArcadeArchiveSelection::Rejected(format!(
        "Unsupported Sega System 16 archive identity '{stem}'; accepted: System 16 table layouts and shinobi/altbeast/goldnaxe clone prefixes"
    ))
}

fn parse_sega_system16_archive(
    archive_identity: &Path,
    reader: &mut dyn ReadSeek,
    archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    let layout_id = archive_stem(archive_identity)
        .ok_or_else(|| "Sega System 16 archive identity missing file stem".to_owned())?
        .to_ascii_lowercase();
    if sega_system16_layout_supported(&layout_id) {
        if archive_bytes == 0 {
            return Err("Sega System 16 archive is empty".to_owned());
        }
        if archive_bytes > MAX_ROM_ARCHIVE_BYTES {
            return Err(format!(
                "Sega System 16 archive is {archive_bytes} bytes; limit is {MAX_ROM_ARCHIVE_BYTES}"
            ));
        }
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Sega System 16 archive read failed: {error}"))?;
        if bytes.len() as u64 != archive_bytes {
            return Err(format!(
                "Sega System 16 archive length mismatch: declared {archive_bytes}, read {}",
                bytes.len()
            ));
        }
        let mut parent_bytes = None;
        if let Some(parent_dir) = archive_identity.parent()
            && let Some(stem) = System16ProductMedia::parent_zip_stem(&layout_id)
        {
            let parent_path = parent_dir.join(format!("{stem}.zip"));
            if parent_path.is_file() {
                parent_bytes = std::fs::read(&parent_path).ok();
            }
        }
        let media = System16ProductMedia::assemble_from_zip_bytes_with_parent(
            &layout_id,
            &bytes,
            parent_bytes.as_deref(),
        )
        .map_err(|error| format!("Sega System 16 assemble for '{layout_id}': {error}"))?;
        return Ok(Box::new(System16ProductMediaBackend { layout_id, media }));
    }
    Err(format!(
        "Unsupported Sega System 16 execution layout '{layout_id}'; accepted: System 16 table layouts and shinobi/altbeast/goldnaxe clone prefixes"
    ))
}

fn select_lgarc_archive(
    _archive_identity: &Path,
    probe: &ArcadeArchiveProbe,
) -> ArcadeArchiveSelection {
    let Some(entry) = probe.single_entry.as_ref() else {
        return ArcadeArchiveSelection::Rejected(if probe.entry_count == 0 {
            "arcade archive contains no LGARC board image".to_owned()
        } else {
            "arcade archive must contain a single LGARC board image".to_owned()
        });
    };
    if entry.is_dir {
        return ArcadeArchiveSelection::Rejected(
            "arcade archive must contain a single LGARC file, not directories".to_owned(),
        );
    }
    if !entry.name.to_ascii_lowercase().ends_with(".lgarc") {
        return ArcadeArchiveSelection::Rejected(
            "arcade archive may only contain one .lgarc board image".to_owned(),
        );
    }
    ArcadeArchiveSelection::Candidate
}

fn select_cps1_archive(
    archive_identity: &Path,
    probe: &ArcadeArchiveProbe,
) -> ArcadeArchiveSelection {
    if lgemu_cps::romdb::has_layout_inventory_candidate(&probe.file_names) {
        return ArcadeArchiveSelection::Candidate;
    }

    let requested_layout = archive_identity
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(lgemu_cps::romdb::layout_by_id);
    ArcadeArchiveSelection::Rejected(format!(
        "Unsupported CPS ROM inventory{}; provide one complete verified CPS media contract",
        requested_layout
            .map(|layout| format!(" for archive identity {}", layout.id))
            .unwrap_or_default()
    ))
}

fn parse_lgarc_archive(
    _archive_identity: &Path,
    reader: &mut dyn ReadSeek,
    archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    ArcadeCartridge::from_zip_reader(reader, archive_bytes)
        .map(|cartridge| Box::new(LgarcMediaBackend(cartridge)) as Box<dyn ArcadeMediaBackend>)
}

fn parse_cps1_archive(
    archive_identity: &Path,
    reader: &mut dyn ReadSeek,
    archive_bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    CpsCartridge::from_zip_reader(archive_identity, reader, archive_bytes).map(|cartridge| {
        Box::new(Cps1MediaBackend(
            cartridge,
            archive_identity.parent().map(Path::to_path_buf),
        )) as Box<dyn ArcadeMediaBackend>
    })
}

fn lgarc_input(input: ArcadeCabinetFrameInput) -> ArcadeFrameInput {
    ArcadeFrameInput {
        player1: lgarc_pad(input.player1),
        player2: lgarc_pad(input.player2),
    }
}

fn lgarc_pad(input: ArcadeCabinetButtons) -> ArcadePad {
    ArcadePad {
        up: input.up,
        down: input.down,
        left: input.left,
        right: input.right,
        coin: input.coin,
        start: input.start,
        button1: input.action1,
        button2: input.action2,
        button3: input.action3,
        button4: input.action4,
    }
}

pub(crate) fn cps1_input(input: ArcadeCabinetFrameInput) -> CpsFrameInput {
    CpsFrameInput {
        player1: cps1_buttons(input.player1),
        player2: cps1_buttons(input.player2),
    }
}

fn cps1_buttons(input: ArcadeCabinetButtons) -> CpsArcadeButtons {
    CpsArcadeButtons {
        up: input.up,
        down: input.down,
        left: input.left,
        right: input.right,
        coin: input.coin,
        start: input.start,
        lp: input.action1,
        mp: input.action2,
        hp: input.action3,
        lk: input.action4,
        mk: input.action5,
        hk: input.action6,
    }
}

/// Cabinet controls to the System 16 panel: action 1-3 are the three
/// buttons; TEST and SERVICE are the cabinet switches (System 16 has no tilt).
fn system16_input(input: ArcadeCabinetFrameInput) -> System16FrameInput {
    System16FrameInput {
        player1: system16_player(input.player1),
        player2: system16_player(input.player2),
        test: input.test,
        service: input.service,
    }
}

fn system16_player(input: ArcadeCabinetButtons) -> System16PlayerInput {
    System16PlayerInput {
        up: input.up,
        down: input.down,
        left: input.left,
        right: input.right,
        button1: input.action1,
        button2: input.action2,
        button3: input.action3,
        start: input.start,
        coin: input.coin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn system16_probe_with_files(file_names: &[&str]) -> ArcadeArchiveProbe {
        ArcadeArchiveProbe {
            entry_count: file_names.len(),
            single_entry: file_names.first().map(|name| ArcadeArchiveProbeEntry {
                name: (*name).to_owned(),
                is_dir: false,
            }),
            file_names: file_names.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn system16_facade_admits_implemented_sets_outside_the_legacy_three_families() {
        let probe = system16_probe_with_files(&["program.bin"]);
        assert_eq!(
            select_sega_system16_archive(Path::new("sonicbom.zip"), &probe),
            ArcadeArchiveSelection::Candidate
        );
        assert_eq!(
            select_sega_system16_archive(Path::new("fantzone.zip"), &probe),
            ArcadeArchiveSelection::Candidate
        );
        assert!(matches!(
            select_sega_system16_archive(Path::new("shdancer.ZIP"), &probe),
            ArcadeArchiveSelection::Rejected(_)
        ));
        assert!(sega_system16_layout_supported("cotton"));
        assert!(sega_system16_layout_supported("shinobi1"));
        assert_eq!(
            System16ProductMedia::parent_zip_stem("shinobi1"),
            Some("shinobi")
        );
        assert_eq!(System16ProductMedia::parent_zip_stem("sonicbom"), None);
        match select_sega_system16_archive(Path::new("notasystem16.zip"), &probe) {
            ArcadeArchiveSelection::Rejected(message) => {
                assert!(message.contains("notasystem16"));
            }
            other => panic!("expected rejection, got {other:?}"),
        }
    }

    #[test]
    fn cps2_product_layouts_admit_core_progear_parent_and_region_clones() {
        let probe = system16_probe_with_files(&["pgae.03"]);
        for name in ["progear.zip", "progeara.zip", "progearj.zip", "PROGEAR.ZIP"] {
            assert_eq!(
                select_cps2_archive(Path::new(name), &probe),
                ArcadeArchiveSelection::Candidate,
                "{name}"
            );
        }
        match select_cps2_archive(Path::new("notacps2.zip"), &probe) {
            ArcadeArchiveSelection::Rejected(message) => {
                assert!(message.contains("notacps2"));
                assert!(message.contains("accepted product layouts"));
            }
            other => panic!("expected rejection, got {other:?}"),
        }
        assert!(CPS2_SUPPORTED_LAYOUTS.contains(&"progear"));
        assert!(CPS2_SUPPORTED_LAYOUTS.contains(&"progeara"));
        assert!(CPS2_SUPPORTED_LAYOUTS.contains(&"progearj"));
        let mut seen = HashSet::new();
        assert!(
            CPS2_SUPPORTED_LAYOUTS.iter().all(|id| seen.insert(*id)),
            "CPS-2 product layouts must stay unique"
        );
        assert_eq!(CPS2_SUPPORTED_LAYOUTS.len(), 73);
    }

    #[test]
    fn cps1_qsound_runtime_uses_romdb_display_rotation() {
        assert_eq!(
            cps1_layout_display_rotation(Some("1941")),
            ArcadeDisplayRotation::CounterClockwise90
        );
        assert_eq!(
            cps1_layout_display_rotation(Some("mercs")),
            ArcadeDisplayRotation::CounterClockwise90
        );
        assert_eq!(
            cps1_layout_display_rotation(Some("sf2")),
            ArcadeDisplayRotation::None
        );
        assert_eq!(
            cps1_layout_display_rotation(Some("dino")),
            ArcadeDisplayRotation::None
        );
        assert_eq!(
            cps1_layout_display_rotation(None),
            ArcadeDisplayRotation::None
        );
        assert_eq!(
            cps1_layout_display_rotation(Some("not-registered")),
            ArcadeDisplayRotation::None
        );
    }

    fn developer_cps1_cartridge_with_layout(layout_id: Option<&str>) -> CpsCartridge {
        let mut cartridge = CpsCartridge::from_program_bytes(&[]).expect("developer cartridge");
        cartridge.layout_id = layout_id.map(str::to_owned);
        if matches!(
            layout_id,
            Some("dino" | "wof" | "wofch" | "punisher" | "slammast" | "mbombrd")
        ) {
            cartridge.z80_rom = std::sync::Arc::from(vec![0; 0x28_000].into_boxed_slice());
            cartridge.qsound_samples = std::sync::Arc::from(vec![0; 0x20_0000].into_boxed_slice());
            cartridge.oki_rom = std::sync::Arc::from(vec![].into_boxed_slice());
        }
        cartridge
    }

    #[test]
    fn every_product_board_has_exactly_one_static_archive_adapter() {
        assert_eq!(
            ARCADE_ARCHIVE_ADAPTERS.len(),
            ARCADE_BOARD_DESCRIPTORS.len()
        );
        let ids: HashSet<_> = ARCADE_ARCHIVE_ADAPTERS
            .iter()
            .map(|adapter| adapter.board_id)
            .collect();
        assert_eq!(ids.len(), ARCADE_ARCHIVE_ADAPTERS.len());
        for descriptor in ARCADE_BOARD_DESCRIPTORS {
            assert!(ids.contains(&descriptor.id));
        }
        assert!(
            ARCADE_ARCHIVE_ADAPTERS
                .iter()
                .all(|adapter| adapter.max_archive_bytes != 0)
        );
    }

    #[test]
    fn product_stem_adapters_admit_inbox_ssf2_and_mslug_when_present() {
        let inbox = product_inbox();
        let cases = [
            ("ssf2.zip", ArcadeBoardId::CapcomCps2, "ssf2"),
            ("mslug.zip", ArcadeBoardId::SnkNeoGeoMvs, "mslug"),
        ];
        for (file_name, board_id, layout_id) in cases {
            let path = inbox.join(file_name);
            if !path.is_file() {
                continue;
            }
            let mut machine = crate::ArcadeMachine::from_zip(&path).unwrap_or_else(|error| {
                panic!("expected product admission for {}: {error}", path.display())
            });
            assert_eq!(machine.board_id(), board_id);
            assert_eq!(machine.media_layout_id(), Some(layout_id));
            machine
                .run_frame(ArcadeCabinetFrameInput::default())
                .unwrap_or_else(|error| {
                    panic!("{board_id} product execution bridge must run: {error}")
                });
            assert_eq!(machine.frame(), 1);
        }
    }

    mod saved_state;
    mod sega_audio;

    /// Product archive inbox; `LANGAME_ARCADE_INBOX` points the ROM-optional
    /// product tests at another directory.
    fn product_inbox() -> PathBuf {
        std::env::var_os("LANGAME_ARCADE_INBOX")
            .map_or_else(|| PathBuf::from("test_roms"), PathBuf::from)
    }

    /// Runs through the board's startup window on the unified machine and
    /// asserts the game left its boot code: no main-CPU fault, the full cycle
    /// budget spent, several distinct frame-end PCs, the display enabled and
    /// a picture that is not one flat colour.
    fn assert_sega_product_runs_past_boot(layout_id: &str, frames: u64) {
        use lgemu_system16::SYSTEM16_PRODUCT_FRAME_MAIN_CYCLE_BUDGET;
        let path = product_inbox().join(format!("{layout_id}.zip"));
        if !path.is_file() {
            eprintln!("skip: missing {}", path.display());
            return;
        }
        let mut machine = crate::ArcadeMachine::from_zip(&path)
            .unwrap_or_else(|error| panic!("expected Sega System 16 product admission: {error}"));
        assert_eq!(machine.board_id(), ArcadeBoardId::SegaSystem16);
        assert_eq!(machine.media_layout_id(), Some(layout_id));
        let mut program_counters = HashSet::new();
        let mut cpu_cycles = 0;
        for frame in 1..=frames {
            let summary = machine
                .run_frame(ArcadeCabinetFrameInput::default())
                .unwrap_or_else(|error| panic!("expected Sega System 16 run_frame: {error}"));
            assert_eq!(summary.board_id, ArcadeBoardId::SegaSystem16);
            assert_eq!(summary.frame, frame);
            assert_eq!(
                machine.system16_probe().unwrap().last_main_cpu_fault(),
                None,
                "{layout_id} main CPU fault at frame {frame}"
            );
            program_counters.insert(summary.program_counter);
            cpu_cycles = summary.cpu_cycles;
            machine.drain_audio_samples();
        }
        assert_eq!(
            machine.framebuffer().len(),
            SYSTEM16_PRODUCT_FRAME_RGBA_BYTES
        );
        let colours = machine
            .framebuffer()
            .as_chunks::<4>()
            .0
            .iter()
            .collect::<HashSet<_>>()
            .len();
        let probe = machine.system16_probe().expect("Sega System 16 runtime");
        assert!(
            cpu_cycles >= (frames - 1) * SYSTEM16_PRODUCT_FRAME_MAIN_CYCLE_BUDGET,
            "{layout_id} main CPU stopped early: {cpu_cycles} cycles"
        );
        assert!(
            program_counters.len() >= 3,
            "{layout_id} frame-end PCs {program_counters:x?}"
        );
        assert!(
            probe.main_bus().display_enabled(),
            "{layout_id} display disabled"
        );
        assert!(colours > 1, "{layout_id} frame is one flat colour");
        eprintln!(
            "ok product sega {layout_id} frames={frames} cycles={cpu_cycles} \
             distinct_pcs={} colours={colours}",
            program_counters.len(),
        );
        print_system16_product_diagnostics(&path, layout_id);
    }

    #[test]
    fn product_sega_shinobi_runs_past_boot_when_inbox_present() {
        assert_sega_product_runs_past_boot("shinobi", 60);
    }

    #[test]
    fn product_sega_altbeast_runs_past_boot_when_inbox_present() {
        assert_sega_product_runs_past_boot("altbeast", 60);
    }

    #[test]
    fn product_sega_goldnaxe_runs_past_boot_when_inbox_present() {
        // Golden Axe can still be waiting at PC 30e4 after 300 frames.
        // Observe the transition into attract mode without supplying input.
        assert_sega_product_runs_past_boot("goldnaxe", 900);
    }

    /// Prints Sega System 16 main-CPU progress for a product archive: the
    /// program at the reset PC, then per frame the cycles, stop reason and fault.
    fn print_system16_product_diagnostics(path: &Path, layout_id: &str) {
        let bytes = std::fs::read(path).expect("read Sega System 16 archive");
        let media = System16ProductMedia::assemble_from_zip_bytes(layout_id, &bytes)
            .expect("assemble Sega System 16 archive");
        let word_at = |address: u32| {
            let offset = address as usize;
            media
                .program_rom
                .get(offset..offset + 2)
                .map(|word| u16::from_be_bytes([word[0], word[1]]))
        };
        let hex_word =
            |word: Option<u16>| word.map_or_else(|| "----".to_owned(), |w| format!("{w:04x}"));
        let reset_pc = match (word_at(4), word_at(6)) {
            (Some(high), Some(low)) => (u32::from(high) << 16) | u32::from(low),
            _ => 0,
        };
        let program: Vec<String> = (0..8)
            .map(|index| hex_word(word_at(reset_pc.wrapping_add(index * 2))))
            .collect();
        eprintln!(
            "sega {layout_id} program set {} reset pc={reset_pc:#08x} program: {}",
            media.program_set,
            program.join(" ")
        );
        let mut probe = System16ExecutionProbe::new(media);
        probe.apply_main_cpu_reset().expect("Sega System 16 reset");
        for _ in 0..3 {
            let summary = probe
                .run_frame(System16FrameInput::default())
                .expect("Sega System 16 run_frame");
            let stop = match &summary.main_cpu_stop {
                lgemu_system16::System16MainCpuStop::Fault(fault) => format!(
                    "fault pc={:#08x} opcode={} detail={}",
                    fault.program_counter,
                    hex_word(fault.opcode),
                    fault.detail
                ),
                other => format!("{other:?}"),
            };
            eprintln!(
                "sega {layout_id} frame={} main_cycles={} pc={:#08x} stop={stop}",
                summary.frame, summary.main_cycles, summary.program_counter
            );
        }
    }

    #[test]
    fn product_neogeo_mslug_assembles_when_inbox_present() {
        let path = product_inbox().join("mslug.zip");
        if !path.is_file() {
            eprintln!("skip: missing {}", path.display());
            return;
        }
        let bytes = std::fs::read(&path).expect("read mslug.zip");
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let media = parse_neogeo_mvs_archive(path.as_path(), &mut cursor, bytes.len() as u64)
            .unwrap_or_else(|error| panic!("NeoGeo product parse failed: {error}"));
        assert_eq!(media.layout_id(), Some("mslug"));
        let mut runtime = media
            .into_runtime()
            .unwrap_or_else(|error| panic!("NeoGeo product assemble/runtime failed: {error}"));
        runtime
            .run_frame(ArcadeCabinetFrameInput::default())
            .expect("NeoGeo with supplied cartridge and firmware must execute its frame");
        assert_eq!(runtime.frame(), 1);
        assert_eq!(runtime.framebuffer().len(), MVS_PRODUCT_FRAME_RGBA_BYTES);
        assert!(!runtime.drain_audio_samples().is_empty());
    }

    /// The merged mslug set carries the MVS BIOS, so the product boots the
    /// real motherboard firmware through to visible attract graphics and sound.
    #[test]
    fn product_neogeo_mslug_boots_mvs_bios_with_picture_and_sound_when_inbox_present() {
        let path = product_inbox().join("mslug.zip");
        if !path.is_file() {
            eprintln!("skip: missing {}", path.display());
            return;
        }
        let bytes = std::fs::read(&path).expect("read mslug.zip");
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let media = parse_neogeo_mvs_archive(path.as_path(), &mut cursor, bytes.len() as u64)
            .unwrap_or_else(|error| panic!("NeoGeo product parse failed: {error}"));
        let mut runtime = media
            .into_runtime()
            .unwrap_or_else(|error| panic!("NeoGeo product runtime failed: {error}"));
        let (mut peak, mut drawn) = (0.0_f32, 0_usize);
        for frame in 1..=600 {
            runtime
                .run_frame(ArcadeCabinetFrameInput::default())
                .unwrap_or_else(|error| panic!("NeoGeo product frame {frame}: {error}"));
            peak = runtime
                .drain_audio_samples()
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
            if frame % 60 == 0 {
                let rgba = runtime.framebuffer();
                let first = &rgba[..4];
                let count = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| pixel[..] != *first)
                    .count();
                drawn = drawn.max(count);
            }
        }
        assert!(
            drawn > 30_000,
            "boot/attract picture expected, got {drawn} pixels"
        );
        assert!(peak > 0.01, "YM2610 output expected, peak {peak}");
    }

    /// Runs one merged-inbox Neo Geo archive through the MVS product path with
    /// a coin at `coin_frame` and start a second later. Returns the most
    /// non-background pixels on a sampled frame and the audio peak, or `None`
    /// when the archive is absent.
    fn run_neogeo_inbox_product(set: &str, frames: u32, coin_frame: u32) -> Option<(usize, f32)> {
        let path = product_inbox().join(format!("{set}.zip"));
        if !path.is_file() {
            eprintln!("skip: missing {}", path.display());
            return None;
        }
        let bytes = std::fs::read(&path).expect("read NeoGeo archive");
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let media = parse_neogeo_mvs_archive(path.as_path(), &mut cursor, bytes.len() as u64)
            .unwrap_or_else(|error| panic!("NeoGeo {set} product parse failed: {error}"));
        assert_eq!(media.layout_id(), Some(set));
        let mut runtime = media
            .into_runtime()
            .unwrap_or_else(|error| panic!("NeoGeo {set} product runtime failed: {error}"));
        let ppm_dir = std::env::var_os("LANGAMEOS_NEOGEO_PPM_DIR").map(PathBuf::from);
        let (mut peak, mut drawn) = (0.0_f32, 0_usize);
        for frame in 1..=frames {
            let mut input = ArcadeCabinetFrameInput::default();
            input.player1.coin = (coin_frame..coin_frame + 4).contains(&frame);
            // Start is re-pressed every second for six seconds: the MVS BIOS
            // ignores a start press that arrives before it has shown the
            // credit.
            let since = frame.wrapping_sub(coin_frame);
            input.player1.start = frame >= coin_frame + 60 && since < 420 && since % 60 < 6;
            runtime
                .run_frame(input)
                .unwrap_or_else(|error| panic!("NeoGeo {set} product frame {frame}: {error}"));
            peak = runtime
                .drain_audio_samples()
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
            if frame % 60 == 0 {
                let rgba = runtime.framebuffer();
                let first = &rgba[..4];
                let count = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| pixel[..] != *first)
                    .count();
                drawn = drawn.max(count);
                if let Some(dir) = ppm_dir.as_ref().filter(|_| frame % 60 == 0) {
                    let width = 304_usize;
                    let height = 224_usize;
                    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
                    for pixel in rgba.as_chunks::<4>().0 {
                        ppm.extend_from_slice(&pixel[..3]);
                    }
                    let _ = std::fs::write(dir.join(format!("{set}_{frame:05}.ppm")), ppm);
                }
            }
        }
        // Save states must carry the cartridge protection devices too.
        let state = runtime
            .save_state()
            .unwrap_or_else(|error| panic!("NeoGeo {set} save state: {error}"));
        runtime
            .load_state(&state)
            .unwrap_or_else(|error| panic!("NeoGeo {set} load state: {error}"));
        runtime
            .run_frame(ArcadeCabinetFrameInput::default())
            .unwrap_or_else(|error| panic!("NeoGeo {set} frame after load: {error}"));
        Some((drawn, peak))
    }

    macro_rules! neogeo_generated_product_tests {
        ($($name:ident => $set:literal,)*) => {$(
            #[test]
            fn $name() {
                let Some((drawn, peak)) = run_neogeo_inbox_product($set, 900, 600) else {
                    return;
                };
                assert!(drawn > 20_000, "{} attract picture expected, got {drawn}", $set);
                assert!(peak > 0.01, "{} YM2610 output expected, peak {peak}", $set);
            }
        )*};
    }

    neogeo_generated_product_tests! {
        product_neogeo_samsho2_boots_with_picture_and_sound_when_inbox_present => "samsho2",
        product_neogeo_kof95_boots_with_picture_and_sound_when_inbox_present => "kof95",
        product_neogeo_pulstar_boots_with_picture_and_sound_when_inbox_present => "pulstar",
        // ADK sound driver: needs the SM1 power-on boot (was "Z80 ERROR").
        product_neogeo_crsword_boots_with_picture_and_sound_when_inbox_present => "crsword",
        // Uses 68000 addresses above 24 bits (was an unmodeled-read fault).
        product_neogeo_kof94_boots_with_picture_and_sound_when_inbox_present => "kof94",
        // Scrambled program ROM + 0x100 header overlay protection.
        product_neogeo_kof98_boots_with_picture_and_sound_when_inbox_present => "kof98",
        // PRO-CT0 (ALPHA-8921) shift-register protection at 0x200000-0x2fffff.
        product_neogeo_fatfury2_boots_with_picture_and_sound_when_inbox_present => "fatfury2",
        product_neogeo_ssideki_boots_with_picture_and_sound_when_inbox_present => "ssideki",
        // NEO-CMC42 encrypted sprites; the fixed layer comes from the sprite tail.
        product_neogeo_zupapa_boots_with_picture_and_sound_when_inbox_present => "zupapa",
        // NEO-SMA program decryption/banking + CMC42 sprites.
        product_neogeo_kof99_boots_with_picture_and_sound_when_inbox_present => "kof99",
    }

    /// Sweeps every generated Neo Geo layout present in the inbox through the
    /// product path and prints picture/sound metrics (diagnostic only).
    #[test]
    #[ignore = "diagnostic sweep over the merged inbox; run with --ignored --nocapture"]
    fn diag_neogeo_generated_inbox_sweep() {
        let frames = std::env::var("LANGAMEOS_DIAG_FRAMES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(900_u32);
        let only = std::env::var("LANGAMEOS_DIAG_SET").ok();
        let coin = std::env::var("LANGAMEOS_DIAG_COIN")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(600_u32);
        let mut weak = Vec::new();
        // LANGAMEOS_DIAG_SET may also name a hand-written layout (mslug, kof97).
        let sets: Vec<&str> = match only.as_deref() {
            Some("mslug") => vec!["mslug"],
            Some("kof97") => vec!["kof97"],
            _ => lgemu_neogeo::neogeo_generated_set_ids().collect(),
        };
        for set in sets {
            if only.as_deref().is_some_and(|only| only != set) {
                continue;
            }
            let result = std::panic::catch_unwind(|| run_neogeo_inbox_product(set, frames, coin));
            match result {
                Ok(Some((drawn, peak))) => {
                    println!("{set}: drawn={drawn} peak={peak:.3}");
                    if drawn <= 20_000 || peak <= 0.01 {
                        weak.push(set);
                    }
                }
                Ok(None) => println!("{set}: missing"),
                Err(_) => {
                    println!("{set}: PANIC");
                    weak.push(set);
                }
            }
        }
        println!("weak/failed: {weak:?}");
    }

    /// Runs one merged-inbox CPS-1 archive through the product path, inserting a
    /// coin at `coin_frame` and pressing start a second later. Returns the most
    /// non-background pixels seen on a sampled frame and the audio peak, or
    /// `None` when the archive is absent. `LANGAMEOS_CPS_TRACE` prints samples
    /// and `LANGAMEOS_CPS_PPM_DIR` writes the sampled frames as PPM files.
    fn run_cps1_inbox_product(set: &str, frames: u32, coin_frame: u32) -> Option<(usize, f32)> {
        let path = product_inbox().join(format!("{set}.zip"));
        if !path.is_file() {
            eprintln!("skip: missing {}", path.display());
            return None;
        }
        let bytes = std::fs::read(&path).expect("read CPS-1 archive");
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let media = parse_cps1_archive(path.as_path(), &mut cursor, bytes.len() as u64)
            .unwrap_or_else(|error| panic!("CPS-1 {set} product parse failed: {error}"));
        assert_eq!(media.board_id(), ArcadeBoardId::CapcomCps1);
        assert_eq!(media.layout_id(), Some(set));
        let mut runtime = media
            .into_runtime()
            .unwrap_or_else(|error| panic!("CPS-1 {set} product runtime failed: {error}"));
        let (mut peak, mut drawn) = (0.0_f32, 0_usize);
        for frame in 1..=frames {
            let mut input = ArcadeCabinetFrameInput::default();
            input.player1.coin = (coin_frame..coin_frame + 6).contains(&frame);
            input.player1.start = (coin_frame + 60..coin_frame + 66).contains(&frame);
            runtime
                .run_frame(input)
                .unwrap_or_else(|error| panic!("CPS-1 {set} product frame {frame}: {error}"));
            peak = runtime
                .drain_audio_samples()
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
            if frame % 60 == 0 {
                let rgba = runtime.framebuffer();
                let first = &rgba[..4];
                let count = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| pixel[..] != *first)
                    .count();
                drawn = drawn.max(count);
                if std::env::var_os("LANGAMEOS_CPS_TRACE").is_some() {
                    eprintln!("{set} frame {frame}: drawn {count} peak {peak}");
                }
                if let Some(dir) = std::env::var_os("LANGAMEOS_CPS_PPM_DIR") {
                    let width = 384;
                    let height = rgba.len() / 4 / width;
                    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
                    for pixel in rgba.as_chunks::<4>().0 {
                        ppm.extend_from_slice(&pixel[..3]);
                    }
                    let file = PathBuf::from(dir).join(format!("{set}_{frame}.ppm"));
                    std::fs::write(file, ppm).expect("write CPS-1 PPM");
                }
            }
        }
        Some((drawn, peak))
    }

    /// Strider ships in the merged inbox with clone ROMs in subdirectories; the
    /// root-exact CPS-B-01/ST24M1 layout boots it through the product path.
    #[test]
    fn product_cps1_strider_boots_with_picture_and_sound_when_inbox_present() {
        let Some((drawn, peak)) = run_cps1_inbox_product("strider", 900, 600) else {
            return;
        };
        assert!(
            drawn > 20_000,
            "attract picture expected, got {drawn} pixels"
        );
        assert!(peak > 0.01, "YM2151/OKI output expected, peak {peak}");
    }

    /// Ghouls'n Ghosts uses the non-uniform DM620 graphics PAL and has no OKI
    /// samples (the region is erased to 0xff), so sound comes from the YM2151.
    #[test]
    fn product_cps1_ghouls_boots_with_picture_and_sound_when_inbox_present() {
        let Some((drawn, peak)) = run_cps1_inbox_product("ghouls", 2400, 2000) else {
            return;
        };
        assert!(
            drawn > 20_000,
            "attract picture expected, got {drawn} pixels"
        );
        assert!(peak > 0.01, "YM2151 output expected, peak {peak}");
    }

    /// Street Fighter II' Champion Edition runs on a 12 MHz "dash" B-board with
    /// the CPS-B-21 default multiplier wiring.
    #[test]
    fn product_cps1_sf2ce_boots_with_picture_and_sound_when_inbox_present() {
        let Some((drawn, peak)) = run_cps1_inbox_product("sf2ce", 1500, 1200) else {
            return;
        };
        assert!(
            drawn > 20_000,
            "attract picture expected, got {drawn} pixels"
        );
        assert!(peak > 0.01, "YM2151/OKI output expected, peak {peak}");
    }

    /// Parent sets whose CPS-1 layouts were generated from the MAME tables boot
    /// through the product path to a drawn attract/game screen with audio. Nemo's
    /// attract is mostly black (title logo ~17k pixels), hence the 10k threshold.
    macro_rules! cps1_generated_product_tests {
        ($($name:ident => $set:literal),* $(,)?) => {
            $(
                #[test]
                fn $name() {
                    let Some((drawn, peak)) = run_cps1_inbox_product($set, 1800, 1500) else {
                        return;
                    };
                    assert!(drawn > 10_000, "{}: picture expected, got {drawn} pixels", $set);
                    assert!(peak > 0.01, "{}: audio expected, peak {peak}", $set);
                }
            )*
        };
    }

    cps1_generated_product_tests! {
        product_cps1_generated_dynwar_boots => "dynwar",
        product_cps1_generated_unsquad_boots => "unsquad",
        product_cps1_generated_mercs_boots => "mercs",
        product_cps1_generated_msword_boots => "msword",
        product_cps1_generated_mtwins_boots => "mtwins",
        product_cps1_generated_nemo_boots => "nemo",
        product_cps1_generated_cawing_boots => "cawing",
        product_cps1_generated_kod_boots => "kod",
        product_cps1_generated_varth_boots => "varth",
        product_cps1_generated_sf2hf_boots => "sf2hf",
        product_cps1_generated_megaman_boots => "megaman",
        product_cps1_generated_pnickj_boots => "pnickj",
        product_cps1_generated_pokonyan_boots => "pokonyan",
        product_cps1_generated_forgottn_boots => "forgottn",
        product_cps1_generated_pang3_boots => "pang3",
        product_cps1_generated_qad_boots => "qad",
        product_cps1_generated_qtono2j_boots => "qtono2j",
    }

    /// Local diagnostic: runs any inbox archive through the unified machine and
    /// writes every 60th frame as PPM. `LANGAMEOS_DIAG_SET` names the zip stem,
    /// `LANGAMEOS_DIAG_FRAMES`/`LANGAMEOS_DIAG_COIN` the frame count and coin
    /// frame (start follows a second later), `LANGAMEOS_DIAG_PPM_DIR` the output.
    #[test]
    #[ignore = "local inbox diagnostic driven by LANGAMEOS_DIAG_* variables"]
    fn diag_inbox_set_frames_to_ppm() {
        let env = |name: &str| std::env::var(name).ok();
        let set = env("LANGAMEOS_DIAG_SET").expect("LANGAMEOS_DIAG_SET");
        let frames: u64 = env("LANGAMEOS_DIAG_FRAMES").map_or(600, |v| v.parse().unwrap());
        let coin: u64 = env("LANGAMEOS_DIAG_COIN").map_or(u64::MAX - 100, |v| v.parse().unwrap());
        let dir = PathBuf::from(env("LANGAMEOS_DIAG_PPM_DIR").expect("LANGAMEOS_DIAG_PPM_DIR"));
        let path = product_inbox().join(format!("{set}.zip"));
        // `LANGAMEOS_DIAG_LOCAL` opens the local diagnostic runtime (for example
        // CPS-2 without the QSound DSP firmware, i.e. silent).
        let mut machine = if env("LANGAMEOS_DIAG_LOCAL").is_some() {
            crate::ArcadeMedia::from_zip(&path)
                .and_then(|media| media.into_local_diagnostic_machine())
        } else {
            crate::ArcadeMachine::from_zip(&path)
        }
        .unwrap_or_else(|error| panic!("{set} admission failed: {error}"));
        let video = machine.board_descriptor().video;
        let mut peak = 0.0_f32;
        for frame in 1..=frames {
            let mut input = ArcadeCabinetFrameInput::default();
            input.player1.coin = (coin..coin + 6).contains(&frame);
            input.player1.start = (coin + 60..coin + 66).contains(&frame);
            machine
                .run_frame(input)
                .unwrap_or_else(|error| panic!("{set} frame {frame}: {error}"));
            peak = machine
                .drain_audio_samples()
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
            if frame % 60 == 0 {
                let rgba = machine.framebuffer();
                let (width, height) = (usize::from(video.width), usize::from(video.height));
                let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
                for pixel in rgba.as_chunks::<4>().0.iter().take(width * height) {
                    ppm.extend_from_slice(&pixel[..3]);
                }
                std::fs::write(dir.join(format!("{set}_{frame}.ppm")), ppm).expect("write PPM");
                eprintln!("{set} frame {frame}: peak {peak} ({width}x{height})");
            }
        }
    }

    #[test]
    fn product_cps2_ssf2_runs_frames_when_inbox_present() {
        let path = product_inbox().join("ssf2.zip");
        if !path.is_file() {
            eprintln!("skip: missing {}", path.display());
            return;
        }
        let bytes = std::fs::read(&path).expect("read ssf2.zip");
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let media = parse_cps2_archive(path.as_path(), &mut cursor, bytes.len() as u64)
            .unwrap_or_else(|error| panic!("CPS-2 product parse failed: {error}"));
        assert_eq!(media.board_id(), ArcadeBoardId::CapcomCps2);
        assert_eq!(media.layout_id(), Some("ssf2"));
        let mut runtime = media
            .into_runtime()
            .unwrap_or_else(|error| panic!("CPS-2 product runtime failed: {error}"));
        for frame in 1..=30 {
            runtime
                .run_frame(ArcadeCabinetFrameInput::default())
                .unwrap_or_else(|error| panic!("CPS-2 product frame {frame}: {error}"));
        }
        assert_eq!(runtime.frame(), 30);
        assert_eq!(runtime.framebuffer().len(), CPS2_EXECUTION_PROBE_RGBA_BYTES);
        eprintln!("ok product cps2 ssf2 30 frames");
    }

    #[test]
    fn product_cps2_vsav_runs_frames_when_inbox_present() {
        let path = product_inbox().join("vsav.zip");
        if !path.is_file() {
            eprintln!("skip: missing {}", path.display());
            return;
        }
        let bytes = std::fs::read(&path).expect("read vsav.zip");
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let media = parse_cps2_archive(path.as_path(), &mut cursor, bytes.len() as u64)
            .unwrap_or_else(|error| panic!("CPS-2 product parse failed: {error}"));
        assert_eq!(media.layout_id(), Some("vsav"));
        let mut runtime = media
            .into_runtime()
            .unwrap_or_else(|error| panic!("CPS-2 product runtime failed: {error}"));
        for frame in 1..=30 {
            runtime
                .run_frame(ArcadeCabinetFrameInput::default())
                .unwrap_or_else(|error| panic!("CPS-2 product frame {frame}: {error}"));
        }
        assert_eq!(runtime.frame(), 30);
        eprintln!("ok product cps2 vsav 30 frames");
    }

    #[test]
    fn registered_selectors_are_mutually_exclusive_for_current_media_shapes() {
        let lgarc = ArcadeArchiveProbe {
            entry_count: 1,
            single_entry: Some(ArcadeArchiveProbeEntry {
                name: "game.lgarc".to_owned(),
                is_dir: false,
            }),
            file_names: vec!["game.lgarc".to_owned()],
        };
        assert_unique_candidate(&lgarc, ArcadeBoardId::LgarcM68kV1);

        let cps1_file_names = lgemu_cps::romdb::SF2_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect::<Vec<_>>();
        let cps1 = ArcadeArchiveProbe {
            entry_count: cps1_file_names.len(),
            single_entry: None,
            file_names: cps1_file_names,
        };
        assert_unique_candidate(&cps1, ArcadeBoardId::CapcomCps1);
    }

    #[test]
    fn cps1_runtime_adapter_requires_strict_layout_and_current_core_support() {
        let missing_layout = Box::new(Cps1MediaBackend(
            developer_cps1_cartridge_with_layout(None),
            None,
        ))
        .into_runtime()
        .err()
        .expect("missing exact-set layout must fail");
        assert!(missing_layout.contains("loader-derived exact-set layout"));

        for set_id in [
            "sf2", "sf2ua", "1941", "1941r1", "1941u", "3wonders", "willow",
        ] {
            Box::new(Cps1MediaBackend(
                developer_cps1_cartridge_with_layout(Some(set_id)),
                None,
            ))
            .into_runtime()
            .unwrap_or_else(|error| {
                panic!("{set_id} must be supported by the current CPS-1 core: {error}")
            });
        }

        for set_id in ["dino", "wof", "wofch", "punisher", "slammast", "mbombrd"] {
            let backend = Box::new(Cps1MediaBackend(
                developer_cps1_cartridge_with_layout(Some(set_id)),
                None,
            ))
            .into_local_diagnostic_runtime()
            .unwrap_or_else(|error| {
                panic!("{set_id} must be supported by the current CPS-1 QSound core: {error}")
            });
            assert_eq!(backend.board_id(), ArcadeBoardId::CapcomCps1);
            assert_eq!(backend.media_layout_id(), Some(set_id));
        }
    }

    fn assert_unique_candidate(probe: &ArcadeArchiveProbe, expected: ArcadeBoardId) {
        let candidates = ARCADE_ARCHIVE_ADAPTERS
            .iter()
            .filter(|adapter| {
                (adapter.select)(Path::new("sf2.zip"), probe) == ArcadeArchiveSelection::Candidate
            })
            .map(|adapter| adapter.board_id)
            .collect::<Vec<_>>();
        assert_eq!(candidates, vec![expected]);
    }

    fn pang3_program_cartridge() -> CpsCartridge {
        let mut cartridge = CpsCartridge::from_program_bytes(&[0; 32]).expect("program image");
        cartridge.layout_id = Some("pang3".to_owned());
        cartridge
    }

    #[test]
    fn cps1_facade_export_import_nvram_round_trips_pang3_cells() {
        let console = CpsConsole::from_cartridge(pang3_program_cartridge())
            .expect("pang3 registered profile must construct");
        let mut machine =
            crate::ArcadeMachine::from_runtime_for_test(Box::new(Cps1RuntimeBackend(console)));
        let erased = machine
            .export_nvram()
            .expect("facade must expose the Pang! 3 B-board 93C46");
        assert_eq!(erased.len(), 128);
        assert!(erased.iter().all(|byte| *byte == 0xff));

        let mut image = erased;
        image[10] = 0xa5;
        image[11] = 0x5a;
        machine.import_nvram(&image).unwrap();
        assert_eq!(machine.export_nvram().as_deref(), Some(image.as_slice()));

        let fresh =
            CpsConsole::from_cartridge(pang3_program_cartridge()).expect("second pang3 console");
        let mut other =
            crate::ArcadeMachine::from_runtime_for_test(Box::new(Cps1RuntimeBackend(fresh)));
        other.import_nvram(&image).unwrap();
        assert_eq!(other.export_nvram(), Some(image.clone()));
        assert!(other.import_nvram(&[0u8; 8]).is_err());
        assert_eq!(other.export_nvram(), Some(image));
    }

    fn rom_free_cps1_machine() -> crate::ArcadeMachine {
        let cartridge = CpsCartridge::from_program_bytes(&[0; 32]).expect("program image");
        let console = CpsConsole::from_cartridge(cartridge).expect("layout-less program console");
        crate::ArcadeMachine::from_runtime_for_test(Box::new(Cps1RuntimeBackend(console)))
    }

    #[test]
    fn cps1_facade_exports_and_sets_three_byte_dip_switches() {
        let mut machine = rom_free_cps1_machine();
        let exported = machine
            .dip_switches()
            .expect("CPS-1 facade must expose the three DIP switch bytes");
        assert_eq!(exported.as_slice(), &[0xff, 0xff, 0xff]);

        machine
            .set_dip_switches(&[0x12, 0x34, 0x56])
            .expect("exact 3-byte DIP image is accepted");
        assert_eq!(
            machine.dip_switches().as_deref(),
            Some([0x12, 0x34, 0x56].as_slice())
        );

        let bus = machine
            .runtime_any_mut_for_test()
            .downcast_mut::<Cps1RuntimeBackend>()
            .expect("ROM-free fixture is a CPS-1 runtime")
            .0
            .cpu()
            .bus();
        assert_eq!(bus.read16(0x80001a), 0x12ff);
        assert_eq!(bus.read16(0x80001c), 0x34ff);
        assert_eq!(bus.read16(0x80001e), 0x56ff);
    }

    #[test]
    fn cps1_facade_set_dip_switches_rejects_illegal_length() {
        let mut machine = rom_free_cps1_machine();
        machine
            .set_dip_switches(&[0x12, 0x34, 0x56])
            .expect("seed image is accepted");

        for bad in [0usize, 2, 4] {
            let error = machine
                .set_dip_switches(&vec![0x00; bad])
                .expect_err("illegal DIP length must be rejected");
            assert!(
                error.contains(&format!("{bad}")) && error.contains("3"),
                "unexpected error for {bad} bytes: {error}"
            );
            assert_eq!(
                machine.dip_switches().as_deref(),
                Some([0x12, 0x34, 0x56].as_slice()),
                "rejected write must leave the live DIP bytes unchanged"
            );
        }
    }

    fn rom_free_cps1_qsound_machine() -> crate::ArcadeMachine {
        let mut cartridge = CpsCartridge::from_program_bytes(&[0; 32]).expect("program image");
        cartridge.layout_id = Some("dino".to_owned());
        cartridge.z80_rom = std::sync::Arc::from(vec![0u8; 0x28_000]);
        cartridge.qsound_samples = std::sync::Arc::from(vec![0u8; 0x20_0000]);
        let key = lgemu_cps::qsound_kabuki_key_for_layout("dino")
            .expect("dino has a reviewed Kabuki key");
        let runtime =
            lgemu_cps::research::cps1_qsound_runtime::Cps1QSoundResearchRuntime::from_verified_cartridge(
                cartridge, key,
            )
            .expect("synthetic dino-sized QSound media is constructible");
        crate::ArcadeMachine::from_runtime_for_test(Box::new(Cps1QSoundRuntimeBackend {
            runtime,
            audio: Vec::new(),
            audio_phase: 0,
        }))
    }

    #[test]
    fn cps1_qsound_facade_exports_and_sets_three_byte_dip_switches() {
        let mut machine = rom_free_cps1_qsound_machine();
        let exported = machine
            .dip_switches()
            .expect("CPS-1 QSound facade must expose the three DIP switch bytes");
        assert_eq!(exported.as_slice(), &[0xff, 0xff, 0xff]);

        machine
            .set_dip_switches(&[0x12, 0x34, 0x56])
            .expect("exact 3-byte DIP image is accepted");
        assert_eq!(
            machine.dip_switches().as_deref(),
            Some([0x12, 0x34, 0x56].as_slice())
        );
    }

    #[test]
    fn cps1_qsound_facade_set_dip_switches_rejects_illegal_length() {
        let mut machine = rom_free_cps1_qsound_machine();
        machine
            .set_dip_switches(&[0x12, 0x34, 0x56])
            .expect("seed image is accepted");

        for bad in [0usize, 2, 4] {
            let error = machine
                .set_dip_switches(&vec![0x00; bad])
                .expect_err("illegal DIP length must be rejected");
            assert!(
                error.contains(&format!("{bad}")) && error.contains("3"),
                "unexpected error for {bad} bytes: {error}"
            );
            assert_eq!(
                machine.dip_switches().as_deref(),
                Some([0x12, 0x34, 0x56].as_slice()),
                "rejected write must leave the live DIP bytes unchanged"
            );
        }
    }

    fn rom_free_system16_machine() -> crate::ArcadeMachine {
        let probe = System16ExecutionProbe::try_new(System16ProductMedia::default())
            .expect("empty System 16A media is runnable");
        crate::ArcadeMachine::from_runtime_for_test(Box::new(System16ProductRuntimeBackend {
            layout_id: "rom-free-system16-dip-fixture".to_owned(),
            probe,
            published: PublishedFrame::placeholder(vec![0; SYSTEM16_PRODUCT_FRAME_RGBA_BYTES]),
            audio_samples: Vec::new(),
            last_pc: 0,
            last_cycles: 0,
        }))
    }

    #[test]
    fn system16_facade_exports_and_sets_two_byte_dip_switches() {
        let mut machine = rom_free_system16_machine();
        let exported = machine
            .dip_switches()
            .expect("System 16 facade must expose the two DIP switch bytes");
        assert_eq!(exported.as_slice(), &[0xff, 0xff]);

        machine
            .set_dip_switches(&[0x12, 0x34])
            .expect("exact 2-byte DIP image is accepted");
        assert_eq!(
            machine.dip_switches().as_deref(),
            Some([0x12, 0x34].as_slice())
        );

        let probe = machine
            .runtime_any_mut_for_test()
            .downcast_mut::<System16ProductRuntimeBackend>()
            .expect("ROM-free fixture is a System 16 runtime")
            .probe
            .main_bus();
        assert_eq!(lgemu_m68k::M68kBus::read8(probe, 0xc4_2001).unwrap(), 0x12);
        assert_eq!(lgemu_m68k::M68kBus::read8(probe, 0xc4_2003).unwrap(), 0x34);
    }

    #[test]
    fn system16_facade_set_dip_switches_rejects_illegal_length() {
        let mut machine = rom_free_system16_machine();
        machine
            .set_dip_switches(&[0x12, 0x34])
            .expect("seed image is accepted");

        for bad in [0usize, 1, 3] {
            let error = machine
                .set_dip_switches(&vec![0x00; bad])
                .expect_err("illegal DIP length must be rejected");
            assert!(
                error.contains(&format!("{bad}")) && error.contains("2"),
                "unexpected error for {bad} bytes: {error}"
            );
            assert_eq!(
                machine.dip_switches().as_deref(),
                Some([0x12, 0x34].as_slice()),
                "rejected write must leave the live DIP bytes unchanged"
            );
        }
    }

    #[test]
    fn system16_input_maps_cabinet_test_and_service_switches() {
        let mapped = system16_input(ArcadeCabinetFrameInput {
            test: true,
            service: true,
            tilt: true,
            ..Default::default()
        });
        assert!(mapped.test && mapped.service);
        let released = system16_input(ArcadeCabinetFrameInput::default());
        assert!(!released.test && !released.service);
    }

    #[test]
    fn cps2_input_maps_cabinet_service_credit() {
        let input = ArcadeCabinetFrameInput {
            service: true,
            ..Default::default()
        };
        assert!(cps2_input(input).service_credit);
        assert!(!cps2_input(ArcadeCabinetFrameInput::default()).service_credit);
    }

    #[test]
    fn standard_cps1_program_image_without_eeprom_rejects_nvram_import() {
        let cartridge = CpsCartridge::from_program_bytes(&[0; 32]).expect("program image");
        let console = CpsConsole::from_cartridge(cartridge).expect("layout-less program console");
        let mut machine =
            crate::ArcadeMachine::from_runtime_for_test(Box::new(Cps1RuntimeBackend(console)));
        assert!(machine.export_nvram().is_none());
        assert!(machine.import_nvram(&[0xff; 128]).is_err());
    }

    fn unique_nvram_bytes(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|index| seed.wrapping_add((index % 251) as u8))
            .collect()
    }

    fn rom_free_neogeo_machine() -> crate::ArcadeMachine {
        let probe = NeoGeoMvsExecutionProbe::rom_free().expect("ROM-free Neo Geo fixture");
        crate::ArcadeMachine::from_runtime_for_test(Box::new(NeoGeoProductRuntimeBackend {
            layout_id: "rom-free-nvram-fixture".to_owned(),
            probe,
            audio: Vec::new(),
            published: PublishedFrame::placeholder(vec![0; MVS_PRODUCT_FRAME_RGBA_BYTES]),
            last_pc: 0,
            last_cycles: 0,
        }))
    }

    #[test]
    fn neogeo_facade_export_import_nvram_roundtrips_sram_card_and_rtc() {
        use lgemu_neogeo::{MVS_MAIN_CPU_SAVE_RAM_BYTES, MVS_MEMORY_CARD_BYTES, NeoGeoMvsRtcTime};

        let mut machine = rom_free_neogeo_machine();
        machine
            .export_nvram()
            .expect("Neo Geo facade must expose LGNEONV1 NVRAM (old stub returned None)");

        let mut source = NeoGeoMvsExecutionProbe::rom_free().expect("source fixture");
        let sram = unique_nvram_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x70);
        let card = unique_nvram_bytes(MVS_MEMORY_CARD_BYTES, 0x71);
        let time: NeoGeoMvsRtcTime = [0x00, 0x14, 0x21, 0x26, 0xb4, 0x26];
        source.load_sram(&sram).unwrap();
        source.load_memory_card(&card).unwrap();
        source.set_rtc_datetime(time, 12_345).unwrap();
        let image = source.export_nvram().unwrap();
        machine
            .import_nvram(&image)
            .expect("import distinctive Neo Geo NVRAM (old stub always failed)");
        let again = machine.export_nvram().expect("re-export");
        assert_eq!(again, image);

        let mut check = NeoGeoMvsExecutionProbe::rom_free().expect("check fixture");
        check.import_nvram(&again).unwrap();
        assert_eq!(check.sram_bytes(), sram.as_slice());
        assert_eq!(check.memory_card_bytes(), card.as_slice());
        assert_eq!(check.rtc_time(), time);
        assert_eq!(check.rtc_second_phase(), 12_345);
    }

    #[test]
    fn neogeo_facade_import_nvram_rejects_illegal_bytes() {
        let mut machine = rom_free_neogeo_machine();
        let original = machine
            .export_nvram()
            .expect("Neo Geo facade must expose LGNEONV1 NVRAM (old stub returned None)");
        assert!(machine.import_nvram(&[]).is_err());
        assert!(machine.import_nvram(&[0xff; 16]).is_err());
        assert!(
            machine
                .import_nvram(&vec![0x5a; lgemu_neogeo::MVS_MAIN_CPU_SAVE_RAM_BYTES])
                .is_err(),
            "raw 64 KiB SRAM without LGNEONV1 header must be rejected"
        );
        let mut bad = original.clone();
        bad[0] ^= 0xff;
        assert!(machine.import_nvram(&bad).is_err());
        assert_eq!(
            machine.export_nvram().expect("unchanged after rejects"),
            original
        );
    }
}
