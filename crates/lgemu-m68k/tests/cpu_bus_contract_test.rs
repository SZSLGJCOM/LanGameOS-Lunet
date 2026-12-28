use lgemu_m68k::{Cpu68000Lite, M68kBus, M68kStepError, M68kTerminalFaultKind};

const MEMORY_SIZE: usize = 0x1000;

struct TestBus {
    bytes: Vec<u8>,
    instruction_overrides: Vec<(u32, u16)>,
    halted: bool,
    irq_pending: u16,
}

impl TestBus {
    fn new() -> Self {
        Self {
            bytes: vec![0; MEMORY_SIZE],
            instruction_overrides: Vec::new(),
            halted: false,
            irq_pending: 0,
        }
    }

    fn override_instruction16(&mut self, address: u32, value: u16) {
        self.instruction_overrides.push((address, value));
    }

    fn range(&self, address: u32, size: usize) -> Result<std::ops::Range<usize>, String> {
        let start = usize::try_from(address).map_err(|_| "address overflow".to_string())?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| "address overflow".to_string())?;
        if end > self.bytes.len() {
            return Err(format!("test bus address {address:#010x} is out of bounds"));
        }
        Ok(start..end)
    }

    fn require_aligned(address: u32) -> Result<(), String> {
        if address & 1 != 0 {
            return Err(format!("unaligned test bus access at {address:#010x}"));
        }
        Ok(())
    }
}

impl M68kBus for TestBus {
    fn read8(&self, address: u32) -> Result<u8, String> {
        Ok(self.bytes[self.range(address, 1)?.start])
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        Self::require_aligned(address)?;
        let range = self.range(address, 2)?;
        Ok(u16::from_be_bytes(self.bytes[range].try_into().unwrap()))
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        Self::require_aligned(address)?;
        let range = self.range(address, 4)?;
        Ok(u32::from_be_bytes(self.bytes[range].try_into().unwrap()))
    }

    fn read_instruction16(&self, address: u32) -> Result<u16, String> {
        self.instruction_overrides
            .iter()
            .rev()
            .find(|(override_address, _)| *override_address == address)
            .map(|(_, value)| Ok(*value))
            .unwrap_or_else(|| self.read16(address))
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        let index = self.range(address, 1)?.start;
        self.bytes[index] = value;
        Ok(())
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        Self::require_aligned(address)?;
        let range = self.range(address, 2)?;
        self.bytes[range].copy_from_slice(&value.to_be_bytes());
        Ok(())
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        Self::require_aligned(address)?;
        let range = self.range(address, 4)?;
        self.bytes[range].copy_from_slice(&value.to_be_bytes());
        Ok(())
    }

    fn halt_requested(&self) -> bool {
        self.halted
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halted = halted;
    }

    fn raise_irq_pending(&mut self, level: u8) {
        self.irq_pending |= 1 << level.clamp(1, 7);
    }
}

#[test]
fn instruction_fetch_can_differ_from_data_at_the_same_address() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0xffff).unwrap();
    bus.override_instruction16(0x100, 0x4e71); // NOP
    let mut cpu = Cpu68000Lite::new(0x100);

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x102);
    assert_eq!(bus.read16(0x100).unwrap(), 0xffff);
}

#[test]
fn instruction_extensions_use_opcode_view_while_operands_use_data_view() {
    let mut bus = TestBus::new();
    for address in (0x100..0x110).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write32(0x300, 0xdead_beef).unwrap();

    // MOVE.W #$beef,D0: both the opcode and its immediate extension are
    // instruction-stream words, while ordinary reads retain the raw bytes.
    bus.override_instruction16(0x100, 0x303c);
    bus.override_instruction16(0x102, 0xbeef);

    // MOVE.L #$12345678,D1: the default instruction-longword path must compose
    // both transformed instruction words rather than call the data read32.
    bus.override_instruction16(0x104, 0x223c);
    bus.override_instruction16(0x106, 0x1234);
    bus.override_instruction16(0x108, 0x5678);

    // MOVE.L ($00000300).L,D2: the absolute address is an instruction-stream
    // extension, but the value at that resolved address remains a data read.
    bus.override_instruction16(0x10a, 0x2439);
    bus.override_instruction16(0x10c, 0x0000);
    bus.override_instruction16(0x10e, 0x0300);

    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.step(&mut bus).unwrap();
    cpu.step(&mut bus).unwrap();
    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.d[0] & 0xffff, 0xbeef);
    assert_eq!(cpu.d[1], 0x1234_5678);
    assert_eq!(cpu.d[2], 0xdead_beef);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(bus.read32(0x106).unwrap(), 0xffff_ffff);
    assert_eq!(bus.read32(0x300).unwrap(), 0xdead_beef);
}

#[test]
fn pea_pc_relative_uses_the_extension_address_as_its_base_and_pushes_through_data_bus() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0xffff).unwrap();
    bus.write16(0x102, 0xffff).unwrap();
    bus.write32(0x7fc, 0xdead_beef).unwrap();
    // PEA ($01fe,PC). The PC-relative base is the extension address $0102,
    // and the extension must come from the opcode view.
    bus.override_instruction16(0x100, 0x487a);
    bus.override_instruction16(0x102, 0x01fe);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x800;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[7], 0x7fc);
    assert_eq!(cpu.sr, 0x2717);
    assert_eq!(bus.read32(0x7fc).unwrap(), 0x300);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
}

#[test]
fn test_bus_is_bounded_and_big_endian() {
    let mut bus = TestBus::new();

    bus.write32(0x20, 0x1234_5678).unwrap();

    assert_eq!(&bus.bytes[0x20..0x24], &[0x12, 0x34, 0x56, 0x78]);
    assert_eq!(bus.read8(0x21).unwrap(), 0x34);
    assert_eq!(bus.read16(0x22).unwrap(), 0x5678);
    assert!(bus.read32(MEMORY_SIZE as u32).is_err());
}

