//! Exact no-CD media and execution bridge to the board-owned CPS-3 core.
use super::*;
use lgemu_cps3::{
    Cps3CabinetButtons, Cps3CabinetInput, Cps3NoCdResearchBoardManifest,
    Cps3NoCdResearchBoundMedia, Cps3NoCdResearchSession,
};

/// A merged parent ZIP and its no-CD set name select the same fixed profile.
/// The parent name alone cannot distinguish an installed set from a CD BIOS.
fn manifest(identity: &Path) -> Result<Cps3NoCdResearchBoardManifest, String> {
    let stem = archive_stem(identity)
        .ok_or("CPS-3 archive identity missing file stem")?
        .to_ascii_lowercase();
    match stem.as_str() {
        "sfiii" | "sfiiin" => lgemu_cps3::sfiiin_research_board_manifest(),
        "sfiii2" | "sfiii2n" => lgemu_cps3::sfiii2n_research_board_manifest(),
        "sfiii3" | "sfiii3n" => lgemu_cps3::sfiii3n_research_board_manifest(),
        "jojo" | "jojon" => lgemu_cps3::jojon_research_board_manifest(),
        "jojoba" | "jojobanr1" => lgemu_cps3::jojobanr1_research_board_manifest(),
        "redearth" | "redearthn" => lgemu_cps3::redearthn_research_board_manifest(),
        _ => return Err(format!("Unsupported CPS-3 no-CD archive '{stem}'")),
    }
    .map_err(|error| error.to_string())
}

pub(super) fn select(identity: &Path, probe: &ArcadeArchiveProbe) -> ArcadeArchiveSelection {
    let profile = match manifest(identity) {
        Ok(profile) => profile,
        Err(error) => return ArcadeArchiveSelection::Rejected(error),
    };
    // Match the single-archive resolver's path rules. Only the resolver checks
    // duplicate members, exact lengths and hashes against the actual bytes.
    let normalize = |name: &str| name.replace('\\', "/").to_ascii_lowercase();
    let names: std::collections::HashSet<_> = probe
        .file_names
        .iter()
        .map(|name| normalize(name))
        .collect();
    for rom in &profile.arcade_set_manifest().roms {
        if !rom
            .sources
            .iter()
            .any(|s| names.contains(&normalize(&s.member_path)))
        {
            return ArcadeArchiveSelection::Rejected(format!(
                "Incomplete CPS-3 no-CD set {}: missing {}",
                profile.selected_set_id(),
                rom.id
            ));
        }
    }
    ArcadeArchiveSelection::Candidate
}

pub(super) fn parse(
    identity: &Path,
    reader: &mut dyn ReadSeek,
    bytes: u64,
) -> Result<Box<dyn ArcadeMediaBackend>, String> {
    let profile = manifest(identity)?;
    let media = profile
        .resolve_from_zip_reader(reader, bytes)
        .map_err(|error| error.to_string())?;
    let layout = media.selected_set_id().to_owned();
    Ok(Box::new(Media { layout, media }))
}

struct Media {
    layout: String,
    media: Cps3NoCdResearchBoundMedia,
}
impl ArcadeMediaBackend for Media {
    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::CapcomCps3
    }
    fn layout_id(&self) -> Option<&str> {
        Some(&self.layout)
    }
    fn into_runtime(self: Box<Self>) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        self.into_local_diagnostic_runtime()
    }
    fn into_local_diagnostic_runtime(
        self: Box<Self>,
    ) -> Result<Box<dyn ArcadeRuntimeBackend>, String> {
        let session =
            Cps3NoCdResearchSession::new(self.media).map_err(|error| error.to_string())?;
        Ok(Box::new(Runtime {
            layout: self.layout,
            session,
            audio: Vec::new(),
            published: PublishedFrame::placeholder(opaque_black_framebuffer(
                lgemu_cps3::CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES,
            )),
        }))
    }
}

