# lgemu-cps3

This crate provides a bounded CPS-3 SH-2 main-CPU execution surface. Callers provide a typed
program image and a typed writable-RAM region, each with an explicit address. It has no ambient
host-resource or media discovery API, so only caller-provided mapped bytes can select program data.

The crate additionally carries six source-owned profiles for the preinstalled,
no-CD `sfiiin`, `sfiii2n`, `jojon`, `jojobanr1`, `sfiii3n`, and `redearthn` layouts in MAME-compatible parent
archives. Each profile names every boot-flash and SIMM member by exact archive path, size, and
SHA-1, resolves through `arcade-set-media`, then binds the verified set identity to its reviewed
CPS-3 security-family configuration. Users do not provide an environment key. Local launch through
the Arcade facade is authorized for those verified sets. This does not certify commercial-game
compatibility, full rendering/audio fidelity, CD installation or SCSI support.

For explicitly prepared installed media, the crate keeps three deliberately separate read paths:

- `Cps3ProgramViews::read_data_u8` exposes immutable physical boot-flash and SIMM bytes.
- SH-2 instruction fetches and ordinary CPU data reads within a matching program-device mapping
  use the caller-prepared CPU program image.
- Raw installed-media bytes remain available only through the explicit raw-data inspection path;
  a program-device mapping with no prepared CPU image falls back to its raw bytes.

After SH7604 external-address normalization, complete byte, aligned word, and aligned longword
writes wholly contained by the physical boot-ROM mapping at `0x00000000..=0x0007ffff` are
discarded without changing the raw, operand, or opcode view. Saturating diagnostics retain the
normalized address and native width of the latest discarded CPU transaction or committed DMAC
destination byte. A remapped boot source, a transaction crossing either the mapped media or BIOS
aperture, and every program-SIMM write still fail as program writes. This is immutable ROM-map
behavior, not cartridge-flash programming or a flash-command state machine.

The physical-media path enforces that aperture before any opcode preparation: a
`Cps3SecurityProfile` rejects a `BootFlash` range longer than 512 KiB. The lower-level
`Cps3ProgramViews` constructor deliberately remains usable for synthetic raw-map fixtures, but
rejects a mapping base that SH7604 normalization would alias to a different physical address.
CPU and DMAC accesses may still use cache-through aliases for a canonical mapping; only declaring
the mapping at an alias is rejected because it would otherwise be inaccessible after normalization.

When a caller supplies an explicit `Cps3SecurityProfile` (or opts in with an explicit
`Cps3SecurityKey` on `Cps3ProgramViews`), the main CPU additionally maps only
`0xc0000000..=0xc00003ff`. Ordinary CPU data reads and writes there use mutable raw cache-RAM
bytes. Instruction fetches use a separate address-mask/XOR view refreshed for the affected
big-endian dword after each raw write. This narrow executable staging segment is not an SH7604
cache-array model and does not map any other high-address region.

`Cps3MainCpuBoard::reset_from_boot_vectors` reads a big-endian PC and R15 from complete dwords in
one prepared boot opcode image and admits reset only when the PC fetch and initial pre-decrement
stack push are mapped. Adjacent opcode images cannot be stitched together to form a reset vector.
The direct `reset(entry_point)` API remains available for synthetic fixtures.

For ordinary SH7604 fetches and data accesses below `0x40000000`, the main-CPU bus applies the
`0xc7ffffff` external-address mask. The cached and cache-through windows therefore resolve to one
physical CPS-3 mapping; internal high addresses and the A5/cache-RAM boundaries remain unchanged.
The fixed `0x03000000..=0x030003ff` FRAM aperture is a zero-initialized, volatile main-CPU data
mapping only: it has no instruction-fetch, DMA, persistence, timing, or generic-RAM behavior.

