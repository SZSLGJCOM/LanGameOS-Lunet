//! Unified Arcade board facade.
//!
//! `Arcade` is LanGame's target product platform. Individual hardware families
//! remain independently owned board implementations behind this local facade so
//! their media, timing, input and presentation contracts cannot leak into one
//! another.

#[cfg(test)]
use crate::board_adapter::cps1_input;
use crate::board_adapter::{
    ARCADE_ARCHIVE_ADAPTERS, ArcadeArchiveAdapter, ArcadeArchiveSelection, ArcadeMediaBackend,
    ArcadeRuntimeBackend, Cps1MediaBackend, Cps1RuntimeBackend, LgarcMediaBackend,
    LgarcRuntimeBackend, probe_arcade_archive, registered_adapter_probe_limit,
};
use crate::{
    ArcadeBoardDescriptor, ArcadeBoardId, ArcadeCartridge, ArcadeConsole, ArcadeDisplayRotation,
};
use arcade_set_media::open_pinned_media_file;
use lgemu_cps::{CpsCartridge, CpsConsole};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_REPORTED_ADAPTER_FAILURES: usize = 8;
const MAX_ADAPTER_FAILURE_BYTES: usize = 1_024;
const MAX_ADAPTER_DIAGNOSTIC_BYTES: usize = 8 * 1_024;

struct AdapterFailureDiagnostics {
    attempted_failures: usize,
    details: Vec<String>,
    detail_bytes: usize,
}

impl AdapterFailureDiagnostics {
    fn with_adapter_capacity(adapter_count: usize) -> Self {
        Self {
            attempted_failures: 0,
            details: Vec::with_capacity(adapter_count.min(MAX_REPORTED_ADAPTER_FAILURES)),
            detail_bytes: 0,
        }
    }

    fn record(&mut self, label: &str, error: &str) {
        self.attempted_failures = self.attempted_failures.saturating_add(1);
        if self.details.len() >= MAX_REPORTED_ADAPTER_FAILURES {
            return;
        }

        let separator_bytes = usize::from(!self.details.is_empty()) * 2;
        let remaining_total = MAX_ADAPTER_DIAGNOSTIC_BYTES
            .saturating_sub(self.detail_bytes)
            .saturating_sub(separator_bytes);
        let entry_limit = remaining_total.min(MAX_ADAPTER_FAILURE_BYTES);
        if entry_limit == 0 {
            return;
        }

        let detail = bounded_adapter_failure(label, error, entry_limit);
        if detail.is_empty() {
            return;
        }
        self.detail_bytes = self
            .detail_bytes
            .saturating_add(separator_bytes)
            .saturating_add(detail.len());
        self.details.push(detail);
    }

    fn omitted_failures(&self) -> usize {
        self.attempted_failures.saturating_sub(self.details.len())
    }

    fn render(self) -> String {
        let mut message =
            "arcade archive does not satisfy a registered board media contract".to_owned();
        if self.details.is_empty() {
            message.push_str("; no adapter accepted the bounded archive inventory");
        } else {
            message.push_str("; ");
            message.push_str(&self.details.join("; "));
        }
        let omitted = self.omitted_failures();
        if omitted != 0 {
            message.push_str(&format!("; {omitted} additional adapter failures omitted"));
        }
        message
    }
}

pub(crate) fn board_diagnostic(label: &str, error: &str) -> String {
    bounded_adapter_failure(label, error, MAX_ADAPTER_FAILURE_BYTES)
}

fn bounded_adapter_failure(label: &str, error: &str, max_bytes: usize) -> String {
    let source_bytes = label.len().saturating_add(2).saturating_add(error.len());
    let was_truncated = source_bytes > max_bytes;
    let content_limit = if was_truncated {
        max_bytes.saturating_sub(3)
    } else {
        max_bytes
    };
    let mut output = String::with_capacity(max_bytes);
    push_utf8_prefix(&mut output, label, content_limit);
    push_utf8_prefix(&mut output, ": ", content_limit);
    push_utf8_prefix(&mut output, error, content_limit);
    if was_truncated {
        push_utf8_prefix(&mut output, "...", max_bytes);
    }
    output
}

