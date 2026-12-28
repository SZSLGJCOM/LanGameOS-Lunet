use super::{CPS3_CHARACTER_RAM_BYTE_LEN, Cps3PpuError};

const CHARACTER_DMA_COMMAND_WORD_LIMIT: u32 = 0x1000;
const CHARACTER_DMA_COMMAND_RECORD_LIMIT: usize =
    (CHARACTER_DMA_COMMAND_WORD_LIMIT as usize).div_ceil(3);
const CHARACTER_DMA_MAX_GRAPHICS_READS: u32 = 0x0100_0000;
const CHARACTER_DMA_MAX_OUTPUT_BYTES: u64 = 0x0100_0000;
const CHARACTER_DMA_ADDRESS_MASK: u32 = 0x007f_ffff;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3CharacterDmaRequest {
    pub(crate) list_word_address: u32,
}

pub(crate) struct Cps3CharacterDmaExecution {
    pub(crate) current_table_address: Option<u32>,
}

const JOURNAL_PAGE_BYTES: usize = 0x1000;
const JOURNAL_PAGE_COUNT: usize = CPS3_CHARACTER_RAM_BYTE_LEN / JOURNAL_PAGE_BYTES;

/// Writes character RAM in place, saving each 4 KiB page before its first write.
///
/// A failed DMA restores the saved pages, so character RAM stays exactly as it was (the same
/// all-or-nothing contract as the former full staging copy) while a successful DMA only pays
/// for the pages it touches instead of allocating and copying all 8 MiB per trigger.
struct CharacterRamWriter<'a> {
    ram: &'a mut [u8],
    saved: [u64; JOURNAL_PAGE_COUNT / 64],
    pages: Vec<usize>,
    bytes: Vec<u8>,
}

impl<'a> CharacterRamWriter<'a> {
    fn new(ram: &'a mut [u8]) -> Self {
        debug_assert_eq!(ram.len(), CPS3_CHARACTER_RAM_BYTE_LEN);
        Self {
            ram,
            saved: [0; JOURNAL_PAGE_COUNT / 64],
            pages: Vec::new(),
            bytes: Vec::new(),
        }
    }

    /// Writes `value` to `count` consecutive logical addresses from `destination`, each masked
    /// to the 8 MiB character RAM exactly as single-byte writes would be.
    #[inline]
    fn fill(&mut self, destination: u32, count: u32, value: u8) -> Result<(), Cps3PpuError> {
        let mut index = (destination & CHARACTER_DMA_ADDRESS_MASK) as usize;
        if count == 1 {
            // Most decoded tokens are single bytes; skip the range and memset machinery.
            self.journal_range(index, 1)?;
            self.ram[index] = value;
            return Ok(());
        }
        let mut remaining = count as usize;
        while remaining != 0 {
            let len = remaining.min(CPS3_CHARACTER_RAM_BYTE_LEN - index);
            self.journal_range(index, len)?;
            self.ram[index..index + len].fill(value);
            remaining -= len;
            index = 0;
        }
        Ok(())
    }

    #[inline]
    fn journal_range(&mut self, start: usize, len: usize) -> Result<(), Cps3PpuError> {
        for page in start / JOURNAL_PAGE_BYTES..=(start + len - 1) / JOURNAL_PAGE_BYTES {
            let bit = 1_u64 << (page % 64);
            if self.saved[page / 64] & bit == 0 {
                self.save_page(page)?;
                self.saved[page / 64] |= bit;
            }
        }
        Ok(())
    }

    #[cold]
    fn save_page(&mut self, page: usize) -> Result<(), Cps3PpuError> {
        let byte_len = self.bytes.len() + JOURNAL_PAGE_BYTES;
        let allocation_failed = || Cps3PpuError::CharacterDmaStagingAllocationFailed { byte_len };
        self.pages.try_reserve(1).map_err(|_| allocation_failed())?;
        self.bytes
            .try_reserve(JOURNAL_PAGE_BYTES)
            .map_err(|_| allocation_failed())?;
        let start = page * JOURNAL_PAGE_BYTES;
        self.pages.push(page);
        self.bytes
            .extend_from_slice(&self.ram[start..start + JOURNAL_PAGE_BYTES]);
        Ok(())
    }

