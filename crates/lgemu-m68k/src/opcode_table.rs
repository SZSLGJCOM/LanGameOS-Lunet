//! Precomputed MC68000 opcode table.
//!
//! [`opcode_table`] maps all 65,536 opcode words to a decoded
//! [`Instruction`]. It is built once by enumerating every documented
//! (instruction, size, effective-address) combination, following the table
//! construction in ares' `instruction.cpp` (ISC license, Copyright ares team,
//! Near et al). Every other encoding decodes to [`Op::Illegal`] with the
//! vector the processor takes for it: line A (10), line F (11), or the
//! illegal-instruction vector (4).

use crate::effective_address::{Ea, Size};
use std::sync::OnceLock;

/// Instruction operation. Operand fields are documented per variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    // Data movement: src -> dst.
    Move,
    /// src -> An (`dst`), sign-extended, flags untouched.
    Movea,
    /// `data` sign-extended -> Dn (`dst`).
    Moveq,
    /// Register list extension word, then `dst` (control or -(An)).
    MovemToMemory,
    /// Register list extension word, then `src` (control or (An)+).
    MovemToRegisters,
    /// Dn (`src`) -> alternate bytes at (d16,An) (`dst`).
    MovepToMemory,
    /// Alternate bytes at (d16,An) (`src`) -> Dn (`dst`).
    MovepToRegister,
    Lea,
    Pea,
    Exg,
    Swap,
    Ext,
    Clr,
    // Integer arithmetic: `dst = dst op src`, flags from the result.
    Add,
    Sub,
    Cmp,
    Adda,
    Suba,
    Cmpa,
    /// `data` (1..=8) added to `dst`; An destinations use 32 bits, no flags.
    Addq,
    Subq,
    Addx,
    Subx,
    Cmpm,
    Neg,
    Negx,
    Tst,
    Mulu,
    Muls,
    Divu,
    Divs,
    Abcd,
    Sbcd,
    Nbcd,
    // Logic and bit manipulation.
    And,
    Or,
    Eor,
    Not,
    /// Bit number from Dn (`src`) or an immediate word, operand `dst`.
    Btst,
    Bchg,
    Bclr,
    Bset,
    Tas,
    // Shifts and rotates: register count (`src` = Dn), immediate count
    // (`data`), or a one-bit memory form (`dst` in memory).
    Asl,
    Asr,
    Lsl,
    Lsr,
    Roxl,
    Roxr,
    Rol,
    Ror,
    // Program control. `condition` holds the test, `data` an 8-bit
    // displacement (zero selects a word displacement).
    Bcc,
    Bra,
    Bsr,
    Dbcc,
    Scc,
    Jmp,
    Jsr,
    Rts,
    Rtr,
    // System control and exceptions.
    Rte,
    /// Vector 32 + `data`.
    Trap,
    Trapv,
    Chk,
    Link,
    Unlk,
    MoveToUsp,
    MoveFromUsp,
    MoveFromSr,
    MoveToCcr,
    MoveToSr,
    AndiToCcr,
    OriToCcr,
    EoriToCcr,
    AndiToSr,
    OriToSr,
    EoriToSr,
    Stop,
    Reset,
    Nop,
    /// Exception vector in `data` (4, 10 or 11).
    Illegal,
}

/// Instruction families, matching the `instructions` modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    DataMove,
    Arithmetic,
    Bit,
    Shift,
    Branch,
    System,
}

impl Op {
    #[inline]
    pub(crate) const fn family(self) -> Family {
        use Op::*;
        match self {
            Move | Movea | Moveq | MovemToMemory | MovemToRegisters | MovepToMemory
            | MovepToRegister | Lea | Pea | Exg | Swap | Ext | Clr => Family::DataMove,
            Add | Sub | Cmp | Adda | Suba | Cmpa | Addq | Subq | Addx | Subx | Cmpm | Neg
            | Negx | Tst | Mulu | Muls | Divu | Divs | Abcd | Sbcd | Nbcd => Family::Arithmetic,
            And | Or | Eor | Not | Btst | Bchg | Bclr | Bset | Tas => Family::Bit,
            Asl | Asr | Lsl | Lsr | Roxl | Roxr | Rol | Ror => Family::Shift,
            Bcc | Bra | Bsr | Dbcc | Scc | Jmp | Jsr | Rts | Rtr => Family::Branch,
            Rte | Trap | Trapv | Chk | Link | Unlk | MoveToUsp | MoveFromUsp | MoveFromSr
            | MoveToCcr | MoveToSr | AndiToCcr | OriToCcr | EoriToCcr | AndiToSr | OriToSr
            | EoriToSr | Stop | Reset | Nop | Illegal => Family::System,
        }
    }
}