fn push_utf8_prefix(output: &mut String, value: &str, max_bytes: usize) {
    let remaining = max_bytes.saturating_sub(output.len());
    let mut end = value.len().min(remaining);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    output.push_str(&value[..end]);
}

/// Board-neutral cabinet controls. Boards declare how many action buttons they
/// consume through [`ArcadeBoardDescriptor::input`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcadeCabinetButtons {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub coin: bool,
    pub start: bool,
    pub action1: bool,
    pub action2: bool,
    pub action3: bool,
    pub action4: bool,
    pub action5: bool,
    pub action6: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcadeCabinetFrameInput {
    pub player1: ArcadeCabinetButtons,
    pub player2: ArcadeCabinetButtons,
    /// Player 3 on three- and four-player cabinets; boards with fewer players ignore it.
    #[serde(default)]
    pub player3: ArcadeCabinetButtons,
    /// Player 4 on four-player cabinets; boards with fewer players ignore it.
    #[serde(default)]
    pub player4: ArcadeCabinetButtons,
    /// Cabinet TEST switch (service menu / test mode), not a player button.
    #[serde(default)]
    pub test: bool,
    /// Cabinet SERVICE / service-credit switch.
    #[serde(default)]
    pub service: bool,
    /// Cabinet TILT sensor; boards without a tilt input ignore it.
    #[serde(default)]
    pub tilt: bool,
}

/// Validated media routed to a registered product Arcade board.
pub struct ArcadeMedia {
    inner: Box<dyn ArcadeMediaBackend>,
}

impl fmt::Debug for ArcadeMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArcadeMedia")
            .field("board_id", &self.board_id())
            .finish()
    }
}

