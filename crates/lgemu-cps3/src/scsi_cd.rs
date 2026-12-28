//! CPS-3 CD subsystem: a WD33C93-compatible SCSI initiator and a SCSI CD-ROM target.
//!
//! Written from the WD33C93 register/command model and the SCSI-2 MMC command set; no
//! third-party emulator code is used. The controller is polled (no DMA/IRQ line is wired on
//! CPS-3): the BIOS moves data through the data register while the auxiliary status DBR bit is
//! set. Only the command subset needed for a single-data-track CD-ROM is modelled.

use std::sync::{Arc, Mutex};

/// Bytes in one cooked Mode 1 CD-ROM sector.
pub const CPS3_CD_SECTOR_BYTES: usize = 2048;

/// Read-only CD-ROM image addressed by logical block (2048-byte user data).
pub trait Cps3CdImage: Send {
    fn sector_count(&self) -> u32;
    fn read_sector(
        &mut self,
        lba: u32,
        output: &mut [u8; CPS3_CD_SECTOR_BYTES],
    ) -> Result<(), String>;
}

/// In-memory image (tests and synthetic media).
pub struct Cps3MemoryCdImage {
    data: Vec<u8>,
}

impl Cps3MemoryCdImage {
    pub fn new(mut data: Vec<u8>) -> Self {
        let rem = data.len() % CPS3_CD_SECTOR_BYTES;
        if rem != 0 {
            data.resize(data.len() + CPS3_CD_SECTOR_BYTES - rem, 0);
        }
        Self { data }
    }
}

impl Cps3CdImage for Cps3MemoryCdImage {
    fn sector_count(&self) -> u32 {
        (self.data.len() / CPS3_CD_SECTOR_BYTES) as u32
    }
    fn read_sector(
        &mut self,
        lba: u32,
        output: &mut [u8; CPS3_CD_SECTOR_BYTES],
    ) -> Result<(), String> {
        let start = lba as usize * CPS3_CD_SECTOR_BYTES;
        let sector = self
            .data
            .get(start..start + CPS3_CD_SECTOR_BYTES)
            .ok_or_else(|| format!("LBA {lba} beyond image"))?;
        output.copy_from_slice(sector);
        Ok(())
    }
}

/// CHD v5 CD-ROM image (single data track; frames of 2352 + 96 subcode bytes).
pub struct Cps3ChdCdImage {
    chd: arcade_chd_media::VerifiedChd,
    frames: u32,
    /// Byte offset of the 2048-byte user data inside each stored frame (0 = cooked MODE1,
    /// 16 = raw MODE1 with sync/header).
    data_offset: usize,
    frame: Vec<u8>,
}

const CHD_CD_FRAME_BYTES: u64 = 2448;

impl Cps3ChdCdImage {
    /// Opens and fully verifies a CHD, then detects the data layout from the ISO 9660 PVD.
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let chd = arcade_chd_media::open_verified_chd_v5(
            path,
            &[],
            arcade_chd_media::ChdVerificationLimits::default(),
            None,
        )
        .map_err(|e| format!("CHD open {}: {e}", path.display()))?;
        let header = chd.report().header.clone();
        if u64::from(header.unit_bytes) != CHD_CD_FRAME_BYTES {
            return Err(format!(
                "CHD unit size {} is not a CD frame",
                header.unit_bytes
            ));
        }
        let frames = u32::try_from(header.logical_bytes / CHD_CD_FRAME_BYTES)
            .map_err(|_| "CHD too large".to_string())?;
        let mut image = Self {
            chd,
            frames,
            data_offset: 0,
            frame: vec![0; CHD_CD_FRAME_BYTES as usize],
        };
        image.load_frame(16)?;
        image.data_offset = if &image.frame[1..6] == b"CD001" {
            0
        } else if &image.frame[17..22] == b"CD001" {
            16
        } else {
            return Err("no ISO 9660 primary volume descriptor at LBA 16".to_string());
        };
        Ok(image)
    }

    fn load_frame(&mut self, frame: u32) -> Result<(), String> {
        let offset = u64::from(frame) * CHD_CD_FRAME_BYTES;
        let read = self
            .chd
            .read_at(offset, &mut self.frame)
            .map_err(|e| e.to_string())?;
        if read != self.frame.len() {
            return Err(format!("short CHD frame {frame}"));
        }
        Ok(())
    }

    pub const fn data_offset(&self) -> usize {
        self.data_offset
    }
}

