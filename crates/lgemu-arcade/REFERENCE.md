# Arcade reference ledger

`lgemu-arcade` is the LanGame Arcade platform facade. This ledger separates
observations of external programs from the sources used by individual board
and device implementations. Each board retains its own media contract.

## Primary oracle

The MAME identity, license, observation scope and execution prohibition are
owned by [`contracts/arcade-oracle-registry-v1.json`](../../contracts/arcade-oracle-registry-v1.json).
This facade may use only the registered public user documentation and external
black-box observation scope; it never loads the oracle or its media.

This record is provenance, not a dependency, a compatibility claim or a right
to redistribute ROMs, firmware, keys, artwork, metadata or trademarks.

## Permitted observations

Only the following can inform independent LanGame design work:

- public documentation describing content auditing, missing dependency reports
  and launch failure behavior;
- black-box, legally supplied local media observations of input, state,
  audio/video lifecycle and timing outcomes;
- public hardware documentation and independently authored LanGame tests.

## File-level sources

The [BSD-3-Clause ledger](../../contracts/arcade-bsd3-source-attribution-v1.json)
identifies the MAME files used for specific board layouts, hardware behavior,
tables and ports. It also records the ymfm sources used in the audio cores.
The [redistribution notices](../../apps/lunet/licenses/arcade-notices.txt)
credit those files, the ares processor work and the Rust dependencies.
The [Neo Geo reference](../lgemu-neogeo/REFERENCE.md) identifies the separate
ymfm revision distributed with ares.

Numeric test comparisons include interrupt timing in `lgemu-m68k`, frame
digests in `lgemu-system16` and ymfm measurements in `lgemu-ym2151`.
Individual comparisons do not establish compatibility with the entire
MAME program. Keep external binaries, bulk exports, gameplay captures,
game ROMs, BIOS images, keys, firmware and artwork out of the distribution.

## Independent design constraints

Public observable behavior motivates these LanGame constraints without making
MAME an implementation dependency:

1. content identity, board capability, dependency status and launch readiness
   are separate states;
2. importing and launching must share one strict media parser;
3. cabinet inputs, video and audio capabilities are declared per board rather
   than inferred from a generic Arcade label;
4. save/replay/network capability remains disabled until it passes a board- and
   media-bound evidence gate;
5. a game's network support must be verified in Lunet's own LAN sessions.

## Lunet scope

See [the local runtime and media guide](README.md) for the boards in this fork.
The research records above document provenance. They do not authorize publishing
the source, packaging game data or enabling a network mode.
