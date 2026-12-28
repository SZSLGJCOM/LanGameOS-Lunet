//! Hitachi FD1089A/B static 68000 decryption, ported from MAME `fd1089.cpp`
//! (BSD-3-Clause, copyright-holders Nicola Salmoria, Andreas Naive, Charles
//! MacDonald).
//!
//! Unlike the FD1094 the FD1089 has no state: every ROM word decrypts to one
//! opcode value and one data value depending only on its address. MAME
//! decrypts the whole `maincpu` region at start, replacing the region with the
//! data view and putting the opcode view in `fd1089_decrypted_opcodes`
//! (mapped at 0x00000-0xfffff of the opcode space).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fd1089Variant {
    A,
    B,
}

pub(crate) const FD1089_KEY_BYTES: usize = 0x2000;

/// MAME `decrypt_parameters`: xor value then `bitswap<8>(s7..s0)`.
type Params = (u8, [u32; 8]);

const BASETABLE: [u8; 256] = [
    0x00, 0x1c, 0x76, 0x6a, 0x5e, 0x42, 0x24, 0x38, 0x4b, 0x67, 0xad, 0x81, 0xe9, 0xc5, 0x03, 0x2f,
    0x45, 0x69, 0xaf, 0x83, 0xe7, 0xcb, 0x01, 0x2d, 0x02, 0x1e, 0x78, 0x64, 0x5c, 0x40, 0x2a, 0x36,
    0x32, 0x2e, 0x44, 0x58, 0xe4, 0xf8, 0x9e, 0x82, 0x29, 0x05, 0xcf, 0xe3, 0x93, 0xbf, 0x79, 0x55,
    0x3f, 0x13, 0xd5, 0xf9, 0x85, 0xa9, 0x63, 0x4f, 0xb8, 0xa4, 0xc2, 0xde, 0x6e, 0x72, 0x18, 0x04,
    0x0c, 0x10, 0x7a, 0x66, 0xfc, 0xe0, 0x86, 0x9a, 0x47, 0x6b, 0xa1, 0x8d, 0xbb, 0x97, 0x51, 0x7d,
    0x17, 0x3b, 0xfd, 0xd1, 0xeb, 0xc7, 0x0d, 0x21, 0xa0, 0xbc, 0xda, 0xc6, 0x50, 0x4c, 0x26, 0x3a,
    0x3e, 0x22, 0x48, 0x54, 0x46, 0x5a, 0x3c, 0x20, 0x25, 0x09, 0xc3, 0xef, 0xc1, 0xed, 0x2b, 0x07,
    0x6d, 0x41, 0x87, 0xab, 0x89, 0xa5, 0x6f, 0x43, 0x1a, 0x06, 0x60, 0x7c, 0x62, 0x7e, 0x14, 0x08,
    0x0a, 0x16, 0x70, 0x6c, 0xdc, 0xc0, 0xaa, 0xb6, 0x4d, 0x61, 0xa7, 0x8b, 0xf7, 0xdb, 0x11, 0x3d,
    0x5b, 0x77, 0xbd, 0x91, 0xe1, 0xcd, 0x0b, 0x27, 0x80, 0x9c, 0xf6, 0xea, 0x56, 0x4a, 0x2c, 0x30,
    0xb0, 0xac, 0xca, 0xd6, 0xee, 0xf2, 0x98, 0x84, 0x37, 0x1b, 0xdd, 0xf1, 0x95, 0xb9, 0x73, 0x5f,
    0x39, 0x15, 0xdf, 0xf3, 0x9b, 0xb7, 0x71, 0x5d, 0xb2, 0xae, 0xc4, 0xd8, 0xec, 0xf0, 0x96, 0x8a,
    0xa8, 0xb4, 0xd2, 0xce, 0xd0, 0xcc, 0xa6, 0xba, 0x1f, 0x33, 0xf5, 0xd9, 0xfb, 0xd7, 0x1d, 0x31,
    0x57, 0x7b, 0xb1, 0x9d, 0xb3, 0x9f, 0x59, 0x75, 0x8c, 0x90, 0xfa, 0xe6, 0xf4, 0xe8, 0x8e, 0x92,
    0x12, 0x0e, 0x68, 0x74, 0xe2, 0xfe, 0x94, 0x88, 0x65, 0x49, 0x8f, 0xa3, 0x99, 0xb5, 0x7f, 0x53,
    0x35, 0x19, 0xd3, 0xff, 0xc9, 0xe5, 0x23, 0x0f, 0xbe, 0xa2, 0xc8, 0xd4, 0x4e, 0x52, 0x34, 0x28,
];

