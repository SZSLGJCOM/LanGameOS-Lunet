//! Write-only CPS-3 interrupt-acknowledge checkpoints and source latches.
//!
//! This module retains source-latch state only. It does not choose SH7604 priorities/vectors or
//! deliver an interrupt to the CPU; that remains a later interrupt-controller boundary.

pub const CPS3_IRQ12_ACK_ADDRESS: u32 = 0x0510_0000;
pub const CPS3_IRQ10_ACK_ADDRESS: u32 = 0x0511_0000;
pub const CPS3_IRQ14_ACK_ADDRESS: u32 = 0x0512_0000;
pub const CPS3_IRQ6_ACK_ADDRESS: u32 = 0x0513_0000;
pub const CPS3_IRQ_ACK_BYTE_LEN: u32 = 4;

/// One fixed CPS-3 interrupt line with a write-only acknowledge address.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Cps3IrqAckLine {
    Irq12,
    Irq10,
    Irq14,
    Irq6,
}

/// Saturating acknowledge counters for the exact write-only apertures.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3IrqAckState {
    counts: [u32; 4],
    last_acknowledged: Option<Cps3IrqAckLine>,
}

/// Current level state for the four CPS-3 interrupt sources with mapped acknowledge registers.
///
/// It intentionally contains no SH7604 priority, vector, or delivery decision.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3IrqState {
    asserted: [bool; 4],
}

impl Cps3IrqState {
    pub const fn is_asserted(self, line: Cps3IrqAckLine) -> bool {
        self.asserted[line_index(line)]
    }
}

#[derive(Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3IrqLines {
    state: Cps3IrqState,
}

impl Cps3IrqLines {
    pub(crate) const fn state(&self) -> Cps3IrqState {
        self.state
    }

    pub(crate) fn assert(&mut self, line: Cps3IrqAckLine) {
        self.state.asserted[line_index(line)] = true;
    }

    pub(crate) fn clear(&mut self, line: Cps3IrqAckLine) {
        self.state.asserted[line_index(line)] = false;
    }
}

impl Cps3IrqAckState {
    pub const fn count(self, line: Cps3IrqAckLine) -> u32 {
        self.counts[line_index(line)]
    }

    pub const fn last_acknowledged(self) -> Option<Cps3IrqAckLine> {
        self.last_acknowledged
    }
}

#[derive(Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3IrqAcks {
    state: Cps3IrqAckState,
}

impl Cps3IrqAcks {
    pub(crate) const fn state(&self) -> Cps3IrqAckState {
        self.state
    }

    pub(crate) const fn contains_u8(&self, address: u32) -> bool {
        line_for_span(address, 1).is_some()
    }

    pub(crate) const fn contains_u16(&self, address: u32) -> bool {
        address & 1 == 0 && line_for_span(address, 2).is_some()
    }

    pub(crate) const fn contains_u32(&self, address: u32) -> bool {
        address & 3 == 0 && line_for_span(address, 4).is_some()
    }

    pub(crate) fn acknowledge_u8(&mut self, address: u32) -> Option<Cps3IrqAckLine> {
        self.record(address, 1, 0)
    }

    pub(crate) fn acknowledge_u16(&mut self, address: u32) -> Option<Cps3IrqAckLine> {
        self.record(address, 2, 1)
    }

    pub(crate) fn acknowledge_u32(&mut self, address: u32) -> Option<Cps3IrqAckLine> {
        self.record(address, 4, 3)
    }

    fn record(
        &mut self,
        address: u32,
        byte_len: u32,
        alignment_mask: u32,
    ) -> Option<Cps3IrqAckLine> {
        if address & alignment_mask != 0 {
            return None;
        }
        let line = line_for_span(address, byte_len)?;
        let index = line_index(line);
        self.state.counts[index] = self.state.counts[index].saturating_add(1);
        self.state.last_acknowledged = Some(line);
        Some(line)
    }
}

const fn line_index(line: Cps3IrqAckLine) -> usize {
    match line {
        Cps3IrqAckLine::Irq12 => 0,
        Cps3IrqAckLine::Irq10 => 1,
        Cps3IrqAckLine::Irq14 => 2,
        Cps3IrqAckLine::Irq6 => 3,
    }
}

const fn line_for_span(address: u32, byte_len: u32) -> Option<Cps3IrqAckLine> {
    let Some(end) = address.checked_add(byte_len) else {
        return None;
    };
    let mappings = [
        (CPS3_IRQ12_ACK_ADDRESS, Cps3IrqAckLine::Irq12),
        (CPS3_IRQ10_ACK_ADDRESS, Cps3IrqAckLine::Irq10),
        (CPS3_IRQ14_ACK_ADDRESS, Cps3IrqAckLine::Irq14),
        (CPS3_IRQ6_ACK_ADDRESS, Cps3IrqAckLine::Irq6),
    ];
    let mut index = 0;
    while index < mappings.len() {
        let (base, line) = mappings[index];
        if base <= address && end <= base + CPS3_IRQ_ACK_BYTE_LEN {
            return Some(line);
        }
        index += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lanes_inside_four_exact_apertures_record_saturating_acknowledgements() {
        let mut acks = Cps3IrqAcks::default();
        for (address, line) in [
            (CPS3_IRQ12_ACK_ADDRESS, Cps3IrqAckLine::Irq12),
            (CPS3_IRQ10_ACK_ADDRESS, Cps3IrqAckLine::Irq10),
            (CPS3_IRQ14_ACK_ADDRESS, Cps3IrqAckLine::Irq14),
            (CPS3_IRQ6_ACK_ADDRESS, Cps3IrqAckLine::Irq6),
        ] {
            assert!(acks.contains_u8(address));
            assert!(acks.contains_u8(address + 3));
            assert!(acks.contains_u16(address));
            assert!(acks.contains_u16(address + 2));
            assert!(acks.contains_u32(address));
            assert!(!acks.contains_u16(address + 3));
            assert!(!acks.contains_u32(address + 2));
            assert!(!acks.contains_u8(address + CPS3_IRQ_ACK_BYTE_LEN));
            assert_eq!(acks.acknowledge_u8(address + 1), Some(line));
            assert_eq!(acks.acknowledge_u16(address + 2), Some(line));
            assert_eq!(acks.acknowledge_u32(address), Some(line));
            assert_eq!(acks.state().count(line), 3);
            assert_eq!(acks.state().last_acknowledged(), Some(line));
            assert_eq!(acks.acknowledge_u32(address + 2), None);
        }
    }

    #[test]
    fn source_latches_are_level_sensitive_and_independent_by_line() {
        let mut lines = Cps3IrqLines::default();
        lines.assert(Cps3IrqAckLine::Irq10);
        lines.assert(Cps3IrqAckLine::Irq12);
        assert!(lines.state().is_asserted(Cps3IrqAckLine::Irq10));
        assert!(lines.state().is_asserted(Cps3IrqAckLine::Irq12));
        assert!(!lines.state().is_asserted(Cps3IrqAckLine::Irq14));

        lines.clear(Cps3IrqAckLine::Irq10);
        assert!(!lines.state().is_asserted(Cps3IrqAckLine::Irq10));
        assert!(lines.state().is_asserted(Cps3IrqAckLine::Irq12));
    }
}