    fn restore(self) {
        for (page, saved) in self
            .pages
            .iter()
            .zip(self.bytes.as_chunks::<JOURNAL_PAGE_BYTES>().0)
        {
            let start = page * JOURNAL_PAGE_BYTES;
            self.ram[start..start + JOURNAL_PAGE_BYTES].copy_from_slice(saved);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct CharacterDmaCommand {
    record_index: u16,
    kind: u8,
    source: u32,
    destination: u32,
    output_byte_len: u32,
}

/// Runs one character-DMA command list in place; on error character RAM is left unchanged.
pub(crate) fn execute_character_dma<F>(
    character_ram: &mut [u8],
    request: Cps3CharacterDmaRequest,
    initial_table_address: Option<u32>,
    read_graphics: F,
) -> Result<Cps3CharacterDmaExecution, Cps3PpuError>
where
    F: FnMut(u32) -> Option<u8>,
{
    let commands = parse_commands(character_ram, request)?;
    let mut staging = CharacterRamWriter::new(character_ram);
    match run_commands(
        &mut staging,
        &commands,
        initial_table_address,
        read_graphics,
    ) {
        Ok(current_table_address) => Ok(Cps3CharacterDmaExecution {
            current_table_address,
        }),
        Err(error) => {
            staging.restore();
            Err(error)
        }
    }
}

fn run_commands<F>(
    staging: &mut CharacterRamWriter<'_>,
    commands: &[CharacterDmaCommand],
    initial_table_address: Option<u32>,
    read_graphics: F,
) -> Result<Option<u32>, Cps3PpuError>
where
    F: FnMut(u32) -> Option<u8>,
{
    let mut graphics = GraphicsReader {
        read: read_graphics,
        reads: 0,
    };
    let mut current_table_address = initial_table_address;
    let mut total_output_bytes = 0_u64;
    for &command in commands {
        match command.kind {
            4 => current_table_address = Some(command.source),
            0 => execute_raw_command(staging, command, &mut graphics, &mut total_output_bytes)?,
            2 => execute_six_bit_command(
                staging,
                command,
                current_table_address,
                &mut graphics,
                &mut total_output_bytes,
            )?,
            3 => execute_eight_bit_command(
                staging,
                command,
                current_table_address,
                &mut graphics,
                &mut total_output_bytes,
            )?,
            _ => unreachable!("command parser rejects unsupported character-DMA commands"),
        }
    }

    Ok(current_table_address)
}

fn parse_commands(
    character_ram: &[u8],
    request: Cps3CharacterDmaRequest,
) -> Result<Vec<CharacterDmaCommand>, Cps3PpuError> {
    let mut commands = Vec::new();
    commands
        .try_reserve_exact(CHARACTER_DMA_COMMAND_RECORD_LIMIT)
        .map_err(|_| Cps3PpuError::CharacterDmaCommandAllocationFailed {
            record_limit: CHARACTER_DMA_COMMAND_RECORD_LIMIT as u16,
        })?;
    let mut declared_output_bytes = 0_u64;

    for record_index in 0..CHARACTER_DMA_COMMAND_RECORD_LIMIT {
        let word_offset =
            u32::try_from(record_index * 3).expect("bounded character-DMA record offset fits u32");
        let word_address = request.list_word_address.checked_add(word_offset).ok_or(
            Cps3PpuError::CharacterDmaCommandTableOutOfBounds {
                word_address: request.list_word_address,
            },
        )?;
        let descriptor = read_character_word(character_ram, word_address)?;
        let destination = read_character_word(
            character_ram,
            word_address
                .checked_add(1)
                .ok_or(Cps3PpuError::CharacterDmaCommandTableOutOfBounds { word_address })?,
        )?;
        let source = read_character_word(
            character_ram,
            word_address
                .checked_add(2)
                .ok_or(Cps3PpuError::CharacterDmaCommandTableOutOfBounds { word_address })?,
        )?;

        if descriptor & 0x0100_0000 != 0 {
            return Ok(commands);
        }
        let kind = ((descriptor & 0x00e0_0000) >> 21) as u8;
        if !matches!(kind, 0 | 2 | 3 | 4) {
            return Err(Cps3PpuError::CharacterDmaUnsupportedCommand {
                record_index: record_index as u16,
                command: kind,
            });
        }
        let output_byte_len = ((descriptor & 0x001f_ffff) + 1) << 3;
        let destination = destination.wrapping_shl(3);
        let source = source.wrapping_shl(1).wrapping_sub(0x0040_0000);

        if kind != 4 {
            declared_output_bytes = declared_output_bytes
                .checked_add(u64::from(output_byte_len))
                .ok_or(Cps3PpuError::CharacterDmaOutputLimitExceeded {
                    requested_byte_len: u64::MAX,
                    max_byte_len: CHARACTER_DMA_MAX_OUTPUT_BYTES,
                })?;
            if declared_output_bytes > CHARACTER_DMA_MAX_OUTPUT_BYTES {
                return Err(Cps3PpuError::CharacterDmaOutputLimitExceeded {
                    requested_byte_len: declared_output_bytes,
                    max_byte_len: CHARACTER_DMA_MAX_OUTPUT_BYTES,
                });
            }
        }

        commands.push(CharacterDmaCommand {
            record_index: record_index as u16,
            kind,
            source,
            destination,
            output_byte_len,
        });
    }

    Err(Cps3PpuError::CharacterDmaCommandTableMissingTerminator {
        list_word_address: request.list_word_address,
        record_limit: CHARACTER_DMA_COMMAND_RECORD_LIMIT as u16,
    })
}

fn read_character_word(character_ram: &[u8], word_address: u32) -> Result<u32, Cps3PpuError> {
    let byte_offset = usize::try_from(word_address)
        .ok()
        .and_then(|word_address| word_address.checked_mul(4))
        .ok_or(Cps3PpuError::CharacterDmaCommandTableOutOfBounds { word_address })?;
    let byte_end = byte_offset
        .checked_add(4)
        .ok_or(Cps3PpuError::CharacterDmaCommandTableOutOfBounds { word_address })?;
    let bytes: [u8; 4] = character_ram
        .get(byte_offset..byte_end)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(Cps3PpuError::CharacterDmaCommandTableOutOfBounds { word_address })?;
    Ok(u32::from_be_bytes(bytes))
}

struct GraphicsReader<F> {
    read: F,
    reads: u32,
}

impl<F> GraphicsReader<F>
where
    F: FnMut(u32) -> Option<u8>,
{
    fn read(&mut self, address: u32) -> Result<u8, Cps3PpuError> {
        if self.reads == CHARACTER_DMA_MAX_GRAPHICS_READS {
            return Err(Cps3PpuError::CharacterDmaGraphicsReadLimitExceeded {
                max_reads: CHARACTER_DMA_MAX_GRAPHICS_READS,
            });
        }
        self.reads += 1;
        (self.read)(address).ok_or(Cps3PpuError::CharacterDmaGraphicsSourceUnmapped { address })
    }

    fn read_offset(&mut self, base: u32, offset: u32) -> Result<u8, Cps3PpuError> {
        let address = base
            .checked_add(offset)
            .ok_or(Cps3PpuError::CharacterDmaGraphicsAddressOverflow { base, offset })?;
        self.read(address)
    }
}

fn execute_raw_command<F>(
    character_ram: &mut CharacterRamWriter<'_>,
    command: CharacterDmaCommand,
    graphics: &mut GraphicsReader<F>,
    total_output_bytes: &mut u64,
) -> Result<(), Cps3PpuError>
where
    F: FnMut(u32) -> Option<u8>,
{
    for offset in 0..command.output_byte_len {
        let value = graphics.read_offset(command.source, offset)?;
        write_character_run(
            character_ram,
            command.destination.wrapping_add(offset),
            1,
            value,
            total_output_bytes,
        )?;
    }
    Ok(())
}

fn execute_six_bit_command<F>(
    character_ram: &mut CharacterRamWriter<'_>,
    command: CharacterDmaCommand,
    table_address: Option<u32>,
    graphics: &mut GraphicsReader<F>,
    total_output_bytes: &mut u64,
) -> Result<(), Cps3PpuError>
where
    F: FnMut(u32) -> Option<u8>,
{
    let mut source_offset = 0_u32;
    let mut produced = 0_u32;
    let mut last_normal_byte = 0_u8;

    while produced < command.output_byte_len {
        let encoded = graphics.read_offset(command.source, source_offset)?;
        source_offset = source_offset.checked_add(1).ok_or(
            Cps3PpuError::CharacterDmaGraphicsAddressOverflow {
                base: command.source,
                offset: source_offset,
            },
        )?;
        if encoded & 0x80 != 0 {
            let table_address = table_address.ok_or(Cps3PpuError::CharacterDmaTableNotSet {
                record_index: command.record_index,
                command: command.kind,
            })?;
            let pair_offset = u32::from(encoded & 0x7f) * 2;
            for table_byte_offset in [pair_offset, pair_offset + 1] {
                let decoded = graphics.read_offset(table_address, table_byte_offset)?;
                if process_six_bit_byte(
                    character_ram,
                    command,
                    decoded,
                    &mut produced,
                    &mut last_normal_byte,
                    total_output_bytes,
                )? {
                    return Ok(());
                }
            }
        } else {
            if process_six_bit_byte(
                character_ram,
                command,
                encoded,
                &mut produced,
                &mut last_normal_byte,
                total_output_bytes,
            )? {
                return Ok(());
            }
        }
    }
    Ok(())
}

fn process_six_bit_byte(
    character_ram: &mut CharacterRamWriter<'_>,
    command: CharacterDmaCommand,
    value: u8,
    produced: &mut u32,
    last_normal_byte: &mut u8,
    total_output_bytes: &mut u64,
) -> Result<bool, Cps3PpuError> {
    let (output_value, count) = if value & 0x40 != 0 {
        (*last_normal_byte & 0x3f, u32::from(value & 0x3f) + 1)
    } else {
        *last_normal_byte = value;
        (value, 1)
    };
    let destination = command.destination.wrapping_add(*produced);
    let masked_destination = destination & CHARACTER_DMA_ADDRESS_MASK;
    let bytes_before_end = CHARACTER_DMA_ADDRESS_MASK - masked_destination + 1;
    let writable_count = count.min(bytes_before_end);
    write_character_run(
        character_ram,
        masked_destination,
        writable_count,
        output_value,
        total_output_bytes,
    )?;
    *produced = produced.saturating_add(count);
    let next_destination = destination.wrapping_add(count);
    Ok(destination > CHARACTER_DMA_ADDRESS_MASK
        || next_destination > CHARACTER_DMA_ADDRESS_MASK
        || writable_count != count
        || *produced >= command.output_byte_len)
}

fn execute_eight_bit_command<F>(
    character_ram: &mut CharacterRamWriter<'_>,
    command: CharacterDmaCommand,
    table_address: Option<u32>,
    graphics: &mut GraphicsReader<F>,
    total_output_bytes: &mut u64,
) -> Result<(), Cps3PpuError>
where
    F: FnMut(u32) -> Option<u8>,
{
    let mut source_offset = 0_u32;
    let mut decoder = EightBitDecoder::default();

    while decoder.produced < command.output_byte_len {
        let mut control = graphics.read_offset(command.source, source_offset)?;
        source_offset = source_offset.checked_add(1).ok_or(
            Cps3PpuError::CharacterDmaGraphicsAddressOverflow {
                base: command.source,
                offset: source_offset,
            },
        )?;
        for _ in 0..8 {
            let encoded = graphics.read_offset(command.source, source_offset)?;
            source_offset = source_offset.checked_add(1).ok_or(
                Cps3PpuError::CharacterDmaGraphicsAddressOverflow {
                    base: command.source,
                    offset: source_offset,
                },
            )?;
            if control & 0x80 != 0 {
                let table_address = table_address.ok_or(Cps3PpuError::CharacterDmaTableNotSet {
                    record_index: command.record_index,
                    command: command.kind,
                })?;
                let pair_offset = u32::from(encoded & 0x7f) * 2;
                for table_byte_offset in [pair_offset, pair_offset + 1] {
                    let decoded = graphics.read_offset(table_address, table_byte_offset)?;
                    decoder.process_byte(character_ram, command, decoded, total_output_bytes)?;
                }
            } else {
                decoder.process_byte(character_ram, command, encoded, total_output_bytes)?;
            }
            control <<= 1;
            if decoder.produced >= command.output_byte_len {
                return Ok(());
            }
        }
    }
    Ok(())
}

struct EightBitDecoder {
    produced: u32,
    last_byte: u16,
    previous_byte: u16,
}

impl Default for EightBitDecoder {
    fn default() -> Self {
        Self {
            produced: 0,
            last_byte: 0xfffe,
            previous_byte: 0xffff,
        }
    }
}

impl EightBitDecoder {
    fn process_byte(
        &mut self,
        character_ram: &mut CharacterRamWriter<'_>,
        command: CharacterDmaCommand,
        value: u8,
        total_output_bytes: &mut u64,
    ) -> Result<(), Cps3PpuError> {
        let (output_value, count) = if self.last_byte == self.previous_byte {
            let count = value.wrapping_add(1);
            let output_value = self.last_byte as u8;
            self.previous_byte = 0xffff;
            (output_value, u32::from(count))
        } else {
            self.previous_byte = self.last_byte;
            self.last_byte = u16::from(value);
            (value, 1)
        };
        write_character_run(
            character_ram,
            command.destination.wrapping_add(self.produced),
            count,
            output_value,
            total_output_bytes,
        )?;
        self.produced = self.produced.saturating_add(count);
        Ok(())
    }
}

/// Writes a run of `count` equal bytes with the same output-limit accounting as `count`
/// single-byte writes: the error reports the first byte past the limit. Bytes written before an
/// error are rolled back by the caller's journal, so only the error value is observable.
#[inline]
fn write_character_run(
    character_ram: &mut CharacterRamWriter<'_>,
    destination: u32,
    count: u32,
    value: u8,
    total_output_bytes: &mut u64,
) -> Result<(), Cps3PpuError> {
    if count == 0 {
        return Ok(());
    }
    let next_total = *total_output_bytes + u64::from(count);
    if next_total > CHARACTER_DMA_MAX_OUTPUT_BYTES {
        return Err(Cps3PpuError::CharacterDmaOutputLimitExceeded {
            requested_byte_len: (*total_output_bytes).max(CHARACTER_DMA_MAX_OUTPUT_BYTES) + 1,
            max_byte_len: CHARACTER_DMA_MAX_OUTPUT_BYTES,
        });
    }
    *total_output_bytes = next_total;
    character_ram.fill(destination, count, value)
}
