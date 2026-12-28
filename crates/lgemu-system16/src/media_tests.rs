use super::*;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// Altered Beast (`altbeastj3d`) graphics members: every tile ROM of
/// plane `p` filled with `plane_fill[p]`, every sprite pair with the given
/// even/odd 64K images.
pub(crate) fn altbeast_graphics_members(
    plane_fill: [u8; 3],
    sprite_even: &[u8],
    sprite_odd: &[u8],
) -> Vec<(&'static str, Vec<u8>)> {
    let mut members: Vec<(&'static str, Vec<u8>)> = ALTBEAST_TILES
        .iter()
        .enumerate()
        .map(|(index, (member, _))| (member.name, vec![plane_fill[index / 2]; TILE_PLANE_64K]))
        .collect();
    for (even, odd, _) in ALTBEAST_SPRITES {
        members.push((even.name, sprite_even.to_vec()));
        members.push((odd.name, sprite_odd.to_vec()));
    }
    members
}

fn zip_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for (name, data) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .expect("start");
            use std::io::Write;
            writer.write_all(data).expect("write");
        }
        writer.finish().expect("finish");
    }
    cursor.into_inner()
}

#[test]
fn assembles_shinobi_program_vectors() {
    let mut even_lo = vec![0_u8; PROGRAM_HALF_64K];
    let mut odd_lo = vec![0_u8; PROGRAM_HALF_64K];
    even_lo[0] = 0xff;
    odd_lo[0] = 0xff;
    even_lo[1] = 0xff;
    odd_lo[1] = 0x00;
    even_lo[2] = 0x00;
    odd_lo[2] = 0x00;
    even_lo[3] = 0x04;
    odd_lo[3] = 0x00;

    let sprite_even = vec![0xA1_u8; SPRITE_HALF_64K];
    let sprite_odd = vec![0xB2_u8; SPRITE_HALF_64K];
    let bytes = zip_bytes(&[
        ("epr-12010.43", even_lo),
        ("epr-12008.26", odd_lo),
        ("epr-12011.42", vec![0; PROGRAM_HALF_64K]),
        ("epr-12009.25", vec![0; PROGRAM_HALF_64K]),
        ("epr-11264.95", vec![0x11; TILE_PLANE_64K]),
        ("epr-11265.94", vec![0x22; TILE_PLANE_64K]),
        ("epr-11266.93", vec![0x33; TILE_PLANE_64K]),
        ("epr-11294.11", sprite_even.clone()),
        ("epr-11290.10", sprite_odd.clone()),
        ("epr-11295.18", sprite_even.clone()),
        ("epr-11291.17", sprite_odd.clone()),
        ("epr-11296.24", sprite_even.clone()),
        ("epr-11292.23", sprite_odd.clone()),
        ("epr-11297.30", sprite_even),
        ("epr-11293.29", sprite_odd),
        ("epr-11267.12", vec![0x5a; SOUND_PROGRAM_BYTES]),
        ("7751.bin", vec![0x7a; 0x400]),
        ("epr-11268.1", vec![0x6b; 0x8000]),
    ]);
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &bytes).unwrap();
    assert_eq!(media.family, System16BoardFamily::System16A);
    assert_eq!(media.program_rom.len(), 0x4_0000);
    assert_eq!(
        &media.program_rom[0..8],
        &[0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x04, 0x00]
    );
    assert_eq!(media.tile_rom[0], 0x11);
    assert_eq!(media.tile_rom[TILE_PLANE_64K], 0x22);
    assert_eq!(media.sprite_rom.len(), SPRITE_ROM_BYTES);
    // even/odd interleaved at base 0: A1 B2 A1 B2 ...
    assert_eq!(&media.sprite_rom[0..4], &[0xA1, 0xB2, 0xA1, 0xB2]);
    assert_eq!(
        &media.sprite_rom[0x4_0000..0x4_0004],
        &[0xA1, 0xB2, 0xA1, 0xB2]
    );
    assert_eq!(media.sound_banking, System16SoundBanking::Fixed);
    assert_eq!(media.sound_rom.len(), SHINOBI_SOUND_REGION_BYTES);
    assert_eq!(media.sound_rom[SOUND_PROGRAM_BYTES - 1], 0x5a);
    assert_eq!(media.sound_rom[SOUND_PROGRAM_BYTES], 0x00);
    assert_eq!(media.n7751_program, vec![0x7a; 0x400]);
    assert_eq!(media.n7751_data, vec![0x6b; 0x8000]);
}

