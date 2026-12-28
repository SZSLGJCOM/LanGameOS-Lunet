# lgemu-neogeo

`lgemu-neogeo` is LanGame's research-only Neo Geo MVS media and generic-board foundation. It
accepts explicit, separate `ArcadeSetManifest` instances for one caller-selected cartridge and one
caller-selected system firmware image. It does not inspect ZIP names, infer P/S/M/V/C or BIOS
roles, scan a ROM folder, or use a generic driver/hash database.

The v1 cartridge contract owns six raw cartridge regions:

- required: `main_program`, `fixed_layer`, `audio_program`, `adpcm_a`, and `sprites`;
- optional: `adpcm_b`.

The MVS system firmware is an independent contract with exactly three images: a word-swapped main
BIOS, direct audio BIOS, and direct fixed-layer system image. It is never folded into a cartridge
manifest. A profile must declare every source role and every output byte. The cartridge assembler
rejects unknown or unassigned roles, CHD dependencies, output gaps, overlaps, copies from later
regions, reads of an uninitialized self-copy source, and failed or cancelled assembly. Its only
transformations are direct copies, 16-bit byte swaps, 1/2-byte units interleaved at 2/4-byte
strides, ordered same/earlier-region direct copies, and explicit constant fills. These cover the
MVS physical cartridge arrangements without creating a general ROM loader.

An immutable executable-media binding shares caller-provided cartridge and firmware regions between
generic MC68000 and Z80 bus adapters without copying them. It covers the MVS BIOS/vector selector,
mirrored main-BIOS window, generic program banks, work RAM, Q6-gated volatile save RAM, a one-way
main-to-audio command latch plus one Z80-to-main response byte, Z80 fixed firmware/cartridge
selection, its 2 KiB RAM, and the YM2610 address/data write aperture. Synthetic tests validate
reset, source switching, command acknowledgement, response publication, retained NMI-gate state,
edge-triggered Z80 NMI entry at explicit audio-step boundaries, and bounded YM address/data
transactions. YM2610 status/data reads, timers, IRQ delivery and synthesis now run from Z80 clocks.
M1 transforms, complete board timing, state persistence and real-game qualification remain unavailable. The video
foundation decodes one raw 16x16 sprite or 8x8 fixed-layer tile at a time, retains the bounded
raw 16-bit VRAM register state plus Q7-selected dual-bank palette words, and can sample a standard
non-banked 40x32 fixed-layer logical scanline. That sampler follows Q5 for system-versus-cartridge
fixed bytes and yields transparent-or-raw-palette-word pixels only; it does not create RGB pixels,
compose sprites, or advance video timing. A separate bounded sampler returns all 96 raw sprite-list
control slots for a caller-supplied 9-bit scanline, including list parity, chain propagation, X/Y,
row, zoom, and horizontal-suppression control state. It does not address C-ROM, expand zoom, decode
sprite pixels, compose layers, or own a display counter. A separate 32-pair sprite attribute lookup
can report a non-animated tile code, palette group, flip flags, and requested auto-animation width
for a caller-selected tile position; it still does not decide scanline-to-tile mapping. A separate
pure palette decoder converts the fixed-layer sampled raw word to resistor-calibrated RGB8 and the
execution probe can sample the same logical line in RGB8, using Q0's screen-shadow state captured
with Q5/Q7. The execution probe now publishes a 320x224 RGBA framebuffer composed from backdrop,
sprites, and the fixed layer. `sprite_renderer` walks the bounded LSPC active list, applies tile
attributes, horizontal/vertical zoom and animation, and feeds the scanline compositor. A supplied
`000-lo.lo` supplies the hardware vertical-zoom table; without it, the explicit proportional
table remains an approximation. `lspc` and the frame scheduler advance scanlines, vblank, display
counter interrupts, and CPU instruction debt. These execution paths do not establish complete
commercial-game graphics or timing accuracy.
Fixed-layer banking profiles remain explicitly rejected.
The YM2610 HLE consumes the existing ADPCM A/B cartridge regions (B aliases A when absent).
It generates four-channel, four-operator FM with eight algorithms, feedback, stereo and ADSR,
three SSG tones plus noise/envelope, six ADPCM-A voices, and one Delta-T voice. Register writes
control key gates, frequency, volume, sample bounds, panning and end flags. The chip advances at
8 MHz from the 4 MHz Z80, publishes 44,100 Hz interleaved stereo, and drives the Z80 maskable IRQ
from timer status. Pending output is bounded to 4,096 stereo frames; callers drain every frame.
The FM generator models LFO modulation, channel-3 frequency selection, detune
and SSG-EG. Its accuracy can vary. See [NOTICE-ymfm.txt](NOTICE-ymfm.txt) for
the ADPCM, SSG and FM credits and license.

A caller-driven execution probe can apply the selected main-CPU reset vectors and invoke one
self-authored MC68000 or Z80 core step at a time. Its frame helper uses 202,752 main-CPU clocks
and 67,584 audio-CPU clocks per frame (6 MHz / 384 / 264 cadence), carrying Z80 instruction overrun
forward. The CPUs still run in whole-frame slices; this is not scanline-accurate board scheduling.

The shared board wiring also accepts caller-supplied raw 16-bit Player One, Player Two, Test, and
System words, plus the low eight raw input bits of Audio/Coin. The Z80 owns Audio/Coin's high byte
through a separate response latch. These remain intentionally unlabelled electrical snapshots:
button meanings, controller multiplexing, cabinet I/O, and host input binding are not part of this
crate.

The Arcade facade binds player direction/action/coin/start input to these electrical ports and
forwards the real PCM/RGBA output. This does not establish CMC/SMA/PCM protection handling,
complete graphics/timing, LINK rollback, or game compatibility.

`NeoGeoMvsExecutionProbe::save_state/load_state` persists a versioned, 8 MiB bounded machine
artifact through the shared codec: both CPUs, work/save/audio RAM, system and sound latches,
input, video registers/VRAM/palette, YM2610 FM/SSG/ADPCM and timer/sample phases, queued PCM
and published RGBA. Cartridge and firmware identities include each actual region digest; media
bytes remain external. Collection lengths and device indices/phases are validated before a
detached candidate replaces the live machine. Invalid, truncated or foreign-media state leaves
the running instance unchanged. Synthetic tests exercise temporary-file write/read into a fresh
instance, subsequent CPU/PCM equality, different ROM/firmware rejection and mixed FM/SSG/ADPCM
continuation. This proves engineering persistence, not commercial-ROM compatibility or greater
YM2610 accuracy than the HLE limits described above.

## Verification

```powershell
powershell -File scripts/lunet-cargo.ps1 test --locked -p lgemu-neogeo --lib
```

The checked-in suite is synthetic. It does not read local ROM archives or retain media bytes,
member names, hashes, screenshots, audio captures, or external-emulator output vectors.

The narrow external source boundary is recorded in [`REFERENCE.md`](REFERENCE.md) and
[`contracts/arcade-bsd3-source-attribution-v1.json`](../../contracts/arcade-bsd3-source-attribution-v1.json).