#[test]
fn reset_vectors_and_basic_instructions_use_the_shared_bus() {
    let mut bus = TestBus::new();
    bus.write32(0, 0x0000_0f00).unwrap();
    bus.write32(4, 0x0000_0100).unwrap();
    bus.write16(0x100, 0x4e71).unwrap(); // NOP
    bus.write16(0x102, 0x72fe).unwrap(); // MOVEQ #-2,D1
    bus.write16(0x104, 0x303c).unwrap(); // MOVE.W #$beef,D0
    bus.write16(0x106, 0xbeef).unwrap();
    bus.write16(0x108, 0x20bc).unwrap(); // MOVE.L #$12345678,(A0)
    bus.write32(0x10a, 0x1234_5678).unwrap();

    let mut cpu = Cpu68000Lite::new(0x222);
    cpu.a[0] = 0x200;
    cpu.apply_reset_vectors(&mut bus).unwrap();
    assert_eq!(cpu.a[7], 0x0f00);
    assert_eq!(cpu.pc, 0x100);
    assert_eq!(cpu.sr, 0x2700);

    cpu.step(&mut bus).unwrap();
    cpu.step(&mut bus).unwrap();
    cpu.step(&mut bus).unwrap();
    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.d[1], 0xffff_fffe);
    assert_eq!(cpu.d[0] & 0xffff, 0xbeef);
    assert_eq!(bus.read32(0x200).unwrap(), 0x1234_5678);
}

#[test]
fn immediate_moves_distinguish_indirect_and_postincrement_destination_modes() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x10bc).unwrap(); // MOVE.B #$12,(A0)
    bus.write16(0x102, 0x0012).unwrap();
    bus.write16(0x104, 0x10fc).unwrap(); // MOVE.B #$34,(A0)+
    bus.write16(0x106, 0x0034).unwrap();
    bus.write16(0x108, 0x30bc).unwrap(); // MOVE.W #$5678,(A0)
    bus.write16(0x10a, 0x5678).unwrap();
    bus.write16(0x10c, 0x30fc).unwrap(); // MOVE.W #$9abc,(A0)+
    bus.write16(0x10e, 0x9abc).unwrap();
    bus.write16(0x110, 0x20bc).unwrap(); // MOVE.L #$12345678,(A0)
    bus.write32(0x112, 0x1234_5678).unwrap();
    bus.write16(0x116, 0x20fc).unwrap(); // MOVE.L #$89abcdef,(A0)+
    bus.write32(0x118, 0x89ab_cdef).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x300;

    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.a[0], 0x300);
    assert_eq!(bus.read8(0x300).unwrap(), 0x12);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.a[0], 0x301);
    assert_eq!(bus.read8(0x300).unwrap(), 0x34);

    cpu.a[0] = 0x304;
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.a[0], 0x304);
    assert_eq!(bus.read16(0x304).unwrap(), 0x5678);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.a[0], 0x306);
    assert_eq!(bus.read16(0x304).unwrap(), 0x9abc);

    cpu.a[0] = 0x308;
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.a[0], 0x308);
    assert_eq!(bus.read32(0x308).unwrap(), 0x1234_5678);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.a[0], 0x30c);
    assert_eq!(bus.read32(0x308).unwrap(), 0x89ab_cdef);
}

#[test]
fn immediate_moves_cover_absolute_short_and_long_destinations() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x11fc).unwrap(); // MOVE.B #$80,($0300).W
    bus.write16(0x102, 0x0080).unwrap();
    bus.write16(0x104, 0x0300).unwrap();
    bus.write16(0x106, 0x13fc).unwrap(); // MOVE.B #$7f,($00000301).L
    bus.write16(0x108, 0x007f).unwrap();
    bus.write32(0x10a, 0x0000_0301).unwrap();
    bus.write16(0x10e, 0x31fc).unwrap(); // MOVE.W #$8001,($0302).W
    bus.write16(0x110, 0x8001).unwrap();
    bus.write16(0x112, 0x0302).unwrap();
    bus.write16(0x114, 0x33fc).unwrap(); // MOVE.W #$7fff,($00000304).L
    bus.write16(0x116, 0x7fff).unwrap();
    bus.write32(0x118, 0x0000_0304).unwrap();
    bus.write16(0x11c, 0x21fc).unwrap(); // MOVE.L #0,($0306).W
    bus.write32(0x11e, 0).unwrap();
    bus.write16(0x122, 0x0306).unwrap();
    bus.write16(0x124, 0x23fc).unwrap(); // MOVE.L #$80000001,($0000030a).L
    bus.write32(0x126, 0x8000_0001).unwrap();
    bus.write32(0x12a, 0x0000_030a).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.sr = 0x2717;

    for (expected_pc, expected_ccr) in [
        (0x106, 0x18),
        (0x10e, 0x10),
        (0x114, 0x18),
        (0x11c, 0x10),
        (0x124, 0x14),
        (0x12e, 0x18),
    ] {
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.pc, expected_pc);
        assert_eq!(cpu.sr & 0x1f, expected_ccr);
    }

    assert_eq!(bus.read8(0x300).unwrap(), 0x80);
    assert_eq!(bus.read8(0x301).unwrap(), 0x7f);
    assert_eq!(bus.read16(0x302).unwrap(), 0x8001);
    assert_eq!(bus.read16(0x304).unwrap(), 0x7fff);
    assert_eq!(bus.read32(0x306).unwrap(), 0);
    assert_eq!(bus.read32(0x30a).unwrap(), 0x8000_0001);
}

struct AddressTraceBus {
    bytes: Vec<u8>,
    writes: Vec<(u32, u8)>,
    halted: bool,
}

impl AddressTraceBus {
    fn new() -> Self {
        Self {
            bytes: vec![0; MEMORY_SIZE],
            writes: Vec::new(),
            halted: false,
        }
    }

    fn put16(&mut self, address: usize, value: u16) {
        self.bytes[address..address + 2].copy_from_slice(&value.to_be_bytes());
    }
}

impl M68kBus for AddressTraceBus {
    fn read8(&self, address: u32) -> Result<u8, String> {
        self.bytes
            .get(address as usize)
            .copied()
            .ok_or_else(|| format!("trace bus read out of bounds at {address:#010x}"))
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        if address & 1 != 0 {
            return Err(format!("unaligned trace bus read at {address:#010x}"));
        }
        let start = address as usize;
        let bytes: [u8; 2] = self
            .bytes
            .get(start..start + 2)
            .ok_or_else(|| format!("trace bus read out of bounds at {address:#010x}"))?
            .try_into()
            .unwrap();
        Ok(u16::from_be_bytes(bytes))
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        let high = self.read16(address)?;
        let low = self.read16(address.wrapping_add(2))?;
        Ok((u32::from(high) << 16) | u32::from(low))
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        self.writes.push((address, value));
        Ok(())
    }

