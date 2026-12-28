# arcade-chd-media

`arcade-chd-media` is LanGame OS's bounded, read-only media boundary for CHD
version 5 files. It provides:

- allocation-safe header preflight before the CHD map is parsed;
- exact parent-chain validation by the SHA-1 identities stored in CHD headers;
- full hunk decompression with CRC verification wherever the CHD map supplies it;
- raw-data SHA-1 and physical-file SHA-256 verification; and
- cancellable verification with Windows read handles that deny write and delete
  sharing for the complete operation.

`VerifiedChd` keeps those verified child/parent handles alive for bounded hunk
and logical-offset reads, avoiding a verify-then-reopen race at the core boundary.

This crate does not contain an emulator, compatibility database, machine
definition database, ROM database, launcher, or executable adapter. It does not
invoke, package, or depend on MAME or `chdman`. CHD decoding uses the pure Rust
[`chd`](https://crates.io/crates/chd) crate, pinned to version 0.3.4 under its
BSD-3-Clause license.

Parent paths passed to `verify_chd_v5` are ordered from the immediate parent to
the root ancestor. A complete chain is mandatory when the child header declares
a parent. The crate never searches directories or guesses parent media.

Lunet does not expose CHD import on Android. Run the library tests with

~~~powershell
powershell -File scripts/lunet-cargo.ps1 test --locked -p arcade-chd-media --lib
~~~
