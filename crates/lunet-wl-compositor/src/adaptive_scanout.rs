//! Compare SurfaceFlinger latch intervals for the same host-export swapchain.
//! Only a confirmed direct producer is a candidate. A copy trades GPU bandwidth
//! for returning its buffer at transfer completion instead of the next scanout.

use lunet_pc_runtime::host_export_swapchain::FrameCopy;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Check the real ring after note_commit, before releasing the pool lock.
/// No per-frame allocation: live AHB ids cover at most MAX_POOL_BUFFERS.
pub(crate) fn pool_pressure(
    pool: &lunet_pc_runtime::host_ahb_export::HostAhbPool,
    mut ids: impl ExactSizeIterator<Item = u32>,
) -> bool {
    !pool.is_empty()
        && pool.len() == ids.len()
        && ids.all(|id| pool.lookup_by_buffer_id(id).is_some_and(|slot| slot.busy))
}

const INTERVALS: usize = 48;
const SETTLE: usize = 4;
const HOLD_WINDOWS: u8 = 8;
const DISCONTINUITY: Duration = Duration::from_millis(250);
// Three auxiliary RGBA buffers at most, under 43 MiB before alignment.
const MAX_PIXELS: u64 = 2560 * 1440;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Sample {
    epoch: u64,
    pressure: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Work {
    Interpolate,
    Copy(Sample),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Route {
    Direct(Option<Sample>),
    Worker(Work),
}

impl Route {
    /// Exactly one recipient owns the acquire fence. Cold or unavailable
    /// workers hand it back. A passthrough cannot be scored as a copied frame.
    pub(crate) fn dispatch<T, E>(
        self,
        acquire: i32,
        enqueue: impl FnOnce(Work, i32) -> Result<T, i32>,
        direct: impl FnOnce(Option<Sample>, i32) -> Result<T, E>,
    ) -> Result<T, E> {
        match self {
            Self::Direct(sample) => direct(sample, acquire),
            Self::Worker(work) => match enqueue(work, acquire) {
                Ok(submission) => Ok(submission),
                Err(fd) => direct(None, fd),
            },
        }
    }
}

/// A GPU submit has consumed its own duplicate of the producer fence. Return
/// the transfer completion to the game exactly once, before posting the host
/// destination, which needs a distinct descriptor for the same sync_file.
pub(crate) fn finish_copy(
    completion: i32,
    record: impl FnOnce(FrameCopy),
    duplicate: impl FnOnce(i32) -> i32,
    release: impl FnOnce(i32),
    post: impl FnOnce(i32) -> bool,
) -> Result<(), &'static str> {
    let ready = if completion < 0 {
        -1
    } else {
        duplicate(completion)
    };
    release(completion);
    if completion >= 0 && ready < 0 {
        return Err("copy_fence_dup");
    }
    if !post(ready) {
        return Err("copy_post");
    }
    record(FrameCopy::GpuBlit("adaptive_scanout"));
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct Score {
    mean_us: u64,
    p95_us: u64,
}

impl Score {
    fn improved_on(self, direct: Self) -> bool {
        // A small increase in peak FPS is not worth a worse tail.
        (self.mean_us * 100 <= direct.mean_us * 95 && self.p95_us <= direct.p95_us + 1_000)
            || (self.p95_us * 100 <= direct.p95_us * 90
                && self.mean_us * 100 <= direct.mean_us * 102)
    }
}

struct Window {
    last_ns: Option<u64>,
    pressure: usize,
    count: usize,
    us: [u64; INTERVALS],
}

impl Window {
    const fn new() -> Self {
        Self {
            last_ns: None,
            pressure: 0,
            count: 0,
            us: [0; INTERVALS],
        }
    }

    fn record(&mut self, ns: u64, pressure: bool) {
        if self.count == SETTLE + INTERVALS
            || ns == 0
            || self.last_ns.is_some_and(|last| ns <= last)
        {
            return;
        }
        let Some(last) = self.last_ns.replace(ns) else {
            return;
        };
        let us = (ns - last) / 1_000;
        if us < 2_000 || us >= DISCONTINUITY.as_micros() as u64 {
            self.count = 0;
            self.pressure = 0;
            return;
        }
        if self.count >= SETTLE {
            self.us[self.count - SETTLE] = us;
            self.pressure += usize::from(pressure);
        }
        self.count += 1;
    }

    fn score(&mut self) -> Option<Score> {
        if self.count < SETTLE + INTERVALS {
            return None;
        }
        self.us.sort_unstable();
        Some(Score {
            mean_us: self.us.iter().sum::<u64>() / INTERVALS as u64,
            p95_us: self.us[(95 * INTERVALS).div_ceil(100) - 1],
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) extent: (u32, u32),
    pub(crate) hz: u32,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Direct,
    Probe(Score),
    Copy(Score),
}

struct Controller {
    epoch: u64,
    config: Option<Config>,
    last_offer: Option<Instant>,
    phase: Phase,
    window: Window,
    hold: u8,
    offers: usize,
}

impl Controller {
    const fn new() -> Self {
        Self {
            epoch: 0,
            config: None,
            last_offer: None,
            phase: Phase::Direct,
            window: Window::new(),
            hold: 0,
            offers: 0,
        }
    }

    fn reset(&mut self, config: Option<Config>) {
        *self = Self {
            epoch: self.epoch.wrapping_add(1),
            config,
            ..Self::new()
        };
    }

    fn switch(&mut self, phase: Phase, hold: u8, why: &'static str, score: Option<Score>) {
        self.epoch = self.epoch.wrapping_add(1);
        self.phase = phase;
        self.hold = hold;
        self.offers = 0;
        self.window = Window::new();
        #[cfg(target_os = "android")]
        crate::android::log::info(&format!(
            "lunet-scanout: epoch={} phase={phase:?} reason={why} measured={score:?} config={:?}",
            self.epoch, self.config,
        ));
        #[cfg(not(target_os = "android"))]
        let _ = (why, score);
    }

    fn evaluate(&mut self, hz: u32) {
        let Some(score) = self.window.score() else {
            // A missing latch API, failed worker or continuous frame loss must
            // not lock the swapchain into a bandwidth-expensive route.
            if self.offers >= INTERVALS * 3 && !matches!(self.phase, Phase::Direct) {
                self.switch(Phase::Direct, HOLD_WINDOWS, "insufficient_samples", None);
            }
            return;
        };
        let pressure = self.window.pressure;
        self.window = Window::new();
        self.offers = 0;
        let budget = 1_000_000 / u64::from(hz);
        let heavy = score.mean_us > 35_000 || score.p95_us > 55_000;
        match self.phase {
            Phase::Direct => {
                if self.hold > 0 {
                    self.hold -= 1;
                    return;
                }
                let late = score.mean_us * 100 > budget * 105 || score.p95_us * 4 > budget * 5;
                if late && !heavy && pressure >= INTERVALS / 6 {
                    self.switch(Phase::Probe(score), 0, "pool_pressure", Some(score));
                }
            }
            Phase::Probe(direct) => {
                if !heavy && score.improved_on(direct) {
                    self.switch(Phase::Copy(score), HOLD_WINDOWS, "copy_won", Some(score));
                } else {
                    self.switch(Phase::Direct, HOLD_WINDOWS, "keep_direct", Some(score));
                }
            }
            Phase::Copy(best) => {
                self.hold = self.hold.saturating_sub(1);
                let slower = score.mean_us * 100 > best.mean_us * 115
                    || score.p95_us * 100 > best.p95_us * 125;
                if heavy || slower || self.hold == 0 {
                    self.switch(Phase::Direct, 0, "recheck_direct", Some(score));
                }
            }
        }
    }

    fn route(&mut self, config: Config, eligible: bool, pressure: bool, now: Instant) -> Route {
        let (w, h) = config.extent;
        if !eligible
            || w < 64
            || h < 64
            || u64::from(w) * u64::from(h) > MAX_PIXELS
            || config.hz < 30
        {
            if self.config.is_some() {
                self.reset(None);
            }
            return Route::Direct(None);
        }
        if self.config != Some(config)
            || self
                .last_offer
                .is_some_and(|last| now.saturating_duration_since(last) >= DISCONTINUITY)
        {
            self.reset(Some(config));
        }
        self.last_offer = Some(now);
        self.evaluate(config.hz);
        self.offers = self.offers.saturating_add(1);
        let sample = Sample {
            epoch: self.epoch,
            pressure,
        };
        match self.phase {
            Phase::Direct => Route::Direct(Some(sample)),
            Phase::Probe(_) | Phase::Copy(_) => Route::Worker(Work::Copy(sample)),
        }
    }

    fn latch(&mut self, sample: Sample, ns: u64) {
        if sample.epoch == self.epoch {
            self.window.record(ns, sample.pressure);
        }
    }
}

// The socket arbiter permits one owner. Reconfiguration, pause and handover
// invalidate all outstanding samples, including late onComplete callbacks.
static ACTIVE: Mutex<Controller> = Mutex::new(Controller::new());

fn active() -> std::sync::MutexGuard<'static, Controller> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn choose(
    config: Config,
    producer: FrameCopy,
    pressure: bool,
) -> Route {
    let policy = crate::session_effects::generation_policy();
    let interpolate = policy.mode.is_enabled();
    let eligible = !interpolate && !policy.thermal_limited && matches!(producer, FrameCopy::Direct);
    let route = active().route(config, eligible, pressure, Instant::now());
    if interpolate {
        Route::Worker(Work::Interpolate)
    } else {
        route
    }
}

pub(crate) fn reset() {
    active().reset(None);
}

impl Sample {
    pub(crate) fn current(self) -> bool {
        active().epoch == self.epoch
    }

    pub(crate) fn latched(self, ns: u64) {
        active().latch(self, ns);
    }

    pub(crate) fn failed(self, reason: &'static str) -> Option<Self> {
        let mut state = active();
        if self.epoch == state.epoch {
            state.switch(Phase::Direct, HOLD_WINDOWS, reason, None);
            return Some(Self {
                epoch: state.epoch,
                pressure: false,
            });
        }
        None
    }
}

#[cfg(test)]
#[path = "adaptive_scanout_tests.rs"]
mod tests;