    fn write16(&mut self, _address: u32, _value: u16) -> Result<(), String> {
        unreachable!("sign-extension fixture performs only a byte write")
    }

    fn write32(&mut self, _address: u32, _value: u32) -> Result<(), String> {
        unreachable!("sign-extension fixture performs only a byte write")
    }

    fn halt_requested(&self) -> bool {
        self.halted
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halted = halted;
    }

    fn raise_irq_pending(&mut self, _level: u8) {}
}

#[test]
fn absolute_short_destination_is_sign_extended() {
    let mut bus = AddressTraceBus::new();
    bus.put16(0x100, 0x11fc); // MOVE.B #$a5,($ff80).W
    bus.put16(0x102, 0x00a5);
    bus.put16(0x104, 0xff80);
    let mut cpu = Cpu68000Lite::new(0x100);

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x106);
    assert_eq!(bus.writes, vec![(0xffff_ff80, 0xa5)]);
}

#[test]
fn immediate_and_absolute_destination_extensions_use_instruction_view() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.override_instruction16(0x100, 0x33fc); // MOVE.W #$8001,($00000300).L
    bus.override_instruction16(0x102, 0x8001);
    bus.override_instruction16(0x104, 0x0000);
    bus.override_instruction16(0x106, 0x0300);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x108);
    assert_eq!(cpu.sr & 0x1f, 0x18);
    assert_eq!(bus.read16(0x300).unwrap(), 0x8001);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(bus.read32(0x104).unwrap(), 0xffff_ffff);
}

#[test]
fn clear_word_absolute_long_uses_instruction_address_and_preserves_extend() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write16(0x300, 0xa55a).unwrap();
    // CLR.W ($00000300).L. Both extension words must come from the opcode
    // view, while the zeroing write goes through the ordinary data view.
    bus.override_instruction16(0x100, 0x4279);
    bus.override_instruction16(0x102, 0x0000);
    bus.override_instruction16(0x104, 0x0300);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.sr = 0x271b;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x106);
    assert_eq!(bus.read16(0x300).unwrap(), 0);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(bus.read32(0x104).unwrap(), 0xffff_ffff);
    // X remains set; N/V/C clear and Z sets.
    assert_eq!(cpu.sr & 0x001f, 0x0014);
}

#[test]
fn clear_word_displaced_address_uses_instruction_extension() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write16(0x300, 0xa55a).unwrap();
    // CLR.W (-2,A5). The displacement comes from the opcode view, while the
    // zeroing write is a data-bus operation.
    bus.override_instruction16(0x100, 0x426d);
    bus.override_instruction16(0x102, 0xfffe);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[5] = 0x302;
    cpu.sr = 0x271b;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(bus.read16(0x300).unwrap(), 0);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // X remains set; N/V/C clear and Z sets.
    assert_eq!(cpu.sr & 0x001f, 0x0014);
}

#[test]
fn move_byte_immediate_displaced_address_uses_instruction_extensions() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write8(0x300, 0xa5).unwrap();
    // MOVE.B #$80,(-2,A5). Both the immediate source and the displacement
    // must use the opcode view; the byte write is a data-bus operation.
    bus.override_instruction16(0x100, 0x1b7c);
    bus.override_instruction16(0x102, 0x0080);
    bus.override_instruction16(0x104, 0xfffe);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[5] = 0x302;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x106);
    assert_eq!(bus.read8(0x300).unwrap(), 0x80);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(bus.read32(0x104).unwrap(), 0xffff_ffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the byte result.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_word_register_displaced_address_uses_instruction_extension() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write16(0x300, 0xa55a).unwrap();
    // MOVE.W D0,(-4,A5). Its sole destination displacement comes from the
    // opcode view; the word write must remain on the data bus.
    bus.override_instruction16(0x100, 0x3b40);
    bus.override_instruction16(0x102, 0xfffc);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[5] = 0x304;
    cpu.d[0] = 0xa1b2_8001;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(bus.read16(0x300).unwrap(), 0x8001);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the word result.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_word_register_postincrement_updates_address_after_data_write() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x36c0).unwrap(); // MOVE.W D0,(A3)+
    bus.write16(0x300, 0xa55a).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[3] = 0x300;
    cpu.d[0] = 0xa1b2_8001;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x102);
    assert_eq!(bus.read16(0x300).unwrap(), 0x8001);
    assert_eq!(cpu.a[3], 0x302);
    // MOVE preserves X, clears V/C, and derives N/Z from the word result.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_word_register_predecrement_updates_address_before_the_data_write() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x3f00).unwrap(); // MOVE.W D0,-(A7)
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x302;
    cpu.d[0] = 0xa1b2_8001;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x102);
    assert_eq!(cpu.a[7], 0x300);
    assert_eq!(bus.read16(0x300).unwrap(), 0x8001);
    // MOVE preserves X, clears V/C, and derives N/Z from the word result.
    assert_eq!(cpu.sr & 0x001f, 0x0018);

    let mut failed_bus = TestBus::new();
    failed_bus.write16(0x100, 0x3f00).unwrap();
    let mut failed_cpu = Cpu68000Lite::new(0x100);
    failed_cpu.a[7] = 1;
    failed_cpu.d[0] = 0x0000_1234;
    failed_cpu.sr = 0x2713;

    let error = failed_cpu.step(&mut failed_bus).unwrap_err();

    assert!(error.contains("unaligned"), "{error}");
    assert_eq!(failed_cpu.pc, 0x102);
    assert_eq!(failed_cpu.a[7], 0xffff_ffff);
    assert_eq!(failed_cpu.sr, 0x2713);
}

