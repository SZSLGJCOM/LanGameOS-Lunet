//! Opt-in verification of every strict CPS-3 no-CD profile present in the local collection.
//!
//! The test reads only caller-owned ZIP files below `LANGAME_CPS3_ROM_ROOT`. It verifies exact
//! member digests, set identity, approved automatic security binding, and the resulting split
//! program views. It deliberately makes no playability or product-launch claim.

use std::path::PathBuf;

use arcade_set_media::ArcadeSetResolveLimits;
use lgemu_cps3::{
    CPS3_CHARACTER_RAM_BYTE_LEN, CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME,
    CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES, Cps3CabinetInput, Cps3IrqAckLine, Cps3MainCpuBoard,
    Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError, Cps3NoCdResearchSession,
    Cps3ProgramViews, Cps3ReferenceBoardClock, Cps3ResearchTimeSlice, Cps3WritableRam,
    jojobanr1_research_board_manifest, jojon_research_board_manifest,
    sfiii2n_research_board_manifest, sfiii3n_research_board_manifest,
    sfiiin_research_board_manifest,
};
use lgemu_sh2::Sh2Endianness;

type ProfileFactory = fn() -> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError>;

#[test]
#[ignore = "requires local no-CD CPS-3 archives under LANGAME_CPS3_ROM_ROOT"]
fn local_no_cd_profiles_resolve_and_prepare_without_user_keys() {
    let profiles: [(&str, ProfileFactory, usize, usize, usize, usize); 5] = [
        ("sfiiin", sfiiin_research_board_manifest, 22, 2, 1, 9),
        ("sfiii2n", sfiii2n_research_board_manifest, 32, 3, 1, 12),
        ("jojon", jojon_research_board_manifest, 26, 3, 1, 9),
        ("jojobanr1", jojobanr1_research_board_manifest, 32, 3, 1, 12),
        ("sfiii3n", sfiii3n_research_board_manifest, 40, 3, 1, 16),
    ];

    for (
        set_id,
        factory,
        expected_lanes,
        expected_program_mappings,
        expected_static_opcode_images,
        expected_graphics_pairs,
    ) in profiles
    {
        let manifest = factory()
            .unwrap_or_else(|error| panic!("the compiled {set_id} profile is invalid: {error}"));
        let media = manifest
            .resolve_from_media_root(
                &local_media_root(),
                ArcadeSetResolveLimits::default(),
                |_, _, _| false,
            )
            .unwrap_or_else(|error| {
                panic!("the local archive did not satisfy the {set_id} profile: {error}")
            });

        assert_eq!(media.selected_set_id(), set_id, "profile identity changed");
        assert_eq!(
            media.simm_lane_count(),
            expected_lanes,
            "{set_id} SIMM-lane count changed"
        );
        assert_ne!(media.content_identity_sha256(), &[0; 32]);

        let views = media.prepare_program_views().unwrap_or_else(|error| {
            panic!("the verified {set_id} media did not form automatic security views: {error}")
        });
        assert_eq!(
            views.data_mappings().count(),
            expected_program_mappings,
            "{set_id} program mapping count changed"
        );
        assert_eq!(
            views.opcode_images().len(),
            expected_static_opcode_images,
            "{set_id} static opcode image count changed"
        );
        assert_eq!(
            views.graphics_source_mappings().count(),
            expected_graphics_pairs,
            "{set_id} graphics-pair count changed"
        );
        assert_resets_and_retires_first_instruction(set_id, views);
    }
}

#[test]
#[ignore = "requires local no-CD CPS-3 archives under LANGAME_CPS3_ROM_ROOT"]
fn local_no_cd_profiles_continue_through_a_host_clocked_boot_window() {
    const BOOT_WINDOW_INSTRUCTIONS: u32 = 1_000_000;
    const EXECUTION_QUANTUM_INSTRUCTIONS: u32 = 25_000;
    const SLEEP_WAKE_PPU_MICROSECONDS: u32 = 16_667;

    let profiles: [(&str, ProfileFactory); 5] = [
        ("sfiiin", sfiiin_research_board_manifest),
        ("sfiii2n", sfiii2n_research_board_manifest),
        ("jojon", jojon_research_board_manifest),
        ("jojobanr1", jojobanr1_research_board_manifest),
        ("sfiii3n", sfiii3n_research_board_manifest),
    ];

    for (set_id, factory) in profiles {
        let views = factory()
            .unwrap_or_else(|error| panic!("the compiled {set_id} profile is invalid: {error}"))
            .resolve_from_media_root(
                &local_media_root(),
                ArcadeSetResolveLimits::default(),
                |_, _, _| false,
            )
            .unwrap_or_else(|error| {
                panic!("the local archive did not satisfy the {set_id} profile: {error}")
            })
            .prepare_program_views()
            .unwrap_or_else(|error| {
                panic!("the verified {set_id} media did not form automatic security views: {error}")
            });
        let mut board = board_from_views(set_id, views);
        let mut reference_clock = Cps3ReferenceBoardClock::new();
        let mut retired = 0_u32;

        while retired < BOOT_WINDOW_INSTRUCTIONS {
            let budget = (BOOT_WINDOW_INSTRUCTIONS - retired).min(EXECUTION_QUANTUM_INSTRUCTIONS);
            let interval = board
                .run_reference_clocked_interval(&mut reference_clock, budget)
                .unwrap_or_else(|error| {
                    panic!(
                        "{set_id} failed during the clocked boot window after {retired} retired instructions: {error}"
                    )
                });
            assert!(
                interval.reference_video_timing_available,
                "{set_id} lost its CPS-3 reference-video timing mapping"
            );
            retired = retired.saturating_add(interval.execution.instructions_retired);
            if !interval.execution.waiting_for_interrupt {
                assert_eq!(
                    interval.execution.instructions_retired, budget,
                    "{set_id} stopped without reporting SH-2 SLEEP"
                );
                continue;
            }

            let wake = board
                .run_research_time_slice(Cps3ResearchTimeSlice {
                    instruction_budget: 1,
                    ppu_elapsed_microseconds: SLEEP_WAKE_PPU_MICROSECONDS,
                    reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME),
                })
                .unwrap_or_else(|error| {
                    panic!(
                        "{set_id} failed while waking SH-2 SLEEP after {retired} retired instructions: {error}"
                    )
                });
            assert!(
                wake.reference_video_timing_available && wake.vblank_risen,
                "{set_id} host wake slice did not latch CPS-3 VBlank"
            );
            assert!(
                wake.execution.instructions_retired > 0 || !wake.execution.waiting_for_interrupt,
                "{set_id} remained asleep after a host-supplied VBlank wake boundary"
            );
            retired = retired.saturating_add(wake.execution.instructions_retired);
        }

        assert_eq!(
            retired, BOOT_WINDOW_INSTRUCTIONS,
            "{set_id} did not retire the requested boot window"
        );
    }
}

