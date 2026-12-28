use crate::cartridge::ArcadeCartridge;
use crate::input::ArcadeFrameInput;
use crate::memory::{FRAME_HEIGHT, FRAME_WIDTH, Memory};
use crate::{ArcadeBoardDescriptor, ArcadeBoardId};
use langameos_codec::ArtifactFormat;
use lgemu_m68k::Cpu68000Lite;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

pub const FRAME_BUFFER_LEN: usize = FRAME_WIDTH * FRAME_HEIGHT * 4;
const FRAME_MAX_INSTRUCTIONS: usize = 4_000;
const SOAK_MAX_INSTRUCTIONS: usize = 400;
const CPU_CYCLES_PER_FRAME: u64 = 8_000_000 / 60;
const SAVE_STATE_PAYLOAD_LIMIT: usize = 64 * 1024 * 1024;
const SAVE_STATE_ARTIFACT: ArtifactFormat =
    ArtifactFormat::new(*b"LGARCST4", 4, SAVE_STATE_PAYLOAD_LIMIT);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeFrameSummary {
    pub frame: u64,
    pub cpu_cycles: u64,
    pub executed_instructions: usize,
    pub guest_instructions: u64,
    pub sound_sample_count: usize,
}

#[derive(Debug, Clone)]
pub struct ArcadeConsole {
    cartridge: Arc<ArcadeCartridge>,
    frame: u64,
    cpu_cycles: u64,
    guest_instructions: u64,
    rom_digest: [u8; 32],
    framebuffer: Vec<u8>,
    audio_samples: Vec<f32>,
    terminal_fault: Option<String>,
    last_input: ArcadeFrameInput,
    pub cpu: Cpu68000Lite,
    pub memory: Memory,
}

#[derive(Serialize, Deserialize)]
struct ArcadeSaveState {
    rom_digest: [u8; 32],
    frame: u64,
    cpu_cycles: u64,
    guest_instructions: u64,
    cpu: Cpu68000Lite,
    memory: Memory,
    terminal_fault: Option<String>,
    last_input: ArcadeFrameInput,
}

impl ArcadeConsole {
    pub fn from_rom_path(path: &Path) -> Result<Self, String> {
        Self::from_cartridge(ArcadeCartridge::from_rom_path(path)?)
    }

    pub fn from_zip(path: &Path) -> Result<Self, String> {
        Self::from_cartridge(ArcadeCartridge::from_zip(path)?)
    }

    pub fn from_rom_bytes(rom: &[u8]) -> Result<Self, String> {
        Self::from_cartridge(ArcadeCartridge::from_rom_bytes(rom)?)
    }

    pub(crate) fn from_cartridge(cartridge: ArcadeCartridge) -> Result<Self, String> {
        let mut memory = Memory::new();
        memory.load_program(cartridge.load_address(), cartridge.program_image())?;
        let cpu = Cpu68000Lite::new(cartridge.entry_point());
        let rom_digest = cartridge.rom_digest();
        Ok(Self {
            cartridge: Arc::new(cartridge),
            frame: 0,
            cpu_cycles: 0,
            guest_instructions: 0,
            rom_digest,
            framebuffer: vec![0; FRAME_BUFFER_LEN],
            audio_samples: Vec::new(),
            terminal_fault: None,
            last_input: ArcadeFrameInput::default(),
            cpu,
            memory,
        })
    }

    pub fn game_title(&self) -> &str {
        self.cartridge.game_title()
    }

    pub fn board_id(&self) -> ArcadeBoardId {
        self.cartridge.board_id()
    }

