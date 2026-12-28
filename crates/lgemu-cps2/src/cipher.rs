//! CPS-2 encrypted opcode preparation.
//!
//! Provenance is intentionally narrow. The algorithm and its fixed
//! substitution/bit-permutation parameters are implemented from the isolated
//! BSD-3-Clause file `src/mame/capcom/cps2crypt.cpp` at MAME commit
//! `dbc26ce206b0fbb866abced2d383c1076916f756`. That file credits Paul
//! Leaman, Andreas Naive, Nicola Salmoria, and Charles MacDonald. The local
//! authorization and source-file digest are recorded in
//! `contracts/arcade-bsd3-source-attribution-v1.json`.
//!
//! This is a standalone Rust implementation of the cipher only. It contains
//! no MAME runtime code, drivers, device tables, XML/hash data, ROM/key data,
//! or emulator-generated output vectors.

use crate::media::CPS2_KEY_BYTES;
use std::fmt::{self, Display, Formatter};

pub const CPS2_BSD3_FEISTEL_CIPHER_REVISION: &str = "cps2-bsd3-feistel";

/// Inclusive word-address interval in which CPS-2 transforms opcode fetches.
///
/// The range is derived solely from the supplied 20-byte key record. The data
/// view remains raw both inside and outside this interval; only the separately
/// prepared opcode view is transformed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2EncryptedOpcodeRange {
    first_word: u32,
    last_word_inclusive: u32,
}

impl Cps2EncryptedOpcodeRange {
    pub(crate) const fn new(first_word: u32, last_word_inclusive: u32) -> Self {
        Self {
            first_word,
            last_word_inclusive,
        }
    }

    pub const fn first_word(self) -> u32 {
        self.first_word
    }

    pub const fn last_word_inclusive(self) -> u32 {
        self.last_word_inclusive
    }

    const fn contains(self, word_address: u32) -> bool {
        word_address >= self.first_word && word_address <= self.last_word_inclusive
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cps2CipherError {
    OddProgramLength { bytes: usize },
}

impl Display for Cps2CipherError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::OddProgramLength { bytes } => write!(
                formatter,
                "CPS-2 encrypted opcode preparation requires an even program length; received {bytes} bytes"
            ),
        }
    }
}

impl std::error::Error for Cps2CipherError {}

#[derive(Debug)]
pub(crate) struct Cps2CipherResult {
    pub(crate) opcodes: Vec<u8>,
    pub(crate) encrypted_range: Cps2EncryptedOpcodeRange,
}

pub(crate) fn decrypt_opcodes(
    program_data: &[u8],
    key_bytes: &[u8; CPS2_KEY_BYTES],
) -> Result<Cps2CipherResult, Cps2CipherError> {
    if !program_data.len().is_multiple_of(2) {
        return Err(Cps2CipherError::OddProgramLength {
            bytes: program_data.len(),
        });
    }

    let decoded_key = decode_key_record(key_bytes);
    let address_network = compile_network(ADDRESS_NETWORK_SBOXES);
    let opcode_network = compile_network(OPCODE_NETWORK_SBOXES);
    let mut address_round_keys = expand_key(decoded_key.master_words, FIRST_KEY_EXPANSION_BITS);
    apply_first_network_key_extensions(&mut address_round_keys);

    let mut opcodes = program_data.to_vec();
    let word_count = program_data.len() / 2;
    for low_address in 0..=u16::MAX {
        let seed = run_feistel(
            low_address,
            ADDRESS_FEISTEL_GROUPS,
            &address_network,
            address_round_keys,
        );
        let mut second_master_words = expand_seed(seed);
        second_master_words[0] ^= decoded_key.master_words[0];
        second_master_words[1] ^= decoded_key.master_words[1];
        let mut opcode_round_keys = expand_key(second_master_words, SECOND_KEY_EXPANSION_BITS);
        apply_second_network_key_extensions(&mut opcode_round_keys);

        for word_address in (usize::from(low_address)..word_count).step_by(0x1_0000) {
            if !decoded_key.encrypted_range.contains(word_address as u32) {
                continue;
            }
            let byte_address = word_address * 2;
            // Main-CPU `WordSwap16` loads remain in the physical board data
            // view. Interpret that post-load word in its 68000 byte order so
            // the opcode preparation and the data-bus exception vectors are
            // derived from the same declared layout.
            let ciphertext = ciphertext_word_from_program_data(program_data, byte_address);
            let plaintext = run_feistel(
                ciphertext,
                OPCODE_FEISTEL_GROUPS,
                &opcode_network,
                opcode_round_keys,
            );
            opcodes[byte_address..byte_address + 2].copy_from_slice(&plaintext.to_be_bytes());
        }
    }

    Ok(Cps2CipherResult {
        opcodes,
        encrypted_range: decoded_key.encrypted_range,
    })
}

