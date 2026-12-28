//! Lunet media FEC: systematic Reed-Solomon parity over GF(2^8) for media frames sent as QUIC
//! datagrams.
//!
//! A frame payload is cut into equal `shard_bytes` data shards (the last one zero-padded).
//! Shards are grouped into blocks of at most [`MAX_FEC_DATA_SHARDS`]; block `b` starts at
//! byte `b * MAX_FEC_DATA_SHARDS * shard_bytes`. Each block of `k` data shards carries `m`
//! parity shards, where parity row `i` and data column `j` use the Cauchy coefficient
//! `1 / ((k + i) XOR j)` in GF(2^8) with polynomial 0x11d. Any `k` of the `k + m` shards of a
//! block rebuild its data, so a block survives up to `m` lost datagrams in any position.
//!
//! Datagram (all integers little-endian), [`FEC_HEADER_BYTES`] header then exactly
//! `shard_bytes` of shard:
//! `0x46 | u8 version (1) | u8 channel | u8 key_frame (0 none, 1 false, 2 true) | u64 session |
//! u64 sequence | u32 frame_id | u32 frame_bytes | u16 shard_bytes | u8 block_index |
//! u8 block_count | u8 data_shards | u8 parity_shards | u8 shard_index | shard…`.
//! `shard_index < data_shards` is a data shard, the rest are parity. Unknown versions,
//! inconsistent counts and truncated shards are rejected.
use std::sync::OnceLock;

use lunet_stream_protocol::SofaChannel;
use tokio_util::bytes::Bytes;

use crate::{MediaFrameDatagram, TransportError};

pub const FEC_DATAGRAM_TAG: u8 = 0x46;
pub const FEC_WIRE_VERSION: u8 = 1;
pub const FEC_HEADER_BYTES: usize = 35;
/// Data shards per block; with [`MAX_FEC_PARITY_SHARDS`] the block stays within GF(2^8).
pub const MAX_FEC_DATA_SHARDS: usize = 128;
pub const MAX_FEC_PARITY_SHARDS: usize = 64;
pub const MIN_FEC_SHARD_BYTES: usize = 256;
pub const MAX_FEC_SHARD_BYTES: usize = 1400;
/// Larger frames, and frames on a path that cannot carry [`MIN_FEC_SHARD_BYTES`] shards,
/// use the reliable per-frame stream instead: a long unpaced datagram burst is likely to lose
/// more than its parity on a slow receiver, while QUIC retransmits stream data.
pub const MAX_FEC_FRAME_BYTES: usize = 256 << 10;
const MAX_FEC_BLOCKS: usize =
    MAX_FEC_FRAME_BYTES.div_ceil(MIN_FEC_SHARD_BYTES * MAX_FEC_DATA_SHARDS);

/// Host FEC policy: parity per block is `ceil(data * percent / 100)`, at least one and at most
/// [`MAX_FEC_PARITY_SHARDS`]. Wire overhead is therefore about `percent`% for large frames and
/// one extra datagram per block for small frames (an audio packet is sent twice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaFecConfig {
    parity_percent: u8,
}

impl MediaFecConfig {
    pub const DEFAULT_PARITY_PERCENT: u8 = 20;

    /// `parity_percent` must be 1..=100.
    pub fn new(parity_percent: u8) -> Result<Self, TransportError> {
        if !(1..=100).contains(&parity_percent) {
            return Err(TransportError::Media(
                "FEC parity percent must be between 1 and 100".to_owned(),
            ));
        }
        Ok(Self { parity_percent })
    }

    pub fn parity_percent(self) -> u8 {
        self.parity_percent
    }

    pub fn parity_shards(self, data_shards: usize) -> usize {
        (data_shards * usize::from(self.parity_percent))
            .div_ceil(100)
            .clamp(1, MAX_FEC_PARITY_SHARDS)
    }
}

impl Default for MediaFecConfig {
    fn default() -> Self {
        Self {
            parity_percent: Self::DEFAULT_PARITY_PERCENT,
        }
    }
}

/// One validated FEC datagram; `shard` borrows the received bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FecPacket<'a> {
    pub channel: SofaChannel,
    pub key_frame: Option<bool>,
    pub session_id: u64,
    pub sequence: u64,
    pub frame_id: u32,
    pub frame_bytes: usize,
    pub shard_bytes: usize,
    pub block_index: usize,
    pub block_count: usize,
    pub data_shards: usize,
    pub parity_shards: usize,
    pub shard_index: usize,
    pub shard: &'a [u8],
}

