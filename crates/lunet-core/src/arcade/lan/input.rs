//! Map a shared cabinet's controls to the two seats in a local network game.

use lgemu_arcade::{ArcadeCabinetButtons, ArcadeCabinetFrameInput};

pub(super) const INPUT_BYTES: usize = 11;

fn pack_buttons(b: ArcadeCabinetButtons) -> u16 {
    u16::from(b.up)
        | u16::from(b.down) << 1
        | u16::from(b.left) << 2
        | u16::from(b.right) << 3
        | u16::from(b.coin) << 4
        | u16::from(b.start) << 5
        | u16::from(b.action1) << 6
        | u16::from(b.action2) << 7
        | u16::from(b.action3) << 8
        | u16::from(b.action4) << 9
        | u16::from(b.action5) << 10
        | u16::from(b.action6) << 11
}

fn unpack_buttons(bits: u16) -> ArcadeCabinetButtons {
    ArcadeCabinetButtons {
        up: bits & 0x001 != 0,
        down: bits & 0x002 != 0,
        left: bits & 0x004 != 0,
        right: bits & 0x008 != 0,
        coin: bits & 0x010 != 0,
        start: bits & 0x020 != 0,
        action1: bits & 0x040 != 0,
        action2: bits & 0x080 != 0,
        action3: bits & 0x100 != 0,
        action4: bits & 0x200 != 0,
        action5: bits & 0x400 != 0,
        action6: bits & 0x800 != 0,
    }
}

#[derive(Clone, Copy)]
pub(super) struct Cabinet {
    pub hosting: bool,
    pub actions: u8,
}

impl Cabinet {
    fn mask(self) -> u16 {
        0x003f | (((1u16 << self.actions.min(6)) - 1) << 6)
    }

    // Both directions pass through the same wired-button mask. None means the
    // surface is detached or that player paused. An idle pad is still Some.
    pub fn encode(self, frame: u64, input: Option<ArcadeCabinetButtons>) -> [u8; INPUT_BYTES] {
        let mut packet = [0; INPUT_BYTES];
        packet[..8].copy_from_slice(&frame.to_le_bytes());
        let bits = pack_buttons(input.unwrap_or_default()) & self.mask();
        packet[8..10].copy_from_slice(&bits.to_le_bytes());
        packet[10] = u8::from(input.is_none());
        packet
    }

    pub fn decode(
        self,
        frame: u64,
        packet: &[u8; INPUT_BYTES],
    ) -> Result<Option<ArcadeCabinetButtons>, String> {
        if packet[..8] != frame.to_le_bytes() {
            return Err("双方游戏帧不同步，请重新创建房间".into());
        }
        let bits = u16::from_le_bytes([packet[8], packet[9]]);
        match packet[10] {
            0 if bits & !self.mask() == 0 => Ok(Some(unpack_buttons(bits))),
            1 if bits == 0 => Ok(None),
            _ => Err("收到无效的街机按键数据".into()),
        }
    }

    pub fn seats(
        self,
        local: ArcadeCabinetButtons,
        remote: ArcadeCabinetButtons,
    ) -> ArcadeCabinetFrameInput {
        let (player1, player2) = if self.hosting {
            (local, remote)
        } else {
            (remote, local)
        };
        ArcadeCabinetFrameInput {
            player1,
            player2,
            ..Default::default()
        }
    }
}