#[test]
fn movea_long_postincrement_commits_after_the_data_read_and_preserves_ccr() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x225e).unwrap(); // MOVEA.L (A6)+,A1
    bus.write32(0x300, 0x89ab_cdef).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[1] = 0x1122_3344;
    cpu.a[6] = 0x300;
    cpu.sr = 0x271f;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x102);
    assert_eq!(cpu.a[1], 0x89ab_cdef);
    assert_eq!(cpu.a[6], 0x304);
    assert_eq!(cpu.sr, 0x271f);

    let mut failed_bus = TestBus::new();
    failed_bus.write16(0x100, 0x225e).unwrap(); // MOVEA.L (A6)+,A1
    let mut failed_cpu = Cpu68000Lite::new(0x100);
    failed_cpu.a[1] = 0x1122_3344;
    failed_cpu.a[6] = MEMORY_SIZE as u32;
    failed_cpu.sr = 0x271f;

    let error = failed_cpu.step(&mut failed_bus).unwrap_err();

    assert!(error.contains("out of bounds"), "{error}");
    assert_eq!(failed_cpu.pc, 0x102);
    assert_eq!(failed_cpu.a[1], 0x1122_3344);
    assert_eq!(failed_cpu.a[6], MEMORY_SIZE as u32);
    assert_eq!(failed_cpu.sr, 0x271f);
}

#[test]
fn movea_long_postincrement_handles_register_aliases_and_a7() {
    let mut alias_bus = TestBus::new();
    alias_bus.write16(0x100, 0x2c5e).unwrap(); // MOVEA.L (A6)+,A6
    alias_bus.write32(0x300, 0x1234_5678).unwrap();
    let mut alias_cpu = Cpu68000Lite::new(0x100);
    alias_cpu.a[6] = 0x300;
    alias_cpu.sr = 0x2715;

    alias_cpu.step(&mut alias_bus).unwrap();

    assert_eq!(alias_cpu.pc, 0x102);
    assert_eq!(alias_cpu.a[6], 0x1234_5678);
    assert_eq!(alias_cpu.sr, 0x2715);

    let mut failed_alias_bus = TestBus::new();
    failed_alias_bus.write16(0x100, 0x2c5e).unwrap(); // MOVEA.L (A6)+,A6
    let mut failed_alias_cpu = Cpu68000Lite::new(0x100);
    failed_alias_cpu.a[6] = MEMORY_SIZE as u32;
    failed_alias_cpu.sr = 0x2715;

    let error = failed_alias_cpu.step(&mut failed_alias_bus).unwrap_err();

    assert!(error.contains("out of bounds"), "{error}");
    assert_eq!(failed_alias_cpu.pc, 0x102);
    assert_eq!(failed_alias_cpu.a[6], MEMORY_SIZE as u32);
    assert_eq!(failed_alias_cpu.sr, 0x2715);

    let mut a7_bus = TestBus::new();
    a7_bus.write16(0x100, 0x225f).unwrap(); // MOVEA.L (A7)+,A1
    a7_bus.write32(0x300, 0x7654_3210).unwrap();
    let mut a7_cpu = Cpu68000Lite::new(0x100);
    a7_cpu.a[7] = 0x300;
    a7_cpu.sr = 0x271b;

    a7_cpu.step(&mut a7_bus).unwrap();

    assert_eq!(a7_cpu.pc, 0x102);
    assert_eq!(a7_cpu.a[1], 0x7654_3210);
    assert_eq!(a7_cpu.a[7], 0x304);
    assert_eq!(a7_cpu.sr, 0x271b);
}

#[test]
fn move_long_pc_brief_indexed_uses_opcode_extension_and_data_operand() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write32(0x116, 0xdead_beef).unwrap();
    // MOVE.L (4,PC,D0.L),D0. The PC base is the extension-word address
    // (0x102), so with D0=0x10 the data read is from 0x116.
    bus.override_instruction16(0x100, 0x203b);
    bus.override_instruction16(0x102, 0x0804);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x10;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.d[0], 0xdead_beef);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the loaded longword.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn movea_long_pc_brief_indexed_uses_opcode_extension_and_preserves_ccr() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write32(0x0f4, 0xdead_beef).unwrap();
    // MOVEA.L (-8,PC,D2.W),A1. The PC base is the extension-word address
    // (0x102), and D2.W sign-extends to -6, yielding data address 0x0f4.
    bus.override_instruction16(0x100, 0x227b);
    bus.override_instruction16(0x102, 0x20f8);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[1] = 0xa1b2_c3d4;
    cpu.d[2] = 0xface_fffa;
    cpu.sr = 0x271f;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[1], 0xdead_beef);
    assert_eq!(cpu.d[2], 0xface_fffa);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(cpu.sr, 0x271f);
}

#[test]
fn move_word_pc_brief_indexed_preserves_upper_register_word_and_uses_signed_index() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write16(0x0f4, 0x8001).unwrap();
    // MOVE.W (-8,PC,D1.W),D0. The PC base is the extension-word address
    // (0x102), and D1.W sign-extends to -6, yielding data address 0x0f4.
    bus.override_instruction16(0x100, 0x303b);
    bus.override_instruction16(0x102, 0x10f8);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xa1b2_1234;
    cpu.d[1] = 0xface_fffa;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.d[0], 0xa1b2_8001);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the word result.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn compare_byte_displaced_address_uses_instruction_extension_and_sets_subtraction_flags() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write8(0x300, 0x80).unwrap();
    // CMP.B (-2,A0),D0. The displacement comes from the opcode view while
    // the compared byte is a normal data access. 0x7f - 0x80 overflows and
    // borrows, exercising N/V/C while X remains set.
    bus.override_instruction16(0x100, 0xb028);
    bus.override_instruction16(0x102, 0xfffe);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x302;
    cpu.d[0] = 0xa1b2_7f7f;
    cpu.sr = 0x2714;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[0], 0x302);
    assert_eq!(cpu.d[0], 0xa1b2_7f7f);
    assert_eq!(bus.read8(0x300).unwrap(), 0x80);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // X remains set; result is negative, zero clears, signed overflow and
    // unsigned borrow both set.
    assert_eq!(cpu.sr & 0x001f, 0x001b);
}

