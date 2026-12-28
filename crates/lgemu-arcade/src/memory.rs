use lgemu_m68k::M68kBus;
use serde::{Deserialize, Serialize};

use crate::audio::{AUDIO_FRAMES_PER_VIDEO_FRAME, AUDIO_REGISTER_BYTES, ArcadeAudioDevice};
use crate::input::ArcadeFrameInput;

pub const PROGRAM_RAM_BASE: u32 = 0x0000_0000;
pub const PROGRAM_RAM_SIZE: usize = 256 * 1024;
pub const PROGRAM_RAM_END: u32 = PROGRAM_RAM_BASE + PROGRAM_RAM_SIZE as u32;

/// Guest-owned RGBA framebuffer for the LGARC M68K v1 board.
pub const VIDEO_RAM_BASE: u32 = 0x0080_0000;
pub const FRAME_WIDTH: usize = 320;
pub const FRAME_HEIGHT: usize = 224;
pub const VRAM_SIZE: usize = FRAME_WIDTH * FRAME_HEIGHT * 4;
pub const VIDEO_RAM_END: u32 = VIDEO_RAM_BASE + VRAM_SIZE as u32;

/// Phase-2 LGARC input IO window (not a real board map).
pub const IO_BASE: u32 = 0x00A0_0000;
pub const IO_SIZE: usize = 0x20;
pub const IO_END: u32 = IO_BASE + IO_SIZE as u32;
/// Two-voice deterministic PSG MMIO window for LGARC M68K v1.
pub const AUDIO_BASE: u32 = IO_END;
pub const AUDIO_SIZE: usize = AUDIO_REGISTER_BYTES;
pub const AUDIO_END: u32 = AUDIO_BASE + AUDIO_SIZE as u32;
/// Player 1 controls (active-low): bit0=up … bit3=right, bit4=coin, bit5=start, bit6..9=btn1..4
pub const IO_OFF_P1: usize = 0x00;
/// Player 2 controls (active-low), same bit layout.
pub const IO_OFF_P2: usize = 0x02;
/// Coin counters (active-high sticky; guest may write-1-to-clear).
pub const IO_OFF_COIN: usize = 0x04;
/// DIP switches (active-low open=1). Guest-readable; writes latch.
pub const IO_OFF_DIP: usize = 0x06;
/// Watchdog countdown (frames remaining). Write reloads; 0 write → default period.
pub const IO_OFF_WATCHDOG: usize = 0x08;
/// Watchdog control: bit0=enable, bit1=fired (sticky, write-1-to-clear).
pub const IO_OFF_WATCHDOG_CTRL: usize = 0x0A;
pub const WATCHDOG_CTRL_ENABLE: u16 = 1 << 0;
pub const WATCHDOG_CTRL_FIRED: u16 = 1 << 1;
/// Sticky status: last timeout reloaded the countdown (write-1-to-clear).
pub const WATCHDOG_CTRL_RELOADED: u16 = 1 << 2;
/// Guest-readable cumulative FIRED count (low 16 bits; host clears only via reset).
pub const IO_OFF_WATCHDOG_FIRED_COUNT: usize = 0x0C;
/// Watchdog kick alias: any write reloads the countdown (same as writing WATCHDOG).
pub const IO_OFF_WATCHDOG_KICK: usize = 0x0E;
/// IRQ pending (sticky): bits 1..=7 = levels 1..=7; write-1-to-clear acknowledges.
pub const IO_OFF_IRQ_PENDING: usize = 0x10;
/// Phase-2: watchdog timeout also raises this autovector level (sticky pending).
pub const WATCHDOG_IRQ_LEVEL: u8 = 6;
/// Phase-2: end-of-frame VBlank stub raises this autovector level (sticky pending).
pub const VBLANK_IRQ_LEVEL: u8 = 2;
/// Phase-2: coin button rising-edge raises this autovector level (sticky pending).
pub const COIN_IRQ_LEVEL: u8 = 3;
/// Phase-2: DIP switch change (any bit) raises this autovector level (sticky pending).
pub const DIP_IRQ_LEVEL: u8 = 4;
pub const WATCHDOG_DEFAULT_PERIOD: u16 = 0x0010;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Memory {
    pub program_ram: Vec<u8>,
    pub vram: Vec<u8>,
    pub io: Vec<u8>,
    pub audio: ArcadeAudioDevice,
    /// Set by STOP; console clears after ending the frame early.
    pub halt_requested: bool,
    /// How many times the watchdog timeout reset path reloaded the counter.
    #[serde(default)]
    pub watchdog_timeout_resets: u32,
    /// Set when timeout should reload CPU SSP/PC from vectors at $0/$4.
    #[serde(default)]
    pub watchdog_vector_reset_pending: bool,
    /// Prior-frame P1 coin button (rising-edge IRQ detection).
    #[serde(default)]
    pub coin_prev_p1: bool,
    /// Prior-frame P2 coin button (rising-edge IRQ detection).
    #[serde(default)]
    pub coin_prev_p2: bool,
}

