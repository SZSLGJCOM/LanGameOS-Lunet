use lgemu_m68k::M68kBus;

use super::{
    export_nvram_bundle, import_nvram_bundle, NeoGeoMvsNvramError, NEOGEO_NVRAM_SCHEMA_VERSION,
};
use crate::{
    MVS_MAIN_CPU_SAVE_RAM_BYTES, MVS_MEMORY_CARD_BYTES, MVS_MEMORY_CARD_WINDOW_START_ADDRESS,
    MVS_RTC_DEFAULT_TIME, MVS_RTC_INPUT_CLOCK_HZ, NeoGeoMvsExecutionProbe, NeoGeoMvsMainCpuBus,
    NeoGeoMvsRtc, NeoGeoMvsRtcTime,
};

fn unique_bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| seed.wrapping_add((index % 251) as u8))
        .collect()
}

fn thursday_2026_11_26_21_14() -> NeoGeoMvsRtcTime {
    // BCD sec, min, hour, day; binary month<<4|weekday (Thursday = 4); BCD year.
    [0x00, 0x14, 0x21, 0x26, 0xb4, 0x26]
}

fn synthetic_bus() -> NeoGeoMvsMainCpuBus {
    NeoGeoMvsMainCpuBus::without_bios(vec![0; 0x100]).unwrap()
}

fn rom_free_probe() -> NeoGeoMvsExecutionProbe {
    NeoGeoMvsExecutionProbe::rom_free().expect("ROM-free NVRAM fixture")
}

#[test]
fn sram_host_image_roundtrips_exactly_65536_bytes() {
    let mut bus = synthetic_bus();
    let image = unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x3c);
    bus.load_sram(&image).unwrap();
    assert_eq!(bus.sram_bytes(), image.as_slice());
    assert_eq!(
        M68kBus::read8(&bus, crate::MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS).unwrap(),
        image[0]
    );
    assert_eq!(
        M68kBus::read8(
            &bus,
            crate::MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS + (MVS_MAIN_CPU_SAVE_RAM_BYTES as u32 - 1)
        )
        .unwrap(),
        image[MVS_MAIN_CPU_SAVE_RAM_BYTES - 1]
    );
}

#[test]
fn sram_host_image_rejects_illegal_length() {
    let mut bus = synthetic_bus();
    let before = unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x11);
    bus.load_sram(&before).unwrap();
    let error = bus.load_sram(&[0xaa; 16]).unwrap_err();
    assert_eq!(
        error,
        NeoGeoMvsNvramError::InvalidLength {
            what: "SRAM",
            expected: MVS_MAIN_CPU_SAVE_RAM_BYTES,
            actual: 16,
        }
    );
    assert_eq!(bus.sram_bytes(), before.as_slice());
    let error = bus
        .load_sram(&unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES + 1, 0x22))
        .unwrap_err();
    assert!(matches!(
        error,
        NeoGeoMvsNvramError::InvalidLength {
            what: "SRAM",
            expected: MVS_MAIN_CPU_SAVE_RAM_BYTES,
            actual: 65537
        }
    ));
    assert_eq!(bus.sram_bytes(), before.as_slice());
}

#[test]
fn memory_card_host_image_and_odd_byte_window_roundtrip_exactly_2048_bytes() {
    let mut bus = synthetic_bus();
    let image = unique_bytes(MVS_MEMORY_CARD_BYTES, 0x5a);
    bus.load_memory_card(&image).unwrap();
    assert_eq!(bus.memory_card_bytes(), image.as_slice());

    let odd = MVS_MEMORY_CARD_WINDOW_START_ADDRESS + 1;
    assert_eq!(M68kBus::read8(&bus, odd).unwrap(), image[0]);
    M68kBus::write8(&mut bus, odd, 0xa5).unwrap();
    assert_eq!(M68kBus::read8(&bus, odd).unwrap(), 0xa5);
    assert_eq!(bus.memory_card_bytes()[0], 0xa5);
    // 2 KiB index mirrors across the 4 MiB window: +0x1000 words * 2 bytes.
    let mirror = odd + (MVS_MEMORY_CARD_BYTES as u32 * 2);
    assert_eq!(M68kBus::read8(&bus, mirror).unwrap(), 0xa5);
    M68kBus::write16(&mut bus, MVS_MEMORY_CARD_WINDOW_START_ADDRESS + 2, 0x12c3).unwrap();
    assert_eq!(
        M68kBus::read16(&bus, MVS_MEMORY_CARD_WINDOW_START_ADDRESS + 2).unwrap(),
        0xffc3
    );
    assert_eq!(bus.memory_card_bytes()[1], 0xc3);
}

