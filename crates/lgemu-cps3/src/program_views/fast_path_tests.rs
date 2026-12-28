//! Equivalence checks for the CPS-3 main-CPU fast paths and deferred reference time.

use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_sh2::{Sh2Bus, Sh2Endianness};

use crate::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
    CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN, CPS3_SIMM1_BASE_ADDRESS, Cps3ArchiveMember,
    Cps3InstalledMedia, Cps3InstalledMediaManifest, Cps3MainCpuBus, Cps3ReferenceBoardClock,
    Cps3SecurityDevice, Cps3SecurityKey, Cps3SecurityProfile, Cps3SecurityRange,
    Cps3SecuritySimmRange, Cps3SecurityTransform, Cps3SimmLaneMember, Cps3SimmLocation,
    Cps3WritableRam,
};

const KEY: Cps3SecurityKey = Cps3SecurityKey::new(0xa5a5_1234, 0x0f0f_5a5a);
const SIMM1_BYTE_LEN: u32 = (CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN * 4) as u32;
const WATCH_RAM_BASE_ADDRESS: u32 = 0x0202_0000;
const WATCH_RAM_BYTE_LEN: usize = 0x1_0000;
const SMALL_RAM_BASE_ADDRESS: u32 = 0x0200_0000;
const DEVICE_ADDRESS: u32 = 0xffff_fe92;

fn member(path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new("synthetic_fast_paths", path).expect("synthetic member path is safe")
}

fn location(lane: u8) -> Cps3SimmLocation {
    Cps3SimmLocation::new(1, lane).expect("a synthetic program-SIMM lane is valid")
}

fn resolved_rom(id: &str, path: &str, bytes: Vec<u8>) -> ResolvedRom {
    ResolvedRom {
        id: id.to_owned(),
        bytes,
        sha256: "synthetic-fast-path-digest".to_owned(),
        crc32: 0,
        source_archive_id: "synthetic_fast_paths".to_owned(),
        source_member_path: path.to_owned(),
    }
}

fn program_flash_media() -> Cps3InstalledMedia {
    let boot = member("boot.bin");
    let mut lanes = Vec::with_capacity(4);
    let mut roms = vec![resolved_rom("boot", "boot.bin", vec![0, 0, 0, 0])];
    for lane in 0..4_u8 {
        let path = format!("simm1.{lane}");
        lanes.push(Cps3SimmLaneMember::new(location(lane), member(&path)));
        roms.push(resolved_rom(
            &path,
            &path,
            vec![u8::MAX; CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN],
        ));
    }
    let manifest = Cps3InstalledMediaManifest::preinstalled(boot, lanes);
    let set = ResolvedArcadeSet {
        selected_set_id: "synthetic_fast_paths".to_owned(),
        board_id: "capcom_cps3".to_owned(),
        roms,
        disks: Vec::new(),
        content_identity_sha256: [0x5f; 32],
    };
    Cps3InstalledMedia::from_resolved_set(set, &manifest)
        .expect("complete synthetic program-SIMM media resolves")
}

fn profile() -> Cps3SecurityProfile {
    let boot = Cps3SecurityRange::new(
        Cps3SecurityDevice::BootFlash,
        CPS3_BOOT_FLASH_BASE_ADDRESS,
        4,
        Cps3SecurityTransform::Raw,
    )
    .expect("synthetic boot range is canonical");
    let simm = Cps3SecurityRange::new(
        Cps3SecurityDevice::Simm1,
        CPS3_SIMM1_BASE_ADDRESS,
        CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN * 4,
        Cps3SecurityTransform::AddressMaskXor,
    )
    .expect("complete four-lane program SIMM is canonical");
    let simm =
        Cps3SecuritySimmRange::new(simm, [location(0), location(1), location(2), location(3)])
            .expect("all four physical lanes are selected in hardware order");
    Cps3SecurityProfile::new(KEY, boot, simm, None)
        .expect("synthetic security profile has non-overlapping devices")
}

fn bus(ram_base_address: u32, ram_byte_len: usize) -> Cps3MainCpuBus {
    let views = profile()
        .prepare_program_flash_views(program_flash_media())
        .expect("the explicit research path attaches dynamic program flash");
    Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(ram_base_address, ram_byte_len).expect("synthetic RAM is valid"),
    )
    .expect("the synthetic bus has no overlapping mappings")
}