impl Cps3CdImage for Cps3ChdCdImage {
    fn sector_count(&self) -> u32 {
        self.frames
    }
    fn read_sector(
        &mut self,
        lba: u32,
        output: &mut [u8; CPS3_CD_SECTOR_BYTES],
    ) -> Result<(), String> {
        if lba >= self.frames {
            return Err(format!("LBA {lba} beyond CHD ({} frames)", self.frames));
        }
        self.load_frame(lba)?;
        output.copy_from_slice(
            &self.frame[self.data_offset..self.data_offset + CPS3_CD_SECTOR_BYTES],
        );
        Ok(())
    }
}

/// Shared handle to a CD image (the bus may be cloned; the disc is shared, read-only).
pub type Cps3CdImageHandle = Arc<Mutex<Box<dyn Cps3CdImage>>>;

pub fn cps3_cd_image_handle(image: impl Cps3CdImage + 'static) -> Cps3CdImageHandle {
    Arc::new(Mutex::new(Box::new(image)))
}

// ---------------------------------------------------------------- SCSI CD-ROM target

const STATUS_GOOD: u8 = 0x00;
const STATUS_CHECK_CONDITION: u8 = 0x02;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sense {
    key: u8,
    asc: u8,
    ascq: u8,
}

/// Outcome of one CDB on the target.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cps3ScsiCommandResult {
    pub data_in: Vec<u8>,
    /// Bytes the target expects from the initiator (DATA OUT), e.g. MODE SELECT.
    pub data_out_len: usize,
    pub status: u8,
}

/// SCSI-2 CD-ROM target (single data track, 2048-byte blocks).
#[derive(Clone)]
pub struct Cps3ScsiCdrom {
    image: Cps3CdImageHandle,
    sense: Sense,
    pub commands_executed: u64,
    pub sectors_read: u64,
}

impl Cps3ScsiCdrom {
    pub fn new(image: Cps3CdImageHandle) -> Self {
        Self {
            image,
            sense: Sense::default(),
            commands_executed: 0,
            sectors_read: 0,
        }
    }

    fn blocks(&self) -> u32 {
        self.image.lock().map(|i| i.sector_count()).unwrap_or(0)
    }

    fn check(&mut self, key: u8, asc: u8) -> Cps3ScsiCommandResult {
        self.sense = Sense { key, asc, ascq: 0 };
        Cps3ScsiCommandResult {
            status: STATUS_CHECK_CONDITION,
            ..Default::default()
        }
    }

    fn good(&mut self, data_in: Vec<u8>) -> Cps3ScsiCommandResult {
        self.sense = Sense::default();
        Cps3ScsiCommandResult {
            data_in,
            data_out_len: 0,
            status: STATUS_GOOD,
        }
    }

    fn read_blocks(&mut self, lba: u32, count: u32) -> Cps3ScsiCommandResult {
        let blocks = self.blocks();
        if u64::from(lba) + u64::from(count) > u64::from(blocks) {
            return self.check(0x05, 0x21); // LBA out of range
        }
        let mut data = vec![0; count as usize * CPS3_CD_SECTOR_BYTES];
        let mut sector = [0_u8; CPS3_CD_SECTOR_BYTES];
        for i in 0..count {
            let ok = self
                .image
                .lock()
                .map_err(|_| ())
                .and_then(|mut img| img.read_sector(lba + i, &mut sector).map_err(|_| ()));
            if ok.is_err() {
                return self.check(0x03, 0x11); // unrecovered read error
            }
            let at = i as usize * CPS3_CD_SECTOR_BYTES;
            data[at..at + CPS3_CD_SECTOR_BYTES].copy_from_slice(&sector);
        }
        self.sectors_read += u64::from(count);
        self.good(data)
    }

