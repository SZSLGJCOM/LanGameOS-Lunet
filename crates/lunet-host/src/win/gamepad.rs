//! Optional compatibility backend for an existing ViGEmBus installation. It creates only
//! session-owned Xbox controllers and never installs, updates or reconfigures a driver.
//! ViGEm is end-of-life; this is not the long-term virtual-input driver architecture.

use crate::gamepad::GamepadState;
use lunet_stream_protocol::GuestGamepadInputEvent;
use lunet_stream_transport::GamepadRumble;
use std::{
    collections::HashMap,
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use vigem_client::{Client, TargetId, XGamepad, Xbox360Wired};

type Target = Xbox360Wired<Arc<Client>>;
const MAX_CONTROLLERS: usize = 4;

#[derive(Debug)]
struct Slot {
    target: Target,
    state: GamepadState,
}

#[derive(Debug)]
pub struct GamepadSession {
    client: Arc<Client>,
    spare: Option<Target>,
    slots: HashMap<String, Slot>,
    rumble_tx: Option<tokio::sync::mpsc::Sender<GamepadRumble>>,
    notification_threads: Vec<JoinHandle<()>>,
}

fn report(state: GamepadState) -> XGamepad {
    XGamepad {
        buttons: state.buttons.into(),
        left_trigger: state.left_trigger,
        right_trigger: state.right_trigger,
        thumb_lx: state.left_x,
        thumb_ly: state.left_y,
        thumb_rx: state.right_x,
        thumb_ry: state.right_y,
    }
}

fn update_ready(
    target: &mut Target,
    report: &XGamepad,
    timeout: Duration,
) -> Result<(), vigem_client::Error> {
    let deadline = Instant::now() + timeout;
    loop {
        match target.update(report) {
            // ViGEm may signal PnP readiness before Windows posts the first USB read.
            // A busy USB read queue likewise returns NO_MORE_ITEMS without applying a
            // report. Retry that known transient only, boundedly, never call it success.
            Err(
                error @ (vigem_client::Error::WinError(259) | vigem_client::Error::TargetNotReady),
            ) => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            result => return result,
        }
    }
}

fn target(client: Arc<Client>) -> Result<Target, String> {
    let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
    target
        .plugin()
        .map_err(|error| format!("Create virtual controller: {error}"))?;
    target
        .wait_ready()
        .map_err(|error| format!("Wait for virtual controller: {error}"))?;
    // ViGEmBus boots with a nonzero USB initialization report but a zero report cache;
    // SubmitReportImpl suppresses an identical first all-zero update. A one-unit axis
    // transition (inside the XInput deadzone) then zero forces the real neutral report.
    // See upstream sys/XusbPdo.cpp: PdoInitContext and SubmitReportImpl.
    update_ready(
        &mut target,
        &XGamepad {
            thumb_lx: 1,
            ..XGamepad::default()
        },
        Duration::from_secs(2),
    )
    .map_err(|error| format!("Initialize controller report cache: {error}"))?;
    update_ready(&mut target, &XGamepad::default(), Duration::from_secs(2))
        .map_err(|error| format!("Initialize virtual controller: {error}"))?;
    Ok(target)
}

/// Probes ViGEmBus once at startup, telling a missing driver apart from other failures.
pub fn available() -> crate::host_status::GamepadProbe {
    use crate::host_status::GamepadProbe;
    match Client::connect() {
        Ok(_) => GamepadProbe::Available,
        Err(error @ vigem_client::Error::BusNotFound) => {
            GamepadProbe::DriverMissing(format!("ViGEmBus is not installed: {error}"))
        }
        Err(error) => GamepadProbe::Failed(format!("ViGEmBus is unavailable: {error}")),
    }
}

impl GamepadSession {
    /// Called on a blocking worker before granting input, so device creation does not stall
    /// media/control work. The first receiver controller reuses the verified neutral slot.
    pub fn open() -> Result<Self, String> {
        Self::open_with_rumble(None)
    }

    pub fn open_with_rumble(
        rumble_tx: Option<tokio::sync::mpsc::Sender<GamepadRumble>>,
    ) -> Result<Self, String> {
        let client =
            Arc::new(Client::connect().map_err(|error| format!("Connect to ViGEmBus: {error}"))?);
        let spare = Some(target(client.clone())?);
        Ok(Self {
            client,
            spare,
            slots: HashMap::new(),
            rumble_tx,
            notification_threads: Vec::new(),
        })
    }

    pub fn apply(&mut self, event: &GuestGamepadInputEvent) -> Result<usize, String> {
        crate::gamepad::validate(event).map_err(|error| format!("{error:?}"))?;
        let id = event.controller_id();
        if !self.slots.contains_key(id) {
            if self.slots.len() >= MAX_CONTROLLERS {
                return Err("All four remote controller slots are in use".to_owned());
            }
            let slot_index = self.slots.len() as u8;
            let mut target = match self.spare.take() {
                Some(target) => target,
                None => target(self.client.clone())?,
            };
            if let Some(tx) = &self.rumble_tx
                && let Ok(notification) = target.request_notification()
            {
                let tx = tx.clone();
                let mut last: Option<(u8, u8)> = None;
                let handle = notification.spawn_thread(move |_, notif| {
                    let motors = (notif.large_motor, notif.small_motor);
                    if last != Some(motors) {
                        last = Some(motors);
                        let _ = tx.try_send(GamepadRumble {
                            slot: slot_index,
                            large_motor: motors.0,
                            small_motor: motors.1,
                        });
                    }
                });
                self.notification_threads.push(handle);
            }
            self.slots.insert(
                id.to_owned(),
                Slot {
                    target,
                    state: GamepadState::default(),
                },
            );
        }
        let slot = self.slots.get_mut(id).expect("inserted controller slot");
        let mut next = slot.state;
        next.apply(event).map_err(|error| format!("{error:?}"))?;
        update_ready(&mut slot.target, &report(next), Duration::from_millis(20))
            .map_err(|error| format!("Update virtual controller: {error}"))?;
        slot.state = next;
        Ok(1)
    }

    /// Neutralize before unplugging, and still unplug every slot when one neutral write fails.
    pub fn release_all(&mut self) -> Result<usize, String> {
        let mut targets: Vec<Target> = self.slots.drain().map(|(_, slot)| slot.target).collect();
        targets.extend(self.spare.take());
        let count = targets.len();
        let mut errors = Vec::new();
        for mut target in targets {
            if let Err(error) =
                update_ready(&mut target, &XGamepad::default(), Duration::from_millis(20))
            {
                errors.push(format!("Neutralize controller: {error}"));
            }
            if let Err(error) = target.unplug() {
                errors.push(format!("Remove controller: {error}"));
            }
            drop(target);
        }
        for handle in self.notification_threads.drain(..) {
            let _ = handle.join();
        }
        if errors.is_empty() {
            Ok(count)
        } else {
            Err(errors.join("; "))
        }
    }
}

impl Drop for GamepadSession {
    fn drop(&mut self) {
        if let Err(error) = self.release_all() {
            eprintln!("lunet-host: {error}");
        }
    }
}

/// Real hardware gate, deliberately neutral: register a controller, read it via XInput,
/// then remove it. It never sends a key press or moves a user's physical controller.
pub fn probe_neutral() -> Result<serde_json::Value, String> {
    use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    let connected = || -> u8 {
        (0..4).fold(0, |mask, index| {
            let mut state = XINPUT_STATE::default();
            mask | if unsafe { XInputGetState(index, &mut state) } == 0 {
                1 << index
            } else {
                0
            }
        })
    };
    let before = connected();
    if before == 15 {
        return Err("All four XInput slots are already occupied".to_owned());
    }
    let mut session = GamepadSession::open()?;
    let reported_index = session
        .spare
        .as_mut()
        .expect("neutral target")
        .get_user_index()
        .map_err(|error| error.to_string())?;
    // ViGEm's get_user_index can incorrectly return zero (upstream ViGEmClient issue #31).
    // For this isolated probe, require an absent -> neutral -> absent XInput transition,
    // never read or modify an already-connected user's controller as proof of success.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let index = loop {
        let added = connected() & !before;
        if added.count_ones() == 1 {
            break added.trailing_zeros();
        }
        if added.count_ones() > 1 {
            return Err("More than one XInput device appeared during the probe".to_owned());
        }
        if std::time::Instant::now() >= deadline {
            return Err("Virtual controller did not appear in a free XInput slot".to_owned());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    loop {
        let mut state = XINPUT_STATE::default();
        let status = unsafe { XInputGetState(index, &mut state) };
        let pad = state.Gamepad;
        let neutral = status == 0
            && pad.wButtons.0 == 0
            && pad.bLeftTrigger == 0
            && pad.bRightTrigger == 0
            && pad.sThumbLX == 0
            && pad.sThumbLY == 0
            && pad.sThumbRX == 0
            && pad.sThumbRY == 0;
        if neutral {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "Controller index {index} did not become neutral: XInput status {status}, buttons {}, triggers ({}, {}), sticks ({}, {}, {}, {})",
                pad.wButtons.0,
                pad.bLeftTrigger,
                pad.bRightTrigger,
                pad.sThumbLX,
                pad.sThumbLY,
                pad.sThumbRX,
                pad.sThumbRY
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let removed = session.release_all()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while connected() & (1 << index) != 0 {
        if std::time::Instant::now() >= deadline {
            return Err("Removed controller remained visible to XInput".to_owned());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(
        serde_json::json!({"backend":"ViGEmBus (compatibility)","xinputIndex":index,"driverReportedIndex":reported_index,"neutralStateVerified":true,"removedControllers":removed,"removalVerified":true}),
    )
}
