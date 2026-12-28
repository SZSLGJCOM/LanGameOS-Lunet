# ISA source

`lgemu-sh2` derives its instruction semantics solely from the official Renesas
*SH-1/SH-2/SH-DSP Software Manual*, Rev. 5.00, June 30, 2004
(`REJ09B0171-0500O`).

Official document:
<https://www.renesas.com/en/document/mah/sh-1sh-2sh-dsp-software-manual>

The crate intentionally starts with a bounded SH-2 instruction subset. Unsupported encodings are
reported explicitly and must not be treated as no-ops.

The default `Sh2DataAlignmentPolicy::Strict` follows the manual's base-SH-2 alignment rule for
data word and longword accesses. `BytewiseFallback` is an explicit board-selected compatibility
mode for a documented derivative: it preserves a board's native wide transaction when available,
otherwise performs ordered byte transactions. It does not relax instruction-fetch alignment and is
not an implementation of the base SH-2 address-error exception controller.

`SLEEP` (`0x001b`) is modeled as a true waiting state with the documented three-cycle transition,
not as a NOP or a host busy loop. This bounded core leaves it only after a successful
maskable-interrupt entry; it keeps the SLEEP instruction address in that frame and consumes one
address-matched resume execution after RTE. NMI and other exception sources remain outside the
crate API. A SLEEP instruction in a branch delay slot is an explicit unsupported boundary pending
separate pipeline evidence.

`TRAPA #imm` (`0xc3ii`) is a synchronous eight-cycle exception, not a maskable interrupt. The
core resolves its handler from `VBR + (imm << 2)` before committing the frame, so an unmapped
vector read cannot leave a partial stack write in this bounded bus model. On a successful entry it
stores SR then the next instruction address at `@-R15` and leaves SR.IMASK unchanged; `RTE`
therefore resumes at the instruction after TRAPA. A TRAPA in a branch delay slot is rejected
before it can access the vector or stack. If either exception-frame write fails, the bounded core
requires reset rather than continuing after a potentially partial frame.

`TAS.B @Rn` (`0x4n1b`) is a four-cycle locked byte read-modify-write: it reports `T=1` precisely
when the original byte is zero, then commits that byte with bit 7 set without changing `Rn` or
other status bits. The public bus contract therefore requires one atomic
`locked_test_and_set_u8` transaction rather than composing ordinary read and write operations. A
rejected transaction leaves the CPU instruction unretired and its `T` bit unchanged.