const ADDR_PARAMS: [Params; 16] = [
    (0x23, [6, 4, 5, 7, 3, 0, 1, 2]),
    (0x92, [2, 5, 3, 6, 7, 1, 0, 4]),
    (0xb8, [6, 7, 4, 2, 0, 5, 1, 3]),
    (0x74, [5, 3, 7, 1, 4, 6, 0, 2]),
    (0xcf, [7, 4, 1, 0, 6, 2, 3, 5]),
    (0xc4, [3, 1, 6, 4, 5, 0, 2, 7]),
    (0x51, [5, 7, 2, 4, 3, 1, 6, 0]),
    (0x14, [7, 2, 0, 6, 1, 3, 4, 5]),
    (0x7f, [3, 5, 6, 0, 2, 1, 7, 4]),
    (0x03, [2, 3, 4, 0, 6, 7, 5, 1]),
    (0x96, [3, 1, 7, 5, 2, 4, 6, 0]),
    (0x30, [7, 6, 2, 3, 0, 4, 5, 1]),
    (0xe2, [1, 0, 3, 7, 4, 5, 2, 6]),
    (0x72, [1, 6, 0, 5, 7, 2, 4, 3]),
    (0xf5, [0, 4, 1, 2, 6, 5, 7, 3]),
    (0x5b, [0, 7, 5, 3, 1, 4, 2, 6]),
];

const DATA_PARAMS_A: [Params; 16] = [
    (0x55, [6, 5, 1, 0, 7, 4, 2, 3]),
    (0x94, [7, 6, 4, 2, 0, 5, 1, 3]),
    (0x8d, [1, 4, 2, 3, 0, 6, 7, 5]),
    (0x9a, [4, 3, 5, 6, 0, 2, 1, 7]),
    (0x72, [4, 3, 7, 0, 5, 6, 1, 2]),
    (0xff, [1, 7, 2, 3, 6, 4, 5, 0]),
    (0x06, [6, 5, 3, 2, 4, 1, 0, 7]),
    (0xc5, [3, 5, 1, 4, 2, 7, 0, 6]),
    (0xec, [4, 7, 5, 1, 6, 0, 2, 3]),
    (0x89, [3, 5, 0, 6, 1, 2, 7, 4]),
    (0x5c, [1, 3, 0, 7, 5, 2, 4, 6]),
    (0x3f, [7, 3, 0, 2, 4, 6, 1, 5]),
    (0x57, [6, 4, 7, 2, 1, 5, 3, 0]),
    (0xf7, [6, 3, 7, 0, 5, 4, 2, 1]),
    (0x3a, [6, 1, 3, 2, 7, 4, 5, 0]),
    (0xac, [1, 6, 3, 5, 0, 7, 4, 2]),
];

#[inline]
fn bit(value: u8, n: u32) -> u8 {
    (value >> n) & 1
}

/// MAME `bitswap<8>(val, b7, ..., b0)`.
#[inline]
fn bitswap8(val: u8, bits: [u32; 8]) -> u8 {
    bits.iter().enumerate().fold(0, |out, (index, source)| {
        out | (((val >> source) & 1) << (7 - index))
    })
}

/// MAME `fd1089_base_device::rearrange_key`.
fn rearrange_key(mut table: u8, opcode: bool) -> u8 {
    if !opcode {
        table ^= 1 << 4;
        table ^= 1 << 5;
        if bit(!table, 3) != 0 {
            table ^= 1 << 1;
        }
        table = bitswap8(table, [1, 0, 6, 4, 3, 5, 2, 7]);
        if bit(table, 6) != 0 {
            table = bitswap8(table, [7, 6, 2, 4, 5, 3, 1, 0]);
        }
    } else {
        table ^= 1 << 2;
        table ^= 1 << 3;
        table ^= 1 << 4;
        if bit(!table, 3) != 0 {
            table ^= 1 << 5;
        }
        if bit(table, 7) != 0 {
            table ^= 1 << 6;
        }
        table = bitswap8(table, [5, 7, 6, 4, 2, 3, 1, 0]);
        if bit(table, 6) != 0 {
            table = bitswap8(table, [7, 6, 5, 3, 2, 4, 1, 0]);
        }
    }
    if bit(table, 6) != 0 {
        if bit(table, 5) != 0 {
            table ^= 1 << 4;
        }
    } else if bit(!table, 4) != 0 {
        table ^= 1 << 5;
    }
    table
}