impl Memory {
    pub fn new() -> Self {
        let mut io = vec![0xFF; IO_SIZE]; // active-low pads released
        io[IO_OFF_COIN] = 0;
        io[IO_OFF_COIN + 1] = 0;
        // DIP default: all open (0xFFFF)
        io[IO_OFF_DIP..IO_OFF_DIP + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        io[IO_OFF_WATCHDOG..IO_OFF_WATCHDOG + 2]
            .copy_from_slice(&WATCHDOG_DEFAULT_PERIOD.to_le_bytes());
        io[IO_OFF_WATCHDOG_CTRL..IO_OFF_WATCHDOG_CTRL + 2].copy_from_slice(&0u16.to_le_bytes());
        io[IO_OFF_WATCHDOG_FIRED_COUNT..IO_OFF_WATCHDOG_FIRED_COUNT + 2]
            .copy_from_slice(&0u16.to_le_bytes());
        io[IO_OFF_IRQ_PENDING..IO_OFF_IRQ_PENDING + 2].copy_from_slice(&0u16.to_le_bytes());
        Self {
            program_ram: vec![0; PROGRAM_RAM_SIZE],
            vram: vec![0; VRAM_SIZE],
            io,
            audio: ArcadeAudioDevice::new(),
            halt_requested: false,
            watchdog_timeout_resets: 0,
            watchdog_vector_reset_pending: false,
            coin_prev_p1: false,
            coin_prev_p2: false,
        }
    }

    /// Sticky pending mask for IRQ levels 1..=7 (bits 1..=7).
    pub fn irq_pending(&self) -> u16 {
        u16::from_le_bytes([self.io[IO_OFF_IRQ_PENDING], self.io[IO_OFF_IRQ_PENDING + 1]])
    }

    /// Mark level 1..=7 pending (OR into sticky status). Does not autovector.
    pub fn raise_irq_pending(&mut self, level: u8) {
        let level = level.clamp(1, 7);
        let bit = 1u16 << level;
        let next = self.irq_pending() | bit;
        self.io[IO_OFF_IRQ_PENDING..IO_OFF_IRQ_PENDING + 2].copy_from_slice(&next.to_le_bytes());
    }

    /// Write-1-to-clear acknowledge for pending IRQ bits (levels 1..=7).
    /// Bit0 and bits ≥8 in the mask are ignored (no latch, no clear).
    pub fn acknowledge_irq(&mut self, mask: u16) -> u16 {
        let clear = mask & 0x00FE; // bits 1..=7 only
        let prev = self.irq_pending();
        let next = prev & !clear;
        self.io[IO_OFF_IRQ_PENDING..IO_OFF_IRQ_PENDING + 2].copy_from_slice(&next.to_le_bytes());
        prev & clear // bits actually cleared
    }

    /// Phase-2 VBlank stub: latch sticky pending for guest poll/ack each frame.
    pub fn tick_vblank_irq(&mut self) {
        self.raise_irq_pending(VBLANK_IRQ_LEVEL);
    }

    /// Raise multiple sticky pending levels (bits 1..=7 of `mask`) without autovector.
    pub fn raise_irq_pending_mask(&mut self, mask: u16) {
        let next = self.irq_pending() | (mask & 0x00FE);
        self.io[IO_OFF_IRQ_PENDING..IO_OFF_IRQ_PENDING + 2].copy_from_slice(&next.to_le_bytes());
    }

    /// Advance Phase-2 watchdog one frame. On timeout: fire, halt, reload countdown.
    pub fn tick_watchdog(&mut self) {
        let ctrl = u16::from_le_bytes([
            self.io[IO_OFF_WATCHDOG_CTRL],
            self.io[IO_OFF_WATCHDOG_CTRL + 1],
        ]);
        if ctrl & WATCHDOG_CTRL_ENABLE == 0 {
            return;
        }
        let mut count =
            u16::from_le_bytes([self.io[IO_OFF_WATCHDOG], self.io[IO_OFF_WATCHDOG + 1]]);
        if count == 0 {
            self.watchdog_timeout_reset(ctrl);
            return;
        }
        count -= 1;
        self.io[IO_OFF_WATCHDOG..IO_OFF_WATCHDOG + 2].copy_from_slice(&count.to_le_bytes());
        if count == 0 {
            self.watchdog_timeout_reset(ctrl);
        }
    }

    /// Timeout reset path: sticky FIRED+RELOADED, reload period, request halt,
    /// and latch watchdog IRQ pending (guest ack via `$10` W1C).
    fn watchdog_timeout_reset(&mut self, ctrl: u16) {
        let next = ctrl | WATCHDOG_CTRL_FIRED | WATCHDOG_CTRL_RELOADED;
        self.io[IO_OFF_WATCHDOG_CTRL..IO_OFF_WATCHDOG_CTRL + 2]
            .copy_from_slice(&next.to_le_bytes());
        self.io[IO_OFF_WATCHDOG..IO_OFF_WATCHDOG + 2]
            .copy_from_slice(&WATCHDOG_DEFAULT_PERIOD.to_le_bytes());
        self.watchdog_timeout_resets = self.watchdog_timeout_resets.saturating_add(1);
        let fired = (self.watchdog_timeout_resets.min(u16::MAX as u32)) as u16;
        self.io[IO_OFF_WATCHDOG_FIRED_COUNT..IO_OFF_WATCHDOG_FIRED_COUNT + 2]
            .copy_from_slice(&fired.to_le_bytes());
        self.halt_requested = true;
        self.raise_irq_pending(WATCHDOG_IRQ_LEVEL);
        // Soft RESET via vectors only when initial PC vector is programmed.
        if let Ok(pc) = self.read32(4)
            && pc != 0
            && pc & 1 == 0
        {
            self.watchdog_vector_reset_pending = true;
        }
    }

    pub fn take_watchdog_vector_reset(&mut self) -> bool {
        let pending = self.watchdog_vector_reset_pending;
        self.watchdog_vector_reset_pending = false;
        pending
    }

    /// Latch dual-pad state into Phase-2 IO ports for guest polling.
    /// Coin counters still increment every held frame; coin IRQ is rising-edge only.
    pub fn set_input_ports(&mut self, input: ArcadeFrameInput) {
        let p1 = pack_pad_active_low(input.player1);
        let p2 = pack_pad_active_low(input.player2);
        self.io[IO_OFF_P1..IO_OFF_P1 + 2].copy_from_slice(&p1.to_le_bytes());
        self.io[IO_OFF_P2..IO_OFF_P2 + 2].copy_from_slice(&p2.to_le_bytes());
        let p1_edge = input.player1.coin && !self.coin_prev_p1;
        let p2_edge = input.player2.coin && !self.coin_prev_p2;
        if input.player1.coin {
            self.io[IO_OFF_COIN] = self.io[IO_OFF_COIN].saturating_add(1);
        }
        if input.player2.coin {
            self.io[IO_OFF_COIN + 1] = self.io[IO_OFF_COIN + 1].saturating_add(1);
        }
        if p1_edge || p2_edge {
            self.raise_irq_pending(COIN_IRQ_LEVEL);
        }
        self.coin_prev_p1 = input.player1.coin;
        self.coin_prev_p2 = input.player2.coin;
    }

    pub fn render_audio(&mut self, output: &mut Vec<f32>) {
        self.audio
            .render_interleaved(output, AUDIO_FRAMES_PER_VIDEO_FRAME);
    }

    pub fn take_halt_request(&mut self) -> bool {
        let halt = self.halt_requested;
        self.halt_requested = false;
        halt
    }

    pub fn contains_range(&self, address: u32, size: u32) -> bool {
        let Some(end) = address.checked_add(size) else {
            return false;
        };
        end <= PROGRAM_RAM_END
    }

    pub fn read8(&self, address: u32) -> Result<u8, String> {
        if let Some(offset) = self.video_offset(address, 1) {
            return Ok(self.vram[offset]);
        }
        if let Some(offset) = self.audio_offset(address, 1) {
            return Ok(self.audio.read8(offset));
        }
        if let Some(offset) = self.io_offset(address, 1) {
            return Ok(self.io[offset]);
        }
        let offset = self.prog_offset(address, 1)?;
        Ok(self.program_ram[offset])
    }

    pub fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        if let Some(offset) = self.video_offset(address, 1) {
            self.vram[offset] = value;
            return Ok(());
        }
        if let Some(offset) = self.audio_offset(address, 1) {
            self.audio.write8(offset, value);
            return Ok(());
        }
        if let Some(offset) = self.io_offset(address, 1) {
            if offset == IO_OFF_COIN || offset == IO_OFF_COIN + 1 {
                // write-1-to-clear coin nibble
                self.io[offset] &= !value;
            } else if offset == IO_OFF_IRQ_PENDING {
                let _ = self.acknowledge_irq(u16::from(value));
            } else if offset == IO_OFF_IRQ_PENDING + 1 {
                // High byte cannot hold levels 1..=7; acknowledge is a no-op.
                let _ = self.acknowledge_irq(u16::from(value) << 8);
            } else if offset == IO_OFF_DIP || offset == IO_OFF_DIP + 1 {
                let old = self.io[offset];
                self.io[offset] = value;
                if old != value {
                    self.raise_irq_pending(DIP_IRQ_LEVEL);
                }
            } else {
                self.io[offset] = value;
            }
            return Ok(());
        }
        let offset = self.prog_offset(address, 1)?;
        self.program_ram[offset] = value;
        Ok(())
    }

