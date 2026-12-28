//! Transient, host-only cache of decoded SH-2 instruction words keyed by fetch PC.
//!
//! The cache never changes architectural behavior: an entry is used only when the bus reports
//! that the fetch address is cacheable (side-effect-free and covered by its code epoch) and the
//! bus's current code epoch equals the epoch recorded when the entry was filled. Any write that
//! can change a cacheable instruction byte (CPU or DMA writes, flash command sequences, state
//! restore, cache-control changes) must advance the bus epoch, which invalidates every entry.
//!
//! Entries are grouped into basic blocks: a block starts at a branch target or after a control
//! transfer and is extended lazily as execution falls through; the table is direct-mapped by
//! PC so a block is simply the run of consecutive valid entries. Blocks are never prefetched,
//! so no fetch ever happens earlier or more often than the uncached interpreter would issue it.
//!
//! The cache is not part of saved state, and clones start empty.

const ENTRY_COUNT_LOG2: u32 = 15;
const ENTRY_COUNT: usize = 1 << ENTRY_COUNT_LOG2;
const ENTRY_MASK: usize = ENTRY_COUNT - 1;

#[derive(Clone, Copy, Default)]
struct Entry {
    /// `pc | 1` when valid (instruction PCs are even), `0` when empty.
    tag: u32,
    opcode: u16,
    // No per-entry epoch: every entry belongs to `Sh2BlockCache::last_epoch`, because an epoch
    // change drops all entries and inserts only follow a lookup at the same epoch. Keeping the
    // entry at 8 bytes halves the table's cache footprint (256 KiB instead of 512 KiB).
}

/// Statistics for A/B diagnosis; never affect execution.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Sh2BlockCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub uncacheable: u64,
    pub epoch_invalidations: u64,
    /// Basic blocks run by a block-level executor (see `Sh2BlockCache::note_block`).
    pub blocks: u64,
}

/// Host-side decoded-instruction cache for [`crate::Sh2Cpu::step_with_block_cache`].
pub struct Sh2BlockCache {
    enabled: bool,
    entries: Vec<Entry>,
    last_epoch: u64,
    stats: Sh2BlockCacheStats,
}

impl Default for Sh2BlockCache {
    fn default() -> Self {
        Self::new(true)
    }
}

impl Clone for Sh2BlockCache {
    /// Clones start empty: entries are tied to the epoch counter of the original bus.
    fn clone(&self) -> Self {
        Self::new(self.enabled)
    }
}

impl core::fmt::Debug for Sh2BlockCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Sh2BlockCache")
            .field("enabled", &self.enabled)
            .field("stats", &self.stats)
            .finish()
    }
}

impl Sh2BlockCache {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            entries: Vec::new(),
            last_epoch: 0,
            stats: Sh2BlockCacheStats::default(),
        }
    }

    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Runtime A/B switch. Disabling also drops every entry.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.clear();
    }

    /// Drops every entry (for example after a host state restore).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub const fn stats(&self) -> Sh2BlockCacheStats {
        self.stats
    }

    #[inline]
    pub(crate) fn lookup(&mut self, pc: u32, epoch: u64) -> Option<u16> {
        if epoch != self.last_epoch {
            self.last_epoch = epoch;
            self.stats.epoch_invalidations = self.stats.epoch_invalidations.wrapping_add(1);
            self.entries.clear();
            return None;
        }
        let entry = self.entries.get(((pc >> 1) as usize) & ENTRY_MASK)?;
        if entry.tag == (pc | 1) {
            self.stats.hits = self.stats.hits.wrapping_add(1);
            Some(entry.opcode)
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn insert(&mut self, pc: u32, epoch: u64, opcode: u16) {
        debug_assert_eq!(epoch, self.last_epoch, "insert must follow a lookup at the same epoch");
        let _ = epoch;
        self.stats.misses = self.stats.misses.wrapping_add(1);
        if self.entries.is_empty() {
            self.entries.resize(ENTRY_COUNT, Entry::default());
        }
        self.entries[((pc >> 1) as usize) & ENTRY_MASK] = Entry {
            tag: pc | 1,
            opcode,
        };
    }

    /// Counts one basic block run by a block-level executor (statistics only).
    #[inline]
    pub fn note_block(&mut self) {
        self.stats.blocks = self.stats.blocks.wrapping_add(1);
    }

    #[inline]
    pub(crate) fn note_uncacheable(&mut self) {
        self.stats.uncacheable = self.stats.uncacheable.wrapping_add(1);
    }
}

/// Bus wrapper that serves the first instruction-word fetch of one step (at `pc`) from the
/// cache and forwards every other access unchanged.
pub(crate) struct CachedFetchBus<'a, B: crate::Sh2Bus> {
    bus: &'a mut B,
    cache: &'a mut Sh2BlockCache,
    pc: u32,
    pending: bool,
    /// Code epoch the caller already read for this step (see
    /// [`crate::Sh2Cpu::step_with_block_cache_in_block`]); `None` reads it from the bus.
    known_epoch: Option<Option<u64>>,
}