/// Number of data shards a frame of `frame_bytes` uses; an empty frame still sends one.
pub(crate) fn frame_data_shards(frame_bytes: usize, shard_bytes: usize) -> usize {
    frame_bytes.div_ceil(shard_bytes).max(1)
}

/// A one-shard audio packet is sent twice. Padding each copy to the path MTU
/// would cost several megabits per second at a 5 ms packet cadence.
pub(crate) fn path_shard_size(frame_bytes: usize, datagram_limit: usize) -> Option<usize> {
    let available = datagram_limit.checked_sub(FEC_HEADER_BYTES)?;
    (available >= MIN_FEC_SHARD_BYTES)
        .then(|| frame_bytes.clamp(MIN_FEC_SHARD_BYTES, available.min(MAX_FEC_SHARD_BYTES)))
}

/// Data shards in block `block_index` of a frame with `total` data shards.
pub(crate) fn block_data_shards(total: usize, block_index: usize) -> usize {
    total
        .saturating_sub(block_index * MAX_FEC_DATA_SHARDS)
        .min(MAX_FEC_DATA_SHARDS)
}

fn key_frame_byte(key_frame: Option<bool>) -> u8 {
    match key_frame {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }
}

/// The datagrams of one frame, initially grouped by coding block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FecEncodedFrame {
    pub packets: Vec<Bytes>,
    pub parity_packets: usize,
}

impl FecEncodedFrame {
    /// Spread a run of lost datagrams over independent parity budgets. A short
    /// final block occupies proportionally fewer slots across the whole frame,
    /// rather than spending all of its protection at one end of the burst.
    /// Only reorder locally encoded buffers; the wire and shard indices stay intact.
    pub(super) fn into_send_order(mut self) -> Self {
        if self.packets.len() - self.parity_packets > MAX_FEC_DATA_SHARDS {
            self.packets.sort_unstable_by_key(|packet| {
                let block = packet[30];
                let count = usize::from(packet[32]) + usize::from(packet[33]);
                let index = usize::from(packet[34]);
                // Position each shard at the midpoint of its share of the block.
                // At least one distinct slot per shard within a block.
                let slots = MAX_FEC_DATA_SHARDS + MAX_FEC_PARITY_SHARDS;
                ((2 * index + 1) * slots / (2 * count), block)
            });
        }
        self
    }
}

/// Splits `frame` into FEC datagrams of `shard_bytes` shards, block by block, data shards
/// before parity. `None` means FEC does not apply (non-media channel, oversized frame or a
/// shard size outside the supported range); the caller must send the frame another way.
pub(crate) fn encode_fec_frame(
    frame: &MediaFrameDatagram,
    shard_bytes: usize,
    config: MediaFecConfig,
) -> Option<FecEncodedFrame> {
    if !matches!(frame.channel, SofaChannel::Video | SofaChannel::Audio)
        || frame.payload.len() > MAX_FEC_FRAME_BYTES
        || !(MIN_FEC_SHARD_BYTES..=MAX_FEC_SHARD_BYTES).contains(&shard_bytes)
    {
        return None;
    }
    let total = frame_data_shards(frame.payload.len(), shard_bytes);
    let block_count = total.div_ceil(MAX_FEC_DATA_SHARDS);
    let mut header = [0u8; FEC_HEADER_BYTES];
    header[0] = FEC_DATAGRAM_TAG;
    header[1] = FEC_WIRE_VERSION;
    header[2] = frame.channel.into();
    header[3] = key_frame_byte(frame.key_frame);
    header[4..12].copy_from_slice(&frame.session_id.to_le_bytes());
    header[12..20].copy_from_slice(&frame.sequence.to_le_bytes());
    header[20..24].copy_from_slice(&frame.frame_id.to_le_bytes());
    header[24..28].copy_from_slice(&(frame.payload.len() as u32).to_le_bytes());
    header[28..30].copy_from_slice(&(shard_bytes as u16).to_le_bytes());
    header[31] = block_count as u8;
    let last = block_count - 1;
    let parity_packets = last * config.parity_shards(MAX_FEC_DATA_SHARDS)
        + config.parity_shards(block_data_shards(total, last));
    let packet_bytes = FEC_HEADER_BYTES + shard_bytes;
    // Build data and parity in a single allocation. Quinn owns a slice of
    // this buffer for each datagram, including after interleaving blocks.
    let mut buffer = Vec::with_capacity((total + parity_packets) * packet_bytes);
    for block in 0..block_count {
        let data_shards = block_data_shards(total, block);
        let parity_shards = config.parity_shards(data_shards);
        header[30] = block as u8;
        header[32] = data_shards as u8;
        header[33] = parity_shards as u8;
        let first = buffer.len();
        for index in 0..data_shards + parity_shards {
            header[34] = index as u8;
            let packet_end = buffer.len() + packet_bytes;
            buffer.extend_from_slice(&header);
            if index < data_shards {
                let start = (block * MAX_FEC_DATA_SHARDS + index) * shard_bytes;
                let end = (start + shard_bytes).min(frame.payload.len());
                buffer.extend_from_slice(&frame.payload[start..end]);
            }
            buffer.resize(packet_end, 0);
        }
        let (data, parity) = buffer[first..].split_at_mut(data_shards * packet_bytes);
        for (row, parity) in parity.chunks_exact_mut(packet_bytes).enumerate() {
            for (column, data) in data.chunks_exact(packet_bytes).enumerate() {
                mul_acc(
                    &mut parity[FEC_HEADER_BYTES..],
                    &data[FEC_HEADER_BYTES..],
                    cauchy(data_shards, row, column),
                );
            }
        }
    }
    let mut bytes = Bytes::from(buffer);
    let packets = (0..total + parity_packets)
        .map(|_| bytes.split_to(packet_bytes))
        .collect();
    Some(FecEncodedFrame {
        packets,
        parity_packets,
    })
}