#[test]
#[ignore = "requires local no-CD CPS-3 archives under LANGAME_CPS3_ROM_ROOT"]
fn local_no_cd_profiles_form_and_step_isolated_research_sessions() {
    const BOOT_WINDOW_INSTRUCTIONS: u32 = 4_000_000;
    const EXECUTION_QUANTUM_INSTRUCTIONS: u32 = 250_000;
    const MAXIMUM_SESSION_STEPS: u32 = 32;

    let profiles: [(&str, ProfileFactory); 5] = [
        ("sfiiin", sfiiin_research_board_manifest),
        ("sfiii2n", sfiii2n_research_board_manifest),
        ("jojon", jojon_research_board_manifest),
        ("jojobanr1", jojobanr1_research_board_manifest),
        ("sfiii3n", sfiii3n_research_board_manifest),
    ];

    for (set_id, factory) in profiles {
        let media = factory()
            .unwrap_or_else(|error| panic!("the compiled {set_id} profile is invalid: {error}"))
            .resolve_from_media_root(
                &local_media_root(),
                ArcadeSetResolveLimits::default(),
                |_, _, _| false,
            )
            .unwrap_or_else(|error| {
                panic!("the local archive did not satisfy the {set_id} profile: {error}")
            });
        let mut session = Cps3NoCdResearchSession::new(media).unwrap_or_else(|error| {
            panic!("the verified {set_id} media did not form a no-CD research session: {error}")
        });
        assert_eq!(session.selected_set_id(), set_id);
        assert!(
            session.capabilities().step
                == lgemu_cps3::Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly
        );

        let mut retired = 0_u32;
        let mut steps = 0_u32;
        while retired < BOOT_WINDOW_INSTRUCTIONS && steps < MAXIMUM_SESSION_STEPS {
            let budget = (BOOT_WINDOW_INSTRUCTIONS - retired).min(EXECUTION_QUANTUM_INSTRUCTIONS);
            let summary = match session.step(Cps3CabinetInput::default(), budget) {
                Ok(summary) => summary,
                Err(error) => panic!(
                    "{set_id} research session failed after {retired} retired instructions: {error}; CPU checkpoint: {:?}",
                    session.cpu_checkpoint()
                ),
            };
            assert!(summary.reference_video_timing_available);
            retired = retired.saturating_add(summary.execution.instructions_retired);
            steps = steps.saturating_add(1);
        }

        assert_eq!(
            retired, BOOT_WINDOW_INSTRUCTIONS,
            "{set_id} did not retire the session boot window"
        );
        let checkpoint = session.cpu_checkpoint();
        let ppu = session
            .ppu_render_view()
            .unwrap_or_else(|| panic!("{set_id} did not retain a complete PPU render view"));
        assert_eq!(ppu.character_ram().len(), CPS3_CHARACTER_RAM_BYTE_LEN);
        assert!(
            ppu.sprite_list().len() >= 4,
            "{set_id} did not retain the CPS-3 sprite-list aperture"
        );
        let sprite_list_len = ppu.sprite_list().len();
        let populated_sprite_bytes = ppu
            .sprite_list()
            .get(4..)
            .unwrap_or_default()
            .iter()
            .filter(|byte| **byte != 0)
            .count();
        assert!(
            populated_sprite_bytes > 0,
            "{set_id} did not publish a non-empty CPS-3 sprite-list snapshot; checkpoint={checkpoint:?}"
        );
        let character_ram_nonzero = ppu
            .character_ram()
            .iter()
            .filter(|byte| **byte != 0)
            .count();
        let colour_ram_nonzero = ppu.colour_ram().iter().filter(|byte| **byte != 0).count();
        let ppu_state = session.ppu_state();
        let preview_report = session.render_sprite_preview().unwrap_or_else(|| {
            panic!("{set_id} research session did not retain sprite-preview source state")
        });
        let preview_rgba_len = session
            .sprite_preview_rgba()
            .unwrap_or_else(|| {
                panic!("{set_id} research session retained no rendered sprite preview")
            })
            .len();
        assert_eq!(
            preview_rgba_len, CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES,
            "{set_id} sprite-preview RGBA length mismatch"
        );
        assert!(
            !preview_report.work_limit_reached,
            "{set_id} diagnostic sprite preview exceeded its bounded work budget: {preview_report:?}"
        );
        eprintln!(
            "{set_id}: populated_sprite_bytes={populated_sprite_bytes} sprite_list_len={sprite_list_len} char_ram_nz={character_ram_nonzero} colour_ram_nz={colour_ram_nonzero} ppu_dma={{status={:?}, char_pending={:?}, char_src={:?}, palette_src={:?}}} preview={{main_list_entries={}, sprite_entries={}, tile_instances_considered={}, tile_instances_drawn={}, pixel_samples_examined={}, opaque_pixels={}, alpha_pixels_blended={}, tilemap_entries={}, tilemap_tiles_drawn={}, zero_height_skipped={}, unmapped_tiles_skipped={}, malformed_main={}, work_limit_reached={}}} first_opaque={:?} first_tiles={:?}",
            ppu_state.map(|s| s.dma_status()),
            ppu_state.map(|s| s.character_dma_pending()),
            ppu_state.map(|s| s.character_dma_source()),
            ppu_state.map(|s| s.palette_dma_source()),
            preview_report.main_list_entries,
            preview_report.sprite_entries,
            preview_report.tile_instances_considered,
            preview_report.tile_instances_drawn,
            preview_report.pixel_samples_examined,
            preview_report.opaque_pixels,
            preview_report.alpha_pixels_blended,
            preview_report.tilemap_entries,
            preview_report.tilemap_tiles_drawn,
            preview_report.zero_height_entries_skipped,
            preview_report.unmapped_tiles_skipped,
            preview_report.malformed_main_entries,
            preview_report.work_limit_reached,
            session.first_opaque_pixels_instructions(),
            session.first_tiles_drawn_instructions(),
        );
        assert!(
            session
                .score_screen_render_view()
                .is_some_and(|view| !view.ram().is_empty()),
            "{set_id} did not retain score-screen state"
        );
    }
}