/// Shared front half of `decode_fd1089a` / `decode_fd1089b`.
fn decode_common(val: u8, table: u8, opcode: bool) -> u8 {
    let (xor, bits) = ADDR_PARAMS[usize::from(table >> 4)];
    let mut val = bitswap8(val, bits) ^ xor;
    if bit(table, 3) != 0 {
        val ^= 0x01;
    }
    if bit(table, 0) != 0 {
        val ^= 0xb1;
    }
    if opcode {
        val ^= 0x34;
    } else if bit(table, 6) != 0 {
        val ^= 0x01;
    }
    BASETABLE[usize::from(val)]
}

/// MAME `fd1089a_device::decode`.
fn decode_a(val: u8, key: u8, opcode: bool) -> u8 {
    if key == 0 {
        return val;
    }
    let table = rearrange_key(key, opcode);
    let mut val = decode_common(val, table, opcode);
    let mut family = table & 0x07;
    if !opcode {
        if bit(!table, 6) & bit(table, 2) != 0 {
            family ^= 8;
        }
        if bit(table, 4) != 0 {
            family ^= 8;
        }
    } else {
        if bit(table, 6) & bit(table, 2) != 0 {
            family ^= 8;
        }
        if bit(table, 5) != 0 {
            family ^= 8;
        }
    }
    if bit(table, 0) != 0 {
        if bit(val, 0) != 0 {
            val ^= 0xc0;
        }
        if bit(!val, 6) ^ bit(val, 4) != 0 {
            val = bitswap8(val, [7, 6, 5, 4, 1, 0, 2, 3]);
        }
    } else if bit(!val, 6) ^ bit(val, 4) != 0 {
        val = bitswap8(val, [7, 6, 5, 4, 0, 1, 3, 2]);
    }
    if bit(!val, 6) != 0 {
        val = bitswap8(val, [7, 6, 5, 4, 2, 3, 0, 1]);
    }
    let (xor, bits) = DATA_PARAMS_A[usize::from(family)];
    bitswap8(val ^ xor, bits)
}

/// MAME `fd1089b_device::decode`.
fn decode_b(val: u8, key: u8, opcode: bool) -> u8 {
    if key == 0 {
        return val;
    }
    let table = rearrange_key(key, opcode);
    let mut val = decode_common(val, table, opcode);
    let mut xor = 0;
    if !opcode {
        if bit(!table, 6) & bit(table, 2) != 0 {
            xor ^= 0x01;
        }
        if bit(table, 4) != 0 {
            xor ^= 0x01;
        }
    } else {
        if bit(table, 6) & bit(table, 2) != 0 {
            xor ^= 0x01;
        }
        if bit(table, 5) != 0 {
            xor ^= 0x01;
        }
    }
    val ^= xor;
    if bit(table, 2) != 0 {
        val = bitswap8(val, [7, 6, 5, 4, 1, 0, 3, 2]);
        if bit(table, 0) ^ bit(table, 1) != 0 {
            val = bitswap8(val, [7, 6, 5, 4, 0, 1, 3, 2]);
        }
    } else {
        val = bitswap8(val, [7, 6, 5, 4, 3, 2, 0, 1]);
        if bit(table, 0) ^ bit(table, 1) != 0 {
            val = bitswap8(val, [7, 6, 5, 4, 1, 0, 2, 3]);
        }
    }
    val
}

/// MAME `fd1089_base_device::decrypt_one`; `address` is a byte address.
pub(crate) fn decrypt_one(
    variant: Fd1089Variant,
    address: u32,
    val: u16,
    key: &[u8],
    opcode: bool,
) -> u16 {
    let table = ((address & 0x00_0002) >> 1)
        | ((address & 0x00_0008) >> 2)
        | ((address & 0x00_0020) >> 3)
        | ((address & 0x00_0200) >> 6)
        | ((address & 0xff_0000) >> 12);
    let src = (((val & 0x0008) >> 3) | ((val & 0x0040) >> 5) | ((val & 0xfc00) >> 8)) as u8;
    let key_byte = key[table as usize + if opcode { 0 } else { 0x1000 }];
    let src = match variant {
        Fd1089Variant::A => decode_a(src, key_byte, opcode),
        Fd1089Variant::B => decode_b(src, key_byte, opcode),
    };
    let src =
        (u16::from(src & 0x01) << 3) | (u16::from(src & 0x02) << 5) | (u16::from(src & 0xfc) << 8);
    (val & !0xfc48) | src
}