fn lane_address(lane: u8, chip_offset: usize) -> u32 {
    CPS3_SIMM1_BASE_ADDRESS + (chip_offset as u32 * 4) + u32::from(lane)
}

fn program_all_lanes(bus: &mut Cps3MainCpuBus, chip_offset: usize, value: u32) {
    for (command_offset, command) in [
        (0x555, 0xaaaa_aaaa),
        (0x2aa, 0x5555_5555),
        (0x555, 0xa0a0_a0a0),
        (chip_offset, value),
    ] {
        assert_eq!(
            bus.write_u32(lane_address(0, command_offset), command, Sh2Endianness::Big),
            Ok(true)
        );
    }
}

/// Compares fetch and operand fast paths with the original per-byte program-view lookups.
fn assert_flash_paths_agree(bus: &mut Cps3MainCpuBus, address: u32) {
    let fetch: Vec<u8> = (0..4)
        .map(|offset| {
            bus.program_views
                .fetch_opcode_u8(address + offset)
                .expect("the synthetic SIMM maps this opcode byte")
        })
        .collect();
    let operand: Vec<u8> = (0..4)
        .map(|offset| {
            bus.program_views
                .read_main_cpu_operand_u8(address + offset)
                .expect("the synthetic SIMM maps this operand byte")
        })
        .collect();
    for (lane, pair) in [(0, [fetch[0], fetch[1]]), (2, [fetch[2], fetch[3]])] {
        assert_eq!(
            bus.fetch_u16(address + lane, Sh2Endianness::Big),
            Ok(Some(u16::from_be_bytes(pair))),
            "fetch at {:#010x}",
            address + lane
        );
        assert_eq!(
            bus.fetch_u16(address + lane, Sh2Endianness::Little),
            Ok(Some(u16::from_le_bytes(pair)))
        );
    }
    let operand_word = [operand[0], operand[1], operand[2], operand[3]];
    assert_eq!(
        Sh2Bus::read_u32(bus, address, Sh2Endianness::Big),
        Ok(Some(u32::from_be_bytes(operand_word)))
    );
    assert_eq!(
        Sh2Bus::read_u16(bus, address + 2, Sh2Endianness::Big),
        Ok(Some(u16::from_be_bytes([operand[2], operand[3]])))
    );
    assert_eq!(Sh2Bus::read_u8(bus, address + 1), Ok(operand[1]));
    assert_eq!(bus.read_fast::<4>(address), Some(operand_word));
    assert_eq!(bus.read_fast::<1>(address + 3), Some([operand[3]]));
}

#[test]
fn fast_paths_are_enabled_only_for_unshadowed_regions() {
    let bus_in_band = bus(SMALL_RAM_BASE_ADDRESS, 16);
    assert!(bus_in_band.ram_fast_path);
    assert!(
        bus_in_band
            .flash_fetch_fast
            .iter()
            .any(
                |&(start, end_exclusive, _)| start == CPS3_SIMM1_BASE_ADDRESS
                    && end_exclusive == CPS3_SIMM1_BASE_ADDRESS + SIMM1_BYTE_LEN
            )
    );

    let straddling = bus(0x02ff_fff0, 0x20);
    assert!(!straddling.ram_fast_path);
}

#[test]
fn cached_flash_fetch_and_operands_follow_program_writes() {
    let mut bus = bus(SMALL_RAM_BASE_ADDRESS, 16);
    let probes = [
        CPS3_SIMM1_BASE_ADDRESS,
        CPS3_SIMM1_BASE_ADDRESS + 0x100,
        CPS3_SIMM1_BASE_ADDRESS + SIMM1_BYTE_LEN - 4,
    ];
    for address in probes {
        assert_flash_paths_agree(&mut bus, address);
    }
    let erased = bus.fetch_u16(CPS3_SIMM1_BASE_ADDRESS, Sh2Endianness::Big);

    program_all_lanes(&mut bus, 0, 0x1234_5678);
    assert_ne!(
        bus.fetch_u16(CPS3_SIMM1_BASE_ADDRESS, Sh2Endianness::Big),
        erased,
        "a program transaction must invalidate the memoized dword"
    );
    for address in probes {
        assert_flash_paths_agree(&mut bus, address);
    }
}