impl ArcadeMedia {
    /// Parses a registered product-board image. LGARC accepts a direct `.lgarc`
    /// image; board archives use their own strict loaders.
    ///
    /// Callers still need to check game ownership and match content before joining a room.
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if extension.eq_ignore_ascii_case("lgarc") {
            return ArcadeCartridge::from_rom_path(path).map(Self::from_lgarc_cartridge);
        }
        if extension.eq_ignore_ascii_case("zip") {
            return Self::from_zip(path);
        }
        Err(format!(
            "unsupported Arcade media extension for {}; expected .lgarc or a verified board .zip archive",
            path.display()
        ))
    }

    /// Resolves a registered CPS-1 board from a MAME-compatible set directory.
    ///
    /// The directory is storage compatibility only: the product still enforces
    /// strict CPS-1 registration, validates every registered ROM, and runs the
    /// LanGame-authored CPS-1 core.
    pub fn from_mame_set(media_root: &Path, selected_set_id: &str) -> Result<Self, String> {
        require_cps1_product_board_admission()?;
        CpsCartridge::from_mame_set(media_root, selected_set_id)
            .map(|cartridge| Self::from_cps1_cartridge(cartridge, Some(media_root.to_path_buf())))
    }

    /// Loads one explicitly selected canonical CPS-1 layout from a ZIP archive.
    ///
    /// This is a CPS-1-only product route: it never probes other board
    /// adapters and the archive filename cannot select a different layout.
    /// The layout ID must be its canonical lower-case registry spelling. The
    /// CPS-1 core enforces the full member size, CRC-32, SHA-1, and
    /// load-geometry contract.
    pub fn from_cps1_zip_with_layout(path: &Path, layout_id: &str) -> Result<Self, String> {
        require_cps1_product_board_admission()?;
        CpsCartridge::from_zip_with_layout(path, layout_id).map(|cartridge| {
            Self::from_cps1_cartridge(cartridge, path.parent().map(Path::to_path_buf))
        })
    }

    /// Loads one explicitly selected canonical CPS-1 layout from an
    /// already-open immutable ZIP snapshot.
    ///
    /// `archive_identity` supplies the caller's adjacent firmware directory;
    /// it never participates in layout selection. `layout_id` must name a canonical
    /// lower-case CPS-1 contract. File-backed callers must retain a
    /// deny-write/delete pinned handle through this method; in-memory readers
    /// must remain immutable.
    pub fn from_cps1_zip_reader_with_layout<R: Read + Seek>(
        archive_identity: &Path,
        layout_id: &str,
        reader: R,
        archive_bytes: u64,
    ) -> Result<Self, String> {
        require_cps1_product_board_admission()?;
        CpsCartridge::from_zip_reader_with_layout(
            archive_identity,
            layout_id,
            reader,
            archive_bytes,
        )
        .map(|cartridge| {
            Self::from_cps1_cartridge(cartridge, archive_identity.parent().map(Path::to_path_buf))
        })
    }

    /// Returns every fully validated registered CPS-1 layout in a ZIP archive.
    ///
    /// The result preserves compiled registry order and ignores the archive
    /// filename. Each returned entry has passed the CPS-1 core's full member
    /// size, CRC-32, SHA-1, and load-geometry validation path. No result
    /// authorizes an unregistered board or generic Arcade ZIP.
    pub fn inspect_verified_cps1_zip_layouts(
        path: &Path,
    ) -> Result<Vec<&'static lgemu_cps::romdb::CpsLayout>, String> {
        require_cps1_product_board_admission()?;
        CpsCartridge::inspect_verified_zip_layouts(path)
    }

    /// Returns every fully validated registered CPS-1 layout from an
    /// already-open immutable ZIP snapshot.
    ///
    /// Archive identity is intentionally absent because discovery never uses a
    /// filename hint. File-backed callers must retain a deny-write/delete
    /// pinned handle through this method; in-memory readers must remain
    /// immutable.
    pub fn inspect_verified_cps1_zip_reader_layouts<R: Read + Seek>(
        reader: R,
        archive_bytes: u64,
    ) -> Result<Vec<&'static lgemu_cps::romdb::CpsLayout>, String> {
        require_cps1_product_board_admission()?;
        CpsCartridge::inspect_verified_zip_reader_layouts(reader, archive_bytes)
    }

    /// Parses a strict board-specific ZIP container.
    ///
    /// A valid single-member LGARC archive routes to the LGARC board. Every
    /// other archive is admitted only if its registered board loader validates
    /// a complete board layout. This never routes raw program images or loose
    /// ROM collections through the product facade.
    pub fn from_zip(path: &Path) -> Result<Self, String> {
        let file = open_pinned_media_file(path, "Arcade board archive")?;
        let archive_bytes = file
            .metadata()
            .map_err(|error| {
                format!(
                    "failed to inspect arcade archive {}: {error}",
                    path.display()
                )
            })?
            .len();
        match Self::from_zip_reader_with_adapters(
            path,
            file,
            archive_bytes,
            ARCADE_ARCHIVE_ADAPTERS,
            true,
        ) {
            Ok(machine) => Ok(machine),
            Err(first_error) => {
                if let (Some(parent_dir), Some(stem)) =
                    (path.parent(), path.file_stem().and_then(|s| s.to_str()))
                {
                    let abs_parent = if parent_dir.is_absolute() {
                        parent_dir.to_path_buf()
                    } else {
                        std::fs::canonicalize(parent_dir)
                            .unwrap_or_else(|_| parent_dir.to_path_buf())
                    };
                    if let Ok(machine) =
                        Self::from_mame_set(&abs_parent, &stem.to_ascii_lowercase())
                    {
                        return Ok(machine);
                    }
                }
                Err(first_error)
            }
        }
    }

    /// Parses a strict board-specific ZIP from an already-open snapshot.
    ///
    /// `archive_identity` is only the stable board-layout identity (for example
    /// `sf2.zip`), never a path reopened by this method. This lets callers bind
    /// strict parsing and content hashing to the same captured bytes. File-backed callers must
    /// retain a deny-write/delete pinned handle; in-memory readers must remain immutable.
    pub fn from_zip_reader<R: Read + Seek>(
        archive_identity: &Path,
        reader: R,
        archive_bytes: u64,
    ) -> Result<Self, String> {
        Self::from_zip_reader_with_adapters(
            archive_identity,
            reader,
            archive_bytes,
            ARCADE_ARCHIVE_ADAPTERS,
            false,
        )
    }

    fn from_zip_reader_with_adapters<R: Read + Seek>(
        archive_identity: &Path,
        mut reader: R,
        archive_bytes: u64,
        adapters: &[ArcadeArchiveAdapter],
        _allow_sibling_firmware: bool,
    ) -> Result<Self, String> {
        let max_probe_archive_bytes = registered_adapter_probe_limit(adapters)?;
        reader.seek(SeekFrom::Start(0)).map_err(|error| {
            format!(
                "failed to rewind Arcade archive snapshot {} before bounded selector probe: {error}",
                archive_identity.display()
            )
        })?;
        let probe = probe_arcade_archive(&mut reader, archive_bytes, max_probe_archive_bytes)?;
        let mut diagnostics = AdapterFailureDiagnostics::with_adapter_capacity(adapters.len());
        let mut selected: Option<&ArcadeArchiveAdapter> = None;

        for adapter in adapters {
            if archive_bytes > adapter.max_archive_bytes {
                diagnostics.record(
                    adapter.label,
                    &format!(
                        "archive is {archive_bytes} bytes; board selector limit is {}",
                        adapter.max_archive_bytes
                    ),
                );
                continue;
            }

            match (adapter.select)(archive_identity, &probe) {
                ArcadeArchiveSelection::Candidate => {}
                ArcadeArchiveSelection::Rejected(error) => {
                    diagnostics.record(adapter.label, &error);
                    continue;
                }
            }
            if let Some(previous) = selected {
                return Err(format!(
                    "arcade archive matches multiple registered board selectors: {} ('{}') and {} ('{}')",
                    previous.label, previous.board_id, adapter.label, adapter.board_id
                ));
            }
            selected = Some(adapter);
        }

        let Some(adapter) = selected else {
            return Err(diagnostics.render());
        };
        reader.seek(SeekFrom::Start(0)).map_err(|error| {
            format!(
                "failed to rewind Arcade archive snapshot {} before {} admission: {error}",
                archive_identity.display(),
                adapter.label
            )
        })?;
        let inner = match (adapter.parse)(archive_identity, &mut reader, archive_bytes) {
            Ok(inner) => inner,
            Err(error) => {
                // Keep the selected set's media error even if unrelated selectors
                // have already filled the diagnostic budget.
                return Err(board_diagnostic(adapter.label, &error));
            }
        };
        let media_board_id = inner.board_id();
        if media_board_id != adapter.board_id {
            return Err(format!(
                "Arcade archive adapter {} declared board '{}' but produced media for '{}'",
                adapter.label, adapter.board_id, media_board_id
            ));
        }
        Ok(Self { inner })
    }

    pub fn board_id(&self) -> ArcadeBoardId {
        self.inner.board_id()
    }

    /// Returns the canonical layout selected by the strict board loader.
    /// Filename hints may participate in selecting a layout from a merged
    /// archive, but callers must persist this loader result rather than the
    /// untrusted archive stem.
    pub fn layout_id(&self) -> Option<&str> {
        self.inner.layout_id()
    }

    pub fn board_descriptor(&self) -> &'static ArcadeBoardDescriptor {
        crate::board_descriptor(self.board_id())
    }

    pub fn into_machine(self) -> Result<ArcadeMachine, String> {
        let media_board_id = self.inner.board_id();
        if crate::product_board_descriptor(media_board_id).is_none() {
            return Err(format!(
                "Arcade media backend produced unregistered board '{media_board_id}'"
            ));
        }
        let inner = self.inner.into_runtime()?;
        let runtime_board_id = inner.board_id();
        if runtime_board_id != media_board_id {
            return Err(format!(
                "Arcade media for '{media_board_id}' produced runtime for '{runtime_board_id}'"
            ));
        }
        Ok(ArcadeMachine { inner })
    }

    /// Creates a native board machine for local development diagnostics.
    ///
    /// The exact board media parser still verifies every byte it consumes.
    /// Diagnostics do not create a product library record or advance the
    /// development-acceptance record; they only observe the current core.
    pub fn into_local_diagnostic_machine(self) -> Result<ArcadeMachine, String> {
        let media_board_id = self.inner.board_id();
        if crate::product_board_descriptor(media_board_id).is_none() {
            return Err(format!(
                "Arcade diagnostic media backend produced unregistered board '{media_board_id}'"
            ));
        }
        let inner = self.inner.into_local_diagnostic_runtime()?;
        let runtime_board_id = inner.board_id();
        if runtime_board_id != media_board_id {
            return Err(format!(
                "Arcade diagnostic media for '{media_board_id}' produced runtime for '{runtime_board_id}'"
            ));
        }
        Ok(ArcadeMachine { inner })
    }

    fn from_lgarc_cartridge(cartridge: ArcadeCartridge) -> Self {
        Self {
            inner: Box::new(LgarcMediaBackend(cartridge)),
        }
    }

    fn from_cps1_cartridge(
        cartridge: CpsCartridge,
        firmware_root: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            inner: Box::new(Cps1MediaBackend(cartridge, firmware_root)),
        }
    }
}

