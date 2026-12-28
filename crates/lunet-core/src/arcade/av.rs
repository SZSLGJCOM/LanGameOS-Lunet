//! Frame presentation, input sampling and bounded AudioTrack queue.

use crate::overlay_blit::{CpuBlitter, FrameView, SrcSwizzle};
use lgemu_arcade::{
    ArcadeAudioSpec, ArcadeCabinetButtons, ArcadeCabinetFrameInput, ArcadeDisplayRotation,
    ArcadeMachine,
};
use lunet_pc_runtime::{
    audio::{LinearResampler, f32_to_i16},
    compositor::{DstRect, ScaleMode, compute_dst_rect},
};
use std::collections::VecDeque;

const RATE: u32 = 48_000;
const QUEUE_SAMPLES: usize = RATE as usize * 2 / 10; // up to 100 ms of stereo
const POLL_SAMPLES: usize = 2048;
const COIN: u32 = 1 << 11;
const START: u32 = 1 << 10;
const MAX_PRESSES: usize = 8;
const PRESS_FRAMES: u8 = 4;
const RELEASE_FRAMES: u8 = 4;

struct Press {
    key: u32,
    held: bool,
}

/// A slow peer can leave several coin/start edges between emulated frames.
/// Keep their order, including a release between two presses of the same key.
#[derive(Default)]
struct LanSystemKeys {
    presses: VecDeque<Press>,
    frames: u8,
    sampled_down: Option<bool>,
}

impl LanSystemKeys {
    fn update(&mut self, previous: u32, current: u32) {
        let released = (previous & !current) & (COIN | START);
        if released != 0 {
            for press in &mut self.presses {
                if press.key & released != 0 {
                    press.held = false;
                }
            }
        }
        // A simultaneous pair spends the credit only after inserting it.
        for key in [COIN, START] {
            if current & !previous & key != 0 && self.presses.len() < MAX_PRESSES {
                self.presses.push_back(Press { key, held: true });
            }
        }
    }

    fn sample(&mut self) -> u32 {
        let Some(press) = self.presses.front() else {
            return 0;
        };
        let down = self.frames < PRESS_FRAMES || press.held;
        self.sampled_down = Some(down);
        if down { press.key } else { 0 }
    }

    fn commit(&mut self) {
        // Buttons may have changed during network I/O. Only the level
        // actually sampled for this frame advances the pulse.
        match self.sampled_down.take() {
            None => {}
            Some(true) => self.frames = (self.frames + 1).min(PRESS_FRAMES),
            Some(false) => {
                self.frames += 1;
                if self.frames == PRESS_FRAMES + RELEASE_FRAMES {
                    self.presses.pop_front();
                    self.frames = 0;
                }
            }
        }
    }
}

pub(super) struct Gate {
    resumed: bool,
    attached: bool,
    held: [u32; 4],
    tapped: [u32; 4],
    lan_keys: Option<[LanSystemKeys; 2]>,
    samples: VecDeque<i16>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            resumed: false,
            attached: false,
            held: [0; 4],
            tapped: [0; 4],
            lan_keys: None,
            samples: VecDeque::with_capacity(QUEUE_SAMPLES),
        }
    }
}

impl Gate {
    pub fn enable_lan(&mut self) {
        self.lan_keys = Some(Default::default());
    }

    pub fn commit_lan_frame(&mut self) {
        if let Some(keys) = &mut self.lan_keys {
            for seat in keys {
                seat.commit();
            }
        }
    }

    pub fn running(&self) -> bool {
        self.resumed && self.attached
    }

    pub fn reset(&mut self) {
        self.held.fill(0);
        self.tapped.fill(0);
        if let Some(keys) = &mut self.lan_keys {
            *keys = Default::default();
        }
        self.samples.clear();
    }

    pub fn attach(&mut self, attached: bool) {
        self.attached = attached;
        if !attached {
            self.reset();
        }
    }

    pub fn pause(&mut self, paused: bool) {
        self.resumed = !paused;
        if paused {
            self.reset();
        }
    }

    pub fn buttons(&mut self, [p1, p2]: [u32; 2]) {
        self.buttons4([p1, p2, 0, 0]);
    }

