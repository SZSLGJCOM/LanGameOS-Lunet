//! Coupled CPS-2 main and audio CPU research probe.
//!
//! This module coordinates the bounded CPU slices, their documented shared RAM
//! window, and—only when the caller supplies firmware—the existing QSound HLE.
//! Portable persistence covers the combined machine; full hardware timing,
//! audio-sink routing and launch admission remain separate responsibilities.

#[path = "state.rs"]
pub(crate) mod state;
pub use state::{CPS2_ROOM_STATE_SCHEMA_VERSION, CPS2_STATE_MAX_BYTES, CPS2_STATE_SCHEMA_VERSION};

use crate::audio_cpu::{
    Cps2AudioCpuExecutionProbe, Cps2AudioCpuExecutionProbeSummary, Cps2QSoundFramePlan,
    Cps2QSoundStereoSample,
};
use crate::bus::Cps2QSoundSharedRam;
use crate::input::{Cps2ExecutionProbeInput, Cps2InputLayout};
#[cfg(test)]
use crate::qsound::Cps2QSoundDspFirmware;
use crate::qsound::{Cps2QSoundMode, Cps2QSoundProgram};
use crate::regions::Cps2BoardMedia;
use crate::runtime::{
    Cps2ExecutionProbe, Cps2ExecutionProbeSummary, Cps2FramePresentation,
};
use crate::timing::{CPS2_AUDIO_CPU_HZ, CPS2_MAIN_CPU_HZ};

pub const CPS2_MAIN_AUDIO_EXECUTION_PROBE_CONTRACT_ID: &str =
    "langameos.cps2.main-audio-execution-probe.v1";

/// Results from one coupled research frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2MainAudioExecutionProbeSummary {
    pub frame: u64,
    pub main_cpu: Cps2ExecutionProbeSummary,
    pub audio_cpu: Cps2AudioCpuExecutionProbeSummary,
}

/// Deterministically couples the bounded main and audio research probes.
///
/// Each frame interleaves the 68000 and Z80 by scanline. A 68000 write to the
/// shared QSound RAM window or a change of the Z80 reset line first catches
/// the Z80/QSound up to that 68000 board time so the command or reset takes
/// effect later in the same frame. Scanline boundaries also catch the audio
/// slice up to the matching T-state budget. This does not claim
/// cycle-accurate board scheduling.
pub struct Cps2MainAudioExecutionProbe {
    main_cpu: Cps2ExecutionProbe,
    audio_cpu: Cps2AudioCpuExecutionProbe,
    main_audio_qsound_ram: Cps2QSoundSharedRam,
    fault_reason: Option<String>,
}

impl Clone for Cps2MainAudioExecutionProbe {
    fn clone(&self) -> Self {
        let ram = self.main_audio_qsound_ram.clone();
        let mut main_cpu = self.main_cpu.clone();
        let mut audio_cpu = self.audio_cpu.clone();
        // The copied buses address the same new physical RAM window.
        main_cpu.rebind_qsound_ram(ram.shared_handle());
        audio_cpu.rebind_qsound_ram(ram.shared_handle());
        Self {
            main_cpu,
            audio_cpu,
            main_audio_qsound_ram: ram,
            fault_reason: self.fault_reason.clone(),
        }
    }

    /// Reuses the main and audio probes' allocations. The fresh shared RAM and the rebinding
    /// follow `clone`, so neither copy ever addresses the source's shared RAM window.
    fn clone_from(&mut self, source: &Self) {
        let Self {
            main_cpu,
            audio_cpu,
            main_audio_qsound_ram,
            fault_reason,
        } = self;
        *main_audio_qsound_ram = source.main_audio_qsound_ram.clone();
        main_cpu.clone_from(&source.main_cpu);
        audio_cpu.clone_from(&source.audio_cpu);
        main_cpu.rebind_qsound_ram(main_audio_qsound_ram.shared_handle());
        audio_cpu.rebind_qsound_ram(main_audio_qsound_ram.shared_handle());
        fault_reason.clone_from(&source.fault_reason);
    }
}

