# CPS-3 security reference boundary

`lgemu-cps3` is LanGame-owned Rust research code. This crate does not include an external
emulator runtime, driver table, XML, generic ROM/hash database, ROM, firmware, decrypted program,
capture, save state, or compatibility result. Its reviewed original-CPS-3 security-family mapping
is bounded to exact set identifiers and is not a collection scanner or a general compatibility
database. The five fixed no-CD profiles (`sfiiin`, `sfiii2n`, `jojon`, `jojobanr1`, and
`sfiii3n`) are source-owned, exact research contracts for caller-owned media.

## Narrow licensed-source exception

For the bounded CPS-3 address-mask/XOR, four-lane program-SIMM CPU view, boot/program operand-data
and immutable boot-ROM write boundaries, fixed cache-RAM raw/opcode behavior, DMA raw-media source behavior, the
sprite/colour/character/PPU-DMA and VBlank source-latch boundaries, the exact peripheral-map,
trace-only WD33C93 physical-lane, EEPROM-aperture boundaries, and the selected no-CD media layouts
described below, the user explicitly authorized source-reference review of the local file:

`mame/src/mame/capcom/cps3.cpp`

That file's header identifies it as BSD-3-Clause and names David Haywood, Andreas Naive, Tomasz
Slanina, and ElSemi as copyright holders. The LanGame implementation is independently written in
Rust; it does not copy source text, driver registration, generated data, or runtime structure from
that file. Under the approved compatibility-data scope, `cps3_compatibility_security.rs` contains
only the reviewed address/transform values and exact original set-to-family bindings required by
the current CPS-3 media profiles. It excludes bootleg no-encryption paths and does not import a
MAME driver table, XML, runtime, or general hash database. The five no-CD research contracts declare
exact member paths, sizes, and digests for caller-owned local media, then verify them through the
shared bounded resolver; their layouts were cross-checked against the corresponding fixed
`ROM_START(...)` declarations.

The CPU program-data boundary is a behavior-only observation from that same authorized source:
its boot decryption preparation and program mapping expose the prepared CPU view for both fetches
and ordinary data reads from boot flash and selected program SIMMs, while immutable raw bytes remain
available only to explicit raw-media paths. It does not import the MAME runtime or map tables.

The CPS-3 board alone opts into `Sh2DataAlignmentPolicy::BytewiseFallback` for **data** accesses;
the shared SH-2 default stays strict and instruction fetches remain aligned. The exact local
`sfiii3n` startup reaches an intentional `MOV.W R0,@(1,R12)` at `PC 0x00013dce` with `R12 == 3`
after the bounded sprite-DMA completion boundary. The CPS-3 bus therefore receives the original
unaligned word transaction (or ordered bytes only when a board declines a wide transaction), rather
than claiming generic base-SH-2 address-error handling. This is a narrow custom-derivative
compatibility boundary, not a general relaxation of the shared CPU semantics.

That source also identifies only the physical `0x00000000..=0x0007ffff` BIOS aperture as ROM. The
write side of that exact declaration was independently bounded using the fixed local
BSD-3-Clause files `mame/src/emu/addrmap.h` and
`mame/src/emu/emumem.cpp`, whose headers name Aaron Giles, and Aaron Giles plus
Olivier Galibert, respectively. Only the facts that the ROM declaration installs no write handler
and that such a write does not mutate backing storage are used. After SH7604 alias normalization,
fully contained ordinary CPU or validated DMAC writes to a `BootFlash` mapping beginning at
physical zero are discarded while raw, operand, and opcode views remain unchanged. Remapped boot
sources and aperture or mapping crossings remain rejected. A program-SIMM destination is accepted
only when an isolated no-CD research session explicitly attaches the separately documented flash
overlay; all other SIMM destinations remain rejected. No generic address mapper, memory runtime,
cartridge/SIMM flash command, or flash-programming state machine is imported from that source.

## Program-SIMM flash research source

Program-SIMM flash behavior is separately bounded by the public Fujitsu Semiconductor
`MBM29F016A-70/-90/-12` data sheet, document `DS05-20844-4E`. The repository records its publisher,
retrieval links, factual scope, and excluded hardware features in
`contracts/arcade-hardware-source-evidence-v1.json`; the matching source-registry record is
`fujitsu_mbm29f016a_datasheet_reference`.