    pub fn buttons4(&mut self, mut pads: [u32; 4]) {
        if self.running() {
            // Preserve action/coin/start presses shorter than one video frame.
            // Directions stay level-triggered so opposite directions cannot be
            // manufactured by a fast change of stick direction.
            let edge_mask = if let Some(keys) = &mut self.lan_keys {
                pads[keys.len()..].fill(0);
                for (seat, keys) in keys.iter_mut().enumerate() {
                    keys.update(self.held[seat], pads[seat]);
                }
                0x3f0
            } else {
                0xff0
            };
            for (seat, bits) in pads.into_iter().enumerate() {
                self.tapped[seat] |= bits & !self.held[seat] & edge_mask;
            }
            self.held = pads;
        }
    }

    pub fn sample(&mut self) -> Option<ArcadeCabinetFrameInput> {
        if !self.running() {
            return None;
        }
        let mut pads = self.held;
        if let Some(keys) = &mut self.lan_keys {
            for (bits, seat) in pads.iter_mut().zip(keys) {
                *bits = (*bits & !(COIN | START)) | seat.sample();
            }
        }
        for (bits, edges) in pads.iter_mut().zip(std::mem::take(&mut self.tapped)) {
            *bits |= edges;
        }
        Some(ArcadeCabinetFrameInput {
            player1: cabinet(pads[0]),
            player2: cabinet(pads[1]),
            player3: cabinet(pads[2]),
            player4: cabinet(pads[3]),
            ..Default::default()
        })
    }

    pub fn push(&mut self, stereo: &[f32]) {
        if !self.running() {
            return;
        }
        // Drop oldest whole L/R pairs when the platform sink falls behind.
        let incoming = &stereo[stereo.len().saturating_sub(QUEUE_SAMPLES)..];
        let overflow = (self.samples.len() + incoming.len()).saturating_sub(QUEUE_SAMPLES);
        self.samples.drain(..overflow);
        self.samples
            .extend(incoming.iter().copied().map(f32_to_i16));
    }

    pub fn take(&mut self) -> Vec<i16> {
        self.samples
            .drain(..self.samples.len().min(POLL_SAMPLES))
            .collect()
    }
}

fn cabinet(bits: u32) -> ArcadeCabinetButtons {
    let down = |index: u32| bits & (1u32 << index) != 0;
    ArcadeCabinetButtons {
        up: down(0),
        down: down(1),
        left: down(2),
        right: down(3),
        action1: down(4),
        action2: down(5),
        action3: down(6),
        action4: down(7),
        action5: down(8),
        action6: down(9),
        start: down(10),
        coin: down(11),
    }
}

pub(super) struct Audio {
    channels: u8,
    resampler: LinearResampler,
    samples: Vec<f32>,
    stereo: Vec<f32>,
}

impl Audio {
    pub fn new(spec: ArcadeAudioSpec) -> Self {
        Self {
            channels: spec.channels,
            resampler: LinearResampler::new(spec.sample_rate, RATE, usize::from(spec.channels)),
            samples: Vec::new(),
            stereo: Vec::new(),
        }
    }

    pub fn process(&mut self, input: &[f32]) -> &[f32] {
        self.samples.clear();
        self.resampler.process(input, &mut self.samples);
        if self.channels == 1 {
            self.stereo.clear();
            self.stereo
                .extend(self.samples.iter().flat_map(|&s| [s, s]));
            &self.stereo
        } else {
            &self.samples
        }
    }
}

pub(crate) struct Frame<'a> {
    pixels: &'a [u8],
    width: u32,
    height: u32,
    rotation: ArcadeDisplayRotation,
}

impl<'a> Frame<'a> {
    pub(super) fn from_machine(machine: &'a ArcadeMachine) -> Result<Self, String> {
        let video = machine.board_descriptor().video;
        let (w, h) = (usize::from(video.width), usize::from(video.height));
        let raw = machine.framebuffer();
        if raw.len() != w * h * 4 {
            return Err("街机画面尺寸与主板不匹配".into());
        }
        Ok(Self {
            pixels: raw,
            width: w as u32,
            height: h as u32,
            rotation: machine.display_rotation(),
        })
    }