#[test]
fn test_byte_displaced_address_uses_instruction_extension_and_preserves_x() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write8(0x300, 0x80).unwrap();
    // TST.B (-2,A5). The displacement must use the opcode view while the
    // byte being tested is read through the ordinary data view.
    bus.override_instruction16(0x100, 0x4a2d);
    bus.override_instruction16(0x102, 0xfffe);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[5] = 0x302;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[5], 0x302);
    assert_eq!(bus.read8(0x300).unwrap(), 0x80);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // X remains set; N follows the byte and Z/V/C clear.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn test_byte_a4_brief_indexed_uses_opcode_extension_and_data_operand() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write8(0x2fe, 0x80).unwrap();
    // TST.B (-2,A4,D1.W). D1.W sign-extends to -2, so A4=0x302 yields the
    // normal data-bus address 0x2fe. The extension itself is opcode-view data.
    bus.override_instruction16(0x100, 0x4a34);
    bus.override_instruction16(0x102, 0x10fe);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[4] = 0x302;
    cpu.d[1] = 0xface_fffe;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[4], 0x302);
    assert_eq!(cpu.d[1], 0xface_fffe);
    assert_eq!(bus.read8(0x2fe).unwrap(), 0x80);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // TST preserves X, sets N from the byte, clears Z/V/C.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn clear_byte_displaced_address_uses_instruction_extension_and_preserves_x() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write8(0x300, 0xa5).unwrap();
    // CLR.B (-2,A5). The extension belongs to the opcode view and the clear
    // is a normal data-bus write.
    bus.override_instruction16(0x100, 0x422d);
    bus.override_instruction16(0x102, 0xfffe);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[5] = 0x302;
    cpu.sr = 0x271b;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[5], 0x302);
    assert_eq!(bus.read8(0x300).unwrap(), 0);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // X remains set; CLR sets Z and clears N/V/C.
    assert_eq!(cpu.sr & 0x001f, 0x0014);
}

#[test]
fn move_long_address_register_to_predecrement_address_updates_destination_and_flags() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x2308).unwrap(); // MOVE.L A0,-(A1)
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x8000_0001;
    cpu.a[1] = 0x304;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x102);
    assert_eq!(cpu.a[0], 0x8000_0001);
    assert_eq!(cpu.a[1], 0x300);
    assert_eq!(bus.read32(0x300).unwrap(), 0x8000_0001);
    // MOVE preserves X, clears V/C, and derives N/Z from the longword.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_long_address_register_to_displaced_address_uses_instruction_extension_and_flags() {
    let mut bus = TestBus::new();
    for address in (0x100..0x106).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    // MOVE.L A1,(-4,A5). The displacement must come from the opcode view;
    // the resolved longword store remains an ordinary data-bus write.
    bus.override_instruction16(0x100, 0x2b49);
    bus.override_instruction16(0x102, 0xfffc);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[1] = 0x8000_0001;
    cpu.a[5] = 0x304;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[1], 0x8000_0001);
    assert_eq!(cpu.a[5], 0x304);
    assert_eq!(bus.read32(0x300).unwrap(), 0x8000_0001);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the longword.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_long_address_register_to_brief_indexed_address_uses_opcode_extension_and_flags() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    // MOVE.L A1,(4,A5,D0.L). The indexed extension is instruction-stream
    // data; the resolved longword store remains a normal data-bus write.
    bus.override_instruction16(0x100, 0x2b89);
    bus.override_instruction16(0x102, 0x0804);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[1] = 0x8000_0001;
    cpu.a[5] = 0x300;
    cpu.d[0] = 0x10;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[1], 0x8000_0001);
    assert_eq!(cpu.a[5], 0x300);
    assert_eq!(cpu.d[0], 0x10);
    assert_eq!(bus.read32(0x314).unwrap(), 0x8000_0001);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the longword.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_long_address_register_to_brief_indexed_address_write_error_preserves_registers_and_ccr() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x2b89).unwrap(); // MOVE.L A1,(4,A5,D0.L)
    bus.write16(0x102, 0x0804).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[1] = 0x8000_0001;
    cpu.a[5] = (MEMORY_SIZE - 8) as u32;
    cpu.d[0] = 4;
    cpu.sr = 0x2717;

    let error = cpu.step(&mut bus).unwrap_err();

    assert!(error.contains("out of bounds"), "{error}");
    // The indexed extension was fetched successfully before the data-bus
    // write fault, so PC advances while architectural registers and CCR stay
    // unchanged.
    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.a[1], 0x8000_0001);
    assert_eq!(cpu.a[5], (MEMORY_SIZE - 8) as u32);
    assert_eq!(cpu.d[0], 4);
    assert_eq!(cpu.sr, 0x2717);
}

#[test]
fn compare_immediate_byte_absolute_long_uses_instruction_extensions() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write8(0x300, 1).unwrap();
    // CMPI.B #$02,($00000300).L. Immediate and address extensions must be
    // opcode reads; the compared byte must remain an ordinary data read.
    bus.override_instruction16(0x100, 0x0c39);
    bus.override_instruction16(0x102, 0x0002);
    bus.override_instruction16(0x104, 0x0000);
    bus.override_instruction16(0x106, 0x0300);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.sr = 0x2710;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x108);
    assert_eq!(bus.read8(0x300).unwrap(), 1);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(bus.read32(0x104).unwrap(), 0xffff_ffff);
    // X remains set; 1 - 2 is negative and has a subtraction borrow.
    assert_eq!(cpu.sr & 0x001f, 0x0019);
}

#[test]
fn move_word_immediate_displaced_address_uses_instruction_extensions() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write16(0x300, 0xa55a).unwrap();
    // MOVE.W #$8001,(-4,A5). The immediate source and destination
    // displacement must be fetched from the opcode view.
    bus.override_instruction16(0x100, 0x3b7c);
    bus.override_instruction16(0x102, 0x8001);
    bus.override_instruction16(0x104, 0xfffc);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[5] = 0x304;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x106);
    assert_eq!(bus.read16(0x300).unwrap(), 0x8001);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(bus.read32(0x104).unwrap(), 0xffff_ffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the word result.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_word_immediate_brief_indexed_address_uses_opcode_extensions_and_data_write() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    bus.write16(0x314, 0xa55a).unwrap();
    // MOVE.W #$8001,(4,A4,D0.L). The source immediate and brief index
    // extension must be read through the instruction view, while the result
    // remains a normal data-bus write.
    bus.override_instruction16(0x100, 0x39bc);
    bus.override_instruction16(0x102, 0x8001);
    bus.override_instruction16(0x104, 0x0804);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[4] = 0x300;
    cpu.d[0] = 0x10;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x106);
    assert_eq!(cpu.a[4], 0x300);
    assert_eq!(cpu.d[0], 0x10);
    assert_eq!(bus.read16(0x314).unwrap(), 0x8001);
    assert_eq!(bus.read16(0x102).unwrap(), 0xffff);
    assert_eq!(bus.read16(0x104).unwrap(), 0xffff);
    // MOVE preserves X, clears V/C, and derives N/Z from the word result.
    assert_eq!(cpu.sr & 0x001f, 0x0018);
}