#[test]
fn memory_card_even_lane_reads_open_bus_and_ignores_writes() {
    let mut bus = synthetic_bus();
    bus.load_memory_card(&unique_bytes(MVS_MEMORY_CARD_BYTES, 0x81))
        .unwrap();
    let even = MVS_MEMORY_CARD_WINDOW_START_ADDRESS;
    let odd = even + 1;
    let before = M68kBus::read8(&bus, odd).unwrap();
    assert_eq!(M68kBus::read8(&bus, even).unwrap(), 0xff);
    M68kBus::write8(&mut bus, even, 0x33).unwrap();
    assert_eq!(M68kBus::read8(&bus, even).unwrap(), 0xff);
    assert_eq!(M68kBus::read8(&bus, odd).unwrap(), before);
}

#[test]
fn memory_card_host_image_rejects_illegal_length() {
    let mut bus = synthetic_bus();
    let before = unique_bytes(MVS_MEMORY_CARD_BYTES, 0x44);
    bus.load_memory_card(&before).unwrap();
    let error = bus.load_memory_card(&[0x00; 4]).unwrap_err();
    assert_eq!(
        error,
        NeoGeoMvsNvramError::InvalidLength {
            what: "memory card",
            expected: MVS_MEMORY_CARD_BYTES,
            actual: 4,
        }
    );
    assert_eq!(bus.memory_card_bytes(), before.as_slice());
}

#[test]
fn upd4990a_datetime_and_phase_roundtrip_through_host_api() {
    let mut bus = synthetic_bus();
    let time = thursday_2026_11_26_21_14();
    let phase = MVS_RTC_INPUT_CLOCK_HZ / 3;
    bus.set_rtc_datetime(time, phase).unwrap();
    assert_eq!(bus.rtc_time(), time);
    assert_eq!(bus.rtc_second_phase(), phase);
    assert_eq!(bus.rtc().time(), time);
    assert_eq!(bus.rtc().second_phase(), phase);
}

#[test]
fn upd4990a_set_time_rejects_invalid_calendar() {
    let mut bus = synthetic_bus();
    bus.set_rtc_time(MVS_RTC_DEFAULT_TIME).unwrap();
    for invalid in [
        [0x60, 0x00, 0x00, 0x01, 0x14, 0x26], // invalid BCD seconds
        [0x00, 0x00, 0x00, 0x01, 0x04, 0x26], // month 0
        [0x00, 0x00, 0x00, 0x01, 0x17, 0x26], // weekday 7
        [0x00, 0x00, 0x24, 0x01, 0x14, 0x26], // hour 24
        [0x00, 0x00, 0x00, 0x32, 0x24, 0x26], // 32 Feb
    ] {
        let error = bus.set_rtc_time(invalid).unwrap_err();
        assert!(
            matches!(error, NeoGeoMvsNvramError::InvalidRtc { .. }),
            "{invalid:?} -> {error:?}"
        );
        assert!(!NeoGeoMvsRtc::time_is_valid(invalid));
        assert_eq!(bus.rtc_time(), MVS_RTC_DEFAULT_TIME);
        assert_eq!(bus.rtc_second_phase(), 0);
    }
    let error = bus
        .set_rtc_datetime(MVS_RTC_DEFAULT_TIME, MVS_RTC_INPUT_CLOCK_HZ)
        .unwrap_err();
    assert!(matches!(error, NeoGeoMvsNvramError::InvalidRtc { .. }));
    assert_eq!(bus.rtc_second_phase(), 0);
}