/// Cloning copies CPU, writable buses, timing, renderer and audio cursors; only
/// immutable ROM backing remains shared. It never reopens media or resets CPUs.
#[derive(Clone)]
struct Runtime {
    layout: String,
    session: Cps3NoCdResearchSession,
    audio: Vec<f32>,
    /// Borrows the session's RGBA output; see [`PublishedFrame`]. A `run_frame` error after the
    /// session started drawing therefore publishes that partial frame (intentional trade-off).
    published: PublishedFrame,
}
impl ArcadeRuntimeBackend for Runtime {
    fn clone_box(&self) -> Box<dyn ArcadeRuntimeBackend> {
        Box::new(self.clone())
    }
    fn board_id(&self) -> ArcadeBoardId {
        ArcadeBoardId::CapcomCps3
    }
    fn game_title(&self) -> &str {
        &self.layout
    }
    fn media_layout_id(&self) -> Option<&str> {
        Some(&self.layout)
    }
    fn display_rotation(&self) -> ArcadeDisplayRotation {
        ArcadeDisplayRotation::None
    }
    fn frame(&self) -> u64 {
        self.session
            .last_frame()
            .map_or(0, |frame| frame.saturating_add(1))
    }
    fn cpu_cycles(&self) -> u64 {
        self.session.total_minimum_core_cycles()
    }
    fn diagnostic_program_counter(&self) -> u32 {
        self.session.cpu_checkpoint().pc
    }
    fn run_frame(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_frame_with(input, true)
    }
    /// Same CPU, device, interrupt and PCM work as [`Self::run_frame`]; the published frame
    /// keeps showing the last composed (or restored) picture.
    fn run_frame_without_presentation(
        &mut self,
        input: ArcadeCabinetFrameInput,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        self.run_frame_with(input, false)
    }
    fn framebuffer(&self) -> &[u8] {
        // A completed frame always leaves published RGBA output (checked in `run_frame`), and
        // the session never withdraws it, so the empty fallback is unreachable once the
        // placeholder has been released.
        self.published
            .resolve(self.session.rgba_framebuffer().unwrap_or_default())
    }
    fn drain_audio_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio)
    }
    fn save_state(&self) -> Result<Vec<u8>, String> {
        saved_state::BoardState::capture(
            self.board_id(),
            &self.layout,
            self.session
                .save_state()
                .map_err(|error| error.to_string())?,
            self.framebuffer(),
            &self.audio,
            saved_state::CpuTrace {
                pc: self.diagnostic_program_counter(),
                cycles: self.cpu_cycles(),
                instructions: None,
            },
        )
        .encode(self.board_id(), &self.layout)
    }
    fn room_state_image(&self) -> Result<Vec<u8>, String> {
        saved_state::RoomState::encode(
            self.board_id(),
            &self.layout,
            self.session
                .save_room_state()
                .map_err(|error| error.to_string())?,
            self.diagnostic_program_counter(),
            self.cpu_cycles(),
            None,
        )
    }
    fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let state = saved_state::BoardState::decode(bytes, self.board_id(), &self.layout)?;
        let mut staged = self.clone();
        staged
            .session
            .load_state(&state.core)
            .map_err(|error| error.to_string())?;
        staged.published.restore(state.framebuffer);
        staged.audio = state.audio;
        *self = staged;
        Ok(())
    }
    fn export_nvram(&self) -> Option<Vec<u8>> {
        self.session.export_eeprom_nvram()
    }
    fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.session.import_eeprom_nvram(bytes)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

impl Runtime {
    fn run_frame_with(
        &mut self,
        input: ArcadeCabinetFrameInput,
        compose: bool,
    ) -> Result<ArcadeMachineFrameSummary, String> {
        let before = self.session.total_instructions();
        let input = cps3_input(input);
        if compose {
            self.session.run_frame(input)
        } else {
            self.session.run_frame_without_presentation(input)
        }
        .map_err(|error| error.to_string())?;
        if compose {
            self.session
                .rgba_framebuffer()
                .ok_or("CPS-3 completed frame without RGBA output")?;
            // The session's RGBA output is the published frame from here on, as the former
            // copy was.
            self.published.core_completed_frame();
        }
        let samples = self
            .session
            .stereo_audio_i16()
            .ok_or("CPS-3 completed frame without PCM output")?;
        self.audio.clear();
        self.audio
            .extend(samples.iter().map(|sample| f32::from(*sample) / 32768.0));
        let executed = self.session.total_instructions().saturating_sub(before);
        Ok(ArcadeMachineFrameSummary {
            board_id: self.board_id(),
            frame: self.frame(),
            cpu_cycles: self.cpu_cycles(),
            program_counter: self.diagnostic_program_counter(),
            generated_audio_samples: self.audio.len(),
            guest_instructions: Some(executed),
            executed_instructions: Some(executed),
        })
    }
}

