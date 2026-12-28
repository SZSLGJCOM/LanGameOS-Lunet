//! Research diagnostics for a local `1941.zip` fixture.
//!
//! The formal CPS-1 ROM layouts are the only source of member hashes, lengths, and load geometry.
//! This module merely maps its historic audit aliases (`1941_e`, `1941_em`, and `1941_u`) to those
//! registered layouts, then keeps the opaque research assembly and local-probe boundary. Successful
//! assembly remains byte-contract evidence, not a boot or playability claim.

use arcade_set_media::open_pinned_media_file;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek};
use std::path::Path;
#[cfg(test)]
use std::sync::Arc;

use crate::cartridge::{
    CpsCartridge, assemble_archive_reader_with_layout, inspect_verified_archive_reader_layouts,
};
use crate::romdb::{
    CPS1_1941_LAYOUT, CPS1_1941R1_LAYOUT, CPS1_1941U_LAYOUT, CpsLayout, layout_member_matches,
};

/// An unproven load-map assumption retained by this research contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps1ResearchHypothesis {
    /// Program addresses and byte-lane load spans are a research mapping, not a board assertion.
    ProgramLoadGeometry,
    /// Candidate graphics-member grouping and destination geometry are not proven by ZIP bytes.
    GraphicsLoadGeometry,
    /// The selected Z80-like member's region placement is not proven by ZIP bytes.
    AudioCpuLoadGeometry,
    /// The selected sample-member placement is not proven by ZIP bytes.
    SampleLoadGeometry,
}

const RESEARCH_HYPOTHESES: &[Cps1ResearchHypothesis] = &[
    Cps1ResearchHypothesis::ProgramLoadGeometry,
    Cps1ResearchHypothesis::GraphicsLoadGeometry,
    Cps1ResearchHypothesis::AudioCpuLoadGeometry,
    Cps1ResearchHypothesis::SampleLoadGeometry,
];

/// Observed values produced by byte-interleaving the first selected program pair.
///
/// They only document the local archive audit. They do not constitute boot, compatibility, or
/// hardware evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps1ResearchProgramVectorObservation {
    pub reset_stack_pointer: u32,
    pub reset_program_counter: u32,
}

/// A non-geographical archive label for one byte-verified research member group.
///
/// `id` values such as `1941_e` identify local archive groups only; they make no territory,
/// revision, board, or product-compatibility claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps1ResearchArchiveLayout {
    id: &'static str,
    canonical_layout_id: &'static str,
    candidate_member_names: &'static [&'static str],
    program_vector_observation: Cps1ResearchProgramVectorObservation,
}

impl Cps1ResearchArchiveLayout {
    pub const fn id(&self) -> &'static str {
        self.id
    }

    /// Registered CPS-1 layout that supplies this audit alias's ROM contract.
    pub const fn canonical_layout_id(&self) -> &'static str {
        self.canonical_layout_id
    }

    /// Exact archive member names validated by this research contract.
    pub const fn candidate_member_names(&self) -> &'static [&'static str] {
        self.candidate_member_names
    }

    /// Always returns the research limitations retained for this archive contract.
    pub const fn hypotheses(&self) -> &'static [Cps1ResearchHypothesis] {
        RESEARCH_HYPOTHESES
    }

    pub const fn program_vector_observation(&self) -> Cps1ResearchProgramVectorObservation {
        self.program_vector_observation
    }
}

/// Opaque result of strict research assembly.
///
/// The private cartridge makes this result useful for byte-contract analysis while preventing it
/// from being passed directly to the CPS runtime. Product code must continue through the
/// registered `lgemu-arcade` façade.
#[derive(Clone)]
pub struct Cps1ResearchAssembly {
    layout: &'static Cps1ResearchArchiveLayout,
    cartridge: CpsCartridge,
}

/// Test-only capability for running an opaque 1941 research assembly through the local probe.
///
/// No product or general crate-internal constructor accepts this type. The local-media probe
/// receives it only from a byte-verified assembly; crate-local tests have a separate fixed
/// synthetic fixture for checkpoint coverage.
#[cfg(test)]
pub(crate) struct Cps1ResearchRuntimeProbeCartridge {
    cartridge: Arc<CpsCartridge>,
}

impl std::fmt::Debug for Cps1ResearchAssembly {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cps1ResearchAssembly")
            .field("layout_id", &self.layout.id())
            .field("verified_member_count", &self.verified_member_count())
            .field("assembled_region_digest", &self.assembled_region_digest())
            .finish()
    }
}

impl Cps1ResearchAssembly {
    pub const fn selected_layout(&self) -> &'static Cps1ResearchArchiveLayout {
        self.layout
    }

    /// Number of exact archive members accepted and assembled for the selected research label.
    pub fn verified_member_count(&self) -> usize {
        self.cartridge.rom_files.len()
    }

    /// Reads the reset vector from the assembled program bytes, without exposing those bytes.
    ///
    /// The result is a media observation, not a board, boot, or compatibility assertion.
    pub fn observed_program_vector(&self) -> Result<Cps1ResearchProgramVectorObservation, String> {
        let vector_bytes = self.cartridge.program_rom.get(..8).ok_or_else(|| {
            format!(
                "CPS-1 1941 research program image for {} lacks its reset-vector bytes",
                self.layout.id()
            )
        })?;
        let reset_stack_pointer = u32::from_be_bytes([
            vector_bytes[0],
            vector_bytes[1],
            vector_bytes[2],
            vector_bytes[3],
        ]);
        let reset_program_counter = u32::from_be_bytes([
            vector_bytes[4],
            vector_bytes[5],
            vector_bytes[6],
            vector_bytes[7],
        ]);
        Ok(Cps1ResearchProgramVectorObservation {
            reset_stack_pointer,
            reset_program_counter,
        })
    }

    /// Stable digest of assembled region bytes for research comparison only.
    ///
    /// This deliberately excludes layout IDs, board labels, archive identities, and member names
    /// so it can only distinguish the assembled bytes, not metadata attached to them.
    pub fn assembled_region_digest(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for region in [
            self.cartridge.program_rom.as_slice(),
            self.cartridge.gfx_rom.as_slice(),
            self.cartridge.z80_rom.as_ref(),
            self.cartridge.oki_rom.as_ref(),
        ] {
            hasher.update((region.len() as u64).to_le_bytes());
            hasher.update(region);
        }
        hasher.finalize().into()
    }

    /// Transfers a byte-verified research assembly into the ordinary CPS runtime for a
    /// crate-local observation. This keeps local-media diagnostics on the same bus path used by
    /// registered cartridges instead of attributing a research overlay to a product result.
    #[cfg(test)]
    pub(crate) fn into_verified_runtime_cartridge(self) -> Arc<CpsCartridge> {
        Arc::new(self.cartridge)
    }
}

#[cfg(test)]
impl Cps1ResearchRuntimeProbeCartridge {
    pub(crate) fn cartridge(&self) -> Arc<CpsCartridge> {
        Arc::clone(&self.cartridge)
    }

    /// Produces a non-product token only for crate-local unit tests of the closed runtime path.
    ///
    /// The local media probe never uses this fixture: it must consume a byte-verified assembly.
    pub(crate) fn synthetic_for_test() -> Self {
        let cartridge = CpsCartridge::from_program_bytes(&[0; 32])
            .expect("fixed synthetic research cartridge must be valid");
        Self {
            cartridge: Arc::new(cartridge),
        }
    }
}

struct ResearchLayoutContract {
    descriptor: Cps1ResearchArchiveLayout,
    manifest: &'static CpsLayout,
}

// `Cps1ResearchArchiveLayout` predates the registered layout API and exposes member names as a
// slice. Keep that stable diagnostic view while deriving every name from the formal manifest.
macro_rules! candidate_member_names {
    ($layout:expr) => {
        &[
            ($layout).files[0].name,
            ($layout).files[1].name,
            ($layout).files[2].name,
            ($layout).files[3].name,
            ($layout).files[4].name,
            ($layout).files[5].name,
            ($layout).files[6].name,
            ($layout).files[7].name,
            ($layout).files[8].name,
            ($layout).files[9].name,
            ($layout).files[10].name,
            ($layout).files[11].name,
        ]
    };
}

const CANDIDATE_MEMBERS_1941_E: &[&str] = candidate_member_names!(CPS1_1941_LAYOUT);
const CANDIDATE_MEMBERS_1941_EM: &[&str] = candidate_member_names!(CPS1_1941R1_LAYOUT);
const CANDIDATE_MEMBERS_1941_U: &[&str] = candidate_member_names!(CPS1_1941U_LAYOUT);

