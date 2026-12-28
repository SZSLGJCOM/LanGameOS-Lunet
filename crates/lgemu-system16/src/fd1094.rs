//! Hitachi FD1094 opcode decryption, ported from MAME `fd1094.cpp`
//! (BSD-3-Clause, copyright-holders Nicola Salmoria, Andreas Naive, Charles
//! MacDonald, Aaron Giles).
//!
//! The FD1094 is a 68000 that decrypts every instruction-stream word with an
//! 8 KiB key and a state byte; data reads see the raw ROM. The state changes
//! on reset (`STATE_RESET`), on interrupt acknowledge (IRQ mode uses state
//! `key[0]`), on `RTE` (leave IRQ mode) and on `CMPI.L #$xxxxFFFF,D0`
//! (`change_state(imm >> 16)`). Like MAME's `fd1094_decryption_cache`, each
//! state's decrypted image is built once and kept.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, OnceLock};

pub(crate) const FD1094_KEY_BYTES: usize = 0x2000;
const STATE_RESET: u16 = 0x100;
const STATE_IRQ: u16 = 0x200;
const STATE_RTE: u16 = 0x300;
/// MAME `decrypted_opcodes_map`: 0x00000-0xfffff of the opcode space.
const OPCODE_SPACE_BYTES: u32 = 0x10_0000;