#[test]
fn move_word_immediate_brief_indexed_ignores_extension_bits_eight_to_ten() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x39bc).unwrap(); // MOVE.W #imm,(d8,A4,Xn)
    bus.write16(0x102, 0x8001).unwrap();
    // The 68000 decodes only D/A, register, W/L and d8 from a brief
    // extension; bits 8-10 (68020 scale/full-format) are ignored, so this
    // is (4,A4,D0.W).
    bus.write16(0x104, 0x0104).unwrap();
    bus.write16(0x314, 0xa55a).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[4] = 0x300;
    cpu.d[0] = 0x10;
    cpu.sr = 0x2717;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x106);
    assert_eq!(cpu.a[4], 0x300);
    assert_eq!(bus.read16(0x314).unwrap(), 0x8001);
    // MOVE preserves X, clears V/C, and derives N/Z from the word result.
    assert_eq!(cpu.sr, 0x2718);
}

#[test]
fn adda_long_immediate_uses_opcode_view_and_preserves_ccr() {
    let mut bus = TestBus::new();
    for address in (0x100..0x108).step_by(2) {
        bus.write16(address, 0xffff).unwrap();
    }
    // ADDA.L #$87654321,A1. Its long immediate must use instruction reads;
    // ADDA does not modify the condition-code register.
    bus.override_instruction16(0x100, 0xd3fc);
    bus.override_instruction16(0x102, 0x8765);
    bus.override_instruction16(0x104, 0x4321);
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[1] = 0x1234_5678;
    cpu.sr = 0x271f;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x106);
    assert_eq!(cpu.a[1], 0x9999_9999);
    assert_eq!(bus.read32(0x102).unwrap(), 0xffff_ffff);
    assert_eq!(cpu.sr, 0x271f);
}

#[test]
fn cmpa_long_address_registers_updates_ccr_without_mutating_registers() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0xb1c9).unwrap(); // CMPA.L A1,A0
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 1;
    cpu.a[1] = 2;
    cpu.sr = 0x2710;

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x102);
    assert_eq!(cpu.a[0], 1);
    assert_eq!(cpu.a[1], 2);
    // X remains set; 1 - 2 is negative and incurs a subtraction borrow.
    assert_eq!(cpu.sr & 0x001f, 0x0019);
}

#[test]
fn immediate_absolute_destination_error_preserves_flags() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x13fc).unwrap(); // MOVE.B #$80,($00001000).L
    bus.write16(0x102, 0x0080).unwrap();
    bus.write32(0x104, MEMORY_SIZE as u32).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.sr = 0x2715;

    let error = cpu.step(&mut bus).unwrap_err();

    assert!(error.contains("out of bounds"), "{error}");
    assert_eq!(cpu.pc, 0x108);
    assert_eq!(cpu.sr, 0x2715);
}

#[test]
fn reset_uses_opcode_view_while_trap_and_irq_vectors_use_data_view() {
    let mut bus = TestBus::new();
    bus.write32(0, 0x1111_1111).unwrap();
    bus.write32(4, 0x2222_2222).unwrap();
    bus.override_instruction16(0, 0x0000);
    bus.override_instruction16(2, 0x0f00);
    bus.override_instruction16(4, 0x0000);
    bus.override_instruction16(6, 0x0100);

    let trap0_vector = 32 * 4;
    bus.write32(trap0_vector, 0x0000_0300).unwrap();
    bus.override_instruction16(trap0_vector, 0x0000);
    bus.override_instruction16(trap0_vector + 2, 0x0400);

    let irq2_vector = (24 + 2) * 4;
    bus.write32(irq2_vector, 0x0000_0500).unwrap();
    bus.override_instruction16(irq2_vector, 0x0000);
    bus.override_instruction16(irq2_vector + 2, 0x0600);

    bus.write16(0x100, 0x4e40).unwrap(); // TRAP #0

    let mut cpu = Cpu68000Lite::new(0);
    cpu.apply_reset_vectors(&mut bus).unwrap();
    assert_eq!(cpu.a[7], 0x0000_0f00);
    assert_eq!(cpu.pc, 0x0000_0100);

    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x0000_0300);

    cpu.sr = 0x2000;
    cpu.apply_autovector(&mut bus, 2).unwrap();
    assert_eq!(cpu.pc, 0x0000_0500);
}

#[test]
fn exception_seeds_an_uninitialized_ssp_after_direct_user_sr_restore() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x4e76).unwrap(); // TRAPV
    bus.write32(7 * 4, 0x0000_0300).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    // Serialized compatibility permits direct SR assignment. With no prior
    // SSP setup, exception entry must retain this caller-provided stack.
    cpu.a[7] = 0x900;
    cpu.sr = 0x0002;

    cpu.step(&mut bus).unwrap();

    assert!(cpu.is_supervisor());
    assert_eq!(cpu.pc, 0x300);
    assert_eq!(cpu.a[7], 0x8fa);
    assert_eq!(cpu.user_stack_pointer(), 0x900);
    assert_eq!(bus.read16(0x8fa).unwrap(), 0x0002);
    assert_eq!(bus.read32(0x8fc).unwrap(), 0x102);
}

#[test]
fn exception_switches_to_ssp_and_rte_restores_the_user_stack() {
    let mut bus = TestBus::new();
    let irq2_vector = (24 + 2) * 4;
    bus.write32(irq2_vector, 0x0000_0300).unwrap();
    bus.write16(0x300, 0x4e73).unwrap(); // RTE

    let mut cpu = Cpu68000Lite::new(0x200);
    cpu.set_supervisor_stack_pointer(0x900);
    cpu.set_user_stack_pointer(0x700);
    cpu.set_status_register(0x0000);
    assert!(!cpu.is_supervisor());
    assert_eq!(cpu.a[7], 0x700);
    assert_eq!(cpu.supervisor_stack_pointer(), 0x900);

    cpu.apply_autovector(&mut bus, 2).unwrap();

    assert!(cpu.is_supervisor());
    assert_eq!(cpu.pc, 0x300);
    assert_eq!(cpu.a[7], 0x8fa);
    assert_eq!(cpu.user_stack_pointer(), 0x700);
    assert_eq!(bus.read16(0x8fa).unwrap(), 0x0000);
    assert_eq!(bus.read32(0x8fc).unwrap(), 0x200);

    cpu.step(&mut bus).unwrap();

    assert!(!cpu.is_supervisor());
    assert_eq!(cpu.pc, 0x200);
    assert_eq!(cpu.a[7], 0x700);
    assert_eq!(cpu.supervisor_stack_pointer(), 0x900);
}