static RESEARCH_LAYOUTS: &[ResearchLayoutContract] = &[
    ResearchLayoutContract {
        descriptor: Cps1ResearchArchiveLayout {
            id: "1941_e",
            canonical_layout_id: "1941",
            candidate_member_names: CANDIDATE_MEMBERS_1941_E,
            program_vector_observation: Cps1ResearchProgramVectorObservation {
                reset_stack_pointer: 0x00ff_0cee,
                reset_program_counter: 0x0005_4c26,
            },
        },
        manifest: &CPS1_1941_LAYOUT,
    },
    ResearchLayoutContract {
        descriptor: Cps1ResearchArchiveLayout {
            id: "1941_em",
            canonical_layout_id: "1941r1",
            candidate_member_names: CANDIDATE_MEMBERS_1941_EM,
            program_vector_observation: Cps1ResearchProgramVectorObservation {
                reset_stack_pointer: 0x00ff_0cee,
                reset_program_counter: 0x0005_7668,
            },
        },
        manifest: &CPS1_1941R1_LAYOUT,
    },
    ResearchLayoutContract {
        descriptor: Cps1ResearchArchiveLayout {
            id: "1941_u",
            canonical_layout_id: "1941u",
            candidate_member_names: CANDIDATE_MEMBERS_1941_U,
            program_vector_observation: Cps1ResearchProgramVectorObservation {
                reset_stack_pointer: 0x00ff_0cee,
                reset_program_counter: 0x0005_7630,
            },
        },
        manifest: &CPS1_1941U_LAYOUT,
    },
];

/// Inspect all fully byte-validated local 1941 research labels from a pinned ZIP path.
pub fn inspect_1941_zip_layouts(
    path: &Path,
) -> Result<Vec<&'static Cps1ResearchArchiveLayout>, String> {
    let file = open_pinned_media_file(path, "CPS-1 1941 research ZIP")?;
    let archive_bytes = file
        .metadata()
        .map_err(|error| {
            format!(
                "Failed to inspect CPS-1 1941 research ZIP {}: {error}",
                path.display()
            )
        })?
        .len();
    inspect_1941_zip_reader_layouts(file, archive_bytes)
}

/// Inspect all fully byte-validated local 1941 research labels from an immutable ZIP snapshot.
/// Archive identity is intentionally absent: it never participates in label selection.
pub fn inspect_1941_zip_reader_layouts<R: Read + Seek>(
    reader: R,
    archive_bytes: u64,
) -> Result<Vec<&'static Cps1ResearchArchiveLayout>, String> {
    inspect_verified_archive_reader_layouts(reader, archive_bytes, matching_research_manifests)?
        .into_iter()
        .map(descriptor_for_manifest)
        .collect()
}

/// Strictly validates and assembles one explicit local 1941 research label from a pinned ZIP.
/// This result cannot be used as a CPS runtime cartridge and is not a product admission result.
pub fn assemble_1941_zip_with_layout(
    path: &Path,
    layout_id: &str,
) -> Result<Cps1ResearchAssembly, String> {
    let contract = research_contract_by_id(layout_id)?;
    let file = open_pinned_media_file(path, "CPS-1 1941 research ZIP")?;
    let archive_bytes = file
        .metadata()
        .map_err(|error| {
            format!(
                "Failed to inspect CPS-1 1941 research ZIP {}: {error}",
                path.display()
            )
        })?
        .len();
    let cartridge =
        assemble_archive_reader_with_layout(path, contract.manifest, file, archive_bytes)?;
    Ok(Cps1ResearchAssembly {
        layout: &contract.descriptor,
        cartridge,
    })
}

/// Strictly validates and assembles one explicit local 1941 research label from an immutable ZIP
/// snapshot. `archive_identity` contributes only a display label inside the opaque artifact; it
/// never selects a layout.
pub fn assemble_1941_zip_reader_with_layout<R: Read + Seek>(
    archive_identity: &Path,
    layout_id: &str,
    reader: R,
    archive_bytes: u64,
) -> Result<Cps1ResearchAssembly, String> {
    let contract = research_contract_by_id(layout_id)?;
    let cartridge = assemble_archive_reader_with_layout(
        archive_identity,
        contract.manifest,
        reader,
        archive_bytes,
    )?;
    Ok(Cps1ResearchAssembly {
        layout: &contract.descriptor,
        cartridge,
    })
}

fn research_contract_by_id(layout_id: &str) -> Result<&'static ResearchLayoutContract, String> {
    let contract = RESEARCH_LAYOUTS
        .iter()
        .find(|contract| contract.descriptor.id.eq_ignore_ascii_case(layout_id))
        .ok_or_else(|| {
            "Requested CPS-1 1941 research layout is not a known archive label".to_owned()
        })?;
    if contract.descriptor.id != layout_id {
        return Err(
            "Requested CPS-1 1941 research layout must use a canonical lowercase archive label"
                .to_owned(),
        );
    }
    Ok(contract)
}

fn matching_research_manifests(file_names: &[String]) -> Vec<&'static CpsLayout> {
    RESEARCH_LAYOUTS
        .iter()
        .filter(|contract| {
            contract.manifest.files.iter().all(|spec| {
                file_names
                    .iter()
                    .filter(|name| layout_member_matches(contract.manifest, spec.name, name))
                    .count()
                    == 1
            })
        })
        .map(|contract| contract.manifest)
        .collect()
}

