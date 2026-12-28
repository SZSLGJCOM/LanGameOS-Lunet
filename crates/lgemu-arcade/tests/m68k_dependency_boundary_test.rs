use lgemu_arcade::memory::Memory;
use lgemu_m68k::{Cpu68000Lite, M68kBus};

fn assert_bus_implementation<T: M68kBus>() {}

#[test]
fn arcade_memory_is_a_real_shared_core_bus() {
    assert_bus_implementation::<Memory>();
    let mut memory = Memory::new();
    M68kBus::write16(&mut memory, 0x100, 0x4e71).unwrap();
    let mut cpu = Cpu68000Lite::new(0x100);

    assert_eq!(cpu.step(&mut memory).unwrap(), 4);
    assert_eq!(cpu.pc, 0x102);
}