    /// Checked at construction. The GPU reads exactly width × height × 4 bytes.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn raster(&self) -> (&'a [u8], u32, u32) {
        (self.pixels, self.width, self.height)
    }

    /// Board pixels are not necessarily square. A CPS raster and a 320×224
    /// raster both fill a 4:3 cabinet monitor, or 3:4 after rotation.
    pub(crate) fn viewport(&self, width: u32, height: u32) -> DstRect {
        let aspect = if self.rotation == ArcadeDisplayRotation::None {
            (4, 3)
        } else {
            (3, 4)
        };
        compute_dst_rect(aspect, (width, height), ScaleMode::FitLetterbox)
    }

    /// Triangle strip in GL order (bottom left, bottom right, top left, top right).
    /// The board framebuffer starts at the top, including for rotated cabinets.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn tex_coords(&self) -> &'static [[f32; 2]; 4] {
        match self.rotation {
            ArcadeDisplayRotation::None => &[[0., 1.], [1., 1.], [0., 0.], [1., 0.]],
            ArcadeDisplayRotation::Clockwise90 => &[[1., 1.], [1., 0.], [0., 1.], [0., 0.]],
            ArcadeDisplayRotation::CounterClockwise90 => &[[0., 0.], [0., 1.], [1., 0.], [1., 1.]],
        }
    }

    fn oriented<'b>(&'b self, rotated: &'b mut Vec<u8>) -> (&'b [u8], u32, u32) {
        if self.rotation == ArcadeDisplayRotation::None {
            return (self.pixels, self.width, self.height);
        }
        let (w, h) = (self.width as usize, self.height as usize);
        rotated.resize(self.pixels.len(), 0);
        let dst = rotated.as_chunks_mut::<4>().0;
        for (i, pixel) in self.pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let index = if self.rotation == ArcadeDisplayRotation::Clockwise90 {
                x * h + (h - 1 - y)
            } else {
                (w - 1 - x) * h + y
            };
            dst[index] = *pixel;
        }
        (rotated, self.height, self.width)
    }

    pub(crate) fn blit(
        &self,
        blitter: &mut CpuBlitter,
        canvas: &mut [u8],
        (width, height, stride): (u32, u32, u32),
        rotated: &mut Vec<u8>,
    ) {
        let (pixels, w, h) = self.oriented(rotated);
        let dst = self.viewport(width, height);
        blitter.draw(
            canvas,
            (width, height, stride),
            FrameView::new(pixels, w, h, SrcSwizzle::Rgbx),
            dst,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan_gate() -> Gate {
        let mut gate = Gate::default();
        gate.enable_lan();
        gate.attach(true);
        gate.pause(false);
        gate
    }

    #[test]
    fn lan_orders_system_keys_by_press_and_counts_only_played_frames() {
        let mut gate = lan_gate();
        // Seat 1 presses both together, seat 2 presses Start before Coin.
        gate.buttons([COIN | START, START]);
        gate.buttons([0, COIN]);
        gate.buttons([0, 0]);
        for _ in 0..12 {
            let sample = gate.sample().unwrap(); // peer is paused
            assert!(sample.player1.coin && !sample.player1.start);
            assert!(sample.player2.start && !sample.player2.coin);
        }
        for frame in 0..20 {
            let input = gate.sample().unwrap();
            let first = frame < 4;
            let second = (8..12).contains(&frame);
            assert_eq!((input.player1.coin, input.player1.start), (first, second));
            assert_eq!((input.player2.coin, input.player2.start), (second, first));
            gate.commit_lan_frame();
        }
    }

    #[test]
    fn lan_preserves_holds_and_represses_while_a_frame_is_in_flight() {
        let mut gate = lan_gate();
        assert_eq!(gate.sample().unwrap(), ArcadeCabinetFrameInput::default());
        gate.buttons([COIN, 0]);
        gate.commit_lan_frame(); // the sampled frame predates this press
        for _ in 0..12 {
            gate.buttons([COIN, 0]); // repeats never insert extra credits
            assert!(gate.sample().unwrap().player1.coin);
            gate.commit_lan_frame();
        }
        assert!(gate.sample().unwrap().player1.coin);
        gate.buttons([0, 0]);
        gate.buttons([COIN | (1 << 4), 0]);
        gate.buttons([1, 0]);
        gate.commit_lan_frame();
        for frame in 0..16 {
            let pad = gate.sample().unwrap().player1;
            assert_eq!(pad.coin, (4..8).contains(&frame));
            assert!(pad.up);
            assert_eq!(pad.action1, frame == 0);
            gate.commit_lan_frame();
        }
    }

    #[test]
    fn lan_limits_queued_presses_and_drops_them_on_pause_or_surface_loss() {
        let mut gate = lan_gate();
        for _ in 0..64 {
            gate.buttons([0, START]);
            gate.buttons([0, 0]);
        }
        let mut starts = 0;
        let mut previous = false;
        for _ in 0..80 {
            let pressed = gate.sample().unwrap().player2.start;
            starts += usize::from(pressed && !previous);
            previous = pressed;
            gate.commit_lan_frame();
        }
        assert_eq!(starts, MAX_PRESSES);
        for detach in [false, true] {
            gate.buttons([COIN | START, START]);
            gate.buttons([0, 0]);
            assert!(gate.sample().unwrap().player1.coin);
            if detach {
                gate.attach(false);
                gate.attach(true);
            } else {
                gate.pause(true);
                gate.pause(false);
            }
            gate.commit_lan_frame();
            assert_eq!(gate.sample().unwrap(), ArcadeCabinetFrameInput::default());
        }
    }

    #[test]
    fn third_and_fourth_pads_keep_their_own_edges_only_in_local_play() {
        let mut gate = Gate::default();
        gate.attach(true);
        gate.pause(false);
        let held = [1, 2, COIN | (1 << 7) | 4, START | (1 << 6) | 8];
        gate.buttons4(held);
        gate.buttons4([1, 2, 8, 4]);
        let input = gate.sample().unwrap();
        assert!(input.player1.up && input.player2.down);
        assert!(input.player3.coin && input.player3.action4 && input.player3.right);
        assert!(!input.player3.left && !input.player3.start);
        assert!(input.player4.start && input.player4.action3 && input.player4.left);
        assert!(!input.player4.right && !input.player4.coin);
        let next = gate.sample().unwrap();
        assert_eq!(next.player3, cabinet(8));
        assert_eq!(next.player4, cabinet(4));
        gate.buttons4(held);
        gate.pause(true);
        gate.pause(false);
        assert_eq!(gate.sample().unwrap(), ArcadeCabinetFrameInput::default());
        gate.buttons4(held);
        gate.attach(false);
        gate.attach(true);
        assert_eq!(gate.sample().unwrap(), ArcadeCabinetFrameInput::default());
        let mut lan = lan_gate();
        lan.buttons4(held);
        let input = lan.sample().unwrap();
        assert_eq!(input.player3, cabinet(0));
        assert_eq!(input.player4, cabinet(0));
    }

    #[test]
    fn six_buttons_quick_coin_and_two_seats_are_independent() {
        let mut gate = Gate::default();
        gate.attach(true);
        assert!(gate.sample().is_none());
        gate.pause(false);
        gate.buttons([1 << 11, 1 << 10]);
        gate.buttons([0x3f0 | 1, 1 << 3]);
        let input = gate.sample().unwrap();
        let p1 = input.player1;
        assert!(p1.up && p1.coin && !p1.start);
        assert!(p1.action1 && p1.action2 && p1.action3 && p1.action4 && p1.action5 && p1.action6);
        assert_eq!(
            input.player2,
            ArcadeCabinetButtons {
                right: true,
                start: true,
                ..Default::default()
            }
        );
        let next = gate.sample().unwrap();
        assert!(!next.player1.coin && !next.player2.start);
        assert!(next.player1.action6 && next.player2.right);
        gate.buttons([0x3f0 | 1, 0]);
        gate.buttons([0, 0]);
        assert_eq!(gate.sample().unwrap(), ArcadeCabinetFrameInput::default());
        gate.buttons([1 << 11, 1 << 10]);
        gate.attach(false);
        gate.attach(true);
        assert_eq!(gate.sample().unwrap(), ArcadeCabinetFrameInput::default());
    }

    #[test]
    fn audio_is_stereo_bounded_and_flushed_on_surface_loss_and_pause() {
        let mut gate = Gate::default();
        let mut audio = Audio::new(ArcadeAudioSpec {
            sample_rate: 24_000,
            channels: 1,
        });
        let stereo = audio.process(&[0.5; 240]);
        assert_eq!(stereo.len(), 960);
        gate.pause(false);
        gate.push(stereo);
        assert!(gate.take().is_empty());
        gate.attach(true);
        gate.push(stereo);
        assert_eq!(gate.take(), vec![16384; 960]);
        gate.push(&[1.0; QUEUE_SAMPLES]);
        gate.push(&[-1., 1.]);
        let drained: Vec<_> = std::iter::from_fn(|| gate.samples.pop_front()).collect();
        assert_eq!(drained.len(), QUEUE_SAMPLES);
        assert_eq!(&drained[QUEUE_SAMPLES - 2..], &[i16::MIN, i16::MAX]);
        gate.push(stereo);
        gate.attach(false);
        assert!(gate.take().is_empty());
        gate.attach(true);
        gate.push(stereo);
        gate.pause(true);
        assert!(gate.take().is_empty());
    }

    #[test]
    fn gpu_corners_match_the_cabinet_and_the_upload_keeps_native_dimensions() {
        use ArcadeDisplayRotation::*;
        // A B   ... top row, C D bottom row. Sample the strip's corners in
        // reading order and check them against the physically rotated cabinet.
        for (rotation, corners, left, width) in [
            (None, *b"ABCD", 480, 1440),
            (Clockwise90, *b"CADB", 795, 810),
            (CounterClockwise90, *b"BDAC", 795, 810),
        ] {
            let src = [0; 6 * 4];
            let frame = Frame {
                pixels: &src,
                width: 3,
                height: 2,
                rotation,
            };
            let (raster, w, h) = frame.raster();
            assert_eq!((w, h), (3, 2));
            assert!(std::ptr::eq(raster, src.as_slice()));
            let uv = frame.tex_coords();
            let actual = [2, 3, 0, 1].map(|i| {
                let [s, t] = uv[i];
                b"ABCD"[2 * t as usize + s as usize]
            });
            assert_eq!(actual, corners);
            assert_eq!(
                frame.viewport(2400, 1080),
                DstRect {
                    x: left,
                    y: 0,
                    w: width,
                    h: 1080
                }
            );
        }
    }

    #[test]
    fn rotated_frames_preserve_orientation_and_cabinet_aspect_in_strided_output() {
        let src: Vec<u8> = (1..=6).flat_map(|p| [p, 0, 0, 0]).collect();
        let mut scratch = Vec::new();
        for (orientation, expected) in [
            (ArcadeDisplayRotation::Clockwise90, [5, 3, 1, 6, 4, 2]),
            (
                ArcadeDisplayRotation::CounterClockwise90,
                [2, 4, 6, 1, 3, 5],
            ),
        ] {
            let frame = Frame {
                pixels: &src,
                width: 2,
                height: 3,
                rotation: orientation,
            };
            let (pixels, w, h) = frame.oriented(&mut scratch);
            assert_eq!((w, h), (3, 2));
            assert_eq!(
                pixels.iter().step_by(4).copied().collect::<Vec<_>>(),
                expected
            );
            let mut canvas = vec![0; 4 * 7 * 4];
            frame.blit(&mut CpuBlitter::default(), &mut canvas, (5, 4, 7), &mut scratch);
            let visible: Vec<_> = canvas.iter().step_by(4).copied().collect();
            assert_eq!(
                &visible[..7],
                &[0, expected[0], expected[1], expected[2], 0, 0, 0]
            );
            assert_eq!(
                &visible[21..],
                &[0, expected[3], expected[4], expected[5], 0, 0, 0]
            );
        }
    }
}
