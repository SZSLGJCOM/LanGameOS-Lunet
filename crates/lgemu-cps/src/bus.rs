use crate::boot_probe::MmioProbeState;
use crate::cartridge::CpsCartridge;
use crate::eeprom::{Eeprom93C46, Eeprom93C46Organization};
use crate::gfx::Gfx;
#[cfg(test)]
use crate::gfx::{
    CpsResearch1941DirectCodeRenderSnapshot, CpsResearch1941PixelLayout,
    CpsResearchScrollPalettePixel, CpsResearchVideoDecodeSnapshot,
};
use crate::joypad::InputState;
#[cfg(test)]
use crate::research::cps1_1941::Cps1ResearchRuntimeProbeCartridge;
use crate::research::cps1_qsound::{
    Cps1QSoundMainboardResearch, Cps1QSoundMainboardState, Cps1QSoundSharedRam,
};
use crate::romdb::{CpsEepromProfile, CpsExtraButtonProfile, runtime_profile_for_layout};
use r68k::ram::{ADDRBUS_MASK, AddressBus, AddressSpace};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

pub(crate) const RAM_SIZE: usize = 0x10000;
pub(crate) const PALETTE_SIZE: usize = 0x1800;

const CPS_A_START: u32 = 0x800100;
const CPS_A_END: u32 = 0x80013f;
const CPS_B_START: u32 = 0x800140;
const CPS_B_END: u32 = 0x80017f;
const GFX_RAM_START: u32 = 0x900000;
const GFX_RAM_END: u32 = 0x92ffff;
const MAIN_RAM_START: u32 = 0xff0000;
const MAIN_RAM_END: u32 = 0xffffff;
/// Program ROM is only served below the first MMIO window (`read8` checks the input ports,
/// CPS-A/B and graphics RAM before ROM).
const PROGRAM_ROM_WINDOW_END: u32 = 0x800000;
const CPS_A_PALETTE_BASE: u8 = 0x0a;

#[cfg(test)]
const RESEARCH_VIDEO_TRACE_EVENT_CAPACITY: usize = 192;
#[cfg(test)]
const RESEARCH_PALETTE_PAGE_COUNT: usize = 6;

/// The CPS register domain that accepted a test-only video trace write.
///
/// This is deliberately restricted to the test build: it describes local research observations,
/// not an emulated device contract or an externally selectable debugging surface.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CpsResearchVideoRegisterDomain {
    CpsA,
    CpsB,
}

/// A bounded, aggregate-only local video observation.
///
/// Palette events retain register values and nonzero-byte counts only. They never retain palette
/// or ROM byte contents.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CpsResearchVideoTraceEvent {
    RegisterWrite {
        frame: u64,
        sequence: u64,
        domain: CpsResearchVideoRegisterDomain,
        address: u32,
        register: u8,
        width_bytes: u8,
        value: u16,
        mirrored_register: Option<u8>,
    },
    PaletteCopy {
        frame: u64,
        sequence: u64,
        raw_palette_base: u16,
        palette_control: u16,
        source_offset: usize,
        source_len: usize,
        palette_page_nonzero_bytes: [u16; RESEARCH_PALETTE_PAGE_COUNT],
        source_window_writes_since_previous_copy: u64,
    },
}

/// Snapshot of the test-only CPS video trace.
///
/// The event vector keeps the first bounded sequence; aggregate counters preserve the fact that
/// additional qualifying operations occurred after the bound. It is never part of a machine
/// snapshot, rollback state, or serialized save state.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CpsResearchVideoTraceSnapshot {
    pub(crate) events: Vec<CpsResearchVideoTraceEvent>,
    pub(crate) total_register_writes: u64,
    pub(crate) total_palette_copies: u64,
    pub(crate) total_palette_source_window_writes: u64,
    pub(crate) dropped_event_count: u64,
}

#[cfg(test)]
#[derive(Debug, Clone)]
struct CpsResearchVideoTraceRecorder {
    current_frame: u64,
    next_sequence: u64,
    events: Vec<CpsResearchVideoTraceEvent>,
    total_register_writes: u64,
    total_palette_copies: u64,
    total_palette_source_window_writes: u64,
    source_window_writes_since_previous_copy: u64,
    palette_source_window: Option<(usize, usize)>,
    dropped_event_count: u64,
}

#[cfg(test)]
impl Default for CpsResearchVideoTraceRecorder {
    fn default() -> Self {
        Self {
            current_frame: 0,
            next_sequence: 0,
            events: Vec::with_capacity(RESEARCH_VIDEO_TRACE_EVENT_CAPACITY),
            total_register_writes: 0,
            total_palette_copies: 0,
            total_palette_source_window_writes: 0,
            source_window_writes_since_previous_copy: 0,
            palette_source_window: None,
            dropped_event_count: 0,
        }
    }
}

#[cfg(test)]
impl CpsResearchVideoTraceRecorder {
    fn set_frame(&mut self, frame: u64) {
        self.current_frame = frame;
    }

    fn record_register_write(
        &mut self,
        domain: CpsResearchVideoRegisterDomain,
        address: u32,
        register: u8,
        width_bytes: u8,
        value: u16,
        mirrored_register: Option<u8>,
    ) {
        self.total_register_writes = self.total_register_writes.saturating_add(1);
        let sequence = self.next_sequence();
        self.push_event(CpsResearchVideoTraceEvent::RegisterWrite {
            frame: self.current_frame,
            sequence,
            domain,
            address,
            register,
            width_bytes,
            value,
            mirrored_register,
        });
    }

    fn record_palette_copy(
        &mut self,
        raw_palette_base: u16,
        palette_control: u16,
        source_offset: usize,
        source_len: usize,
        palette_page_nonzero_bytes: [u16; RESEARCH_PALETTE_PAGE_COUNT],
    ) {
        self.total_palette_copies = self.total_palette_copies.saturating_add(1);
        let sequence = self.next_sequence();
        self.push_event(CpsResearchVideoTraceEvent::PaletteCopy {
            frame: self.current_frame,
            sequence,
            raw_palette_base,
            palette_control,
            source_offset,
            source_len,
            palette_page_nonzero_bytes,
            source_window_writes_since_previous_copy: self.source_window_writes_since_previous_copy,
        });
        self.palette_source_window = Some((source_offset, source_len));
        self.source_window_writes_since_previous_copy = 0;
    }

    fn record_palette_source_write(&mut self, offset: usize) {
        let Some((source_offset, source_len)) = self.palette_source_window else {
            return;
        };
        let source_end = source_offset.saturating_add(source_len);
        if (source_offset..source_end).contains(&offset) {
            self.total_palette_source_window_writes =
                self.total_palette_source_window_writes.saturating_add(1);
            self.source_window_writes_since_previous_copy = self
                .source_window_writes_since_previous_copy
                .saturating_add(1);
        }
    }

    fn into_snapshot(self) -> CpsResearchVideoTraceSnapshot {
        CpsResearchVideoTraceSnapshot {
            events: self.events,
            total_register_writes: self.total_register_writes,
            total_palette_copies: self.total_palette_copies,
            total_palette_source_window_writes: self.total_palette_source_window_writes,
            dropped_event_count: self.dropped_event_count,
        }
    }

    fn next_sequence(&mut self) -> u64 {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        sequence
    }

    fn push_event(&mut self, event: CpsResearchVideoTraceEvent) {
        if self.events.len() == RESEARCH_VIDEO_TRACE_EVENT_CAPACITY {
            self.dropped_event_count = self.dropped_event_count.saturating_add(1);
            return;
        }
        self.events.push(event);
    }
}

/// Closed CPS-B behavior overlays for isolated hardware research.
///
/// This deliberately carries no address or value payload: product code cannot use it as an
/// arbitrary MMIO mapper. New variants require a named, reviewed hardware observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum CpsBResearchOverlay {
    None,
    /// Replays only three observed early 1941 CPS-B behaviors:
    ///
    /// - read word `0x20` as `0x0005`; and
    /// - mirror writes at word `0x28` into the existing B11 layer-control word `0x26`; and
    /// - mirror writes at word `0x32` into the existing B11 palette-control word `0x30`.
    ///
    /// It is intentionally not a claim that the entire 1941 board register map is implemented.
    Research1941InitialBoardVideoSetup,
}

