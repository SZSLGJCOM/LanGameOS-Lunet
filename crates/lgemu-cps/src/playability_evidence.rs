//! Game-specific, bounded development evidence for strictly validated Street Fighter II media.
//!
//! This probe is intentionally stricter than a boot smoke test. It proves three independently
//! attributed input transitions, reaches the game's own fight-state RAM signature, and then
//! requires sustained CPU, gameplay-region video, and native YM/OKI audio activity.

use crate::{CpsConsole, CpsFrameInput, FRAME_HEIGHT, FRAME_WIDTH};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};

const COIN_INPUT_START_FRAME: u64 = 180;
const COIN_EFFECT_FRAME: u64 = 300;
const START_INPUT_START_FRAME: u64 = 960;
const SELECT_CHECKPOINT_FRAME: u64 = 1_200;
const CHARACTER_CONFIRM_START_FRAME: u64 = 1_260;
const ACTION_EFFECT_FRAME: u64 = 1_440;
const INPUT_PULSE_FRAMES: u64 = 4;
const FIGHT_SEARCH_END_FRAME: u64 = 3_600;
const FIGHT_SIGNATURE_FRAMES: u64 = 30;
const FIGHT_OBSERVATION_FRAMES: u64 = 180;
const MIN_ACTIVE_FIGHT_FRAMES: u64 = FIGHT_OBSERVATION_FRAMES - 5;
const MIN_FIGHT_PC_TRANSITIONS: u64 = FIGHT_OBSERVATION_FRAMES / 2;
const MIN_GAMEPLAY_FRAME_HASHES: usize = 30;
const MIN_GAMEPLAY_COLORS: usize = 32;
const MIN_GAMEPLAY_NON_DOMINANT_PIXELS: usize = 10_000;
const MIN_CORE_AUDIO_SAMPLES: u64 = 10_000;
const MIN_AUDIO_ACTIVE_FRAMES: u64 = 30;
const MIN_PCM_PEAK_PPM: u32 = 10_000;
const MIN_PCM_RMS_PPM: u32 = 1_000;