That evidence permits only the independent session-level model of four 2 MiB x8 devices per
program SIMM, their 32 uniform 64 KiB erase sectors, and the documented JEDEC read/reset,
autoselect, byte-program, sector-erase, and chip-erase command sequences. It does not permit
copying data-sheet prose or diagrams, MAME code, media bytes, key material, device tables, capture
data, or any generic flash runtime. High-voltage protection, pin-level RY/BY behavior, physical
timing, data polling, toggle bits, erase suspend/resume, persistence, and product admission remain
outside this research boundary.

The resulting flash overlay is owned by one no-CD research session, survives only CPU resets of
that same board, and is discarded when the session is dropped. It is never written to caller media,
archives, CHD, save data, or another host path. This source addition leaves
`capcom_cps3/flash_simm` closed in the Arcade source matrix and does not make CPS-3 product-ready
or playable.

For that physical-ROM discard boundary, full aperture containment determines whether a write is
discarded; it does not add a second alignment requirement after the CPS-3 CPU compatibility path
has admitted an access. Thus the fixed-board custom-SH-2 case can retain one unaligned word
transaction at physical address `0x00000005` as one discarded word diagnostic, while a transaction
crossing the aperture still fails closed.

The physical-media security profile rejects a boot-flash range larger than this 512 KiB aperture
before it can prepare an opcode view. `Cps3ProgramViews` remains a lower-level synthetic
research-fixture constructor, so it may model deliberately noncanonical **physical** maps, but it
rejects a raw mapping base that SH7604 address normalization would change. Canonical mappings
remain accessible through cached/cache-through CPU and DMAC aliases; only an aliased declaration
is rejected.

The cache-RAM boundary is likewise behavior-only: the exact `0xc0000000..=0xc00003ff` window
retains raw main-CPU data bytes, while its instruction-fetch view is refreshed as a separately
masked big-endian dword after a write. It does not import the MAME handler, address-map runtime,
or any larger high-address mapping.

The DMA media boundary is behavior-only: CPS-3 DMA reads the caller-installed raw boot/SIMM view,
not the CPU's prepared opcode/operand view. The independently observed initial boot transfer masks
its destination to four exact longword positions: `0x07ff0000`, `0x07ff0004`, `0x07ff0008`, and
`0x07ff000c`. Each complete 4-byte DMA group is discarded and completes normally. This exception
does not admit a byte, word, burst, adjacent address, or wider open-bus map. The synchronous mover
may also discard writes to the exact immutable boot-ROM boundary described above, but only after
complete transfer preflight; SIMM destinations remain rejected.

The PPU boundary includes the three write-only register groups at `0x040c0000..=0x040c007f`, the
no-operation read at `0x040c0000..=0x040c0007`, DMA status, exact sprite/colour/character RAM
apertures, sprite-list snapshot control, character/graphics bank registers, and the character and
palette DMA controls. Character DMA independently implements list commands 0, 2, 3, and 4 with
the reference source ordering, RLE state, 23-bit destination behavior, and bounded transactional
validation. Palette DMA independently implements its combined register lanes, pair-swapped raw
16-bit source reads, masked word destination, and the `get_fade`/colour-RAM transform. Explicit
graphics media consists only of caller-selected adjacent SIMM pairs at caller-selected source
addresses; missing media remains unmapped. The implementation does not copy handlers, graphics
layouts, rendering code, driver tables, or ROM definitions from the reference. A separately owned
diagnostic sprite preview consumes only the retained PPU snapshot and independently implements the
reviewed 16-by-16 character-byte order, palette lookup, list fields, flip, and scale semantics.
The tilemap preview uses the current sprite RAM and the retained tilemap registers.

### Score screen, blending and zoom references

