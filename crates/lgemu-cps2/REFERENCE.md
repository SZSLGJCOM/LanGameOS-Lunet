# CPS-2 research oracle ledger

The CPS-2 crate is a self-owned LanGame research implementation. It does not make a clean-room
claim: narrowly scoped BSD-3-Clause source references are explicitly attributed below and in the
repository source contracts. Its current boundaries are:

- manifest-bound immutable ZIP identity and selected-key validation;
- explicit or narrowly inferred ROM-region assembly;
- an approved-profile boundary for the exact candidate-media identity, set, board revision, input,
  protection and exact region coverage;
- a physical-to-executable identity boundary with separately attributed encrypted opcode
  preparation; `langameos.cps2.main-cpu-views.v3` binds the post-`WordSwap16` data view into that
  research identity and has no v2 compatibility path; it remains research-only and does not create
  a product launch route;
- separate 68000 opcode/data views exposed through a CPS-2-specific `r68k 0.2.2` `AddressBus`;
- a source-bound 93C46 64-by-16 serial state machine: the write-only
  `0x804040..=0x804041` output port maps high-byte bits 4/5/6 to DI/CLK/CS, IN2
  `0x804020..=0x804021` exposes DO only at bit 0, and low-byte bit 3 releases or asserts Z80
  reset. The generic EEPROM protocol/default busy periods are not a complete CPS-2 timing claim;
  the state is only part of opaque in-memory checkpoints;
- one shared raw-frame timing model: a 16 MHz main CPU and 8 MHz audio CPU use the 8 MHz,
  512 × 262 raster boundary, yielding exactly 268,288 main cycles and 134,144 audio T-states
  per frame; the main CPU executes scanline slices with CPS-B counter-driven IRQ4 delays and
  scanline-240 IRQ2; simultaneous IRQ4/IRQ2 assertion is delivered as IRQ6, while the 250 Hz
  audio IRQ phase remains continuous across frames;
- a typed object-RAM bank write latch at `0x8040e0..=0x8040e1`; only low-byte bit 0 changes
  the retained bank and reads remain diagnosed open bus; the research runtime renders the previous
  VBlank-buffered object/output state before latching the selected live bank for the next frame;
- CPS-B-21 live 16-by-16 multiplication result reads and live raster counters, while other
  write-register reads return `0xffff` open bus instead of exposing retained register storage;
- the write-only `0x700000` object aperture selecting `bank ^ 0`, the mirrored read/write
  `0x708000` aperture selecting `bank ^ 1`, and open-bus reads from both write-only CPS-A windows;
- width-correct all-ones reads, discarded writes and bounded diagnostics for unselected board
  addresses, without turning ordinary guest open-bus traffic into a terminal CPU fault;
- `qndream` and original `mvsc` source-bound research framebuffers using independently selected
  profiles, normalized graphics, dedicated palette snapshots, dynamic CPS-B layer order, latched
  OBJ_PRI masks and buffered CPS-2 objects; the currently attributed profile values are identical,
  but the set selectors remain separate. Each raster IRQ4 event commits the pre-IRQ state through
  the current raw VPOS, VBlank commits the remaining visible rows before latching next-frame
  object/output state, and the completed segmented frame remains outside product dispatch;
- a main-CPU execution probe that consumes an explicitly prepared opcode view and becomes
  terminally faulted after any failed frame rather than reusing partial machine state;
- a coupled Z80 audio-CPU probe with documented clock/interrupt timing, banked ROM, QSound command
  latches, and one 4 KiB main-68K/Z80 shared RAM window: 68K
  `0x618000..=0x619fff` uses only its low byte lane for Z80 `0xc000..=0xcfff` (the high lane reads
  `0xff` and ignores writes); Z80 `0xf000..=0xffff` remains separate. The default constructor keeps
  a disconnected latch-only device, while the explicit-firmware constructor routes D000-D002 and
  D007 through one HLE instance and binds samples only from the admitted board media;
- an isolated, deterministic QSound DL-1425 HLE that accepts caller-provided legal firmware and
  sample ROM views and implements bounded PCM/ADPCM, 24-bit sample selection, power-of-two region
  mirroring with non-power-of-two holes, FIR, echo, delay and stereo mixing. The research board
  path advances this device at Z80-instruction granularity, preserves the exact fractional sample
  phase, and requires twelve 403-frame stereo slices followed by one 404-frame slice in each
  13-video-frame period. Firmware is never embedded, identified, persisted, or discovered by the
  crate. Output is copied into the exact caller-owned slice only after a complete coupled frame
  succeeds; there is no runtime audio sink or product launch route.

These capabilities are research evidence, not a compatibility or playability claim. Original
encrypted CPS-2 programs may prepare a separate opcode view only through an explicit process-local
key; the Arcade product facade has no registered CPS-2 board.

