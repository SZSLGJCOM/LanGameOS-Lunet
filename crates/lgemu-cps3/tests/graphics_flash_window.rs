//! Main-CPU CPS-3 graphics-flash read-window tests.
//!
//! These fixtures exercise caller-supplied raw graphics SIMM bytes plus the session-local
//! MBM29F016A command path behind 0x04200000. They do not model rendering, a game launch, or
//! playability.

use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};
use lgemu_cps3::{
    CPS3_GRAPHICS_FLASH_BASE_ADDRESS, CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS,
    CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS, Cps3ArchiveMember, Cps3BusError,
    Cps3GraphicsSimmPairMapping, Cps3InstalledMedia, Cps3InstalledMediaManifest, Cps3MainCpuBus,
    Cps3OpcodeImage, Cps3ProgramViews, Cps3RawDataMapping, Cps3RawDataSource, Cps3SimmLaneMember,
    Cps3SimmLocation, Cps3WritableRam,
};
use lgemu_sh2::{Sh2Bus, Sh2Endianness};

const CACHE_THROUGH_ALIAS_BIT: u32 = 0x2000_0000;
const GRAPHICS_FLASH_HALF_LANE_BYTE_LEN: usize = 0x0010_0002;

fn member(member_path: &str) -> Cps3ArchiveMember {
    Cps3ArchiveMember::new("selected", member_path).expect("test member path is valid")
}

fn resolved_rom(id: &str, member_path: &str, bytes: Vec<u8>) -> ResolvedRom {
    ResolvedRom {
        id: id.to_owned(),
        bytes,
        sha256: "test-owned-digest".to_owned(),
        crc32: 0,
        source_archive_id: "selected".to_owned(),
        source_member_path: member_path.to_owned(),
    }
}

fn graphics_flash_bus() -> Cps3MainCpuBus {
    let boot = member("boot.bin");
    let first_even = member("simm3.0");
    let first_odd = member("simm3.1");
    let second_even = member("simm3.2");
    let second_odd = member("simm3.3");
    let first_even_location = Cps3SimmLocation::new(3, 0).expect("valid first even graphics lane");
    let first_odd_location = Cps3SimmLocation::new(3, 1).expect("valid first odd graphics lane");
    let second_even_location =
        Cps3SimmLocation::new(3, 2).expect("valid second even graphics lane");
    let second_odd_location = Cps3SimmLocation::new(3, 3).expect("valid second odd graphics lane");

    let mut first_even_bytes = vec![0; GRAPHICS_FLASH_HALF_LANE_BYTE_LEN];
    let mut first_odd_bytes = vec![0; GRAPHICS_FLASH_HALF_LANE_BYTE_LEN];
    first_even_bytes[0] = 0x10;
    first_odd_bytes[0] = 0x20;
    first_even_bytes[1] = 0x30;
    first_odd_bytes[1] = 0x40;
    first_even_bytes[0x0010_0000] = 0x50;
    first_odd_bytes[0x0010_0000] = 0x60;
    first_even_bytes[0x0010_0001] = 0x70;
    first_odd_bytes[0x0010_0001] = 0x80;

    let manifest = Cps3InstalledMediaManifest::preinstalled(
        boot.clone(),
        vec![
            Cps3SimmLaneMember::new(first_even_location, first_even.clone()),
            Cps3SimmLaneMember::new(first_odd_location, first_odd.clone()),
            Cps3SimmLaneMember::new(second_even_location, second_even.clone()),
            Cps3SimmLaneMember::new(second_odd_location, second_odd.clone()),
        ],
    );
    let installed_media = Cps3InstalledMedia::from_resolved_set(
        ResolvedArcadeSet {
            selected_set_id: "graphics-flash-fixture".to_owned(),
            board_id: "capcom_cps3".to_owned(),
            roms: vec![
                resolved_rom("boot", "boot.bin", vec![0xff; 8]),
                resolved_rom("first_even", "simm3.0", first_even_bytes),
                resolved_rom("first_odd", "simm3.1", first_odd_bytes),
                resolved_rom("second_even", "simm3.2", vec![0x90, 0xb0]),
                resolved_rom("second_odd", "simm3.3", vec![0xa0, 0xc0]),
            ],
            disks: Vec::new(),
            content_identity_sha256: [0x41; 32],
        },
        &manifest,
    )
    .expect("fixture media resolves from only caller-owned bytes");

    let views = Cps3ProgramViews::from_installed_media(
        installed_media,
        vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
        vec![
            Cps3OpcodeImage::from_board_bytes(0, vec![0x00, 0x09])
                .expect("fixture opcode range is valid"),
        ],
    )
    .expect("fixture program views are valid")
    .with_graphics_simm_sources(vec![
        Cps3GraphicsSimmPairMapping::new(0, first_even_location, first_odd_location),
        Cps3GraphicsSimmPairMapping::new(0x0040_0000, second_even_location, second_odd_location),
    ])
    .expect("fixture graphics pairs are explicit and disjoint");

    Cps3MainCpuBus::new(
        views,
        Cps3WritableRam::new(0x0200_0000, 0x20).expect("fixture RAM is valid"),
    )
    .expect("fixture bus has no program/RAM overlap")
}

