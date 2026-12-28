# Neo Geo MVS research reference ledger

## YM2610 execution reference

The YM2610 ADPCM, SSG and register references come from BSD-3-Clause
ymfm in [ares at `b80f67d38312648d197762121c3a27b02c0887db`](https://github.com/ares-emulator/ares/tree/b80f67d38312648d197762121c3a27b02c0887db/thirdparty/ymfm).
The following SHA-256 values identify CRLF checkouts of those files.

| Source | SHA-256 |
| --- | --- |
| `thirdparty/ymfm/src/ymfm_adpcm.cpp` | `7c6c0676f9be459bd2cbbfa54f89127631e6778fedd25ff08260096bd9243871` |
| `thirdparty/ymfm/src/ymfm_ssg.cpp` | `3924105a3b48fed94e420843c3d477aeb0ad274e2219fb44904e028c95153651` |
| `thirdparty/ymfm/src/ymfm_opn.cpp` | `431266fee9c2a407c36cc3d53fdafe143d931847ec23e6317bd9c4e402ae7c95` |

FM envelope, SSG-EG, LFO, phase and operator logic in `src/ym2610/fm.rs`
and its submodules is adapted from Aaron Giles' ymfm work. The pinned MAME edition
of `ymfm_fm.ipp`, `ymfm_opn.cpp` and `ymfm_opn.h` is recorded under
`bsd3_ym2610_ym3438_fm`. See [NOTICE-ymfm.txt](NOTICE-ymfm.txt) for the
license. These references do not guarantee bit-exact sound.

## Cartridge and board sources

The layouts in `src/generated_layouts.rs` are adapted from `neogeo.cpp`.
The tables in `src/cmc.rs` and `src/sma.rs` are generated from `prot_cmc.cpp`
and `prot_sma.cpp` respectively. See `bsd3_snk_neogeo_cartridge_layouts`,
`bsd3_snk_neogeo_cmc_tables` and `bsd3_snk_neogeo_sma_tables` in the ledger,
and the [copyright notices](../../apps/lunet/licenses/arcade-notices.txt).
The following notes record the original board research scope.

The MVS cartridge and board-boundary facts are recorded by the file-scoped
BSD-3-Clause record `bsd3_snk_neogeo_mvs_reference` in
[`contracts/arcade-bsd3-source-attribution-v1.json`](../../contracts/arcade-bsd3-source-attribution-v1.json).
That record pins `mame/src/mame/snk/neogeo.cpp` at MAME commit
`dbc26ce206b0fbb866abced2d383c1076916f756` with CRLF checkout SHA-256
`9000f871d40bc4ae96789ad372db0068cf16784bfae9f606605c8914a5e14997`.

The original board record covers MVS cartridge-region categories and the finite physical
load shapes represented by this crate: direct bytes, 16-bit word swaps, 1/2-byte units at 2/4-byte
strides, explicit source offsets, direct region copies, and explicit fills. The record also allows a
separate caller-owned system-firmware contract for word-swapped main BIOS, direct audio BIOS and
direct fixed-layer system bytes. The generic MC68000 boundary includes the fixed/banked program,
mirrored 64 KiB work RAM, mirrored main-BIOS window, BIOS/cartridge vector selector, generic
low-three-bit bank selector, and the named system-control latch levels. The resulting immutable
board-media binding shares regions with the generic CPU buses; it is not a launch or compatibility
admission.

The following attribution records describe the original foundation's individual
reference boundaries, not the current executable feature inventory. Current
YM2610 behavior and additional ymfm attribution are described above; README.md
records the current host/runtime scope.

The same `neogeo.cpp` record covers the generic Z80 audio-program windows, 2 KiB RAM,
bank-selector reads, the shared audio BIOS/cartridge selector, the one-way main-to-audio command
latch, and Q6-gated volatile save RAM. The MVS Z80 bus can observe and acknowledge that command
and retains its NMI-gate level. `bsd3_snk_neogeo_audio_nmi_reference` records only the command
pending plus gate conjunction: the caller-driven probe notices a rising line at audio-step
boundaries and queues one Z80 NMI. It has no M1 transform, maskable interrupt, NMI timing or clock
model. `bsd3_snk_neogeo_sprite_decode_reference`
records the narrow raw sprite/fixed-tile bitplane rules in `neogeo_spr.cpp`.
`bsd3_snk_neogeo_sprite_control_reference` separately records only the 96-slot even/odd raw list
selection, low-nine-bit control index, control-word fields, bounded chain propagation, raw
scanline predicate, and horizontal suppression gap. The resulting sampler preserves controls only:
it deliberately omits C-ROM addressing, zoom expansion, pixel decode, palette, timing and frame
composition.
`bsd3_snk_neogeo_sprite_tile_attribute_reference` separately records the 32 raw code/attribute
pairs for each bounded sprite control entry, including the 20-bit non-animated code construction,
palette byte, flip flags, and auto-animation substitution-width request. Its lookup requires a
caller-owned tile index and deliberately omits the zoom-table mapping, counter, C-ROM access,
pixels, composition, timing, and frame output.
`bsd3_snk_neogeo_fixed_layer_reference` records a separate, narrower standard fixed-layer scanline
boundary across `neogeo.cpp` and `neogeo_spr.cpp`: Q5 chooses system or cartridge fixed bytes; the
40x32 standard tile map is read from bounded VRAM; nonzero pens resolve only to Q7-selected raw
palette words. The sampler rejects nonstandard source sizes instead of guessing a banking profile,
and the raw-scanline path does not compose sprites or advance a video clock.
`bsd3_snk_neogeo_video_register_reference` separately records the 16-bit main-CPU video-register
aperture, raw VRAM address/data/modulo transactions and bounded 0x8800-word volatile storage. It
also permits only Q7-selected dual-bank raw palette words. It does not admit video control,
counters, IRQ, auto-animation, composition or rendering.
`bsd3_snk_neogeo_palette_color_reference` records the independent raw palette-word bit placement,
five-resistor color ladder, dark selector, and Q0 screen-shadow ladder selection. The resulting
pure RGB8 conversion is applied to a fixed-layer line only while preserving the same Q0/Q5/Q7 latch
snapshot. It does not create a background, sprite composition, framebuffer, or video clock.
The MVS `neogeo.cpp` record also permits only raw 16-bit Player One, Player Two, Test, Audio/Coin,
and System input snapshots at the stated main-CPU apertures; this crate assigns no input-bit or
controller meaning.
`bsd3_snk_neogeo_sound_response_reference` narrows the Audio/Coin aperture: its low byte remains
caller-supplied raw input while the Z80 result latch owns the high byte. The latch is one byte with
no acknowledgement, delivery, timing, input semantics, or product behavior.
`bsd3_snk_neogeo_ym2610_port_reference` records the MVS low-byte `0x04..=0x07` YM2610 port window
and the independent address/data page routing. The original transaction helper
retained only the selected address and latest accepted write. The current Z80 bus
also delegates reads, register effects, busy/status, timers and IRQ to `ym2610`.
`bsd3_ym2610_sample_address_reference` records the independent 24-bit ADPCM A/B
byte spaces and the absent-B fallback to A. ADPCM, SSG and FM incorporate the ymfm work credited above.

The original foundation used those facts to define typed contracts and synthetic
tests. The current implementation adds explicit media profiles, cabinet input,
fixed-layer video, clocked Z80 execution and YM2610 HLE output. It still does not
establish complete sprite/protection compatibility or full-game playability.

This media foundation does not establish that a selected set is valid, bootable, playable, or
product-admissible. `lgemu-arcade-contract` is the authoritative board catalog;
MVS now has an `ArcadeBoardId` and a restricted local execution adapter. That
registration does not grant LINK rollback, persistent state, or game qualification.