#[test]
fn move_to_sr_immediate_switches_active_a7_between_stack_banks() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x46fc).unwrap(); // MOVE.W #$0000,SR
    bus.write16(0x102, 0x0000).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.set_supervisor_stack_pointer(0x900);
    cpu.set_user_stack_pointer(0x700);

    cpu.step(&mut bus).unwrap();

    assert_eq!(cpu.pc, 0x104);
    assert_eq!(cpu.sr, 0x0000);
    assert_eq!(cpu.a[7], 0x700);
    assert_eq!(cpu.supervisor_stack_pointer(), 0x900);
}

#[test]
fn privileged_move_to_sr_stacks_the_faulting_instruction_on_ssp() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x46fc).unwrap(); // MOVE.W #$2700,SR
    bus.write16(0x102, 0x2700).unwrap();
    bus.write32(8 * 4, 0x0000_0300).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.set_supervisor_stack_pointer(0x900);
    cpu.set_user_stack_pointer(0x700);
    cpu.set_status_register(0x0000);

    cpu.step(&mut bus).unwrap();

    assert!(cpu.is_supervisor());
    assert_eq!(cpu.pc, 0x300);
    assert_eq!(cpu.a[7], 0x8fa);
    assert_eq!(cpu.user_stack_pointer(), 0x700);
    assert_eq!(bus.read16(0x8fa).unwrap(), 0x0000);
    assert_eq!(bus.read32(0x8fc).unwrap(), 0x100);
}

#[test]
fn status_register_moves_and_immediates_use_all_sixteen_bits() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x46fc).unwrap(); // MOVE.W #$2101,SR
    bus.write16(0x102, 0x2101).unwrap();
    bus.write16(0x104, 0x40c0).unwrap(); // MOVE SR,D0
    bus.write16(0x106, 0x007c).unwrap(); // ORI.W #$0400,SR
    bus.write16(0x108, 0x0400).unwrap();
    bus.write16(0x10a, 0x027c).unwrap(); // ANDI.W #$2700,SR
    bus.write16(0x10c, 0x2700).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0xabcd_0000;

    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.sr, 0x2101);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.d[0], 0xabcd_2101);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.sr, 0x2501);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.sr, 0x2500);
}

#[test]
fn reset_rejects_an_odd_program_counter_without_entering_group_zero() {
    let mut bus = TestBus::new();
    bus.write32(0, 0x0000_0900).unwrap();
    bus.write32(4, 0x0000_0101).unwrap();
    let mut cpu = Cpu68000Lite::new(0);

    assert!(
        cpu.apply_reset_vectors(&mut bus)
            .unwrap_err()
            .contains("unaligned")
    );
    assert!(bus.halt_requested());
    assert!(matches!(
        cpu.step_with_group_zero_delivery(&mut bus),
        Err(M68kStepError::TerminalFault(ref fault))
            if fault.kind == M68kTerminalFaultKind::ResetProgramCounter
    ));

    bus.write32(4, 0x0000_0100).unwrap();
    cpu.apply_reset_vectors(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x100);
    assert!(!bus.halt_requested());

    bus.write16(0x100, 0x4ed0).unwrap(); // JMP (A0)
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[0] = 0x301;
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x301);
    assert!(cpu.step(&mut bus).unwrap_err().contains("unaligned"));
}

#[test]
fn absolute_long_moves_read_and_write_through_the_shared_bus() {
    let mut bus = TestBus::new();
    bus.write32(0x300, 0xdead_beef).unwrap();
    bus.write16(0x100, 0x2439).unwrap(); // MOVE.L ($00000300).L,D2
    bus.write32(0x102, 0x0000_0300).unwrap();
    bus.write16(0x106, 0x23c2).unwrap(); // MOVE.L D2,($00000304).L
    bus.write32(0x108, 0x0000_0304).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);

    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.d[2], 0xdead_beef);
    cpu.step(&mut bus).unwrap();

    assert_eq!(bus.read32(0x304).unwrap(), 0xdead_beef);
    assert_eq!(cpu.pc, 0x10c);
}

#[test]
fn absolute_long_byte_moves_preserve_register_and_memory_lanes() {
    let mut bus = TestBus::new();
    bus.write8(0x300, 0x80).unwrap();
    bus.write32(0x304, 0x1122_3344).unwrap();
    bus.write16(0x100, 0x1439).unwrap(); // MOVE.B ($00000300).L,D2
    bus.write32(0x102, 0x0000_0300).unwrap();
    bus.write16(0x106, 0x13c2).unwrap(); // MOVE.B D2,($00000305).L
    bus.write32(0x108, 0x0000_0305).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[2] = 0xa1b2_c3d4;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.d[2], 0xa1b2_c380);
    assert_eq!(cpu.sr & 0x001f, 0x0018);
    cpu.step(&mut bus).unwrap();

    assert_eq!(bus.read32(0x304).unwrap(), 0x1180_3344);
    assert_eq!(cpu.sr & 0x001f, 0x0018);
    assert_eq!(cpu.pc, 0x10c);
}

#[test]
fn absolute_long_word_moves_preserve_register_and_memory_lanes() {
    let mut bus = TestBus::new();
    bus.write16(0x300, 0x8001).unwrap();
    bus.write32(0x304, 0x1122_3344).unwrap();
    bus.write16(0x100, 0x3639).unwrap(); // MOVE.W ($00000300).L,D3
    bus.write32(0x102, 0x0000_0300).unwrap();
    bus.write16(0x106, 0x33c3).unwrap(); // MOVE.W D3,($00000306).L
    bus.write32(0x108, 0x0000_0306).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[3] = 0xa1b2_c3d4;
    cpu.sr = 0x2713;

    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.d[3], 0xa1b2_8001);
    assert_eq!(cpu.sr & 0x001f, 0x0018);
    cpu.step(&mut bus).unwrap();

    assert_eq!(bus.read32(0x304).unwrap(), 0x1122_8001);
    assert_eq!(cpu.sr & 0x001f, 0x0018);
    assert_eq!(cpu.pc, 0x10c);
}