/// One decoded opcode word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Instruction {
    pub(crate) op: Op,
    pub(crate) size: Size,
    pub(crate) src: Ea,
    pub(crate) dst: Ea,
    pub(crate) data: u8,
    pub(crate) condition: u8,
}

impl Instruction {
    const fn new(op: Op, size: Size) -> Self {
        Self {
            op,
            size,
            src: Ea::Immediate,
            dst: Ea::Immediate,
            data: 0,
            condition: 0,
        }
    }

    const fn src(mut self, ea: Ea) -> Self {
        self.src = ea;
        self
    }

    const fn dst(mut self, ea: Ea) -> Self {
        self.dst = ea;
        self
    }

    const fn data(mut self, data: u8) -> Self {
        self.data = data;
        self
    }

    const fn condition(mut self, condition: u8) -> Self {
        self.condition = condition;
        self
    }
}

/// Returns the shared 65,536-entry decode table.
#[inline]
pub(crate) fn opcode_table() -> &'static [Instruction] {
    static TABLE: OnceLock<Box<[Instruction]>> = OnceLock::new();
    TABLE.get_or_init(build)
}

/// Addressing-mode categories from the MC68000 Programmer's Reference Manual.
#[derive(Clone, Copy)]
enum Class {
    All,
    Data,
    Alterable,
    DataAlterable,
    MemoryAlterable,
    Control,
    /// MOVEM register-to-memory: control alterable or -(An).
    MovemToMemory,
    /// MOVEM memory-to-register: control or (An)+.
    MovemToRegisters,
}

const fn allowed(ea: Ea, class: Class) -> bool {
    use Ea::*;
    let data_register = matches!(ea, DataRegister(_));
    let address_register = matches!(ea, AddressRegister(_));
    let alterable = !matches!(ea, PcDisplacement | PcIndex | Immediate);
    let control = matches!(
        ea,
        Indirect(_)
            | Displacement(_)
            | Index(_)
            | AbsoluteShort
            | AbsoluteLong
            | PcDisplacement
            | PcIndex
    );
    match class {
        Class::All => true,
        Class::Data => !address_register,
        Class::Alterable => alterable,
        Class::DataAlterable => alterable && !address_register,
        Class::MemoryAlterable => alterable && !address_register && !data_register,
        Class::Control => control,
        Class::MovemToMemory => (control && alterable) || matches!(ea, PreDecrement(_)),
        Class::MovemToRegisters => control || matches!(ea, PostIncrement(_)),
    }
}

struct Builder {
    entries: Vec<Option<Instruction>>,
}

impl Builder {
    fn bind(&mut self, opcode: u16, instruction: Instruction) {
        let slot = &mut self.entries[usize::from(opcode)];
        assert!(
            slot.is_none(),
            "opcode {opcode:#06x} decoded twice: {slot:?} and {instruction:?}"
        );
        *slot = Some(instruction);
    }

    /// Calls `bind` for every addressing mode of `class`, passing the
    /// opcode's low six bits and the decoded mode.
    fn each_ea(class: Class, mut bind: impl FnMut(u16, Ea)) {
        for field in 0..64u16 {
            if let Some(ea) = Ea::decode(field >> 3, field & 7)
                && allowed(ea, class)
            {
                bind(field, ea);
            }
        }
    }
}

const SIZES: [(u16, Size); 3] = [(0, Size::Byte), (1, Size::Word), (2, Size::Long)];

fn register(opcode: u16, shift: u16) -> u8 {
    ((opcode >> shift) & 7) as u8
}