The MAME aggregate remains an external black-box behavior oracle only. Its pinned identity and
allowed observation boundary are owned by [`contracts/arcade-oracle-registry-v1.json`](../../contracts/arcade-oracle-registry-v1.json).
The file-scoped BSD-3 references are `cps2crypt.cpp` for the cipher; `cps2.cpp` for CPS-2 clocks,
maps, graphics normalization, object/layer behavior, qndream and original mvsc input and physical layouts;
`eeprom.h`, `eeprom.cpp`, `eepromser.h` and `eepromser.cpp` for the generic 93C46 serial-state
model (the CPS-2 port wiring remains scoped to `cps2.cpp`);
`cps1.cpp` for raster IRQs, planar graphics layouts and Z80 Q RAM/bank facts; `cps1_v.cpp` for CPS
video registers, CPS-B multiplication/open-bus reads, palette snapshot behavior and tilemap routing; `cps1.h` for raw raster geometry and
the 68K low-lane shared-RAM semantics; `qsound.cpp` for the host-command ready/busy lifecycle;
`qsoundhle.h` and `qsoundhle.cpp` for the isolated HLE shape and signal path, explicitly excluding
firmware contents and identities; `dirom.ipp` for power-of-two high-address region mirroring and
non-power-of-two holes in the separately attributed 24-bit QSound sample space; and `m68kcpu.h`
for ordinary exception-vector data-view targets.
Their headers,
copyright holders, checksums, and narrow scopes are recorded in
[`contracts/arcade-bsd3-source-attribution-v1.json`](../../contracts/arcade-bsd3-source-attribution-v1.json).
The crate may use only those fact sets; it must not copy or store upstream source text, generated
XML, generic driver/device tables, ROM/hash databases, ROM/BIOS/firmware/key material, artwork,
captures, save states, or external-emulator output vectors.

The checked-in tests use self-authored synthetic fixtures. They verify that reset and instruction
fetches use supervisor/user program function codes, ROM operands and ordinary exception vectors use
the data view, IRQ2 wakes `STOP`, input reads reach the board ports, and opaque checkpoints restore
CPU, bus, fixed raw-frame timing, audio IRQ phase, pending-IRQ state, partial-frame staging and its
next uncommitted visible row. Firmware-connected audio fixtures additionally verify that a D002
command makes the same HLE observed at D007 busy, scheduled HLE progress restores ready, the
403/404 sample phase repeats exactly, and opaque checkpoints replay HLE output while rejecting a
different firmware backing. Synthetic raster tests verify that pre/post-IRQ palette and scroll
state affect only their committed row ranges, global flip maps partial ranges deterministically,
failed frames do not publish staged rows, and the public frame report aggregates only committed
pixels. Scheduling and redraw remain instruction- and IRQ-event-granular; they do not claim
mid-scanline pixel effects or cycle-accurate whole-board scheduling. The local ignored
qndream and original mvsc CPU diagnostics each target 600 bounded main/audio frames. Separate
ignored routes require both the archive root and an explicit caller-owned QSound firmware path,
then use one fixed 404-frame backing slice to run the same 600-frame bound. The repository contains
neither qndream nor mvsc media, nor firmware, so these targets are not checked-in evidence of a successful real-media run. They are not
an external-emulator output vector or a playability claim. Local diagnostics may inspect
user-supplied archives without recording their ROM bytes, keys, hashes, screenshots, audio, or
emulator-derived expected outputs. Complete CPS-2 board behavior and CPU lifecycle evidence remain
open research issues. The separate `cps2-research-boundary.md` review is absent from this tree.
Product use still requires a review of those conditions.

For a retained last-instruction context, the research probe may project only whether the current
next opcode-fetch target is word aligned and whether one word fits its prepared opcode image after
the CPS-2 24-bit mask. The projection contains no address, opcode, or program bytes; it does not
read either bus view, alter error text, retry a fault, or change exception delivery. A fact
projection following a control transfer is therefore diagnostic context only, not evidence that the
data-derived target or hardware exception behavior is correct.

## Independent implementation sources

- Zilog, *Z80 CPU User Manual*, UM008011-0816:
  <https://www.zilog.com/docs/z80/um0080.pdf>. This is the instruction and
  T-state specification for `lgemu-z80`.
- Loïc “Wydd” Petit, independently drawn CPS-2 93646A board schematic, CC-BY:
  <https://petitl.fr/cps2/93646A.pdf>. Only observable hardware facts such as
  the 8 MHz Z80 clock, 250 Hz interrupt divider, memory decode, bank latch and
  QSound front-end latch wiring are used.

The QSound HLE references grant only the independently implemented research behavior recorded in
the attribution contract. They do not grant firmware contents, a DSP16 CPU core, a product audio
sink, or product-runtime integration. The separately attributed `cps2crypt.cpp` reference covers only the reviewed
cipher boundary.

## DL-1425 firmware load contract (2026-09-14)

Competitors pack the Capcom QSound device ROM as `qsound.zip` with member
`dl-1425.bin` (0x2000-byte device region; some dumps are 0x6000 with trailing
ignored bytes). LanGame mirrors that file-name contract in
`qsound_firmware_load`: resolve `qsound.zip` / `dl-1425.bin` beside a ROM
root or accept an explicit caller path, validate length + published CRC32, and
fail closed when missing. Firmware bytes are never embedded, downloaded, or
synthesized by this crate.