#[test]
#[ignore = "requires local no-CD CPS-3 archives under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_opaque_sprite_probe_longer_window() {
    const BOOT_WINDOW_INSTRUCTIONS: u32 = 16_000_000;
    const EXECUTION_QUANTUM_INSTRUCTIONS: u32 = 250_000;
    const SAMPLE_EVERY_INSTRUCTIONS: u32 = 1_000_000;
    const MAXIMUM_SESSION_STEPS: u32 = 128;

    let media = sfiii3n_research_board_manifest()
        .unwrap_or_else(|error| panic!("sfiii3n profile invalid: {error}"))
        .resolve_from_media_root(
            &local_media_root(),
            ArcadeSetResolveLimits::default(),
            |_, _, _| false,
        )
        .unwrap_or_else(|error| panic!("sfiii3n media resolve failed: {error}"));
    let mut session = Cps3NoCdResearchSession::new(media)
        .unwrap_or_else(|error| panic!("sfiii3n session form failed: {error}"));

    let mut retired = 0_u32;
    let mut steps = 0_u32;
    let mut next_sample_at = SAMPLE_EVERY_INSTRUCTIONS;
    let mut last_report = None;
    let mut max_char_nz = 0_usize;
    let mut max_colour_nz = 0_usize;
    let mut max_populated_sprite_bytes = 0_usize;
    let mut max_opaque = 0_u32;
    let mut max_tiles_drawn = 0_u32;

    while retired < BOOT_WINDOW_INSTRUCTIONS && steps < MAXIMUM_SESSION_STEPS {
        let budget = (BOOT_WINDOW_INSTRUCTIONS - retired).min(EXECUTION_QUANTUM_INSTRUCTIONS);
        let summary = match session.step(Cps3CabinetInput::default(), budget) {
            Ok(summary) => summary,
            Err(error) => panic!(
                "sfiii3n probe failed after {retired} retired: {error}; checkpoint={:?}",
                session.cpu_checkpoint()
            ),
        };
        retired = retired.saturating_add(summary.execution.instructions_retired);
        steps = steps.saturating_add(1);

        if retired >= next_sample_at || retired >= BOOT_WINDOW_INSTRUCTIONS {
            let ppu = session
                .ppu_render_view()
                .unwrap_or_else(|| panic!("sfiii3n lost PPU render view at retired={retired}"));
            let character_ram_nonzero = ppu.character_ram().iter().filter(|b| **b != 0).count();
            let colour_ram_nonzero = ppu.colour_ram().iter().filter(|b| **b != 0).count();
            let populated_sprite_bytes = ppu
                .sprite_list()
                .get(4..)
                .unwrap_or_default()
                .iter()
                .filter(|byte| **byte != 0)
                .count();
            if populated_sprite_bytes > 0 && retired <= SAMPLE_EVERY_INSTRUCTIONS.saturating_mul(4)
            {
                let list = ppu.sprite_list();
                let mut dump = String::new();
                for main_i in 0..3 {
                    let off = main_i * 16;
                    if off + 16 > list.len() {
                        break;
                    }
                    let words: Vec<u32> = (0..4)
                        .map(|w| {
                            let b = &list[off + w * 4..off + w * 4 + 4];
                            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
                        })
                        .collect();
                    dump.push_str(&format!(
                        " main[{main_i}]=[{:#010x},{:#010x},{:#010x},{:#010x}]",
                        words[0], words[1], words[2], words[3]
                    ));
                    let desc = words[0];
                    if desc & 0x8000_0000 == 0 {
                        let length = ((desc >> 16) & 0x01ff) as usize;
                        let sublist_start = (desc & 0x7fff) as usize * 16;
                        for si in 0..length.min(2) {
                            let so = sublist_start + si * 16;
                            if so + 16 > list.len() {
                                break;
                            }
                            let sw: Vec<u32> = (0..4)
                                .map(|w| {
                                    let b = &list[so + w * 4..so + w * 4 + 4];
                                    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
                                })
                                .collect();
                            let ycode = (sw[2] >> 2) & 3;
                            let xcode = sw[2] & 3;
                            dump.push_str(&format!(
                                " spr[{si}@{:#x}]=[{:#010x},{:#010x},{:#010x},{:#010x}] x={} y={}",
                                so, sw[0], sw[1], sw[2], sw[3], xcode, ycode
                            ));
                        }
                    }
                }
                eprintln!("sfiii3n@{retired} sprite_dump:{dump}");
            }
            let preview_report = session
                .render_sprite_preview()
                .unwrap_or_else(|| panic!("sfiii3n lost sprite preview at retired={retired}"));
            let ppu_state = session.ppu_state();
            max_char_nz = max_char_nz.max(character_ram_nonzero);
            max_colour_nz = max_colour_nz.max(colour_ram_nonzero);
            max_populated_sprite_bytes = max_populated_sprite_bytes.max(populated_sprite_bytes);
            max_opaque = max_opaque.max(preview_report.opaque_pixels);
            max_tiles_drawn = max_tiles_drawn.max(
                preview_report
                    .tile_instances_drawn
                    .saturating_add(preview_report.tilemap_tiles_drawn),
            );
            eprintln!(
                "sfiii3n@{retired}: char_nz={character_ram_nonzero} colour_nz={colour_ram_nonzero} populated_sprite_bytes={populated_sprite_bytes} dma_status={:?} char_dma_pending={:?} char_dma_src={:?} palette_dma_src={:?} gfx_flash_bank={:?} char_bank={:?} preview={{main={}, sprites={}, considered={}, drawn={}, pixels={}, opaque={}, alpha_px={}, tilemaps={}, tilemap_drawn={}, zero_h={}, unmapped={}, malformed={}, work_limit={}}} first_opaque={:?} first_tiles={:?}",
                ppu_state.map(|s| s.dma_status()),
                ppu_state.map(|s| s.character_dma_pending()),
                ppu_state.map(|s| s.character_dma_source()),
                ppu_state.map(|s| s.palette_dma_source()),
                ppu_state.map(|s| s.graphics_flash_bank()),
                ppu_state.map(|s| s.character_ram_bank()),
                preview_report.main_list_entries,
                preview_report.sprite_entries,
                preview_report.tile_instances_considered,
                preview_report.tile_instances_drawn,
                preview_report.pixel_samples_examined,
                preview_report.opaque_pixels,
                preview_report.alpha_pixels_blended,
                preview_report.tilemap_entries,
                preview_report.tilemap_tiles_drawn,
                preview_report.zero_height_entries_skipped,
                preview_report.unmapped_tiles_skipped,
                preview_report.malformed_main_entries,
                preview_report.work_limit_reached,
                session.first_opaque_pixels_instructions(),
                session.first_tiles_drawn_instructions(),
            );
            last_report = Some(preview_report);
            next_sample_at = next_sample_at.saturating_add(SAMPLE_EVERY_INSTRUCTIONS);
        }
    }

    assert_eq!(
        retired, BOOT_WINDOW_INSTRUCTIONS,
        "sfiii3n probe did not retire the {BOOT_WINDOW_INSTRUCTIONS} instruction window"
    );
    let preview_report = last_report.expect("sfiii3n probe collected no preview samples");
    eprintln!(
        "sfiii3n probe summary: window={BOOT_WINDOW_INSTRUCTIONS} max_char_nz={max_char_nz} max_colour_nz={max_colour_nz} max_populated_sprite_bytes={max_populated_sprite_bytes} max_opaque={max_opaque} max_tiles_drawn={max_tiles_drawn} final_opaque={} final_tiles_drawn={} first_opaque={:?} first_tiles={:?} checkpoint={:?}",
        preview_report.opaque_pixels,
        preview_report
            .tile_instances_drawn
            .saturating_add(preview_report.tilemap_tiles_drawn),
        session.first_opaque_pixels_instructions(),
        session.first_tiles_drawn_instructions(),
        session.cpu_checkpoint(),
    );
}