fn require_cps1_product_board_admission() -> Result<(), String> {
    if crate::product_board_descriptor(ArcadeBoardId::CapcomCps1).is_none() {
        return Err("CPS-1 is not registered in the product Arcade board catalog".to_owned());
    }
    Ok(())
}

/// A running board behind the local unified Arcade facade.
pub struct ArcadeMachine {
    inner: Box<dyn ArcadeRuntimeBackend>,
}

impl Clone for ArcadeMachine {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }

    /// Forwards to the backend's in-place copy (rollback checkpoints are overwritten every
    /// corrected frame).
    fn clone_from(&mut self, source: &Self) {
        self.inner.clone_from(&source.inner);
    }
}

impl fmt::Debug for ArcadeMachine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArcadeMachine")
            .field("board_id", &self.board_id())
            .field("frame", &self.frame())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeMachineFrameSummary {
    pub board_id: ArcadeBoardId,
    pub frame: u64,
    pub cpu_cycles: u64,
    /// A board-local CPU program counter for headless diagnostic evidence.
    /// It is not a cross-board compatibility identifier.
    pub program_counter: u32,
    pub generated_audio_samples: usize,
    pub guest_instructions: Option<u64>,
    pub executed_instructions: Option<u64>,
}

impl ArcadeMachine {
    /// Validates registered product Arcade media and creates a local board machine.
    pub fn from_path(path: &Path) -> Result<Self, String> {
        ArcadeMedia::from_path(path)?.into_machine()
    }