    /// Executes one CDB. `allocation` truncation is applied by the caller's transfer count.
    pub fn execute(&mut self, cdb: &[u8]) -> Cps3ScsiCommandResult {
        self.commands_executed += 1;
        let op = cdb.first().copied().unwrap_or(0xff);
        let be16 = |i: usize| u16::from_be_bytes([cdb[i], cdb[i + 1]]);
        let be32 = |i: usize| u32::from_be_bytes([cdb[i], cdb[i + 1], cdb[i + 2], cdb[i + 3]]);
        match op {
            0x00 | 0x1b | 0x1e | 0x2b | 0x01 => self.good(Vec::new()), // TUR, START/STOP, PREVENT, SEEK, REZERO
            0x03 => {
                let mut d = vec![0_u8; 18];
                d[0] = 0x70;
                d[2] = self.sense.key;
                d[7] = 10;
                d[12] = self.sense.asc;
                d[13] = self.sense.ascq;
                let len = usize::from(cdb[4]).min(18);
                d.truncate(len);
                self.sense = Sense::default();
                Cps3ScsiCommandResult {
                    data_in: d,
                    data_out_len: 0,
                    status: STATUS_GOOD,
                }
            }
            0x12 => {
                let mut d = vec![0_u8; 36];
                d[0] = 0x05; // CD-ROM
                d[1] = 0x80; // removable
                d[2] = 0x02; // SCSI-2
                d[3] = 0x02;
                d[4] = 31;
                d[8..16].copy_from_slice(b"MATSHITA");
                d[16..32].copy_from_slice(b"CD-ROM CR-504   ");
                d[32..36].copy_from_slice(b"1.00");
                d.truncate(usize::from(cdb[4]).min(36));
                self.good(d)
            }
            0x08 => {
                let lba = (u32::from(cdb[1] & 0x1f) << 16) | u32::from(be16(2));
                let count = if cdb[4] == 0 { 256 } else { u32::from(cdb[4]) };
                self.read_blocks(lba, count)
            }
            0x28 => self.read_blocks(be32(2), u32::from(be16(7))),
            0xa8 => self.read_blocks(be32(2), be32(6)),
            0x25 => {
                let last = self.blocks().saturating_sub(1);
                let mut d = last.to_be_bytes().to_vec();
                d.extend_from_slice(&(CPS3_CD_SECTOR_BYTES as u32).to_be_bytes());
                self.good(d)
            }
            0x1a => {
                // MODE SENSE(6): header + one block descriptor (2048-byte blocks).
                let mut d = vec![11, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0x08, 0x00];
                d[1] = 0x00;
                d.truncate(usize::from(cdb[4]).min(12));
                self.good(d)
            }
            0x5a => {
                let mut d = vec![0, 14, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0x08, 0x00];
                d.truncate(usize::from(be16(7)).min(16));
                self.good(d)
            }
            0x15 => {
                let len = usize::from(cdb[4]);
                self.sense = Sense::default();
                Cps3ScsiCommandResult {
                    data_in: Vec::new(),
                    data_out_len: len,
                    status: STATUS_GOOD,
                }
            }
            0x43 => {
                let msf = cdb[1] & 0x02 != 0;
                let blocks = self.blocks();
                let addr = |lba: u32| -> [u8; 4] {
                    if msf {
                        let f = lba + 150;
                        [
                            0,
                            (f / 75 / 60) as u8,
                            ((f / 75) % 60) as u8,
                            (f % 75) as u8,
                        ]
                    } else {
                        lba.to_be_bytes()
                    }
                };
                let mut d = vec![0, 0, 1, 1];
                d.extend_from_slice(&[0, 0x14, 1, 0]);
                d.extend_from_slice(&addr(0));
                d.extend_from_slice(&[0, 0x14, 0xaa, 0]);
                d.extend_from_slice(&addr(blocks));
                let len = (d.len() - 2) as u16;
                d[0..2].copy_from_slice(&len.to_be_bytes());
                d.truncate(usize::from(be16(7)).min(d.len()));
                self.good(d)
            }
            0x42 => {
                let mut d = vec![0, 0x15, 0, 0]; // audio status: no current status
                d.truncate(usize::from(be16(7)).min(4));
                self.good(d)
            }
            _ => self.check(0x05, 0x20), // ILLEGAL REQUEST, invalid command
        }
    }
}

fn cdb_length(op: u8) -> usize {
    match op >> 5 {
        0 => 6,
        1 | 2 => 10,
        5 => 12,
        _ => 6,
    }
}

// ---------------------------------------------------------------- WD33C93 initiator

const AUX_INT: u8 = 0x80;
const AUX_BSY: u8 = 0x20;
const AUX_CIP: u8 = 0x10;
const AUX_DBR: u8 = 0x01;