impl CpsBResearchOverlay {
    fn read_byte(self, register: u8) -> Option<u8> {
        match (self, register) {
            (Self::Research1941InitialBoardVideoSetup, 0x20) => Some(0x00),
            (Self::Research1941InitialBoardVideoSetup, 0x21) => Some(0x05),
            _ => None,
        }
    }

    fn mirror_write_register(self, register: u8) -> Option<u8> {
        match (self, register) {
            (Self::Research1941InitialBoardVideoSetup, 0x28) => Some(0x26),
            (Self::Research1941InitialBoardVideoSetup, 0x29) => Some(0x27),
            (Self::Research1941InitialBoardVideoSetup, 0x32) => Some(0x30),
            (Self::Research1941InitialBoardVideoSetup, 0x33) => Some(0x31),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpsBusRuntime {
    pub ram: Vec<u8>,
    pub palette: Vec<u8>,
    pub gfx: Gfx,
    pub input: InputState,
    pub vblank: bool,
    pub sound_latch: u8,
    pub sound_latch2: u8,
    pub sound_latch_pending: bool,
    pub sound_latch2_pending: bool,
    pub dip_switches: [u8; 3],
    pub mmio_probe: MmioProbeState,
}

/// Pang! 3 Mach215 EEPROM window (MAME `0x80017a`): DO/DI, CLK and CS on the low byte.
const CPS_B_EEPROM_REGISTER: u8 = 0x3a;
const CPS_B_EEPROM_DATA_BYTE: u8 = 0x3b;

#[derive(Debug)]
pub struct CpsBus {
    cartridge: Arc<CpsCartridge>,
    ram: Vec<u8>,
    palette: Vec<u8>,
    gfx: Gfx,
    cps_b_research_overlay: CpsBResearchOverlay,
    input: InputState,
    vblank: bool,
    sound_latch: u8,
    sound_latch2: u8,
    sound_latch_pending: bool,
    sound_latch2_pending: bool,
    dip_switches: [u8; 3],
    /// Cabinet button wiring derived from the verified layout at construction; never from a
    /// save file.
    button_wiring: CpsExtraButtonProfile,
    /// Pang! 3 B-board EEPROM behind the Mach215 at CPS-B register 0x3a. Its contents are
    /// non-volatile and are not part of `CpsBusRuntime`; restoring a state keeps the cells and
    /// ends any serial transaction in flight.
    cps_b_eeprom: Option<Eeprom93C46>,
    /// Present only on the closed QSound research construction path. Standard
    /// CPS-1 buses and all product save-state paths keep this absent.
    qsound_research: Option<Cps1QSoundMainboardResearch>,
    mmio_probe: RefCell<MmioProbeState>,
    /// Diagnostic guest-read counters; excluded from execution/save-state identity.
    input_reads: Cell<[u64; 3]>,
    #[cfg(test)]
    research_video_trace: Option<CpsResearchVideoTraceRecorder>,
}

impl Clone for CpsBus {
    fn clone(&self) -> Self {
        Self {
            cartridge: Arc::clone(&self.cartridge),
            ram: self.ram.clone(),
            palette: self.palette.clone(),
            gfx: self.gfx.clone(),
            cps_b_research_overlay: self.cps_b_research_overlay,
            input: self.input.clone(),
            vblank: self.vblank,
            sound_latch: self.sound_latch,
            sound_latch2: self.sound_latch2,
            sound_latch_pending: self.sound_latch_pending,
            sound_latch2_pending: self.sound_latch2_pending,
            dip_switches: self.dip_switches,
            button_wiring: self.button_wiring,
            cps_b_eeprom: self.cps_b_eeprom.clone(),
            qsound_research: self
                .qsound_research
                .as_ref()
                .map(Cps1QSoundMainboardResearch::detached_copy),
            mmio_probe: RefCell::new(self.mmio_probe.borrow().clone()),
            input_reads: Cell::new(self.input_reads.get()),
            #[cfg(test)]
            research_video_trace: self.research_video_trace.clone(),
        }
    }
}

impl CpsBusRuntime {
    pub fn validate_dimensions(&self) -> Result<(), String> {
        if self.ram.len() != RAM_SIZE || self.palette.len() != PALETTE_SIZE {
            return Err("CPS save state has invalid bus memory dimensions".to_owned());
        }
        self.gfx.validate_dimensions()?;
        self.mmio_probe.validate()?;
        Ok(())
    }
}

impl CpsBus {
    pub fn new(cartridge: impl Into<Arc<CpsCartridge>>) -> Self {
        Self::new_with_research_overlay(cartridge, CpsBResearchOverlay::None)
    }

    /// Constructs an isolated test bus with one of the reviewed CPS-B research overlays.
    ///
    /// Production code can only call [`Self::new`]. The generic test constructor remains local
    /// to crate tests that exercise the closed overlay's bus behavior.
    #[cfg(test)]
    fn new_with_cps_b_research_overlay(
        cartridge: impl Into<Arc<CpsCartridge>>,
        cps_b_research_overlay: CpsBResearchOverlay,
    ) -> Self {
        Self::new_with_research_overlay(cartridge, cps_b_research_overlay)
    }

    /// Constructs the closed overlay only from a 1941 research capability.
    #[cfg(test)]
    pub(crate) fn new_cps1_1941_research_runtime_probe(
        cartridge: &Cps1ResearchRuntimeProbeCartridge,
    ) -> Self {
        let mut bus = Self::new_with_research_overlay(
            cartridge.cartridge(),
            CpsBResearchOverlay::Research1941InitialBoardVideoSetup,
        );
        // The test-only GFX board owns the B-05 register map directly. The closed overlay remains
        // a construction-time boundary for research save and rollback state; its B11 mirror slots
        // are not read by the B-05 renderer.
        bus.gfx = Gfx::new_cps1_1941_research();
        bus
    }

    /// Constructs the QSound-only main-board map for the closed board research runtime.
    ///
    /// This is intentionally crate-private: callers must create the matching Kabuki Z80 and
    /// shared Q-RAM through `research::cps1_qsound`, and product construction remains on
    /// [`Self::new`].
    pub(crate) fn new_cps1_qsound_research_runtime(
        cartridge: Arc<CpsCartridge>,
        qsound_research: Cps1QSoundMainboardResearch,
    ) -> Self {
        let mut bus = Self::new_with_research_overlay(cartridge, CpsBResearchOverlay::None);
        bus.qsound_research = Some(qsound_research);
        bus
    }

    fn new_with_research_overlay(
        cartridge: impl Into<Arc<CpsCartridge>>,
        cps_b_research_overlay: CpsBResearchOverlay,
    ) -> Self {
        let cartridge = cartridge.into();
        let runtime_profile = runtime_profile_for_layout(cartridge.layout_id.as_deref());
        let gfx = Gfx::new_for_profile(runtime_profile.video);
        let dip_switches = runtime_profile.dip_switches;
        Self {
            cartridge,
            ram: vec![0; RAM_SIZE],
            palette: vec![0; PALETTE_SIZE],
            gfx,
            cps_b_research_overlay,
            input: InputState::new(),
            vblank: false,
            sound_latch: 0,
            sound_latch2: 0,
            sound_latch_pending: false,
            sound_latch2_pending: false,
            dip_switches,
            button_wiring: runtime_profile.input.extra_buttons,
            cps_b_eeprom: matches!(
                runtime_profile.eeprom,
                CpsEepromProfile::Eeprom93C46SixteenBitOnCpsB
            )
            .then(|| Eeprom93C46::new(Eeprom93C46Organization::SixteenBit)),
            qsound_research: None,
            mmio_probe: RefCell::new(MmioProbeState::default()),
            input_reads: Cell::new([0; 3]),
            #[cfg(test)]
            research_video_trace: None,
        }
    }

    pub fn mmio_probe_snapshot(&self) -> MmioProbeState {
        self.mmio_probe.borrow().clone()
    }

    /// Actual reads of the two packed controller bytes and the system/coin port.
    pub fn input_read_counts(&self) -> [u64; 3] {
        self.input_reads.get()
    }

    /// Persistent board EEPROM cell image for host NVRAM files.
    ///
    /// Pang! 3 (16-bit CPS-B 93C46) and the closed QSound research path (8-bit
    /// D-board 93C46) each export 128 bytes. Sets without a board EEPROM
    /// return `None`.
    pub fn export_nvram(&self) -> Option<Vec<u8>> {
        if let Some(eeprom) = &self.cps_b_eeprom {
            return Some(eeprom.export_cell_image());
        }
        self.qsound_research
            .as_ref()
            .map(Cps1QSoundMainboardResearch::export_nvram)
    }

    /// Restores a previously exported EEPROM cell image and returns the serial
    /// interface to idle. Sets without a board EEPROM are rejected.
    pub fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        if let Some(eeprom) = &mut self.cps_b_eeprom {
            return eeprom.import_cell_image(bytes);
        }
        if let Some(qsound) = &mut self.qsound_research {
            return qsound.import_nvram(bytes);
        }
        Err("this CPS-1 set has no board EEPROM".to_owned())
    }

    /// Current DSWA / DSWB / DSWC bytes, as the 68000 reads them at
    /// `0x80001A`, `0x80001C` and `0x80001E`.
    pub const fn dip_switches(&self) -> [u8; 3] {
        self.dip_switches
    }

    /// Replaces the three cabinet DIP switch bytes. The next port read
    /// observes the new values. Save-state already carries this field inside
    /// [`CpsBusRuntime`]; this is not a new archive format.
    pub fn set_dip_switches(&mut self, switches: [u8; 3]) {
        self.dip_switches = switches;
    }

    pub fn clear_mmio_probe(&mut self) {
        self.mmio_probe.get_mut().clear();
    }

    /// Returns aggregate shared Q-RAM traffic for the closed QSound research
    /// board. Normal CPS buses have no such device and therefore return
    /// `None`; this deliberately exposes no Q-RAM payload or product API.
    pub(crate) fn qsound_research_observation(
        &self,
    ) -> Option<crate::research::cps1_qsound::Cps1QSoundSharedRamObservation> {
        self.qsound_research
            .as_ref()
            .map(Cps1QSoundMainboardResearch::shared_ram_observation)
    }

    /// Q-RAM handle of the QSound main board; `None` on standard buses.
    pub(crate) fn qsound_shared_ram(&self) -> Option<Cps1QSoundSharedRam> {
        self.qsound_research
            .as_ref()
            .map(Cps1QSoundMainboardResearch::shared_ram_handle)
    }

    /// Board state of a QSound bus: the ordinary bus runtime plus Q-RAM,
    /// player-3 latch and EEPROM. Standard buses are rejected.
    pub(crate) fn qsound_board_snapshot(
        &self,
    ) -> Result<(CpsBusRuntime, Cps1QSoundMainboardState), String> {
        let qsound = self
            .qsound_research
            .as_ref()
            .ok_or("CPS-1 bus has no QSound main board")?;
        Ok((self.unchecked_runtime_snapshot(), qsound.export_state()))
    }

    /// Restores [`Self::qsound_board_snapshot`] after validating every part,
    /// so a rejected state leaves the bus untouched.
    pub(crate) fn restore_qsound_board(
        &mut self,
        runtime: &CpsBusRuntime,
        mainboard: &Cps1QSoundMainboardState,
    ) -> Result<(), String> {
        if self.qsound_research.is_none() {
            return Err("CPS-1 bus has no QSound main board".to_owned());
        }
        runtime.validate_dimensions()?;
        self.validate_runtime_profile(runtime)?;
        Cps1QSoundMainboardResearch::validate_state(mainboard)?;
        if let Some(qsound) = &mut self.qsound_research {
            qsound.import_state(mainboard)?;
        }
        self.copy_runtime(runtime);
        Ok(())
    }

    pub fn runtime_snapshot(&self) -> CpsBusRuntime {
        self.require_snapshot_capable_bus();
        self.unchecked_runtime_snapshot()
    }

    fn unchecked_runtime_snapshot(&self) -> CpsBusRuntime {
        CpsBusRuntime {
            ram: self.ram.clone(),
            palette: self.palette.clone(),
            gfx: self.gfx.clone(),
            input: self.input.clone(),
            vblank: self.vblank,
            sound_latch: self.sound_latch,
            sound_latch2: self.sound_latch2,
            sound_latch_pending: self.sound_latch_pending,
            sound_latch2_pending: self.sound_latch2_pending,
            dip_switches: self.dip_switches,
            mmio_probe: self.mmio_probe.borrow().clone(),
        }
    }

    pub fn restore_runtime(&mut self, runtime: CpsBusRuntime) {
        self.require_snapshot_capable_bus();
        self.end_cps_b_eeprom_transaction();
        self.ram = runtime.ram;
        self.palette = runtime.palette;
        self.gfx = runtime.gfx;
        self.input = runtime.input;
        self.vblank = runtime.vblank;
        self.sound_latch = runtime.sound_latch;
        self.sound_latch2 = runtime.sound_latch2;
        self.sound_latch_pending = runtime.sound_latch_pending;
        self.sound_latch2_pending = runtime.sound_latch2_pending;
        self.dip_switches = runtime.dip_switches;
        *self.mmio_probe.borrow_mut() = runtime.mmio_probe;
    }

    fn copy_runtime(&mut self, runtime: &CpsBusRuntime) {
        self.end_cps_b_eeprom_transaction();
        self.ram.clone_from(&runtime.ram);
        self.palette.clone_from(&runtime.palette);
        self.gfx.copy_state_from(&runtime.gfx);
        self.input = runtime.input.clone();
        self.vblank = runtime.vblank;
        self.sound_latch = runtime.sound_latch;
        self.sound_latch2 = runtime.sound_latch2;
        self.sound_latch_pending = runtime.sound_latch_pending;
        self.sound_latch2_pending = runtime.sound_latch2_pending;
        self.dip_switches = runtime.dip_switches;
        self.mmio_probe.borrow_mut().copy_from(&runtime.mmio_probe);
    }

    pub(crate) fn validate_cps_b_research_overlay(
        &self,
        cps_b_research_overlay: CpsBResearchOverlay,
    ) -> Result<(), String> {
        if cps_b_research_overlay != self.cps_b_research_overlay {
            return Err(
                "CPS runtime state CPS-B research overlay does not match the constructed bus"
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// Rejects a persisted graphics state that does not match this cartridge's registered video
    /// implementation. The graphics board is derived from verified media, never from a save file.
    pub(crate) fn validate_runtime_profile(&self, runtime: &CpsBusRuntime) -> Result<(), String> {
        if self.cps_b_research_overlay != CpsBResearchOverlay::None {
            return Ok(());
        }
        let expected = runtime_profile_for_layout(self.cartridge.layout_id.as_deref()).video;
        let actual = runtime.gfx.video_profile();
        if actual != expected {
            return Err(format!(
                "CPS runtime state video profile {actual:?} does not match cartridge profile {expected:?}"
            ));
        }
        Ok(())
    }

    pub(crate) const fn cps_b_research_overlay(&self) -> CpsBResearchOverlay {
        self.cps_b_research_overlay
    }

    pub fn cartridge(&self) -> &CpsCartridge {
        self.cartridge.as_ref()
    }

    pub fn gfx(&self) -> &Gfx {
        &self.gfx
    }

    pub fn gfx_mut(&mut self) -> &mut Gfx {
        &mut self.gfx
    }

    #[cfg(test)]
    pub(crate) fn research_video_decode_snapshot(&self) -> CpsResearchVideoDecodeSnapshot {
        self.gfx
            .research_video_decode_snapshot(self.cartridge.gfx_rom.len())
    }

    /// Returns one derived local-media palette-path sample without exposing persistent palette or
    /// ROM storage to production callers.
    #[cfg(test)]
    pub(crate) fn research_scroll_palette_pixel(
        &self,
        layer: usize,
        screen_x: usize,
        screen_y: usize,
    ) -> Option<CpsResearchScrollPalettePixel> {
        self.gfx.research_scroll_palette_pixel(
            &self.palette,
            &self.cartridge.gfx_rom,
            layer,
            screen_x,
            screen_y,
        )
    }

    #[cfg(test)]
    pub(crate) fn render_research_1941_pixel_layout_candidate(
        &self,
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
    ) -> CpsResearch1941DirectCodeRenderSnapshot {
        self.gfx.render_research_1941_pixel_layout_candidate(
            &self.palette,
            &self.cartridge.gfx_rom,
            framebuffer,
            pixel_layout,
        )
    }

    #[cfg(test)]
    pub(crate) fn render_research_1941_pixel_layout_candidate_with_layer_mask(
        &self,
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        layer_mask: u8,
    ) -> CpsResearch1941DirectCodeRenderSnapshot {
        self.gfx
            .render_research_1941_pixel_layout_candidate_with_layer_mask(
                &self.palette,
                &self.cartridge.gfx_rom,
                framebuffer,
                pixel_layout,
                layer_mask,
            )
    }

    #[cfg(test)]
    pub(crate) fn render_research_1941_tile_sheet(
        &self,
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        tile_size: usize,
        first_code: usize,
    ) {
        self.gfx.render_research_1941_tile_sheet(
            &self.cartridge.gfx_rom,
            framebuffer,
            pixel_layout,
            tile_size,
            first_code,
        );
    }

    /// Starts a bounded, test-only video write trace.
    ///
    /// The recorder is intentionally not carried through `CpsBusRuntime`, save states, or
    /// rollback. Starting a new trace replaces only a prior test trace.
    #[cfg(test)]
    pub(crate) fn begin_research_video_trace(&mut self) {
        self.research_video_trace = Some(CpsResearchVideoTraceRecorder::default());
    }

    #[cfg(test)]
    pub(crate) fn set_research_video_trace_frame(&mut self, frame: u64) {
        if let Some(trace) = &mut self.research_video_trace {
            trace.set_frame(frame);
        }
    }

    #[cfg(test)]
    pub(crate) fn take_research_video_trace(&mut self) -> Option<CpsResearchVideoTraceSnapshot> {
        self.research_video_trace
            .take()
            .map(CpsResearchVideoTraceRecorder::into_snapshot)
    }

    pub fn input_mut(&mut self) -> &mut InputState {
        &mut self.input
    }

    pub fn set_vblank(&mut self, vblank: bool) {
        self.vblank = vblank;
    }

    pub fn vblank(&self) -> bool {
        self.vblank
    }

    pub fn vram_nonzero_bytes(&self) -> u64 {
        self.gfx.vram_nonzero_bytes()
    }

    pub fn scroll_x(&self, layer: usize) -> u16 {
        self.gfx.scroll_x(layer)
    }

    pub fn take_sound_latch(&mut self) -> Option<u8> {
        if !self.sound_latch_pending {
            return None;
        }
        self.sound_latch_pending = false;
        Some(self.sound_latch)
    }

    pub fn take_sound_latch2(&mut self) -> Option<u8> {
        if !self.sound_latch2_pending {
            return None;
        }
        self.sound_latch2_pending = false;
        Some(self.sound_latch2)
    }

    pub fn read8(&self, address: u32) -> u8 {
        let port = match address {
            0x800000..=0x800007 => Some((address & 1) as usize),
            0x800018..=0x800019 => Some(2),
            _ => None,
        };
        if let Some(port) = port {
            let mut reads = self.input_reads.get();
            reads[port] = reads[port].saturating_add(1);
            self.input_reads.set(reads);
        }
        if let Some(qsound) = &self.qsound_research {
            match address {
                // Slam Masters protection: the 68000 reads the raw (still Kabuki-encrypted)
                // audio CPU ROM, one byte per word in the low lane with the high lane pulled up.
                0xf00000..=0xf0ffff => {
                    if address & 1 == 0 {
                        return 0xff;
                    }
                    let index = ((address - 0xf00000) / 2) as usize;
                    return self.cartridge.z80_rom.get(index).copied().unwrap_or(0xff);
                }
                0xf18000..=0xf19fff => {
                    return qsound.read_qram_main_byte(0, (address - 0xf18000) as usize);
                }
                0xf1c000..=0xf1c001 => {
                    return qsound.player3_word_byte(address - 0xf1c000);
                }
                // QSound games with fewer than four players still expose the
                // 8-bit IN3 port as an inactive all-high byte.
                0xf1c002..=0xf1c003 => {
                    return if address & 1 == 0 { 0x00 } else { 0xff };
                }
                0xf1c006..=0xf1c007 => {
                    return qsound.eeprom_input_byte(address - 0xf1c006);
                }
                0xf1e000..=0xf1ffff => {
                    return qsound.read_qram_main_byte(1, (address - 0xf1e000) as usize);
                }
                _ => {}
            }
        }

        match address {
            0x800000..=0x800007 => word_byte(self.input.read_players(self.button_wiring), address),
            // Willow's program probes this development-only input window during boot. The CPS1
            // board does not drive it, so the 68000 observes the ordinary pulled-up bus rather
            // than an unimplemented device. Keep it explicit so a verified board probe does not
            // become a false unknown-MMIO diagnostic.
            0x800010..=0x800017 => 0xff,
            0x800018..=0x800019 => word_byte(
                input_port_word(self.input.read_system(self.button_wiring)),
                address,
            ),
            0x80001a..=0x80001f => {
                let dip = ((address - 0x80001a) / 2) as usize;
                word_byte(input_port_word(self.read_dip(dip)), address)
            }
            0x800020..=0x800021 => 0xff,
            CPS_A_START..=CPS_A_END => 0xff,
            CPS_B_START..=CPS_B_END => self.read_cps_b(address),
            GFX_RAM_START..=GFX_RAM_END => self.gfx.vram_byte((address - GFX_RAM_START) as usize),
            MAIN_RAM_START..=MAIN_RAM_END => self.ram[(address - MAIN_RAM_START) as usize],
            _ if address < self.cartridge.program_rom.len() as u32 => {
                self.cartridge.program_rom[address as usize]
            }
            _ => {
                self.mmio_probe.borrow_mut().record_read(address);
                0xff
            }
        }
    }

    pub fn read16(&self, address: u32) -> u16 {
        if let Some(word) = self.read16_side_effect_free(address) {
            return word;
        }
        u16::from_be_bytes([self.read8(address), self.read8(address.wrapping_add(1))])
    }

    pub fn read32(&self, address: u32) -> u32 {
        if let (Some(high), Some(low)) = (
            self.read16_side_effect_free(address),
            self.read16_side_effect_free(address.wrapping_add(2)),
        ) {
            return (u32::from(high) << 16) | u32::from(low);
        }
        u32::from_be_bytes([
            self.read8(address),
            self.read8(address.wrapping_add(1)),
            self.read8(address.wrapping_add(2)),
            self.read8(address.wrapping_add(3)),
        ])
    }

    /// Both bytes of a word that [`Self::read8`] serves from program ROM or main RAM, which are
    /// the bulk of 68000 traffic (every opcode fetch). Those reads have no side effects, and no
    /// earlier `read8` arm overlaps them: input ports, CPS-A/B, graphics RAM and the QSound
    /// windows all sit at or above 0x800000 and below main RAM. Anything else returns `None`
    /// and takes the byte path.
    #[inline]
    fn read16_side_effect_free(&self, address: u32) -> Option<u16> {
        let rom = &self.cartridge.program_rom;
        if address < PROGRAM_ROM_WINDOW_END && (address as usize) + 1 < rom.len() {
            let offset = address as usize;
            return Some(u16::from_be_bytes([rom[offset], rom[offset + 1]]));
        }
        if (MAIN_RAM_START..MAIN_RAM_END).contains(&address) {
            let offset = (address - MAIN_RAM_START) as usize;
            return Some(u16::from_be_bytes([self.ram[offset], self.ram[offset + 1]]));
        }
        None
    }

    pub fn write8(&mut self, address: u32, value: u8) {
        if address < self.cartridge.program_rom.len() as u32 {
            return;
        }
        // Main RAM is the last arm below; nothing before it (QSound windows, MMIO, graphics RAM)
        // overlaps it, so storing first is the same write.
        if (MAIN_RAM_START..=MAIN_RAM_END).contains(&address) {
            self.ram[(address - MAIN_RAM_START) as usize] = value;
            return;
        }
        if let Some(qsound) = &self.qsound_research {
            match address {
                0xf18000..=0xf19fff => {
                    qsound.write_qram_main_byte(0, (address - 0xf18000) as usize, value);
                    return;
                }
                // Coin-control two is a cabinet-output latch. It has no
                // bearing on the board's executable state in this isolated
                // headless probe, so it is intentionally acknowledged only.
                0xf1c004..=0xf1c005 => return,
                0xf1c006..=0xf1c007 => {
                    qsound.write_eeprom_output_byte(address - 0xf1c006, value);
                    return;
                }
                0xf1e000..=0xf1ffff => {
                    qsound.write_qram_main_byte(1, (address - 0xf1e000) as usize, value);
                    return;
                }
                _ => {}
            }
        }
        match address {
            0x800030..=0x800037 => {}
            0x800180..=0x800187 => self.write_sound_latch(false, value),
            0x800188..=0x80018f if address & 1 != 0 => self.write_sound_latch(true, value),
            0x800188..=0x80018f => {}
            CPS_A_START..=CPS_A_END => {
                let register = (address - CPS_A_START) as u8;
                self.gfx.write_cps_a_register(register, value);
                #[cfg(test)]
                self.record_research_video_register_write(
                    CpsResearchVideoRegisterDomain::CpsA,
                    address,
                    register,
                    1,
                    u16::from(value),
                    None,
                );
                if register & !1 == CPS_A_PALETTE_BASE {
                    self.gfx.copy_palette_to(&mut self.palette);
                    #[cfg(test)]
                    self.record_research_palette_copy();
                }
            }
            CPS_B_START..=CPS_B_END => {
                let register = (address - CPS_B_START) as u8;
                if let Some(eeprom) = &mut self.cps_b_eeprom {
                    match register {
                        CPS_B_EEPROM_REGISTER => return,
                        CPS_B_EEPROM_DATA_BYTE => {
                            eeprom.write_control_byte(value);
                            return;
                        }
                        _ => {}
                    }
                }
                self.gfx.write_cps_b_register(register, value);
                let mirror_register = self.cps_b_research_overlay.mirror_write_register(register);
                if let Some(mirror_register) = mirror_register {
                    self.gfx.write_cps_b_register(mirror_register, value);
                }
                #[cfg(test)]
                self.record_research_video_register_write(
                    CpsResearchVideoRegisterDomain::CpsB,
                    address,
                    register,
                    1,
                    u16::from(value),
                    mirror_register,
                );
            }
            GFX_RAM_START..=GFX_RAM_END => {
                let offset = (address - GFX_RAM_START) as usize;
                self.gfx.write_vram(offset, value);
                #[cfg(test)]
                self.record_research_palette_source_write(offset);
            }
            MAIN_RAM_START..=MAIN_RAM_END => {
                self.ram[(address - MAIN_RAM_START) as usize] = value;
            }
            _ => self.mmio_probe.borrow_mut().record_write(address),
        }
    }

    pub fn write16(&mut self, address: u32, value: u16) {
        if (CPS_A_START..CPS_A_END).contains(&address) && address & 1 == 0 {
            let register = (address - CPS_A_START) as u8;
            let [high, low] = value.to_be_bytes();
            self.gfx.write_cps_a_register(register, high);
            self.gfx
                .write_cps_a_register(register.saturating_add(1), low);
            #[cfg(test)]
            self.record_research_video_register_write(
                CpsResearchVideoRegisterDomain::CpsA,
                address,
                register,
                2,
                value,
                None,
            );
            if register == CPS_A_PALETTE_BASE {
                self.gfx.copy_palette_to(&mut self.palette);
                #[cfg(test)]
                self.record_research_palette_copy();
            }
            return;
        }
        let [high, low] = value.to_be_bytes();
        self.write8(address, high);
        self.write8(address.wrapping_add(1), low);
    }

    pub fn write32(&mut self, address: u32, value: u32) {
        let [byte0, byte1, byte2, byte3] = value.to_be_bytes();
        self.write16(address, u16::from_be_bytes([byte0, byte1]));
        self.write16(address.wrapping_add(2), u16::from_be_bytes([byte2, byte3]));
    }

    pub fn render(&mut self, framebuffer: &mut [u8]) {
        self.gfx
            .render(&self.palette, &self.cartridge.gfx_rom, framebuffer);
    }

    /// Completes one video frame in hardware order: render the previous OBJ latch,
    /// then capture live object RAM for the next frame. Call this for soak frames too.
    pub fn finish_video_frame(&mut self, framebuffer: Option<&mut [u8]>) {
        if let Some(framebuffer) = framebuffer {
            self.render(framebuffer);
        }
        self.gfx.latch_objects();
    }

    #[cfg(test)]
    fn record_research_video_register_write(
        &mut self,
        domain: CpsResearchVideoRegisterDomain,
        address: u32,
        register: u8,
        width_bytes: u8,
        value: u16,
        mirrored_register: Option<u8>,
    ) {
        if let Some(trace) = &mut self.research_video_trace {
            trace.record_register_write(
                domain,
                address,
                register,
                width_bytes,
                value,
                mirrored_register,
            );
        }
    }

    #[cfg(test)]
    fn record_research_palette_copy(&mut self) {
        let (raw_palette_base, palette_control, source_offset, source_len) =
            self.gfx.research_palette_copy_state();
        let palette_page_nonzero_bytes = self.research_palette_page_nonzero_bytes();
        if let Some(trace) = &mut self.research_video_trace {
            trace.record_palette_copy(
                raw_palette_base,
                palette_control,
                source_offset,
                source_len,
                palette_page_nonzero_bytes,
            );
        }
    }

    #[cfg(test)]
    fn record_research_palette_source_write(&mut self, offset: usize) {
        if let Some(trace) = &mut self.research_video_trace {
            trace.record_palette_source_write(offset);
        }
    }

    #[cfg(test)]
    fn research_palette_page_nonzero_bytes(&self) -> [u16; RESEARCH_PALETTE_PAGE_COUNT] {
        let mut page_nonzero_bytes = [0; RESEARCH_PALETTE_PAGE_COUNT];
        let page_len = PALETTE_SIZE / RESEARCH_PALETTE_PAGE_COUNT;
        for (page, bytes) in self.palette.chunks_exact(page_len).enumerate() {
            page_nonzero_bytes[page] =
                u16::try_from(bytes.iter().filter(|&&byte| byte != 0).count())
                    .expect("CPS palette page nonzero byte count must fit in u16");
        }
        page_nonzero_bytes
    }

    fn read_cps_b(&self, address: u32) -> u8 {
        let register = (address - CPS_B_START) as u8;
        if let Some(eeprom) = &self.cps_b_eeprom {
            match register {
                CPS_B_EEPROM_REGISTER => return 0xff,
                CPS_B_EEPROM_DATA_BYTE => return eeprom.output_bit(),
                _ => {}
            }
        }
        if let Some(value) = self.cps_b_research_overlay.read_byte(register) {
            return value;
        }
        if let Some(in2) = self.gfx.cps_b_in2_address() {
            if register == in2 {
                return 0;
            }
            if register == in2.saturating_add(1) {
                return self.input.read_extra_buttons(self.button_wiring);
            }
        }
        self.gfx.read_cps_b_register(register)
    }

    fn read_dip(&self, index: usize) -> u8 {
        self.dip_switches.get(index).copied().unwrap_or(0xff)
    }

    fn write_sound_latch(&mut self, second: bool, value: u8) {
        if second {
            self.sound_latch2 = value;
            self.sound_latch2_pending = true;
        } else {
            self.sound_latch = value;
            self.sound_latch_pending = true;
        }
    }

    fn end_cps_b_eeprom_transaction(&mut self) {
        if let Some(eeprom) = &mut self.cps_b_eeprom {
            eeprom.write_control_byte(0x00);
        }
    }

    fn require_snapshot_capable_bus(&self) {
        assert!(
            self.qsound_research.is_none(),
            "the isolated CPS-1 QSound research bus has no product save-state contract"
        );
    }
}

impl AddressBus for CpsBus {
    fn copy_from(&mut self, other: &Self) {
        self.cartridge = Arc::clone(&other.cartridge);
        self.ram.copy_from_slice(&other.ram);
        self.palette.copy_from_slice(&other.palette);
        self.gfx = other.gfx.clone();
        // The research overlay is construction-time hardware configuration. AddressBus has no
        // fallible copy hook, so it must never silently adopt an overlay from another bus.
        self.input = other.input.clone();
        self.vblank = other.vblank;
        self.sound_latch = other.sound_latch;
        self.sound_latch2 = other.sound_latch2;
        self.sound_latch_pending = other.sound_latch_pending;
        self.sound_latch2_pending = other.sound_latch2_pending;
        self.dip_switches = other.dip_switches;
        self.cps_b_eeprom.clone_from(&other.cps_b_eeprom);
        self.qsound_research = other
            .qsound_research
            .as_ref()
            .map(Cps1QSoundMainboardResearch::detached_copy);
        *self.mmio_probe.borrow_mut() = other.mmio_probe.borrow().clone();
        self.input_reads.set(other.input_reads.get());
    }

    fn read_byte(&self, _space: AddressSpace, address: u32) -> u32 {
        self.read8(address & ADDRBUS_MASK) as u32
    }

    fn read_word(&self, _space: AddressSpace, address: u32) -> u32 {
        self.read16(address & ADDRBUS_MASK) as u32
    }

    fn read_long(&self, _space: AddressSpace, address: u32) -> u32 {
        self.read32(address & ADDRBUS_MASK)
    }

    fn write_byte(&mut self, _space: AddressSpace, address: u32, value: u32) {
        self.write8(address & ADDRBUS_MASK, value as u8);
    }

    fn write_word(&mut self, _space: AddressSpace, address: u32, value: u32) {
        self.write16(address & ADDRBUS_MASK, value as u16);
    }

    fn write_long(&mut self, _space: AddressSpace, address: u32, value: u32) {
        self.write32(address & ADDRBUS_MASK, value);
    }
}

fn word_byte(value: u16, address: u32) -> u8 {
    if address & 1 == 0 {
        (value >> 8) as u8
    } else {
        value as u8
    }
}

fn input_port_word(value: u8) -> u16 {
    (u16::from(value) << 8) | 0x00ff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_cabinet_input_does_not_fake_guest_port_consumption() {
        let mut bus = CpsBus::new(cartridge(None));
        bus.input_mut()
            .set_frame_input(crate::CpsFrameInput::default());
        assert_eq!(bus.input_read_counts(), [0; 3]);
        assert_eq!(bus.read16(0x800000), 0xffff);
        assert_eq!(bus.input_read_counts(), [1, 1, 0]);
        bus.read8(0x800018);
        assert_eq!(bus.input_read_counts(), [1, 1, 1]);
    }
    use crate::CpsConsole;
    use crate::cartridge::CpsCartridge;
    use crate::cpu::CpsResearchCpuExceptionRecorder;
    use crate::input::CpsFrameInput;
    use crate::sound::CpsResearchZ80AudioBankRecorder;
    use std::path::PathBuf;

    fn cartridge(layout: Option<&str>) -> CpsCartridge {
        let mut cartridge = CpsCartridge::from_program_bytes(&[0; 32]).unwrap();
        cartridge.layout_id = layout.map(str::to_owned);
        cartridge
    }

    fn local_three_wonders_rom_path() -> PathBuf {
        let path = PathBuf::from(
            std::env::var_os("LANGAMEOS_CPS_3WONDERS_ROM")
                .expect("LANGAMEOS_CPS_3WONDERS_ROM must name a legally supplied 3wonders ZIP"),
        );
        assert!(
            path.is_file(),
            "LANGAMEOS_CPS_3WONDERS_ROM must name an existing archive: {}",
            path.display()
        );
        assert_eq!(
            path.file_stem().and_then(|stem| stem.to_str()),
            Some("3wonders"),
            "the local video timing probe is bound to the canonical 3wonders archive identity"
        );
        path
    }

    fn active_scroll_palette_groups(bus: &CpsBus, layer: usize) -> Vec<u8> {
        let base = usize::from(bus.gfx.tile_base(layer)) * 0x100;
        let mut used = [false; 32];
        for entry in (base..base.saturating_add(0x4000)).step_by(4) {
            let code = u16::from_be_bytes([
                bus.gfx.vram_byte(entry),
                bus.gfx.vram_byte(entry.saturating_add(1)),
            ]);
            let attribute = u16::from_be_bytes([
                bus.gfx.vram_byte(entry.saturating_add(2)),
                bus.gfx.vram_byte(entry.saturating_add(3)),
            ]);
            if code != 0 || attribute != 0 {
                used[usize::from(attribute & 0x001f)] = true;
            }
        }
        used.into_iter()
            .enumerate()
            .filter_map(|(group, present)| present.then_some(group as u8))
            .collect()
    }

    #[test]
    #[ignore = "requires a legally supplied LANGAMEOS_CPS_3WONDERS_ROM local 3wonders ZIP"]
    fn local_three_wonders_video_timing_reports_palette_and_renderer_progression() {
        let path = local_three_wonders_rom_path();
        let cartridge = CpsCartridge::from_zip_with_layout(path.as_path(), "3wonders")
            .expect("3wonders archive must pass the exact registered media contract");
        let mut console = CpsConsole::from_cartridge(cartridge)
            .expect("3wonders registered runtime profile must construct");
        let mut exceptions = CpsResearchCpuExceptionRecorder::default();
        let mut z80_audio_banks = CpsResearchZ80AudioBankRecorder::default();
        console.begin_research_video_trace();

        for target_frame in [180, 300, 600, 900] {
            while console.frame() < target_frame {
                console
                    .run_research_frame_with_recorders(
                        CpsFrameInput::default(),
                        &mut exceptions,
                        &mut z80_audio_banks,
                    )
                    .expect("3wonders timing probe frame must advance");
                let _ = console.drain_audio_samples();
            }

            let bus = console.cpu().bus();
            let (raw_palette_base, palette_control, source_offset, source_len) =
                bus.gfx.research_palette_copy_state();
            let palette_page_nonzero_bytes: [usize; RESEARCH_PALETTE_PAGE_COUNT] =
                std::array::from_fn(|page| {
                    bus.palette[page * 0x400..(page + 1) * 0x400]
                        .iter()
                        .filter(|&&byte| byte != 0)
                        .count()
                });
            let source_tile_palette_groups: [Vec<u8>; 3] =
                std::array::from_fn(|layer| active_scroll_palette_groups(bus, layer));
            let priority_masks: [u16; 4] =
                std::array::from_fn(|group| bus.gfx.priority_mask(group));
            let probe = console.boot_probe();
            eprintln!(
                concat!(
                    "Three Wonders frame {}: colors={} varied={} fb_pixels={} ",
                    "palette_nonzero_pages={:?} cps_a_palette_base={:#06x} ",
                    "cps_b_palette_control={:#06x} palette_source={:#07x}+{:#06x} ",
                    "layer_enable={:#04x} priorities={:?} source_tile_palette_groups={:?}"
                ),
                target_frame,
                probe.framebuffer_distinct_colors,
                probe.framebuffer_non_dominant_pixels,
                probe.framebuffer_nonzero_pixels,
                palette_page_nonzero_bytes,
                raw_palette_base,
                palette_control,
                source_offset,
                source_len,
                bus.gfx.layer_enable(),
                priority_masks,
                source_tile_palette_groups,
            );
        }

        let trace = console
            .take_research_video_trace()
            .expect("3wonders timing probe must retain its test-only video trace");
        let retained_palette_base_writes = trace
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    CpsResearchVideoTraceEvent::RegisterWrite {
                        domain: CpsResearchVideoRegisterDomain::CpsA,
                        register: CPS_A_PALETTE_BASE,
                        ..
                    }
                )
            })
            .count();
        eprintln!(
            "Three Wonders timing trace: total_palette_base_writes={} retained_palette_base_writes={} total_palette_source_writes={} dropped_events={}",
            trace.total_palette_copies,
            retained_palette_base_writes,
            trace.total_palette_source_window_writes,
            trace.dropped_event_count,
        );
        assert_eq!(console.frame(), 900);
    }

    #[test]
    fn reads_program_rom_and_reset_vectors() {
        let bus = CpsBus::new(cartridge(None));
        assert_eq!(bus.read32(0), 0x00ff_0000);
        assert_eq!(bus.read32(4), 0x0000_0200);
    }

    #[test]
    fn maps_one_contiguous_192_kib_graphics_ram_window() {
        let mut bus = CpsBus::new(cartridge(Some("sf2")));
        for (address, value) in [
            (0x900000, 0x11),
            (0x910000, 0x22),
            (0x920000, 0x33),
            (0x92ffff, 0x44),
        ] {
            bus.write8(address, value);
            assert_eq!(bus.read8(address), value);
        }
        assert_eq!(bus.gfx().vram_byte(0x10000), 0x22);
        assert_eq!(bus.gfx().vram_byte(0x20000), 0x33);
    }

    #[test]
    fn cps_a_is_write_only_and_no_longer_exposes_vblank() {
        let mut bus = CpsBus::new(cartridge(Some("sf2")));
        bus.set_vblank(true);
        bus.write16(0x80010c, 0x1234);

        assert_eq!(bus.read16(0x800100), 0xffff);
        assert_eq!(bus.scroll_x(0), 0x1234);
        assert!(bus.vblank());
    }

    #[test]
    fn cps_b_id_follows_the_loaded_board_revision() {
        let sf2 = CpsBus::new(cartridge(Some("sf2")));
        let sf2ua = CpsBus::new(cartridge(Some("sf2ua")));

        assert_eq!(sf2.read16(0x800172), 0x0401);
        assert_eq!(sf2ua.read16(0x800148), 0x0407);
        assert_eq!(sf2ua.read16(0x800172), 0xffff);
    }

    #[test]
    fn registered_1941_layout_uses_the_b05_yi24b_video_profile() {
        let cps1_1941 = CpsBus::new(cartridge(Some("1941")));

        assert_eq!(cps1_1941.read16(0x800160), 0x0005);
        assert_eq!(
            cps1_1941.gfx().video_profile(),
            crate::romdb::CpsVideoProfile::CpsB05Yi24B
        );
    }

    #[test]
    fn persisted_video_hardware_cannot_override_the_registered_cartridge_profile() {
        let bus = CpsBus::new(cartridge(Some("1941")));
        let mut runtime = bus.runtime_snapshot();
        runtime.gfx = Gfx::new_for_profile(crate::romdb::CpsVideoProfile::CpsB11Stf29);

        assert!(
            bus.validate_runtime_profile(&runtime)
                .unwrap_err()
                .contains("does not match cartridge profile")
        );
    }

    #[test]
    fn research_overlay_requires_explicit_closed_profile_injection() {
        let mut default_1941_label = CpsBus::new(cartridge(Some("1941_e")));
        let mut research_1941 = CpsBus::new_with_cps_b_research_overlay(
            cartridge(Some("1941_e")),
            CpsBResearchOverlay::Research1941InitialBoardVideoSetup,
        );
        let sf2 = CpsBus::new(cartridge(Some("sf2")));

        // Unregistered labels keep the conservative product readback; SF2's registered board ID
        // also remains in its declared CPS-B location.
        assert_eq!(default_1941_label.read16(0x800160), 0xffff);
        assert_eq!(sf2.read16(0x800160), 0xffff);
        assert_eq!(sf2.read16(0x800172), 0x0401);

        assert_eq!(research_1941.read16(0x800160), 0x0005);
        assert_eq!(research_1941.read8(0x800160), 0x00);
        assert_eq!(research_1941.read8(0x800161), 0x05);
        assert_eq!(research_1941.read16(0x800172), 0x0401);

        // Only the named research overlay mirrors the observed 1941 layer-control word. The
        // source register remains visible in its B11 mirror; product/unregistered paths do not
        // acquire an alias merely because their layout string is 1941-like.
        default_1941_label.write16(0x800122, 0x003e);
        default_1941_label.write16(0x800168, 0x12fe);
        research_1941.write16(0x800122, 0x003e);
        research_1941.write16(0x800168, 0x12fe);
        assert_eq!(default_1941_label.gfx().layer_enable(), 0x08);
        assert_eq!(default_1941_label.gfx().layer_enable_writes(), 0);
        assert_eq!(research_1941.gfx().layer_enable(), 0x0f);
        assert_eq!(research_1941.gfx().layer_enable_writes(), 1);

        default_1941_label.write16(0x914000, 0x7fff);
        default_1941_label.write16(0x800172, 0x003f);
        default_1941_label.write16(0x80010a, 0x9140);
        research_1941.write16(0x914000, 0x7fff);
        research_1941.write16(0x800172, 0x003f);
        research_1941.write16(0x80010a, 0x9140);
        assert_eq!(&default_1941_label.palette[..2], &[0, 0]);
        assert_eq!(&research_1941.palette[..2], &[0x7f, 0xff]);
    }

    #[test]
    fn test_only_video_trace_preserves_cps_write_order_and_palette_copy_boundary() {
        let mut bus = CpsBus::new_with_cps_b_research_overlay(
            cartridge(Some("1941_e")),
            CpsBResearchOverlay::Research1941InitialBoardVideoSetup,
        );
        bus.begin_research_video_trace();
        bus.set_research_video_trace_frame(7);

        // CPS-B word writes use the normal byte path, so the trace must retain each raw byte and
        // the research overlay's one-byte mirror target. CPS-A words use a direct fast path and
        // must still appear as one width-two register operation before their palette copy.
        bus.write16(0x800168, 0x12fe);
        bus.write16(0x914000, 0x7fff);
        bus.write16(0x800172, 0x003f);
        bus.write16(0x80010a, 0x9140);
        bus.write8(0x914000, 0x42);

        let trace = bus
            .take_research_video_trace()
            .expect("test-only trace must be available after it starts");
        assert_eq!(trace.total_register_writes, 5);
        assert_eq!(trace.total_palette_copies, 1);
        assert_eq!(trace.total_palette_source_window_writes, 1);
        assert_eq!(trace.dropped_event_count, 0);
        assert_eq!(trace.events.len(), 6);

        assert!(matches!(
            trace.events[0],
            CpsResearchVideoTraceEvent::RegisterWrite {
                frame: 7,
                sequence: 0,
                domain: CpsResearchVideoRegisterDomain::CpsB,
                address: 0x800168,
                register: 0x28,
                width_bytes: 1,
                value: 0x0012,
                mirrored_register: Some(0x26),
            }
        ));
        assert!(matches!(
            trace.events[1],
            CpsResearchVideoTraceEvent::RegisterWrite {
                frame: 7,
                sequence: 1,
                domain: CpsResearchVideoRegisterDomain::CpsB,
                address: 0x800169,
                register: 0x29,
                width_bytes: 1,
                value: 0x00fe,
                mirrored_register: Some(0x27),
            }
        ));
        assert!(matches!(
            trace.events[4],
            CpsResearchVideoTraceEvent::RegisterWrite {
                frame: 7,
                sequence: 4,
                domain: CpsResearchVideoRegisterDomain::CpsA,
                address: 0x80010a,
                register: CPS_A_PALETTE_BASE,
                width_bytes: 2,
                value: 0x9140,
                mirrored_register: None,
            }
        ));
        assert!(matches!(
            trace.events[5],
            CpsResearchVideoTraceEvent::PaletteCopy {
                frame: 7,
                sequence: 5,
                raw_palette_base: 0x9140,
                palette_control: 0x003f,
                source_offset: 0x14000,
                source_len: PALETTE_SIZE,
                palette_page_nonzero_bytes: [2, 0, 0, 0, 0, 0],
                source_window_writes_since_previous_copy: 0,
            }
        ));
        assert_eq!(&bus.palette[..2], &[0x7f, 0xff]);
    }

    #[test]
    fn cps_b_research_overlay_is_preserved_by_clone_and_never_overwritten_by_state_copy() {
        let research = CpsBus::new_with_cps_b_research_overlay(
            cartridge(Some("1941_e")),
            CpsBResearchOverlay::Research1941InitialBoardVideoSetup,
        );
        let cloned = research.clone();
        assert_eq!(cloned.read16(0x800160), 0x0005);

        let snapshot = research.runtime_snapshot();
        let mut same_profile = CpsBus::new_with_cps_b_research_overlay(
            cartridge(Some("1941_e")),
            CpsBResearchOverlay::Research1941InitialBoardVideoSetup,
        );
        same_profile.restore_runtime(snapshot.clone());
        assert_eq!(same_profile.read16(0x800160), 0x0005);

        let mut default_profile = CpsBus::new(cartridge(Some("1941_e")));
        default_profile.restore_runtime(snapshot);
        assert_eq!(default_profile.read16(0x800160), 0xffff);

        AddressBus::copy_from(&mut default_profile, &research);
        assert_eq!(default_profile.read16(0x800160), 0xffff);
    }

    #[test]
    fn sf2_in2_is_an_eight_bit_port_on_the_low_word_lane() {
        let mut bus = CpsBus::new(cartridge(Some("sf2")));
        assert_eq!(bus.read16(0x800176), 0x00ff);
        let mut input = CpsFrameInput::default();
        input.player1.lk = true;
        bus.input_mut().set_frame_input(input);

        assert_eq!(bus.read16(0x800176), 0x00fe);
        assert_eq!(bus.read8(0x800176), 0x00);
        assert_eq!(bus.read8(0x800177), 0xfe);
    }

    #[test]
    fn system_and_dip_ports_use_the_standard_cps1_high_byte_lane() {
        let mut bus = CpsBus::new(cartridge(Some("sf2")));
        let mut input = CpsFrameInput::default();
        input.player1.coin = true;
        input.player2.start = true;
        bus.input_mut().set_frame_input(input);

        let mut runtime = bus.runtime_snapshot();
        runtime.dip_switches = [0x12, 0x34, 0x56];
        bus.restore_runtime(runtime);

        assert_eq!(bus.read16(0x800018), 0xdeff);
        assert_eq!(bus.read8(0x800018), 0xde);
        assert_eq!(bus.read8(0x800019), 0xff);
        assert_eq!(bus.read16(0x80001a), 0x12ff);
        assert_eq!(bus.read16(0x80001c), 0x34ff);
        assert_eq!(bus.read16(0x80001e), 0x56ff);
    }

    #[test]
    fn sf2_uses_the_declared_board_dip_defaults() {
        let sf2 = CpsBus::new(cartridge(Some("sf2")));
        let sf2ua = CpsBus::new(cartridge(Some("sf2ua")));
        let developer = CpsBus::new(cartridge(None));

        assert_eq!(sf2.runtime_snapshot().dip_switches, [0xff, 0xfc, 0x9f]);
        assert_eq!(sf2ua.runtime_snapshot().dip_switches, [0xff, 0xfc, 0x9f]);
        assert_eq!(developer.runtime_snapshot().dip_switches, [0xff; 3]);
    }

    #[test]
    fn public_dip_switch_api_updates_standard_high_byte_ports() {
        let mut bus = CpsBus::new(cartridge(None));
        assert_eq!(bus.dip_switches(), [0xff; 3]);
        assert_eq!(bus.read16(0x80001a), 0xffff);
        assert_eq!(bus.read16(0x80001c), 0xffff);
        assert_eq!(bus.read16(0x80001e), 0xffff);

        bus.set_dip_switches([0x12, 0x34, 0x56]);
        assert_eq!(bus.dip_switches(), [0x12, 0x34, 0x56]);
        assert_eq!(bus.read16(0x80001a), 0x12ff);
        assert_eq!(bus.read16(0x80001c), 0x34ff);
        assert_eq!(bus.read16(0x80001e), 0x56ff);
        assert_eq!(bus.runtime_snapshot().dip_switches, [0x12, 0x34, 0x56]);
    }

    #[test]
    fn palette_base_write_copies_gfxram_through_cps_b_control() {
        let mut bus = CpsBus::new(cartridge(Some("sf2")));
        bus.write16(0x800170, 0x003f);
        bus.write16(0x914000, 0xffff);

        bus.write16(0x80010a, 0x9140);

        assert_eq!(&bus.palette[..2], &[0xff, 0xff]);
    }

    #[test]
    fn palette_base_byte_writes_copy_after_each_combined_register_write() {
        let mut bus = CpsBus::new(cartridge(Some("sf2")));
        bus.write16(0x800170, 0x0001);
        bus.write8(0x910000, 0x11);
        bus.write8(0x914000, 0x22);

        bus.write8(0x80010a, 0x91);
        assert_eq!(bus.palette[0], 0x11);
        bus.write8(0x80010b, 0x40);
        assert_eq!(bus.palette[0], 0x22);
    }

    #[test]
    fn frame_render_keeps_palette_latched_until_palette_base_is_written_again() {
        let mut bus = CpsBus::new(cartridge(Some("sf2")));
        bus.write16(0x800170, 0x0001);
        bus.write16(0x80010a, 0x9140);
        bus.write16(0x914000, 0x7fff);
        assert_eq!(&bus.palette[..2], &[0, 0]);

        let mut framebuffer = vec![0; crate::FRAME_BUFFER_LEN];
        bus.finish_video_frame(Some(&mut framebuffer));

        assert_eq!(&bus.palette[..2], &[0, 0]);

        bus.write16(0x80010a, 0x9140);
        assert_eq!(&bus.palette[..2], &[0x7f, 0xff]);
    }

    #[test]
    fn main_ram_and_sound_latches_roundtrip() {
        let mut bus = CpsBus::new(cartridge(None));
        bus.write32(0xff0000, 0x1234_5678);
        bus.write8(0x800180, 0x42);
        bus.write8(0x800189, 0x77);

        assert_eq!(bus.read32(0xff0000), 0x1234_5678);
        assert_eq!(bus.take_sound_latch(), Some(0x42));
        assert_eq!(bus.take_sound_latch2(), Some(0x77));
        assert_eq!(bus.take_sound_latch(), None);
    }

    #[test]
    fn runtime_dimensions_reject_the_old_synthetic_video_shape() {
        let bus = CpsBus::new(cartridge(None));
        let mut runtime = bus.runtime_snapshot();
        runtime.palette.pop();

        assert!(
            runtime
                .validate_dimensions()
                .unwrap_err()
                .contains("bus memory dimensions")
        );
    }

    #[test]
    fn clone_keeps_memory_independent() {
        let mut original = CpsBus::new(cartridge(None));
        let mut cloned = original.clone();
        original.write8(0x900000, 0x11);
        cloned.write8(0x900000, 0x22);
        original.write8(0xff0000, 0x33);
        cloned.write8(0xff0000, 0x44);

        assert_eq!(original.read8(0x900000), 0x11);
        assert_eq!(cloned.read8(0x900000), 0x22);
        assert_eq!(original.read8(0xff0000), 0x33);
        assert_eq!(cloned.read8(0xff0000), 0x44);
    }

    #[test]
    fn unknown_addresses_are_open_bus_and_probed() {
        let mut bus = CpsBus::new(cartridge(None));
        assert_eq!(bus.read8(0x930000), 0xff);
        bus.write8(0x930000, 0x12);

        let probe = bus.mmio_probe_snapshot();
        assert_eq!(probe.total_reads(), 1);
        assert_eq!(probe.total_writes(), 1);
    }

    #[test]
    fn development_input_window_is_known_open_bus() {
        let bus = CpsBus::new(cartridge(Some("willow")));

        assert_eq!(bus.read16(0x800010), 0xffff);
        assert_eq!(bus.mmio_probe_snapshot().total_reads(), 0);
    }

    #[test]
    fn word_byte_uses_68000_big_endian_lanes() {
        assert_eq!(word_byte(0x1234, 0x800000), 0x12);
        assert_eq!(word_byte(0x1234, 0x800001), 0x34);
    }

    #[test]
    fn pang3_layout_bus_exports_and_imports_cps_b_eeprom_cells() {
        let mut bus = CpsBus::new(cartridge(Some("pang3")));
        let erased = bus
            .export_nvram()
            .expect("pang3 attaches the B-board 93C46");
        assert_eq!(erased.len(), 128);
        assert!(erased.iter().all(|byte| *byte == 0xff));

        let mut image = erased;
        image[10] = 0xa5;
        image[11] = 0x5a;
        bus.import_nvram(&image).unwrap();
        assert_eq!(bus.export_nvram().as_deref(), Some(image.as_slice()));

        let before = bus.export_nvram();
        assert!(bus.import_nvram(&[]).is_err());
        assert_eq!(bus.export_nvram(), before);

        let mut bare = CpsBus::new(cartridge(None));
        assert!(bare.export_nvram().is_none());
        assert!(bare.import_nvram(&image).is_err());
    }
}