#[test]
fn assembles_altbeast_bootleg_program() {
    let mut even = vec![0_u8; PROGRAM_HALF_128K];
    let mut odd = vec![0_u8; PROGRAM_HALF_128K];
    even[0] = 0xff;
    odd[0] = 0xff;
    even[1] = 0xff;
    odd[1] = 0x00;
    even[2] = 0x00;
    odd[2] = 0x00;
    even[3] = 0x04;
    odd[3] = 0x00;
    let mut members = vec![
        ("bootleg_epr-11721.a7", even),
        ("bootleg_epr-11720.a5", odd),
        ("epr-11671.a10", vec![0x10; SOUND_PROGRAM_BYTES]),
        ("opr-11672.a11", vec![0x11; SOUND_SAMPLE_ROM_128K]),
        ("opr-11673.a12", vec![0x12; SOUND_SAMPLE_ROM_128K]),
    ];
    members.extend(altbeast_graphics_members(
        [0xaa, 0xbb, 0xcc],
        &[0xA1; SPRITE_HALF_64K],
        &[0xB2; SPRITE_HALF_64K],
    ));
    let bytes = zip_bytes(&members);
    let media = System16ProductMedia::assemble_from_zip_bytes("altbeast", &bytes).unwrap();
    assert_eq!(media.family, System16BoardFamily::System16B);
    assert_eq!(media.program_rom.len(), 0x4_0000);
    assert_eq!(
        &media.program_rom[0..8],
        &[0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x04, 0x00]
    );
    // `altbeastj3d` tiles: two 64K ROMs per 0x40000 plane at 0x20000 steps.
    assert_eq!(media.tile_rom.len(), 0xc_0000);
    assert_eq!(media.tile_rom[0x0_ffff], 0xaa);
    assert_eq!(media.tile_rom[0x1_0000], 0x00);
    assert_eq!(media.tile_rom[0x2_0000], 0xaa);
    assert_eq!(media.tile_rom[0x4_0000], 0xbb);
    assert_eq!(media.tile_rom[0xa_ffff], 0xcc);
    // Sprites: even/odd 64K pairs fill even banks (0x20000 bytes), odd banks stay empty.
    assert_eq!(media.sprite_rom.len(), 0x20_0000);
    assert_eq!(&media.sprite_rom[0..4], &[0xA1, 0xB2, 0xA1, 0xB2]);
    assert_eq!(&media.sprite_rom[0x1_fffe..0x2_0000], &[0xA1, 0xB2]);
    assert_eq!(&media.sprite_rom[0x2_0000..0x2_0002], &[0x00, 0x00]);
    assert_eq!(&media.sprite_rom[0x18_0000..0x18_0002], &[0xA1, 0xB2]);
    assert!(media.sprite_rom[0x1a_0000..].iter().all(|byte| *byte == 0));
    // MAME soundcpu region: program 0x00000, opr-11672 0x10000, opr-11673 0x30000.
    assert_eq!(media.sound_banking, System16SoundBanking::Board171_5521);
    assert_eq!(media.sound_rom.len(), ALTBEAST_SOUND_REGION_BYTES);
    assert_eq!(media.sound_rom[0], 0x10);
    assert_eq!(media.sound_rom[SOUND_PROGRAM_BYTES], 0x00);
    assert_eq!(media.sound_rom[0x1_0000], 0x11);
    assert_eq!(media.sound_rom[0x2_ffff], 0x11);
    assert_eq!(media.sound_rom[0x3_0000], 0x12);
    assert_eq!(media.sound_rom[0x4_ffff], 0x12);
}