fn ciphertext_word_from_program_data(program_data: &[u8], byte_address: usize) -> u16 {
    u16::from_be_bytes([program_data[byte_address], program_data[byte_address + 1]])
}

struct DecodedKeyRecord {
    master_words: [u32; 2],
    encrypted_range: Cps2EncryptedOpcodeRange,
}

fn decode_key_record(key_bytes: &[u8; CPS2_KEY_BYTES]) -> DecodedKeyRecord {
    let mut decoded_words = [0_u16; 10];
    for destination_bit in 0..160_usize {
        let source_bit = (317_usize - destination_bit) % 160;
        let source_value = (key_bytes[source_bit / 8] >> ((source_bit ^ 7) & 7)) & 1;
        if source_value != 0 {
            decoded_words[destination_bit / 16] |= 1_u16 << (15 - (destination_bit % 16));
        }
    }

    let master_words = [
        (u32::from(decoded_words[0]) << 16) | u32::from(decoded_words[1]),
        (u32::from(decoded_words[2]) << 16) | u32::from(decoded_words[3]),
    ];
    let encrypted_range = if decoded_words[9] == u16::MAX {
        Cps2EncryptedOpcodeRange::new(0x00ff_0000 / 2, 0x00ff_ffff / 2)
    } else {
        let upper_byte = (((!u32::from(decoded_words[9]) & 0x03ff) << 14) | 0x3fff) + 1;
        Cps2EncryptedOpcodeRange::new(0, upper_byte / 2)
    };
    DecodedKeyRecord {
        master_words,
        encrypted_range,
    }
}

#[derive(Clone, Copy)]
struct FeistelGroups {
    left_output_bits: [u8; 8],
    right_output_bits: [u8; 8],
}

const ADDRESS_FEISTEL_GROUPS: FeistelGroups = FeistelGroups {
    left_output_bits: [10, 4, 6, 7, 2, 13, 15, 14],
    right_output_bits: [0, 1, 3, 5, 8, 9, 11, 12],
};

const OPCODE_FEISTEL_GROUPS: FeistelGroups = FeistelGroups {
    left_output_bits: [6, 0, 2, 13, 1, 4, 14, 7],
    right_output_bits: [3, 5, 9, 10, 8, 15, 12, 11],
};

fn run_feistel(
    value: u16,
    groups: FeistelGroups,
    network: &[[CompiledSbox; 4]; 4],
    round_keys: [u32; 4],
) -> u16 {
    let mut left = gather_bits(value, groups.right_output_bits);
    let mut right = gather_bits(value, groups.left_output_bits);
    left ^= apply_round(right, &network[0], round_keys[0]);
    right ^= apply_round(left, &network[1], round_keys[1]);
    left ^= apply_round(right, &network[2], round_keys[2]);
    right ^= apply_round(left, &network[3], round_keys[3]);
    scatter_bits(left, groups.left_output_bits) | scatter_bits(right, groups.right_output_bits)
}

fn gather_bits(value: u16, positions: [u8; 8]) -> u8 {
    let mut gathered = 0_u8;
    for (target_bit, source_bit) in positions.into_iter().enumerate() {
        gathered |= (((value >> source_bit) & 1) as u8) << target_bit;
    }
    gathered
}

fn scatter_bits(value: u8, positions: [u8; 8]) -> u16 {
    let mut scattered = 0_u16;
    for (source_bit, target_bit) in positions.into_iter().enumerate() {
        scattered |= u16::from((value >> source_bit) & 1) << target_bit;
    }
    scattered
}

fn apply_round(input: u8, sboxes: &[CompiledSbox; 4], round_key: u32) -> u8 {
    sboxes[0].apply(input, round_key)
        | sboxes[1].apply(input, round_key >> 6)
        | sboxes[2].apply(input, round_key >> 12)
        | sboxes[3].apply(input, round_key >> 18)
}

fn expand_key(master_words: [u32; 2], expansion_bits: [u8; 96]) -> [u32; 4] {
    let mut expanded = [0_u32; 4];
    for (destination_bit, source_bit) in expansion_bits.into_iter().enumerate() {
        let source_word = usize::from(source_bit / 32);
        let source_value = (master_words[source_word] >> (source_bit % 32)) & 1;
        expanded[destination_bit / 24] |= source_value << (destination_bit % 24);
    }
    expanded
}