    pub fn board_descriptor(&self) -> &'static ArcadeBoardDescriptor {
        self.cartridge.board_descriptor()
    }

    pub fn rom_digest(&self) -> [u8; 32] {
        self.rom_digest
    }

    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    pub fn cpu_cycles(&self) -> u64 {
        self.cpu_cycles
    }

    pub fn guest_instructions(&self) -> u64 {
        self.guest_instructions
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio_samples)
    }

    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        let state = ArcadeSaveState {
            rom_digest: self.rom_digest,
            frame: self.frame,
            cpu_cycles: self.cpu_cycles,
            guest_instructions: self.guest_instructions,
            cpu: self.cpu.clone(),
            memory: self.memory.clone(),
            terminal_fault: self.terminal_fault.clone(),
            last_input: self.last_input,
        };
        encode_save_state(&state)
    }

    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let state: ArcadeSaveState = decode_save_state(data)?;
        if state.rom_digest != self.rom_digest {
            return Err("arcade save state belongs to a different board".to_string());
        }
        if state.memory.program_ram.len() != crate::memory::PROGRAM_RAM_SIZE
            || state.memory.vram.len() != crate::memory::VRAM_SIZE
            || state.memory.io.len() != crate::memory::IO_SIZE
        {
            return Err("arcade save state has invalid memory dimensions".to_string());
        }
        let pc = state.cpu.pc;
        let cpu_is_terminal = state.cpu.group_zero_delivery_failure().is_some()
            || state.cpu.terminal_fetch_failure().is_some();
        let execution_is_terminal = cpu_is_terminal || state.terminal_fault.is_some();
        if !execution_is_terminal && (pc & 1 != 0 || !state.memory.contains_range(pc, 2)) {
            return Err("arcade save state has an invalid CPU execution address".to_string());
        }

        self.frame = state.frame;
        self.cpu_cycles = state.cpu_cycles;
        self.guest_instructions = state.guest_instructions;
        self.cpu = state.cpu;
        self.memory = state.memory;
        self.terminal_fault = state.terminal_fault;
        self.last_input = state.last_input;
        self.audio_samples.clear();
        self.sync_framebuffer_from_vram();
        Ok(())
    }

    pub fn run_frame(&mut self, input: ArcadeFrameInput) -> Result<ArcadeFrameSummary, String> {
        self.run_frame_internal(input, FRAME_MAX_INSTRUCTIONS, true)
    }

    pub fn run_soak_frame(
        &mut self,
        input: ArcadeFrameInput,
    ) -> Result<ArcadeFrameSummary, String> {
        self.run_frame_internal(input, SOAK_MAX_INSTRUCTIONS, false)
    }

    fn run_frame_internal(
        &mut self,
        input: ArcadeFrameInput,
        max_instrs: usize,
        refresh_framebuffer: bool,
    ) -> Result<ArcadeFrameSummary, String> {
        if let Some(error) = &self.terminal_fault {
            return Err(error.clone());
        }
        self.last_input = input;
        self.memory.set_input_ports(input);

        let mut executed = 0usize;
        while executed < max_instrs {
            match self.cpu.step(&mut self.memory) {
                Ok(cycles) => executed += cycles as usize,
                Err(error) => {
                    let message = format!("arcade 68000 fault: {error}");
                    self.terminal_fault = Some(message.clone());
                    return Err(message);
                }
            }
            if self.memory.take_halt_request() {
                break;
            }
        }

        self.frame = self.frame.saturating_add(1);
        self.cpu_cycles = self.cpu_cycles.wrapping_add(CPU_CYCLES_PER_FRAME);
        self.guest_instructions = self.guest_instructions.wrapping_add(executed as u64);
        self.memory.tick_watchdog();
        self.memory.tick_vblank_irq();
        if self.memory.take_watchdog_vector_reset() {
            self.cpu.apply_reset_vectors(&mut self.memory)?;
        }
        let _ = self.memory.take_halt_request();
        self.memory.render_audio(&mut self.audio_samples);
        if refresh_framebuffer {
            self.sync_framebuffer_from_vram();
        }
        Ok(ArcadeFrameSummary {
            frame: self.frame,
            cpu_cycles: self.cpu_cycles,
            executed_instructions: executed,
            guest_instructions: self.guest_instructions,
            sound_sample_count: self.audio_samples.len(),
        })
    }

    fn sync_framebuffer_from_vram(&mut self) {
        self.framebuffer.copy_from_slice(&self.memory.vram);
    }
}

fn encode_save_state(state: &ArcadeSaveState) -> Result<Vec<u8>, String> {
    SAVE_STATE_ARTIFACT
        .encode_serde::<SAVE_STATE_PAYLOAD_LIMIT, _>(state)
        .map_err(|error| format!("encode arcade save state: {error}"))
}

fn decode_save_state(data: &[u8]) -> Result<ArcadeSaveState, String> {
    SAVE_STATE_ARTIFACT
        .decode_serde::<SAVE_STATE_PAYLOAD_LIMIT, ArcadeSaveState>(data)
        .map_err(|error| format!("decode arcade save state: {error}"))
}
