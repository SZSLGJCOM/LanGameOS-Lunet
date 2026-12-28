# Lunet patch series for PanVK-kbase

The [series](series) targets [panvk-kbase-android](https://github.com/zenithblue-oss/panvk-kbase-android)
`cf70e02b918e1864cbcd746a7fefa57b96c673ce` and Mesa `5a07217f034b3e50d8c7c7794f97a2df1742613b`.
Apply the two `zb` changes to the upstream patch set before running the `g615-v11-csf` profile
(228 patches). Then apply the five `mesa` fixes below and the 13 Host Export patches in order.
A diff passed separately to the build script must not also appear in `series`.

Host Export adds the frame protocol, WSI integration, AFBC import and buffer negotiation.
`0010` selects a format from the host's `caps.fourccs`. `0011` handles `finish_create` and
software X11 fence waits. `0012` bounds the image count and allows retry after an unsupported
surface. `0013` distinguishes single-plane, non-AFBC imports and reports direct presents.
The [Turnip build](../../lunet-turnip/README.md) shares 11 of these changes. Host Export
`0004` and `0005` are specific to Panfrost and PanVK.

[Offline verification](../tests/verify_hostexport_series.py) checks the order and applies
the 18 Mesa patches to a copy of the affected files. The ARM64 glibc build has also passed
loader negotiation with the component and guest libraries in both search orders. Device
validation and review of redistribution rights remain open. The Android ICD is pinned separately.

| # | File | Tree | sha256 | Source / license |
|---|---|---|---|---|
| 0001 | `0001-integ14b-panvk-006.diff` | zb | `2ce2ad23da8a96b897579c70637cd29659498b0af6ed5e2de575b6b28643d815` | Lunet change to upstream patch `kbase-common/006` (dma-buf WSI default, `.extra_xwayland_image`). Same license as the patched file (MIT, Mesa). |
| 0002 | `0002-zb0134-csf-wait-deferred-sync.diff` | mesa | `4a6bb21c3b609aad9248aae0f5e6e26c90ded36ebb91601a62b0d556f4afa8bd` | Upstream panvk-kbase-android `jm-v7-wip` patch 0134, commit `7096502` (author abhay-byte), unmodified. Fixes the VT/FRAG cross-subqueue deadlock (CSF fatal 0x72 / queue timeout). MIT (Mesa `src/panfrost/vulkan`). |
| 0003 | `0003-refresh-016-wsi-hunk-headers.diff` | zb | `22732db6178afe16485c8db8d98784951adde7780ad9774f132327cb03a8cc74` | Lunet hunk-coordinate refresh of upstream `wsi/016-android-surface-swapchain.patch` after 0001: only `panvk_wsi.c` hunk #2 `@@ -106,6 +551,10` -> `@@ -107,6 +552,10`. No semantic change to 016. Keeps `apply-patches.sh` strict zero-offset/fuzz. |
| 0004 | `0004-cmd-pool-five-initialized-pools.diff` | mesa | `5168f777471f776df0d0586b6af78ef9572add4a20b0fdcc82e739f20719b295` | After g615-v11-csf, cmd pool has five initialized BO lists; 226 indexed a phantom gs_bo_pool. Sets PANVK_CMD_POOL_BO_POOLS and autotrim arrays to 5 and maps tls/tls_big. The sixth list is invalid. |
| 0005 | `0005-csf-provoking-vertex-fn-addr-64bit.diff` | mesa | `fee8827fc66f4ab303bf0ec68d2845abd85a21f9278ac7edda02f077acedf7c1` | Lunet fix: v10+ fragment CS `cs_maybe` CALL to `fn_set_fbds_provoking_vertex` computed the fns_bo GPU VA into `uint32_t` (0x5e_fffee000 -> 0xfffee000); once patched (GL/zink last-vertex) the CS faults (CSF 0x7c0002c1, exception 0xC1) -> DEVICE_LOST. `uint64_t`. MIT (Mesa). |
| 0006 | `0006-csf-desc-ringbuf-ptr-64bit.diff` | mesa | `9f8c57bc88787de4020ae4e6eeb001e437e31b19b45ce732deb2fd07bdb151db` | Lunet candidate: `cs_render_desc_ringbuf_move_ptr` advanced the 64-bit ring GPU VA with `cs_add_imm32` on `ptr_lo` only; a ring sitting across a 4GiB boundary drops the carry. `cs_add_imm64`. MIT (Mesa). Built for the guest. Device error 0xC0 was not reproduced with APK 5f37b074 (2026-11-10). Device validation is pending. |
| 0007 | `0007-kbase-ring-wait-deferred-sync.diff` | mesa | `70a960b94ccf9cc2e900e4e149d976a1ea88d33cba3884f363a1571b08a4f720` | Lunet candidate: 0002 waits `DEFERRED_SYNC` before command-stream `SYNC_WAIT`s, but the kbase ring wrapper's cross-subqueue `cs_sync64_wait` was missed (previous entry signals seqno with deferred `SYNC_ADD64`; each subqueue is its own CSG). `cs_wait_slot(DEFERRED_SYNC)` before those waits. MIT (Mesa). Built for the guest. Device error 0xC0 was not reproduced with APK 5f37b074 (2026-11-10). Device validation is pending. |
