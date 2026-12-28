//! Instruction-boundary r68k state, including queued interrupts and prefetch.
use super::*;
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct MainCpuState {
    pc: u32,
    inactive_ssp: u32,
    inactive_usp: u32,
    ir: u16,
    dar: [u32; 16],
    s_flag: u32,
    irq_level: u8,
    int_mask: u32,
    // r68k retains full arithmetic expressions here, not normalized booleans:
    // add_8 stores res in N/C/X and NBCD stores !res in V. All u32 values are
    // representable; masking them during persistence would alter live behavior.
    x_flag: u32,
    c_flag: u32,
    v_flag: u32,
    n_flag: u32,
    prefetch_addr: u32,
    prefetch_data: u32,
    not_z_flag: u32,
    processing: u8,
    pending_irq: u8,
    granularity: i32,
    group_zero_origin: Option<u32>,
    bus: crate::bus::state::BusState,
}
impl Cps2MainCpu {
    pub(crate) fn save_runtime(&self) -> MainCpuState {
        MainCpuState {
            pc: self.core.pc,
            inactive_ssp: self.core.inactive_ssp,
            inactive_usp: self.core.inactive_usp,
            ir: self.core.ir,
            dar: self.core.dar,
            s_flag: self.core.s_flag,
            irq_level: self.core.irq_level,
            int_mask: self.core.int_mask,
            x_flag: self.core.x_flag,
            c_flag: self.core.c_flag,
            v_flag: self.core.v_flag,
            n_flag: self.core.n_flag,
            prefetch_addr: self.core.prefetch_addr,
            prefetch_data: self.core.prefetch_data,
            not_z_flag: self.core.not_z_flag,
            processing: match self.core.processing_state {
                ProcessingState::Normal => 0,
                ProcessingState::Group2Exception => 1,
                ProcessingState::Group1Exception => 2,
                ProcessingState::Group0Exception => 3,
                ProcessingState::Stopped => 4,
                ProcessingState::Halted => 5,
            },
            pending_irq: self.core.int_ctrl.pending_mask(),
            granularity: self.core.cycle_granularity(),
            group_zero_origin: self.group_zero_origin,
            bus: self.core.mem.save_runtime(),
        }
    }
    pub(crate) fn restore_runtime(&mut self, state: MainCpuState) -> Result<(), String> {
        if state.pending_irq > 0x7f
            || state.irq_level > 7
            || state.granularity != self.core.cycle_granularity()
            || state.s_flag & !4 != 0
            || state.int_mask & !0x700 != 0
        {
            return Err("Invalid CPS2 68000 execution state".into());
        }
        let processing = match state.processing {
            0 => ProcessingState::Normal,
            1 => ProcessingState::Group2Exception,
            2 => ProcessingState::Group1Exception,
            3 => ProcessingState::Group0Exception,
            4 => ProcessingState::Stopped,
            5 => ProcessingState::Halted,
            _ => return Err("Invalid CPS2 68000 processing state".into()),
        };
        self.core.mem.restore_runtime(state.bus)?;
        self.core.pc = state.pc;
        self.core.inactive_ssp = state.inactive_ssp;
        self.core.inactive_usp = state.inactive_usp;
        self.core.ir = state.ir;
        self.core.dar = state.dar;
        self.core.s_flag = state.s_flag;
        self.core.irq_level = state.irq_level;
        self.core.int_mask = state.int_mask;
        self.core.x_flag = state.x_flag;
        self.core.c_flag = state.c_flag;
        self.core.v_flag = state.v_flag;
        self.core.n_flag = state.n_flag;
        self.core.prefetch_addr = state.prefetch_addr;
        self.core.prefetch_data = state.prefetch_data;
        self.core.not_z_flag = state.not_z_flag;
        self.core.processing_state = processing;
        self.core.int_ctrl.restore_pending_mask(state.pending_irq);
        self.group_zero_origin = state.group_zero_origin;
        self.last_instruction = None;
        Ok(())
    }
}