#[test]
fn absolute_byte_and_word_move_errors_do_not_commit_cpu_state() {
    let mut read_bus = TestBus::new();
    read_bus.write16(0x100, 0x3039).unwrap(); // MOVE.W ($00000301).L,D0
    read_bus.write32(0x102, 0x0000_0301).unwrap();
    let mut read_cpu = Cpu68000Lite::new(0x100);
    read_cpu.d[0] = 0x5566_7788;
    read_cpu.sr = 0x2715;

    let read_error = read_cpu.step(&mut read_bus).unwrap_err();
    assert!(read_error.contains("unaligned"));
    // The absolute-address extension was fetched before the data fault, so
    // PC is past it while registers and SR stay unchanged.
    assert_eq!(read_cpu.pc, 0x106);
    assert_eq!(read_cpu.d[0], 0x5566_7788);
    assert_eq!(read_cpu.sr, 0x2715);

    let mut write_bus = TestBus::new();
    write_bus.write16(0x100, 0x13c1).unwrap(); // MOVE.B D1,($00001000).L
    write_bus.write32(0x102, MEMORY_SIZE as u32).unwrap();
    write_bus.write32(0x300, 0x1122_3344).unwrap();
    let mut write_cpu = Cpu68000Lite::new(0x100);
    write_cpu.d[1] = 0xaabb_ccdd;
    write_cpu.sr = 0x2715;

    let write_error = write_cpu.step(&mut write_bus).unwrap_err();
    assert!(write_error.contains("out of bounds"));
    assert_eq!(write_cpu.pc, 0x106);
    assert_eq!(write_cpu.d[1], 0xaabb_ccdd);
    assert_eq!(write_cpu.sr, 0x2715);
    assert_eq!(write_bus.read32(0x300).unwrap(), 0x1122_3344);
}

#[test]
fn short_and_word_branches_preserve_68000_pc_bases() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x6002).unwrap(); // BRA.S -> $104
    bus.write16(0x104, 0x6000).unwrap(); // BRA.W -> $10a
    bus.write16(0x106, 0x0004).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);

    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x104);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x10a);
}

#[test]
fn stop_wakes_through_an_accepted_autovector() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x4e72).unwrap();
    bus.write16(0x102, 0x2000).unwrap();
    bus.write32((24 + 4) * 4, 0x0000_0300).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x800;

    cpu.step(&mut bus).unwrap();
    assert!(bus.halt_requested());
    assert_eq!(cpu.pc, 0x104);

    assert!(cpu.wake_stop_with_irq(&mut bus, 4).unwrap());
    assert!(!bus.halt_requested());
    assert_eq!(cpu.pc, 0x300);
    assert_eq!(cpu.a[7], 0x7fa);
    assert_eq!(bus.read16(0x7fa).unwrap(), 0x2000);
    assert_eq!(bus.read32(0x7fc).unwrap(), 0x104);
    assert_ne!(bus.irq_pending & (1 << 4), 0);
}

#[test]
fn autovector_clamps_level_and_enters_the_handler() {
    let mut bus = TestBus::new();
    bus.write32((24 + 7) * 4, 0x0000_0400).unwrap();
    let mut cpu = Cpu68000Lite::new(0x120);
    cpu.a[7] = 0x900;
    cpu.sr = 0x2005;

    cpu.apply_autovector(&mut bus, 9).unwrap();

    assert_eq!(cpu.pc, 0x400);
    assert_eq!(cpu.sr, 0x2705);
    assert_eq!(bus.read16(0x8fa).unwrap(), 0x2005);
    assert_eq!(bus.read32(0x8fc).unwrap(), 0x120);
    assert_ne!(bus.irq_pending & (1 << 7), 0);
}

#[test]
fn alignment_faults_are_reported_and_line_a_takes_its_exception() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0xa000).unwrap();
    bus.write32(10 * 4, 0x0000_0400).unwrap();
    let mut odd_pc = Cpu68000Lite::new(0x100);
    odd_pc.pc = 0x101;
    let alignment = odd_pc.step(&mut bus).unwrap_err();
    assert!(alignment.contains("unaligned"));

    // An unimplemented line-A opcode is not a Rust error: it enters vector
    // 10 with the opcode's own address in the exception frame.
    let mut line_a = Cpu68000Lite::new(0x100);
    line_a.a[7] = 0x800;
    line_a.sr = 0x2705;
    assert_eq!(line_a.step(&mut bus).unwrap(), 34);
    assert_eq!(line_a.pc, 0x400);
    assert_eq!(line_a.a[7], 0x7fa);
    assert_eq!(bus.read16(0x7fa).unwrap(), 0x2705);
    assert_eq!(bus.read32(0x7fc).unwrap(), 0x100);
}

#[test]
fn system16_boot_register_moves_execute() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x2040).unwrap(); // MOVEA.L D0,A0
    bus.write16(0x102, 0x2240).unwrap(); // MOVEA.L D0,A1
    bus.write16(0x104, 0x2440).unwrap(); // MOVEA.L D0,A2
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.d[0] = 0x00ff_c000;
    cpu.sr = 0x2715;

    for _ in 0..3 {
        assert_eq!(cpu.step(&mut bus).unwrap(), 4);
    }

    assert_eq!(cpu.a[0..3], [0x00ff_c000; 3]);
    assert_eq!(cpu.pc, 0x106);
    assert_eq!(cpu.sr, 0x2715);
}

#[test]
fn illegal_opcode_takes_vector_four_without_skipping_it() {
    let mut bus = TestBus::new();
    bus.write16(0x100, 0x4afc).unwrap(); // ILLEGAL
    bus.write32(4 * 4, 0x0000_0400).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);
    cpu.a[7] = 0x800;
    cpu.sr = 0x0015;
    cpu.set_supervisor_stack_pointer(0x900);

    assert_eq!(cpu.step(&mut bus).unwrap(), 34);

    assert_eq!(cpu.pc, 0x400);
    assert!(cpu.is_supervisor());
    assert_eq!(cpu.a[7], 0x8fa);
    assert_eq!(cpu.user_stack_pointer(), 0x800);
    assert_eq!(bus.read16(0x8fa).unwrap(), 0x0015);
    assert_eq!(bus.read32(0x8fc).unwrap(), 0x100);
}