fn expand_seed(seed: u16) -> [u32; 2] {
    let mut expanded = [0_u32; 2];
    for (destination_bit, source_bit) in SEED_EXPANSION_BITS.into_iter().enumerate() {
        let source_value = u32::from((seed >> source_bit) & 1);
        expanded[destination_bit / 32] |= source_value << (destination_bit % 32);
    }
    expanded
}

fn apply_first_network_key_extensions(round_keys: &mut [u32; 4]) {
    xor_bit_copy(&mut round_keys[0], 1, 4);
    xor_bit_copy(&mut round_keys[0], 2, 5);
    xor_bit_copy(&mut round_keys[0], 8, 11);
    xor_bit_copy(&mut round_keys[1], 0, 5);
    xor_bit_copy(&mut round_keys[1], 8, 11);
    xor_bit_copy(&mut round_keys[2], 1, 5);
    xor_bit_copy(&mut round_keys[2], 8, 11);
}

fn apply_second_network_key_extensions(round_keys: &mut [u32; 4]) {
    xor_bit_copy(&mut round_keys[0], 0, 5);
    xor_bit_copy(&mut round_keys[0], 6, 11);
    xor_bit_copy(&mut round_keys[1], 0, 5);
    xor_bit_copy(&mut round_keys[1], 1, 4);
    xor_bit_copy(&mut round_keys[2], 2, 5);
    xor_bit_copy(&mut round_keys[2], 3, 4);
    xor_bit_copy(&mut round_keys[2], 7, 11);
    xor_bit_copy(&mut round_keys[3], 1, 5);
}

fn xor_bit_copy(word: &mut u32, source_bit: u8, destination_bit: u8) {
    *word ^= ((*word >> source_bit) & 1) << destination_bit;
}

#[derive(Clone, Copy)]
struct SboxSpec {
    table: [u8; 64],
    input_bits: [i8; 6],
    output_bits: [u8; 2],
}

impl SboxSpec {
    const fn new(table: [u8; 64], input_bits: [i8; 6], output_bits: [u8; 2]) -> Self {
        Self {
            table,
            input_bits,
            output_bits,
        }
    }
}

#[derive(Clone, Copy)]
struct CompiledSbox {
    input_lookup: [u8; 256],
    output_lookup: [u8; 64],
}

impl CompiledSbox {
    fn compile(spec: SboxSpec) -> Self {
        let mut input_lookup = [0_u8; 256];
        for input in 0_u16..=u16::from(u8::MAX) {
            let mut selector = 0_u8;
            for (selector_bit, source_bit) in spec.input_bits.into_iter().enumerate() {
                if source_bit >= 0 {
                    selector |= (((input >> source_bit) & 1) as u8) << selector_bit;
                }
            }
            input_lookup[usize::from(input)] = selector;
        }

        let mut output_lookup = [0_u8; 64];
        for (selector, value) in spec.table.into_iter().enumerate() {
            let mut output = 0_u8;
            if value & 1 != 0 {
                output |= 1_u8 << spec.output_bits[0];
            }
            if value & 2 != 0 {
                output |= 1_u8 << spec.output_bits[1];
            }
            output_lookup[selector] = output;
        }
        Self {
            input_lookup,
            output_lookup,
        }
    }

    fn apply(self, input: u8, key_bits: u32) -> u8 {
        let selector = self.input_lookup[usize::from(input)] ^ ((key_bits & 0x3f) as u8);
        self.output_lookup[usize::from(selector)]
    }
}

fn compile_network(specs: [[SboxSpec; 4]; 4]) -> [[CompiledSbox; 4]; 4] {
    specs.map(|round| round.map(CompiledSbox::compile))
}

const FIRST_KEY_EXPANSION_BITS: [u8; 96] = [
    33, 58, 49, 36, 0, 31, 22, 30, 3, 16, 5, 53, 10, 41, 23, 19, 27, 39, 43, 6, 34, 12, 61, 21, 48,
    13, 32, 35, 6, 42, 43, 14, 21, 41, 52, 25, 18, 47, 46, 37, 57, 53, 20, 8, 55, 54, 59, 60, 27,
    33, 35, 18, 8, 15, 63, 1, 50, 44, 16, 46, 5, 4, 45, 51, 38, 25, 13, 11, 62, 29, 48, 2, 59, 61,
    62, 56, 51, 57, 54, 9, 24, 63, 22, 7, 26, 42, 45, 40, 23, 14, 2, 31, 52, 28, 44, 17,
];