#[test]
#[ignore = "requires local no-CD CPS-3 archives under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_opaque_run_frame_probe() {
    const FRAME_TARGET: u32 = 600;

    let media = sfiii3n_research_board_manifest()
        .unwrap_or_else(|error| panic!("sfiii3n profile invalid: {error}"))
        .resolve_from_media_root(
            &local_media_root(),
            ArcadeSetResolveLimits::default(),
            |_, _, _| false,
        )
        .unwrap_or_else(|error| panic!("sfiii3n media resolve failed: {error}"));
    let mut session = Cps3NoCdResearchSession::new(media)
        .unwrap_or_else(|error| panic!("sfiii3n session form failed: {error}"));

    let mut max_char_nz = 0_usize;
    let mut max_opaque = 0_u32;
    let mut max_tiles = 0_u32;
    let mut max_zero_h = 0_u32;
    let mut max_sprites = 0_u32;

    for frame in 1..=FRAME_TARGET {
        let summary = session
            .run_frame(Cps3CabinetInput::default())
            .unwrap_or_else(|error| {
                panic!(
                    "sfiii3n run_frame failed at frame={frame}: {error}; checkpoint={:?}",
                    session.cpu_checkpoint()
                )
            });
        let report = summary.sprite_preview;
        let ppu = session
            .ppu_render_view()
            .unwrap_or_else(|| panic!("lost PPU view at frame={frame}"));
        let char_nz = ppu.character_ram().iter().filter(|b| **b != 0).count();
        max_char_nz = max_char_nz.max(char_nz);
        max_opaque = max_opaque.max(report.opaque_pixels);
        max_tiles = max_tiles.max(
            report
                .tile_instances_drawn
                .saturating_add(report.tilemap_tiles_drawn),
        );
        max_zero_h = max_zero_h.max(report.zero_height_entries_skipped);
        max_sprites = max_sprites.max(report.sprite_entries);
        if frame == 1
            || frame % 100 == 0
            || frame == FRAME_TARGET
            || report.opaque_pixels > 0
            || char_nz > 0
        {
            eprintln!(
                "sfiii3n frame={frame} retired={} char_nz={char_nz} sprites={} zero_h={} considered={} drawn={} opaque={} first_opaque={:?} first_tiles={:?}",
                session.total_instructions(),
                report.sprite_entries,
                report.zero_height_entries_skipped,
                report.tile_instances_considered,
                report
                    .tile_instances_drawn
                    .saturating_add(report.tilemap_tiles_drawn),
                report.opaque_pixels,
                session.first_opaque_pixels_instructions(),
                session.first_tiles_drawn_instructions(),
            );
        }
    }

    eprintln!(
        "sfiii3n run_frame summary: frames={FRAME_TARGET} max_char_nz={max_char_nz} max_sprites={max_sprites} max_zero_h={max_zero_h} max_tiles={max_tiles} max_opaque={max_opaque} first_opaque={:?} first_tiles={:?} checkpoint={:?}",
        session.first_opaque_pixels_instructions(),
        session.first_tiles_drawn_instructions(),
        session.cpu_checkpoint(),
    );
}