/// MAME `fd1094_device::s_masked_opcodes`: PC-relative opcodes the chip
/// replaces with 0xffff.
const MASKED_OPCODES: [u16; 387] = [
    0x013a, 0x033a, 0x053a, 0x073a, 0x083a, 0x093a, 0x0b3a, 0x0d3a, 0x0f3a, 0x103a, 0x10ba, 0x10fa,
    0x113a, 0x117a, 0x11ba, 0x11fa, 0x123a, 0x12ba, 0x12fa, 0x133a, 0x137a, 0x13ba, 0x13fa, 0x143a,
    0x14ba, 0x14fa, 0x153a, 0x157a, 0x15ba, 0x163a, 0x16ba, 0x16fa, 0x173a, 0x177a, 0x17ba, 0x183a,
    0x18ba, 0x18fa, 0x193a, 0x197a, 0x19ba, 0x1a3a, 0x1aba, 0x1afa, 0x1b3a, 0x1b7a, 0x1bba, 0x1c3a,
    0x1cba, 0x1cfa, 0x1d3a, 0x1d7a, 0x1dba, 0x1e3a, 0x1eba, 0x1efa, 0x1f3a, 0x1f7a, 0x1fba, 0x203a,
    0x207a, 0x20ba, 0x20fa, 0x213a, 0x217a, 0x21ba, 0x21fa, 0x223a, 0x227a, 0x22ba, 0x22fa, 0x233a,
    0x237a, 0x23ba, 0x23fa, 0x243a, 0x247a, 0x24ba, 0x24fa, 0x253a, 0x257a, 0x25ba, 0x263a, 0x267a,
    0x26ba, 0x26fa, 0x273a, 0x277a, 0x27ba, 0x283a, 0x287a, 0x28ba, 0x28fa, 0x293a, 0x297a, 0x29ba,
    0x2a3a, 0x2a7a, 0x2aba, 0x2afa, 0x2b3a, 0x2b7a, 0x2bba, 0x2c3a, 0x2c7a, 0x2cba, 0x2cfa, 0x2d3a,
    0x2d7a, 0x2dba, 0x2e3a, 0x2e7a, 0x2eba, 0x2efa, 0x2f3a, 0x2f7a, 0x2fba, 0x303a, 0x307a, 0x30ba,
    0x30fa, 0x313a, 0x317a, 0x31ba, 0x31fa, 0x323a, 0x327a, 0x32ba, 0x32fa, 0x333a, 0x337a, 0x33ba,
    0x33fa, 0x343a, 0x347a, 0x34ba, 0x34fa, 0x353a, 0x357a, 0x35ba, 0x363a, 0x367a, 0x36ba, 0x36fa,
    0x373a, 0x377a, 0x37ba, 0x383a, 0x387a, 0x38ba, 0x38fa, 0x393a, 0x397a, 0x39ba, 0x3a3a, 0x3a7a,
    0x3aba, 0x3afa, 0x3b3a, 0x3b7a, 0x3bba, 0x3c3a, 0x3c7a, 0x3cba, 0x3cfa, 0x3d3a, 0x3d7a, 0x3dba,
    0x3e3a, 0x3e7a, 0x3eba, 0x3efa, 0x3f3a, 0x3f7a, 0x3fba, 0x41ba, 0x43ba, 0x44fa, 0x45ba, 0x46fa,
    0x47ba, 0x49ba, 0x4bba, 0x4cba, 0x4cfa, 0x4dba, 0x4fba, 0x803a, 0x807a, 0x80ba, 0x80fa, 0x81fa,
    0x823a, 0x827a, 0x82ba, 0x82fa, 0x83fa, 0x843a, 0x847a, 0x84ba, 0x84fa, 0x85fa, 0x863a, 0x867a,
    0x86ba, 0x86fa, 0x87fa, 0x883a, 0x887a, 0x88ba, 0x88fa, 0x89fa, 0x8a3a, 0x8a7a, 0x8aba, 0x8afa,
    0x8bfa, 0x8c3a, 0x8c7a, 0x8cba, 0x8cfa, 0x8dfa, 0x8e3a, 0x8e7a, 0x8eba, 0x8efa, 0x8ffa, 0x903a,
    0x907a, 0x90ba, 0x90fa, 0x91fa, 0x923a, 0x927a, 0x92ba, 0x92fa, 0x93fa, 0x943a, 0x947a, 0x94ba,
    0x94fa, 0x95fa, 0x963a, 0x967a, 0x96ba, 0x96fa, 0x97fa, 0x983a, 0x987a, 0x98ba, 0x98fa, 0x99fa,
    0x9a3a, 0x9a7a, 0x9aba, 0x9afa, 0x9bfa, 0x9c3a, 0x9c7a, 0x9cba, 0x9cfa, 0x9dfa, 0x9e3a, 0x9e7a,
    0x9eba, 0x9efa, 0x9ffa, 0xb03a, 0xb07a, 0xb0ba, 0xb0fa, 0xb1fa, 0xb23a, 0xb27a, 0xb2ba, 0xb2fa,
    0xb3fa, 0xb43a, 0xb47a, 0xb4ba, 0xb4fa, 0xb5fa, 0xb63a, 0xb67a, 0xb6ba, 0xb6fa, 0xb7fa, 0xb83a,
    0xb87a, 0xb8ba, 0xb8fa, 0xb9fa, 0xba3a, 0xba7a, 0xbaba, 0xbafa, 0xbbfa, 0xbc3a, 0xbc7a, 0xbcba,
    0xbcfa, 0xbdfa, 0xbe3a, 0xbe7a, 0xbeba, 0xbefa, 0xbffa, 0xc03a, 0xc07a, 0xc0ba, 0xc0fa, 0xc1fa,
    0xc23a, 0xc27a, 0xc2ba, 0xc2fa, 0xc3fa, 0xc43a, 0xc47a, 0xc4ba, 0xc4fa, 0xc5fa, 0xc63a, 0xc67a,
    0xc6ba, 0xc6fa, 0xc7fa, 0xc83a, 0xc87a, 0xc8ba, 0xc8fa, 0xc9fa, 0xca3a, 0xca7a, 0xcaba, 0xcafa,
    0xcbfa, 0xcc3a, 0xcc7a, 0xccba, 0xccfa, 0xcdfa, 0xce3a, 0xce7a, 0xceba, 0xcefa, 0xcffa, 0xd03a,
    0xd07a, 0xd0ba, 0xd0fa, 0xd1fa, 0xd23a, 0xd27a, 0xd2ba, 0xd2fa, 0xd3fa, 0xd43a, 0xd47a, 0xd4ba,
    0xd4fa, 0xd5fa, 0xd63a, 0xd67a, 0xd6ba, 0xd6fa, 0xd7fa, 0xd83a, 0xd87a, 0xd8ba, 0xd8fa, 0xd9fa,
    0xda3a, 0xda7a, 0xdaba, 0xdafa, 0xdbfa, 0xdc3a, 0xdc7a, 0xdcba, 0xdcfa, 0xddfa, 0xde3a, 0xde7a,
    0xdeba, 0xdefa, 0xdffa,
];

