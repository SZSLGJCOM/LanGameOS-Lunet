//! SH-2 block-cache invalidation: self-modifying code, external (DMA) writes, A/B switch.

use super::TestBusError;
use crate::{Sh2Bus, Sh2BlockCache, Sh2Cpu, Sh2Endianness};

/// Flat RAM whose every write (CPU or external) advances the code epoch, as a real bus must.
struct CachingBus {
    bytes: [u8; 64],
    epoch: u64,
    instruction_fetches: u32,
    bump_epoch_on_write: bool,
}

impl CachingBus {
    fn new(words: &[u16]) -> Self {
        let mut bytes = [0; 64];
        for (index, word) in words.iter().enumerate() {
            bytes[index * 2..index * 2 + 2].copy_from_slice(&word.to_be_bytes());
        }
        Self { bytes, epoch: 0, instruction_fetches: 0, bump_epoch_on_write: true }
    }

    /// Models a DMAC / other bus master writing an instruction word.
    fn external_write_u16(&mut self, address: usize, value: u16) {
        self.bytes[address..address + 2].copy_from_slice(&value.to_be_bytes());
        self.epoch += 1;
    }
}

impl Sh2Bus for CachingBus {
    type Error = TestBusError;

    fn fetch_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.instruction_fetches += 1;
        self.read_u8(address)
    }

    /// Cacheable fetches must be answered as one word transaction (see `Sh2Bus::code_cacheable`).
    /// Counted as the two byte fetches it replaces.
    fn fetch_u16(
        &mut self,
        address: u32,
        endianness: Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        self.instruction_fetches += 2;
        let hi = self.read_u8(address)?;
        let lo = self.read_u8(address + 1)?;
        Ok(Some(match endianness {
            Sh2Endianness::Big => u16::from_be_bytes([hi, lo]),
            Sh2Endianness::Little => u16::from_le_bytes([hi, lo]),
        }))
    }

    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.bytes.get(address as usize).copied().ok_or(TestBusError { address })
    }

    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        let previous = self.read_u8(address)?;
        self.write_u8(address, previous | 0x80)?;
        Ok(previous)
    }

    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error> {
        *self.bytes.get_mut(address as usize).ok_or(TestBusError { address })? = value;
        if self.bump_epoch_on_write {
            self.epoch += 1;
        }
        Ok(())
    }

    fn code_cache_epoch(&self) -> Option<u64> {
        Some(self.epoch)
    }

    fn code_cacheable(&self, address: u32) -> bool {
        address < 64
    }
}

const MOV_5_R0: u16 = 0xe005;
const MOV_7_R0: u16 = 0xe007;
const MOV_9_R0: u16 = 0xe009;
/// MOV.W R1,@R2
const MOV_W_R1_AT_R2: u16 = 0x2211;