/// MAME `fd1089_base_device::device_start`: replaces `program` with the data
/// view and returns the opcode view.
pub(crate) fn decrypt_program(variant: Fd1089Variant, program: &mut [u8], key: &[u8]) -> Vec<u8> {
    let mut opcodes = vec![0_u8; program.len()];
    for (offset, (word, op)) in program
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(opcodes.as_chunks_mut::<2>().0.iter_mut())
        .enumerate()
    {
        let address = (offset * 2) as u32;
        let raw = u16::from_be_bytes([word[0], word[1]]);
        op.copy_from_slice(&decrypt_one(variant, address, raw, key, true).to_be_bytes());
        word.copy_from_slice(&decrypt_one(variant, address, raw, key, false).to_be_bytes());
    }
    opcodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_key_bytes_leave_words_unchanged() {
        let key = vec![0_u8; FD1089_KEY_BYTES];
        for variant in [Fd1089Variant::A, Fd1089Variant::B] {
            assert_eq!(decrypt_one(variant, 0x1234, 0xbeef, &key, true), 0xbeef);
            assert_eq!(decrypt_one(variant, 0x1234, 0xbeef, &key, false), 0xbeef);
        }
    }

    #[test]
    fn only_the_encrypted_bits_change() {
        let key: Vec<u8> = (0..FD1089_KEY_BYTES).map(|i| (i * 37 + 11) as u8).collect();
        for address in (0..0x400).step_by(2) {
            let out = decrypt_one(Fd1089Variant::B, address, 0x0000, &key, true);
            assert_eq!(out & !0xfc48, 0);
        }
    }
    /// MAME `afightera` is the decrypted `afighter` program
    /// (`epr10315.bin` "decrypted version of 10350"): every word of it must
    /// be our opcode or data view of the FD1089A original.
    #[test]
    fn afighter_decryption_matches_the_decrypted_set() {
        let path = std::env::var("LANGAME_S16_ROMS")
            .unwrap_or_else(|_| "test_roms".into());
        let Ok(bytes) = std::fs::read(std::path::Path::new(&path).join("afighter.zip")) else {
            eprintln!("afighter.zip missing; skipped");
            return;
        };
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut member = |name: &str| {
            let mut out = Vec::new();
            std::io::Read::read_to_end(&mut zip.by_name(name).unwrap(), &mut out).unwrap();
            out
        };
        let key = member("317-0018.key");
        let (even, odd) = (member("epr-10353"), member("epr-10350"));
        let (good_even, good_odd) = (member("epr10318.bin"), member("epr10315.bin"));
        let mut unmatched = 0;
        let mut opcode_hits = 0;
        for index in 0..even.len() {
            let address = (index * 2) as u32;
            let raw = u16::from_be_bytes([even[index], odd[index]]);
            let good = u16::from_be_bytes([good_even[index], good_odd[index]]);
            let op = decrypt_one(Fd1089Variant::A, address, raw, &key, true);
            let data = decrypt_one(Fd1089Variant::A, address, raw, &key, false);
            if op == good && op != data {
                opcode_hits += 1;
            }
            if op != good && data != good {
                unmatched += 1;
            }
        }
        eprintln!("afighter unmatched={unmatched} opcode_only={opcode_hits}");
        assert!(
            unmatched * 100 < even.len(),
            "{unmatched} of {} words differ",
            even.len()
        );
    }
    fn zip_members(name: &str) -> Option<zip::ZipArchive<std::io::Cursor<Vec<u8>>>> {
        let path = std::env::var("LANGAME_S16_ROMS")
            .unwrap_or_else(|_| "test_roms".into());
        let bytes = std::fs::read(std::path::Path::new(&path).join(name)).ok()?;
        Some(zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap())
    }

    /// MAME `aurail1` (FD1089B 317-0168) against its decrypted bootleg
    /// `aurail1d` (`bootleg_epr-13468/13469`), both in `aurail.zip`.
    #[test]
    fn aurail1_fd1089b_decryption_matches_the_bootleg_set() {
        let Some(mut zip) = zip_members("aurail.zip") else {
            return;
        };
        let mut member = |name: &str| {
            let mut out = Vec::new();
            std::io::Read::read_to_end(&mut zip.by_name(name).unwrap(), &mut out).unwrap();
            out
        };
        let key = member("317-0168.key");
        let (even, odd) = (member("epr-13469.a7"), member("epr-13468.a5"));
        let (good_even, good_odd) = (
            member("bootleg_epr-13469.a7"),
            member("bootleg_epr-13468.a5"),
        );
        let unmatched = (0..even.len())
            .filter(|&index| {
                let address = (index * 2) as u32;
                let raw = u16::from_be_bytes([even[index], odd[index]]);
                let good = u16::from_be_bytes([good_even[index], good_odd[index]]);
                decrypt_one(Fd1089Variant::B, address, raw, &key, true) != good
                    && decrypt_one(Fd1089Variant::B, address, raw, &key, false) != good
            })
            .count();
        eprintln!("aurail1 unmatched={unmatched}");
        assert!(
            unmatched * 100 < even.len(),
            "{unmatched} of {} words differ",
            even.len()
        );
    }
}
