//! Application state shared by the views. Nothing here draws anything.

use std::collections::VecDeque;

use gpui::{Context, Entity, SharedString};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;

use crate::core::device::{Access, Action, Battery, Device, Event, Mode, Poller, Snapshot};
use crate::core::restore::{Job, SavedBlob, Stage};

/// A restore stage that is running.
pub struct Restoring {
    pub title: &'static str,
    pub stage: String,
    pub fraction: Option<f32>,
    /// Stopping now could leave the device half written.
    pub critical: bool,
    stop: watch::Sender<bool>,
}

/// Connected devices and the one the tools act on.
#[derive(Default)]
pub struct Devices {
    snapshot: Snapshot,
    /// The device last chosen. It stays chosen while it restarts into another mode.
    chosen: Option<(String, Option<u64>)>,
    running: Option<Action>,
    /// How the last command ended.
    outcome: Option<Result<SharedString, SharedString>>,
    restoring: Option<Restoring>,
    restore_outcome: Option<Result<SharedString, SharedString>>,
    /// Missing in demo mode.
    poller: Option<Poller>,
}

impl Devices {
    /// Show what the poller reports, and copy the output of its commands to the log.
    pub fn live(
        poller: Poller,
        mut events: UnboundedReceiver<Event>,
        log: Entity<Log>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                let updated = this.update(cx, |devices, cx| {
                    log.update(cx, |log, cx| {
                        devices.apply(event, log);
                        cx.notify();
                    });
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            poller: Some(poller),
            ..Self::default()
        }
    }

    /// Made-up devices for trying the interface without hardware.
    pub fn demo() -> Self {
        let device = |name: &str, product: &str, model: &str, ecid: u64, mode| Device {
            name: (mode == Mode::Normal).then(|| name.to_string()),
            product_type: Some(product.into()),
            hardware_model: Some(model.into()),
            ecid: Some(ecid),
            serial: Some("DEMO00000000".into()),
            ..Device::new(name, mode)
        };
        let devices = vec![
            Device {
                udid: Some("0".repeat(40)),
                ios_version: Some("17.7".into()),
                build: Some("21H16".into()),
                activation: Some("Activated".into()),
                battery: Some(Battery {
                    level: Some(81),
                    charging: Some(true),
                    health: Some(88),
                    cycles: Some(321),
                }),
                ..device(
                    "Demo iPad",
                    "iPad7,3",
                    "J207AP",
                    0x1A2B3C4D5E6F,
                    Mode::Normal,
                )
            },
            Device {
                pwned: Some("checkm8".into()),
                ..device("Demo iPhone", "iPhone9,1", "D10AP", 0xABCDEF, Mode::Dfu)
            },
            device(
                "Demo iPad mini",
                "iPad2,7",
                "P107AP",
                0x123456,
                Mode::Recovery,
            ),
            Device {
                access: Access::TrustPending,
                ..device(
                    "Demo iPhone 5s",
                    "iPhone6,1",
                    "N51AP",
                    0x654321,
                    Mode::Normal,
                )
            },
        ];
        let mut this = Self::default();
        this.update(Snapshot {
            devices,
            problem: None,
        });
        this
    }

    pub fn list(&self) -> &[Device] {
        &self.snapshot.devices
    }

    pub fn problem(&self) -> Option<&str> {
        self.snapshot.problem.as_deref()
    }

    pub fn running(&self) -> Option<Action> {
        self.running
    }

    pub fn outcome(&self) -> Option<&Result<SharedString, SharedString>> {
        self.outcome.as_ref()
    }

    /// The chosen device, or the first one while that is not attached.
    pub fn selected_index(&self) -> usize {
        let Some((key, ecid)) = &self.chosen else {
            return 0;
        };
        let list = self.list();
        list.iter()
            .position(|device| device.key == *key)
            .or_else(|| {
                list.iter()
                    .position(|device| ecid.is_some() && device.ecid == *ecid)
            })
            .unwrap_or(0)
    }

    pub fn selected(&self) -> Option<&Device> {
        self.list().get(self.selected_index())
    }

    pub fn select(&mut self, index: usize) {
        if let Some(device) = self.list().get(index) {
            let chosen = (device.key.clone(), device.ecid);
            if self.chosen.as_ref().is_none_or(|(key, _)| *key != chosen.0) {
                self.outcome = None;
            }
            self.chosen = Some(chosen);
        }
    }

    pub fn refresh(&self) {
        if let Some(poller) = &self.poller {
            poller.refresh();
        }
    }

    pub fn can_run(&self, action: Action, device: &Device) -> bool {
        self.running.is_none() && self.restoring.is_none() && action.allowed(device)
    }

    pub fn restoring(&self) -> Option<&Restoring> {
        self.restoring.as_ref()
    }

    pub fn restore_outcome(&self) -> Option<&Result<SharedString, SharedString>> {
        self.restore_outcome.as_ref()
    }

    /// Whether quitting now could leave the device half written.
    pub fn restore_critical(&self) -> bool {
        self.restoring.as_ref().is_some_and(|r| r.critical)
    }

    pub fn start_restore(&mut self, stage: Stage) {
        if self.running.is_some() || self.restoring.is_some() {
            self.restore_outcome = Some(Err("Wait for the current command to finish".into()));
            return;
        }
        let Some(poller) = &self.poller else {
            self.restore_outcome = Some(Ok("Demo device: nothing was started".into()));
            return;
        };
        let (stop, receiver) = watch::channel(false);
        self.restoring = Some(Restoring {
            title: stage.title,
            stage: "Starting".into(),
            fraction: None,
            critical: false,
            stop,
        });
        self.restore_outcome = None;
        poller.restore(Job {
            stage,
            stop: receiver,
        });
    }

    #[cfg(test)]
    pub fn fake_critical_restore(&mut self) {
        let (stop, _) = watch::channel(false);
        self.restoring = Some(Restoring {
            title: "Restore",
            stage: "Restoring filesystem".into(),
            fraction: Some(0.5),
            critical: true,
            stop,
        });
    }

    /// Stop the restore, unless it has started writing to the device.
    pub fn stop_restore(&mut self) {
        if let Some(restoring) = &self.restoring
            && !restoring.critical
        {
            let _ = restoring.stop.send(true);
            restoring_stage(&mut self.restoring, "Stopping…");
        }
    }

    /// Run a command on the device with this key, if it is still attached and ready.
    pub fn run(&mut self, action: Action, key: &str) {
        let index = self.list().iter().position(|device| device.key == key);
        let Some(index) = index.filter(|&ix| self.can_run(action, &self.list()[ix])) else {
            let text = format!("{} was not sent: the device is not ready", action.label());
            self.outcome = Some(Err(text.into()));
            return;
        };
        self.select(index);
        match &self.poller {
            Some(poller) => {
                poller.run(action, self.list()[index].clone());
                self.running = Some(action);
                self.outcome = None;
            }
            None => self.outcome = Some(Ok("Demo device: no command was sent".into())),
        }
    }

    fn apply(&mut self, event: Event, log: &mut Log) {
        match event {
            Event::Devices(snapshot) => {
                if let Some(problem) = &snapshot.problem
                    && self.snapshot.problem.as_ref() != Some(problem)
                {
                    for line in problem.lines() {
                        log.push("devices", line.to_string());
                    }
                }
                self.update(snapshot);
            }
            Event::Log { source, text } => log.push(source, text),
            Event::RestoreStage {
                text,
                fraction,
                critical,
            } => {
                if let Some(restoring) = &mut self.restoring {
                    restoring.stage = text;
                    restoring.fraction = fraction.or(restoring.fraction);
                    restoring.critical = critical;
                }
            }
            Event::RestoreFinished(result) => {
                let title = self.restoring.take().map_or("Restore", |r| r.title);
                self.restore_outcome = Some(match result {
                    Ok(()) => Ok(format!("{title}: finished").into()),
                    Err(error) => {
                        let text = SharedString::from(format!("{title} failed: {error}"));
                        log.push("restore", text.clone());
                        Err(text)
                    }
                });
            }
            Event::Finished(action, result) => {
                self.running = None;
                let label = action.label();
                self.outcome = Some(match result {
                    Ok(()) => Ok(format!(
                        "{label}: command sent. The device can take a minute to respond."
                    )
                    .into()),
                    Err(error) => {
                        let text = SharedString::from(format!("{label} failed: {error}"));
                        log.push("devices", text.clone());
                        Err(text)
                    }
                });
            }
        }
    }

    fn update(&mut self, snapshot: Snapshot) {
        self.snapshot = snapshot;
        // Once the device has gone, the command it was sent has worked.
        let attached = |key: &String| self.snapshot.devices.iter().any(|d| d.key == *key);
        if matches!(self.outcome, Some(Ok(_)))
            && !self.chosen.as_ref().is_some_and(|(key, _)| attached(key))
        {
            self.outcome = None;
        }
        // Follow the chosen device into its new mode, and learn its ECID once it is read.
        let index = self.selected_index();
        let Some(device) = self.snapshot.devices.get(index) else {
            return;
        };
        let follow = match &self.chosen {
            None => true,
            Some((key, ecid)) => {
                (device.key == *key && device.ecid.is_some())
                    || (ecid.is_some() && device.ecid == *ecid)
            }
        };
        if follow {
            self.chosen = Some((device.key.clone(), device.ecid));
        }
    }
}

fn restoring_stage(restoring: &mut Option<Restoring>, text: &str) {
    if let Some(restoring) = restoring {
        restoring.stage = text.into();
    }
}

/// The saved SHSH blobs, shared by the Blobs and Restore views.
pub struct Vault {
    dir: std::path::PathBuf,
    pub blobs: Vec<SavedBlob>,
}

impl Vault {
    pub fn new(dir: std::path::PathBuf) -> Self {
        Self {
            blobs: crate::core::restore::list(&dir),
            dir,
        }
    }