const SECOND_KEY_EXPANSION_BITS: [u8; 96] = [
    34, 9, 32, 24, 44, 54, 38, 61, 47, 13, 28, 7, 29, 58, 18, 1, 20, 60, 15, 6, 11, 43, 39, 19, 63,
    23, 16, 62, 54, 40, 31, 3, 56, 61, 17, 25, 47, 38, 55, 57, 5, 4, 15, 42, 22, 7, 2, 19, 46, 37,
    29, 39, 12, 30, 49, 57, 31, 41, 26, 27, 24, 36, 11, 63, 33, 16, 56, 62, 48, 60, 59, 32, 12, 30,
    53, 48, 10, 0, 50, 35, 3, 59, 14, 49, 51, 45, 44, 2, 21, 33, 55, 52, 23, 28, 8, 26,
];

const SEED_EXPANSION_BITS: [u8; 64] = [
    5, 10, 14, 9, 4, 0, 15, 6, 1, 8, 3, 2, 12, 7, 13, 11, 5, 12, 7, 2, 13, 11, 9, 14, 4, 1, 6, 10,
    8, 0, 15, 3, 4, 10, 2, 0, 6, 9, 12, 1, 11, 7, 15, 8, 13, 5, 14, 3, 14, 11, 12, 7, 4, 5, 2, 10,
    1, 15, 0, 9, 8, 6, 13, 3,
];

