# arcade-set-media

`arcade-set-media` implements the storage semantics needed by LanGame's closed Arcade cores for
MAME-compatible ROM collections. It is not an emulator, a compatibility database, or a wrapper
around MAME.

The resolver accepts a board-owned `ArcadeSetManifest` and resolves explicitly declared ROMs from
selected, parent, BIOS, and device ZIP archives. Logical set identity is separate from the physical
ZIP filename, so a clone can resolve from its own ZIP, a parent ZIP, or a complete non-merged ZIP
without changing the verified content identity.

CHD v5 requirements use stable board disk roles and combined SHA-1 identities. The resolver accepts
CHD-only sets without placeholder ZIP files, validates an explicitly ordered parent chain, performs
full hunk/CRC/raw SHA-1 verification through `arcade-chd-media`, and returns a `VerifiedChd` that
keeps the complete chain pinned for bounded logical reads.

Every path is derived from a validated portable set or disk identifier. Archive count, entry count,
compressed size, expanded size, member size, and total selected bytes are bounded. Required members
are verified with SHA-256 before any bytes reach a board core. The resulting set identity is derived
from the selected set, board, verified ROM roles and CHD roles; merged and split storage therefore
produce the same multiplayer/content identity when their logical media is identical.

When a caller already knows the intended board and selected set, it can use
`ArcadeSetBinding` with `resolve_set_for_binding` (or its controlled CHD
variant). The manifest must match both identities before this crate opens the
media root. This remains a board-owned manifest boundary, not collection
discovery, import admission, runtime construction, or a compatibility claim.

ArcadeRegionAssemblyPlan is a separate, opt-in direct-copy executor for a
board-owned profile after the set has been resolved. Every source is a verified
ROM role; every destination region must be fully covered exactly once. The
executor rejects gaps, overlaps, unbounded output, and cancellation, and has
no implicit byte swapping, interleave, decryption, fill, BIOS discovery, or
runtime behavior. It does not make a set executable or product-eligible.