pub const SF2_PLAYABILITY_MAX_FRAMES: u64 = FIGHT_SEARCH_END_FRAME + FIGHT_OBSERVATION_FRAMES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sf2PlayabilityEvidence {
    pub frames: u64,
    pub cpu_cycles: u64,
    pub select_frame: u64,
    pub fight_entry_frame: u64,
    pub fight_observation_frames: u64,
    pub active_fight_frames: u64,
    pub fight_program_counter_transitions: u64,
    pub gameplay_frame_hashes: usize,
    pub max_gameplay_distinct_colors: usize,
    pub max_gameplay_non_dominant_pixels: usize,
    pub coin_input_frames: u64,
    pub start_input_frames: u64,
    pub action_input_frames: u64,
    pub coin_changed_guest_observation: bool,
    pub start_changed_guest_observation: bool,
    pub action_changed_guest_observation: bool,
    pub ym_nonzero_samples: u64,
    pub oki_nonzero_samples: u64,
    pub oki_active_voice_peak: usize,
    pub audio_active_frames: u64,
    pub max_pcm_peak_ppm: u32,
    pub max_pcm_rms_ppm: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sf2FightRam {
    player1_health: u16,
    player2_health: u16,
    round_timer: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GuestObservation {
    program_counter: u32,
    z80_program_counter: u16,
    vram_nonzero_bytes: u64,
    sound_latch_count: u32,
    sound_latch2_count: u32,
    sound_latch_consumptions: u64,
    sound_latch2_consumptions: u64,
    layer_enable_writes: u32,
    gameplay_frame_hash: u64,
    fight_ram: Sf2FightRam,
}

#[derive(Debug, Clone, Copy)]
struct GameplayFrameStats {
    hash: u64,
    distinct_colors: usize,
    non_dominant_pixels: usize,
}

/// Verifies a fresh, strictly admitted `sf2` or `sf2ua` console through an active fight.
pub fn verify_sf2_playability_evidence(
    console: &mut CpsConsole,
) -> Result<Sf2PlayabilityEvidence, String> {
    if console.frame() != 0 {
        return Err(format!(
            "SF2 playability evidence requires a fresh console at frame 0; got {}",
            console.frame()
        ));
    }
    if !matches!(console.layout_id(), Some("sf2" | "sf2ua")) {
        return Err(format!(
            "SF2 playability evidence requires an sf2/sf2ua layout; got {:?}",
            console.layout_id()
        ));
    }

    let mut coin_control = None;
    let mut start_control = None;
    let mut coin_changed_guest_observation = false;
    let mut start_changed_guest_observation = false;
    let mut coin_input_frames = 0_u64;
    let mut start_input_frames = 0_u64;

    for frame in 0..SELECT_CHECKPOINT_FRAME {
        if frame == COIN_INPUT_START_FRAME {
            coin_control = Some(console.clone());
        }
        if frame == START_INPUT_START_FRAME {
            start_control = Some(console.clone());
        }

        let mut input = CpsFrameInput::default();
        input.player1.coin = pulse_contains(COIN_INPUT_START_FRAME, frame);
        input.player1.start = pulse_contains(START_INPUT_START_FRAME, frame);
        coin_input_frames = coin_input_frames.saturating_add(input.player1.coin as u64);
        start_input_frames = start_input_frames.saturating_add(input.player1.start as u64);
        run_and_discard_audio(console, input, "SF2 select path")?;

        advance_control_until(&mut coin_control, COIN_EFFECT_FRAME)?;
        advance_control_until(&mut start_control, SELECT_CHECKPOINT_FRAME)?;

        if frame + 1 == COIN_EFFECT_FRAME {
            let control = coin_control
                .take()
                .ok_or_else(|| "SF2 coin control was not created".to_string())?;
            coin_changed_guest_observation =
                guest_observation(console) != guest_observation(&control);
            if !coin_changed_guest_observation {
                return Err(
                    "SF2 Coin pulse caused no guest-visible state or output change".to_string(),
                );
            }
        }
        if frame + 1 == SELECT_CHECKPOINT_FRAME {
            let control = start_control
                .take()
                .ok_or_else(|| "SF2 Start control was not created".to_string())?;
            start_changed_guest_observation =
                guest_observation(console) != guest_observation(&control);
            if !start_changed_guest_observation {
                return Err(
                    "SF2 Start pulse caused no guest-visible state or output change".to_string(),
                );
            }
        }
    }

    if coin_input_frames != INPUT_PULSE_FRAMES || start_input_frames != INPUT_PULSE_FRAMES {
        return Err(format!(
            "SF2 input schedule diverged: coin={coin_input_frames} start={start_input_frames}"
        ));
    }
    let select_fight_ram = sf2_fight_ram(console);
    if is_initialized_sf2_fight(select_fight_ram) {
        return Err("SF2 select checkpoint already exposed the fight RAM signature".to_string());
    }
    let mut color_counts = HashMap::new();
    let select_video = gameplay_frame_stats(console.framebuffer(), &mut color_counts)?;
    require_varied_gameplay_frame(select_video, "SF2 select checkpoint")?;

    let mut action_control = None;
    let mut action_changed_guest_observation = false;
    let mut action_input_frames = 0_u64;
    let mut consecutive_fight_frames = 0_u64;
    let mut fight_entry_frame = None;

    for frame in SELECT_CHECKPOINT_FRAME..FIGHT_SEARCH_END_FRAME {
        if frame == CHARACTER_CONFIRM_START_FRAME {
            action_control = Some(console.clone());
        }
        let mut input = CpsFrameInput::default();
        input.player1.lp = pulse_contains(CHARACTER_CONFIRM_START_FRAME, frame);
        action_input_frames = action_input_frames.saturating_add(input.player1.lp as u64);
        run_and_discard_audio(console, input, "SF2 fight entry path")?;
        advance_control_until(&mut action_control, ACTION_EFFECT_FRAME)?;

        if frame + 1 == ACTION_EFFECT_FRAME {
            let control = action_control
                .take()
                .ok_or_else(|| "SF2 action control was not created".to_string())?;
            action_changed_guest_observation =
                guest_observation(console) != guest_observation(&control);
            if !action_changed_guest_observation {
                return Err(
                    "SF2 character-confirm action caused no guest-visible state or output change"
                        .to_string(),
                );
            }
        }

        if is_initialized_sf2_fight(sf2_fight_ram(console)) {
            consecutive_fight_frames = consecutive_fight_frames.saturating_add(1);
            if consecutive_fight_frames == FIGHT_SIGNATURE_FRAMES {
                fight_entry_frame = Some(console.frame());
                break;
            }
        } else {
            consecutive_fight_frames = 0;
        }
    }
    if action_input_frames != INPUT_PULSE_FRAMES {
        return Err(format!(
            "SF2 action schedule diverged: action={action_input_frames}"
        ));
    }
    if action_control.is_some() || !action_changed_guest_observation {
        return Err("SF2 action-effect checkpoint was not completed".to_string());
    }
    let fight_entry_frame = fight_entry_frame.ok_or_else(|| {
        format!(
            "SF2 did not establish a sustained fight RAM signature by frame {FIGHT_SEARCH_END_FRAME}"
        )
    })?;

    let fight_entry_video = gameplay_frame_stats(console.framebuffer(), &mut color_counts)?;
    require_varied_gameplay_frame(fight_entry_video, "SF2 fight entry")?;
    if fight_entry_video.hash == select_video.hash {
        return Err("SF2 fight entry still rendered the select checkpoint".to_string());
    }

    let mut gameplay_hashes = Vec::with_capacity(FIGHT_OBSERVATION_FRAMES as usize);
    let mut previous_pc = console.cpu().pc();
    let mut fight_program_counter_transitions = 0_u64;
    let mut active_fight_frames = 0_u64;
    let mut ym_nonzero_samples = 0_u64;
    let mut oki_nonzero_samples = 0_u64;
    let mut oki_active_voice_peak = 0_usize;
    let mut audio_active_frames = 0_u64;
    let mut max_pcm_peak_ppm = 0_u32;
    let mut max_pcm_rms_ppm = 0_u32;
    let mut max_gameplay_distinct_colors = fight_entry_video.distinct_colors;
    let mut max_gameplay_non_dominant_pixels = fight_entry_video.non_dominant_pixels;

    for _ in 0..FIGHT_OBSERVATION_FRAMES {
        let summary = console
            .run_frame(CpsFrameInput::default())
            .map_err(|error| format!("SF2 active fight frame failed: {error}"))?;
        let audio = console.drain_audio_samples();
        if audio.len() != summary.sound_sample_count {
            return Err(format!(
                "SF2 fight PCM length {} differed from frame summary {}",
                audio.len(),
                summary.sound_sample_count
            ));
        }
        let (peak_ppm, rms_ppm) = pcm_activity(&audio)?;
        audio_active_frames = audio_active_frames
            .saturating_add((peak_ppm >= MIN_PCM_PEAK_PPM && rms_ppm >= MIN_PCM_RMS_PPM) as u64);
        max_pcm_peak_ppm = max_pcm_peak_ppm.max(peak_ppm);
        max_pcm_rms_ppm = max_pcm_rms_ppm.max(rms_ppm);

        let pc = console.cpu().pc();
        fight_program_counter_transitions =
            fight_program_counter_transitions.saturating_add((pc != previous_pc) as u64);
        previous_pc = pc;
        active_fight_frames =
            active_fight_frames.saturating_add(is_active_sf2_fight(sf2_fight_ram(console)) as u64);
        ym_nonzero_samples = ym_nonzero_samples
            .checked_add(summary.ym_nonzero_samples as u64)
            .ok_or_else(|| "SF2 YM evidence count overflowed".to_string())?;
        oki_nonzero_samples = oki_nonzero_samples
            .checked_add(summary.oki_nonzero_samples as u64)
            .ok_or_else(|| "SF2 OKI evidence count overflowed".to_string())?;
        oki_active_voice_peak = oki_active_voice_peak.max(summary.oki_active_voice_peak);

        let video = gameplay_frame_stats(console.framebuffer(), &mut color_counts)?;
        gameplay_hashes.push(video.hash);
        max_gameplay_distinct_colors = max_gameplay_distinct_colors.max(video.distinct_colors);
        max_gameplay_non_dominant_pixels =
            max_gameplay_non_dominant_pixels.max(video.non_dominant_pixels);
    }
    gameplay_hashes.sort_unstable();
    gameplay_hashes.dedup();

    if active_fight_frames < MIN_ACTIVE_FIGHT_FRAMES {
        return Err(format!(
            "SF2 fight RAM was active for only {active_fight_frames}/{FIGHT_OBSERVATION_FRAMES} frames"
        ));
    }
    if fight_program_counter_transitions < MIN_FIGHT_PC_TRANSITIONS {
        return Err(format!(
            "SF2 fight PC changed on only {fight_program_counter_transitions}/{FIGHT_OBSERVATION_FRAMES} sampled frames"
        ));
    }
    if gameplay_hashes.len() < MIN_GAMEPLAY_FRAME_HASHES
        || max_gameplay_distinct_colors < MIN_GAMEPLAY_COLORS
        || max_gameplay_non_dominant_pixels < MIN_GAMEPLAY_NON_DOMINANT_PIXELS
    {
        return Err(format!(
            "SF2 fight gameplay region was insufficiently active: hashes={} colors={max_gameplay_distinct_colors} non_dominant={max_gameplay_non_dominant_pixels}",
            gameplay_hashes.len()
        ));
    }
    let core_audio_samples = ym_nonzero_samples
        .checked_add(oki_nonzero_samples)
        .ok_or_else(|| "SF2 core audio evidence count overflowed".to_string())?;
    if core_audio_samples < MIN_CORE_AUDIO_SAMPLES
        || audio_active_frames < MIN_AUDIO_ACTIVE_FRAMES
        || max_pcm_peak_ppm < MIN_PCM_PEAK_PPM
        || max_pcm_rms_ppm < MIN_PCM_RMS_PPM
    {
        return Err(format!(
            "SF2 fight audio was insufficient: core_samples={core_audio_samples} active_frames={audio_active_frames} peak_ppm={max_pcm_peak_ppm} rms_ppm={max_pcm_rms_ppm}"
        ));
    }

    Ok(Sf2PlayabilityEvidence {
        frames: console.frame(),
        cpu_cycles: console.cpu_cycles(),
        select_frame: SELECT_CHECKPOINT_FRAME,
        fight_entry_frame,
        fight_observation_frames: FIGHT_OBSERVATION_FRAMES,
        active_fight_frames,
        fight_program_counter_transitions,
        gameplay_frame_hashes: gameplay_hashes.len(),
        max_gameplay_distinct_colors,
        max_gameplay_non_dominant_pixels,
        coin_input_frames,
        start_input_frames,
        action_input_frames,
        coin_changed_guest_observation,
        start_changed_guest_observation,
        action_changed_guest_observation,
        ym_nonzero_samples,
        oki_nonzero_samples,
        oki_active_voice_peak,
        audio_active_frames,
        max_pcm_peak_ppm,
        max_pcm_rms_ppm,
    })
}

fn pulse_contains(start: u64, frame: u64) -> bool {
    (start..start + INPUT_PULSE_FRAMES).contains(&frame)
}

fn run_and_discard_audio(
    console: &mut CpsConsole,
    input: CpsFrameInput,
    label: &str,
) -> Result<(), String> {
    let summary = console
        .run_frame(input)
        .map_err(|error| format!("{label} frame {} failed: {error}", console.frame()))?;
    let audio = console.drain_audio_samples();
    if audio.len() != summary.sound_sample_count {
        return Err(format!(
            "{label} PCM length {} differed from frame summary {}",
            audio.len(),
            summary.sound_sample_count
        ));
    }
    if audio
        .iter()
        .any(|sample| !sample.is_finite() || !(-1.0..=1.0).contains(sample))
    {
        return Err(format!("{label} emitted invalid PCM"));
    }
    Ok(())
}

fn advance_control_until(
    control: &mut Option<CpsConsole>,
    target_frame: u64,
) -> Result<(), String> {
    let Some(control) = control.as_mut() else {
        return Ok(());
    };
    if control.frame() < target_frame {
        run_and_discard_audio(control, CpsFrameInput::default(), "SF2 neutral control")?;
    }
    Ok(())
}

fn guest_observation(console: &CpsConsole) -> GuestObservation {
    let probe = console.boot_probe();
    GuestObservation {
        program_counter: probe.pc,
        z80_program_counter: probe.z80_pc,
        vram_nonzero_bytes: probe.vram_nonzero_bytes,
        sound_latch_count: probe.sound_latch_count,
        sound_latch2_count: probe.sound_latch2_count,
        sound_latch_consumptions: probe.sound_latch_consumptions,
        sound_latch2_consumptions: probe.sound_latch2_consumptions,
        layer_enable_writes: probe.layer_enable_writes,
        gameplay_frame_hash: gameplay_frame_hash(console.framebuffer()),
        fight_ram: sf2_fight_ram(console),
    }
}

fn sf2_fight_ram(console: &CpsConsole) -> Sf2FightRam {
    const PLAYER1_HEALTH: u32 = 0xff_83f0;
    const PLAYER2_HEALTH: u32 = 0xff_86f0;
    const ROUND_TIMER: u32 = 0xff_8ace;

    let bus = console.cpu().bus();
    Sf2FightRam {
        player1_health: bus.read16(PLAYER1_HEALTH),
        player2_health: bus.read16(PLAYER2_HEALTH),
        round_timer: bus.read8(ROUND_TIMER),
    }
}

fn is_initialized_sf2_fight(ram: Sf2FightRam) -> bool {
    ram.player1_health == 0x90 && ram.player2_health == 0x90 && is_packed_bcd_time(ram.round_timer)
}

fn is_active_sf2_fight(ram: Sf2FightRam) -> bool {
    (1..=0x90).contains(&ram.player1_health)
        && (1..=0x90).contains(&ram.player2_health)
        && is_packed_bcd_time(ram.round_timer)
}

fn is_packed_bcd_time(value: u8) -> bool {
    value != 0 && value >> 4 <= 9 && value & 0x0f <= 9
}

fn require_varied_gameplay_frame(stats: GameplayFrameStats, label: &str) -> Result<(), String> {
    if stats.distinct_colors < MIN_GAMEPLAY_COLORS
        || stats.non_dominant_pixels < MIN_GAMEPLAY_NON_DOMINANT_PIXELS
    {
        return Err(format!(
            "{label} was not a varied gameplay frame: colors={} non_dominant={}",
            stats.distinct_colors, stats.non_dominant_pixels
        ));
    }
    Ok(())
}

fn gameplay_frame_stats(
    framebuffer: &[u8],
    counts: &mut HashMap<u32, usize>,
) -> Result<GameplayFrameStats, String> {
    let expected = FRAME_WIDTH
        .checked_mul(FRAME_HEIGHT)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "SF2 framebuffer dimensions overflowed".to_string())?;
    if framebuffer.len() != expected {
        return Err(format!(
            "SF2 framebuffer length {} differed from {expected}",
            framebuffer.len()
        ));
    }
    counts.clear();
    let mut hasher = DefaultHasher::new();
    let mut pixels = 0_usize;
    let mut dominant = 0_usize;
    for (index, pixel) in framebuffer.as_chunks::<4>().0.iter().enumerate() {
        let x = index % FRAME_WIDTH;
        let y = index / FRAME_WIDTH;
        if is_debug_hud_region(x, y) {
            continue;
        }
        let rgb = u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]);
        hasher.write_u32(rgb);
        let count = counts.entry(rgb).or_default();
        *count = count.saturating_add(1);
        dominant = dominant.max(*count);
        pixels = pixels.saturating_add(1);
    }
    Ok(GameplayFrameStats {
        hash: hasher.finish(),
        distinct_colors: counts.len(),
        non_dominant_pixels: pixels.saturating_sub(dominant),
    })
}

