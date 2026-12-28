//! System 18 autovector IRQ entry timing on a synthetic `shdancer` image (no
//! dumped ROMs): E-clock entry by default, the flat 44 with the switch off.

use super::*;
use lgemu_m68k::{LEGACY_AUTOVECTOR_ENTRY_CYCLES, autovector_entry_cycles};
use std::io::{Cursor, Write};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const RESET_PC: usize = 0x400;
const IRQ4_HANDLER: usize = 0x600;
/// 315-5195 register page at reset.
const REGISTER_PAGE: u32 = 0x30_0000;
/// (size code, base) per region: work RAM in region 3 at 0xff0000 for the stack.
const WORK_RAM_REGION: (u8, u8, u8) = (3, 0, 0xff);

/// `MOVE #$2000,SR` then `BRA.S *`; the IRQ4 handler is `BRA.S *` too.
fn program_image() -> Vec<u8> {
    let mut image = vec![0_u8; 0x8_0000];
    image[0..4].copy_from_slice(&0x00ff_8000_u32.to_be_bytes());
    image[4..8].copy_from_slice(&(RESET_PC as u32).to_be_bytes());
    image[0x70..0x74].copy_from_slice(&(IRQ4_HANDLER as u32).to_be_bytes());
    image[RESET_PC..RESET_PC + 6].copy_from_slice(&[0x46, 0xfc, 0x20, 0x00, 0x60, 0xfe]);
    image[IRQ4_HANDLER..IRQ4_HANDLER + 2].copy_from_slice(&[0x60, 0xfe]);
    image
}

/// Members and sizes of MAME `ROM_START( shdancer )`; only the program is non-zero.
pub(super) fn shdancer_zip() -> Vec<u8> {
    let image = program_image();
    let even: Vec<u8> = image.iter().step_by(2).copied().collect();
    let odd: Vec<u8> = image.iter().skip(1).step_by(2).copied().collect();
    let blank = |bytes: usize| vec![0_u8; bytes];
    let members: Vec<(&str, Vec<u8>)> = vec![
        ("epr-12774b.a6", even),
        ("epr-12773b.a5", odd),
        ("mpr-12712.b1", blank(0x4_0000)),
        ("mpr-12713.b2", blank(0x4_0000)),
        ("mpr-12714.b3", blank(0x4_0000)),
        ("mpr-12726.a11", blank(0x4_0000)),
        ("mpr-12719.b11", blank(0x4_0000)),
        ("mpr-12725.a10", blank(0x4_0000)),
        ("mpr-12718.b10", blank(0x4_0000)),
        ("mpr-12724.a9", blank(0x4_0000)),
        ("mpr-12717.b9", blank(0x4_0000)),
        ("epr-12723.a8", blank(0x4_0000)),
        ("epr-12716.b8", blank(0x4_0000)),
        ("epr-12987.a4", blank(0x2_0000)),
        ("mpr-12715.b4", blank(0x4_0000)),
    ];
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for (name, bytes) in members {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&bytes).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

/// Board after reset and `MOVE #$2000,SR`, with VBLANK (IRQ4) pending.
fn machine_with_pending_vblank(
    media: &System16ProductMedia,
    timing: M68kIrqEntryTiming,
) -> System18Machine {
    let mut machine = System18Machine::new(media).unwrap();
    machine.irq_entry = timing;
    let (region, size, base) = WORK_RAM_REGION;
    for (register, value) in [(0x10 + 2 * region, size), (0x11 + 2 * region, base)] {
        machine
            .bus
            .write8(REGISTER_PAGE | (u32::from(register) << 1) | 1, value)
            .unwrap();
    }
    machine.step_main(1_000);
    assert_eq!(machine.cpu.pc, (RESET_PC + 4) as u32);
    machine.vblank_pending = true;
    machine
}

#[test]
fn vblank_irq_entry_waits_for_the_e_clock_unless_switched_off() {
    let media = System16ProductMedia::assemble_from_zip_bytes("shdancer", &shdancer_zip()).unwrap();
    for accept in 0_u64..10 {
        let mut legacy = machine_with_pending_vblank(&media, M68kIrqEntryTiming::new(false));
        let mut e_clock = machine_with_pending_vblank(&media, M68kIrqEntryTiming::new(true));
        legacy.trace_base = accept;
        e_clock.trace_base = accept;
        let legacy_cycles = legacy.step_main(1_000);
        let e_clock_cycles = e_clock.step_main(1_000);
        assert_eq!(legacy.main_fault, None, "p{accept}");
        assert_eq!(e_clock.main_fault, None, "p{accept}");
        assert_eq!(
            (legacy.vblank_irqs_taken, e_clock.vblank_irqs_taken),
            (1, 1),
            "p{accept}"
        );
        assert_eq!(e_clock.cpu.pc, IRQ4_HANDLER as u32, "p{accept}");
        let handler = legacy_cycles - LEGACY_AUTOVECTOR_ENTRY_CYCLES;
        assert_eq!(
            e_clock_cycles,
            handler + autovector_entry_cycles(accept),
            "p{accept}"
        );
    }
}