impl std::fmt::Debug for Cps2MainAudioExecutionProbe {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cps2MainAudioExecutionProbe")
            .field("contract_id", &CPS2_MAIN_AUDIO_EXECUTION_PROBE_CONTRACT_ID)
            .field("selected_set_id", &self.main_cpu.selected_set_id())
            .field("frame", &self.frame())
            .field("faulted", &self.fault_reason.is_some())
            .finish()
    }
}

impl Cps2MainAudioExecutionProbe {
    /// Constructs the coupled probe with an explicit cabinet input layout.
    /// Both CPU buses receive live handles to one bounded 4 KiB shared RAM
    /// instance; ordinary probe cloning still snapshots RAM contents.
    pub fn new_with_input_layout(
        media: &Cps2BoardMedia,
        input_layout: Cps2InputLayout,
    ) -> Result<Self, String> {
        Self::new_internal(media, input_layout, None)
    }

    /// Constructs the coupled probe with an explicit QSound table source
    /// (caller-supplied firmware image or the builtin tables). The sample ROM
    /// is taken only from `media`; this path performs no firmware or
    /// sample-media discovery.
    pub fn new_with_input_layout_and_qsound_firmware(
        media: &Cps2BoardMedia,
        input_layout: Cps2InputLayout,
        program: impl Into<Cps2QSoundProgram>,
    ) -> Result<Self, String> {
        Self::new_internal(media, input_layout, Some(program.into()))
    }

    fn new_internal(
        media: &Cps2BoardMedia,
        input_layout: Cps2InputLayout,
        program: Option<Cps2QSoundProgram>,
    ) -> Result<Self, String> {
        let main_audio_qsound_ram = Cps2QSoundSharedRam::new();
        let audio_cpu = match program {
            Some(program) => Cps2AudioCpuExecutionProbe::new_with_qsound_shared_and_firmware(
                media,
                main_audio_qsound_ram.shared_handle(),
                program,
            )?,
            None => Cps2AudioCpuExecutionProbe::new_with_qsound_shared(
                media,
                main_audio_qsound_ram.shared_handle(),
            )?,
        };
        let main_cpu = Cps2ExecutionProbe::new_with_input_layout_and_qsound_shared(
            media,
            input_layout,
            main_audio_qsound_ram.shared_handle(),
        )?;
        Ok(Self {
            main_cpu,
            audio_cpu,
            main_audio_qsound_ram,
            fault_reason: None,
        })
    }

    pub const fn frame(&self) -> u64 {
        self.main_cpu.frame()
    }

    /// Exports the board's 93C46 cell image (128 bytes, big-endian words) for
    /// host persistence. It contains game settings and high scores only.
    pub fn export_eeprom_nvram(&self) -> Vec<u8> {
        self.main_cpu.eeprom_nvram().to_vec()
    }