#[test]
fn graphics_flash_reads_follow_the_ppu_bank_and_raw_even_odd_lane_order() {
    let mut bus = graphics_flash_bus();

    assert_eq!(
        bus.read_u32(CPS3_GRAPHICS_FLASH_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x1020_3040))
    );
    assert_eq!(
        bus.read_u16(CPS3_GRAPHICS_FLASH_BASE_ADDRESS, Sh2Endianness::Little),
        Ok(Some(0x2010)),
        "the CPU window exposes physical bytes; the SH-2 bus chooses their decoded order"
    );
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
            0x0003_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().graphics_flash_bank(), 1);
    assert_eq!(
        bus.read_u32(
            CACHE_THROUGH_ALIAS_BIT | CPS3_GRAPHICS_FLASH_BASE_ADDRESS,
            Sh2Endianness::Big,
        ),
        Ok(Some(0x5060_7080)),
        "an odd bank moves through the second 2 MiB half of the same physical lane pair"
    );

    assert_eq!(
        bus.write_u32(
            CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
            0x0004_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().graphics_flash_bank(), 2);
    assert_eq!(
        bus.read_u32(CPS3_GRAPHICS_FLASH_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0x90a0_b0c0)),
        "the next even bank selects the next adjacent physical SIMM lane pair"
    );
}

#[test]
fn graphics_flash_empty_sockets_float_high_and_mapped_writes_accept_jedec_commands() {
    let mut bus = graphics_flash_bus();

    // Bank 4 selects SIMM 3 lanes 4/5, a valid socket the fixture leaves unpopulated. The
    // BIOS probes such sockets (jojo ships SIMM 5 with only lanes 0/1), so reads float high
    // and writes are not latched instead of faulting the CPU.
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
            0x0006_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().graphics_flash_bank(), 4);
    assert_eq!(
        bus.read_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 0x0aaa),
        Ok(0xff)
    );
    assert_eq!(
        bus.write_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 0x0aaa, 0xaa),
        Ok(())
    );
    assert_eq!(
        bus.write_u16(CPS3_GRAPHICS_FLASH_BASE_ADDRESS, 0xaabb, Sh2Endianness::Big),
        Ok(true)
    );
    assert_eq!(
        bus.write_u32(
            CPS3_GRAPHICS_FLASH_BASE_ADDRESS,
            0xaabb_ccdd,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(
        bus.read_u32(CPS3_GRAPHICS_FLASH_BASE_ADDRESS, Sh2Endianness::Big),
        Ok(Some(0xffff_ffff)),
        "ignored writes must not leave a command state behind on the empty socket"
    );

    // Bank 40 would select SIMM slot 8, which the board does not have: still a bus fault.
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
            0x002a_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().graphics_flash_bank(), 40);
    assert!(matches!(
        bus.read_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS),
        Err(Cps3BusError::GraphicsFlashSourceUnmapped {
            address,
            graphics_flash_bank: 40,
        }) if address == CPS3_GRAPHICS_FLASH_BASE_ADDRESS
    ));

    // Bank 0 accepts JEDEC unlock / autoselect on the even chip (CPU 0x04200aaa -> chip 0x555).
    assert_eq!(
        bus.write_u32(
            CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
            0x0002_0000,
            Sh2Endianness::Big,
        ),
        Ok(true)
    );
    assert_eq!(bus.ppu_state().graphics_flash_bank(), 0);
    assert_eq!(
        bus.write_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 0x0aaa, 0xaa),
        Ok(())
    );
    assert_eq!(
        bus.write_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 0x0554, 0x55),
        Ok(())
    );
    assert_eq!(
        bus.write_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 0x0aaa, 0x90),
        Ok(())
    );
    assert_eq!(bus.read_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS), Ok(0x04));
    assert_eq!(bus.read_u8(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 2), Ok(0xad));
    assert!(matches!(
        bus.read_u8(CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS),
        Err(Cps3BusError::UnmappedAddress { address })
            if address == CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS
    ));
}