#[test]
fn restoring_flash_state_invalidates_memoized_dwords() {
    let mut bus = bus(SMALL_RAM_BASE_ADDRESS, 16);
    let erased_state = bus.capture_state();
    let erased = bus.fetch_u16(CPS3_SIMM1_BASE_ADDRESS, Sh2Endianness::Big);

    program_all_lanes(&mut bus, 0, 0x0000_0000);
    assert_ne!(
        bus.fetch_u16(CPS3_SIMM1_BASE_ADDRESS, Sh2Endianness::Big),
        erased
    );
    bus.restore_state(erased_state)
        .expect("a state captured from this bus restores");
    assert_eq!(
        bus.fetch_u16(CPS3_SIMM1_BASE_ADDRESS, Sh2Endianness::Big),
        erased
    );
    assert_flash_paths_agree(&mut bus, CPS3_SIMM1_BASE_ADDRESS);
}

/// Writes `bytes` (memory order) like the SH-2 core: an aligned word/long goes to the bus
/// transaction hook first and, when the bus declines it, becomes ordered byte writes.
fn cpu_write(bus: &mut Cps3MainCpuBus, address: u32, bytes: &[u8], endianness: Sh2Endianness) {
    let handled = match *bytes {
        [byte] => {
            bus.write_u8(address, byte).expect("RAM byte write");
            true
        }
        [first, second] => {
            let value = match endianness {
                Sh2Endianness::Big => u16::from_be_bytes([first, second]),
                Sh2Endianness::Little => u16::from_le_bytes([first, second]),
            };
            bus.write_u16(address, value, endianness)
                .expect("RAM word write")
        }
        [b0, b1, b2, b3] => {
            let value = match endianness {
                Sh2Endianness::Big => u32::from_be_bytes([b0, b1, b2, b3]),
                Sh2Endianness::Little => u32::from_le_bytes([b0, b1, b2, b3]),
            };
            bus.write_u32(address, value, endianness)
                .expect("RAM long write")
        }
        _ => unreachable!("SH-2 data writes are 1, 2 or 4 bytes"),
    };
    if !handled {
        for (offset, &byte) in bytes.iter().enumerate() {
            bus.write_u8(address + offset as u32, byte)
                .expect("RAM byte write");
        }
    }
}

/// Reads `N` bytes (memory order) like the SH-2 core: word/long transaction first, ordered byte
/// reads when the bus declines it.
fn cpu_read<const N: usize>(
    bus: &mut Cps3MainCpuBus,
    address: u32,
    endianness: Sh2Endianness,
) -> [u8; N] {
    let transaction = match N {
        2 => Sh2Bus::read_u16(bus, address, endianness)
            .expect("RAM word read")
            .map(|value| match endianness {
                Sh2Endianness::Big => value.to_be_bytes().to_vec(),
                Sh2Endianness::Little => value.to_le_bytes().to_vec(),
            }),
        4 => Sh2Bus::read_u32(bus, address, endianness)
            .expect("RAM long read")
            .map(|value| match endianness {
                Sh2Endianness::Big => value.to_be_bytes().to_vec(),
                Sh2Endianness::Little => value.to_le_bytes().to_vec(),
            }),
        _ => None,
    };
    let bytes = transaction.unwrap_or_else(|| {
        (0..N as u32)
            .map(|offset| Sh2Bus::read_u8(bus, address + offset).expect("RAM byte read"))
            .collect()
    });
    bytes.try_into().expect("exact access width")
}

