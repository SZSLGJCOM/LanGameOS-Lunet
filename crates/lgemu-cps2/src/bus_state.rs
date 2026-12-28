//! Mutable 68000 address-space state.
use super::*;
use sha2::{Digest, Sha256};
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct BusState {
    program_data_digest: [u8; 32],
    program_opcodes_digest: [u8; 32],

    output: [u8; OUTPUT_BYTES],
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, NETWORK_RAM_BYTES>")]
    network_ram: Vec<u8>,
    auxiliary_ram: [u8; AUXILIARY_RAM_BYTES],
    #[serde(with = "langameos_codec::serde_array")]
    cps_a: [u8; 0x40],
    #[serde(with = "langameos_codec::serde_array")]
    cps_b: [u8; 0x40],
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, GFX_RAM_BYTES>")]
    gfx_ram: Vec<u8>,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, PALETTE_RAM_BYTES>")]
    palette_ram: Vec<u8>,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, WORK_RAM_BYTES>")]
    work_ram: Vec<u8>,
    input: Cps2InputPorts,
    paddle_mux_enabled: bool,
    paddle_mux_joystick_selected: bool,
    paddle_positions: [u8; 2],
    spinner_mux_enabled: bool,
    spinner_read_dial: bool,
    spinner_dial: [u16; 2],
    spinner_dial_last: [u16; 2],
    spinner_direction: [u8; 2],
    eeprom_port: Cps2EepromPort,
    object_ram_bank: u8,
    raster: Cps2RasterTiming,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, OBJECT_RAM_BYTES>")]
    object0: Vec<u8>,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, OBJECT_RAM_BYTES>")]
    object1: Vec<u8>,
}
impl Cps2Bus {
    pub(crate) fn save_runtime(&self) -> BusState {
        BusState {
            program_data_digest: Sha256::digest(&self.program_data).into(),
            program_opcodes_digest: Sha256::digest(&self.program_opcodes).into(),

            output: self.output,
            network_ram: self.network_ram.clone(),
            auxiliary_ram: self.auxiliary_ram,
            cps_a: self.cps_a,
            cps_b: self.cps_b,
            gfx_ram: self.gfx_ram.clone(),
            palette_ram: self.palette_ram.clone(),
            work_ram: self.work_ram.clone(),
            input: self.input,
            paddle_mux_enabled: self.paddle_mux_enabled,
            paddle_mux_joystick_selected: self.paddle_mux_joystick_selected,
            paddle_positions: self.paddle_positions,
            spinner_mux_enabled: self.spinner_mux_enabled,
            spinner_read_dial: self.spinner_read_dial,
            spinner_dial: self.spinner_dial,
            spinner_dial_last: self.spinner_dial_last.get(),
            spinner_direction: self.spinner_direction.get(),
            eeprom_port: self.eeprom_port.clone(),
            object_ram_bank: self.object_ram_bank,
            raster: self.raster,
            object0: self.object_ram[0].clone(),
            object1: self.object_ram[1].clone(),
        }
    }
    pub(crate) fn restore_runtime(&mut self, state: BusState) -> Result<(), String> {
        if state.program_data_digest != <[u8; 32]>::from(Sha256::digest(&self.program_data))
            || state.program_opcodes_digest
                != <[u8; 32]>::from(Sha256::digest(&self.program_opcodes))
        {
            return Err("CPS2 state program ROM mismatch".into());
        }
        if state.network_ram.len() != NETWORK_RAM_BYTES
            || state.gfx_ram.len() != GFX_RAM_BYTES
            || state.palette_ram.len() != PALETTE_RAM_BYTES
            || state.work_ram.len() != WORK_RAM_BYTES
            || state.object0.len() != OBJECT_RAM_BYTES
            || state.object1.len() != OBJECT_RAM_BYTES
            || state.object_ram_bank > 1
            || !state.eeprom_port.valid_state()
            || !state.raster.valid_state()
            || state.paddle_mux_enabled != self.paddle_mux_enabled
            || state.spinner_mux_enabled != self.spinner_mux_enabled
            || state
                .spinner_dial
                .iter()
                .chain(&state.spinner_dial_last)
                .any(|&v| v > 0x0fff)
            || state.spinner_direction.iter().any(|&v| v > 1)
        {
            return Err("Invalid CPS2 main bus state".into());
        }
        self.output = state.output;
        self.network_ram = state.network_ram;
        self.auxiliary_ram = state.auxiliary_ram;
        self.cps_a = state.cps_a;
        self.cps_b = state.cps_b;
        self.gfx_ram = state.gfx_ram;
        self.palette_ram = state.palette_ram;
        self.work_ram = state.work_ram;
        self.input = state.input;
        self.paddle_mux_enabled = state.paddle_mux_enabled;
        self.paddle_mux_joystick_selected = state.paddle_mux_joystick_selected;
        self.paddle_positions = state.paddle_positions;
        self.spinner_read_dial = state.spinner_read_dial;
        self.spinner_dial = state.spinner_dial;
        self.spinner_dial_last.set(state.spinner_dial_last);
        self.spinner_direction.set(state.spinner_direction);
        self.eeprom_port = state.eeprom_port;
        self.object_ram_bank = state.object_ram_bank;
        self.raster = state.raster;
        self.object_ram = [state.object0, state.object1];
        self.access_diagnostics = RefCell::default();
        Ok(())
    }
}