fn build() -> Box<[Instruction]> {
    let mut table = Builder {
        entries: vec![None; 0x1_0000],
    };
    bind_data_movement(&mut table);
    bind_arithmetic(&mut table);
    bind_logic_and_bits(&mut table);
    bind_shifts(&mut table);
    bind_program_control(&mut table);
    bind_system(&mut table);

    (0..=0xffffu16)
        .map(|opcode| {
            table.entries[usize::from(opcode)].unwrap_or_else(|| {
                let vector = match opcode >> 12 {
                    0xa => 10,
                    0xf => 11,
                    _ => 4,
                };
                Instruction::new(Op::Illegal, Size::Word).data(vector)
            })
        })
        .collect()
}

fn bind_data_movement(table: &mut Builder) {
    // MOVE and MOVEA: 00ss RRRM MMmm mrrr with ss = 01 byte, 11 word, 10 long.
    for (bits, size) in [(1u16, Size::Byte), (3, Size::Word), (2, Size::Long)] {
        for destination in 0..64u16 {
            let dst_mode = destination & 7;
            let dst_reg = destination >> 3;
            let Some(dst) = Ea::decode(dst_mode, dst_reg) else {
                continue;
            };
            Builder::each_ea(Class::All, |field, src| {
                if matches!(src, Ea::AddressRegister(_)) && size == Size::Byte {
                    return;
                }
                let opcode = bits << 12 | destination << 6 | field;
                if matches!(dst, Ea::AddressRegister(_)) {
                    if size != Size::Byte {
                        table.bind(opcode, Instruction::new(Op::Movea, size).src(src).dst(dst));
                    }
                } else if allowed(dst, Class::DataAlterable) {
                    table.bind(opcode, Instruction::new(Op::Move, size).src(src).dst(dst));
                }
            });
        }
    }

    // MOVEQ: 0111 DDD0 dddd dddd.
    for opcode in (0x7000..=0x7fffu16).filter(|opcode| opcode & 0x0100 == 0) {
        let dst = Ea::DataRegister(register(opcode, 9));
        table.bind(
            opcode,
            Instruction::new(Op::Moveq, Size::Long)
                .dst(dst)
                .data(opcode as u8),
        );
    }

    // MOVEM: 0100 1d00 1s ea.
    for (bits, size) in [(0u16, Size::Word), (1, Size::Long)] {
        Builder::each_ea(Class::MovemToMemory, |field, dst| {
            table.bind(
                0x4880 | bits << 6 | field,
                Instruction::new(Op::MovemToMemory, size).dst(dst),
            );
        });
        Builder::each_ea(Class::MovemToRegisters, |field, src| {
            table.bind(
                0x4c80 | bits << 6 | field,
                Instruction::new(Op::MovemToRegisters, size).src(src),
            );
        });
    }

    for data in 0..8u16 {
        for address in 0..8u16 {
            let dn = Ea::DataRegister(data as u8);
            let an = Ea::Displacement(address as u8);
            // MOVEP: 0000 DDD1 ds00 1AAA.
            for (bits, size) in [(0u16, Size::Word), (1, Size::Long)] {
                let base = data << 9 | 0x0108 | bits << 6 | address;
                table.bind(
                    base,
                    Instruction::new(Op::MovepToRegister, size).src(an).dst(dn),
                );
                table.bind(
                    base | 0x0080,
                    Instruction::new(Op::MovepToMemory, size).src(dn).dst(an),
                );
            }
            // EXG: 1100 XXX1 0100 0YYY / 0100 1YYY / 1000 1YYY.
            let x = data as u8;
            let y = address as u8;
            let exg = 0xc100 | data << 9 | address;
            let exchange = |src, dst| Instruction::new(Op::Exg, Size::Long).src(src).dst(dst);
            table.bind(
                exg | 0x40,
                exchange(Ea::DataRegister(x), Ea::DataRegister(y)),
            );
            table.bind(
                exg | 0x48,
                exchange(Ea::AddressRegister(x), Ea::AddressRegister(y)),
            );
            table.bind(
                exg | 0x88,
                exchange(Ea::DataRegister(x), Ea::AddressRegister(y)),
            );
        }
    }

    for areg in 0..8u16 {
        // LEA: 0100 AAA1 11 ea.
        Builder::each_ea(Class::Control, |field, src| {
            let dst = Ea::AddressRegister(areg as u8);
            table.bind(
                0x41c0 | areg << 9 | field,
                Instruction::new(Op::Lea, Size::Long).src(src).dst(dst),
            );
        });
    }
    Builder::each_ea(Class::Control, |field, src| {
        table.bind(
            0x4840 | field,
            Instruction::new(Op::Pea, Size::Long).src(src),
        );
    });

    for reg in 0..8u8 {
        let dn = Ea::DataRegister(reg);
        let reg16 = u16::from(reg);
        table.bind(
            0x4840 | reg16,
            Instruction::new(Op::Swap, Size::Long).dst(dn),
        );
        table.bind(
            0x4880 | reg16,
            Instruction::new(Op::Ext, Size::Word).dst(dn),
        );
        table.bind(
            0x48c0 | reg16,
            Instruction::new(Op::Ext, Size::Long).dst(dn),
        );
    }

    for (bits, size) in SIZES {
        Builder::each_ea(Class::DataAlterable, |field, dst| {
            table.bind(
                0x4200 | bits << 6 | field,
                Instruction::new(Op::Clr, size).dst(dst),
            );
        });
    }
}