#[test]
fn repeated_fetch_hits_the_cache_without_touching_the_bus() {
    let mut bus = CachingBus::new(&[MOV_5_R0]);
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    let mut cache = Sh2BlockCache::new(true);
    cpu.reset(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    let fetches = bus.instruction_fetches;
    cpu.set_pc(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    assert_eq!(bus.instruction_fetches, fetches, "second fetch must be a cache hit");
    assert_eq!(cache.stats().hits, 1);
    assert_eq!(cpu.registers()[0], 5);
}

#[test]
fn self_modifying_code_invalidates_the_cached_instruction() {
    let mut bus = CachingBus::new(&[MOV_5_R0, MOV_W_R1_AT_R2]);
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    let mut cache = Sh2BlockCache::new(true);
    cpu.reset(0).unwrap();
    cpu.set_register(1, u32::from(MOV_7_R0)).unwrap();
    cpu.set_register(2, 0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap(); // r0 = 5, cached
    assert_eq!(cpu.registers()[0], 5);
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap(); // overwrite word 0 with MOV #7
    cpu.set_pc(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    assert_eq!(cpu.registers()[0], 7, "stale cached MOV #5 must not execute");
    assert!(cache.stats().epoch_invalidations >= 1);
}

#[test]
fn external_dma_write_into_code_invalidates_the_cached_instruction() {
    let mut bus = CachingBus::new(&[MOV_5_R0]);
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    let mut cache = Sh2BlockCache::new(true);
    cpu.reset(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    bus.external_write_u16(0, MOV_9_R0);
    cpu.set_pc(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    assert_eq!(cpu.registers()[0], 9);
}

#[test]
fn a_bus_that_fails_to_advance_its_epoch_would_observe_stale_code() {
    // Negative control proving the epoch is the only invalidation mechanism (and thus that
    // the positive tests above really exercise the cache).
    let mut bus = CachingBus::new(&[MOV_5_R0]);
    bus.bump_epoch_on_write = false;
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    let mut cache = Sh2BlockCache::new(true);
    cpu.reset(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    bus.write_u8(1, 0x09).unwrap();
    cpu.set_pc(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    assert_eq!(cpu.registers()[0], 5);
}

#[test]
fn disabled_cache_and_plain_step_are_identical_and_never_hit() {
    let program = [MOV_5_R0, MOV_W_R1_AT_R2, MOV_9_R0];
    let run = |mode: u8| {
        let mut bus = CachingBus::new(&program);
        let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
        let mut cache = Sh2BlockCache::new(mode == 1);
        cpu.reset(0).unwrap();
        cpu.set_register(1, u32::from(MOV_7_R0)).unwrap();
        for _ in 0..3 {
            if mode == 2 {
                cpu.step(&mut bus).unwrap();
            } else {
                cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
            }
        }
        cpu.set_pc(0).unwrap();
        if mode == 2 { cpu.step(&mut bus).unwrap(); } else { cpu.step_with_block_cache(&mut bus, &mut cache).unwrap(); }
        assert!(mode == 1 || cache.stats().hits == 0);
        (cpu, bus.bytes)
    };
    let (cached, cached_mem) = run(1);
    let (disabled, disabled_mem) = run(0);
    let (plain, plain_mem) = run(2);
    assert_eq!(cached, plain);
    assert_eq!(disabled, plain);
    assert_eq!(cached_mem, plain_mem);
    assert_eq!(disabled_mem, plain_mem);
    assert_eq!(plain.registers()[0], 7);
}

#[test]
fn clones_start_empty() {
    let mut bus = CachingBus::new(&[MOV_5_R0]);
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    let mut cache = Sh2BlockCache::new(true);
    cpu.reset(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
    let mut clone = cache.clone();
    cpu.set_pc(0).unwrap();
    cpu.step_with_block_cache(&mut bus, &mut clone).unwrap();
    assert_eq!(clone.stats().hits, 0);
    assert!(clone.is_enabled());
}


/// Block-level stepping with the epoch read once per block must match per-step epoch reads
/// exactly (registers, PC, cache stats), including across a self-modifying store that ends the
/// block: the caller re-reads the epoch for the next block.
#[test]
fn in_block_epoch_matches_per_step_epoch_reads() {
    let program = [MOV_5_R0, MOV_9_R0, MOV_W_R1_AT_R2, MOV_5_R0];
    let run = |in_block: bool| {
        let mut bus = CachingBus::new(&program);
        let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
        let mut cache = Sh2BlockCache::new(true);
        cpu.reset(0).unwrap();
        cpu.set_register(1, u32::from(MOV_7_R0)).unwrap();
        cpu.set_register(2, 6).unwrap();
        for pass in 0..3 {
            cpu.set_pc(0).unwrap();
            // Block 1: up to and including the store (epoch moves inside it).
            let block_epoch = bus.code_cache_epoch();
            for _ in 0..3 {
                if in_block {
                    cpu.step_with_block_cache_in_block(&mut bus, &mut cache, block_epoch)
                        .unwrap();
                } else {
                    cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
                }
            }
            // Block 2: the overwritten word, with a freshly read epoch.
            let block_epoch = bus.code_cache_epoch();
            if in_block {
                cpu.step_with_block_cache_in_block(&mut bus, &mut cache, block_epoch).unwrap();
            } else {
                cpu.step_with_block_cache(&mut bus, &mut cache).unwrap();
            }
            assert_eq!(cpu.registers()[0], 7, "pass {pass}: stale MOV #5 executed");
        }
        (cpu.registers().to_vec(), cpu.pc(), cache.stats())
    };
    assert_eq!(run(true), run(false));
}