    pub fn read16(&self, address: u32) -> Result<u16, String> {
        if address & 1 != 0 {
            return Err(format!("unaligned arcade halfword read at {address:#010x}"));
        }
        if let Some(offset) = self.video_offset(address, 2) {
            return Ok(u16::from_be_bytes([
                self.vram[offset],
                self.vram[offset + 1],
            ]));
        }
        if let Some(offset) = self.audio_offset(address, 2) {
            return Ok(self.audio.read16(offset));
        }
        if let Some(offset) = self.io_offset(address, 2) {
            return Ok(u16::from_le_bytes([self.io[offset], self.io[offset + 1]]));
        }
        let offset = self.prog_offset(address, 2)?;
        Ok(u16::from_be_bytes([
            self.program_ram[offset],
            self.program_ram[offset + 1],
        ]))
    }

    pub fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        if address & 1 != 0 {
            return Err(format!(
                "unaligned arcade halfword write at {address:#010x}"
            ));
        }
        if let Some(offset) = self.video_offset(address, 2) {
            self.vram[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
            return Ok(());
        }
        if let Some(offset) = self.audio_offset(address, 2) {
            self.audio.write16(offset, value);
            return Ok(());
        }
        if let Some(offset) = self.io_offset(address, 2) {
            let bytes = value.to_le_bytes();
            if offset == IO_OFF_COIN {
                self.io[offset] &= !bytes[0];
                self.io[offset + 1] &= !bytes[1];
            } else if offset == IO_OFF_WATCHDOG || offset == IO_OFF_WATCHDOG_KICK {
                let reload = if value == 0 {
                    WATCHDOG_DEFAULT_PERIOD
                } else {
                    value
                };
                self.io[IO_OFF_WATCHDOG..IO_OFF_WATCHDOG + 2]
                    .copy_from_slice(&reload.to_le_bytes());
            } else if offset == IO_OFF_WATCHDOG_CTRL {
                let old = u16::from_le_bytes([self.io[offset], self.io[offset + 1]]);
                // bit0 = enable from value; bit1/bit2 write-1-to-clear sticky status.
                let mut next = value & WATCHDOG_CTRL_ENABLE;
                if value & WATCHDOG_CTRL_FIRED == 0 {
                    next |= old & WATCHDOG_CTRL_FIRED;
                }
                if value & WATCHDOG_CTRL_RELOADED == 0 {
                    next |= old & WATCHDOG_CTRL_RELOADED;
                }
                self.io[offset..offset + 2].copy_from_slice(&next.to_le_bytes());
            } else if offset == IO_OFF_WATCHDOG_FIRED_COUNT {
                // Read-only cumulative FIRED count.
            } else if offset == IO_OFF_IRQ_PENDING {
                let _ = self.acknowledge_irq(value);
            } else if offset == IO_OFF_DIP {
                let old = u16::from_le_bytes([self.io[offset], self.io[offset + 1]]);
                self.io[offset] = bytes[0];
                self.io[offset + 1] = bytes[1];
                // Any DIP latch change raises sticky L4 (guest ack via `$10` W1C).
                if old != value {
                    self.raise_irq_pending(DIP_IRQ_LEVEL);
                }
            } else {
                self.io[offset] = bytes[0];
                self.io[offset + 1] = bytes[1];
            }
            return Ok(());
        }
        let offset = self.prog_offset(address, 2)?;
        self.program_ram[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
        Ok(())
    }

    pub fn read32(&self, address: u32) -> Result<u32, String> {
        if address & 1 != 0 {
            return Err(format!("unaligned arcade word read at {address:#010x}"));
        }
        let hi = self.read16(address)? as u32;
        let lo = self.read16(address.wrapping_add(2))? as u32;
        Ok((hi << 16) | lo)
    }

    pub fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        self.write16(address, (value >> 16) as u16)?;
        self.write16(address.wrapping_add(2), value as u16)
    }