fn bind_arithmetic(table: &mut Builder) {
    // (base, register-form op, address op, extended op) for ADD/SUB/CMP lines.
    for (line, op, address_op, extended_op) in [
        (0xd000u16, Op::Add, Op::Adda, Some(Op::Addx)),
        (0x9000, Op::Sub, Op::Suba, Some(Op::Subx)),
        (0xb000, Op::Cmp, Op::Cmpa, None),
    ] {
        for dreg in 0..8u16 {
            let dn = Ea::DataRegister(dreg as u8);
            let an = Ea::AddressRegister(dreg as u8);
            for (bits, size) in SIZES {
                // <ea>,Dn
                Builder::each_ea(Class::All, |field, src| {
                    if size == Size::Byte && matches!(src, Ea::AddressRegister(_)) {
                        return;
                    }
                    table.bind(
                        line | dreg << 9 | bits << 6 | field,
                        Instruction::new(op, size).src(src).dst(dn),
                    );
                });
                let opcode = line | dreg << 9 | 0x0100 | bits << 6;
                if let Some(extended_op) = extended_op {
                    // Dn,<ea>
                    Builder::each_ea(Class::MemoryAlterable, |field, dst| {
                        table.bind(opcode | field, Instruction::new(op, size).src(dn).dst(dst));
                    });
                    // ADDX/SUBX Dy,Dx and -(Ay),-(Ax)
                    for yreg in 0..8u8 {
                        let (x, y) = (dreg as u8, yreg);
                        let register_form = Instruction::new(extended_op, size)
                            .src(Ea::DataRegister(y))
                            .dst(Ea::DataRegister(x));
                        let memory_form = Instruction::new(extended_op, size)
                            .src(Ea::PreDecrement(y))
                            .dst(Ea::PreDecrement(x));
                        table.bind(opcode | u16::from(yreg), register_form);
                        table.bind(opcode | 0x08 | u16::from(yreg), memory_form);
                    }
                } else {
                    // EOR Dn,<ea> and CMPM (Ay)+,(Ax)+ share the 1011 line.
                    Builder::each_ea(Class::DataAlterable, |field, dst| {
                        table.bind(
                            opcode | field,
                            Instruction::new(Op::Eor, size).src(dn).dst(dst),
                        );
                    });
                    for yreg in 0..8u8 {
                        let cmpm = Instruction::new(Op::Cmpm, size)
                            .src(Ea::PostIncrement(yreg))
                            .dst(Ea::PostIncrement(dreg as u8));
                        table.bind(opcode | 0x08 | u16::from(yreg), cmpm);
                    }
                }
            }
            // ADDA/SUBA/CMPA: s11 in bits 8..6.
            for (bits, size) in [(0u16, Size::Word), (1, Size::Long)] {
                Builder::each_ea(Class::All, |field, src| {
                    let opcode = line | dreg << 9 | bits << 8 | 0x00c0 | field;
                    table.bind(opcode, Instruction::new(address_op, size).src(src).dst(an));
                });
            }
        }
    }

    // ADDI/SUBI/CMPI #imm,<ea>.
    for (line, op) in [(0x0600u16, Op::Add), (0x0400, Op::Sub), (0x0c00, Op::Cmp)] {
        for (bits, size) in SIZES {
            Builder::each_ea(Class::DataAlterable, |field, dst| {
                let instruction = Instruction::new(op, size).src(Ea::Immediate).dst(dst);
                table.bind(line | bits << 6 | field, instruction);
            });
        }
    }

    // ADDQ/SUBQ: 0101 ddd q ss ea (data 0 encodes 8).
    for data in 0..8u16 {
        let quick = if data == 0 { 8 } else { data as u8 };
        for (bit, op) in [(0u16, Op::Addq), (0x0100, Op::Subq)] {
            for (bits, size) in SIZES {
                Builder::each_ea(Class::Alterable, |field, dst| {
                    if size == Size::Byte && matches!(dst, Ea::AddressRegister(_)) {
                        return;
                    }
                    let opcode = 0x5000 | data << 9 | bit | bits << 6 | field;
                    table.bind(opcode, Instruction::new(op, size).dst(dst).data(quick));
                });
            }
        }
    }

    // NEGX/NEG/TST: 0100 xxxx ss ea.
    for (line, op) in [(0x4000u16, Op::Negx), (0x4400, Op::Neg), (0x4a00, Op::Tst)] {
        for (bits, size) in SIZES {
            Builder::each_ea(Class::DataAlterable, |field, dst| {
                table.bind(
                    line | bits << 6 | field,
                    Instruction::new(op, size).dst(dst),
                );
            });
        }
    }

    for dreg in 0..8u16 {
        let dn = Ea::DataRegister(dreg as u8);
        // MULU/MULS/DIVU/DIVS <ea>,Dn and CHK <ea>,Dn.
        for (opcode, op) in [
            (0xc0c0u16, Op::Mulu),
            (0xc1c0, Op::Muls),
            (0x80c0, Op::Divu),
            (0x81c0, Op::Divs),
            (0x4180, Op::Chk),
        ] {
            Builder::each_ea(Class::Data, |field, src| {
                table.bind(
                    opcode | dreg << 9 | field,
                    Instruction::new(op, Size::Word).src(src).dst(dn),
                );
            });
        }
        // ABCD/SBCD Dy,Dx and -(Ay),-(Ax).
        for (line, op) in [(0xc100u16, Op::Abcd), (0x8100, Op::Sbcd)] {
            for yreg in 0..8u8 {
                let opcode = line | dreg << 9 | u16::from(yreg);
                let x = dreg as u8;
                let register_form = Instruction::new(op, Size::Byte)
                    .src(Ea::DataRegister(yreg))
                    .dst(Ea::DataRegister(x));
                let memory_form = Instruction::new(op, Size::Byte)
                    .src(Ea::PreDecrement(yreg))
                    .dst(Ea::PreDecrement(x));
                table.bind(opcode, register_form);
                table.bind(opcode | 0x08, memory_form);
            }
        }
    }

    Builder::each_ea(Class::DataAlterable, |field, dst| {
        table.bind(
            0x4800 | field,
            Instruction::new(Op::Nbcd, Size::Byte).dst(dst),
        );
    });
}