/// MAME `m_masked_opcodes_lookup[2][65536 / 16]`.
fn masked_lookup() -> &'static [[u8; 4096]; 2] {
    static TABLE: OnceLock<Box<[[u8; 4096]; 2]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Box::new([[0_u8; 4096]; 2]);
        for opcode in MASKED_OPCODES {
            for row in table.iter_mut() {
                row[usize::from(opcode >> 4)] |= 1 << ((opcode >> 1) & 7);
            }
        }
        for opcode in (0..=0xffff_u32).step_by(2) {
            let opcode = opcode as u16;
            if (opcode & 0xff80) == 0x4e80
                || (opcode & 0xf0f8) == 0x50c8
                || (opcode & 0xf000) == 0x6000
            {
                table[1][usize::from(opcode >> 4)] |= 1 << ((opcode >> 1) & 7);
            }
        }
        table
    })
}

#[inline]
fn bit(value: u8, n: u32) -> u8 {
    (value >> n) & 1
}

/// MAME `bitswap<16>(val, b15, ..., b0)`.
#[inline]
fn bitswap(val: u16, bits: [u32; 16]) -> u16 {
    let mut out = 0;
    for (index, source) in bits.iter().enumerate() {
        out |= ((val >> source) & 1) << (15 - index);
    }
    out
}