const REG_OWN_ID: usize = 0x00;
const REG_CDB1: usize = 0x03;
const REG_CONTROL: usize = 0x01;
const CONTROL_EDI: u8 = 0x08;
const REG_TARGET_LUN: usize = 0x0f;
const REG_COMMAND_PHASE: usize = 0x10;
const REG_COUNT_HI: usize = 0x12;
const REG_DEST_ID: usize = 0x15;
const REG_SCSI_STATUS: usize = 0x17;
const REG_COMMAND: usize = 0x18;
const REG_DATA: usize = 0x19;
const REG_AUX_STATUS: usize = 0x1f;

/// SCSI ID the CPS-3 drive answers on.
pub const CPS3_CDROM_SCSI_ID: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transfer {
    Idle,
    DataIn,
    DataOut,
}

/// WD33C93 register file + polled data transfer, with one CD-ROM on the bus.
#[derive(Clone)]
pub struct Cps3Wd33c93 {
    regs: [u8; 0x20],
    address: usize,
    aux: u8,
    transfer: Transfer,
    buffer: Vec<u8>,
    cursor: usize,
    pending_status: u8,
    /// Queued interrupt statuses (the chip latches one at a time; reading 0x17 pops the next).
    irq_queue: std::collections::VecDeque<u8>,
    cdb_override: Option<Vec<u8>>,
    target: Cps3ScsiCdrom,
    /// False models a cabinet with the controller fitted but no drive answering on the bus.
    drive_present: bool,
    pub register_reads: u64,
    pub register_writes: u64,
    pub command_log: Vec<(u8, Vec<u8>)>,
    /// Bounded register access trace: (kind 0=addrW 1=auxR 2=regR 3=regW, register, value).
    pub access_log: Vec<(u8, u8, u8)>,
}

impl Cps3Wd33c93 {
    pub fn new(image: Cps3CdImageHandle) -> Self {
        Self {
            regs: [0; 0x20],
            address: 0,
            aux: 0,
            transfer: Transfer::Idle,
            buffer: Vec::new(),
            cursor: 0,
            pending_status: 0,
            irq_queue: std::collections::VecDeque::new(),
            cdb_override: None,
            target: Cps3ScsiCdrom::new(image),
            drive_present: true,
            register_reads: 0,
            register_writes: 0,
            command_log: Vec::new(),
            access_log: Vec::new(),
        }
    }

    /// Controller with an empty SCSI bus: every selection times out (status 0x42).
    pub fn without_drive() -> Self {
        let mut controller = Self::new(cps3_cd_image_handle(Cps3MemoryCdImage::new(Vec::new())));
        controller.drive_present = false;
        controller
    }

    pub const fn drive_present(&self) -> bool {
        self.drive_present
    }

    pub fn target(&self) -> &Cps3ScsiCdrom {
        &self.target
    }

    fn count(&self) -> u32 {
        (u32::from(self.regs[REG_COUNT_HI]) << 16)
            | (u32::from(self.regs[REG_COUNT_HI + 1]) << 8)
            | u32::from(self.regs[REG_COUNT_HI + 2])
    }

    fn set_count(&mut self, value: u32) {
        self.regs[REG_COUNT_HI] = (value >> 16) as u8;
        self.regs[REG_COUNT_HI + 1] = (value >> 8) as u8;
        self.regs[REG_COUNT_HI + 2] = value as u8;
    }

    fn interrupt(&mut self, status: u8) {
        self.aux &= !(AUX_BSY | AUX_CIP | AUX_DBR);
        if self.aux & AUX_INT != 0 {
            self.irq_queue.push_back(status);
        } else {
            self.regs[REG_SCSI_STATUS] = status;
            self.aux |= AUX_INT;
        }
    }

    /// Address-port write (byte lane 1 of the CPS-3 aperture).
    fn log(&mut self, kind: u8, value: u8) {
        if self.access_log.len() < 20_000 {
            self.access_log.push((kind, self.address as u8, value));
        }
    }

    pub fn write_address(&mut self, value: u8) {
        self.log(0, value);
        self.address = usize::from(value & 0x1f);
    }

    /// Auxiliary-status read (address-port read).
    pub fn read_aux_status(&mut self) -> u8 {
        let aux = self.aux;
        self.log(1, aux);
        aux
    }

