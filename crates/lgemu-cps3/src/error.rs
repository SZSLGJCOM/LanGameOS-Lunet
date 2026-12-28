use std::fmt;

use lgemu_sh2::{Sh2Error, Sh2ProgramCounterError, Sh2RegisterError};

use crate::{
    cps3_scsi_trace::Cps3ScsiTraceAccess, memory::Cps3MemoryRegion, ppu::Cps3PpuError,
    program_views::Cps3UnmappedBusAccess,
};

/// The precise boundary that prevented a requested SH7604 DMA transfer from completing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps3DmacTransferBoundary {
    InvalidSourceAddressMode {
        mode: u8,
    },
    InvalidDestinationAddressMode {
        mode: u8,
    },
    TransferExceedsSynchronousLimit {
        requested_byte_len: u64,
        max_byte_len: u64,
    },
    UnmappedSource {
        address: u32,
    },
    UnmappedDestination {
        address: u32,
    },
    ReadOnlyProgramDestination {
        address: u32,
    },
    ProgramFlashWriteRejected {
        address: u32,
        byte_len: usize,
    },
    InterruptControllerUnavailable {
        vector: u8,
    },
}

impl fmt::Display for Cps3DmacTransferBoundary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSourceAddressMode { mode } => {
                write!(formatter, "source address mode {mode} is reserved")
            }
            Self::InvalidDestinationAddressMode { mode } => {
                write!(formatter, "destination address mode {mode} is reserved")
            }
            Self::TransferExceedsSynchronousLimit {
                requested_byte_len,
                max_byte_len,
            } => write!(
                formatter,
                "{requested_byte_len} transfer bytes exceed the synchronous limit of {max_byte_len}"
            ),
            Self::UnmappedSource { address } => {
                write!(formatter, "source address {address:#010x} is not mapped")
            }
            Self::UnmappedDestination { address } => {
                write!(
                    formatter,
                    "destination address {address:#010x} is not mapped"
                )
            }
            Self::ReadOnlyProgramDestination { address } => write!(
                formatter,
                "destination address {address:#010x} selects read-only installed program media"
            ),
            Self::ProgramFlashWriteRejected { address, byte_len } => write!(
                formatter,
                "program-flash transaction at {address:#010x} with {byte_len} bytes was rejected"
            ),
            Self::InterruptControllerUnavailable { vector } => write!(
                formatter,
                "completion requested interrupt vector {vector:#04x}, but no DMAC interrupt route is modeled"
            ),
        }
    }
}

/// A failed access on the explicitly mapped main-CPU bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps3BusError {
    UnmappedAddress {
        address: u32,
    },
    /// The selected graphics-SIMM pair has no caller-supplied raw source bytes.
    GraphicsFlashSourceUnmapped {
        address: u32,
        graphics_flash_bank: u32,
    },
    /// CPS-3 graphics-flash reads are mapped, but command/programming writes are not modeled.
    GraphicsFlashWriteUnsupported {
        address: u32,
    },
    /// A selected WD33C93 lane was observed, but no controller response is modeled.
    ScsiTraceRequired {
        access: Cps3ScsiTraceAccess,
    },
    ProgramWrite {
        address: u32,
    },
    ProgramFlashWriteRejected {
        address: u32,
        byte_len: usize,
    },
    Ppu(Cps3PpuError),
    /// A retained SH7604 DMAC configuration requested data movement that is not modeled yet.
    DmacTransferUnsupported {
        channel: u8,
        source_address: u32,
        destination_address: u32,
        transfer_count: u32,
        channel_control: u32,
        dma_operation: u8,
        boundary: Cps3DmacTransferBoundary,
    },
}

impl fmt::Display for Cps3BusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnmappedAddress { address } => {
                write!(formatter, "main-CPU address {address:#010x} is not mapped")
            }
            Self::GraphicsFlashSourceUnmapped {
                address,
                graphics_flash_bank,
            } => write!(
                formatter,
                "graphics-flash address {address:#010x} selects bank {graphics_flash_bank:#010x}, whose caller-supplied raw SIMM pair is unavailable"
            ),
            Self::GraphicsFlashWriteUnsupported { address } => write!(
                formatter,
                "graphics-flash write at {address:#010x} requires an explicit flash-command implementation"
            ),
            Self::ScsiTraceRequired { access } => write!(
                formatter,
                "trace-only CPS-3 WD33C93 access at {:#010x} (normalized {:#010x}, {:?} {:?}) requires an explicit controller trace before it can receive a response",
                access.requested_address(),
                access.normalized_address(),
                access.direction(),
                access.width(),
            ),
            Self::ProgramWrite { address } => {
                write!(
                    formatter,
                    "main-CPU program address {address:#010x} is read-only"
                )
            }
            Self::ProgramFlashWriteRejected { address, byte_len } => write!(
                formatter,
                "main-CPU program-flash transaction at {address:#010x} with {byte_len} bytes was rejected"
            ),
            Self::Ppu(error) => write!(formatter, "CPS-3 PPU transaction failed: {error}"),
            Self::DmacTransferUnsupported {
                channel,
                source_address,
                destination_address,
                transfer_count,
                channel_control,
                dma_operation,
                boundary,
            } => write!(
                formatter,
                "SH7604 DMAC channel {channel} could not complete a transfer from {source_address:#010x} to {destination_address:#010x} (TCR={transfer_count:#08x}, CHCR={channel_control:#010x}, DMAOR={dma_operation:#04x}): {boundary}"
            ),
        }
    }
}