#[test]
#[ignore = "requires local no-CD CPS-3 archives under LANGAME_CPS3_ROM_ROOT"]
fn local_sfiii3n_pre_dma_boot_blocker_probe() {
    /// Host-retired SH-2 window long enough to pass the known sprite-list publish (~3M) and
    /// reach the observed ~0xccxx spin without claiming playability.
    const BOOT_WINDOW_INSTRUCTIONS: u64 = 4_000_000;
    const QUANTUM: u32 = 250_000;
    const SAMPLE_EVERY: u64 = 1_000_000;
    const PC_TRACE_STEPS: u32 = 64;

    let resolve = || {
        sfiii3n_research_board_manifest()
            .unwrap_or_else(|error| panic!("sfiii3n profile invalid: {error}"))
            .resolve_from_media_root(
                &local_media_root(),
                ArcadeSetResolveLimits::default(),
                |_, _, _| false,
            )
            .unwrap_or_else(|error| panic!("sfiii3n media resolve failed: {error}"))
    };
    let dump_views = resolve()
        .prepare_program_views()
        .unwrap_or_else(|error| panic!("sfiii3n dump views failed: {error}"));
    let mut session = Cps3NoCdResearchSession::new(resolve())
        .unwrap_or_else(|error| panic!("sfiii3n session form failed: {error}"));

    let mut retired = 0_u64;
    let mut next_sample_at = SAMPLE_EVERY;
    let mut max_char_nz = 0_usize;
    let mut max_colour_nz = 0_usize;
    let mut first_ccxx_pc: Option<u32> = None;

    while retired < BOOT_WINDOW_INSTRUCTIONS {
        let budget = ((BOOT_WINDOW_INSTRUCTIONS - retired) as u32).min(QUANTUM);
        let summary = session
            .step(Cps3CabinetInput::default(), budget)
            .unwrap_or_else(|error| {
                panic!(
                    "sfiii3n blocker probe step failed at retired={retired}: {error}; checkpoint={:?}",
                    session.cpu_checkpoint()
                )
            });
        retired = session.total_instructions();
        let checkpoint = session.cpu_checkpoint();
        if (0x0000_cc00..0x0000_cd00).contains(&checkpoint.pc) && first_ccxx_pc.is_none() {
            first_ccxx_pc = Some(checkpoint.pc);
            eprintln!(
                "sfiii3n first entered 0xccxx at retired={retired} pc={:#010x} sr={:#x} sleeping={}",
                checkpoint.pc, checkpoint.status_register, checkpoint.sleeping
            );
        }

        if retired >= next_sample_at || retired >= BOOT_WINDOW_INSTRUCTIONS {
            let ppu = session
                .ppu_render_view()
                .unwrap_or_else(|| panic!("lost PPU view at retired={retired}"));
            let char_nz = ppu.character_ram().iter().filter(|b| **b != 0).count();
            let colour_nz = ppu.colour_ram().iter().filter(|b| **b != 0).count();
            max_char_nz = max_char_nz.max(char_nz);
            max_colour_nz = max_colour_nz.max(colour_nz);
            let ppu_state = session.ppu_state();
            let irq = session.irq_state();
            let ack = session.irq_ack_state();
            eprintln!(
                "sfiii3n@{retired}: pc={:#010x} sr={:#x} sleep={} irq_accepted_total={} vblank_risen={} char_nz={char_nz} colour_nz={colour_nz} dma_status={:?} char_dma_wr/trig/src/other={:?}/{:?}/{:?}/{:?} pal_dma_wr/trig/src/dst/fade/ctrl/len={:?}/{:?}/{:?}/{:?}/{:?}/{:?}/{:?} gfx_bank={:?} char_bank={:?} first_char_wr={:?} first_pal_wr={:?} irq12_a/ack={:?}/{:?} irq10_a/ack={:?}/{:?} step_irq_acc={} regs={:x?}",
                checkpoint.pc,
                checkpoint.status_register,
                checkpoint.sleeping,
                session.total_interrupts_accepted(),
                summary.vblank_risen,
                ppu_state.map(|s| s.dma_status()),
                ppu_state.map(|s| s.character_dma_write_count()),
                ppu_state.map(|s| s.character_dma_trigger_count()),
                ppu_state.map(|s| s.character_dma_source()),
                ppu_state.map(|s| s.character_dma_other()),
                ppu_state.map(|s| s.palette_dma_write_count()),
                ppu_state.map(|s| s.palette_dma_trigger_count()),
                ppu_state.map(|s| s.palette_dma_source()),
                ppu_state.map(|s| s.palette_dma_destination()),
                ppu_state.map(|s| s.palette_dma_fade()),
                ppu_state.map(|s| s.palette_dma_control()),
                ppu_state.map(|s| s.palette_dma_length()),
                ppu_state.map(|s| s.graphics_flash_bank()),
                ppu_state.map(|s| s.character_ram_bank()),
                ppu_state.map(|s| s.first_character_dma_write_address()),
                ppu_state.map(|s| s.first_palette_dma_write_address()),
                irq.map(|s| s.is_asserted(Cps3IrqAckLine::Irq12)),
                ack.map(|s| s.count(Cps3IrqAckLine::Irq12)),
                irq.map(|s| s.is_asserted(Cps3IrqAckLine::Irq10)),
                ack.map(|s| s.count(Cps3IrqAckLine::Irq10)),
                summary.execution.interrupts_accepted,
                checkpoint.registers,
            );
            next_sample_at = next_sample_at.saturating_add(SAMPLE_EVERY);
        }
    }

    let checkpoint = session.cpu_checkpoint();
    let mut pc_trace = Vec::with_capacity(PC_TRACE_STEPS as usize);
    for _ in 0..PC_TRACE_STEPS {
        let before = session.cpu_checkpoint().pc;
        let step = session
            .step(Cps3CabinetInput::default(), 1)
            .unwrap_or_else(|error| {
                panic!(
                    "sfiii3n PC-trace step failed: {error}; checkpoint={:?}",
                    session.cpu_checkpoint()
                )
            });
        pc_trace.push((
            before,
            session.cpu_checkpoint().pc,
            step.execution.interrupts_accepted,
            step.vblank_risen,
        ));
    }

    let end_pc = checkpoint.pc;
    let mut opcode_dump = String::new();
    for base in [0x0000_cc40_u32, 0x0000_cce0_u32, end_pc] {
        opcode_dump.push_str(&format!(" block@{base:#010x}:"));
        for offset in (0..64).step_by(2) {
            let addr = base.wrapping_add(offset);
            let hi = dump_views.fetch_opcode_u8(addr);
            let lo = dump_views.fetch_opcode_u8(addr.wrapping_add(1));
            match (hi, lo) {
                (Some(h), Some(l)) => {
                    let word = u16::from_be_bytes([h, l]);
                    opcode_dump.push_str(&format!(" {addr:#010x}:{word:#06x}"));
                }
                _ => opcode_dump.push_str(&format!(" {addr:#010x}:????")),
            }
        }
    }
    let mut work_ram_dump = String::new();
    for addr in (0x0202_b610_u32..0x0202_b660).step_by(2) {
        let lo = session.work_ram_byte(addr);
        let hi = session.work_ram_byte(addr.wrapping_add(1));
        match (lo, hi) {
            (Ok(a), Ok(b)) => {
                // Work RAM is typically little-accessed as big-endian words on CPS-3 SH-2 data path.
                let word = u16::from_be_bytes([a, b]);
                work_ram_dump.push_str(&format!(" {addr:#010x}:{word:#06x}"));
            }
            _ => work_ram_dump.push_str(&format!(" {addr:#010x}:????")),
        }
    }
    let mut r14_progress_dump = String::new();
    for addr in (0x0202_5610_u32..0x0202_5650).step_by(2) {
        let lo = session.work_ram_byte(addr);
        let hi = session.work_ram_byte(addr.wrapping_add(1));
        match (lo, hi) {
            (Ok(a), Ok(b)) => {
                let word = u16::from_be_bytes([a, b]);
                r14_progress_dump.push_str(&format!(" {addr:#010x}:{word:#06x}"));
            }
            _ => r14_progress_dump.push_str(&format!(" {addr:#010x}:????")),
        }
    }
    eprintln!("sfiii3n r14-progress words:{r14_progress_dump}");
    // Opcode windows around known producers / setup.
    let mut producer_opcodes = String::new();
    for base in [
        0x0000_0d40_u32,
        0x0000_2040_u32,
        0x0000_cb20_u32,
        0x0000_12e0_u32,
        0x0000_1c80_u32,
    ] {
        producer_opcodes.push_str(&format!(" block@{base:#010x}:"));
        for offset in (0..32).step_by(2) {
            let addr = base.wrapping_add(offset);
            let hi = dump_views.fetch_opcode_u8(addr);
            let lo = dump_views.fetch_opcode_u8(addr.wrapping_add(1));
            match (hi, lo) {
                (Some(h), Some(l)) => {
                    let word = u16::from_be_bytes([h, l]);
                    producer_opcodes.push_str(&format!(" {addr:#010x}:{word:#06x}"));
                }
                _ => producer_opcodes.push_str(&format!(" {addr:#010x}:????")),
            }
        }
    }
    eprintln!("sfiii3n producer opcodes:{producer_opcodes}");
    let mut c45_opcodes = String::new();
    for base in [0x0000_c440_u32, 0x0000_c460_u32, 0x0000_c480_u32] {
        c45_opcodes.push_str(&format!(" block@{base:#010x}:"));
        for offset in (0..32).step_by(2) {
            let addr = base.wrapping_add(offset);
            match (
                dump_views.fetch_opcode_u8(addr),
                dump_views.fetch_opcode_u8(addr.wrapping_add(1)),
            ) {
                (Some(h), Some(l)) => c45_opcodes.push_str(&format!(
                    " {addr:#010x}:{:#06x}",
                    u16::from_be_bytes([h, l])
                )),
                _ => c45_opcodes.push_str(&format!(" {addr:#010x}:????")),
            }
        }
    }
    eprintln!("sfiii3n c45x producer opcodes:{c45_opcodes}");

    let mut irq_opcodes = String::new();
    for base in [
        0x0000_12ec_u32,
        0x0000_1300_u32,
        0x0000_1340_u32,
        0x0000_1c86_u32,
        0x0000_1ca0_u32,
        0x0000_1ce0_u32,
        0x0000_1d20_u32,
        0x0000_1d40_u32,
        0x0000_1d60_u32,
    ] {
        irq_opcodes.push_str(&format!(" block@{base:#010x}:"));
        for offset in (0..64).step_by(2) {
            let addr = base.wrapping_add(offset);
            let hi = dump_views.fetch_opcode_u8(addr);
            let lo = dump_views.fetch_opcode_u8(addr.wrapping_add(1));
            match (hi, lo) {
                (Some(h), Some(l)) => {
                    let word = u16::from_be_bytes([h, l]);
                    irq_opcodes.push_str(&format!(" {addr:#010x}:{word:#06x}"));
                }
                _ => irq_opcodes.push_str(&format!(" {addr:#010x}:????")),
            }
        }
    }
    eprintln!("sfiii3n irq12 handler opcodes:{irq_opcodes}");
    // Live IRQ12 handler walk: on next few accepted IRQs, single-step and log
    // stores that touch the r14 progress block.
    let mut irq_walk = Vec::new();
    for _ in 0..800_000u32 {
        let before = session.cpu_checkpoint();
        let step = session
            .step(Cps3CabinetInput::default(), 1)
            .unwrap_or_else(|error| panic!("irq-walk step failed: {error}"));
        if step.execution.interrupts_accepted > 0
            || (0x0000_1200..0x0000_1400).contains(&before.pc)
            || (0x0000_1c00..0x0000_1e00).contains(&before.pc)
        {
            let after = session.cpu_checkpoint();
            if step.execution.interrupts_accepted > 0
                || after.pc != before.pc.wrapping_add(2) && after.pc != before.pc.wrapping_add(4)
            {
                irq_walk.push((
                    before.pc,
                    after.pc,
                    after.registers[0],
                    after.registers[1],
                    after.registers[2],
                    after.registers[3],
                    after.registers[4],
                    after.registers[14],
                    step.execution.interrupts_accepted,
                ));
            }
            if irq_walk.len() >= 80 {
                break;
            }
        }
        if irq_walk.len() >= 40
            && step.execution.interrupts_accepted == 0
            && !(0x0000_1200..0x0000_1e00).contains(&session.cpu_checkpoint().pc)
        {
            // collected one handler episode
            if irq_walk.iter().any(|w| {
                (0x0000_1c80..0x0000_1e00).contains(&w.0)
                    || (0x0000_12e0..0x0000_1400).contains(&w.0)
            }) {
                break;
            }
        }
    }
    eprintln!("sfiii3n irq12 walk (pc_before, pc_after, r0,r1,r2,r3,r4,r14,irq_n): {irq_walk:?}");
    if let Some(watch) = session.work_ram_watch_state() {
        eprintln!(
            "sfiii3n post-walk progress writes={} samples={:?}",
            watch.progress_slot_write_count(),
            watch
                .progress_slot_writes()
                .iter()
                .map(|w| (
                    format!("{:#010x}", w.address()),
                    w.value(),
                    w.instruction_pc().map(|pc| format!("{pc:#010x}"))
                ))
                .collect::<Vec<_>>()
        );
    }

    // Also sample words pointed by r1/r2 and a few flag-like slots commonly near them.
    let regs = checkpoint.registers;
    for &addr in &[
        regs[1],
        regs[2],
        regs[1].wrapping_sub(4),
        regs[2].wrapping_sub(4),
    ] {
        if let (Ok(a), Ok(b), Ok(c), Ok(d)) = (
            session.work_ram_byte(addr),
            session.work_ram_byte(addr.wrapping_add(1)),
            session.work_ram_byte(addr.wrapping_add(2)),
            session.work_ram_byte(addr.wrapping_add(3)),
        ) {
            let word = u32::from_be_bytes([a, b, c, d]);
            work_ram_dump.push_str(&format!(" ptr@{addr:#010x}:{word:#010x}"));
        }
    }

    eprintln!(
        "sfiii3n blocker summary: retired={} max_char_nz={max_char_nz} max_colour_nz={max_colour_nz} first_ccxx={first_ccxx_pc:?} end_pc={:#010x} sr={:#x} sleep={} irq_accepted_total={} r0={:#x} r1={:#x} r2={:#x} r3={:#x} r4={:#x} r5={:#x} r14={:#x} r15={:#x} pr={:#x} gbr={:#x} vbr={:#x}",
        session.total_instructions(),
        end_pc,
        checkpoint.status_register,
        checkpoint.sleeping,
        session.total_interrupts_accepted(),
        regs[0],
        regs[1],
        regs[2],
        regs[3],
        regs[4],
        regs[5],
        regs[14],
        regs[15],
        checkpoint.pr,
        checkpoint.gbr,
        checkpoint.vbr,
    );
    let r1 = checkpoint.registers[1];
    let indexed = r1.wrapping_add(28);
    let indexed_word = {
        let a = session.work_ram_byte(indexed).unwrap_or(0);
        let b = session.work_ram_byte(indexed.wrapping_add(1)).unwrap_or(0);
        u16::from_be_bytes([a, b])
    };
    eprintln!(
        "sfiii3n loop-decode: 0x85e1 is MOV.W @(14,R1),R0 (not PC-rel); r1={r1:#x} r1+28={indexed:#x} *(r1+28)={indexed_word:#x} r12={:#x} *r1={:#x} *r2={:#x}",
        checkpoint.registers[12],
        {
            let a = session.work_ram_byte(r1).unwrap_or(0);
            let b = session.work_ram_byte(r1.wrapping_add(1)).unwrap_or(0);
            u16::from_be_bytes([a, b])
        },
        {
            let a = session.work_ram_byte(checkpoint.registers[2]).unwrap_or(0);
            let b = session
                .work_ram_byte(checkpoint.registers[2].wrapping_add(1))
                .unwrap_or(0);
            u16::from_be_bytes([a, b])
        },
    );

    eprintln!("sfiii3n opcode words:{opcode_dump}");
    eprintln!("sfiii3n work_ram words:{work_ram_dump}");
    eprintln!("sfiii3n PC-trace (before->after, irq_acc, vblank): {pc_trace:?}");
    // Detect whether an accepted IRQ12 entry clobbers R12 while the 0xccxx wait is active.
    let mut irq_clobber_samples = Vec::new();
    for _ in 0..500_000u32 {
        let before = session.cpu_checkpoint();
        let step = session
            .step(Cps3CabinetInput::default(), 64)
            .unwrap_or_else(|error| panic!("irq-clobber step failed: {error}"));
        if step.execution.interrupts_accepted > 0 {
            let after = session.cpu_checkpoint();
            irq_clobber_samples.push((
                before.registers[12],
                after.registers[12],
                before.pc,
                after.pc,
                step.execution.interrupts_accepted,
                before.registers[15],
                after.registers[15],
            ));
            if irq_clobber_samples.len() >= 4 {
                break;
            }
        }
    }
    eprintln!(
        "sfiii3n irq-clobber r12 samples (before, after, pc_before, pc_after, irq_n, sp_before, sp_after): {irq_clobber_samples:?}"
    );

    if let Some(watch) = session.work_ram_watch_state() {
        eprintln!(
            "sfiii3n work_ram_watch summary: writes={} flag_slot_writes={} progress_slot_writes={} last={:?}",
            watch.write_count(),
            watch.flag_slot_write_count(),
            watch.progress_slot_write_count(),
            watch.last_write(),
        );
        for (index, write) in watch.flag_slot_writes().iter().enumerate() {
            eprintln!(
                "sfiii3n flag_slot_write[{index}]: addr={:#010x} value={:#04x} source={:?} pc={:?}",
                write.address(),
                write.value(),
                write.source(),
                write.instruction_pc().map(|pc| format!("{pc:#010x}")),
            );
        }
        for (index, write) in watch.progress_slot_writes().iter().enumerate() {
            eprintln!(
                "sfiii3n progress_slot_write[{index}]: addr={:#010x} value={:#04x} source={:?} pc={:?}",
                write.address(),
                write.value(),
                write.source(),
                write.instruction_pc().map(|pc| format!("{pc:#010x}")),
            );
        }
        for (index, write) in watch.r14_block_writes().iter().enumerate() {
            eprintln!(
                "sfiii3n r14_block_write[{index}]: addr={:#010x} value={:#04x} source={:?} pc={:?}",
                write.address(),
                write.value(),
                write.source(),
                write.instruction_pc().map(|pc| format!("{pc:#010x}")),
            );
        }
    } else {
        eprintln!("sfiii3n work_ram_watch summary: unavailable (unified bus)");
    }

    let ppu_state = session.ppu_state();
    let irq = session.irq_state();
    let ack = session.irq_ack_state();
    eprintln!(
        "sfiii3n final DMA/IRQ: dma_status={:?} char_wr={:?}/trig={:?} first_char_wr={:?} first_char_list={:?} pal_wr={:?}/trig={:?} first_pal_wr={:?} irq12_assert={:?} irq10_assert={:?} irq12_ack={:?} irq10_ack={:?} irq14_ack={:?} irq6_ack={:?} unselected_ppu_wr={:?}",
        ppu_state.map(|s| s.dma_status()),
        ppu_state.map(|s| s.character_dma_write_count()),
        ppu_state.map(|s| s.character_dma_trigger_count()),
        ppu_state.map(|s| s.first_character_dma_write_address()),
        ppu_state.map(|s| s.first_character_dma_trigger_list_word()),
        ppu_state.map(|s| s.palette_dma_write_count()),
        ppu_state.map(|s| s.palette_dma_trigger_count()),
        ppu_state.map(|s| s.first_palette_dma_write_address()),
        irq.map(|s| s.is_asserted(Cps3IrqAckLine::Irq12)),
        irq.map(|s| s.is_asserted(Cps3IrqAckLine::Irq10)),
        ack.map(|s| s.count(Cps3IrqAckLine::Irq12)),
        ack.map(|s| s.count(Cps3IrqAckLine::Irq10)),
        ack.map(|s| s.count(Cps3IrqAckLine::Irq14)),
        ack.map(|s| s.count(Cps3IrqAckLine::Irq6)),
        session.unselected_ppu_bus_state().map(|s| s.write_count()),
    );
}

