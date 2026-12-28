use super::*;

impl System16MainCpuBus {
    pub(crate) fn restore_media(&mut self, runtime: &Self) -> Result<(), String> {
        if self.family != runtime.family
            || self.tilemap_16b_alt != runtime.tilemap_16b_alt
            || self.dip_switches != runtime.dip_switches
        {
            return Err("System16 state board configuration mismatch".into());
        }
        for (name, actual, expected) in [
            ("tile", self.tile_ram.len(), runtime.tile_ram.len()),
            ("text", self.text_ram.len(), SYSTEM16_TEXT_RAM_BYTES),
            ("sprite", self.sprite_ram.len(), SYSTEM16_SPRITE_RAM_BYTES),
            (
                "palette",
                self.palette_ram.len(),
                SYSTEM16_PALETTE_RAM_BYTES,
            ),
            ("work", self.work_ram.len(), runtime.work_ram.len()),
        ] {
            if actual != expected {
                return Err(format!("System16 state {name} RAM size mismatch"));
            }
        }
        // Snapshots are instruction-boundary operations: no synchronous
        // mapper transfer may still own its recursion guard.
        if self.mapper_transfer_active
            || self.held_main_irq_levels & 1 != 0
            || self.tilemap_banks.iter().any(|bank| *bank > 7)
            || self.deferred_ppi_writes.len() > 1024
            || self.sound_events.len() > 1024
            || self
                .deferred_ppi_writes
                .iter()
                .any(|(port, _)| *port > 0x7ff)
        {
            return Err("System16 state has invalid bus latches or deferred writes".into());
        }
        match (&mut self.mapper, &runtime.mapper) {
            (Some(candidate), Some(current)) => candidate.restore_mapping(current)?,
            (None, None) => {}
            _ => return Err("System16 state mapper presence mismatch".into()),
        }
        match (&mut self.fd1094, &runtime.fd1094) {
            (Some(candidate), Some(current)) => candidate.restore_media(current),
            (None, None) => {}
            _ => return Err("System16 state FD1094 presence mismatch".into()),
        }
        if self.custom_io != runtime.custom_io {
            return Err("System16 state custom I/O mismatch".into());
        }
        if self.mcu_sim != runtime.mcu_sim {
            return Err("System16 state MCU simulation mismatch".into());
        }
        match (&mut self.mcu, &runtime.mcu) {
            (Some(candidate), Some(current)) => candidate.set_rom(current.rom().to_vec()),
            (None, None) => {}
            _ => return Err("System16 state MCU presence mismatch".into()),
        }
        self.fd1089_opcodes.clone_from(&runtime.fd1089_opcodes);
        self.program_rom.clone_from(&runtime.program_rom);
        self.tile_rom.clone_from(&runtime.tile_rom);
        self.sprite_rom.clone_from(&runtime.sprite_rom);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::System16SoundBanking;

    #[test]
    fn checkpoint_shares_main_roms_but_owns_writable_memory() {
        let mut media = System16ProductMedia {
            program_rom: vec![0x31; 0x40000],
            tile_rom: vec![0x42; 0x30000],
            sprite_rom: vec![0x53; 0x80000],
            ..Default::default()
        };
        media.extras.fd1089_opcodes = vec![0x64; 0x40000];
        let bus = System16MainCpuBus::from_media(&media);
        let mut checkpoint = bus.clone();
        assert!(Arc::ptr_eq(&bus.program_rom, &checkpoint.program_rom));
        assert!(Arc::ptr_eq(&bus.tile_rom, &checkpoint.tile_rom));
        assert!(Arc::ptr_eq(&bus.sprite_rom, &checkpoint.sprite_rom));
        assert!(Arc::ptr_eq(&bus.fd1089_opcodes, &checkpoint.fd1089_opcodes));
        checkpoint.work_ram[0] = 0xaa;
        checkpoint.tile_ram[0] = 0xbb;
        checkpoint.sprite_ram[0] = 0xcc;
        assert_eq!(bus.work_ram[0], 0);
        assert_eq!(bus.tile_ram[0], 0);
        assert_eq!(bus.sprite_ram[0], 0);
    }

    #[test]
    fn bus_state_rebuilds_mapper_and_rejects_bad_ram_and_transient_guard() {
        // No ROM is needed to exercise map reconstruction and device ownership.
        let media = System16ProductMedia {
            layout_id: "state".into(),
            program_set: "state",
            family: System16BoardFamily::System16B,
            program_rom: vec![0; 0x40000],
            tile_rom: vec![],
            sprite_rom: vec![],
            sound_rom: vec![],
            sound_banking: System16SoundBanking::Board171_5797,
            n7751_program: vec![],
            n7751_data: vec![],
            dip_switches: System16DipSwitches {
                dsw1: 0xff,
                dsw2: 0xff,
            },
            tilemap_16b_alt: false,
            fd1094_key: Vec::new(),
            extras: Default::default(),
        };
        let runtime = System16MainCpuBus::from_media(&media);
        let mut candidate = runtime.clone();
        candidate.work_ram.pop();
        assert!(candidate.restore_media(&runtime).is_err());
        candidate = runtime.clone();
        candidate.mapper_transfer_active = true;
        assert!(candidate.restore_media(&runtime).is_err());
        candidate = runtime.clone();
        candidate.mapper = None;
        assert!(candidate.restore_media(&runtime).is_err());
    }
}