    fn advance_address(&mut self) {
        if !matches!(self.address, REG_AUX_STATUS | REG_COMMAND | REG_DATA) {
            self.address = (self.address + 1) & 0x1f;
        }
    }

    /// Selected-register read (byte lane 3).
    pub fn read_register(&mut self) -> u8 {
        self.register_reads += 1;
        let reg = self.address;
        let value = match reg {
            REG_AUX_STATUS => self.aux,
            REG_DATA => self.read_data(),
            REG_SCSI_STATUS => {
                let status = self.regs[REG_SCSI_STATUS];
                self.aux &= !AUX_INT;
                if let Some(next) = self.irq_queue.pop_front() {
                    self.regs[REG_SCSI_STATUS] = next;
                    self.aux |= AUX_INT;
                }
                status
            }
            _ => self.regs[reg],
        };
        self.log(2, value);
        self.advance_address();
        value
    }

    /// Selected-register write (byte lane 3).
    pub fn write_register(&mut self, value: u8) {
        self.register_writes += 1;
        self.log(3, value);
        let reg = self.address;
        match reg {
            REG_COMMAND => self.command(value),
            REG_DATA => self.write_data(value),
            REG_SCSI_STATUS | REG_AUX_STATUS => {}
            _ => self.regs[reg] = value,
        }
        self.advance_address();
    }

    fn read_data(&mut self) -> u8 {
        if self.transfer != Transfer::DataIn {
            return self.regs[REG_DATA];
        }
        let value = self.buffer.get(self.cursor).copied().unwrap_or(0);
        self.cursor += 1;
        let remaining = self.count().saturating_sub(1);
        self.set_count(remaining);
        if self.cursor >= self.buffer.len() || remaining == 0 {
            self.finish();
        }
        value
    }

    fn write_data(&mut self, value: u8) {
        if self.transfer != Transfer::DataOut {
            self.regs[REG_DATA] = value;
            return;
        }
        self.buffer.push(value);
        let remaining = self.count().saturating_sub(1);
        self.set_count(remaining);
        if self.buffer.len() >= self.cursor || remaining == 0 {
            self.finish();
        }
    }

    fn finish(&mut self) {
        self.transfer = Transfer::Idle;
        self.buffer.clear();
        self.cursor = 0;
        self.regs[REG_TARGET_LUN] = self.pending_status;
        self.regs[REG_COMMAND_PHASE] = 0x60;
        self.interrupt(0x16); // select-and-transfer completed (COMMAND COMPLETE message)
        // Target then releases the bus: with EDI clear the chip also reports the disconnect.
        if self.regs[REG_CONTROL] & CONTROL_EDI == 0 {
            self.interrupt(0x85);
        }
    }

    fn command(&mut self, command: u8) {
        self.regs[REG_COMMAND] = command;
        match command & 0x7f {
            0x00 => {
                // Reset: advanced mode if EAF (own ID bit 3) is set.
                self.transfer = Transfer::Idle;
                self.irq_queue.clear();
                self.aux &= !AUX_INT;
                let advanced = self.regs[REG_OWN_ID] & 0x08 != 0;
                self.interrupt(if advanced { 0x01 } else { 0x00 });
            }
            0x01 => {
                self.transfer = Transfer::Idle;
                self.interrupt(0x22); // abort
            }
            0x08 | 0x09 => self.select_and_transfer(),
            0x06 | 0x07 => {
                // Plain selection: succeed if the drive is addressed, then request COMMAND phase.
                if self.drive_present && self.regs[REG_DEST_ID] & 7 == CPS3_CDROM_SCSI_ID {
                    self.interrupt(0x8a); // bus service: COMMAND phase
                } else {
                    self.interrupt(0x42);
                }
            }
            _ => self.interrupt(0x40 | 0x07), // invalid command (reported as unexpected)
        }
    }