The only SH7604 internal devices modeled today are its ICR at `0xfffffee0..=0xfffffee1`, CCR at
`0xfffffe92`, WTCNT at
`0xfffffe80..=0xfffffe81`, FMR/SBYCR at `0xfffffe90..=0xfffffe91`, DMAC request-control bytes at
`0xfffffe71..=0xfffffe72`, the bounded DMAC longword apertures at `0xffffff80..=0xffffffb3` (with
the hardware map's gaps), the BSC register block at
`0xffffffe0..=0xfffffffb`, and the fixed A5 window at `0x40000000..=0xbfffffff`. The CCR remains a
one-byte register even when an aligned SH-2 word transaction addresses its base; readback
configuration and cache-purge requests are observable. WTCNT exposes its exact byte/word status
and counter lanes plus the keyed counter/control register state; its counter does not advance.
FMR/SBYCR retains the low-byte standby-control readback and discards high-byte or full-word
frequency-multiplier writes. ICR retains only NMIE (bit 8) and VECMD (bit 0) through exact byte
and word accesses; this ICR-only model rejects a longword beginning at ICR atomically because its
remaining lanes would select unmodeled IPRA, so SH-2 byte fallback cannot partially modify
configuration. That rejection is a bounded-model rule, not a claim about all SH7604 longword bus
behavior. ICR's reset-default VECMD mode resolves only the board's asserted external
IRL sources: IRQ10 uses autovector `0x45`, IRQ12 uses `0x46`, and the higher pending source wins.
`run_interval` tries that delivery before each attempted retirement without clearing the source
latch. If the SH-2 remains in SLEEP after that resolution, the interval returns its actual retired
count and `waiting_for_interrupt` rather than fabricating progress; an eligible source wakes it
through normal exception entry. VECMD=1 requires external D7-D0 vector data, which this bounded
board does not have, so an otherwise eligible request fails explicitly even while SLEEP is waiting.
There is no NMI input, on-chip-peripheral priority model, external-vector input, or wider INTC
behavior. The BSC retains BCR1/BCR2, WCR, MCR, RTCSR,
RTCNT, and RTCOR state,
including exact big-endian byte/word/longword lanes, BCR longword unlocking, and reserved-bit
readback masks; it does not alter memory timing or advance a refresh timer. This crate creates no
SH7604 timer, reset, clock-rate, or module-stop behavior. The DMAC retains channel 0/1
DRCR0/1 two-bit byte state plus SAR/DAR/TCR/CHCR, VCRDMA0/1, and DMAOR byte/word/longword lanes,
including the 24-bit TCR, 7-bit vector, DMAOR, and transfer-end status semantics. DRCR writes do not
create a DMAC IRQ source or synthesize peripheral interrupt-controller recomputation. The DMAC
can synchronously complete a validated transfer of at most 1 MiB from raw boot/SIMM media into
writable RAM, cache RAM, or the explicitly admitted discarded-write destinations. Transfer
planning applies the SH7604 `0xc7ffffff` external-address
mask, transfer-size alignment, fixed/increment/decrement address modes, burst grouping, and the
24-bit TCR zero expansion. Completion clears TCR and sets CHCR.TE while retaining SAR/DAR, matching
the register-visible completion state. The observed boot request's three longword writes to the
exact masked open-bus range `0x07ff0000..=0x07ff000b` are discarded and still complete; no wider
unmapped destination is accepted. A transfer may also target the same exact immutable boot-ROM
mapping described above: the complete transfer is preflighted before any destination action, and
each committed destination byte is discarded and recorded without changing any program view.
Program SIMMs remain read-only destinations. The mover has no asynchronous timing or interrupt
controller.
Transfers that exceed its bound, select a reserved mode, request an interrupt, or touch an
unsupported source/destination fail with a precise diagnostic and are never silently discarded.
Every complete byte, aligned word, or aligned longword access inside the A5 window reads the
corresponding lanes of
`0xa5a5a5a5`; writes are discarded without allocating A5 memory. The next address, `0xc0000000`,
remains the separately modeled CPS-3 cache-RAM staging segment. No general cache array or other
on-chip device is modeled. This bounded research behavior is not a product capability or full
SH7604 implementation.

The main-CPU bus retains the three write-only PPU register groups at
`0x040c0000..=0x040c007f`; the exact `0x040c0000..=0x040c0007` no-operation read window returns
zero. It also owns the exact 512 KiB sprite RAM, 256 KiB colour RAM, and 8 MiB character RAM. The
character window at `0x04100000..=0x041fffff` exposes one of eight 1 MiB banks selected by the
low three bits of the character-RAM bank register. The sprite-list control retains only its low
16-bit lanes and snapshots the validated main list, referenced sublists, and global-scroll bytes
on the observed `9` to `8` edge.

Callers may install raw graphics media only through
`Cps3ProgramViews::with_graphics_simm_sources`. Each mapping names an adjacent even/odd SIMM pair
and an explicit source address; incomplete, unequal, overlapping, or missing pairs are rejected,
and unmapped source space never reads as zero-filled media. Character DMA implements command 0
raw copies, command 2 six-bit RLE, command 3 eight-bit RLE, and command 4 table selection from a
terminated command list in character RAM. Command 0 and command 3 mask each destination byte into
8 MiB. Command 2 preserves the reference boundary behavior: a token is processed through the
23-bit mask before the post-token out-of-range test terminates that command. Planning rejects an
unterminated or unsupported list, missing table/source data, more than 16 MiB of declared output,
or more than 16 MiB of graphics reads before committing any character-RAM mutation.

Palette DMA retains four combined 32-bit registers at `0x040c00a0..=0x040c00af`, including exact
byte/word lanes, the MSB length latch, and the LSB trigger. A successful request transactionally
copies at most `0x1ffff` raw graphics words into masked colour-RAM destinations, including the
reference word-pair ordering and per-channel fade transform. Sprite-list, character, and palette
completion bits are observable through `0x040c000c..=0x040c000d`. CPU retirement never advances
them: a host must explicitly supply elapsed board time through `advance_ppu_time`; the bounded
completion intervals are 4 microseconds for the sprite snapshot and one shared 100-microsecond
timer for character and palette DMA. A later character or palette trigger resets that shared
deadline; its single expiry clears both status bits `0x6` and latches the CPS-3 IRQ10 source.
Sprite-list expiry only clears its own busy state. The 4/100-microsecond values are mature-oracle
scheduler checkpoints rather than measured hardware timing; PPU DMA itself does not choose an
SH7604 priority/vector or deliver an interrupt to the CPU.

`Cps3NoCdResearchSession::render_sprite_preview` retains one session-owned 384-by-224 RGBA
diagnostic buffer built from that DMA-latched PPU state and its explicitly exposed current
sprite-RAM tilemap source. It renders bounded opaque sprites and tilemap scanlines, and exposes a
report for skipped alpha, disabled/malformed, unmapped, and work-limited records.
`sprite_preview_rgba` remains a research-only inspection result.

`Cps3NoCdResearchSession::run_frame` advances development steps until a reference VBlank rising
edge, then publishes research outputs together: `rgba_framebuffer` is a research composite
(opaque sprite/tilemap preview plus Score Screen / FG overlay with pen 0 transparent - still not
a complete CPS-3 PPU frame; alpha, zoom, and full char-RAM fidelity remain out of scope), and
`stereo_audio_i16` publishes interleaved research HLE PCM from the independent `research_audio`
mixer. The same session powers local product play and the LINK rollback room.
`run_frame_without_presentation` is the headless resimulation path (no renderer composite; PCM
is still mixed so the audio clock advances), and `save_room_state` writes the `LGCPS3R1`
deterministic room image (no framebuffer, no published PCM, no first-frame diagnostics).

`lgemu-cps3::integration` mirrors the CPS-2 eight product-registration gates and
eight core-evidence assessments (`CPS3_REQUIRED_PRODUCT_GATES`,
`CPS3_CORE_EVIDENCE_ASSESSMENTS`). `LocalProductAllowed` permits local launch;
`cps3_product_status().is_link_launchable()` is true (board-typed rollback room
`langame.netplay.cps3.input-rollback.v1`, state schema `langameos.cps3.room-state.v1`) and the
independent evidence assessments do not claim commercial compatibility. The shared Arcade catalog and exact no-CD
ZIP reader construct the same core used by diagnostic runs. The bridge publishes 384x224 RGBA and
37,286 Hz stereo with fractional samples carried across 60 Hz frames. Video
evidence remains a research composite (see
[alpha and zoom attribution](REFERENCE.md#alpha--zoom-attribution-research)).

`Cps3NoCdResearchSession::save_state` and `load_state` persist the complete current core:
SH-2 execution/interrupt state, RAM and executable-cache views, devices and pending DMA,
program/graphics flash command state and mutable sectors, clocks, renderer, mixer and published
outputs. The versioned `LGCPS3ST` artifact is limited to 96 MiB, SHA-256 checked and bound to the
verified ROM content plus set/manifest identity. Immutable ROM bytes and security configuration
stay with the loaded media. Restore validates a private clone before replacing the live session.
Synthetic regression tests write/read a file, rebuild the core and compare CPU, RGBA and PCM
continuation; these prove state behavior, not commercial compatibility or LINK readiness.


`advance_reference_video_ticks` is independent from PPU DMA time. Its version-locked reference
profile contains `144144 = 546 * 264` ticks per frame and a VBlank rising edge at
`122304 = 546 * 224`; those are profile coordinates, not a hardware clock, CRTC assertion, or
reset-phase claim. Crossing that boundary latches IRQ12 and leaving VBlank does not clear it. The
clock has no event queue: advancing across multiple frames coalesces their edges into the same IRQ12
level latch, so a host must interleave video ticks with CPU/acknowledge work when edge timing
matters.

`run_research_time_slice` is the bounded composition point for those existing caller-owned clocks
and a non-zero SH-2 instruction budget. It applies the supplied PPU microseconds and reference
video ticks at the beginning of a slice, then runs CPU arbitration; a VBlank edge can therefore
wake `SLEEP` in that same slice. CPU retirement never derives either clock, and device work started
by an instruction is intentionally not advanced until a later slice. Invalid reset or zero-budget
requests change neither device clock. This is a research scheduler boundary, not a CPS-3 runtime,
frame scheduler, product launch route, or timing-accuracy claim.

The register-only sound aperture at `0x040e0000..=0x040e02ff` retains sixteen voices with eight
combined 32-bit registers each and the key register at `0x040e0200`. An off-to-on key transition
resets that voice's position and fraction. Mapped but unknown sound offsets return zero or discard
writes with bounded diagnostics. This state has no mixer clock, sample synthesis, stereo output,
or implicit graphics-media fallback.

The research mixer renders each host frame from the device's per-voice cursors and stores the
advanced cursors back (MAME's `cps3_voice::pos/frac` ownership), so a key off/on retrigger inside
one host frame restarts the new sample. Known gaps against MAME's `cps3_sound_device`: register and
key writes take effect at the next host-frame render rather than at their sample time (MAME
updates the stream before each write), so intra-frame register changes and notes keyed on and off
within one frame are quantized or dropped; 37,286 Hz output is not resampled or filtered here.

The two active-low input dwords are caller-controlled and default to the neutral all-high state.
The low cabinet-output byte retains coin lockout state and saturating coin-counter pulses; the
exact developer-DIP read window returns `0xffff`. Score-screen RAM exposes 0x8000 logical bytes
through the physical `0x00ff00ff` byte lanes, while its write-only register lanes retain horizontal
and vertical scroll plus palette-base state. Masked-out score-screen byte lanes read zero and
discard writes; every complete read from the write-only register aperture also returns zero. Four
exact IRQ-acknowledge apertures return zero on reads, retain saturating write counters, and clear
only their matching source latch. An acknowledge cannot assert another source or directly choose a
priority/vector; the board's bounded external-IRL resolver may later deliver another still-asserted
source, and CPU acceptance never clears that latch.

No device or register is selected in `0x040c008c..=0x040c0093`, the continuous source-map gap
`0x05000a20..=0x05000fff`, or `0x05150000..=0x05150003`.
Complete aligned data reads from only those exact ranges return the source map's default zero, and
writes are discarded. Saturating
counters plus one last-read and last-write record bound diagnostics; instruction fetch is not
admitted there, and adjacent space remains unmapped. The graphics-flash aperture, complete rendering,
dirty-tile tracking, video output, sound synthesis, cartridge/SIMM flash programming, SCSI, and
CHD remain unmapped or unimplemented. This state is an execution boundary, not a rendered game or
compatibility result.

The exact `0x05140000..=0x05140003` WD33C93 indirect-controller aperture is a narrower
diagnostic exception, not a controller implementation. Only physical byte lanes `+1` (indirect
address write / auxiliary-status read) and `+3` (selected-register access) create a bounded trace
record; `+0` and `+2` stay unmapped. A selected byte, word, or longword access records the
requested and normalized address, width, direction, and selected write bytes, then fails before
returning a value or retaining controller state. In particular, a big-endian longword
`0x00AA00DD` records `AA` for lane `+1` before `DD` for lane `+3`. This is designed to capture a
caller-supplied real BIOS trace without guessing whether the board sees no target, a drive without
media, or another SCSI condition; it is not SCSI, CD, CHD, ROM boot, or playability support.

The separately bounded EEPROM aperture at `0x05001000..=0x05001203` retains only 128 in-instance
bytes initialized to zero and one 16-bit selected-read latch. Relative to that aperture,
`0x080..=0x0ff` is backing-store writes, `0x100..=0x17f` selects a word and returns zero,
`0x180..=0x1ff` discards writes, and `0x200..=0x203` exposes the latched data/busy value. It is not
a physical serial-EEPROM protocol, host NVRAM persistence, SCSI/CD/CHD support, or a product launch
path.

`run_interval` means a host-scheduled instruction interval only. On an explicit CPS-3 board it
checks the bounded external-IRL resolver before each attempted instruction; accepted entries do
not consume the retirement budget. SLEEP may end the interval early and is reported explicitly;
the method does not claim a hardware timing profile and does not create complete rendered video/audio, an
input product route, a game profile, or product-launch behavior.

## Explicit research media binding

`Cps3ExplicitResearchManifest` is a caller-supplied structural declaration for research media. It
requires an explicit selected-set identity, non-zero board revision, and explicit boot-flash/SIMM
member bindings, but it does not authenticate provenance, register a CPS-3 set, verify a physical
archive, or authorize a product launch. Its successful binding result retains only research media
identity facts and does not expose program views, a CPU board, CHD decoding, or a product route.
Any resolved set with disk/CHD media is rejected before ROM binding; disk media is never ignored or
forwarded into this preinstalled-media-only boundary.