    pub fn load_program(&mut self, address: u32, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Err("arcade program image is empty".to_string());
        }
        let offset = self.prog_offset(address, bytes.len() as u32)?;
        self.program_ram[offset..offset + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    fn prog_offset(&self, address: u32, size: u32) -> Result<usize, String> {
        if !self.contains_range(address, size) {
            return Err(format!(
                "arcade address {address:#010x} (+{size}) is outside program RAM"
            ));
        }
        Ok((address - PROGRAM_RAM_BASE) as usize)
    }

    fn io_offset(&self, address: u32, size: u32) -> Option<usize> {
        let end = address.checked_add(size)?;
        if address >= IO_BASE && end <= IO_END {
            Some((address - IO_BASE) as usize)
        } else {
            None
        }
    }

    fn video_offset(&self, address: u32, size: u32) -> Option<usize> {
        let end = address.checked_add(size)?;
        if address >= VIDEO_RAM_BASE && end <= VIDEO_RAM_END {
            Some((address - VIDEO_RAM_BASE) as usize)
        } else {
            None
        }
    }

    fn audio_offset(&self, address: u32, size: u32) -> Option<usize> {
        let end = address.checked_add(size)?;
        if address >= AUDIO_BASE && end <= AUDIO_END {
            Some((address - AUDIO_BASE) as usize)
        } else {
            None
        }
    }
}

fn pack_pad_active_low(pad: crate::input::ArcadePad) -> u16 {
    let mut bits = 0x03FFu16;
    if pad.up {
        bits &= !(1 << 0);
    }
    if pad.down {
        bits &= !(1 << 1);
    }
    if pad.left {
        bits &= !(1 << 2);
    }
    if pad.right {
        bits &= !(1 << 3);
    }
    if pad.coin {
        bits &= !(1 << 4);
    }
    if pad.start {
        bits &= !(1 << 5);
    }
    if pad.button1 {
        bits &= !(1 << 6);
    }
    if pad.button2 {
        bits &= !(1 << 7);
    }
    if pad.button3 {
        bits &= !(1 << 8);
    }
    if pad.button4 {
        bits &= !(1 << 9);
    }
    bits
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

impl M68kBus for Memory {
    fn read8(&self, address: u32) -> Result<u8, String> {
        Memory::read8(self, address)
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        Memory::read16(self, address)
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        Memory::read32(self, address)
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        Memory::write8(self, address, value)
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        Memory::write16(self, address, value)
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        Memory::write32(self, address, value)
    }

    fn halt_requested(&self) -> bool {
        self.halt_requested
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halt_requested = halted;
    }

    fn raise_irq_pending(&mut self, level: u8) {
        Memory::raise_irq_pending(self, level);
    }
}