    fn select_and_transfer(&mut self) {
        if !self.drive_present || self.regs[REG_DEST_ID] & 7 != CPS3_CDROM_SCSI_ID {
            self.interrupt(0x42); // selection timeout
            return;
        }
        let op = self.regs[REG_CDB1];
        let len = cdb_length(op);
        let cdb: Vec<u8> = self
            .cdb_override
            .take()
            .unwrap_or_else(|| self.regs[REG_CDB1..REG_CDB1 + len].to_vec());
        let result = self.target.execute(&cdb);
        if self.command_log.len() < 4096 {
            self.command_log.push((result.status, cdb));
        }
        self.pending_status = result.status;
        let count = self.count() as usize;
        if !result.data_in.is_empty() && count > 0 {
            self.buffer = result.data_in;
            self.buffer.truncate(count);
            self.cursor = 0;
            self.transfer = Transfer::DataIn;
            self.regs[REG_COMMAND_PHASE] = 0x45;
            self.aux = (self.aux & !AUX_INT) | AUX_BSY | AUX_CIP | AUX_DBR;
        } else if result.data_out_len > 0 && count > 0 {
            self.buffer = Vec::with_capacity(result.data_out_len);
            self.cursor = result.data_out_len.min(count);
            self.transfer = Transfer::DataOut;
            self.aux = (self.aux & !AUX_INT) | AUX_BSY | AUX_CIP | AUX_DBR;
        } else {
            self.finish();
        }
    }
}

/// Savestate payload for the controller + drive (the disc image itself is immutable media and is
/// not stored; diagnostics logs are not stored).
#[derive(
    Clone, Debug, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3Wd33c93State {
    regs: [u8; 0x20],
    address: u8,
    aux: u8,
    transfer: u8,
    buffer: Vec<u8>,
    cursor: u64,
    pending_status: u8,
    irq_queue: Vec<u8>,
    cdb_override: Option<Vec<u8>>,
    sense: [u8; 3],
    commands_executed: u64,
    sectors_read: u64,
    register_reads: u64,
    register_writes: u64,
}

/// Upper bound for a buffered transfer (READ of 0xffff blocks is never issued by the BIOS).
const CPS3_SCSI_MAX_STATE_BUFFER: usize = 16 * 1024 * 1024;

impl Cps3Wd33c93 {
    pub fn capture_state(&self) -> Cps3Wd33c93State {
        Cps3Wd33c93State {
            regs: self.regs,
            address: self.address as u8,
            aux: self.aux,
            transfer: match self.transfer {
                Transfer::Idle => 0,
                Transfer::DataIn => 1,
                Transfer::DataOut => 2,
            },
            buffer: self.buffer.clone(),
            cursor: self.cursor as u64,
            pending_status: self.pending_status,
            irq_queue: self.irq_queue.iter().copied().collect(),
            cdb_override: self.cdb_override.clone(),
            sense: [
                self.target.sense.key,
                self.target.sense.asc,
                self.target.sense.ascq,
            ],
            commands_executed: self.target.commands_executed,
            sectors_read: self.target.sectors_read,
            register_reads: self.register_reads,
            register_writes: self.register_writes,
        }
    }

    pub fn restore_state(&mut self, state: Cps3Wd33c93State) -> Result<(), &'static str> {
        if state.address >= 0x20
            || state.buffer.len() > CPS3_SCSI_MAX_STATE_BUFFER
            || state.irq_queue.len() > 16
        {
            return Err("SCSI controller state out of range");
        }
        let transfer = match state.transfer {
            0 => Transfer::Idle,
            1 => Transfer::DataIn,
            2 => Transfer::DataOut,
            _ => return Err("SCSI transfer phase"),
        };
        let cursor = usize::try_from(state.cursor).map_err(|_| "SCSI cursor")?;
        if transfer == Transfer::DataIn && cursor > state.buffer.len() {
            return Err("SCSI data-in cursor");
        }
        self.regs = state.regs;
        self.address = usize::from(state.address);
        self.aux = state.aux;
        self.transfer = transfer;
        self.buffer = state.buffer;
        self.cursor = cursor;
        self.pending_status = state.pending_status;
        self.irq_queue = state.irq_queue.into_iter().collect();
        self.cdb_override = state.cdb_override;
        self.target.sense = Sense {
            key: state.sense[0],
            asc: state.sense[1],
            ascq: state.sense[2],
        };
        self.target.commands_executed = state.commands_executed;
        self.target.sectors_read = state.sectors_read;
        self.register_reads = state.register_reads;
        self.register_writes = state.register_writes;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(sectors: u32) -> Cps3CdImageHandle {
        let mut data = vec![0_u8; sectors as usize * CPS3_CD_SECTOR_BYTES];
        for (i, chunk) in data.chunks_mut(CPS3_CD_SECTOR_BYTES).enumerate() {
            chunk[0] = i as u8;
            chunk[2047] = 0xa5;
        }
        cps3_cd_image_handle(Cps3MemoryCdImage::new(data))
    }

