use crate::program_flash::{
    CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN, CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN, Cps3ProgramFlash,
    Cps3ProgramFlashError,
};

const PROGRAM_SIMM_BASE: u32 = 0x0600_0000;

fn flash() -> Cps3ProgramFlash {
    let lanes = std::array::from_fn(|_| vec![0xff; CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN]);
    Cps3ProgramFlash::from_test_lanes(PROGRAM_SIMM_BASE, lanes)
        .expect("a complete synthetic program SIMM is valid")
}

fn lane_address(lane: u8, chip_offset: usize) -> u32 {
    PROGRAM_SIMM_BASE + (chip_offset as u32 * 4) + u32::from(lane)
}

fn write_lane(flash: &mut Cps3ProgramFlash, lane: u8, chip_offset: usize, value: u8) {
    flash
        .write_transaction(lane_address(lane, chip_offset), &[value])
        .expect("synthetic lane write is mapped")
}

fn arm_program(flash: &mut Cps3ProgramFlash, lane: u8) {
    write_lane(flash, lane, 0x555, 0xaa);
    write_lane(flash, lane, 0x2aa, 0x55);
    write_lane(flash, lane, 0x555, 0xa0);
}

fn program_lane(flash: &mut Cps3ProgramFlash, lane: u8, chip_offset: usize, value: u8) {
    arm_program(flash, lane);
    write_lane(flash, lane, chip_offset, value);
}

fn arm_erase(flash: &mut Cps3ProgramFlash, lane: u8) {
    write_lane(flash, lane, 0x555, 0xaa);
    write_lane(flash, lane, 0x2aa, 0x55);
    write_lane(flash, lane, 0x555, 0x80);
    write_lane(flash, lane, 0x555, 0xaa);
    write_lane(flash, lane, 0x2aa, 0x55);
}

#[test]
fn byte_program_is_lane_local_and_only_clears_bits() {
    let mut flash = flash();
    let target = 0x1234;

    program_lane(&mut flash, 2, target, 0xa5);

    assert_eq!(flash.read_array_byte(lane_address(2, target)), Some(0xa5));
    assert_eq!(flash.read_array_byte(lane_address(1, target)), Some(0xff));

    program_lane(&mut flash, 2, target, 0xa0);
    assert_eq!(flash.read_array_byte(lane_address(2, target)), Some(0xa0));
}

#[test]
fn sector_and_chip_erase_restore_only_the_requested_scope() {
    let mut flash = flash();
    let first_sector_offset = 0x0010;
    let second_sector_offset = CPS3_PROGRAM_FLASH_SECTOR_BYTE_LEN + 0x0020;

    program_lane(&mut flash, 0, first_sector_offset, 0x00);
    program_lane(&mut flash, 0, second_sector_offset, 0x00);
    arm_erase(&mut flash, 0);
    write_lane(&mut flash, 0, first_sector_offset, 0x30);

    assert_eq!(
        flash.read_array_byte(lane_address(0, first_sector_offset)),
        Some(0xff)
    );
    assert_eq!(
        flash.read_array_byte(lane_address(0, second_sector_offset)),
        Some(0x00)
    );

    arm_erase(&mut flash, 0);
    write_lane(&mut flash, 0, 0x555, 0x10);
    assert_eq!(
        flash.read_array_byte(lane_address(0, second_sector_offset)),
        Some(0xff)
    );
}

#[test]
fn autoselect_and_reset_do_not_mutate_the_array() {
    let mut flash = flash();
    let target = 0x0008;
    program_lane(&mut flash, 3, target, 0x5a);

    write_lane(&mut flash, 3, 0x555, 0xaa);
    write_lane(&mut flash, 3, 0x2aa, 0x55);
    write_lane(&mut flash, 3, 0x555, 0x90);
    assert_eq!(flash.read_array_byte(lane_address(3, 0)), Some(0x04));
    assert_eq!(flash.read_array_byte(lane_address(3, 1)), Some(0xad));

    write_lane(&mut flash, 3, 0x0000, 0xf0);
    assert_eq!(flash.read_array_byte(lane_address(3, target)), Some(0x5a));
}

#[test]
fn failed_group_program_is_atomic_and_errors_are_redacted() {
    let mut flash = flash();
    let target = 0x0040;

    program_lane(&mut flash, 1, target, 0x00);
    arm_program(&mut flash, 0);
    arm_program(&mut flash, 1);

    let error = flash
        .write_transaction(lane_address(0, target), &[0xf0, 0xff])
        .expect_err("a zero-to-one program request must fail as one group");
    assert!(matches!(
        error,
        Cps3ProgramFlashError::ProgramRequiresErase { .. }
    ));
    assert_eq!(flash.read_array_byte(lane_address(0, target)), Some(0xff));
    assert_eq!(flash.read_array_byte(lane_address(1, target)), Some(0x00));

    let next_target = target + 4;
    program_lane(&mut flash, 0, next_target, 0x3c);
    assert_eq!(
        flash.read_array_byte(lane_address(0, next_target)),
        Some(0x3c),
        "a rejected terminal program command returns selected lanes to command-read state"
    );

    let display = error.to_string();
    assert!(!display.contains("0xff"));
    assert!(!display.contains("0xf0"));
    assert!(!format!("{flash:?}").contains("0x5a"));
}

#[test]
fn out_of_range_transaction_leaves_the_program_simm_unchanged() {
    let mut flash = flash();
    let last_address = PROGRAM_SIMM_BASE + (CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN as u32 * 4) - 1;
    let before = flash.read_array_byte(last_address);

    let error = flash
        .write_transaction(last_address, &[0xaa, 0x55])
        .expect_err("a transaction crossing the selected program SIMM must fail");
    assert!(matches!(
        error,
        Cps3ProgramFlashError::TransactionOutsideProgramSimm { .. }
    ));
    assert_eq!(flash.read_array_byte(last_address), before);
}