fn local_media_root() -> PathBuf {
    std::env::var_os("LANGAME_CPS3_ROM_ROOT")
        .map(PathBuf::from)
        .expect("set LANGAME_CPS3_ROM_ROOT to the local read-only archive directory")
}

fn assert_resets_and_retires_first_instruction(set_id: &str, views: Cps3ProgramViews) {
    let mut board = board_from_views(set_id, views);
    let start_pc = board.cpu().pc();
    let interval = board
        .run_interval(1)
        .unwrap_or_else(|error| panic!("{set_id} first SH-2 instruction failed: {error}"));
    assert_eq!(interval.start_pc, start_pc, "{set_id} reset PC changed");
    assert_eq!(
        interval.instructions_retired, 1,
        "{set_id} did not retire its first SH-2 instruction"
    );
}

fn board_from_views(set_id: &str, views: Cps3ProgramViews) -> Cps3MainCpuBoard {
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0200_0000, 0x0008_0000)
            .expect("the fixed CPS-3 work-RAM mapping is valid"),
        Sh2Endianness::Big,
    )
    .unwrap_or_else(|error| panic!("{set_id} program views overlap work RAM: {error}"));
    board
        .reset_from_boot_vectors()
        .unwrap_or_else(|error| panic!("{set_id} has invalid reset opcode vectors: {error}"));
    board
}