const ADDRESS_NETWORK_SBOXES: [[SboxSpec; 4]; 4] = [
    [
        SboxSpec::new(
            [
                0, 2, 2, 0, 1, 0, 1, 1, 3, 2, 0, 3, 0, 3, 1, 2, 1, 1, 1, 2, 1, 3, 2, 2, 2, 3, 3, 2,
                1, 1, 1, 2, 2, 2, 0, 0, 3, 1, 3, 1, 1, 1, 3, 0, 0, 1, 0, 0, 1, 2, 2, 1, 2, 3, 2, 2,
                2, 3, 1, 3, 2, 0, 1, 3,
            ],
            [3, 4, 5, 6, -1, -1],
            [3, 6],
        ),
        SboxSpec::new(
            [
                3, 0, 2, 2, 2, 1, 1, 1, 1, 2, 1, 0, 0, 0, 2, 3, 2, 3, 1, 3, 0, 0, 0, 2, 1, 2, 2, 3,
                0, 3, 3, 3, 0, 1, 3, 2, 3, 3, 3, 1, 1, 1, 1, 2, 0, 1, 2, 1, 3, 2, 3, 1, 1, 3, 2, 2,
                2, 3, 1, 3, 2, 3, 0, 0,
            ],
            [0, 1, 2, 4, 7, -1],
            [2, 7],
        ),
        SboxSpec::new(
            [
                3, 0, 3, 1, 1, 0, 2, 2, 3, 1, 2, 0, 3, 3, 2, 3, 0, 1, 0, 1, 2, 3, 0, 2, 0, 2, 0, 1,
                0, 0, 1, 0, 2, 3, 1, 2, 1, 0, 2, 0, 2, 1, 0, 1, 0, 2, 1, 0, 3, 1, 2, 3, 1, 3, 1, 1,
                1, 2, 0, 2, 2, 0, 0, 0,
            ],
            [0, 1, 2, 3, 6, 7],
            [0, 1],
        ),
        SboxSpec::new(
            [
                3, 2, 0, 3, 0, 2, 2, 1, 1, 2, 3, 2, 1, 3, 2, 1, 2, 2, 1, 3, 3, 2, 1, 0, 1, 0, 1, 3,
                0, 0, 0, 2, 2, 1, 0, 1, 0, 1, 0, 1, 3, 1, 1, 2, 2, 3, 2, 0, 3, 3, 2, 0, 2, 1, 3, 3,
                0, 0, 3, 0, 1, 1, 3, 3,
            ],
            [0, 1, 3, 5, 6, 7],
            [4, 5],
        ),
    ],
    [
        SboxSpec::new(
            [
                3, 3, 2, 0, 3, 0, 3, 1, 0, 3, 0, 1, 0, 2, 1, 3, 1, 3, 0, 3, 3, 1, 3, 3, 3, 2, 3, 2,
                2, 3, 1, 2, 0, 2, 2, 1, 0, 1, 2, 0, 3, 3, 0, 1, 3, 2, 1, 2, 3, 0, 1, 3, 0, 1, 2, 2,
                1, 2, 1, 2, 0, 1, 3, 0,
            ],
            [0, 1, 2, 3, 6, -1],
            [1, 6],
        ),
        SboxSpec::new(
            [
                1, 2, 3, 2, 1, 3, 0, 1, 1, 0, 2, 0, 0, 2, 3, 2, 3, 3, 0, 1, 2, 2, 1, 0, 1, 0, 1, 2,
                3, 2, 1, 3, 2, 2, 2, 0, 1, 0, 2, 3, 2, 1, 2, 1, 2, 1, 0, 3, 0, 1, 2, 3, 1, 2, 1, 3,
                2, 0, 3, 2, 3, 0, 2, 0,
            ],
            [2, 4, 5, 6, 7, -1],
            [5, 7],
        ),
        SboxSpec::new(
            [
                0, 1, 0, 2, 1, 1, 0, 1, 0, 2, 2, 2, 1, 3, 0, 0, 1, 1, 3, 1, 2, 2, 2, 3, 1, 0, 3, 3,
                3, 2, 2, 2, 1, 1, 3, 0, 3, 1, 3, 0, 1, 3, 3, 2, 1, 1, 0, 0, 1, 2, 2, 2, 1, 1, 1, 2,
                2, 0, 0, 3, 2, 3, 1, 3,
            ],
            [1, 2, 3, 4, 5, 7],
            [0, 3],
        ),
        SboxSpec::new(
            [
                2, 1, 0, 3, 3, 3, 2, 0, 1, 2, 1, 1, 1, 0, 3, 1, 1, 3, 3, 0, 1, 2, 1, 0, 0, 0, 3, 0,
                3, 0, 3, 0, 1, 3, 3, 3, 0, 3, 2, 0, 2, 1, 2, 2, 2, 1, 1, 3, 0, 1, 0, 1, 0, 1, 1, 1,
                1, 3, 1, 0, 1, 2, 3, 3,
            ],
            [0, 1, 3, 4, 6, 7],
            [2, 4],
        ),
    ],
    [
        SboxSpec::new(
            [
                0, 0, 0, 3, 3, 1, 1, 0, 2, 0, 2, 0, 0, 0, 3, 2, 0, 1, 2, 3, 2, 2, 1, 0, 3, 0, 0, 0,
                0, 0, 2, 3, 3, 0, 0, 1, 1, 2, 3, 3, 0, 1, 3, 2, 0, 1, 3, 3, 2, 0, 0, 1, 0, 2, 0, 0,
                0, 3, 1, 3, 3, 3, 3, 3,
            ],
            [0, 1, 5, 6, 7, -1],
            [0, 5],
        ),
        SboxSpec::new(
            [
                2, 3, 2, 3, 0, 2, 3, 0, 2, 2, 3, 0, 3, 2, 0, 2, 1, 0, 2, 3, 1, 1, 1, 0, 0, 1, 0, 2,
                1, 2, 2, 1, 3, 0, 2, 1, 2, 3, 3, 0, 3, 2, 3, 1, 0, 2, 1, 0, 1, 2, 2, 3, 0, 2, 1, 3,
                1, 3, 0, 2, 1, 1, 1, 3,
            ],
            [2, 3, 4, 6, 7, -1],
            [6, 7],
        ),
        SboxSpec::new(
            [
                3, 0, 2, 1, 1, 3, 1, 2, 2, 1, 2, 2, 2, 0, 0, 1, 2, 3, 1, 0, 2, 0, 0, 2, 3, 1, 2, 0,
                0, 0, 3, 0, 2, 1, 1, 2, 0, 0, 1, 2, 3, 1, 1, 2, 0, 1, 3, 0, 3, 1, 1, 0, 0, 2, 3, 0,
                0, 0, 0, 3, 2, 0, 0, 0,
            ],
            [0, 2, 3, 4, 5, 6],
            [1, 4],
        ),
        SboxSpec::new(
            [
                0, 1, 0, 0, 2, 1, 3, 2, 3, 3, 2, 1, 0, 1, 1, 1, 1, 1, 0, 3, 3, 1, 1, 0, 0, 2, 2, 1,
                0, 3, 3, 2, 1, 3, 3, 0, 3, 0, 2, 1, 1, 2, 3, 2, 2, 2, 1, 0, 0, 3, 3, 3, 2, 2, 3, 1,
                0, 2, 3, 0, 3, 1, 1, 0,
            ],
            [0, 1, 2, 3, 5, 7],
            [2, 3],
        ),
    ],
    [
        SboxSpec::new(
            [
                1, 1, 1, 1, 1, 0, 1, 3, 3, 2, 3, 0, 1, 2, 0, 2, 3, 3, 0, 1, 2, 1, 2, 3, 0, 3, 2, 3,
                2, 0, 1, 2, 0, 1, 0, 3, 2, 1, 3, 2, 3, 1, 2, 3, 2, 0, 1, 2, 2, 0, 0, 0, 2, 1, 3, 0,
                3, 1, 3, 0, 1, 3, 3, 0,
            ],
            [1, 2, 3, 4, 5, 7],
            [0, 4],
        ),
        SboxSpec::new(
            [
                3, 0, 0, 0, 0, 1, 0, 2, 3, 3, 1, 3, 0, 3, 1, 2, 2, 2, 3, 1, 0, 0, 2, 0, 1, 0, 2, 2,
                3, 3, 0, 0, 1, 1, 3, 0, 2, 3, 0, 3, 0, 3, 0, 2, 0, 2, 0, 1, 0, 3, 0, 1, 3, 1, 1, 0,
                0, 1, 3, 3, 2, 2, 1, 0,
            ],
            [0, 1, 2, 3, 5, 6],
            [1, 3],
        ),
        SboxSpec::new(
            [
                0, 1, 1, 2, 0, 1, 3, 1, 2, 0, 3, 2, 0, 0, 3, 0, 3, 0, 1, 2, 2, 3, 3, 2, 3, 2, 0, 1,
                0, 0, 1, 0, 3, 0, 2, 3, 0, 2, 2, 2, 1, 1, 0, 2, 2, 0, 0, 1, 2, 1, 1, 1, 2, 3, 0, 3,
                1, 2, 3, 3, 1, 1, 3, 0,
            ],
            [0, 2, 4, 5, 6, 7],
            [2, 6],
        ),
        SboxSpec::new(
            [
                0, 1, 2, 2, 0, 1, 0, 3, 2, 2, 1, 1, 3, 2, 0, 2, 0, 1, 3, 3, 0, 2, 2, 3, 3, 2, 0, 0,
                2, 1, 3, 3, 1, 1, 1, 3, 1, 2, 1, 1, 0, 3, 3, 2, 3, 2, 3, 0, 3, 1, 0, 0, 3, 0, 0, 0,
                2, 2, 2, 1, 2, 3, 0, 0,
            ],
            [0, 1, 3, 4, 6, 7],
            [5, 7],
        ),
    ],
];