    /// Creates only a LanGame-authored LGARC board machine.
    pub fn from_lgarc_path(path: &Path) -> Result<Self, String> {
        let cartridge = ArcadeCartridge::from_path(path)?;
        let inner = ArcadeConsole::from_cartridge(cartridge)?;
        Ok(Self {
            inner: Box::new(LgarcRuntimeBackend(inner)),
        })
    }

    /// Validates a registered board ZIP container and creates a local board machine.
    pub fn from_zip(path: &Path) -> Result<Self, String> {
        ArcadeMedia::from_zip(path)?.into_machine()
    }

    /// Loads one explicitly selected canonical CPS-1 layout from a ZIP archive
    /// and creates its local board machine.
    pub fn from_cps1_zip_with_layout(path: &Path, layout_id: &str) -> Result<Self, String> {
        ArcadeMedia::from_cps1_zip_with_layout(path, layout_id)?.into_machine()
    }

    /// Builds a strict CPS-1 machine for a local development diagnostic.
    ///
    /// This shares the player-facing media and current-profile checks. Its
    /// result is diagnostic evidence only: it must not advance development
    /// acceptance, publish a compatibility claim, or create a LINK room.
    pub(crate) fn from_cps1_zip_with_layout_for_local_diagnostics(
        path: &Path,
        layout_id: &str,
    ) -> Result<Self, String> {
        ArcadeMedia::from_cps1_zip_with_layout(path, layout_id)?.into_local_diagnostic_machine()
    }

    /// Loads one explicitly selected canonical CPS-1 layout from an
    /// already-open immutable ZIP snapshot and creates its local board machine.
    pub fn from_cps1_zip_reader_with_layout<R: Read + Seek>(
        archive_identity: &Path,
        layout_id: &str,
        reader: R,
        archive_bytes: u64,
    ) -> Result<Self, String> {
        ArcadeMedia::from_cps1_zip_reader_with_layout(
            archive_identity,
            layout_id,
            reader,
            archive_bytes,
        )
        .and_then(ArcadeMedia::into_machine)
    }