fn bind_logic_and_bits(table: &mut Builder) {
    // AND/OR: <ea>,Dn (data modes) and Dn,<ea> (memory alterable).
    for (line, op) in [(0xc000u16, Op::And), (0x8000, Op::Or)] {
        for dreg in 0..8u16 {
            let dn = Ea::DataRegister(dreg as u8);
            for (bits, size) in SIZES {
                Builder::each_ea(Class::Data, |field, src| {
                    table.bind(
                        line | dreg << 9 | bits << 6 | field,
                        Instruction::new(op, size).src(src).dst(dn),
                    );
                });
                Builder::each_ea(Class::MemoryAlterable, |field, dst| {
                    let opcode = line | dreg << 9 | 0x0100 | bits << 6 | field;
                    table.bind(opcode, Instruction::new(op, size).src(dn).dst(dst));
                });
            }
        }
    }

    // ORI/ANDI/EORI #imm,<ea>; NOT <ea>.
    for (line, op) in [(0x0000u16, Op::Or), (0x0200, Op::And), (0x0a00, Op::Eor)] {
        for (bits, size) in SIZES {
            Builder::each_ea(Class::DataAlterable, |field, dst| {
                let instruction = Instruction::new(op, size).src(Ea::Immediate).dst(dst);
                table.bind(line | bits << 6 | field, instruction);
            });
        }
    }
    for (bits, size) in SIZES {
        Builder::each_ea(Class::DataAlterable, |field, dst| {
            table.bind(
                0x4600 | bits << 6 | field,
                Instruction::new(Op::Not, size).dst(dst),
            );
        });
    }

    // BTST/BCHG/BCLR/BSET: dynamic 0000 DDD1 tt ea, static 0000 1000 tt ea.
    // A data-register operand is a longword, any other operand a byte.
    for (bits, op) in [
        (0u16, Op::Btst),
        (1, Op::Bchg),
        (2, Op::Bclr),
        (3, Op::Bset),
    ] {
        let dynamic_class = if op == Op::Btst {
            Class::Data
        } else {
            Class::DataAlterable
        };
        let size_of = |ea| {
            if matches!(ea, Ea::DataRegister(_)) {
                Size::Long
            } else {
                Size::Byte
            }
        };
        for dreg in 0..8u16 {
            Builder::each_ea(dynamic_class, |field, dst| {
                let src = Ea::DataRegister(dreg as u8);
                let opcode = dreg << 9 | 0x0100 | bits << 6 | field;
                table.bind(opcode, Instruction::new(op, size_of(dst)).src(src).dst(dst));
            });
        }
        Builder::each_ea(dynamic_class, |field, dst| {
            if dst == Ea::Immediate {
                return;
            }
            let opcode = 0x0800 | bits << 6 | field;
            table.bind(
                opcode,
                Instruction::new(op, size_of(dst))
                    .src(Ea::Immediate)
                    .dst(dst),
            );
        });
    }

    Builder::each_ea(Class::DataAlterable, |field, dst| {
        table.bind(
            0x4ac0 | field,
            Instruction::new(Op::Tas, Size::Byte).dst(dst),
        );
    });
}