fn gameplay_frame_hash(framebuffer: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (index, pixel) in framebuffer.as_chunks::<4>().0.iter().enumerate() {
        let x = index % FRAME_WIDTH;
        let y = index / FRAME_WIDTH;
        if !is_debug_hud_region(x, y) {
            hasher.write(&pixel[..3]);
        }
    }
    hasher.finish()
}

fn is_debug_hud_region(x: usize, y: usize) -> bool {
    ((8..376).contains(&x) && (8..42).contains(&y)) || y >= 196
}

fn pcm_activity(audio: &[f32]) -> Result<(u32, u32), String> {
    if audio.is_empty() {
        return Ok((0, 0));
    }
    let mut peak = 0.0_f64;
    let mut square_sum = 0.0_f64;
    for &sample in audio {
        if !sample.is_finite() || !(-1.0..=1.0).contains(&sample) {
            return Err(format!("SF2 fight emitted invalid PCM sample {sample}"));
        }
        let sample = f64::from(sample);
        peak = peak.max(sample.abs());
        square_sum += sample * sample;
    }
    let rms = (square_sum / audio.len() as f64).sqrt();
    Ok((to_ppm(peak), to_ppm(rms)))
}

fn to_ppm(value: f64) -> u32 {
    (value.clamp(0.0, 1.0) * 1_000_000.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_bcd_fight_time_is_strict() {
        assert!(is_packed_bcd_time(0x99));
        assert!(is_packed_bcd_time(0x01));
        assert!(!is_packed_bcd_time(0));
        assert!(!is_packed_bcd_time(0xfa));
    }

    #[test]
    fn debug_hud_pixels_do_not_change_gameplay_hash() {
        let mut first = vec![0_u8; FRAME_WIDTH * FRAME_HEIGHT * 4];
        let mut second = first.clone();
        let offset = (8 * FRAME_WIDTH + 8) * 4;
        second[offset..offset + 3].copy_from_slice(&[255, 32, 16]);
        assert_eq!(gameplay_frame_hash(&first), gameplay_frame_hash(&second));

        let gameplay_offset = (80 * FRAME_WIDTH + 80) * 4;
        first[gameplay_offset..gameplay_offset + 3].copy_from_slice(&[0, 0, 1]);
        assert_ne!(gameplay_frame_hash(&first), gameplay_frame_hash(&second));
    }

    #[test]
    fn pcm_activity_rejects_non_finite_samples_and_reports_energy() {
        assert!(pcm_activity(&[f32::NAN]).is_err());
        let (peak, rms) = pcm_activity(&[0.5, -0.5]).unwrap();
        assert_eq!(peak, 500_000);
        assert_eq!(rms, 500_000);
    }
}