    /// Restores a previously exported 93C46 image. Only accepted before the
    /// first frame, like a cold boot with the battery-free EEPROM fitted.
    pub fn import_eeprom_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        let image: &[u8; crate::eeprom::CPS2_EEPROM_NVRAM_BYTES] =
            bytes.try_into().map_err(|_| {
                format!(
                    "CPS-2 EEPROM image must be exactly {} bytes; received {}",
                    crate::eeprom::CPS2_EEPROM_NVRAM_BYTES,
                    bytes.len()
                )
            })?;
        if self.main_cpu.frame() != 0 {
            return Err(
                "CPS-2 EEPROM image can only be imported before the first frame".to_owned(),
            );
        }
        self.main_cpu.load_eeprom_nvram(image);
        Ok(())
    }

    /// Latches player 3/4 controls for three- and four-player cabinets.
    pub fn set_extra_player_input(&mut self, extra: crate::input::Cps2ExtraPlayersInput) {
        self.main_cpu.set_extra_player_input(extra);
    }

    pub fn main_cpu(&self) -> &Cps2ExecutionProbe {
        &self.main_cpu
    }

    #[cfg(test)]
    pub(crate) fn main_cpu_mut(&mut self) -> &mut Cps2ExecutionProbe {
        &mut self.main_cpu
    }

    pub fn audio_cpu(&self) -> &Cps2AudioCpuExecutionProbe {
        &self.audio_cpu
    }

    pub fn qsound_output_connected(&self) -> bool {
        self.audio_cpu.qsound_output_connected()
    }

    /// Table source of the connected QSound device; `None` when disconnected.
    pub fn qsound_mode(&self) -> Option<Cps2QSoundMode> {
        self.audio_cpu.qsound_mode()
    }

    /// Identity of the connected QSound table source; `None` when disconnected.
    pub fn qsound_program_identity_sha256(&self) -> Option<[u8; 32]> {
        self.audio_cpu.qsound_program_identity_sha256()
    }

    pub fn next_qsound_frame_plan(&self) -> Result<Cps2QSoundFramePlan, String> {
        self.audio_cpu.next_qsound_frame_plan()
    }

    /// Reads one byte from the bounded main/audio window for research
    /// diagnostics. It exposes no ROM or key material and provides no write
    /// path outside the emulated CPUs.
    pub fn main_audio_qsound_ram_byte(&self, offset: usize) -> Option<u8> {
        self.main_audio_qsound_ram.get(offset)
    }

    /// Reads one byte from the Z80-only secondary QSound RAM window. This is
    /// exposed only for bounded research diagnostics and is intentionally not
    /// presented as a main-CPU mailbox.
    pub fn secondary_qsound_ram_byte(&self, offset: usize) -> Option<u8> {
        self.audio_cpu.secondary_qsound_ram_byte(offset)
    }

    pub fn fault_reason(&self) -> Option<&str> {
        self.fault_reason.as_deref()
    }

    /// Advances one coupled frame with scanline-interleaved 68000 and Z80
    /// slices, including same-frame QSound RAM and Z80-reset catch-up.
    ///
    /// A failure terminally closes this coupled probe. The individual probe
    /// implementations preserve their own fault evidence; callers cannot use
    /// a partially advanced pair as a subsequent machine frame.
    pub fn run_frame(
        &mut self,
        input: Cps2ExecutionProbeInput,
    ) -> Result<Cps2MainAudioExecutionProbeSummary, String> {
        if self.qsound_output_connected() {
            return Err(
                "CPS-2 main/audio probe has QSound output connected; use run_frame_with_qsound_output with the exact caller-owned stereo slice"
                    .to_owned(),
            );
        }
        self.run_frame_inner(input, None, Cps2FramePresentation::Compose)
    }

    /// Advances one coupled frame and renders its QSound sample intervals into
    /// the exact-size caller-owned stereo slice described by
    /// `next_qsound_frame_plan`. The caller slice is published only after both
    /// CPU slices complete successfully.
    pub fn run_frame_with_qsound_output(
        &mut self,
        input: Cps2ExecutionProbeInput,
        output: &mut [Cps2QSoundStereoSample],
    ) -> Result<Cps2MainAudioExecutionProbeSummary, String> {
        self.run_frame_with_qsound_output_and_presentation(
            input,
            output,
            Cps2FramePresentation::Compose,
        )
    }

    /// [`Self::run_frame`] with an explicit video presentation choice. Audio is advanced
    /// exactly as in a composed frame.
    pub fn run_frame_with_presentation(
        &mut self,
        input: Cps2ExecutionProbeInput,
        presentation: Cps2FramePresentation,
    ) -> Result<Cps2MainAudioExecutionProbeSummary, String> {
        if self.qsound_output_connected() {
            return Err(
                "CPS-2 main/audio probe has QSound output connected; use run_frame_with_qsound_output_and_presentation with the exact caller-owned stereo slice"
                    .to_owned(),
            );
        }
        self.run_frame_inner(input, None, presentation)
    }

    /// [`Self::run_frame_with_qsound_output`] with an explicit video presentation choice. The
    /// QSound samples are rendered exactly as in a composed frame: the DSP state they advance is
    /// part of the machine.
    pub fn run_frame_with_qsound_output_and_presentation(
        &mut self,
        input: Cps2ExecutionProbeInput,
        output: &mut [Cps2QSoundStereoSample],
        presentation: Cps2FramePresentation,
    ) -> Result<Cps2MainAudioExecutionProbeSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-2 main/audio execution probe is in a terminal fault state: {reason}"
            ));
        }
        let plan = self.next_qsound_frame_plan()?;
        if output.len() != plan.sample_frames {
            return Err(format!(
                "CPS-2 coupled QSound frame requires exactly {} stereo sample frames; caller supplied {}",
                plan.sample_frames,
                output.len()
            ));
        }
        let mut staged_output = [[0_i16; crate::CPS2_QSOUND_STEREO_CHANNELS];
            crate::CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME];
        let staged_output = &mut staged_output[..plan.sample_frames];
        let summary = self.run_frame_inner(input, Some(staged_output), presentation)?;
        output.copy_from_slice(staged_output);
        Ok(summary)
    }

    fn run_frame_inner(
        &mut self,
        input: Cps2ExecutionProbeInput,
        output: Option<&mut [Cps2QSoundStereoSample]>,
        presentation: Cps2FramePresentation,
    ) -> Result<Cps2MainAudioExecutionProbeSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-2 main/audio execution probe is in a terminal fault state: {reason}"
            ));
        }
        if self.main_cpu.frame() != self.audio_cpu.frame() {
            return Err(self.record_fault(
                "CPS-2 main/audio execution probes have divergent frame counters".to_owned(),
            ));
        }

        let Cps2MainAudioExecutionProbe {
            main_cpu,
            audio_cpu,
            fault_reason,
            main_audio_qsound_ram: _,
        } = self;

        let mut output = output;
        let mut last_reset = main_cpu.audio_cpu_reset_asserted();
        let mut session = match audio_cpu.begin_coupled_frame(last_reset, output.is_some()) {
            Ok(session) => session,
            Err(error) => {
                *fault_reason = Some(error.clone());
                return Err(error);
            }
        };

        let main_cpu = match main_cpu.run_frame_with_presentation_and_audio_sync(
            input,
            presentation,
            |sync| {
                let target = main_cycles_to_audio_t_states(sync.main_cycles_in_frame)?;
                audio_cpu.catch_up_coupled_frame(&mut session, target, output.as_deref_mut())?;
                if sync.reset_asserted != last_reset {
                    audio_cpu.apply_reset_line(sync.reset_asserted);
                    last_reset = sync.reset_asserted;
                }
                Ok(())
            },
        ) {
            Ok(summary) => summary,
            Err(error) => {
                *fault_reason = Some(error.clone());
                return Err(error);
            }
        };

        let audio_cpu = match audio_cpu.finish_coupled_frame(session, output) {
            Ok(summary) => summary,
            Err(error) => {
                *fault_reason = Some(error.clone());
                return Err(error);
            }
        };
        if main_cpu.frame != audio_cpu.frame {
            let error =
                "CPS-2 main/audio execution probes diverged while advancing a coupled frame"
                    .to_owned();
            *fault_reason = Some(error.clone());
            return Err(error);
        }

        Ok(Cps2MainAudioExecutionProbeSummary {
            frame: main_cpu.frame,
            main_cpu,
            audio_cpu,
        })
    }

    fn record_fault(&mut self, error: String) -> String {
        self.fault_reason = Some(error.clone());
        error
    }
}