fn descriptor_for_manifest(
    manifest: &'static CpsLayout,
) -> Result<&'static Cps1ResearchArchiveLayout, String> {
    RESEARCH_LAYOUTS
        .iter()
        .find(|contract| contract.descriptor.canonical_layout_id() == manifest.id)
        .map(|contract| &contract.descriptor)
        .ok_or_else(|| "CPS-1 1941 research manifest lost its isolated descriptor".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot_probe::{framebuffer_color_stats, framebuffer_nonzero_pixels};
    use crate::bus::CpsResearchVideoTraceSnapshot;
    use crate::cpu::{
        CpsResearchCpuExceptionObservation, CpsResearchCpuExceptionRecorder,
        CpsResearchCpuExceptionSummary,
    };
    use crate::gfx::{
        CpsResearch1941DirectCodeRenderSnapshot, CpsResearch1941PixelLayout,
        CpsResearchScrollPalettePixel, CpsResearchVideoDecodeSnapshot, FRAME_HEIGHT, FRAME_WIDTH,
    };
    use crate::input::ArcadeButtons;
    use crate::romdb::layout_by_id;
    use crate::sound::{CpsResearchZ80AudioBankRecorder, CpsResearchZ80AudioBankSnapshot};
    use crate::{
        CPU_CYCLES_PER_FRAME, CpsCartridge, CpsConsole, CpsFrameInput, FRAME_BUFFER_LEN,
        framebuffer_hash,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs::File;
    use std::io::Cursor;
    use std::path::{Path, PathBuf};

    #[test]
    fn research_aliases_are_explicit_and_reference_registered_formal_manifests() {
        assert_eq!(
            RESEARCH_LAYOUTS
                .iter()
                .map(|contract| contract.descriptor.id())
                .collect::<Vec<_>>(),
            vec!["1941_e", "1941_em", "1941_u"]
        );
        for (contract, canonical_layout_id) in
            RESEARCH_LAYOUTS.iter().zip(["1941", "1941r1", "1941u"])
        {
            assert_eq!(contract.descriptor.candidate_member_names().len(), 12);
            assert_eq!(contract.manifest.files.len(), 12);
            assert_eq!(
                contract.descriptor.canonical_layout_id(),
                canonical_layout_id
            );
            assert_eq!(contract.manifest.id, canonical_layout_id);
            assert!(layout_by_id(contract.descriptor.id()).is_none());
            assert_eq!(
                layout_by_id(canonical_layout_id),
                Some(contract.manifest),
                "research alias must use the registered formal layout value"
            );
            assert!(
                contract
                    .descriptor
                    .candidate_member_names()
                    .iter()
                    .copied()
                    .eq(contract.manifest.files.iter().map(|file| file.name))
            );
            assert!(
                contract
                    .descriptor
                    .hypotheses()
                    .contains(&Cps1ResearchHypothesis::GraphicsLoadGeometry)
            );
        }
    }

    #[test]
    fn research_labels_reject_noncanonical_and_product_paths_remain_closed() {
        let uppercase = assemble_1941_zip_reader_with_layout(
            Path::new("ignored.zip"),
            "1941_E",
            Cursor::new(Vec::<u8>::new()),
            0,
        )
        .unwrap_err();
        assert!(uppercase.contains("canonical lowercase"), "{uppercase}");

        let unknown = assemble_1941_zip_reader_with_layout(
            Path::new("ignored.zip"),
            "1941_unknown",
            Cursor::new(Vec::<u8>::new()),
            0,
        )
        .unwrap_err();
        assert!(unknown.contains("not a known archive label"), "{unknown}");

        let product = CpsCartridge::from_zip_reader_with_layout(
            Path::new("ignored.zip"),
            "1941_e",
            Cursor::new(Vec::<u8>::new()),
            0,
        )
        .unwrap_err();
        assert!(product.contains("not a registered canonical"), "{product}");
    }

    const DEFAULT_LOCAL_RUNTIME_PROBE_FRAMES: u64 = 90;
    const MAX_LOCAL_RUNTIME_PROBE_FRAMES: u64 = 3_600;
    const MAX_LOCAL_RUNTIME_PROBE_FRAMEBUFFER_CHECKPOINTS: usize = 720;
    const RESEARCH_INPUT_STAGE_FRAMES: u64 = 1_800;
    const RESEARCH_INPUT_OBSERVATION_FRAMES: u64 = 360;
    const RESEARCH_CONTROL_OBSERVATION_FRAMES: u64 = 120;
    const PCM_ACTIVITY_THRESHOLD: f32 = 1.0e-6;
    const DEFAULT_LOCAL_RUNTIME_PROBE_LAYOUTS: &[&str] = &["1941_e", "1941_em", "1941_u"];

    #[derive(Debug)]
    struct Research1941PixelLayoutFramebufferObservation {
        pixel_layout: CpsResearch1941PixelLayout,
        framebuffer_hash: u64,
        framebuffer_threshold_active_pixels: usize,
        framebuffer_distinct_colors: usize,
        framebuffer_non_dominant_pixels: usize,
        render: CpsResearch1941DirectCodeRenderSnapshot,
    }

    impl Research1941PixelLayoutFramebufferObservation {
        fn format_report(&self) -> String {
            format!(
                concat!(
                    "layout={:?} framebuffer_hash={:#018x} threshold_active_pixels={} ",
                    "distinct_colors={} non_dominant_pixels={} render={:?}"
                ),
                self.pixel_layout,
                self.framebuffer_hash,
                self.framebuffer_threshold_active_pixels,
                self.framebuffer_distinct_colors,
                self.framebuffer_non_dominant_pixels,
                self.render,
            )
        }
    }

    #[test]
    fn counter_clockwise_research_presentation_rotation_swaps_the_frame_axes() {
        let mut source = vec![0; FRAME_BUFFER_LEN];
        let top_left = [0x11, 0x22, 0x33, 0x44];
        let bottom_right = [0x55, 0x66, 0x77, 0x88];
        source[..4].copy_from_slice(&top_left);
        let bottom_right_offset = (FRAME_HEIGHT * FRAME_WIDTH - 1) * 4;
        source[bottom_right_offset..bottom_right_offset + 4].copy_from_slice(&bottom_right);

        let rotated = rotate_framebuffer_counter_clockwise(&source);

        let top_left_destination = ((FRAME_WIDTH - 1) * FRAME_HEIGHT) * 4;
        assert_eq!(
            &rotated[top_left_destination..top_left_destination + 4],
            &top_left
        );
        let bottom_right_destination = (FRAME_HEIGHT - 1) * 4;
        assert_eq!(
            &rotated[bottom_right_destination..bottom_right_destination + 4],
            &bottom_right
        );
    }

    #[test]
    fn runtime_probe_framebuffer_checkpoints_are_sorted_and_deduplicated() {
        assert_eq!(
            parse_local_runtime_probe_framebuffer_checkpoints("1440, 1320, 1440, 1560", 1_560),
            vec![1_320, 1_440, 1_560]
        );
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Cps1ResearchControlFlowRegisters {
        /// `Cpu68000State::dar` stores D0..D7 followed by A0..A7.
        data_register_3: u32,
        data_register_4: u32,
        address_register_0: u32,
        address_register_3: u32,
        address_register_6: u32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Cps1ResearchInterruptObservation {
        /// Targets stored at 68000 autovectors 25 through 31 (IRQ levels 1 through 7).
        autovector_targets: [u32; 7],
        active_irq_level: u8,
        interrupt_mask: u32,
        pending_irq_mask: u8,
        processing_state: u8,
        last_instruction: u16,
        control_flow_registers: Cps1ResearchControlFlowRegisters,
    }

    fn render_pixel_layout_observation(
        console: &CpsConsole,
        pixel_layout: CpsResearch1941PixelLayout,
        output_dir: Option<&Path>,
        layout_id: &str,
        frame: u64,
    ) -> Research1941PixelLayoutFramebufferObservation {
        let mut framebuffer = vec![0; FRAME_BUFFER_LEN];
        let render =
            console.render_research_1941_pixel_layout_candidate(&mut framebuffer, pixel_layout);
        if let Some(output_dir) = output_dir {
            write_research_framebuffer_bmp(
                output_dir,
                layout_id,
                frame,
                pixel_layout_artifact_label(pixel_layout),
                &framebuffer,
            );
            if pixel_layout == CpsResearch1941PixelLayout::HMajor {
                let rotated = rotate_framebuffer_counter_clockwise(&framebuffer);
                write_research_rgba_bmp(
                    output_dir,
                    layout_id,
                    frame,
                    "h-major-rotated-counter-clockwise-90",
                    &rotated,
                    FRAME_HEIGHT,
                    FRAME_WIDTH,
                );
            }
        }
        let (framebuffer_distinct_colors, framebuffer_non_dominant_pixels) =
            framebuffer_color_stats(&framebuffer);
        Research1941PixelLayoutFramebufferObservation {
            pixel_layout,
            framebuffer_hash: framebuffer_hash(&framebuffer),
            framebuffer_threshold_active_pixels: framebuffer_nonzero_pixels(&framebuffer),
            framebuffer_distinct_colors,
            framebuffer_non_dominant_pixels,
            render,
        }
    }

    fn local_research_framebuffer_output_dir() -> Option<PathBuf> {
        let path = PathBuf::from(std::env::var_os("LANGAMEOS_CPS_1941_FRAMEBUFFER_DIR")?);
        let artifact_root = std::env::temp_dir().join("lunet-arcade-research");
        std::fs::create_dir_all(&artifact_root).unwrap_or_else(|error| {
            panic!(
                "failed to create CPS research artifact root {}: {error}",
                artifact_root.display()
            )
        });
        std::fs::create_dir_all(&path).unwrap_or_else(|error| {
            panic!(
                "failed to create requested CPS research framebuffer directory {}: {error}",
                path.display()
            )
        });
        let artifact_root = std::fs::canonicalize(&artifact_root).unwrap_or_else(|error| {
            panic!(
                "failed to canonicalize CPS research artifact root {}: {error}",
                artifact_root.display()
            )
        });
        let path = std::fs::canonicalize(&path).unwrap_or_else(|error| {
            panic!(
                "failed to canonicalize requested CPS research framebuffer directory {}: {error}",
                path.display()
            )
        });
        assert!(
            path.starts_with(&artifact_root),
            "LANGAMEOS_CPS_1941_FRAMEBUFFER_DIR must remain under {}",
            artifact_root.display()
        );
        Some(path)
    }

    fn write_research_framebuffer_bmp(
        output_dir: &Path,
        layout_id: &str,
        frame: u64,
        artifact_label: &str,
        framebuffer: &[u8],
    ) {
        write_research_rgba_bmp(
            output_dir,
            layout_id,
            frame,
            artifact_label,
            framebuffer,
            FRAME_WIDTH,
            FRAME_HEIGHT,
        );
    }

    fn write_research_rgba_bmp(
        output_dir: &Path,
        layout_id: &str,
        frame: u64,
        artifact_label: &str,
        framebuffer: &[u8],
        width: usize,
        height: usize,
    ) {
        let expected_len = width * height * 4;
        assert_eq!(
            framebuffer.len(),
            expected_len,
            "research framebuffer must remain RGBA8"
        );
        let pixel_offset = 14 + 40;
        let file_len = pixel_offset + framebuffer.len();
        let mut bitmap = vec![0; file_len];
        bitmap[..2].copy_from_slice(b"BM");
        bitmap[2..6].copy_from_slice(&(file_len as u32).to_le_bytes());
        bitmap[10..14].copy_from_slice(&(pixel_offset as u32).to_le_bytes());
        bitmap[14..18].copy_from_slice(&40_u32.to_le_bytes());
        bitmap[18..22].copy_from_slice(&(width as i32).to_le_bytes());
        bitmap[22..26].copy_from_slice(&(-(height as i32)).to_le_bytes());
        bitmap[26..28].copy_from_slice(&1_u16.to_le_bytes());
        bitmap[28..30].copy_from_slice(&32_u16.to_le_bytes());
        bitmap[34..38].copy_from_slice(&(framebuffer.len() as u32).to_le_bytes());
        for (rgba, bgra) in framebuffer
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bitmap[pixel_offset..].as_chunks_mut::<4>().0)
        {
            bgra.copy_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
        }
        let output_path = output_dir.join(format!(
            "cps1-1941-{layout_id}-frame-{frame}-{}.bmp",
            artifact_label
        ));
        std::fs::write(&output_path, bitmap).unwrap_or_else(|error| {
            panic!(
                "failed to write CPS research framebuffer {}: {error}",
                output_path.display()
            )
        });
    }

    fn rotate_framebuffer_counter_clockwise(framebuffer: &[u8]) -> Vec<u8> {
        let expected_len = FRAME_WIDTH * FRAME_HEIGHT * 4;
        assert_eq!(
            framebuffer.len(),
            expected_len,
            "research framebuffer must remain RGBA8"
        );
        let mut rotated = vec![0; expected_len];
        for source_y in 0..FRAME_HEIGHT {
            for source_x in 0..FRAME_WIDTH {
                let source_offset = (source_y * FRAME_WIDTH + source_x) * 4;
                let destination_x = source_y;
                let destination_y = FRAME_WIDTH - 1 - source_x;
                let destination_offset = (destination_y * FRAME_HEIGHT + destination_x) * 4;
                rotated[destination_offset..destination_offset + 4]
                    .copy_from_slice(&framebuffer[source_offset..source_offset + 4]);
            }
        }
        rotated
    }

    fn pixel_layout_artifact_label(pixel_layout: CpsResearch1941PixelLayout) -> &'static str {
        match pixel_layout {
            CpsResearch1941PixelLayout::HMajor => "research-direct-code-h-major",
            CpsResearch1941PixelLayout::PMajor => "research-direct-code-p-major",
            CpsResearch1941PixelLayout::HMajorCompact8 => {
                "research-direct-code-h-major-compact-8x8"
            }
            CpsResearch1941PixelLayout::PMajorCompact8 => {
                "research-direct-code-p-major-compact-8x8"
            }
            CpsResearch1941PixelLayout::HMajorCompact8FullImage => {
                "research-direct-code-h-major-compact-8x8-full-image"
            }
            CpsResearch1941PixelLayout::PackedNibblesHighFirst => {
                "research-direct-code-packed-nibbles-high-first"
            }
            CpsResearch1941PixelLayout::PackedNibblesLowFirst => {
                "research-direct-code-packed-nibbles-low-first"
            }
        }
    }

    fn write_research_tile_sheets(
        console: &CpsConsole,
        output_dir: &Path,
        layout_id: &str,
        frame: u64,
    ) {
        const SHEETS: &[(&str, usize, usize)] = &[
            ("tiles-8x8-code-4000", 8, 0x4000),
            ("tiles-16x16-code-0000", 16, 0),
            ("tiles-32x32-code-0400", 32, 0x0400),
        ];
        for pixel_layout in [
            CpsResearch1941PixelLayout::HMajor,
            CpsResearch1941PixelLayout::PMajor,
            CpsResearch1941PixelLayout::PackedNibblesHighFirst,
        ] {
            for &(sheet_label, tile_size, first_code) in SHEETS {
                let mut framebuffer = vec![0; FRAME_BUFFER_LEN];
                console.render_research_1941_tile_sheet(
                    &mut framebuffer,
                    pixel_layout,
                    tile_size,
                    first_code,
                );
                let artifact_label = format!(
                    "{sheet_label}-{}",
                    pixel_layout_artifact_label(pixel_layout)
                );
                write_research_framebuffer_bmp(
                    output_dir,
                    layout_id,
                    frame,
                    &artifact_label,
                    &framebuffer,
                );
            }
        }

        let mut framebuffer = vec![0; FRAME_BUFFER_LEN];
        console.render_research_1941_tile_sheet(
            &mut framebuffer,
            CpsResearch1941PixelLayout::HMajorCompact8FullImage,
            8,
            0x14000,
        );
        write_research_framebuffer_bmp(
            output_dir,
            layout_id,
            frame,
            "tiles-8x8-code-14000-h-major-compact-8x8-full-image",
            &framebuffer,
        );
    }

    fn write_research_layer_images(
        console: &CpsConsole,
        output_dir: &Path,
        layout_id: &str,
        frame: u64,
    ) {
        const LAYERS: &[(&str, CpsResearch1941PixelLayout, u8)] = &[
            (
                "layer-scroll1-h-major",
                CpsResearch1941PixelLayout::HMajor,
                0x02,
            ),
            (
                "layer-scroll2-h-major",
                CpsResearch1941PixelLayout::HMajor,
                0x04,
            ),
            (
                "layer-scroll3-h-major",
                CpsResearch1941PixelLayout::HMajor,
                0x08,
            ),
            (
                "layer-objects-h-major",
                CpsResearch1941PixelLayout::HMajor,
                0x01,
            ),
            (
                "layer-scroll1-h-major-compact-8x8",
                CpsResearch1941PixelLayout::HMajorCompact8,
                0x02,
            ),
        ];
        for &(artifact_label, pixel_layout, layer_mask) in LAYERS {
            let mut framebuffer = vec![0; FRAME_BUFFER_LEN];
            let _ = console.render_research_1941_pixel_layout_candidate_with_layer_mask(
                &mut framebuffer,
                pixel_layout,
                layer_mask,
            );
            write_research_framebuffer_bmp(
                output_dir,
                layout_id,
                frame,
                artifact_label,
                &framebuffer,
            );
        }
    }

    fn format_video_trace(trace: &CpsResearchVideoTraceSnapshot) -> String {
        let first_event_count = trace.events.len().min(16);
        let last_event_start = trace.events.len().saturating_sub(8);
        format!(
            concat!(
                "register_writes={} palette_copies={} palette_source_window_writes={} ",
                "captured_events={} dropped_events={} first_events={:?} last_events={:?}"
            ),
            trace.total_register_writes,
            trace.total_palette_copies,
            trace.total_palette_source_window_writes,
            trace.events.len(),
            trace.dropped_event_count,
            &trace.events[..first_event_count],
            &trace.events[last_event_start..],
        )
    }

    #[derive(Debug)]
    struct LocalRuntimeProbeObservation {
        layout_id: &'static str,
        reset_stack_pointer: u32,
        reset_program_counter: u32,
        initial_pc: u32,
        final_pc: u32,
        completed_frames: u64,
        pc_changed: bool,
        pc_min: u32,
        pc_max: u32,
        vram_nonzero_bytes: u64,
        framebuffer_hash_changes: u64,
        framebuffer_nonzero_pixels: usize,
        framebuffer_distinct_colors: usize,
        framebuffer_non_dominant_pixels: usize,
        total_audio_samples: u64,
        non_silent_audio_samples: u64,
        audio_frames_with_activity: u64,
        ym_nonzero_samples: u64,
        oki_nonzero_samples: u64,
        z80_final_pc: u16,
        sound_latch_count: u32,
        sound_latch2_count: u32,
        sound_latch_consumptions: u64,
        sound_latch2_consumptions: u64,
        ym_irq_assertions: u64,
        unknown_mmio_reads: u32,
        unknown_mmio_writes: u32,
        untracked_mmio_reads: u32,
        untracked_mmio_writes: u32,
        top_mmio_reads: Vec<(u32, u32)>,
        top_mmio_writes: Vec<(u32, u32)>,
        layer_enable: u8,
        layer_enable_writes: u32,
        exception_summary: CpsResearchCpuExceptionSummary,
        first_address_error_frame: Option<u64>,
        exception_observations: Vec<CpsResearchCpuExceptionObservation>,
        z80_audio_bank: CpsResearchZ80AudioBankSnapshot,
        video_decode: CpsResearchVideoDecodeSnapshot,
        scroll_palette_usage: [Vec<(CpsResearchScrollPalettePixel, usize)>; 3],
        h_major_decode_candidate: Research1941PixelLayoutFramebufferObservation,
        p_major_decode_counterexample: Research1941PixelLayoutFramebufferObservation,
        h_major_compact_8x8_candidate: Research1941PixelLayoutFramebufferObservation,
        p_major_compact_8x8_counterexample: Research1941PixelLayoutFramebufferObservation,
        packed_nibbles_high_first_candidate: Research1941PixelLayoutFramebufferObservation,
        packed_nibbles_low_first_counterexample: Research1941PixelLayoutFramebufferObservation,
        video_trace: CpsResearchVideoTraceSnapshot,
        interrupt_state: Cps1ResearchInterruptObservation,
    }

    impl LocalRuntimeProbeObservation {
        fn format_report(&self) -> String {
            format!(
                concat!(
                    "layout={} reset_sp={:#010x} reset_pc={:#010x} initial_pc={:#010x} ",
                    "final_pc={:#010x} frames={} pc_changed={} pc_range={:#010x}..={:#010x} ",
                    "vram_nonzero={} fb_hash_changes={} fb_nonzero={} fb_colors={} fb_varied={} ",
                    "audio_samples={} audio_non_silent={} audio_active_frames={} ",
                    "ym_nonzero={} oki_nonzero={} z80_pc={:#06x} sound_latch={}/{} ",
                    "sound_consumed={}/{} ym_irq={} mmio_reads={} mmio_writes={} ",
                    "mmio_untracked={}/{} layer_enable={:#04x} layer_enable_writes={} ",
                    "exception_summary={:?} first_address_error_frame={:?} ",
                    "top_mmio_reads={:?} top_mmio_writes={:?} ",
                    "exception_observations={:?} z80_audio_bank={:?} video_decode={:?} ",
                    "scroll_palette_usage={:?} ",
                    "h_major_decode_candidate=({}) p_major_decode_counterexample=({}) ",
                    "h_major_compact_8x8_candidate=({}) ",
                    "p_major_compact_8x8_counterexample=({}) ",
                    "packed_nibbles_high_first_candidate=({}) ",
                    "packed_nibbles_low_first_counterexample=({}) ",
                    "video_trace=({}) interrupt_state={:?}"
                ),
                self.layout_id,
                self.reset_stack_pointer,
                self.reset_program_counter,
                self.initial_pc,
                self.final_pc,
                self.completed_frames,
                self.pc_changed,
                self.pc_min,
                self.pc_max,
                self.vram_nonzero_bytes,
                self.framebuffer_hash_changes,
                self.framebuffer_nonzero_pixels,
                self.framebuffer_distinct_colors,
                self.framebuffer_non_dominant_pixels,
                self.total_audio_samples,
                self.non_silent_audio_samples,
                self.audio_frames_with_activity,
                self.ym_nonzero_samples,
                self.oki_nonzero_samples,
                self.z80_final_pc,
                self.sound_latch_count,
                self.sound_latch2_count,
                self.sound_latch_consumptions,
                self.sound_latch2_consumptions,
                self.ym_irq_assertions,
                self.unknown_mmio_reads,
                self.unknown_mmio_writes,
                self.untracked_mmio_reads,
                self.untracked_mmio_writes,
                self.layer_enable,
                self.layer_enable_writes,
                self.exception_summary,
                self.first_address_error_frame,
                self.top_mmio_reads,
                self.top_mmio_writes,
                self.exception_observations,
                self.z80_audio_bank,
                self.video_decode,
                self.scroll_palette_usage,
                self.h_major_decode_candidate.format_report(),
                self.p_major_decode_counterexample.format_report(),
                self.h_major_compact_8x8_candidate.format_report(),
                self.p_major_compact_8x8_counterexample.format_report(),
                self.packed_nibbles_high_first_candidate.format_report(),
                self.packed_nibbles_low_first_counterexample.format_report(),
                format_video_trace(&self.video_trace),
                self.interrupt_state,
            )
        }
    }

    fn local_research_archive_path() -> PathBuf {
        let path = PathBuf::from(
            std::env::var_os("LANGAMEOS_CPS_1941_ROM")
                .expect("LANGAMEOS_CPS_1941_ROM must name a legally supplied CPS-1 research ZIP"),
        );
        assert!(
            path.is_file(),
            "LANGAMEOS_CPS_1941_ROM must name an existing archive: {}",
            path.display()
        );
        assert_eq!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("zip"),
            "LANGAMEOS_CPS_1941_ROM must name a ZIP archive"
        );
        path
    }

    fn local_runtime_probe_frame_limit() -> u64 {
        let Some(value) = std::env::var_os("LANGAMEOS_CPS_1941_PROBE_FRAMES") else {
            return DEFAULT_LOCAL_RUNTIME_PROBE_FRAMES;
        };
        let value = value.to_string_lossy();
        let frames = value.parse::<u64>().unwrap_or_else(|error| {
            panic!(
                "LANGAMEOS_CPS_1941_PROBE_FRAMES must be an integer between 1 and {MAX_LOCAL_RUNTIME_PROBE_FRAMES}: {error}"
            )
        });
        assert!(
            (1..=MAX_LOCAL_RUNTIME_PROBE_FRAMES).contains(&frames),
            "LANGAMEOS_CPS_1941_PROBE_FRAMES must be between 1 and {MAX_LOCAL_RUNTIME_PROBE_FRAMES}, got {frames}"
        );
        frames
    }

    fn parse_local_runtime_probe_framebuffer_checkpoints(
        value: &str,
        frame_limit: u64,
    ) -> Vec<u64> {
        let mut checkpoints = BTreeSet::new();
        for checkpoint in value.split(',') {
            let checkpoint = checkpoint.trim();
            assert!(
                !checkpoint.is_empty(),
                "LANGAMEOS_CPS_1941_FRAMEBUFFER_CHECKPOINTS must be a comma-separated list of frame numbers"
            );
            let frame = checkpoint.parse::<u64>().unwrap_or_else(|error| {
                panic!(
                    "LANGAMEOS_CPS_1941_FRAMEBUFFER_CHECKPOINTS contains an invalid frame number {checkpoint:?}: {error}"
                )
            });
            assert!(
                (1..=frame_limit).contains(&frame),
                "LANGAMEOS_CPS_1941_FRAMEBUFFER_CHECKPOINTS frame {frame} must be between 1 and {frame_limit}"
            );
            checkpoints.insert(frame);
            assert!(
                checkpoints.len() <= MAX_LOCAL_RUNTIME_PROBE_FRAMEBUFFER_CHECKPOINTS,
                "LANGAMEOS_CPS_1941_FRAMEBUFFER_CHECKPOINTS may contain at most {MAX_LOCAL_RUNTIME_PROBE_FRAMEBUFFER_CHECKPOINTS} distinct frames"
            );
        }
        assert!(
            !checkpoints.is_empty(),
            "LANGAMEOS_CPS_1941_FRAMEBUFFER_CHECKPOINTS must contain at least one frame number"
        );
        checkpoints.into_iter().collect()
    }

    fn local_runtime_probe_framebuffer_checkpoints(frame_limit: u64) -> Vec<u64> {
        let Some(value) = std::env::var_os("LANGAMEOS_CPS_1941_FRAMEBUFFER_CHECKPOINTS") else {
            return Vec::new();
        };
        parse_local_runtime_probe_framebuffer_checkpoints(&value.to_string_lossy(), frame_limit)
    }

    fn local_runtime_probe_layouts() -> &'static [&'static str] {
        let Some(value) = std::env::var_os("LANGAMEOS_CPS_1941_PROBE_LAYOUT") else {
            return DEFAULT_LOCAL_RUNTIME_PROBE_LAYOUTS;
        };
        match value.to_string_lossy().as_ref() {
            "1941_e" => &["1941_e"],
            "1941_em" => &["1941_em"],
            "1941_u" => &["1941_u"],
            other => panic!(
                "LANGAMEOS_CPS_1941_PROBE_LAYOUT must be one canonical local label (1941_e, 1941_em, or 1941_u), got {other}"
            ),
        }
    }

    fn program_reset_vector(program_rom: &[u8]) -> Cps1ResearchProgramVectorObservation {
        assert!(
            program_rom.len() >= 8,
            "research program image must retain the first 68000 vector pair"
        );
        let read_u32 = |offset: usize| {
            u32::from_be_bytes(
                program_rom[offset..offset + 4]
                    .try_into()
                    .expect("fixed vector slice must contain four bytes"),
            )
        };
        Cps1ResearchProgramVectorObservation {
            reset_stack_pointer: read_u32(0),
            reset_program_counter: read_u32(4),
        }
    }

    fn dominant_scroll_palette_usage(
        console: &CpsConsole,
        layer: usize,
    ) -> Vec<(CpsResearchScrollPalettePixel, usize)> {
        let mut counts = BTreeMap::new();
        let bus = console.cpu().bus();
        for screen_y in 0..FRAME_HEIGHT {
            for screen_x in 0..FRAME_WIDTH {
                if let Some(sample) = bus.research_scroll_palette_pixel(layer, screen_x, screen_y) {
                    *counts.entry(sample).or_insert(0_usize) += 1;
                }
            }
        }

        let mut usage = counts.into_iter().collect::<Vec<_>>();
        usage.sort_by(|(left_sample, left_count), (right_sample, right_count)| {
            right_count
                .cmp(left_count)
                .then_with(|| left_sample.cmp(right_sample))
        });
        usage.truncate(12);
        usage
    }

    fn program_autovector_targets(program_rom: &[u8]) -> [u32; 7] {
        let mut targets = [0; 7];
        for (index, target) in targets.iter_mut().enumerate() {
            let offset = (24 + index + 1) * 4;
            let bytes = program_rom.get(offset..offset + 4).unwrap_or_else(|| {
                panic!(
                    "research program image must retain autovector {}",
                    index + 1
                )
            });
            *target = u32::from_be_bytes(
                bytes
                    .try_into()
                    .expect("fixed autovector slice must contain four bytes"),
            );
        }
        targets
    }

    fn probe_local_runtime(
        archive_path: &Path,
        archive_bytes: u64,
        layout_id: &'static str,
        frame_limit: u64,
    ) -> LocalRuntimeProbeObservation {
        let assembly = assemble_1941_zip_reader_with_layout(
            Path::new("1941-runtime-probe.zip"),
            layout_id,
            File::open(archive_path).unwrap_or_else(|error| {
                panic!(
                    "failed to reopen local 1941 research archive {}: {error}",
                    archive_path.display()
                )
            }),
            archive_bytes,
        )
        .unwrap_or_else(|error| {
            panic!("1941 research assembly failed before runtime probing for {layout_id}: {error}")
        });

        assert_eq!(assembly.selected_layout().id(), layout_id);
        let canonical_layout_id = assembly.selected_layout().canonical_layout_id();
        let canonical_board = research_contract_by_id(layout_id)
            .expect("selected research alias must retain its formal manifest")
            .manifest
            .board;
        let expected_vector = assembly.selected_layout().program_vector_observation();
        let observed_vector = program_reset_vector(&assembly.cartridge.program_rom);
        let autovector_targets = program_autovector_targets(&assembly.cartridge.program_rom);
        assert_eq!(
            observed_vector, expected_vector,
            "1941 research program-vector observation diverged for {layout_id}"
        );

        let mut console = CpsConsole::from_cartridge(assembly.into_verified_runtime_cartridge())
            .unwrap_or_else(|error| {
                panic!("1941 research console construction failed for {layout_id}: {error}")
            });
        assert_eq!(
            console.cpu().bus().read16(0x800160),
            0x0005,
            "registered 1941 runtime must satisfy its board-ID readback for {layout_id}"
        );
        let initial_pc = console.cpu().pc();
        assert_eq!(
            initial_pc, expected_vector.reset_program_counter,
            "1941 research CPU reset did not consume the assembled reset PC for {layout_id}"
        );

        let framebuffer_output_dir = local_research_framebuffer_output_dir();
        let framebuffer_checkpoints = local_runtime_probe_framebuffer_checkpoints(frame_limit);

        let mut prior_framebuffer_hash = framebuffer_hash(console.framebuffer());
        let mut framebuffer_hash_changes = 0_u64;
        let mut total_audio_samples = 0_u64;
        let mut non_silent_audio_samples = 0_u64;
        let mut audio_frames_with_activity = 0_u64;
        let mut ym_nonzero_samples = 0_u64;
        let mut oki_nonzero_samples = 0_u64;
        let mut exception_recorder = CpsResearchCpuExceptionRecorder::default();
        let mut first_address_error_frame = None;
        let mut z80_audio_bank_recorder = CpsResearchZ80AudioBankRecorder::default();
        console.begin_research_video_trace();

        for frame_index in 0..frame_limit {
            let address_error_count_before_frame = exception_recorder.summary().address_errors;
            let summary = console
                .run_research_frame_with_recorders(
                    CpsFrameInput::default(),
                    &mut exception_recorder,
                    &mut z80_audio_bank_recorder,
                )
                .unwrap_or_else(|error| {
                    panic!(
                        "1941 research runtime probe stopped at frame {frame_index} for {layout_id}: {error}"
                    )
                });
            assert_eq!(
                summary.frame,
                frame_index + 1,
                "1941 research runtime probe advanced an inconsistent frame counter for {layout_id}"
            );
            if first_address_error_frame.is_none()
                && exception_recorder.summary().address_errors > address_error_count_before_frame
            {
                first_address_error_frame = Some(frame_index + 1);
            }

            let samples = console.drain_audio_samples();
            assert_eq!(
                samples.len(),
                summary.sound_sample_count,
                "1941 research runtime probe returned an inconsistent audio sample count for {layout_id}"
            );
            let mut frame_has_activity = false;
            for sample in samples {
                assert!(
                    sample.is_finite(),
                    "1941 research runtime probe emitted non-finite PCM for {layout_id} at frame {frame_index}"
                );
                if sample.abs() > PCM_ACTIVITY_THRESHOLD {
                    non_silent_audio_samples = non_silent_audio_samples.saturating_add(1);
                    frame_has_activity = true;
                }
            }
            if frame_has_activity {
                audio_frames_with_activity = audio_frames_with_activity.saturating_add(1);
            }
            total_audio_samples = total_audio_samples
                .saturating_add(u64::try_from(summary.sound_sample_count).expect("usize fits u64"));
            ym_nonzero_samples = ym_nonzero_samples
                .saturating_add(u64::try_from(summary.ym_nonzero_samples).expect("usize fits u64"));
            oki_nonzero_samples = oki_nonzero_samples.saturating_add(
                u64::try_from(summary.oki_nonzero_samples).expect("usize fits u64"),
            );

            let current_framebuffer_hash = framebuffer_hash(console.framebuffer());
            if current_framebuffer_hash != prior_framebuffer_hash {
                framebuffer_hash_changes = framebuffer_hash_changes.saturating_add(1);
            }
            prior_framebuffer_hash = current_framebuffer_hash;

            let completed_frame = frame_index + 1;
            if framebuffer_checkpoints
                .binary_search(&completed_frame)
                .is_ok()
                && let Some(output_dir) = framebuffer_output_dir.as_deref()
            {
                let rotated = rotate_framebuffer_counter_clockwise(console.framebuffer());
                write_research_rgba_bmp(
                    output_dir,
                    layout_id,
                    completed_frame,
                    "timeline-checkpoint-counter-clockwise-90",
                    &rotated,
                    FRAME_HEIGHT,
                    FRAME_WIDTH,
                );
            }
        }

        assert_eq!(console.frame(), frame_limit);
        assert_eq!(
            console.cpu_cycles(),
            u64::from(CPU_CYCLES_PER_FRAME) * frame_limit,
            "1941 research runtime probe did not advance the configured CPS frame budget for {layout_id}"
        );

        let video_trace = console.take_research_video_trace().unwrap_or_else(|| {
            panic!("1941 research runtime probe lost its test-only video trace for {layout_id}")
        });
        let cpu_state = console.cpu().export_state();
        let interrupt_state = Cps1ResearchInterruptObservation {
            autovector_targets,
            active_irq_level: cpu_state.irq_level,
            interrupt_mask: cpu_state.int_mask,
            pending_irq_mask: cpu_state.pending_irq_mask,
            processing_state: cpu_state.processing_state,
            last_instruction: cpu_state.ir,
            control_flow_registers: Cps1ResearchControlFlowRegisters {
                data_register_3: cpu_state.dar[3],
                data_register_4: cpu_state.dar[4],
                address_register_0: cpu_state.dar[8],
                address_register_3: cpu_state.dar[11],
                address_register_6: cpu_state.dar[14],
            },
        };

        let probe = console.boot_probe();
        assert_eq!(probe.frame, frame_limit);
        assert_eq!(probe.layout_id.as_deref(), Some(canonical_layout_id));
        assert_eq!(probe.board.as_deref(), Some(canonical_board));
        let scroll_palette_usage =
            std::array::from_fn(|layer| dominant_scroll_palette_usage(&console, layer));

        if let Some(output_dir) = framebuffer_output_dir.as_deref() {
            write_research_framebuffer_bmp(
                output_dir,
                layout_id,
                probe.frame,
                "product-raster-raw",
                console.framebuffer(),
            );
            let rotated = rotate_framebuffer_counter_clockwise(console.framebuffer());
            write_research_rgba_bmp(
                output_dir,
                layout_id,
                probe.frame,
                "product-raster-counter-clockwise-90",
                &rotated,
                FRAME_HEIGHT,
                FRAME_WIDTH,
            );
        }
        let h_major_decode_candidate = render_pixel_layout_observation(
            &console,
            CpsResearch1941PixelLayout::HMajor,
            framebuffer_output_dir.as_deref(),
            layout_id,
            probe.frame,
        );
        let p_major_decode_counterexample = render_pixel_layout_observation(
            &console,
            CpsResearch1941PixelLayout::PMajor,
            framebuffer_output_dir.as_deref(),
            layout_id,
            probe.frame,
        );
        let h_major_compact_8x8_candidate = render_pixel_layout_observation(
            &console,
            CpsResearch1941PixelLayout::HMajorCompact8,
            framebuffer_output_dir.as_deref(),
            layout_id,
            probe.frame,
        );
        let p_major_compact_8x8_counterexample = render_pixel_layout_observation(
            &console,
            CpsResearch1941PixelLayout::PMajorCompact8,
            framebuffer_output_dir.as_deref(),
            layout_id,
            probe.frame,
        );
        let packed_nibbles_high_first_candidate = render_pixel_layout_observation(
            &console,
            CpsResearch1941PixelLayout::PackedNibblesHighFirst,
            framebuffer_output_dir.as_deref(),
            layout_id,
            probe.frame,
        );
        let packed_nibbles_low_first_counterexample = render_pixel_layout_observation(
            &console,
            CpsResearch1941PixelLayout::PackedNibblesLowFirst,
            framebuffer_output_dir.as_deref(),
            layout_id,
            probe.frame,
        );
        if let Some(output_dir) = framebuffer_output_dir.as_deref() {
            write_research_tile_sheets(&console, output_dir, layout_id, probe.frame);
            write_research_layer_images(&console, output_dir, layout_id, probe.frame);
        }

        LocalRuntimeProbeObservation {
            layout_id,
            reset_stack_pointer: observed_vector.reset_stack_pointer,
            reset_program_counter: observed_vector.reset_program_counter,
            initial_pc,
            final_pc: probe.pc,
            completed_frames: probe.frame,
            pc_changed: probe.pc_changed,
            pc_min: probe.pc_min,
            pc_max: probe.pc_max,
            vram_nonzero_bytes: probe.vram_nonzero_bytes,
            framebuffer_hash_changes,
            framebuffer_nonzero_pixels: probe.framebuffer_nonzero_pixels,
            framebuffer_distinct_colors: probe.framebuffer_distinct_colors,
            framebuffer_non_dominant_pixels: probe.framebuffer_non_dominant_pixels,
            total_audio_samples,
            non_silent_audio_samples,
            audio_frames_with_activity,
            ym_nonzero_samples,
            oki_nonzero_samples,
            z80_final_pc: probe.z80_pc,
            sound_latch_count: probe.sound_latch_count,
            sound_latch2_count: probe.sound_latch2_count,
            sound_latch_consumptions: probe.sound_latch_consumptions,
            sound_latch2_consumptions: probe.sound_latch2_consumptions,
            ym_irq_assertions: probe.ym_irq_assertions,
            unknown_mmio_reads: probe.unknown_mmio_reads,
            unknown_mmio_writes: probe.unknown_mmio_writes,
            untracked_mmio_reads: probe.untracked_mmio_reads,
            untracked_mmio_writes: probe.untracked_mmio_writes,
            top_mmio_reads: probe.top_mmio_reads,
            top_mmio_writes: probe.top_mmio_writes,
            layer_enable: probe.layer_enable,
            layer_enable_writes: probe.layer_enable_writes,
            exception_summary: exception_recorder.summary(),
            first_address_error_frame,
            exception_observations: exception_recorder.observations().to_vec(),
            z80_audio_bank: z80_audio_bank_recorder.snapshot(),
            video_decode: console.research_video_decode_snapshot(),
            scroll_palette_usage,
            h_major_decode_candidate,
            p_major_decode_counterexample,
            h_major_compact_8x8_candidate,
            p_major_compact_8x8_counterexample,
            packed_nibbles_high_first_candidate,
            packed_nibbles_low_first_counterexample,
            video_trace,
            interrupt_state,
        }
    }

    /// This intentionally records only what the current core does with a byte-verified research
    /// image. It does not assert a title screen, game flow, input response, board fidelity, boot,
    /// or playability result.
    #[test]
    #[ignore = "requires a legally supplied LANGAMEOS_CPS_1941_ROM local 1941 ZIP"]
    fn local_1941_runtime_probe_records_execution_facts_without_a_boot_claim() {
        let archive_path = local_research_archive_path();
        let archive_bytes = std::fs::metadata(&archive_path)
            .expect("local 1941 research archive metadata must be readable")
            .len();
        let frame_limit = local_runtime_probe_frame_limit();

        for &layout_id in local_runtime_probe_layouts() {
            let observation =
                probe_local_runtime(&archive_path, archive_bytes, layout_id, frame_limit);
            eprintln!(
                "CPS-1 1941 research runtime observation: {}",
                observation.format_report()
            );
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ResearchInputTimelineObservation {
        frame: u64,
        pc: u32,
        framebuffer_hash: u64,
        vram_nonzero_bytes: u64,
        total_audio_samples: u64,
        non_silent_audio_samples: u64,
        audio_frames_with_activity: u64,
        ym_active_frames: u64,
        oki_active_frames: u64,
    }

    fn new_local_research_console(
        archive_path: &Path,
        archive_bytes: u64,
        layout_id: &'static str,
    ) -> CpsConsole {
        let assembly = assemble_1941_zip_reader_with_layout(
            Path::new("1941-input-probe.zip"),
            layout_id,
            File::open(archive_path).unwrap_or_else(|error| {
                panic!(
                    "failed to reopen local 1941 research archive {} for input probe: {error}",
                    archive_path.display()
                )
            }),
            archive_bytes,
        )
        .unwrap_or_else(|error| {
            panic!("1941 research assembly failed before input probe for {layout_id}: {error}")
        });
        CpsConsole::from_cartridge(assembly.into_verified_runtime_cartridge()).unwrap_or_else(
            |error| {
                panic!(
                    "1941 research console construction failed for input probe {layout_id}: {error}"
                )
            },
        )
    }

    fn advance_input_timeline(
        console: &mut CpsConsole,
        frame_count: u64,
        input_for_offset: impl Fn(u64) -> CpsFrameInput,
    ) -> ResearchInputTimelineObservation {
        let mut total_audio_samples = 0_u64;
        let mut non_silent_audio_samples = 0_u64;
        let mut audio_frames_with_activity = 0_u64;
        let mut ym_active_frames = 0_u64;
        let mut oki_active_frames = 0_u64;

        for frame_offset in 0..frame_count {
            let summary = console
                .run_frame(input_for_offset(frame_offset))
                .unwrap_or_else(|error| {
                    panic!("1941 research input timeline stopped at offset {frame_offset}: {error}")
                });
            let samples = console.drain_audio_samples();
            assert_eq!(
                samples.len(),
                summary.sound_sample_count,
                "1941 research input timeline returned an inconsistent audio sample count at offset {frame_offset}"
            );

            let frame_non_silent_samples = samples
                .iter()
                .filter(|sample| sample.abs() > PCM_ACTIVITY_THRESHOLD)
                .count();
            total_audio_samples = total_audio_samples.saturating_add(
                u64::try_from(samples.len()).expect("1941 audio sample count must fit u64"),
            );
            non_silent_audio_samples = non_silent_audio_samples.saturating_add(
                u64::try_from(frame_non_silent_samples)
                    .expect("1941 non-silent audio sample count must fit u64"),
            );
            audio_frames_with_activity =
                audio_frames_with_activity.saturating_add(u64::from(frame_non_silent_samples != 0));
            ym_active_frames =
                ym_active_frames.saturating_add(u64::from(summary.ym_nonzero_samples != 0));
            oki_active_frames =
                oki_active_frames.saturating_add(u64::from(summary.oki_nonzero_samples != 0));
        }
        ResearchInputTimelineObservation {
            frame: console.frame(),
            pc: console.cpu().pc(),
            framebuffer_hash: framebuffer_hash(console.framebuffer()),
            vram_nonzero_bytes: console.vram_nonzero_bytes(),
            total_audio_samples,
            non_silent_audio_samples,
            audio_frames_with_activity,
            ym_active_frames,
            oki_active_frames,
        }
    }

    fn coin_then_start_player_one_input(frame_offset: u64) -> CpsFrameInput {
        let mut input = CpsFrameInput::default();
        if (2..6).contains(&frame_offset) {
            input.player1 = ArcadeButtons {
                coin: true,
                ..ArcadeButtons::default()
            };
        } else if (30..34).contains(&frame_offset) {
            input.player1 = ArcadeButtons {
                start: true,
                ..ArcadeButtons::default()
            };
        }
        input
    }

    fn move_left_and_fire_player_one_input(_: u64) -> CpsFrameInput {
        CpsFrameInput {
            player1: ArcadeButtons {
                left: true,
                lp: true,
                ..ArcadeButtons::default()
            },
            player2: ArcadeButtons::default(),
        }
    }

    /// Verifies that the real CPS system input port changes the post-title execution timeline.
    ///
    /// A branch does not claim that gameplay is correct; it prevents a visually convincing title
    /// frame from being mistaken for a non-interactive demo loop.
    #[test]
    #[ignore = "requires a legally supplied LANGAMEOS_CPS_1941_ROM local 1941 ZIP"]
    fn local_1941_coin_then_start_changes_the_post_title_timeline() {
        let archive_path = local_research_archive_path();
        let archive_bytes = std::fs::metadata(&archive_path)
            .expect("local 1941 research archive metadata must be readable")
            .len();
        let layout_id = "1941_e";
        let mut console = new_local_research_console(&archive_path, archive_bytes, layout_id);

        let staged = advance_input_timeline(&mut console, RESEARCH_INPUT_STAGE_FRAMES, |_| {
            CpsFrameInput::default()
        });
        assert_eq!(staged.frame, RESEARCH_INPUT_STAGE_FRAMES);
        let checkpoint = console.save_state().expect("save 1941 input branch");

        let neutral =
            advance_input_timeline(&mut console, RESEARCH_INPUT_OBSERVATION_FRAMES, |_| {
                CpsFrameInput::default()
            });
        let neutral_framebuffer = console.framebuffer().to_vec();
        console
            .load_state(&checkpoint)
            .expect("research checkpoint must restore before the input branch");
        let coin_then_start = advance_input_timeline(
            &mut console,
            RESEARCH_INPUT_OBSERVATION_FRAMES,
            coin_then_start_player_one_input,
        );
        let coin_then_start_framebuffer = console.framebuffer().to_vec();
        let gameplay_checkpoint = console.save_state().expect("save 1941 input branch");
        let gameplay_neutral =
            advance_input_timeline(&mut console, RESEARCH_CONTROL_OBSERVATION_FRAMES, |_| {
                CpsFrameInput::default()
            });
        let gameplay_neutral_framebuffer = console.framebuffer().to_vec();
        console
            .load_state(&gameplay_checkpoint)
            .expect("research gameplay checkpoint must restore before the control branch");
        let gameplay_left_and_fire = advance_input_timeline(
            &mut console,
            RESEARCH_CONTROL_OBSERVATION_FRAMES,
            move_left_and_fire_player_one_input,
        );
        let gameplay_left_and_fire_framebuffer = console.framebuffer().to_vec();

        if let Some(output_dir) = local_research_framebuffer_output_dir() {
            write_research_framebuffer_bmp(
                &output_dir,
                layout_id,
                coin_then_start.frame,
                "input-neutral-product-frame",
                &neutral_framebuffer,
            );
            write_research_rgba_bmp(
                &output_dir,
                layout_id,
                coin_then_start.frame,
                "input-neutral-product-frame-counter-clockwise-90",
                &rotate_framebuffer_counter_clockwise(&neutral_framebuffer),
                FRAME_HEIGHT,
                FRAME_WIDTH,
            );
            write_research_framebuffer_bmp(
                &output_dir,
                layout_id,
                coin_then_start.frame,
                "input-coin-then-start-product-frame",
                &coin_then_start_framebuffer,
            );
            write_research_rgba_bmp(
                &output_dir,
                layout_id,
                coin_then_start.frame,
                "input-coin-then-start-product-frame-counter-clockwise-90",
                &rotate_framebuffer_counter_clockwise(&coin_then_start_framebuffer),
                FRAME_HEIGHT,
                FRAME_WIDTH,
            );
            write_research_framebuffer_bmp(
                &output_dir,
                layout_id,
                gameplay_left_and_fire.frame,
                "gameplay-neutral-after-start-product-frame",
                &gameplay_neutral_framebuffer,
            );
            write_research_rgba_bmp(
                &output_dir,
                layout_id,
                gameplay_left_and_fire.frame,
                "gameplay-neutral-after-start-product-frame-counter-clockwise-90",
                &rotate_framebuffer_counter_clockwise(&gameplay_neutral_framebuffer),
                FRAME_HEIGHT,
                FRAME_WIDTH,
            );
            write_research_framebuffer_bmp(
                &output_dir,
                layout_id,
                gameplay_left_and_fire.frame,
                "gameplay-left-and-fire-after-start-product-frame",
                &gameplay_left_and_fire_framebuffer,
            );
            write_research_rgba_bmp(
                &output_dir,
                layout_id,
                gameplay_left_and_fire.frame,
                "gameplay-left-and-fire-after-start-product-frame-counter-clockwise-90",
                &rotate_framebuffer_counter_clockwise(&gameplay_left_and_fire_framebuffer),
                FRAME_HEIGHT,
                FRAME_WIDTH,
            );
        }

        assert_eq!(neutral.frame, coin_then_start.frame);
        assert_eq!(
            neutral.total_audio_samples, coin_then_start.total_audio_samples,
            "restored 1941 input branches did not preserve their audio cadence"
        );
        assert!(
            neutral.framebuffer_hash != coin_then_start.framebuffer_hash
                || neutral.pc != coin_then_start.pc
                || neutral.vram_nonzero_bytes != coin_then_start.vram_nonzero_bytes,
            "coin/start did not change the post-title 1941 timeline: neutral={neutral:?} input={coin_then_start:?}"
        );
        assert!(
            coin_then_start.non_silent_audio_samples > neutral.non_silent_audio_samples
                && coin_then_start.audio_frames_with_activity > neutral.audio_frames_with_activity,
            "coin/start did not activate guest PCM after the silent neutral timeline: neutral={neutral:?} input={coin_then_start:?}"
        );
        assert!(
            coin_then_start.ym_active_frames > neutral.ym_active_frames
                && coin_then_start.oki_active_frames > neutral.oki_active_frames,
            "coin/start did not activate both registered 1941 sound chips: neutral={neutral:?} input={coin_then_start:?}"
        );
        assert_eq!(gameplay_neutral.frame, gameplay_left_and_fire.frame);
        assert!(
            gameplay_neutral.framebuffer_hash != gameplay_left_and_fire.framebuffer_hash
                || gameplay_neutral.pc != gameplay_left_and_fire.pc
                || gameplay_neutral.vram_nonzero_bytes != gameplay_left_and_fire.vram_nonzero_bytes,
            "left/fire did not change the started 1941 timeline: neutral={gameplay_neutral:?} input={gameplay_left_and_fire:?}"
        );
        eprintln!(
            "CPS-1 1941 research input branch: staged={staged:?} neutral={neutral:?} coin_then_start={coin_then_start:?} gameplay_neutral={gameplay_neutral:?} gameplay_left_and_fire={gameplay_left_and_fire:?}"
        );
    }
}
