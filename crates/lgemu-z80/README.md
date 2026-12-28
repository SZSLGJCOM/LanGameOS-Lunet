# lgemu-z80

`lgemu-z80` is LanGame's independent, pure-Rust Z80 execution core. The core
owns only CPU state; memory, I/O devices, and the interrupt-acknowledge cycle
remain in the board adapter through `Z80Bus`.

## Specification basis

The implementation is authored from Zilog's official **Z80 CPU User Manual,
UM0080 (UM008011-0816)**:

- <https://www.zilog.com/docs/z80/um0080.pdf>

No third-party emulator implementation is a source for this crate. The tests
use synthetic instruction fixtures authored in this repository.

## Execution boundary

`Z80Cpu::step` executes one instruction, interrupt entry, or HALT refresh
cycle and returns its T-state count. Repeating ED block instructions perform
one transfer and rewind PC when another iteration is required, keeping every
call bounded. CPU state is restored if a step fails; a board is responsible
for recovery from any device side effect it performed before returning a bus
error.

The implemented documented instruction families are:

- unprefixed load, exchange, arithmetic, control-flow, stack, CPU-control,
  and immediate I/O instructions;
- documented CB rotate/shift, bit-test, reset, and set instructions;
- documented ED 16-bit arithmetic/load, interrupt, nibble-rotate, port, and
  bounded block instructions;
- documented DD/FD IX/IY instructions and documented DDCB/FDCB memory forms.

UM0080 does not define the common alias/extension encodings such as SLL,
IXH/IYL register operations, ED opcode aliases, or indexed-CB register-copy
forms. Those encodings fail with `Z80Error::UnsupportedOpcode` instead of
silently guessing behavior. Interrupt mode 0 currently accepts device-supplied
RST opcodes; other injected opcodes fail with a dedicated typed error.