impl std::error::Error for Cps3BusError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Ppu(error) => Some(error),
            _ => None,
        }
    }
}

/// Rejection raised while constructing an explicit main-CPU memory map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3MemoryMapError {
    EmptyRegion {
        region: Cps3MemoryRegion,
    },
    RegionOutsideAddressSpace {
        region: Cps3MemoryRegion,
        base_address: u32,
        byte_len: usize,
    },
    RamAllocationFailed {
        byte_len: usize,
    },
    OverlappingProgramAndRam,
}

impl fmt::Display for Cps3MemoryMapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRegion { region } => write!(formatter, "{region} mapping is empty"),
            Self::RegionOutsideAddressSpace {
                region,
                base_address,
                byte_len,
            } => write!(
                formatter,
                "{region} mapping at {base_address:#010x} with {byte_len} bytes exceeds the 32-bit address space"
            ),
            Self::RamAllocationFailed { byte_len } => {
                write!(
                    formatter,
                    "could not allocate {byte_len} bytes of mapped RAM"
                )
            }
            Self::OverlappingProgramAndRam => {
                formatter.write_str("program and RAM mappings overlap")
            }
        }
    }
}

impl std::error::Error for Cps3MemoryMapError {}

/// A failure while resetting or executing the research main-CPU board.
#[derive(Debug)]
pub enum Cps3MainCpuError {
    ResetRequired,
    ResetEntryOutsideProgram {
        entry_point: u32,
    },
    ResetProgramCounter(Sh2ProgramCounterError),
    ResetBootVectorsRequireOpcodeView,
    ResetBootVectorOutsideOpcodeView {
        vector_address: u32,
    },
    ResetStackOutsideRam {
        stack_pointer: u32,
    },
    ResetStackPointer(Sh2RegisterError),
    EmptyIntervalInstructionBudget,
    ExternalInterruptVectorRequired {
        priority: u8,
    },
    /// A CPU instruction reached the trace-only WD33C93 aperture and stopped before a response.
    ScsiTraceRequired {
        pc: u32,
        access: Cps3ScsiTraceAccess,
    },
    /// A CPU instruction reached a mapped-board bus boundary that rejected the access.
    BusAccess {
        pc: u32,
        error: Cps3BusError,
        unmapped_access: Option<Cps3UnmappedBusAccess>,
    },
    Cpu(Sh2Error<Cps3BusError>),
}

impl fmt::Display for Cps3MainCpuError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResetRequired => {
                formatter.write_str("the main CPU must be reset before an execution interval")
            }
            Self::ResetEntryOutsideProgram { entry_point } => write!(
                formatter,
                "reset entry point {entry_point:#010x} is not wholly mapped by the board-provided program"
            ),
            Self::ResetProgramCounter(error) => error.fmt(formatter),
            Self::ResetBootVectorsRequireOpcodeView => {
                formatter.write_str("reset from CPS-3 boot vectors requires a prepared opcode view")
            }
            Self::ResetBootVectorOutsideOpcodeView { vector_address } => write!(
                formatter,
                "prepared CPS-3 opcode view does not contain the complete reset vector at {vector_address:#010x}"
            ),
            Self::ResetStackOutsideRam { stack_pointer } => write!(
                formatter,
                "reset stack pointer {stack_pointer:#010x} cannot push an aligned longword into mapped RAM"
            ),
            Self::ResetStackPointer(error) => error.fmt(formatter),
            Self::EmptyIntervalInstructionBudget => {
                formatter.write_str("an execution interval must retire at least one instruction")
            }
            Self::ExternalInterruptVectorRequired { priority } => write!(
                formatter,
                "SH7604 VECMD requires external vector data before asserted IRL{priority} can be accepted"
            ),
            Self::ScsiTraceRequired { pc, access } => write!(
                formatter,
                "SH-2 instruction at PC {pc:#010x} reached the trace-only CPS-3 WD33C93 aperture at {:#010x} (normalized {:#010x}, {:?} {:?}); no controller response was fabricated",
                access.requested_address(),
                access.normalized_address(),
                access.direction(),
                access.width(),
            ),
            Self::BusAccess {
                pc,
                error,
                unmapped_access: Some(access),
            } => write!(
                formatter,
                "SH-2 instruction at PC {pc:#010x} failed a CPS-3 bus access ({:?} {:?} at {:#010x}, normalized {:#010x}): {error}",
                access.direction(),
                access.width(),
                access.requested_address(),
                access.normalized_address(),
            ),
            Self::BusAccess {
                pc,
                error,
                unmapped_access: None,
            } => {
                write!(
                    formatter,
                    "SH-2 instruction at PC {pc:#010x} failed a CPS-3 bus access: {error}"
                )
            }
            Self::Cpu(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Cps3MainCpuError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ResetProgramCounter(error) => Some(error),
            Self::ResetStackPointer(error) => Some(error),
            Self::BusAccess { error, .. } => Some(error),
            Self::Cpu(error) => Some(error),
            Self::ResetRequired
            | Self::ResetEntryOutsideProgram { .. }
            | Self::ResetBootVectorsRequireOpcodeView
            | Self::ResetBootVectorOutsideOpcodeView { .. }
            | Self::ResetStackOutsideRam { .. }
            | Self::EmptyIntervalInstructionBudget
            | Self::ExternalInterruptVectorRequired { .. }
            | Self::ScsiTraceRequired { .. } => None,
        }
    }
}