#[test]
fn assembles_goldnaxe_512k_program() {
    let mut even = vec![0_u8; PROGRAM_HALF_256K];
    let mut odd = vec![0_u8; PROGRAM_HALF_256K];
    even[0] = 0xff;
    odd[0] = 0xff;
    even[1] = 0xff;
    odd[1] = 0x00;
    even[2] = 0x00;
    odd[2] = 0x00;
    even[3] = 0x04;
    odd[3] = 0x00;
    let mut members = vec![("epr-12545.ic2", even), ("epr-12544.ic1", odd)];
    members.extend(goldnaxe_board_members());
    let bytes = zip_bytes(&members);
    let media = System16ProductMedia::assemble_from_zip_bytes("goldnaxe", &bytes).unwrap();
    assert_eq!(media.family, System16BoardFamily::System16B);
    assert_eq!(media.program_rom.len(), 0x8_0000);
    assert_eq!(
        &media.program_rom[0..8],
        &[0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x04, 0x00]
    );
    assert_eq!(media.sprite_rom.len(), GOLDNAXE_SPRITE_ROM_BYTES);
    // Base interleave from first half of files.
    assert_eq!(&media.sprite_rom[0..4], &[0xA1, 0xB2, 0xA1, 0xB2]);
    // CONTINUE(+0x100000) interleave from second half.
    assert_eq!(
        &media.sprite_rom[0x10_0000..0x10_0004],
        &[0xC3, 0xD4, 0xC3, 0xD4]
    );
    // MAME soundcpu region 0x90000: program 0x00000, mpr-12384 0x10000, rest zero-filled.
    assert_eq!(media.sound_banking, System16SoundBanking::Board171_5797);
    assert_eq!(media.sound_rom.len(), GOLDNAXE_SOUND_REGION_BYTES);
    assert_eq!(media.sound_rom[0], 0x20);
    assert_eq!(media.sound_rom[0x1_0000], 0x21);
    assert_eq!(media.sound_rom[0x2_ffff], 0x21);
    assert_eq!(media.sound_rom[0x3_0000], 0x00);
    assert_eq!(
        media.dip_switches,
        System16DipSwitches {
            dsw1: 0xff,
            dsw2: 0xfd
        }
    );
}

#[test]
fn goldnaxe_prefers_the_mcu_free_decrypted_program_over_the_i8751_parent() {
    let mut members = vec![
        ("epr-12545.ic2", vec![0x45; PROGRAM_HALF_256K]),
        ("epr-12544.ic1", vec![0x44; PROGRAM_HALF_256K]),
        ("bootleg_epr-12389.ic2", vec![0x89; PROGRAM_HALF_256K]),
        ("bootleg_epr-12388.ic1", vec![0x88; PROGRAM_HALF_256K]),
        ("bootleg_epr-12543.ic2", vec![0x43; PROGRAM_HALF_256K]),
        ("bootleg_epr-12542.ic1", vec![0x42; PROGRAM_HALF_256K]),
    ];
    members.extend(goldnaxe_board_members());

    let media =
        System16ProductMedia::assemble_from_zip_bytes("goldnaxe", &zip_bytes(&members)).unwrap();

    assert_eq!(&media.program_rom[0..2], &[0x43, 0x42]);
    assert_eq!(media.program_set, "goldnaxeud");
    let without_ud: Vec<_> = members
        .into_iter()
        .filter(|(name, _)| !name.starts_with("bootleg_epr-1254"))
        .collect();
    let media =
        System16ProductMedia::assemble_from_zip_bytes("goldnaxe", &zip_bytes(&without_ud)).unwrap();
    assert_eq!(&media.program_rom[0..2], &[0x89, 0x88]);
    assert_eq!(media.program_set, "goldnaxe1d");
}

#[test]
fn program_halves_are_only_taken_together_from_one_mame_set() {
    // goldnaxeud even + parent odd do not form a program; goldnaxe1 does.
    let mut members = vec![
        ("bootleg_epr-12543.ic2", vec![0x43; PROGRAM_HALF_256K]),
        ("epr-12544.ic1", vec![0x44; PROGRAM_HALF_256K]),
        ("epr-12389.ic2", vec![0x89; PROGRAM_HALF_256K]),
        ("epr-12388.ic1", vec![0x88; PROGRAM_HALF_256K]),
    ];
    members.extend(goldnaxe_board_members());
    let media =
        System16ProductMedia::assemble_from_zip_bytes("goldnaxe", &zip_bytes(&members)).unwrap();
    assert_eq!(media.program_set, "goldnaxe1");
    assert_eq!(&media.program_rom[0..2], &[0x89, 0x88]);

    // With no complete set, the partner of the preferred half-present set is
    // reported.
    let halves_only: Vec<_> = members
        .into_iter()
        .filter(|(name, _)| !name.starts_with("epr-1238"))
        .collect();
    let error = System16ProductMedia::assemble_from_zip_bytes("goldnaxe", &zip_bytes(&halves_only))
        .unwrap_err();
    assert_eq!(
        error,
        System16Error::MissingRomMember {
            name: "bootleg_epr-12542.ic1"
        }
    );
}