fn bind_shifts(table: &mut Builder) {
    // Index = type (AS, LS, ROX, RO) * 2 + direction (right, left).
    const OPS: [Op; 8] = [
        Op::Asr,
        Op::Asl,
        Op::Lsr,
        Op::Lsl,
        Op::Roxr,
        Op::Roxl,
        Op::Ror,
        Op::Rol,
    ];
    for (kind, pair) in OPS.chunks(2).enumerate() {
        let kind = kind as u16;
        for (direction, &op) in pair.iter().enumerate() {
            let direction = direction as u16;
            // Register forms: 1110 ccc d ss i tt rrr.
            for count in 0..8u16 {
                for dreg in 0..8u8 {
                    for (bits, size) in SIZES {
                        let opcode = 0xe000
                            | count << 9
                            | direction << 8
                            | bits << 6
                            | kind << 3
                            | u16::from(dreg);
                        let dst = Ea::DataRegister(dreg);
                        let quick = if count == 0 { 8 } else { count as u8 };
                        table.bind(opcode, Instruction::new(op, size).dst(dst).data(quick));
                        let by_register = Instruction::new(op, size)
                            .src(Ea::DataRegister(count as u8))
                            .dst(dst);
                        table.bind(opcode | 0x20, by_register);
                    }
                }
            }
            // Memory form: 1110 0tt d 11 ea, one bit, word sized.
            Builder::each_ea(Class::MemoryAlterable, |field, dst| {
                let opcode = 0xe0c0 | kind << 9 | direction << 8 | field;
                table.bind(opcode, Instruction::new(op, Size::Word).dst(dst));
            });
        }
    }
}