#[test]
fn nvram_bundle_roundtrips_sram_card_and_rtc() {
    let mut bus = synthetic_bus();
    let sram = unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x90);
    let card = unique_bytes(MVS_MEMORY_CARD_BYTES, 0x61);
    let time = thursday_2026_11_26_21_14();
    bus.load_sram(&sram).unwrap();
    bus.load_memory_card(&card).unwrap();
    bus.set_rtc_datetime(time, 12_345).unwrap();
    let image = export_nvram_bundle(&bus).unwrap();
    assert!(
        image.windows(8).any(|window| window == b"LGNEONV1"),
        "encoded bundle must carry the LGNEONV1 magic"
    );
    assert_eq!(NEOGEO_NVRAM_SCHEMA_VERSION, 1);

    let mut restored = synthetic_bus();
    import_nvram_bundle(&mut restored, &image).unwrap();
    assert_eq!(restored.sram_bytes(), sram.as_slice());
    assert_eq!(restored.memory_card_bytes(), card.as_slice());
    assert_eq!(restored.rtc_time(), time);
    assert_eq!(restored.rtc_second_phase(), 12_345);
    assert_eq!(export_nvram_bundle(&restored).unwrap(), image);
}

#[test]
fn nvram_bundle_rejects_raw_sram_without_header() {
    let mut bus = synthetic_bus();
    let before_sram = unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x07);
    let before_card = unique_bytes(MVS_MEMORY_CARD_BYTES, 0x08);
    bus.load_sram(&before_sram).unwrap();
    bus.load_memory_card(&before_card).unwrap();
    let raw = unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x09);
    let error = import_nvram_bundle(&mut bus, &raw).unwrap_err();
    assert!(
        matches!(error, NeoGeoMvsNvramError::Decode { .. }),
        "{error:?}"
    );
    assert_eq!(bus.sram_bytes(), before_sram.as_slice());
    assert_eq!(bus.memory_card_bytes(), before_card.as_slice());
}

#[test]
fn nvram_bundle_rejects_truncated_and_bad_magic() {
    let mut bus = synthetic_bus();
    bus.load_sram(&unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x21))
        .unwrap();
    let image = export_nvram_bundle(&bus).unwrap();
    let mut bad_magic = image.clone();
    bad_magic[0] ^= 0xff;
    assert!(matches!(
        import_nvram_bundle(&mut bus, &bad_magic).unwrap_err(),
        NeoGeoMvsNvramError::Decode { .. }
    ));
    assert!(matches!(
        import_nvram_bundle(&mut bus, &image[..8]).unwrap_err(),
        NeoGeoMvsNvramError::Decode { .. }
    ));
    assert!(matches!(
        import_nvram_bundle(&mut bus, &[]).unwrap_err(),
        NeoGeoMvsNvramError::Decode { .. }
    ));
    assert_eq!(
        bus.sram_bytes(),
        unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x21).as_slice()
    );
}

#[test]
fn load_state_does_not_clobber_memory_card() {
    let mut probe = rom_free_probe();
    let card = unique_bytes(MVS_MEMORY_CARD_BYTES, 0xe1);
    probe.load_memory_card(&card).unwrap();
    let saved = probe.save_state().expect("LGNEOST1 image");
    probe
        .load_memory_card(&unique_bytes(MVS_MEMORY_CARD_BYTES, 0xe2))
        .unwrap();
    probe.load_state(&saved).expect("reload LGNEOST1");
    assert_eq!(
        probe.memory_card_bytes(),
        unique_bytes(MVS_MEMORY_CARD_BYTES, 0xe2).as_slice(),
        "memory card is host NVRAM and must stay out of NEOGEO_STATE_FORMAT"
    );
}

#[test]
fn probe_nvram_api_roundtrips_through_rom_free_fixture() {
    let mut probe = rom_free_probe();
    let sram = unique_bytes(MVS_MAIN_CPU_SAVE_RAM_BYTES, 0x40);
    let card = unique_bytes(MVS_MEMORY_CARD_BYTES, 0x41);
    probe.load_sram(&sram).unwrap();
    probe.load_memory_card(&card).unwrap();
    probe
        .set_rtc_datetime(thursday_2026_11_26_21_14(), 99)
        .unwrap();
    let image = probe.export_nvram().unwrap();
    let mut other = rom_free_probe();
    other.import_nvram(&image).unwrap();
    assert_eq!(other.sram_bytes(), sram.as_slice());
    assert_eq!(other.memory_card_bytes(), card.as_slice());
    assert_eq!(other.rtc_time(), thursday_2026_11_26_21_14());
    assert_eq!(other.rtc_second_phase(), 99);
}