#[test]
fn altbeast_does_not_pair_a_bootleg_half_with_an_encrypted_half() {
    let mut members = vec![
        ("bootleg_epr-11721.a7", vec![0xd7; PROGRAM_HALF_128K]),
        ("epr-11721.a7", vec![0x21; PROGRAM_HALF_128K]),
        ("epr-11720.a5", vec![0x20; PROGRAM_HALF_128K]),
        ("epr-11671.a10", vec![0x10; SOUND_PROGRAM_BYTES]),
        ("opr-11672.a11", vec![0x11; SOUND_SAMPLE_ROM_128K]),
        ("opr-11673.a12", vec![0x12; SOUND_SAMPLE_ROM_128K]),
    ];
    members.extend(altbeast_graphics_members(
        [0; 3],
        &[0; SPRITE_HALF_64K],
        &[0; SPRITE_HALF_64K],
    ));
    let media =
        System16ProductMedia::assemble_from_zip_bytes("altbeast", &zip_bytes(&members)).unwrap();
    assert_eq!(media.program_set, "altbeastj3");
    assert_eq!(&media.program_rom[0..2], &[0x21, 0x20]);
}

/// Golden Axe tile, sprite and sound members shared by every program set.
fn goldnaxe_board_members() -> Vec<(&'static str, Vec<u8>)> {
    // Patterned 256KB sprite files: first half A1/B2, second half C3/D4.
    let mut sprite_even = vec![0xA1_u8; SPRITE_FILE_256K];
    let mut sprite_odd = vec![0xB2_u8; SPRITE_FILE_256K];
    for byte in &mut sprite_even[SPRITE_HALF_128K..] {
        *byte = 0xC3;
    }
    for byte in &mut sprite_odd[SPRITE_HALF_128K..] {
        *byte = 0xD4;
    }
    vec![
        ("epr-12385.ic19", vec![1; TILE_PLANE_128K]),
        ("epr-12386.ic20", vec![2; TILE_PLANE_128K]),
        ("epr-12387.ic21", vec![3; TILE_PLANE_128K]),
        ("mpr-12379.ic12", sprite_even.clone()),
        ("mpr-12378.ic9", sprite_odd.clone()),
        ("mpr-12381.ic13", sprite_even.clone()),
        ("mpr-12380.ic10", sprite_odd.clone()),
        ("mpr-12383.ic14", sprite_even),
        ("mpr-12382.ic11", sprite_odd),
        ("epr-12390.ic8", vec![0x20; SOUND_PROGRAM_BYTES]),
        ("mpr-12384.ic6", vec![0x21; SOUND_SAMPLE_ROM_128K]),
    ]
}

#[test]
fn missing_sound_program_is_reported_by_member_name() {
    let mut members = vec![
        ("bootleg_epr-11721.a7", vec![0; PROGRAM_HALF_128K]),
        ("bootleg_epr-11720.a5", vec![0; PROGRAM_HALF_128K]),
    ];
    members.extend(altbeast_graphics_members(
        [0; 3],
        &[0; SPRITE_HALF_64K],
        &[0; SPRITE_HALF_64K],
    ));
    let bytes = zip_bytes(&members);
    let error = System16ProductMedia::assemble_from_zip_bytes("altbeast", &bytes).unwrap_err();
    assert_eq!(
        error,
        System16Error::MissingRomMember {
            name: "epr-11671.a10"
        }
    );
}

#[test]
fn split_mame_set_assembles_with_parent_fallback() {
    let clone_members = vec![
        ("bootleg_epr-12543.ic2", vec![0x33; PROGRAM_HALF_256K]),
        ("bootleg_epr-12542.ic1", vec![0x44; PROGRAM_HALF_256K]),
    ];
    let clone_bytes = zip_bytes(&clone_members);
    let parent_bytes = zip_bytes(&goldnaxe_board_members());

    // Without parent: fails due to missing tile ROM
    let err =
        System16ProductMedia::assemble_from_zip_bytes("goldnaxeud", &clone_bytes).unwrap_err();
    assert!(matches!(err, System16Error::MissingRomMember { .. }));

    // With parent: successfully cascades and assembles full board
    let media = System16ProductMedia::assemble_from_zip_bytes_with_parent(
        "goldnaxeud",
        &clone_bytes,
        Some(&parent_bytes),
    )
    .expect("split clone + parent assembly");
    assert_eq!(media.family, System16BoardFamily::System16B);
    assert_eq!(media.program_set, "goldnaxeud");
    assert_eq!(media.tile_rom[0], 1);
    assert_eq!(media.sound_rom[SOUND_SAMPLE_BASE], 0x21);
}