fn bind_program_control(table: &mut Builder) {
    // Bcc/BRA/BSR: 0110 cccc dddd dddd.
    for opcode in 0x6000..=0x6fffu16 {
        let condition = ((opcode >> 8) & 0xf) as u8;
        let op = match condition {
            0 => Op::Bra,
            1 => Op::Bsr,
            _ => Op::Bcc,
        };
        table.bind(
            opcode,
            Instruction::new(op, Size::Word)
                .data(opcode as u8)
                .condition(condition),
        );
    }

    for condition in 0..16u16 {
        // DBcc: 0101 cccc 1100 1rrr; Scc: 0101 cccc 11 ea.
        for dreg in 0..8u8 {
            let dbcc = Instruction::new(Op::Dbcc, Size::Word)
                .dst(Ea::DataRegister(dreg))
                .condition(condition as u8);
            table.bind(0x50c8 | condition << 8 | u16::from(dreg), dbcc);
        }
        Builder::each_ea(Class::DataAlterable, |field, dst| {
            let scc = Instruction::new(Op::Scc, Size::Byte)
                .dst(dst)
                .condition(condition as u8);
            table.bind(0x50c0 | condition << 8 | field, scc);
        });
    }

    Builder::each_ea(Class::Control, |field, src| {
        table.bind(
            0x4ec0 | field,
            Instruction::new(Op::Jmp, Size::Long).src(src),
        );
        table.bind(
            0x4e80 | field,
            Instruction::new(Op::Jsr, Size::Long).src(src),
        );
    });
    table.bind(0x4e75, Instruction::new(Op::Rts, Size::Long));
    table.bind(0x4e77, Instruction::new(Op::Rtr, Size::Long));
}

fn bind_system(table: &mut Builder) {
    for (opcode, op) in [
        (0x003cu16, Op::OriToCcr),
        (0x007c, Op::OriToSr),
        (0x023c, Op::AndiToCcr),
        (0x027c, Op::AndiToSr),
        (0x0a3c, Op::EoriToCcr),
        (0x0a7c, Op::EoriToSr),
        (0x4e70, Op::Reset),
        (0x4e71, Op::Nop),
        (0x4e72, Op::Stop),
        (0x4e73, Op::Rte),
        (0x4e76, Op::Trapv),
    ] {
        table.bind(opcode, Instruction::new(op, Size::Word));
    }
    table.bind(0x4afc, Instruction::new(Op::Illegal, Size::Word).data(4));

    for vector in 0..16u16 {
        table.bind(
            0x4e40 | vector,
            Instruction::new(Op::Trap, Size::Word).data(vector as u8),
        );
    }
    for areg in 0..8u8 {
        let an = Ea::AddressRegister(areg);
        let reg = u16::from(areg);
        table.bind(0x4e50 | reg, Instruction::new(Op::Link, Size::Long).dst(an));
        table.bind(0x4e58 | reg, Instruction::new(Op::Unlk, Size::Long).dst(an));
        table.bind(
            0x4e60 | reg,
            Instruction::new(Op::MoveToUsp, Size::Long).src(an),
        );
        table.bind(
            0x4e68 | reg,
            Instruction::new(Op::MoveFromUsp, Size::Long).dst(an),
        );
    }

    Builder::each_ea(Class::DataAlterable, |field, dst| {
        table.bind(
            0x40c0 | field,
            Instruction::new(Op::MoveFromSr, Size::Word).dst(dst),
        );
    });
    Builder::each_ea(Class::Data, |field, src| {
        table.bind(
            0x44c0 | field,
            Instruction::new(Op::MoveToCcr, Size::Word).src(src),
        );
        table.bind(
            0x46c0 | field,
            Instruction::new(Op::MoveToSr, Size::Word).src(src),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(opcode: u16) -> Instruction {
        opcode_table()[usize::from(opcode)]
    }

    #[test]
    fn previously_missing_game_opcodes_decode() {
        let movea = decode(0x2040);
        assert_eq!(movea.op, Op::Movea);
        assert_eq!(
            (movea.src, movea.dst),
            (Ea::DataRegister(0), Ea::AddressRegister(0))
        );
        for opcode in [0x13f9, 0x33f9, 0x23f9] {
            let entry = decode(opcode);
            assert_eq!(entry.op, Op::Move);
            assert_eq!((entry.src, entry.dst), (Ea::AbsoluteLong, Ea::AbsoluteLong));
        }
    }

    #[test]
    fn undefined_encodings_select_their_exception_vector() {
        assert_eq!(decode(0xa000).data, 10);
        assert_eq!(decode(0xffff).data, 11);
        assert_eq!(decode(0x4afc).data, 4);
        // MOVE.B An,<ea>, ADDA.B-shaped words, and CHK.L are not 68000 opcodes.
        for opcode in [0x1008, 0x4100, 0x4ac8, 0x0e00] {
            assert_eq!(decode(opcode).op, Op::Illegal, "{opcode:#06x}");
            assert_eq!(decode(opcode).data, 4);
        }
    }
}