    /// Constructs the registered LGARC board from an in-memory, fully validated
    /// image. This is useful for deterministic fixtures.
    pub fn from_lgarc_bytes(image: &[u8]) -> Result<Self, String> {
        let cartridge = ArcadeCartridge::from_rom_bytes(image)?;
        let inner = ArcadeConsole::from_cartridge(cartridge)?;
        Ok(Self {
            inner: Box::new(LgarcRuntimeBackend(inner)),
        })
    }

    /// Consumes the machine for the local LGARC development netplay harness.
    /// Product LINK room ownership remains outside this core.
    pub fn into_lgarc_development_console(self) -> Result<ArcadeConsole, String> {
        let board_id = self.board_id();
        if board_id != ArcadeBoardId::LgarcM68kV1 {
            return Err(format!(
                "{board_id} cannot be consumed by the LGARC-only development netplay harness"
            ));
        }
        self.inner
            .into_any()
            .downcast::<LgarcRuntimeBackend>()
            .map(|backend| backend.0)
            .map_err(|_| "LGARC runtime adapter identity was internally inconsistent".to_owned())
    }

    /// Transfers only a strictly loaded CPS-1 board into its typed room rollback owner.
    pub fn into_cps1_room_console(self) -> Result<CpsConsole, String> {
        if self.board_id() != ArcadeBoardId::CapcomCps1 {
            return Err("CPS-1 room runtime requires the CPS-1 board adapter".to_owned());
        }
        self.inner
            .into_any()
            .downcast::<Cps1RuntimeBackend>()
            .map(|backend| backend.0)
            .map_err(|_| "CPS-1 runtime adapter identity was internally inconsistent".to_owned())
    }

    pub fn board_id(&self) -> ArcadeBoardId {
        self.inner.board_id()
    }