const OPCODE_NETWORK_SBOXES: [[SboxSpec; 4]; 4] = [
    [
        SboxSpec::new(
            [
                2, 0, 2, 0, 3, 0, 0, 3, 1, 1, 0, 1, 3, 2, 0, 1, 2, 0, 1, 2, 0, 2, 0, 2, 2, 2, 3, 0,
                2, 1, 3, 0, 0, 1, 0, 1, 2, 2, 3, 3, 0, 3, 0, 2, 3, 0, 1, 2, 1, 1, 0, 2, 0, 3, 1, 1,
                2, 2, 1, 3, 1, 1, 3, 1,
            ],
            [0, 3, 4, 5, 7, -1],
            [6, 7],
        ),
        SboxSpec::new(
            [
                1, 1, 0, 3, 0, 2, 0, 1, 3, 0, 2, 0, 1, 1, 0, 0, 1, 3, 2, 2, 0, 2, 2, 2, 2, 0, 1, 3,
                3, 3, 1, 1, 1, 3, 1, 3, 2, 2, 2, 2, 2, 2, 0, 1, 0, 1, 1, 2, 3, 1, 1, 2, 0, 3, 3, 3,
                2, 2, 3, 1, 1, 1, 3, 0,
            ],
            [1, 2, 3, 4, 6, -1],
            [3, 5],
        ),
        SboxSpec::new(
            [
                1, 0, 2, 2, 3, 3, 3, 3, 1, 2, 2, 1, 0, 1, 2, 1, 1, 2, 3, 1, 2, 0, 0, 1, 2, 3, 1, 2,
                0, 0, 0, 2, 2, 0, 1, 1, 0, 0, 2, 0, 0, 0, 2, 3, 2, 3, 0, 1, 3, 0, 0, 0, 2, 3, 2, 0,
                1, 3, 2, 1, 3, 1, 1, 3,
            ],
            [1, 2, 4, 5, 6, 7],
            [1, 4],
        ),
        SboxSpec::new(
            [
                1, 3, 3, 0, 3, 2, 3, 1, 3, 2, 1, 1, 3, 3, 2, 1, 2, 3, 0, 3, 1, 0, 0, 2, 3, 0, 0, 0,
                3, 3, 0, 1, 2, 3, 0, 0, 0, 1, 2, 1, 3, 0, 0, 1, 0, 2, 2, 2, 3, 3, 1, 2, 1, 3, 0, 0,
                0, 3, 0, 1, 3, 2, 2, 0,
            ],
            [0, 2, 3, 5, 6, 7],
            [0, 2],
        ),
    ],
    [
        SboxSpec::new(
            [
                3, 1, 3, 0, 3, 0, 3, 1, 3, 0, 0, 1, 1, 3, 0, 3, 1, 1, 0, 1, 2, 3, 2, 3, 3, 1, 2, 2,
                2, 0, 2, 3, 2, 2, 2, 1, 1, 3, 3, 0, 3, 1, 2, 1, 1, 1, 0, 2, 0, 3, 3, 0, 0, 2, 0, 0,
                1, 1, 2, 1, 2, 1, 1, 0,
            ],
            [0, 2, 4, 6, -1, -1],
            [4, 6],
        ),
        SboxSpec::new(
            [
                0, 3, 0, 3, 3, 2, 1, 2, 3, 1, 1, 1, 2, 0, 2, 3, 0, 3, 1, 2, 2, 1, 3, 3, 3, 2, 1, 2,
                2, 0, 1, 0, 2, 3, 0, 1, 2, 0, 1, 1, 2, 0, 2, 1, 2, 0, 2, 3, 3, 1, 0, 2, 3, 3, 0, 3,
                1, 1, 3, 0, 0, 1, 2, 0,
            ],
            [1, 3, 4, 5, 6, 7],
            [0, 3],
        ),
        SboxSpec::new(
            [
                0, 0, 2, 1, 3, 2, 1, 0, 1, 2, 2, 2, 1, 1, 0, 3, 1, 2, 2, 3, 2, 1, 1, 0, 3, 0, 0, 1,
                1, 2, 3, 1, 3, 3, 2, 2, 1, 0, 1, 1, 1, 2, 0, 1, 2, 3, 0, 3, 3, 0, 3, 2, 2, 0, 2, 2,
                1, 2, 3, 2, 1, 0, 2, 1,
            ],
            [0, 1, 3, 4, 5, 7],
            [1, 7],
        ),
        SboxSpec::new(
            [
                0, 2, 1, 2, 0, 2, 2, 0, 1, 3, 2, 0, 3, 2, 3, 0, 3, 3, 2, 3, 1, 2, 3, 1, 2, 2, 0, 0,
                2, 2, 1, 2, 2, 3, 3, 3, 1, 1, 0, 0, 0, 3, 2, 0, 3, 2, 3, 1, 1, 1, 1, 0, 1, 0, 1, 3,
                0, 0, 1, 2, 2, 3, 2, 0,
            ],
            [1, 2, 3, 5, 6, 7],
            [2, 5],
        ),
    ],
    [
        SboxSpec::new(
            [
                2, 1, 2, 1, 2, 3, 1, 3, 2, 2, 1, 3, 3, 0, 0, 1, 0, 2, 0, 3, 3, 1, 0, 0, 1, 1, 0, 2,
                3, 2, 1, 2, 1, 1, 2, 1, 1, 3, 2, 2, 0, 2, 2, 3, 3, 3, 2, 0, 0, 0, 0, 0, 3, 3, 3, 0,
                1, 2, 1, 0, 2, 3, 3, 1,
            ],
            [2, 3, 4, 6, -1, -1],
            [3, 5],
        ),
        SboxSpec::new(
            [
                3, 2, 3, 3, 1, 0, 3, 0, 2, 0, 1, 1, 1, 0, 3, 0, 3, 1, 3, 1, 0, 1, 2, 3, 2, 2, 3, 2,
                0, 1, 1, 2, 3, 0, 0, 2, 1, 0, 0, 2, 2, 0, 1, 0, 0, 2, 0, 0, 1, 3, 1, 3, 2, 0, 3, 3,
                1, 0, 2, 2, 2, 3, 0, 0,
            ],
            [0, 1, 3, 5, 7, -1],
            [0, 2],
        ),
        SboxSpec::new(
            [
                2, 2, 1, 0, 2, 3, 3, 0, 0, 0, 1, 3, 1, 2, 3, 2, 2, 3, 1, 3, 0, 3, 0, 3, 3, 2, 2, 1,
                0, 0, 0, 2, 1, 2, 2, 2, 0, 0, 1, 2, 0, 1, 3, 0, 2, 3, 2, 1, 3, 2, 2, 2, 3, 1, 3, 0,
                2, 0, 2, 1, 0, 3, 3, 1,
            ],
            [0, 1, 2, 3, 5, 7],
            [1, 6],
        ),
        SboxSpec::new(
            [
                1, 2, 3, 2, 0, 2, 1, 3, 3, 1, 0, 1, 1, 2, 2, 0, 0, 1, 1, 1, 2, 1, 1, 2, 0, 1, 3, 3,
                1, 1, 1, 2, 3, 3, 1, 0, 2, 1, 1, 1, 2, 1, 0, 0, 2, 2, 3, 2, 3, 2, 2, 0, 2, 2, 3, 3,
                0, 2, 3, 0, 2, 2, 1, 1,
            ],
            [0, 2, 4, 5, 6, 7],
            [4, 7],
        ),
    ],
    [
        SboxSpec::new(
            [
                2, 0, 1, 1, 2, 1, 3, 3, 1, 1, 1, 2, 0, 1, 0, 2, 0, 1, 2, 0, 2, 3, 0, 2, 3, 3, 2, 2,
                3, 2, 0, 1, 3, 0, 2, 0, 2, 3, 1, 3, 2, 0, 0, 1, 1, 2, 3, 1, 1, 1, 0, 1, 2, 0, 3, 3,
                1, 1, 1, 3, 3, 1, 1, 0,
            ],
            [0, 1, 3, 6, 7, -1],
            [0, 3],
        ),
        SboxSpec::new(
            [
                1, 2, 2, 1, 0, 3, 3, 1, 0, 2, 2, 2, 1, 0, 1, 0, 1, 1, 0, 1, 0, 2, 1, 0, 2, 1, 0, 2,
                3, 2, 3, 3, 2, 2, 1, 2, 2, 3, 1, 3, 3, 3, 0, 1, 0, 1, 3, 0, 0, 0, 1, 2, 0, 3, 3, 2,
                3, 2, 1, 3, 2, 1, 0, 2,
            ],
            [0, 1, 2, 4, 5, 6],
            [4, 7],
        ),
        SboxSpec::new(
            [
                2, 3, 2, 1, 3, 2, 3, 0, 0, 2, 1, 1, 0, 0, 3, 2, 3, 1, 0, 1, 2, 2, 2, 1, 3, 2, 2, 1,
                0, 2, 1, 2, 0, 3, 1, 0, 0, 3, 1, 1, 3, 3, 2, 0, 1, 0, 1, 3, 0, 0, 1, 2, 1, 2, 3, 2,
                1, 0, 0, 3, 2, 1, 1, 3,
            ],
            [0, 2, 3, 4, 5, 7],
            [1, 2],
        ),
        SboxSpec::new(
            [
                2, 0, 0, 3, 2, 2, 2, 1, 3, 3, 1, 1, 2, 0, 0, 3, 1, 0, 3, 2, 1, 0, 2, 0, 3, 2, 2, 3,
                2, 0, 3, 0, 1, 3, 0, 2, 2, 1, 3, 3, 0, 1, 0, 3, 1, 1, 3, 2, 0, 3, 0, 2, 3, 2, 1, 3,
                2, 3, 0, 0, 1, 3, 2, 1,
            ],
            [2, 3, 4, 5, 6, 7],
            [5, 6],
        ),
    ],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_key_selects_the_normal_encrypted_window() {
        let decoded = decode_key_record(&[0; CPS2_KEY_BYTES]);

        assert_eq!(decoded.master_words, [0, 0]);
        assert_eq!(decoded.encrypted_range.first_word(), 0);
        assert_eq!(decoded.encrypted_range.last_word_inclusive(), 0x80_0000);
    }

    #[test]
    fn all_one_key_selects_the_dead_board_window() {
        let decoded = decode_key_record(&[u8::MAX; CPS2_KEY_BYTES]);

        assert_eq!(decoded.encrypted_range.first_word(), 0x7f_8000);
        assert_eq!(decoded.encrypted_range.last_word_inclusive(), 0x7f_ffff);
    }

    #[test]
    fn decryptor_rejects_an_odd_program_image_before_preparing_any_view() {
        let error = decrypt_opcodes(&[0x12, 0x34, 0x56], &[0; CPS2_KEY_BYTES]).unwrap_err();

        assert_eq!(error, Cps2CipherError::OddProgramLength { bytes: 3 });
    }

    #[test]
    fn cipher_reads_word_swapped_and_direct_program_data_as_68000_words() {
        assert_eq!(ciphertext_word_from_program_data(&[0x34, 0x12], 0), 0x3412);
        assert_eq!(ciphertext_word_from_program_data(&[0x12, 0x34], 0), 0x1234);
    }
}