impl<'a, B: crate::Sh2Bus> CachedFetchBus<'a, B> {
    #[inline(always)]
    pub(crate) fn new(bus: &'a mut B, cache: &'a mut Sh2BlockCache, pc: u32) -> Self {
        let pending = cache.is_enabled();
        Self {
            bus,
            cache,
            pc,
            pending,
            known_epoch: None,
        }
    }

    /// Like [`Self::new`], with the bus's current code epoch supplied by the caller.
    #[inline(always)]
    pub(crate) fn with_epoch(
        bus: &'a mut B,
        cache: &'a mut Sh2BlockCache,
        pc: u32,
        epoch: Option<u64>,
    ) -> Self {
        debug_assert_eq!(epoch, bus.code_cache_epoch());
        let mut this = Self::new(bus, cache, pc);
        this.known_epoch = Some(epoch);
        this
    }
}

impl<B: crate::Sh2Bus> crate::Sh2Bus for CachedFetchBus<'_, B> {
    type Error = B::Error;

    #[inline(always)]
    fn fetch_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.pending = false;
        self.bus.fetch_u8(address)
    }

    #[inline(always)]
    fn fetch_u16(
        &mut self,
        address: u32,
        endianness: crate::Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        if !core::mem::take(&mut self.pending) || address != self.pc {
            return self.bus.fetch_u16(address, endianness);
        }
        let epoch = match self.known_epoch {
            Some(epoch) => epoch,
            None => self.bus.code_cache_epoch(),
        };
        let Some(epoch) = epoch else {
            self.cache.note_uncacheable();
            return self.bus.fetch_u16(address, endianness);
        };
        if let Some(opcode) = self.cache.lookup(address, epoch) {
            return Ok(Some(opcode));
        }
        let fetched = self.bus.fetch_u16(address, endianness)?;
        match fetched {
            Some(opcode)
                if self.bus.code_cacheable(address)
                    && self.bus.code_cache_epoch() == Some(epoch) =>
            {
                self.cache.insert(address, epoch, opcode);
            }
            _ => self.cache.note_uncacheable(),
        }
        Ok(fetched)
    }

    #[inline(always)]
    fn read_u16(&mut self, a: u32, e: crate::Sh2Endianness) -> Result<Option<u16>, Self::Error> {
        self.bus.read_u16(a, e)
    }

    #[inline(always)]
    fn read_u32(&mut self, a: u32, e: crate::Sh2Endianness) -> Result<Option<u32>, Self::Error> {
        self.bus.read_u32(a, e)
    }

    #[inline(always)]
    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.bus.read_u8(address)
    }

    #[inline(always)]
    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.bus.locked_test_and_set_u8(address)
    }

    #[inline(always)]
    fn write_u16(&mut self, a: u32, v: u16, e: crate::Sh2Endianness) -> Result<bool, Self::Error> {
        self.bus.write_u16(a, v, e)
    }

    #[inline(always)]
    fn write_u32(&mut self, a: u32, v: u32, e: crate::Sh2Endianness) -> Result<bool, Self::Error> {
        self.bus.write_u32(a, v, e)
    }

    #[inline(always)]
    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error> {
        self.bus.write_u8(address, value)
    }

    #[inline(always)]
    fn code_cache_epoch(&self) -> Option<u64> {
        self.bus.code_cache_epoch()
    }

    #[inline(always)]
    fn code_cacheable(&self, address: u32) -> bool {
        self.bus.code_cacheable(address)
    }
}