    /// Copy a blob into the vault and refresh the list.
    pub fn import(&mut self, file: &std::path::Path) -> Result<SavedBlob, String> {
        let saved = crate::core::restore::import(&self.dir, file)?;
        self.blobs = crate::core::restore::list(&self.dir);
        Ok(saved)
    }

    pub fn for_device(&self, ecid: Option<u64>) -> impl Iterator<Item = &SavedBlob> {
        self.blobs.iter().filter(move |b| Some(b.ecid) == ecid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub source: SharedString,
    pub text: SharedString,
}

/// Output of the command-line tools, limited to the most recent lines.
#[derive(Default)]
pub struct Log {
    lines: VecDeque<LogLine>,
}

impl Log {
    pub const CAPACITY: usize = 5000;

    pub fn push(&mut self, source: impl Into<SharedString>, text: impl Into<SharedString>) {
        if self.lines.len() == Self::CAPACITY {
            self.lines.pop_front();
        }
        self.lines.push_back(LogLine {
            source: source.into(),
            text: text.into(),
        });
    }

    /// The whole log as text, for copying.
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| format!("{}  {}", line.source, line.text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn get(&self, index: usize) -> Option<&LogLine> {
        self.lines.get(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_keeps_the_newest_lines() {
        let mut log = Log::default();
        for i in 0..Log::CAPACITY + 3 {
            log.push("test", i.to_string());
        }
        assert_eq!(log.len(), Log::CAPACITY);
        assert_eq!(log.get(0).unwrap().text, "3");
    }

    #[test]
    fn selecting_a_missing_device_changes_nothing() {
        let mut devices = Devices::demo();
        devices.select(1);
        devices.select(99);
        assert_eq!(devices.selected_index(), 1);
        assert!(Devices::default().selected().is_none());
    }

    fn device(key: &str, ecid: Option<u64>, mode: Mode) -> Device {
        Device {
            ecid,
            ..Device::new(key, mode)
        }
    }

    fn show(devices: &mut Devices, list: Vec<Device>) {
        let snapshot = Snapshot {
            devices: list,
            problem: None,
        };
        devices.apply(Event::Devices(snapshot), &mut Log::default());
    }

    #[test]
    fn selection_follows_a_device_through_a_restart() {
        let other = || device("other", Some(1), Mode::Normal);
        let mut devices = Devices::default();
        show(
            &mut devices,
            vec![other(), device("udid", None, Mode::Normal)],
        );
        devices.select(1);
        // Its ECID is only known once it has been read.
        show(
            &mut devices,
            vec![other(), device("udid", Some(2), Mode::Normal)],
        );
        show(&mut devices, vec![other()]);
        assert_eq!(devices.selected().unwrap().key, "other");
        show(
            &mut devices,
            vec![other(), device("Recovery:2", Some(2), Mode::Recovery)],
        );
        assert_eq!(devices.selected().unwrap().key, "Recovery:2");
    }

    #[test]
    fn commands_need_a_ready_device() {
        let mut devices = Devices::demo();
        devices.run(Action::Reboot, "Demo iPad mini"); // in recovery mode
        assert!(devices.outcome().unwrap().is_err());
        devices.run(Action::Reboot, "unplugged");
        assert!(devices.outcome().unwrap().is_err());
        devices.run(Action::Reboot, "Demo iPad");
        assert!(devices.outcome().unwrap().is_ok());
    }

    #[test]
    fn results_and_problems_reach_the_log() {
        let (mut devices, mut log) = (Devices::default(), Log::default());
        let snapshot = Snapshot {
            devices: Vec::new(),
            problem: Some("no usbmuxd".into()),
        };
        devices.apply(Event::Devices(snapshot.clone()), &mut log);
        devices.apply(Event::Devices(snapshot), &mut log);
        assert_eq!((log.len(), devices.problem()), (1, Some("no usbmuxd")));
        devices.apply(
            Event::Finished(Action::Reboot, Err("nope".into())),
            &mut log,
        );
        assert_eq!(log.get(1).unwrap().text, "Reboot failed: nope");
        assert!(devices.outcome().unwrap().is_err());
    }
}