fn cps3_input(input: ArcadeCabinetFrameInput) -> Cps3CabinetInput {
    Cps3CabinetInput {
        player1: player(input.player1),
        player2: player(input.player2),
        service: input.service,
        test: input.test,
    }
}

fn player(input: ArcadeCabinetButtons) -> Cps3CabinetButtons {
    Cps3CabinetButtons {
        up: input.up,
        down: input.down,
        left: input.left,
        right: input.right,
        button1: input.action1,
        button2: input.action2,
        button3: input.action3,
        button4: input.action4,
        button5: input.action5,
        button6: input.action6,
        start: input.start,
        coin: input.coin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn product_bridge_cps3_preserves_six_actions_and_cabinet_controls() {
        let input = ArcadeCabinetButtons {
            left: true,
            coin: true,
            start: true,
            action4: true,
            action6: true,
            ..Default::default()
        };
        let mapped = player(input);
        assert!(mapped.left && mapped.coin && mapped.start && mapped.button4 && mapped.button6);
        assert!(!mapped.button1 && !mapped.button2 && !mapped.button3 && !mapped.button5);
    }

    #[test]
    fn product_bridge_maps_cabinet_test_and_service_switches() {
        let mapped = cps3_input(ArcadeCabinetFrameInput {
            test: true,
            service: true,
            ..Default::default()
        });
        assert!(mapped.test && mapped.service);
        let released = cps3_input(ArcadeCabinetFrameInput::default());
        assert!(!released.test && !released.service);
    }

    #[test]
    fn product_bridge_cps3_rejects_cd_layout_before_reading_media() {
        let identity = Path::new("redearth.zip");
        let probe = ArcadeArchiveProbe {
            entry_count: 2,
            single_entry: None,
            file_names: vec![
                "redearth_euro.29f400.u2".into(),
                "warzard_japan.29f400.u2".into(),
            ],
        };
        assert!(matches!(
            select(identity, &probe),
            ArcadeArchiveSelection::Rejected(error) if error.contains("missing boot_flash")
        ));
        assert!(parse(identity, &mut Cursor::new(Vec::new()), 0).is_err());
    }

    #[test]
    fn merged_parent_names_select_only_the_complete_matching_no_cd_inventory() {
        for (parent, set) in [
            ("sfiii.zip", "sfiiin"),
            ("sfiii2.zip", "sfiii2n"),
            ("sfiii3.zip", "sfiii3n"),
            ("jojo.zip", "jojon"),
            ("jojoba.zip", "jojobanr1"),
            ("redearth.zip", "redearthn"),
        ] {
            let identity = Path::new(parent);
            let profile = manifest(identity).unwrap();
            assert_eq!(profile.selected_set_id(), set);
            let spec = profile.arcade_set_manifest();
            assert_eq!(spec.archives[0].file_name, parent);
            let mut probe = ArcadeArchiveProbe {
                entry_count: spec.roms.len(),
                single_entry: None,
                file_names: spec
                    .roms
                    .iter()
                    .map(|rom| rom.sources[0].member_path.to_ascii_uppercase())
                    .collect(),
            };
            let canonical = PathBuf::from(format!("{set}.zip"));
            assert_eq!(select(identity, &probe), ArcadeArchiveSelection::Candidate);
            assert_eq!(
                select(&canonical, &probe),
                ArcadeArchiveSelection::Candidate
            );
            probe.file_names.pop();
            probe.entry_count -= 1;
            assert!(matches!(
                select(identity, &probe),
                ArcadeArchiveSelection::Rejected(_)
            ));
        }
    }

    #[test]
    fn merged_parent_with_wrong_boot_contents_fails_the_strict_loader() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let profile = lgemu_cps3::sfiii3n_research_board_manifest().unwrap();
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for rom in &profile.arcade_set_manifest().roms {
            zip.start_file(&rom.sources[0].member_path, SimpleFileOptions::default())
                .unwrap();
            if rom.id == "boot_flash" {
                zip.write_all(&vec![0; rom.size as usize]).unwrap();
            }
        }
        let data = zip.finish().unwrap().into_inner();
        let error = crate::ArcadeMedia::from_zip_reader(
            Path::new("SFIII3.zip"),
            Cursor::new(&data),
            data.len() as u64,
        )
        .unwrap_err();
        assert!(error.contains("SHA-1 does not match"), "{error}");
    }

    #[test]
    #[ignore = "requires LANGAME_ARCADE_INBOX with a complete merged sfiii3.zip"]
    fn merged_sfiii3_product_session_uses_the_verified_no_cd_identity() {
        let root = PathBuf::from(std::env::var_os("LANGAME_ARCADE_INBOX").unwrap());
        let media = crate::ArcadeMedia::from_path(&root.join("sfiii3.zip")).unwrap();
        assert_eq!(media.board_id(), ArcadeBoardId::CapcomCps3);
        assert_eq!(media.layout_id(), Some("sfiii3n"));
        let mut machine = media.into_machine().unwrap();
        assert_eq!(machine.media_layout_id(), Some("sfiii3n"));
        machine
            .run_frame(ArcadeCabinetFrameInput::default())
            .unwrap();
        assert_eq!(machine.frame(), 1);
    }

    fn rom_free_cps3_machine() -> crate::ArcadeMachine {
        let session = Cps3NoCdResearchSession::rom_free()
            .expect("ROM-free CPS-3 session owns the EEPROM aperture");
        crate::ArcadeMachine::from_runtime_for_test(Box::new(Runtime {
            layout: "rom-free-cps3-eeprom-fixture".to_owned(),
            session,
            audio: Vec::new(),
            published: PublishedFrame::placeholder(opaque_black_framebuffer(
                lgemu_cps3::CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES,
            )),
        }))
    }

    fn unique_eeprom_image() -> [u8; lgemu_cps3::CPS3_EEPROM_STORAGE_BYTE_LEN] {
        let mut image = [0u8; lgemu_cps3::CPS3_EEPROM_STORAGE_BYTE_LEN];
        for (index, byte) in image.iter_mut().enumerate() {
            *byte = (index as u8).wrapping_mul(3).wrapping_add(0x5a);
        }
        image
    }

    #[test]
    fn cps3_facade_export_import_nvram_roundtrips_128_byte_eeprom() {
        let mut machine = rom_free_cps3_machine();
        let exported = machine
            .export_nvram()
            .expect("CPS-3 facade must expose the 128-byte EEPROM image");
        assert_eq!(exported.len(), lgemu_cps3::CPS3_EEPROM_STORAGE_BYTE_LEN);
        assert!(
            exported.iter().all(|byte| *byte == 0),
            "fresh EEPROM backing must start as 128 zero bytes"
        );

        let image = unique_eeprom_image();
        machine
            .import_nvram(&image)
            .expect("exact 128-byte EEPROM image is accepted");
        assert_eq!(machine.export_nvram().as_deref(), Some(image.as_slice()));
    }

    #[test]
    fn cps3_facade_import_nvram_rejects_illegal_bytes() {
        let mut machine = rom_free_cps3_machine();
        let image = unique_eeprom_image();
        machine
            .import_nvram(&image)
            .expect("seed image is accepted");

        for bad in [0usize, 127, 129] {
            let error = machine
                .import_nvram(&vec![0xff; bad])
                .expect_err("illegal EEPROM length must be rejected");
            assert!(
                error.contains(&format!("{bad}")) && error.contains("128"),
                "unexpected error for {bad} bytes: {error}"
            );
            assert_eq!(
                machine.export_nvram().as_deref(),
                Some(image.as_slice()),
                "rejected import must leave the live image unchanged"
            );
        }
    }
}