#[test]
fn fast_ram_accesses_match_the_ordered_path_including_watch_records() {
    let mut fast = bus(WATCH_RAM_BASE_ADDRESS, WATCH_RAM_BYTE_LEN);
    let mut ordered = bus(WATCH_RAM_BASE_ADDRESS, WATCH_RAM_BYTE_LEN);
    assert!(fast.ram_fast_path);
    ordered.ram_fast_path = false;

    let writes: [(u32, &[u8], Sh2Endianness, Option<u32>); 6] = [
        (
            0x0202_b624,
            &[0x08, 0x00, 0x08, 0x01],
            Sh2Endianness::Big,
            Some(0x0600_1234),
        ),
        (
            0x0202_b626,
            &[0x08, 0x00],
            Sh2Endianness::Big,
            Some(0x0600_1236),
        ),
        (0x0202_5620, &[0x5a], Sh2Endianness::Big, Some(0x0600_1238)),
        (0x0202_5610, &[0xff], Sh2Endianness::Big, None),
        (
            WATCH_RAM_BASE_ADDRESS,
            &[0xde, 0xad, 0xbe, 0xef],
            Sh2Endianness::Little,
            None,
        ),
        (
            0x0202_b640,
            &[0x13, 0x57],
            Sh2Endianness::Little,
            Some(0x0600_2000),
        ),
    ];
    let mut expected = fast.ram.bytes().to_vec();
    for &(address, bytes, _, _) in &writes {
        let offset = (address - WATCH_RAM_BASE_ADDRESS) as usize;
        expected[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
    for bus in [&mut fast, &mut ordered] {
        for &(address, bytes, endianness, pc) in &writes {
            bus.set_research_instruction_pc(pc);
            cpu_write(bus, address, bytes, endianness);
        }
    }

    // Every written byte reached RAM in memory order (later writes win) on both paths.
    assert_eq!(fast.ram.bytes(), expected.as_slice());
    assert_eq!(fast.ram.bytes(), ordered.ram.bytes());
    assert_eq!(fast.work_ram_watch_state(), ordered.work_ram_watch_state());
    // Watched bytes only: 4 + 2 + 1 + 1 + 2 (the 0x0202_0000 long is outside both windows).
    assert_eq!(fast.work_ram_watch_state().write_count, 10);

    for address in [
        WATCH_RAM_BASE_ADDRESS,
        0x0202_5620,
        0x0202_b624,
        0x0202_b640,
    ] {
        for endianness in [Sh2Endianness::Big, Sh2Endianness::Little] {
            assert_eq!(
                cpu_read::<4>(&mut fast, address, endianness),
                cpu_read::<4>(&mut ordered, address, endianness)
            );
            assert_eq!(
                cpu_read::<2>(&mut fast, address + 2, endianness),
                cpu_read::<2>(&mut ordered, address + 2, endianness)
            );
        }
        assert_eq!(
            cpu_read::<1>(&mut fast, address + 1, Sh2Endianness::Big),
            cpu_read::<1>(&mut ordered, address + 1, Sh2Endianness::Big)
        );
    }
    // Reads never touch the watch.
    assert_eq!(fast.work_ram_watch_state(), ordered.work_ram_watch_state());
}

/// Arms the 4 us sprite-list DMA through the ordered bus, exactly as guest code would.
fn arm_sprite_list_dma(bus: &mut Cps3MainCpuBus) {
    let control = CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2;
    for value in [9_u16, 8] {
        cpu_write(bus, control, &value.to_be_bytes(), Sh2Endianness::Big);
    }
}

#[test]
fn deferred_core_cycles_match_per_instruction_advancing() {
    let mut stepped = bus(SMALL_RAM_BASE_ADDRESS, 16);
    let mut deferred = bus(SMALL_RAM_BASE_ADDRESS, 16);
    let mut stepped_clock = Cps3ReferenceBoardClock::new();
    let (mut microseconds, mut ticks, mut vblank_risen) = (0_u32, 0_u64, false);
    deferred.begin_clocked_interval(stepped_clock);
    let mut seed: u32 = 0x1234_5678;
    let (mut edges, mut dma_completions) = (0, 0);
    for step in 0..600_000_u32 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let core_cycles = 1 + (seed >> 13) as u8 % 12;

        let advance = stepped_clock.advance_minimum_core_cycles(core_cycles);
        microseconds += advance.ppu_elapsed_microseconds;
        ticks += advance.reference_video_ticks;
        let dma_was_pending = stepped.ppu_state().sprite_list_dma_pending();
        if advance.ppu_elapsed_microseconds > 0 {
            stepped.advance_ppu_time(advance.ppu_elapsed_microseconds);
        }
        dma_completions +=
            u32::from(dma_was_pending && !stepped.ppu_state().sprite_list_dma_pending());
        if advance.reference_video_ticks > 0
            && stepped.advance_reference_video_ticks_with_edge(advance.reference_video_ticks)
        {
            vblank_risen = true;
            edges += 1;
        }
        deferred.defer_core_cycles(core_cycles);
        // Edges and IRQ latches land on the same instruction.
        assert_eq!(
            deferred.deferred_clock.vblank_risen, vblank_risen,
            "step {step}"
        );
        assert_eq!(deferred.irq_state(), stepped.irq_state(), "step {step}");

        if step % 997 == 0 {
            // A device access brings pending cycles up to date before the device observes them;
            // re-arming the DMA there reschedules the next event.
            assert_eq!(
                Sh2Bus::read_u8(&mut deferred, DEVICE_ADDRESS),
                Sh2Bus::read_u8(&mut stepped, DEVICE_ADDRESS)
            );
            assert_eq!(deferred.deferred_clock.pending_cycles, 0);
            assert_eq!(deferred.deferred_clock.clock, stepped_clock);
            assert_eq!(deferred.ppu_state(), stepped.ppu_state());
            assert_eq!(
                deferred.reference_video_timing_state(),
                stepped.reference_video_timing_state()
            );
            if step % 3 == 0 {
                arm_sprite_list_dma(&mut deferred);
                arm_sprite_list_dma(&mut stepped);
                assert!(stepped.ppu_state().sprite_list_dma_pending());
            }
        }
        if step % 49_999 == 0 {
            // Interval boundary: totals and the clock come back exactly.
            let totals = deferred.finish_clocked_interval();
            assert_eq!(totals.clock, stepped_clock);
            assert_eq!(totals.ppu_microseconds, microseconds);
            assert_eq!(totals.video_ticks, ticks);
            assert_eq!(totals.vblank_risen, vblank_risen);
            (microseconds, ticks, vblank_risen) = (0, 0, false);
            deferred.begin_clocked_interval(stepped_clock);
        }
    }
    assert!(edges >= 3, "the sequence crosses several VBlank edges");
    assert!(
        dma_completions >= 50,
        "the sequence completes many sprite-list DMAs"
    );

    let totals = deferred.finish_clocked_interval();
    assert_eq!(totals.clock, stepped_clock);
    assert_eq!(
        (totals.ppu_microseconds, totals.video_ticks),
        (microseconds, ticks)
    );
    assert_eq!(
        deferred.reference_video_timing_state(),
        stepped.reference_video_timing_state()
    );
    assert_eq!(deferred.ppu_state(), stepped.ppu_state());
    assert_eq!(deferred.irq_state(), stepped.irq_state());
}

#[test]
fn boot_programming_strobe_discards_cpu_and_dma_writes_but_not_the_next_longword() {
    use super::{
        CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_BASE as STROBE,
        CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_END_EXCLUSIVE as STROBE_END,
        dmac_discards_boot_open_bus_longword,
    };

    assert_eq!(STROBE, 0x07ff_0048);
    assert_eq!(STROBE_END, 0x07ff_004c);
    let mut bus = bus(SMALL_RAM_BASE_ADDRESS, 0x100);

    for address in STROBE..STROBE_END {
        bus.write_u8(address, 0x01)
            .expect("CPU byte writes to the programming strobe are discarded");
    }
    for address in [STROBE, STROBE + 2] {
        assert_eq!(
            bus.write_u16(address, 0x0001, Sh2Endianness::Big),
            Ok(true),
            "CPU word write to {address:#010x} is discarded",
        );
    }
    assert_eq!(
        bus.write_u32(STROBE, 0x0000_0001, Sh2Endianness::Big),
        Ok(true),
        "CPU longword write to the programming strobe is discarded",
    );

    for (destination, byte_len) in [
        (STROBE, 4),
        (STROBE - 4, 8),
        (STROBE - 8, 16),
        (STROBE + 3, 1),
    ] {
        assert!(
            dmac_discards_boot_open_bus_longword(destination, byte_len),
            "DMA destination {destination:#010x}+{byte_len} overlaps the strobe",
        );
    }

    assert!(!dmac_discards_boot_open_bus_longword(STROBE_END, 4));
    assert!(!dmac_discards_boot_open_bus_longword(STROBE_END, 16));
    assert!(!dmac_discards_boot_open_bus_longword(STROBE - 16, 16));
    assert!(bus.write_u8(STROBE_END, 0x01).is_err());
    assert_ne!(
        bus.write_u16(STROBE_END, 0x0001, Sh2Endianness::Big),
        Ok(true)
    );
    assert_ne!(
        bus.write_u32(STROBE_END, 0x0000_0001, Sh2Endianness::Big),
        Ok(true)
    );
}