fn main_cycles_to_audio_t_states(main_cycles: u32) -> Result<u32, String> {
    u64::from(main_cycles)
        .checked_mul(CPS2_AUDIO_CPU_HZ)
        .and_then(|product| product.checked_div(CPS2_MAIN_CPU_HZ))
        .ok_or_else(|| "CPS-2 coupled audio T-state conversion overflow".to_owned())
        .and_then(|t_states| {
            u32::try_from(t_states)
                .map_err(|_| "CPS-2 coupled audio T-state conversion does not fit u32".to_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_cpu::Cps2AudioCpuQSoundRamWrite;
    use crate::regions::Cps2ProgramProtection;
    use std::sync::Arc;

    fn stopped_main_program() -> Vec<u8> {
        let mut program = vec![0xff; 0x400];
        program[..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[0x100..0x104].copy_from_slice(&[
            0x4e, 0x72, // STOP #$2700
            0x27, 0x00,
        ]);
        program
    }

    #[test]
    fn main_and_audio_slices_share_qram_low_byte_lane_without_unmapped_writes() {
        let mut main_program = vec![0xff; 0x400];
        main_program[..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
        main_program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        main_program[0x100..0x116].copy_from_slice(&[
            0x33, 0xfc, // MOVE.W #$aa77,($00618000).L
            0xaa, 0x77, 0x00, 0x61, 0x80, 0x00, 0x0c, 0x39, // CMPI.B #$88,($00618003).L
            0x00, 0x88, 0x00, 0x61, 0x80, 0x03, 0x66,
            0xfe, // BNE.S back to itself when the audio CPU has not started.
            0x4e, 0x72, // STOP #$2700
            0x27, 0x00,
        ]);
        let main_cpu_data: Arc<[u8]> = main_program.clone().into();
        let audio_cpu: Arc<[u8]> = {
            let mut program = vec![0xff; 0x14_000];
            program[..6].copy_from_slice(&[
                0x3e, 0x88, // LD A,$88
                0x32, 0x01, 0xc0, // LD ($c001),A
                0x76, // HALT
            ]);
            program.into()
        };
        let media = Cps2BoardMedia {
            selected_set_id: "main-audio-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data,
            main_cpu_opcodes: Some(main_program.into()),
            graphics: Arc::from([]),
            audio_cpu,
            qsound_samples: Arc::from([]),
            identity_sha256: [0x5a; 32],
        };
        let mut probe = Cps2MainAudioExecutionProbe::new_with_input_layout(
            &media,
            Cps2InputLayout::TwoPlayerSixButtons,
        )
        .unwrap();

        let mut fork = probe.clone();
        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        let fork_summary = fork.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(summary, fork_summary);

        assert_eq!(summary.frame, 1);
        assert!(summary.main_cpu.stopped);
        assert!(summary.audio_cpu.halted);
        assert_eq!(probe.main_cpu().frame(), 1);
        assert_eq!(probe.audio_cpu().frame(), 1);
        assert_eq!(probe.audio_cpu().total_main_audio_qsound_ram_writes(), 1);
        assert_eq!(
            probe.audio_cpu().last_main_audio_qsound_ram_write(),
            Some(Cps2AudioCpuQSoundRamWrite {
                address: 0xc001,
                value: 0x88,
            })
        );
        assert_eq!(probe.main_audio_qsound_ram_byte(0), Some(0x77));
        assert_eq!(probe.main_audio_qsound_ram_byte(1), Some(0x88));
        let diagnostics = probe.main_cpu().access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 0);
        assert_eq!(diagnostics.unmapped_write_count, 0);
        assert!(probe.fault_reason().is_none());
        assert_eq!(fork.frame(), probe.frame());
        assert_eq!(fork.main_audio_qsound_ram_byte(0), Some(0x77));
        fork.main_audio_qsound_ram.write(0, 0x42);
        assert_eq!(probe.main_audio_qsound_ram_byte(0), Some(0x77));
        let left = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        let right = fork.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(left, right);
    }

    #[test]
    fn clone_from_matches_clone_and_owns_its_shared_ram() {
        let main_program = {
            let mut program = vec![0xff; 0x400];
            program[..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
            program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
            program[0x100..0x10a].copy_from_slice(&[
                0x52, 0x79, // ADDQ.W #1,($00ff8000).L
                0x00, 0xff, 0x80, 0x00, 0x60, 0xf8, // BRA.S back to the ADDQ
                0x4e, 0x71, // NOP (never reached)
            ]);
            program
        };
        let audio_cpu: Arc<[u8]> = {
            let mut program = vec![0xff; 0x14_000];
            program[..6].copy_from_slice(&[
                0x3e, 0x88, // LD A,$88
                0x32, 0x01, 0xc0, // LD ($c001),A
                0x76, // HALT
            ]);
            program.into()
        };
        let media = Cps2BoardMedia {
            selected_set_id: "main-audio-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: main_program.clone().into(),
            main_cpu_opcodes: Some(main_program.into()),
            graphics: Arc::from([]),
            audio_cpu,
            qsound_samples: Arc::from([]),
            identity_sha256: [0x5a; 32],
        };
        let mut probe = Cps2MainAudioExecutionProbe::new_with_input_layout(
            &media,
            Cps2InputLayout::TwoPlayerSixButtons,
        )
        .unwrap();
        let mut stale = probe.clone();
        for _ in 0..3 {
            probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        }
        stale.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        stale.clone_from(&probe);
        let fresh = probe.clone();
        assert_eq!(stale.save_state().unwrap(), probe.save_state().unwrap());
        assert_eq!(stale.save_state().unwrap(), fresh.save_state().unwrap());

        stale.main_audio_qsound_ram.write(0, 0x42);
        let mut fresh = fresh;
        fresh.main_audio_qsound_ram.write(0, 0x42);
        let left = stale.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        let right = fresh.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(left, right);
        assert_eq!(stale.save_state().unwrap(), fresh.save_state().unwrap());
        assert_ne!(probe.main_audio_qsound_ram_byte(0), Some(0x42));
    }

    #[test]
    fn main_eeprom_port_reset_write_holds_the_next_audio_slice() {
        let mut main_program = vec![0xff; 0x400];
        main_program[..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
        main_program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        main_program[0x100..0x10c].copy_from_slice(&[
            0x33, 0xfc, // MOVE.W #$0000,($00804040).L
            0x00, 0x00, 0x00, 0x80, 0x40, 0x40, 0x4e, 0x72, // STOP #$2700
            0x27, 0x00,
        ]);
        let media = Cps2BoardMedia {
            selected_set_id: "main-audio-reset-line-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: main_program.clone().into(),
            main_cpu_opcodes: Some(main_program.into()),
            graphics: Arc::from([]),
            audio_cpu: Arc::from(vec![0x00; 0x14_000]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x9d; 32],
        };
        let mut probe = Cps2MainAudioExecutionProbe::new_with_input_layout(
            &media,
            Cps2InputLayout::TwoPlayerSixButtons,
        )
        .unwrap();

        let first = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert!(first.main_cpu.stopped);
        assert!(first.audio_cpu.executed_t_states > 0);
        assert!(probe.main_cpu().audio_cpu_reset_asserted());

        let second = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(second.audio_cpu.executed_t_states, 0);
        assert!(probe.audio_cpu().reset_asserted());
        assert_eq!(
            probe.audio_cpu().lifecycle(),
            crate::Cps2AudioCpuProbeLifecycle::ResetAsserted
        );
        assert!(probe.fault_reason().is_none());
    }

    #[test]
    fn coupled_probe_routes_z80_commands_and_exact_frame_audio_through_the_hle() {
        let main_program = stopped_main_program();
        let main_cpu_data: Arc<[u8]> = main_program.clone().into();
        let audio_cpu: Arc<[u8]> = {
            let mut program = vec![0xff; 0x14_000];
            let fixture = [
                0x3e, 0x12, // LD A,$12
                0x32, 0x00, 0xd0, // LD ($D000),A
                0x3e, 0x34, // LD A,$34
                0x32, 0x01, 0xd0, // LD ($D001),A
                0x3e, 0x56, // LD A,$56
                0x32, 0x02, 0xd0, // LD ($D002),A
                0x76, // HALT
            ];
            program[..fixture.len()].copy_from_slice(&fixture);
            program.into()
        };
        let media = Cps2BoardMedia {
            selected_set_id: "main-audio-qsound-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data,
            main_cpu_opcodes: Some(main_program.into()),
            graphics: Arc::from([]),
            audio_cpu,
            qsound_samples: Arc::from([0x40_u8]),
            identity_sha256: [0x6b; 32],
        };
        let firmware =
            Cps2QSoundDspFirmware::from_dump_bytes(&vec![0; crate::CPS2_QSOUND_DSP_REGION_BYTES])
                .unwrap();
        let mut probe = Cps2MainAudioExecutionProbe::new_with_input_layout_and_qsound_firmware(
            &media,
            Cps2InputLayout::TwoPlayerSixButtons,
            firmware,
        )
        .unwrap();

        assert!(probe.qsound_output_connected());
        let misuse = probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_err();
        assert!(misuse.contains("run_frame_with_qsound_output"), "{misuse}");
        assert_eq!(probe.frame(), 0);
        assert!(probe.fault_reason().is_none());

        let plan = probe.next_qsound_frame_plan().unwrap();
        let mut output = vec![[0_i16; 2]; plan.sample_frames];
        let summary = probe
            .run_frame_with_qsound_output(Cps2ExecutionProbeInput::default(), &mut output)
            .unwrap();

        assert_eq!(summary.frame, 1);
        assert!(summary.main_cpu.stopped);
        assert!(summary.audio_cpu.halted);
        assert_eq!(summary.audio_cpu.qsound_commands, 1);
        assert_eq!(summary.audio_cpu.qsound_sample_frames, 403);
        assert!(probe.audio_cpu().qsound_dsp_ready());
        assert!(probe.fault_reason().is_none());
    }

    #[test]
    fn coupled_failure_does_not_publish_the_completed_audio_slice() {
        let mut main_program = stopped_main_program();
        main_program[0x100..0x104].copy_from_slice(&[0xa0, 0x00, 0, 0]);
        let main_cpu_data: Arc<[u8]> = main_program.clone().into();
        let mut audio_program = vec![0xff; 0x14_000];
        audio_program[0] = 0x76; // HALT while QSound still advances for the complete frame.
        let media = Cps2BoardMedia {
            selected_set_id: "main-audio-transaction-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data,
            main_cpu_opcodes: Some(main_program.into()),
            graphics: Arc::from([]),
            audio_cpu: audio_program.into(),
            qsound_samples: Arc::from([0x40_u8]),
            identity_sha256: [0x7c; 32],
        };
        let firmware =
            Cps2QSoundDspFirmware::from_dump_bytes(&vec![0; crate::CPS2_QSOUND_DSP_REGION_BYTES])
                .unwrap();
        let mut probe = Cps2MainAudioExecutionProbe::new_with_input_layout_and_qsound_firmware(
            &media,
            Cps2InputLayout::TwoPlayerSixButtons,
            firmware,
        )
        .unwrap();
        let plan = probe.next_qsound_frame_plan().unwrap();
        let mut output = vec![[0x1234_i16, -0x1234_i16]; plan.sample_frames];
        let unchanged = output.clone();

        let error = probe
            .run_frame_with_qsound_output(Cps2ExecutionProbeInput::default(), &mut output)
            .unwrap_err();

        assert!(error.contains("frame 1"), "{error}");
        assert_eq!(output, unchanged);
        assert_eq!(probe.frame(), 0);
        assert!(probe.fault_reason().is_some());
    }

    #[test]
    fn main_cpu_mid_frame_qsound_ram_write_is_observed_by_z80_in_the_same_frame() {
        let mut main_program = vec![0xff; 0x400];
        main_program[..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
        main_program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        // Delay through a substantial fraction of the frame, then publish a
        // QSound shared-RAM command. The pre-interleave audio-then-main frame
        // ran the whole Z80 slice first, so this write could not be observed
        // until the next board frame.
        main_program[0x100..0x114].copy_from_slice(&[
            0x30, 0x3c, 0x27, 0x0f, // MOVE.W #$270F,D0
            0x51, 0xc8, 0xff, 0xfc, // DBRA D0, self
            0x33, 0xfc, // MOVE.W #$aa77,($00618000).L
            0xaa, 0x77, 0x00, 0x61, 0x80, 0x00, 0x4e, 0x72, // STOP #$2700
            0x27, 0x00,
        ]);
        let audio_cpu: Arc<[u8]> = {
            let mut program = vec![0xff; 0x14_000];
            program[..13].copy_from_slice(&[
                0x3a, 0x00, 0xc0, // LD A,($c000)
                0xfe, 0x77, // CP $77
                0x20, 0xf9, // JR NZ, wait
                0x3e, 0x88, // LD A,$88
                0x32, 0x01, 0xc0, // LD ($c001),A
                0x76, // HALT
            ]);
            program.into()
        };
        let media = Cps2BoardMedia {
            selected_set_id: "main-audio-same-frame-qram-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: main_program.clone().into(),
            main_cpu_opcodes: Some(main_program.into()),
            graphics: Arc::from([]),
            audio_cpu,
            qsound_samples: Arc::from([]),
            identity_sha256: [0xa1; 32],
        };
        let mut probe = Cps2MainAudioExecutionProbe::new_with_input_layout(
            &media,
            Cps2InputLayout::TwoPlayerSixButtons,
        )
        .unwrap();

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(summary.frame, 1);
        assert!(summary.main_cpu.stopped);
        assert!(summary.audio_cpu.halted);
        assert_eq!(probe.main_audio_qsound_ram_byte(0), Some(0x77));
        assert_eq!(probe.main_audio_qsound_ram_byte(1), Some(0x88));
        assert_eq!(
            probe.audio_cpu().last_main_audio_qsound_ram_write(),
            Some(Cps2AudioCpuQSoundRamWrite {
                address: 0xc001,
                value: 0x88,
            })
        );
        assert!(probe.fault_reason().is_none());
    }

    #[test]
    fn main_cpu_mid_frame_reset_line_write_holds_audio_cpu_in_the_same_frame() {
        let mut main_program = vec![0xff; 0x400];
        main_program[..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
        main_program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        main_program[0x100..0x114].copy_from_slice(&[
            0x30, 0x3c, 0x27, 0x0f, // MOVE.W #$270F,D0
            0x51, 0xc8, 0xff, 0xfc, // DBRA D0, self
            0x33, 0xfc, // MOVE.W #$0000,($00804040).L
            0x00, 0x00, 0x00, 0x80, 0x40, 0x40, 0x4e, 0x72, // STOP #$2700
            0x27, 0x00,
        ]);
        let media = Cps2BoardMedia {
            selected_set_id: "main-audio-same-frame-reset-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: main_program.clone().into(),
            main_cpu_opcodes: Some(main_program.into()),
            graphics: Arc::from([]),
            audio_cpu: Arc::from(vec![0x00; 0x14_000]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0xa2; 32],
        };
        let mut probe = Cps2MainAudioExecutionProbe::new_with_input_layout(
            &media,
            Cps2InputLayout::TwoPlayerSixButtons,
        )
        .unwrap();

        let first = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert!(first.main_cpu.stopped);
        assert!(first.audio_cpu.executed_t_states > 0);
        assert!(
            first.audio_cpu.executed_t_states < crate::timing::CPS2_AUDIO_CPU_T_STATES_PER_FRAME
        );
        assert!(probe.main_cpu().audio_cpu_reset_asserted());
        assert!(probe.audio_cpu().reset_asserted());
        assert_eq!(
            probe.audio_cpu().lifecycle(),
            crate::Cps2AudioCpuProbeLifecycle::ResetAsserted
        );
        assert!(probe.fault_reason().is_none());
    }
}