/// MAME `fd1094_device::decrypt_one`; `address` is the word address.
pub(crate) fn decrypt_one(
    address: u32,
    val: u16,
    key: &[u8],
    state: u8,
    vector_fetch: bool,
) -> u16 {
    let mut val = val;
    let (mut gkey1, mut gkey2, mut gkey3) = (key[1], key[2], key[3]);
    if state & 0x01 != 0 {
        gkey1 ^= 0x04;
        gkey2 ^= 0x80;
        gkey3 ^= 0x80;
    }
    if state & 0x02 != 0 {
        gkey1 ^= 0x01;
        gkey2 ^= 0x10;
        gkey3 ^= 0x01;
    }
    if state & 0x04 != 0 {
        gkey1 ^= 0x80;
        gkey2 ^= 0x40;
        gkey3 ^= 0x04;
    }
    if state & 0x08 != 0 {
        gkey1 ^= 0x20;
        gkey2 ^= 0x02;
        gkey3 ^= 0x20;
    }
    if state & 0x10 != 0 {
        gkey1 ^= 0x02;
        gkey1 ^= 0x40;
        gkey2 ^= 0x08;
    }
    if state & 0x20 != 0 {
        gkey1 ^= 0x08;
        gkey3 ^= 0x08;
        gkey3 ^= 0x10;
    }
    if state & 0x40 != 0 {
        gkey1 ^= 0x10;
        gkey2 ^= 0x20;
        gkey2 ^= 0x04;
    }
    if state & 0x80 != 0 {
        gkey2 ^= 0x01;
        gkey3 ^= 0x02;
        gkey3 ^= 0x40;
    }

    let mainkey = if (address & 0x0ffc) == 0 && address >= 4 {
        key[((address & 0x1fff) | 0x1000) as usize]
    } else {
        key[(address & 0x1fff) as usize]
    };
    let mut key_f = if address & 0x1000 != 0 {
        bit(mainkey, 7)
    } else {
        bit(mainkey, 6)
    };

    if vector_fetch {
        if address <= 3 {
            gkey3 = 0;
        }
        if address <= 2 {
            gkey2 = 0;
        }
        if address <= 1 {
            gkey1 = 0;
            key_f = 0;
        }
    }

    let global_xor0 = 1 ^ bit(gkey1, 5);
    let global_xor1 = 1 ^ bit(gkey1, 2);
    let global_swap2 = 1 ^ bit(gkey1, 0);
    let global_swap0a = 1 ^ bit(gkey2, 5);
    let global_swap0b = 1 ^ bit(gkey2, 2);
    let global_swap3 = 1 ^ bit(gkey3, 6);
    let global_swap1 = 1 ^ bit(gkey3, 4);
    let global_swap4 = 1 ^ bit(gkey3, 2);

    let key_0a = bit(mainkey, 0) ^ bit(gkey3, 1);
    let key_0b = bit(mainkey, 0) ^ bit(gkey1, 7);
    let key_0c = bit(mainkey, 0) ^ bit(gkey1, 1);
    let key_1a = bit(mainkey, 1) ^ bit(gkey2, 7);
    let key_1b = bit(mainkey, 1) ^ bit(gkey1, 3);
    let key_2a = bit(mainkey, 2) ^ bit(gkey3, 7);
    let key_2b = bit(mainkey, 2) ^ bit(gkey1, 4);
    let key_3a = bit(mainkey, 3) ^ bit(gkey2, 0);
    let key_3b = bit(mainkey, 3) ^ bit(gkey3, 3);
    let key_4a = bit(mainkey, 4) ^ bit(gkey2, 3);
    let key_4b = bit(mainkey, 4) ^ bit(gkey3, 0);
    let key_5a = bit(mainkey, 5) ^ bit(gkey3, 5);
    let key_5b = bit(mainkey, 5) ^ bit(gkey1, 6);
    let key_6a = bit(mainkey, 6) ^ bit(gkey2, 1);
    let key_6b = bit(mainkey, 6) ^ bit(gkey2, 6);
    let key_7a = bit(mainkey, 7) ^ bit(gkey2, 4);

    if val & 0x8000 != 0 {
        val = bitswap(val, [15, 9, 10, 13, 3, 12, 0, 14, 6, 5, 2, 11, 8, 1, 4, 7]);
        if global_xor1 == 0 && val & 0x0800 == 0 {
            val ^= 0x3002;
        }
        if val & 0x0020 == 0 {
            val ^= 0x0044;
        }
        if key_1b == 0 && val & 0x0400 == 0 {
            val ^= 0x0890;
        }
        if global_swap2 == 0 && key_0c == 0 {
            val ^= 0x0308;
        }
        val ^= 0x6561;
        if key_2b == 0 {
            val = bitswap(val, [15, 10, 13, 12, 11, 14, 9, 8, 7, 6, 0, 4, 3, 2, 1, 5]);
        }
    }

    if val & 0x4000 != 0 {
        val = bitswap(val, [13, 14, 7, 0, 8, 6, 4, 2, 1, 15, 3, 11, 12, 10, 5, 9]);
        if global_xor0 == 0 && val & 0x0010 != 0 {
            val ^= 0x0468;
        }
        if key_3a == 0 && val & 0x0100 != 0 {
            val ^= 0x0081;
        }
        if key_6a == 0 && val & 0x0004 != 0 {
            val ^= 0x0100;
        }
        if key_5b == 0 && key_0b == 0 {
            val ^= 0x3012;
        }
        val ^= 0x3523;
        if global_swap0b == 0 {
            val = bitswap(val, [2, 14, 13, 12, 9, 10, 11, 8, 7, 6, 5, 4, 3, 15, 1, 0]);
        }
    }

    if val & 0x2000 != 0 {
        val = bitswap(val, [10, 2, 13, 7, 8, 0, 3, 14, 6, 15, 1, 11, 9, 4, 5, 12]);
        if key_4a == 0 && val & 0x0800 != 0 {
            val ^= 0x010c;
        }
        if key_1a == 0 && val & 0x0080 != 0 {
            val ^= 0x1000;
        }
        if key_7a == 0 && val & 0x0400 != 0 {
            val ^= 0x0a21;
        }
        if key_4b == 0 && key_0a == 0 {
            val ^= 0x0080;
        }
        if global_swap0a == 0 && key_6b == 0 {
            val ^= 0xc000;
        }
        val ^= 0x99a5;
        if key_5b == 0 {
            val = bitswap(val, [15, 14, 13, 12, 11, 1, 9, 8, 7, 10, 5, 6, 3, 2, 4, 0]);
        }
    }

    if val & 0xe000 != 0 {
        val = bitswap(val, [15, 13, 14, 5, 6, 0, 9, 10, 4, 11, 1, 2, 12, 3, 7, 8]);
        val ^= 0x17ff;
        if global_swap4 == 0 {
            val = bitswap(val, [15, 14, 13, 6, 11, 10, 9, 5, 7, 12, 8, 4, 3, 2, 1, 0]);
        }
        if global_swap3 == 0 {
            val = bitswap(val, [13, 15, 14, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
        }
        if global_swap2 == 0 {
            val = bitswap(val, [15, 14, 13, 12, 11, 2, 9, 8, 10, 6, 5, 4, 3, 0, 1, 7]);
        }
        if key_3b == 0 {
            val = bitswap(val, [15, 14, 13, 12, 11, 10, 4, 8, 7, 6, 5, 9, 1, 2, 3, 0]);
        }
        if key_2a == 0 {
            val = bitswap(val, [13, 14, 15, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
        }
        if global_swap1 == 0 {
            val = bitswap(val, [15, 14, 13, 12, 9, 8, 11, 10, 7, 6, 5, 4, 3, 2, 1, 0]);
        }
        if key_5a == 0 {
            val = bitswap(val, [15, 14, 13, 12, 11, 10, 9, 8, 4, 5, 7, 6, 3, 2, 1, 0]);
        }
        if global_swap0a == 0 {
            val = bitswap(val, [15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 0, 3, 2, 1]);
        }
    }

    val = bitswap(val, [12, 15, 14, 13, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
    if (val & 0xb080) == 0x8000 {
        val ^= 0x4000;
    }
    if (val & 0xf000) == 0xc000 {
        val ^= 0x0080;
    }
    if (val & 0xb100) == 0x0000 {
        val ^= 0x4000;
    }

    let lookup = masked_lookup();
    if (lookup[usize::from(key_f)][usize::from(val >> 4)] >> ((val >> 1) & 7)) & 1 != 0 {
        val = 0xffff;
    }
    val
}

/// Instruction-stream tracking needed to see `CMPI.L #imm,D0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PendingCompare {
    /// Address of the opcode word.
    opcode_address: u32,
    high: Option<u16>,
}

/// FD1094 CPU state plus its per-state decryption cache.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Fd1094 {
    #[serde(skip)]
    key: Arc<[u8]>,
    #[serde(skip)]
    rom: Arc<[u8]>,
    state: Cell<u8>,
    irq_mode: Cell<bool>,
    pending_compare: Cell<Option<PendingCompare>>,
    #[serde(skip)]
    cache: RefCell<Vec<Option<Arc<[u16]>>>>,
}

impl Fd1094 {
    pub(crate) fn new(key: &[u8], program_rom: Arc<[u8]>) -> Self {
        let chip = Self {
            key: Arc::from(key),
            rom: program_rom,
            state: Cell::new(0),
            irq_mode: Cell::new(false),
            pending_compare: Cell::new(None),
            cache: RefCell::new(vec![None; 256]),
        };
        chip.change_state(STATE_RESET);
        chip
    }

    /// Restores the ROM/key views skipped by serde from the live board.
    pub(crate) fn restore_media(&mut self, current: &Self) {
        self.key = current.key.clone();
        self.rom = current.rom.clone();
        self.cache = RefCell::new(vec![None; 256]);
    }

    /// MAME `fd1094_device::state()`.
    pub(crate) fn state(&self) -> u8 {
        if self.irq_mode.get() {
            self.key[0]
        } else {
            self.state.get()
        }
    }

    /// MAME `fd1094_device::change_state`.
    fn change_state(&self, new_state: u16) {
        match new_state & 0x300 {
            0x000 => self.state.set(new_state as u8),
            STATE_RESET => {
                self.state.set(new_state as u8);
                self.irq_mode.set(false);
            }
            STATE_IRQ => self.irq_mode.set(true),
            _ => self.irq_mode.set(false),
        }
    }

    /// MAME `device_reset`: back to the reset state.
    pub(crate) fn reset(&self) {
        self.pending_compare.set(None);
        self.change_state(STATE_RESET);
    }

    /// MAME `irq_callback`.
    pub(crate) fn acknowledge_interrupt(&self) {
        self.change_state(STATE_IRQ);
    }

    /// One word from the decrypted opcode space (MAME `decrypted_opcodes_map`,
    /// a 1 MiB bank of the current state's image, zero past the ROM).
    pub(crate) fn fetch(&self, address: u32) -> u16 {
        let address = address & 0x00ff_fffe;
        if address >= OPCODE_SPACE_BYTES {
            self.observe(address, 0);
            return 0;
        }
        self.fetch_mapped(address, address)
    }

    /// The 315-5195 may place either ROM bank anywhere in the 24-bit space.
    /// Its selected physical word supplies the data while the logical address
    /// drives the FD1094 key lines and the special reset-vector treatment.
    pub(crate) fn fetch_mapped(&self, address: u32, rom_offset: u32) -> u16 {
        let offset = rom_offset as usize;
        let word = if offset + 1 >= self.rom.len() {
            0
        } else if (address ^ rom_offset) & 0x3fff == 0 && (address < 8) == (rom_offset < 8) {
            // An aligned remap preserves all 13 word-address bits of the key.
            let state = self.state();
            let mut cache = self.cache.borrow_mut();
            let image = cache[usize::from(state)].get_or_insert_with(|| self.decrypt_image(state));
            image[offset / 2]
        } else {
            let raw = u16::from_be_bytes([self.rom[offset], self.rom[offset + 1]]);
            decrypt_one(address / 2, raw, &self.key, self.state(), address < 8)
        };
        self.observe(address, word);
        word
    }

    /// MAME `fd1094_device::decrypt` over the whole program ROM.
    fn decrypt_image(&self, state: u8) -> Arc<[u16]> {
        self.rom
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .map(|(index, pair)| {
                let offset = (index * 2) as u32;
                let raw = u16::from_be_bytes([pair[0], pair[1]]);
                decrypt_one(offset / 2, raw, &self.key, state, offset < 8)
            })
            .collect()
    }

    /// Follows the instruction stream for the `CMPI.L #imm,D0` and `RTE`
    /// callbacks MAME's 68000 core raises.
    fn observe(&self, address: u32, word: u16) {
        if let Some(pending) = self.pending_compare.get() {
            match pending.high {
                None if address == pending.opcode_address.wrapping_add(2) => {
                    self.pending_compare.set(Some(PendingCompare {
                        high: Some(word),
                        ..pending
                    }));
                    return;
                }
                Some(high) if address == pending.opcode_address.wrapping_add(4) => {
                    self.pending_compare.set(None);
                    if word == 0xffff {
                        self.change_state(high);
                    }
                    return;
                }
                _ => self.pending_compare.set(None),
            }
        }
        match word {
            0x0c80 => self.pending_compare.set(Some(PendingCompare {
                opcode_address: address,
                high: None,
            })),
            0x4e73 => self.change_state(STATE_RTE),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitswap_matches_mame_argument_order() {
        // bitswap<16>(v, 15..0) is the identity; reversing moves bit 0 to 15.
        let identity = [15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0];
        assert_eq!(bitswap(0x1234, identity), 0x1234);
        let reversed = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        assert_eq!(bitswap(0x0001, reversed), 0x8000);
    }

    #[test]
    fn checkpoint_shares_decrypted_images_but_owns_cpu_state_and_cache_slots() {
        let chip = Fd1094::new(&[0x34; FD1094_KEY_BYTES], Arc::from([0x23; 16]));
        let word = chip.fetch(0);
        let checkpoint = chip.clone();
        assert!(Arc::ptr_eq(&chip.rom, &checkpoint.rom));
        assert!(Arc::ptr_eq(
            chip.cache.borrow()[0].as_ref().unwrap(),
            checkpoint.cache.borrow()[0].as_ref().unwrap(),
        ));
        checkpoint.change_state(0x12);
        checkpoint.fetch(0);
        assert!(checkpoint.cache.borrow()[0x12].is_some());
        assert!(chip.cache.borrow()[0x12].is_none());
        assert_eq!(chip.state(), 0);
        assert_eq!(chip.fetch(0), word);
    }

    #[test]
    fn state_changes_follow_mame_change_state() {
        let mut key = vec![0_u8; FD1094_KEY_BYTES];
        key[0] = 0x5a;
        let chip = Fd1094::new(&key, Arc::from([0; 16]));
        assert_eq!(chip.state(), 0);
        chip.change_state(0x0012);
        assert_eq!(chip.state(), 0x12);
        chip.acknowledge_interrupt();
        assert_eq!(chip.state(), 0x5a);
        chip.change_state(STATE_RTE);
        assert_eq!(chip.state(), 0x12);
        chip.reset();
        assert_eq!(chip.state(), 0);
    }
    /// MAME ships `tetrisd` (the same program, decrypted by hand) inside the
    /// `tetris` zip as `bootleg_epr-12200/12201.rom`: every decrypted word
    /// must be either an unencrypted data word or our decryption under one
    /// of the states the game uses.
    #[test]
    fn tetris_decryption_matches_the_bootleg_decrypted_set() {
        let path = std::env::var("LANGAME_S16_ROMS")
            .unwrap_or_else(|_| "test_roms".into());
        let Ok(bytes) = std::fs::read(std::path::Path::new(&path).join("tetris.zip")) else {
            eprintln!("tetris.zip missing; skipped");
            return;
        };
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut member = |name: &str| {
            let mut out = Vec::new();
            std::io::Read::read_to_end(&mut zip.by_name(name).unwrap(), &mut out).unwrap();
            out
        };
        let (key, even, odd) = (
            member("317-0093.key"),
            member("epr-12201.rom"),
            member("epr-12200.rom"),
        );
        let (good_even, good_odd) = (
            member("bootleg_epr-12201.rom"),
            member("bootleg_epr-12200.rom"),
        );
        let mut by_state = [0_usize; 256];
        let mut unmatched = 0;
        for index in 0..even.len() {
            let raw = u16::from_be_bytes([even[index], odd[index]]);
            let good = u16::from_be_bytes([good_even[index], good_odd[index]]);
            let address = index as u32;
            if raw == good {
                // Data words are never encrypted.
                continue;
            }
            match (0..=255_u8)
                .find(|state| decrypt_one(address, raw, &key, *state, index < 4) == good)
            {
                Some(state) => by_state[usize::from(state)] += 1,
                None => unmatched += 1,
            }
        }
        let top: Vec<_> = by_state
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 100)
            .collect();
        eprintln!("unmatched={unmatched} states={top:?}");
        assert!(
            unmatched * 100 < even.len(),
            "{unmatched} of {} words match no state",
            even.len()
        );
    }
}