    fn write(c: &mut Cps3Wd33c93, reg: u8, value: u8) {
        c.write_address(reg);
        c.write_register(value);
    }

    /// Issues a Select-and-Transfer with `cdb`, drains DATA IN, returns (data, scsi status, target status).
    fn run(c: &mut Cps3Wd33c93, cdb: &[u8], count: u32) -> (Vec<u8>, u8, u8) {
        c.write_address(REG_CDB1 as u8);
        for b in cdb {
            c.write_register(*b);
        }
        write(c, REG_DEST_ID as u8, CPS3_CDROM_SCSI_ID);
        c.write_address(REG_COUNT_HI as u8);
        c.write_register((count >> 16) as u8);
        c.write_register((count >> 8) as u8);
        c.write_register(count as u8);
        write(c, REG_COMMAND as u8, 0x09);
        let mut data = Vec::new();
        c.write_address(REG_DATA as u8);
        while c.read_aux_status() & AUX_DBR != 0 {
            data.push(c.read_register());
        }
        assert_ne!(c.read_aux_status() & AUX_INT, 0);
        c.write_address(REG_SCSI_STATUS as u8);
        let status = c.read_register();
        // EDI clear: the bus-free disconnect interrupt follows the completion status.
        assert_ne!(c.read_aux_status() & AUX_INT, 0);
        c.write_address(REG_SCSI_STATUS as u8);
        assert_eq!(c.read_register(), 0x85);
        assert_eq!(
            c.read_aux_status() & AUX_INT,
            0,
            "reading status clears INT"
        );
        c.write_address(REG_TARGET_LUN as u8);
        (data, status, c.read_register())
    }

    #[test]
    fn reset_reports_advanced_mode_when_eaf_set() {
        let mut c = Cps3Wd33c93::new(image(4));
        write(&mut c, 0x00, 0x08 | 7);
        write(&mut c, REG_COMMAND as u8, 0x00);
        assert_ne!(c.read_aux_status() & AUX_INT, 0);
        c.write_address(REG_SCSI_STATUS as u8);
        assert_eq!(c.read_register(), 0x01);
    }

    #[test]
    fn address_register_autoincrements_except_command_and_data() {
        let mut c = Cps3Wd33c93::new(image(1));
        c.write_address(REG_CDB1 as u8);
        c.write_register(0x11);
        c.write_register(0x22);
        assert_eq!(c.regs[REG_CDB1], 0x11);
        assert_eq!(c.regs[REG_CDB1 + 1], 0x22);
        c.write_address(REG_DATA as u8);
        c.write_register(1);
        assert_eq!(c.address, REG_DATA);
    }

    #[test]
    fn test_unit_ready_and_inquiry() {
        let mut c = Cps3Wd33c93::new(image(4));
        let (d, s, t) = run(&mut c, &[0, 0, 0, 0, 0, 0], 0);
        assert!(d.is_empty());
        assert_eq!((s, t), (0x16, 0));
        let (d, s, t) = run(&mut c, &[0x12, 0, 0, 0, 36, 0], 36);
        assert_eq!((s, t), (0x16, 0));
        assert_eq!(d.len(), 36);
        assert_eq!(d[0], 0x05);
        assert_eq!(&d[8..16], b"MATSHITA");
    }

    #[test]
    fn read10_returns_sectors_and_decrements_count() {
        let mut c = Cps3Wd33c93::new(image(8));
        let (d, s, t) = run(&mut c, &[0x28, 0, 0, 0, 0, 3, 0, 0, 2, 0], 4096);
        assert_eq!((s, t), (0x16, 0));
        assert_eq!(d.len(), 4096);
        assert_eq!(d[0], 3);
        assert_eq!(d[2048], 4);
        assert_eq!(d[2047], 0xa5);
        assert_eq!(c.count(), 0);
        assert_eq!(c.target().sectors_read, 2);
    }