    pub fn board_descriptor(&self) -> &'static ArcadeBoardDescriptor {
        crate::board_descriptor(self.board_id())
    }

    pub fn game_title(&self) -> &str {
        self.inner.game_title()
    }

    /// The loaded sound board can differ from the hardware family's default.
    /// Consumers use this contract for PCM channel count and timestamp cadence.
    pub fn audio_spec(&self) -> crate::ArcadeAudioSpec {
        self.inner.audio_spec()
    }

    /// Returns the strict loader-derived media layout when the selected board
    /// defines one. LGARC has a single image contract and therefore no layout
    /// identifier; CPS-1 exposes only the layout accepted during archive
    /// validation.
    pub fn media_layout_id(&self) -> Option<&str> {
        self.inner.media_layout_id()
    }

    /// Returns layout-owned presentation metadata while preserving the raw
    /// board framebuffer returned by [`Self::framebuffer`].
    pub fn display_rotation(&self) -> ArcadeDisplayRotation {
        self.inner.display_rotation()
    }

    /// Presented width and height after [`Self::display_rotation`].
    ///
    /// This matches [`crate::ArcadePresentation::displayed_extent`] for the
    /// same machine. The raw board framebuffer returned by
    /// [`Self::framebuffer`] keeps its native size.
    pub fn display_size(&self) -> (u32, u32) {
        self.inner.display_size()
    }

    pub fn frame(&self) -> u64 {
        self.inner.frame()
    }

    pub fn cpu_cycles(&self) -> u64 {
        self.inner.cpu_cycles()
    }

    /// Returns a diagnostic-only program counter from the selected board CPU.
    /// Callers must not compare it across board families.
    pub fn diagnostic_program_counter(&self) -> u32 {
        self.inner.diagnostic_program_counter()
    }

    pub fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_checked_frame(input, true)
    }

    /// Runs one frame with the timing, interrupts and audio of [`Self::run_frame`] but without
    /// composing video; [`Self::framebuffer`] keeps the previously published frame. Rollback
    /// re-simulation uses it for corrected frames that are never presented. CPS-2 and Neo Geo
    /// skip composition; other boards run a normal frame.
    pub fn run_frame_without_presentation(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_checked_frame(input, false)
    }

    fn run_checked_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
        present: bool,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let runtime_board_id = self.inner.board_id();
        if crate::product_board_descriptor(runtime_board_id).is_none() {
            return Err(format!(
                "Arcade runtime backend produced unregistered board '{runtime_board_id}'"
            ));
        }
        let summary = if present {
            self.inner.run_frame(input)?
        } else {
            self.inner.run_frame_without_presentation(input)?
        };
        let board_id_after_frame = self.inner.board_id();
        if board_id_after_frame != runtime_board_id {
            return Err(format!(
                "Arcade runtime board identity changed from '{runtime_board_id}' to '{board_id_after_frame}' while running a frame"
            ));
        }
        if summary.board_id != runtime_board_id {
            return Err(format!(
                "Arcade runtime for '{runtime_board_id}' produced a frame summary for '{}'",
                summary.board_id
            ));
        }
        Ok(summary)
    }

    pub fn framebuffer(&self) -> &[u8] {
        self.inner.framebuffer()
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.inner.drain_audio_samples()
    }

    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        self.inner.save_state()
    }

    pub fn load_state(&mut self, state: &[u8]) -> Result<(), String> {
        self.inner.load_state(state)
    }

    /// Core emulation state that room peers digest (`langameos.{cps2,neogeo}.room-state.v1`):
    /// the save state without the published framebuffer, composed pixels, render reports or
    /// undrained PCM. Local save states keep those; this image is never loaded. Boards without
    /// a room rollback runtime return an error.
    pub fn room_state_image(&self) -> Result<Vec<u8>, String> {
        self.inner.room_state_image()
    }

    /// Identity of runtime-selected system firmware (Neo Geo BIOS, or the QSound DSP table
    /// source on CPS-1 QSound and CPS-2). Room peers compare it before their initial state so a
    /// BIOS or QSound mode mismatch is reported as such.
    pub fn system_firmware_identity(&self) -> Option<[u8; 32]> {
        self.inner.system_firmware_identity()
    }

    /// Diagnostics: whether the QSound DSP runs the DL-1425 firmware tables or the builtin
    /// tables. `None` for boards without QSound and for silent diagnostic runtimes.
    pub fn qsound_mode(&self) -> Option<lgemu_cps2::Cps2QSoundMode> {
        self.inner.qsound_mode()
    }

    /// Persistent board NVRAM (EEPROM / battery SRAM / memory card) for a host
    /// battery-save directory. `None` when the loaded set has no such store, or
    /// when the core does not yet expose one.
    pub fn export_nvram(&self) -> Option<Vec<u8>> {
        self.inner.export_nvram()
    }

    /// Restores a previously exported NVRAM image onto this machine.
    pub fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.inner.import_nvram(bytes)
    }

    /// Current cabinet DIP switch bytes. `None` when this board does not
    /// expose a DIP aperture.
    pub fn dip_switches(&self) -> Option<Vec<u8>> {
        self.inner.dip_switches()
    }

    /// Replaces cabinet DIP switches. Boards without a DIP aperture, or an
    /// image of the wrong length, reject the write and leave the live bytes
    /// unchanged.
    pub fn set_dip_switches(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.inner.set_dip_switches(bytes)
    }

    pub(crate) fn cps1_console_mut(&mut self) -> Result<&mut CpsConsole, String> {
        self.inner
            .as_any_mut()
            .downcast_mut::<Cps1RuntimeBackend>()
            .map(|backend| &mut backend.0)
            .ok_or_else(|| "SF2 playability evidence requires a CPS-1 machine".to_owned())
    }

    #[cfg(test)]
    pub(crate) fn from_runtime_for_test(inner: Box<dyn ArcadeRuntimeBackend>) -> Self {
        Self { inner }
    }

    #[cfg(test)]
    pub(crate) fn runtime_any_mut_for_test(&mut self) -> &mut dyn std::any::Any {
        self.inner.as_any_mut()
    }

    #[cfg(test)]
    pub(crate) fn system16_probe(&mut self) -> Option<&lgemu_system16::System16ExecutionProbe> {
        self.inner
            .as_any_mut()
            .downcast_mut::<crate::board_adapter::System16ProductRuntimeBackend>()
            .map(|backend| &backend.probe)
    }
}

#[cfg(test)]
mod tests;