The separate record `bsd3_capcom_cps3_video_references` covers video behavior
in the BSD-3-Clause [MAME CPS-3 driver](https://github.com/mamedev/mame/blob/dbc26ce206b0fbb866abced2d383c1076916f756/src/mame/capcom/cps3.cpp).
The [source ledger](../../contracts/arcade-bsd3-source-attribution-v1.json)
identifies the authors and digest. The full notice appears in
[arcade-notices.txt](../../apps/lunet/licenses/arcade-notices.txt).

The score-screen overlay in `src/ppu/score_overlay.rs` credits the layout
and scan behavior of `draw_fg_layer`. It draws an 8×8 foreground with pen
zero transparent. The comments in `src/ppu/renderer.rs` identify the
reference behavior for character order, sprite and tile scaling, palette
indices, blending and fullscreen zoom. The preview reports skipped entries
and unapplied palette effects. These observations do not establish full
rendering accuracy.

The earlier `cps3-research-video-attribution.md` notes are absent from this
tree. This entry records only the references identifiable in the surviving
source and comments.

The reference's 4-microsecond sprite callback and single shared 100-microsecond character/palette
callback are retained only as caller-advanced bounded completion intervals. A later character or
palette trigger resets the common deadline, whose one expiry clears status `0x6` and latches the
mapped CPS-3 IRQ10 source; sprite completion clears only its own busy bit. These values are
mature-oracle scheduler checkpoints rather than a claim of measured hardware timing. Instruction
retirement does not advance board time, no cycle-accurate DMA scheduler is claimed, and PPU DMA
itself does not choose an SH7604 priority/vector or deliver an interrupt to the CPU.

`Cps3PpuTimerClock` and `run_ppu_timer_clocked_interval` are a narrower opt-in convenience for
initial BIOS progress: the same reviewed configuration declares a 6.25 MHz external SH7604 clock
with a 4x internal multiplier, so the clock converts the shared CPU's documented minimum core
cycles using a 25 MHz reference (25 cycles per PPU microsecond). It advances only the existing PPU
timer state after retired instructions or accepted interrupt entries. It deliberately excludes bus
wait states, does not advance reference-video/VBlank, and is not a cycle-accurate CPS-3 scheduler
or a playability claim; a host still owns video timing and any later complete event loop.

`Cps3ReferenceBoardClock` and `run_reference_clocked_interval` extend that same opt-in reference
path with the source configuration's `42_954_545 / 5` video clock. They retain its fractional ratio
against the 25 MHz CPU reference and advance the existing `546 * 264` video-tick profile after each
retired instruction or accepted interrupt entry, so VBlank can be latched at a deterministic
boundary. This still excludes wait states, real presentation timing, complete rendering, audio, input, and a
complete CPS-3 event loop; it is a startup/reference clock, not a playability assertion.

The same version-locked reference provides only an initial VBlank profile: `546 * 264 = 144144`
reference ticks per frame, with a VBlank rising edge at `546 * 224 = 122304`. The caller may advance
that profile independently of PPU DMA time; a crossing latches CPS-3 IRQ12, and leaving VBlank does
not clear it. These are profile coordinates rather than a hardware clock, CRTC assertion, or reset
phase. The profile has no event queue: a multi-frame advance coalesces crossed VBlank edges into
the same source latch, so a host must interleave CPU and acknowledge work when edge timing matters.
The reference map's `0x040c008c..=0x040c0093` gap still selects no device: complete data reads
return zero and complete aligned byte/word/long writes are discarded, with only saturating counters
and last-access records retained as bounded diagnostics. This does not admit instruction fetch or
expand either adjacent register aperture.

The CPS-3 sound boundary was independently implemented from behavior review of the
fixed local BSD-3-Clause files `cps3_a.h` and `cps3_a.cpp`, whose header names Philip Bennett as
copyright holder. Register banks, key-on cursor resets and unknown-offset diagnostics live on the
main-CPU bus. Separately, `research_audio` hosts an independent research HLE mixer that consumes
those registers plus flat graphics-source sample bytes (`addr - 0x0040_0000`, then endian XOR) to
publish interleaved stereo `i16` PCM at `clock/384` (~37286 Hz) for the no-CD research session
`run_frame` path only. It does not copy the reference mixer implementation, does not claim product
audio qualification, and does not authorize LINK or Arcade product launch.

The exact CPS-3 peripheral-map boundary additionally retains caller-controlled active-low input
dwords, the low cabinet-output byte, the developer-DIP read window, score-screen byte-lane RAM and
write-only register state, four write-only IRQ-acknowledge counters, and four corresponding
observable source latches. The score-screen
`0x00ff00ff` mask leaves alternate physical byte lanes at the source map's default zero/discard
semantics; complete reads from the write-only score-screen and IRQ-acknowledge apertures likewise
return zero. An IRQ acknowledgement clears only its matching source latch; it never creates or
asserts another source, chooses a priority/vector by itself, or clears a source because the CPU
accepted it. The board's separately bounded SH7604 resolver may then consider any still-asserted
source. The three exact source-map no-handler ranges `0x040c008c..=0x040c0093`,
`0x05000a20..=0x05000fff`, and `0x05150000..=0x05150003` return zero and discard writes with
bounded diagnostics. Separately, the local `sfiiin` bootstrap has one observed byte read at
`0x05050033`: it is beyond the source-mapped score-screen register aperture and receives the
same default-zero read value. The core admits only that byte read and records it separately; it
does not admit its adjacent addresses, word/longword reads, writes, or instruction fetch. No
other intervening gap or address is admitted; the separately bounded EEPROM and trace-only
WD33C93 apertures are the only stated exceptions.

The fixed `0x03000000..=0x030003ff` FRAM aperture is a separate 1 KiB, zero-initialized volatile
main-CPU read/write mapping. It is deliberately not a fetch, DMA, persistence, timing, or generic
RAM facility, and installed-media data mappings are rejected if they overlap it.

The same fixed source map declares a WD33C93 indirect port at `0x05140000..=0x05140003` through
the `0x00ff00ff` lane mask. The two port labels use a separate, equally narrow review of
`mame/src/devices/machine/wd33c9x.cpp`, whose BSD-3-Clause header names Tyson Smith:
offset `0` is the address-select-write/auxiliary-status-read port and offset `1` is the
selected-register port. This implementation retains only a diagnostic boundary: physical byte
lane `+1` records the former port and physical lane `+3` records the latter; `+0` and `+2` remain
unmapped. A selected byte, word, or longword access records the requested and SH7604-normalized
address, width, direction, and selected write bytes, then fails without a value, controller
register state, SCSI target, CD, CHD, IRQ, or DRQ behavior. For a big-endian longword
`0x00AA00DD`, the record preserves `AA` at lane `+1` before `DD` at lane `+3`. This permits a
caller-supplied legal BIOS execution to reveal its first required transaction without choosing an
unsupported no-target or no-media branch. It does not use any `wd33c9x` controller behavior
beyond those two interface labels; all controller-specific details remain outside this trace scope.

At the pinned local MAME commit `dbc26ce206b0fbb866abced2d383c1076916f756`, that same
`mame/src/mame/capcom/cps3.cpp` reference maps
`0x05001000..=0x05001203` to a 128-byte, default-zero EEPROM allocation and one 16-bit selected
read latch. The independently written boundary retains only the observed memory-facing partitions:
relative `0x080..=0x0ff` backing-store writes, zero-return selection reads at
`0x100..=0x17f`, discarded writes at `0x180..=0x1ff`, and the latched data/busy read at
`0x200..=0x203`. It is not a serial 93C46 protocol model, host NVRAM persistence, SCSI/CD behavior,
or a compatibility, launch, or playability assertion.

The zero value for exact unselected ranges, masked-out score-screen lanes, and reads from write-only
apertures is a behavior-only observation of the fixed local BSD-3-Clause file
`mame/src/emu/addrmap.cpp`, whose header names Aaron Giles as copyright holder.
It is used only to retain this source map's default `unmap=0` result; it does not import the address
map runtime or admit any wider gap, alias, or adjacent address.

## Narrow SH7604 device exception

For the cached/cache-through external-address alias, exact ICR/CCR locations, WTCNT and FMR/SBYCR
byte/word register behavior, the bounded external-IRL resolver, the bounded DMAC and BSC
byte/word/longword register behavior, and the observed A5 readback value only, the user also
authorized behavior-reference review of:

`mame/src/devices/cpu/sh/sh7604.cpp`

`mame/src/devices/cpu/sh/sh2.cpp`

Both files identify as BSD-3-Clause and name Juergen Buchmueller and R. Belmont as copyright
holders. The LanGame SH7604 behavior is independently written and is limited to the external
`0xc7ffffff` alias applied below `0x40000000`,
`0xfffffee0..=0xfffffee1`, `0xfffffe92`, `0xfffffe80..=0xfffffe81`, `0xfffffe90..=0xfffffe91`, the
DMAC request-control bytes at `0xfffffe71..=0xfffffe72`, the mapped DMAC apertures from
`0xffffff80..=0xffffffb3`, the BSC block at `0xffffffe0..=0xfffffffb`, plus the fixed A5 readback window at
`0x40000000..=0xbfffffff` with discarded writes. WTCNT retains only its keyed counter/control
register state and exact readback lanes; it does not advance time or create timer, interrupt, or
reset behavior. FMR/SBYCR retains
only low-byte standby-control readback and discards frequency-multiplier writes; it does not change
the clock rate or stop modules. ICR retains only NMIE (bit 8) and VECMD (bit 0) through exact byte
and word lanes. This ICR-only model atomically rejects a longword beginning at ICR because its
remaining lanes select unmodeled IPRA; that prevents partial byte fallback and is not a claim about
general SH7604 longword behavior. With VECMD clear, the currently generated CPS-3 IRQ10/IRQ12
sources resolve as external IRL priorities 10/12 and use autovectors `0x45`/`0x46`; the higher
asserted source wins and CPU acceptance does not clear it. With VECMD set, no D7-D0 vector provider
exists, so an otherwise eligible entry stops at an explicit unsupported boundary rather than
guessing a vector. NMI input, on-chip priorities, other external source generation, external-vector
delivery, and the wider INTC remain excluded. The BSC retains only BCR1/BCR2, WCR, MCR, RTCSR, RTCNT, and RTCOR
state with exact big-endian access lanes, BCR longword unlock behavior, and documented readback
masks; it does not alter memory timing, refresh RAM, or advance a refresh timer. The implementation
retains DMAC channel 0/1 DRCR, SAR/DAR/TCR/CHCR, VCRDMA0/1, and DMAOR register state, access lanes,
and read/write masks. Its isolated synchronous mover applies the SH7604 external-address mask,
transfer-size alignment, fixed/increment/decrement modes, burst grouping, TCR-zero expansion, and
the register-visible TCR/TE completion state. A 1 MiB host-safety ceiling and complete preflight
validation prevent partial oversized or unmapped transfers. DRCR does not create a DMA IRQ source
or trigger peripheral interrupt-controller recomputation; interrupt-enabled transfers fail
explicitly before movement. It contains no asynchronous DMA scheduler, timing model, or DMA
interrupt side effect. The implementation contains no copied source text, generic SH7604 runtime,
cache array, wider peripheral map, or generated
compatibility data. This exact A5 source-map range is admitted without allocating backing memory;
the adjacent `0xc0000000` cache-RAM staging segment remains separate. This is not a product
capability or a full SH7604 implementation.

The corresponding scope is intentionally small:

- caller-supplied key material and caller-owned physical-device ranges for generic profiles;
  fixed no-CD profiles use only their reviewed exact-set binding, and Second Impact keeps its
  encrypted boot flash separate from raw CPU program-SIMM views;
- SH7604 instruction/data accesses below `0x40000000` apply `0xc7ffffff`, making cached and
  cache-through addresses aliases while preserving all higher addresses;
- security-profile boot media is no longer than the physical 512 KiB BIOS aperture; raw synthetic
  mappings must be declared at their physical (not cache-through alias) bases;
- boot flash at `0x00000000`, explicit four-lane SIMM 1 at `0x06000000`, and optional explicit
  four-lane SIMM 2 at `0x06800000`;
- separate raw-data and CPU-opcode views. Installed media remains immutable; an explicit no-CD
  session owns a copy-on-write program-SIMM overlay whose raw, operand, and opcode bytes are
  derived from the same current four-lane dword. Fully contained byte/aligned-word/aligned-long
  CPU writes and DMAC transfer groups commit to that overlay only after whole-group preflight;
  failure leaves all selected array bytes unchanged and ends their command cycle. BootFlash writes
  are still discarded only for the physical-zero mapping inside `0x00000000..=0x0007ffff`, with
  saturating last-access diagnostics; remapped BootFlash, crossing transactions, graphics flash,
  and SIMMs without that explicit overlay remain rejected;
- bounded CPS-3 DMA source reads use the current raw device view; only the independently observed
  `0x07ff0000..=0x07ff000b` discarded-write destination is admitted as open bus;
- exact CPS-3 PPU boot-register storage at `0x040c0000..=0x040c007f`, zero-valued no-operation
  reads at `0x040c0000..=0x040c0007`, and DMA status at `0x040c000c..=0x040c000d`;
- 512 KiB sprite RAM with validated sprite-list/sublist snapshots, 256 KiB big-endian colour RAM,
  and 8 MiB character RAM through its banked 1 MiB CPU window;
- character-RAM and graphics-flash bank register lanes, character-DMA command/source/control
  lanes, commands 0/2/3/4, bounded transactional command/source validation, and explicit adjacent
  raw graphics-SIMM pair mappings; the transaction rejects more than 16 MiB of output or source
  reads rather than allocating unbounded work;
- palette-DMA source/destination/fade/control lanes, its 17-bit maximum length, pair-swapped raw
  source words, masked colour destination, fade transform, and transactional missing-source
  rejection;
- caller-advanced 4-microsecond sprite completion and one shared, resettable 100-microsecond
  character/palette completion interval whose expiry clears status `0x6` and latches source IRQ10;
  sprite completion has no source-latch effect. The intervals are mature-oracle checkpoints, not
  measured hardware timing; there is no instruction-derived board time, other DMA IRQ, renderer,
  graphics-flash aperture, or cycle-accurate PPU scheduler;
- caller-driven reference video phase only: `144144 = 546 * 264` ticks/frame and a VBlank rising
  boundary at `122304 = 546 * 224`; crossing it latches IRQ12 independently of PPU DMA time.
  These are version-locked reference-profile coordinates, not a hardware clock, CRTC, or reset
  phase. Multiple crossed edges coalesce into one level latch because no event queue exists;
- `run_research_time_slice` accepts caller-supplied PPU microseconds and reference-video ticks
  together with a non-zero instruction budget. It applies device time at the beginning of the
  slice before SH-2 arbitration, so an already sleeping CPU can accept a newly latched IRQ10/IRQ12
  in that slice. It derives no device time from SH-2 retirement or core cycles, leaves CPU-created
  device work for a later slice, and rejects reset/empty requests before changing device state;
- no device in `0x040c008c..=0x040c0093`; exact complete data reads return zero and exact complete
  aligned writes are discarded, with bounded saturating access diagnostics and no fetch mapping
  or expansion into adjacent apertures;
- sound at `0x040e0000..=0x040e02ff`: sixteen eight-register voices, key state,
  off-to-on position/fraction reset, and bounded unknown-offset diagnostics; no sample synthesis,
  and research-only stereo HLE publish via `Cps3NoCdResearchSession::run_frame`; product audio qualification remains excluded;
- caller-controlled active-low inputs, low-byte cabinet output, exact developer-DIP reads, 0x8000
  logical bytes of score-screen RAM through `0x00ff00ff` lanes, and bounded score-screen register
  state; masked-out physical byte lanes use zero/discard semantics and write-only register reads
  return zero;
- fixed `0x03000000..=0x030003ff` zero-initialized volatile 1 KiB FRAM for main-CPU reads and
  writes only; no instruction fetch, DMA, persistence, timing, generic-RAM expansion, or overlap
  with installed-media data mappings;
- exact EEPROM aperture `0x05001000..=0x05001203`: a 128-byte default-zero in-instance store,
  one 16-bit selected-read latch, relative backing-store writes at `0x080..=0x0ff`, zero-return
  selection reads at `0x100..=0x17f`, discarded writes at `0x180..=0x1ff`, and the latched
  data/busy read at `0x200..=0x203`; no physical serial protocol or host NVRAM persistence;
- four exact write-only IRQ-acknowledge apertures with zero reads and saturating counters, plus
  four matching observable source latches. An acknowledge clears only its matching latch and cannot
  synthesize another source or directly route an IRQ; any later CPU delivery is selected only by
  the bounded external-IRL resolver and never clears the latch,
  plus exact zero-read/discard-write no-handler ranges `0x05000a20..=0x05000fff` and
  `0x05150000..=0x05150003`; adjacent mapped or unmapped space remains distinct;
- a CPS-3-board CPU program-data path through prepared boot and program-SIMM views; immutable raw
  installed-media reads remain available only to the explicit raw-media and DMA paths.
- exact raw/decrypted opcode separation for the fixed 1 KiB CPS-3 cache-RAM staging segment after
  guest writes; no general cache model or wider high-address mapping;
- exact SH7604 CCR configuration/readback state and observed purge requests only;
- exact SH7604 WTCNT `0xfffffe80..=0xfffffe81` status/counter readback and keyed
  counter/control state only; no timer advancement, interrupt, reset, or adjacent WTC register is
  admitted by this exception;
- exact SH7604 FMR/SBYCR `0xfffffe90..=0xfffffe91` readback and low-byte standby-control state
  only; no clock-rate change, module stopping, or adjacent internal register is admitted by this
  exception;
- exact SH7604 ICR `0xfffffee0..=0xfffffee1` NMIE/VECMD byte/word lanes only. A longword beginning
  there is atomically rejected by this ICR-only map because it would extend into unmodeled IPRA.
  VECMD=0 resolves the currently generated IRQ10/IRQ12 latches as priorities 10/12 and autovectors
  `0x45`/`0x46`; VECMD=1 has no D7-D0 vector provider and therefore reports an explicit unsupported
  boundary only when the SH-2 can accept the selected request. NMI, on-chip priorities, external
  vector delivery, other external lines, and wider INTC behavior remain excluded;
- exact SH7604 DMAC DRCR0 at `0xfffffe71` and DRCR1 at `0xfffffe72` as independent two-bit byte
  state only, without peripheral interrupt-controller recomputation; channel 0/1 SAR/DAR/TCR/CHCR apertures
  at `0xffffff80..=0xffffff9f`, VCRDMA0 at `0xffffffa0..=0xffffffa3`, VCRDMA1 at
  `0xffffffa8..=0xffffffab`, and DMAOR at
  `0xffffffb0..=0xffffffb3`, including byte/word/longword lanes, the 24-bit TCR mask, 7-bit vector
  mask, transfer-end write preservation/clear behavior, and DMAOR mask/status preservation; the
  bounded synchronous mover applies `0xc7ffffff`, transfer-size alignment,
  fixed/increment/decrement modes, burst grouping, TCR-zero expansion, and TCR/TE completion;
  gaps remain unmapped, requests above 1 MiB fail before movement, and asynchronous scheduling,
  timing, DMA interrupt side effects, and all unlisted INTC behavior are excluded;
- exact SH7604 BSC `0xffffffe0..=0xfffffffb` BCR1/BCR2, WCR, MCR, RTCSR, RTCNT, and RTCOR
  byte/word/longword readback and retained state only, including BCR longword unlock and readback
  masks; no memory-timing effect, refresh RAM, refresh-timer advancement, or adjacent internal
  register is admitted by this exception;
- the fixed `0x40000000..=0xbfffffff` A5 window, whose complete byte/word/longword lanes read
  `0xa5a5a5a5` and whose writes are discarded without backing allocation; the adjacent CPS-3
  cache-RAM staging segment remains separate.

This provenance note is not product approval or a compatibility, launch, or playability claim. Its
formal file identity and BSD-3 scopes are recorded in
[`contracts/arcade-bsd3-source-attribution-v1.json`](../../contracts/arcade-bsd3-source-attribution-v1.json);
the Arcade source matrix remains closed.
Complete rendered video, sound synthesis/audio output, a product input route, graphics-flash programming,
cartridge flash other than the explicit no-CD program-SIMM overlay, unsupported flash timing and
status behavior, SH7604 NMI/on-chip priorities/external vector delivery and all unlisted interrupt
behavior, asynchronous/timed SH7604 DMA, EEPROM serial protocol or host persistence, a WD33C93
controller, SCSI/CD/CHD behavior, complete SH-2 execution, and real-game acceptance each require
their own evidence and authorization.