    #[test]
    fn read_capacity_toc_and_mode_sense() {
        let mut c = Cps3Wd33c93::new(image(100));
        let (d, _, t) = run(&mut c, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8);
        assert_eq!(t, 0);
        assert_eq!(&d[..], &[0, 0, 0, 99, 0, 0, 8, 0]);
        let (d, _, t) = run(&mut c, &[0x43, 0, 0, 0, 0, 0, 0, 0, 20, 0], 20);
        assert_eq!(t, 0);
        assert_eq!(&d[..4], &[0, 18, 1, 1]);
        assert_eq!(d[6], 1);
        assert_eq!(d[14], 0xaa);
        assert_eq!(&d[16..20], &100_u32.to_be_bytes());
        let (d, _, _) = run(&mut c, &[0x43, 2, 0, 0, 0, 0, 0, 0, 20, 0], 20);
        assert_eq!(&d[8..12], &[0, 0, 2, 0]); // MSF 00:02:00 for LBA 0
        let (d, _, t) = run(&mut c, &[0x1a, 0, 0, 0, 12, 0], 12);
        assert_eq!(t, 0);
        assert_eq!(&d[10..12], &[0x08, 0x00]);
    }

    #[test]
    fn out_of_range_read_and_unknown_command_set_sense() {
        let mut c = Cps3Wd33c93::new(image(4));
        let (_, _, t) = run(&mut c, &[0x28, 0, 0, 0, 0, 4, 0, 0, 1, 0], 2048);
        assert_eq!(t, STATUS_CHECK_CONDITION);
        let (d, _, t) = run(&mut c, &[0x03, 0, 0, 0, 18, 0], 18);
        assert_eq!(t, 0);
        assert_eq!((d[2], d[12]), (0x05, 0x21));
        let (_, _, t) = run(&mut c, &[0xd8, 0, 0, 0, 0, 0, 0, 0, 0, 0], 0);
        assert_eq!(t, STATUS_CHECK_CONDITION);
    }

    #[test]
    fn selecting_absent_target_times_out() {
        let mut c = Cps3Wd33c93::new(image(1));
        write(&mut c, REG_DEST_ID as u8, 3);
        write(&mut c, REG_COMMAND as u8, 0x09);
        c.write_address(REG_SCSI_STATUS as u8);
        assert_eq!(c.read_register(), 0x42);
    }

    #[test]
    fn state_round_trip_mid_data_in_transfer() {
        let mut a = Cps3Wd33c93::new(image(8));
        a.write_address(REG_CDB1 as u8);
        for b in [0x28, 0, 0, 0, 0, 2, 0, 0, 2, 0] {
            a.write_register(b);
        }
        write(&mut a, REG_DEST_ID as u8, CPS3_CDROM_SCSI_ID);
        a.write_address(REG_COUNT_HI as u8);
        a.write_register(0);
        a.write_register(0x10);
        a.write_register(0);
        write(&mut a, REG_COMMAND as u8, 0x09);
        a.write_address(REG_DATA as u8);
        let first: Vec<u8> = (0..1000).map(|_| a.read_register()).collect();
        assert_eq!(first[0], 2);
        let saved = a.capture_state();
        let mut b = Cps3Wd33c93::new(image(8));
        b.restore_state(saved.clone()).unwrap();
        assert_eq!(b.capture_state(), saved);
        let drain = |c: &mut Cps3Wd33c93| {
            let mut out = Vec::new();
            while c.read_aux_status() & AUX_DBR != 0 {
                out.push(c.read_register());
            }
            c.write_address(REG_SCSI_STATUS as u8);
            (out, c.read_register(), c.read_register())
        };
        let (ra, sa, _) = drain(&mut a);
        let (rb, sb, _) = drain(&mut b);
        assert_eq!(ra, rb);
        assert_eq!(ra.len(), 4096 - 1000);
        assert_eq!(ra[2048 - 1000], 3);
        assert_eq!((sa, sb), (0x16, 0x16));
        assert_eq!(a.capture_state(), b.capture_state());
        let mut empty = Cps3Wd33c93::without_drive();
        write(&mut empty, REG_DEST_ID as u8, CPS3_CDROM_SCSI_ID);
        write(&mut empty, REG_COMMAND as u8, 0x09);
        empty.write_address(REG_SCSI_STATUS as u8);
        assert_eq!(empty.read_register(), 0x42);
        let mut bad = saved;
        bad.transfer = 9;
        assert!(b.restore_state(bad).is_err());
    }
}
