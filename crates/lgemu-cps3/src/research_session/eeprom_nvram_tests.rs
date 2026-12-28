use super::Cps3NoCdResearchSession;
use crate::CPS3_EEPROM_STORAGE_BYTE_LEN;

fn unique_eeprom_image() -> [u8; CPS3_EEPROM_STORAGE_BYTE_LEN] {
    let mut image = [0u8; CPS3_EEPROM_STORAGE_BYTE_LEN];
    for (index, byte) in image.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(3).wrapping_add(0x5a);
    }
    image
}

#[test]
fn eeprom_host_image_roundtrips_exactly_128_bytes() {
    let mut session = Cps3NoCdResearchSession::rom_free()
        .expect("ROM-free CPS-3 session owns the EEPROM aperture");
    let exported = session
        .export_eeprom_nvram()
        .expect("ROM-free session exposes a 128-byte EEPROM image");
    assert_eq!(exported.len(), CPS3_EEPROM_STORAGE_BYTE_LEN);
    assert!(
        exported.iter().all(|byte| *byte == 0),
        "fresh EEPROM backing must start as 128 zero bytes"
    );

    let image = unique_eeprom_image();
    session
        .import_eeprom_nvram(&image)
        .expect("exact 128-byte EEPROM image is accepted");
    assert_eq!(
        session.export_eeprom_nvram().as_deref(),
        Some(image.as_slice())
    );
}

#[test]
fn eeprom_host_image_rejects_illegal_length() {
    let mut session = Cps3NoCdResearchSession::rom_free()
        .expect("ROM-free CPS-3 session owns the EEPROM aperture");
    let image = unique_eeprom_image();
    session
        .import_eeprom_nvram(&image)
        .expect("seed image is accepted");

    for bad in [0usize, 127, 129] {
        let error = session
            .import_eeprom_nvram(&vec![0xff; bad])
            .expect_err("illegal EEPROM length must be rejected");
        assert!(
            error.contains(&format!("{bad}")) && error.contains("128"),
            "unexpected error for {bad} bytes: {error}"
        );
        assert_eq!(
            session.export_eeprom_nvram().as_deref(),
            Some(image.as_slice()),
            "rejected import must leave the live image unchanged"
        );
    }
}