/// Parses and validates one FEC datagram.
pub(crate) fn decode_fec_packet(bytes: &[u8]) -> Result<FecPacket<'_>, TransportError> {
    if bytes.len() < FEC_HEADER_BYTES || bytes[0] != FEC_DATAGRAM_TAG {
        return Err(TransportError::MalformedDatagram);
    }
    if bytes[1] != FEC_WIRE_VERSION {
        return Err(TransportError::Protocol);
    }
    let channel = SofaChannel::try_from(bytes[2])?;
    if !matches!(channel, SofaChannel::Video | SofaChannel::Audio) {
        return Err(TransportError::Protocol);
    }
    let key_frame = match bytes[3] {
        0 => None,
        1 => Some(false),
        2 => Some(true),
        _ => return Err(TransportError::Protocol),
    };
    let frame_bytes = u32::from_le_bytes(bytes[24..28].try_into().expect("4 bytes")) as usize;
    let shard_bytes = usize::from(u16::from_le_bytes([bytes[28], bytes[29]]));
    let (block_index, block_count) = (usize::from(bytes[30]), usize::from(bytes[31]));
    let (data_shards, parity_shards) = (usize::from(bytes[32]), usize::from(bytes[33]));
    let shard_index = usize::from(bytes[34]);
    if !(MIN_FEC_SHARD_BYTES..=MAX_FEC_SHARD_BYTES).contains(&shard_bytes)
        || frame_bytes > MAX_FEC_FRAME_BYTES
    {
        return Err(TransportError::Protocol);
    }
    let total = frame_data_shards(frame_bytes, shard_bytes);
    if block_count != total.div_ceil(MAX_FEC_DATA_SHARDS)
        || block_count > MAX_FEC_BLOCKS
        || block_index >= block_count
        || data_shards != block_data_shards(total, block_index)
        || !(1..=MAX_FEC_PARITY_SHARDS).contains(&parity_shards)
        || shard_index >= data_shards + parity_shards
    {
        return Err(TransportError::Protocol);
    }
    let shard = &bytes[FEC_HEADER_BYTES..];
    if shard.len() != shard_bytes {
        return Err(TransportError::MalformedDatagram);
    }
    Ok(FecPacket {
        channel,
        key_frame,
        session_id: u64::from_le_bytes(bytes[4..12].try_into().expect("8 bytes")),
        sequence: u64::from_le_bytes(bytes[12..20].try_into().expect("8 bytes")),
        frame_id: u32::from_le_bytes(bytes[20..24].try_into().expect("4 bytes")),
        frame_bytes,
        shard_bytes,
        block_index,
        block_count,
        data_shards,
        parity_shards,
        shard_index,
        shard,
    })
}

/// Rebuild absent data directly in the padded frame, reusing parity buffers as
/// syndromes. Insufficient parity leaves both the frame and parity unchanged.
pub(crate) fn recover_block(
    data: &mut [u8],
    received: &[bool],
    parity: &mut [(usize, Vec<u8>)],
) -> Option<usize> {
    let data_shards = received.len();
    let shard_bytes = data.len() / data_shards;
    let missing: Vec<usize> = (0..data_shards).filter(|&j| !received[j]).collect();
    let syndromes = parity.get_mut(..missing.len())?;
    for (row, syndrome) in syndromes.iter_mut() {
        for (column, shard) in data.chunks_exact(shard_bytes).enumerate() {
            if received[column] {
                mul_acc(syndrome, shard, cauchy(data_shards, *row, column));
            }
        }
    }
    let matrix: Vec<Vec<u8>> = syndromes
        .iter()
        .map(|(row, _)| {
            missing
                .iter()
                .map(|&column| cauchy(data_shards, *row, column))
                .collect()
        })
        .collect();
    // Every square submatrix of a Cauchy matrix is invertible.
    let inverse = invert(matrix).expect("Cauchy submatrices are invertible");
    for (position, &column) in missing.iter().enumerate() {
        let shard = &mut data[column * shard_bytes..][..shard_bytes];
        shard.fill(0);
        for (row, (_, syndrome)) in syndromes.iter().enumerate() {
            mul_acc(shard, syndrome, inverse[position][row]);
        }
    }
    Some(missing.len())
}

fn cauchy(data_shards: usize, parity_row: usize, data_column: usize) -> u8 {
    gf_inv(((data_shards + parity_row) as u8) ^ (data_column as u8))
}

/// Gauss-Jordan inversion in GF(2^8); `None` if singular.
fn invert(mut matrix: Vec<Vec<u8>>) -> Option<Vec<Vec<u8>>> {
    let size = matrix.len();
    let mut inverse: Vec<Vec<u8>> = (0..size)
        .map(|row| (0..size).map(|column| u8::from(row == column)).collect())
        .collect();
    for column in 0..size {
        let pivot = (column..size).find(|&row| matrix[row][column] != 0)?;
        matrix.swap(column, pivot);
        inverse.swap(column, pivot);
        let scale = gf_inv(matrix[column][column]);
        for value in matrix[column].iter_mut().chain(inverse[column].iter_mut()) {
            *value = gf_mul(*value, scale);
        }
        for row in 0..size {
            let factor = matrix[row][column];
            if row == column || factor == 0 {
                continue;
            }
            for index in 0..size {
                let (source, inverse_source) = (matrix[column][index], inverse[column][index]);
                matrix[row][index] ^= gf_mul(factor, source);
                inverse[row][index] ^= gf_mul(factor, inverse_source);
            }
        }
    }
    Some(inverse)
}

struct GaloisTables {
    exp: [u8; 512],
    log: [u8; 256],
    mul: Vec<[u8; 256]>,
}

fn tables() -> &'static GaloisTables {
    static TABLES: OnceLock<GaloisTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut value: u16 = 1;
        for (power, slot) in exp.iter_mut().take(255).enumerate() {
            *slot = value as u8;
            log[value as usize] = power as u8;
            value <<= 1;
            if value & 0x100 != 0 {
                value ^= 0x11d;
            }
        }
        for power in 255..512 {
            exp[power] = exp[power - 255];
        }
        let mul = (0..256)
            .map(|a| {
                let mut row = [0u8; 256];
                if a != 0 {
                    for b in 1..256 {
                        row[b] = exp[usize::from(log[a]) + usize::from(log[b])];
                    }
                }
                row
            })
            .collect();
        GaloisTables { exp, log, mul }
    })
}

fn gf_mul(a: u8, b: u8) -> u8 {
    tables().mul[usize::from(a)][usize::from(b)]
}

fn gf_inv(value: u8) -> u8 {
    debug_assert_ne!(value, 0, "zero has no inverse");
    let tables = tables();
    tables.exp[255 - usize::from(tables.log[usize::from(value)])]
}

/// `target ^= coefficient * source`, byte by byte.
fn mul_acc(target: &mut [u8], source: &[u8], coefficient: u8) {
    match coefficient {
        0 => {}
        1 => target
            .iter_mut()
            .zip(source)
            .for_each(|(target, source)| *target ^= source),
        _ => {
            let row = &tables().mul[usize::from(coefficient)];
            target
                .iter_mut()
                .zip(source)
                .for_each(|(target, source)| *target ^= row[usize::from(*source)]);
        }
    }
}

#[cfg(test)]
#[path = "media_fec_tests.rs"]
mod tests;
