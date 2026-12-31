//! Watches for attached devices and runs commands on them.
//!
//! One task does both, so polling never talks to a device while a command does.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep};

use super::parse::{access_from_error, battery, device_from_lockdown, dictionary};
use super::usb::{SYSFS_USB, UsbScan, scan_irecovery, scan_sysfs};
use super::{Access, Action, Battery, Device, Mode};
use crate::core::process::{Error, Output, Tools};
use crate::core::restore::{Job, Report};

const INTERVAL: Duration = Duration::from_secs(2);
const QUERY_LIMIT: Duration = Duration::from_secs(10);
/// `irecovery -q` opens the device, so it runs less often than the other checks.
const IRECOVERY_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub devices: Vec<Device>,
    /// Why some devices may be missing.
    pub problem: Option<String>,
}

#[derive(Debug)]
pub enum Event {
    Devices(Snapshot),
    Log {
        source: &'static str,
        text: String,
    },
    Finished(Action, Result<(), String>),
    RestoreStage {
        text: String,
        fraction: Option<f32>,
        critical: bool,
    },
    RestoreFinished(Result<(), String>),
}

enum Request {
    Refresh,
    Run(Action, Box<Device>),
    Restore(Box<Job>),
}

/// Controls the polling task. The task ends when this is dropped.
pub struct Poller {
    requests: UnboundedSender<Request>,
}

impl Poller {
    pub fn start(runtime: &Handle, tools: Tools) -> (Self, UnboundedReceiver<Event>) {
        let sysfs = cfg!(target_os = "linux").then(|| PathBuf::from(SYSFS_USB));
        Self::start_with(runtime, Task::new(tools, sysfs, INTERVAL))
    }

    fn start_with(
        runtime: &Handle,
        (task, events): (Task, UnboundedReceiver<Event>),
    ) -> (Self, UnboundedReceiver<Event>) {
        let (requests, receiver) = unbounded_channel();
        runtime.spawn(task.run(receiver));
        (Self { requests }, events)
    }

    /// Read every device again, including ones that denied trust.
    pub fn refresh(&self) {
        let _ = self.requests.send(Request::Refresh);
    }

    /// Run a command. Its result arrives as [`Event::Finished`].
    pub fn run(&self, action: Action, device: Device) {
        let _ = self.requests.send(Request::Run(action, Box::new(device)));
    }

    /// Run a restore stage while polling waits. It ends with [`Event::RestoreFinished`].
    pub fn restore(&self, job: Job) {
        let _ = self.requests.send(Request::Restore(Box::new(job)));
    }
}

struct Task {
    tools: Tools,
    /// Where to look for USB devices, or `None` to ask irecovery.
    sysfs: Option<PathBuf>,
    interval: Duration,
    events: UnboundedSender<Event>,
    snapshot: Snapshot,
    /// When to read each device in normal mode again. `None` means only on request.
    read_due: HashMap<String, Option<Instant>>,
    irecovery_scan: Option<(Instant, UsbScan)>,
}

impl Task {
    fn new(
        tools: Tools,
        sysfs: Option<PathBuf>,
        interval: Duration,
    ) -> (Self, UnboundedReceiver<Event>) {
        let (events, receiver) = unbounded_channel();
        let task = Self {
            tools,
            sysfs,
            interval,
            events,
            snapshot: Snapshot::default(),
            read_due: HashMap::new(),
            irecovery_scan: None,
        };
        (task, receiver)
    }

    async fn run(mut self, mut requests: UnboundedReceiver<Request>) {
        loop {
            let interval = self.interval;
            // A request drops the cycle, which kills any query still running.
            let request = tokio::select! {
                request = requests.recv() => request,
                _ = async { self.cycle().await; sleep(interval).await } => continue,
            };
            let Some(request) = request else { return };
            if let Request::Restore(job) = request {
                let events = self.events.clone();
                let result = job
                    .run(&self.tools, &mut |report| {
                        let _ = events.send(match report {
                            Report::Log(source, text) => Event::Log { source, text },
                            Report::Stage {
                                text,
                                fraction,
                                critical,
                            } => Event::RestoreStage {
                                text,
                                fraction,
                                critical,
                            },
                        });
                    })
                    .await;
                let _ = self.events.send(Event::RestoreFinished(result));
            } else if let Request::Run(action, device) = request {
                let result = action
                    .run(&self.tools, &device, |source, text| {
                        let text = text.to_string();
                        let _ = self.events.send(Event::Log { source, text });
                    })
                    .await;
                let _ = self.events.send(Event::Finished(action, result));
            }
            self.read_due.clear();
            self.irecovery_scan = None;
        }
    }

    async fn cycle(&mut self) {
        let mut problems = Vec::new();
        let usb = match self.scan_usb().await {
            Ok(scan) => scan,
            Err(error) => {
                problems.push(error.to_string());
                UsbScan::default()
            }
        };
        let udids = self.list_udids(&usb, &mut problems).await;

        let known = |key: &String| {
            self.snapshot
                .devices
                .iter()
                .find(|d| d.key == *key)
                .cloned()
        };
        let mut devices: Vec<Device> = udids
            .iter()
            .map(|udid| {
                known(udid).unwrap_or_else(|| Device {
                    access: Access::Loading,
                    udid: Some(udid.clone()),
                    ..Device::new(udid, Mode::Normal)
                })
            })
            .collect();
        devices.extend(usb.devices);
        self.read_due.retain(|udid, _| udids.contains(udid));

        let problem = (!problems.is_empty()).then(|| problems.join("\n"));
        // Show new devices at once; reading them takes seconds.
        self.publish(&devices, &problem);
        for (ix, udid) in udids.iter().enumerate() {
            let due = match self.read_due.get(udid) {
                None => true,
                Some(due) => due.is_some_and(|due| Instant::now() >= due),
            };
            if due {
                devices[ix] = self.read_device(udid).await;
                let next = reread_after(&devices[ix].access).map(|wait| Instant::now() + wait);
                self.read_due.insert(udid.clone(), next);
                self.publish(&devices, &problem);
            }
        }
    }

    fn publish(&mut self, devices: &[Device], problem: &Option<String>) {
        if self.snapshot.devices != devices || self.snapshot.problem != *problem {
            self.snapshot = Snapshot {
                devices: devices.to_vec(),
                problem: problem.clone(),
            };
            let _ = self.events.send(Event::Devices(self.snapshot.clone()));
        }
    }

    async fn scan_usb(&mut self) -> Result<UsbScan, Error> {
        if let Some(root) = &self.sysfs {
            return Ok(scan_sysfs(root));
        }
        if let Some((time, scan)) = &self.irecovery_scan
            && time.elapsed() < IRECOVERY_INTERVAL
        {
            return Ok(scan.clone());
        }
        let scan = scan_irecovery(&self.tools).await?;
        self.irecovery_scan = Some((Instant::now(), scan.clone()));
        Ok(scan)
    }

    async fn query(&self, tool: &'static str, args: &[&str]) -> Result<Output, Error> {
        self.tools.run(tool, args, QUERY_LIMIT).await
    }

    async fn list_udids(&self, usb: &UsbScan, problems: &mut Vec<String>) -> Vec<String> {
        let output = match self.query("idevice_id", &["-l"]).await {
            Ok(output) => output,
            Err(error) => {
                problems.push(error.to_string());
                return Vec::new();
            }
        };
        if output.ok() {
            let mut udids: Vec<String> = Vec::new();
            for line in &output.stdout {
                let udid = line.trim();
                if !udid.is_empty() && !udids.iter().any(|known| known == udid) {
                    udids.push(udid.to_string());
                }
            }
            return udids;
        }
        // On Linux, usbmuxd normally runs only while a device is attached, so a failure
        // matters only if there is a device it should have listed.
        if usb.normal_present || self.sysfs.is_none() {
            problems.push(
                "Cannot reach usbmuxd, so devices in normal mode are not shown. \
                 Check that the usbmuxd service is running."
                    .into(),
            );
        }
        Vec::new()
    }

    async fn read_device(&self, udid: &str) -> Device {
        let failed = |error: Error| Device {
            access: Access::Error(error.to_string()),
            udid: Some(udid.to_string()),
            ..Device::new(udid, Mode::Normal)
        };
        let output = match self.query("ideviceinfo", &["-u", udid, "-x"]).await {
            Ok(output) => output,
            Err(error) => return failed(error),
        };
        if output.ok()
            && let Some(values) = dictionary(&output.stdout)
        {
            return Device {
                battery: self.read_battery(udid).await,
                ..device_from_lockdown(udid, &values)
            };
        }

        // ideviceinfo reports some errors on stdout.
        let message = output.stderr.first().or(output.stdout.first());
        let access = match message {
            _ if output.timed_out() => Access::Error(output.failure()),
            Some(message) => access_from_error(message),
            None => Access::Error("ideviceinfo returned nothing".into()),
        };
        // An unpaired connection still reveals the basics and never prompts.
        let basics = match self.query("ideviceinfo", &["-u", udid, "-s", "-x"]).await {
            Ok(output) if output.ok() => dictionary(&output.stdout),
            _ => None,
        };
        Device {
            access,
            ..device_from_lockdown(udid, &basics.unwrap_or_default())
        }
    }

    async fn read_battery(&self, udid: &str) -> Option<Battery> {
        let read = async |tool, args: &[&str]| match self.query(tool, args).await {
            Ok(output) if output.ok() => dictionary(&output.stdout),
            _ => None,
        };
        let domain = ["-u", udid, "-q", "com.apple.mobile.battery", "-x"];
        let level = read("ideviceinfo", &domain).await.unwrap_or_default();
        let mut registry = None;
        for entry in ["AppleSmartBattery", "AppleARMPMUCharger"] {
            // Newer devices have the first, older ones the second.
            if registry.is_none() {
                registry = read("idevicediagnostics", &["-u", udid, "ioregentry", entry]).await;
            }
        }
        battery(&level, &registry.unwrap_or_default())
    }
}

/// How long to wait before reading a device again. A device that denied trust is left
/// alone, because every attempt would show the Trust prompt again.
fn reread_after(access: &Access) -> Option<Duration> {
    match access {
        Access::Ready => Some(Duration::from_secs(60)),
        Access::Locked | Access::TrustPending => Some(Duration::from_secs(3)),
        Access::Error(_) | Access::Loading => Some(Duration::from_secs(10)),
        Access::TrustDenied => None,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use tokio::time::timeout;

    use super::*;
    use crate::core::device::fakes::{ECID, FakeTools, RECOVERY, UDID, add_usb};

    struct Setup {
        fake: FakeTools,
        usb: tempfile::TempDir,
        poller: Poller,
        events: UnboundedReceiver<Event>,
        latest: Snapshot,
        log: Vec<String>,
        restored: Option<Result<(), String>>,
    }

    impl Setup {
        fn new() -> Self {
            Self::with(FakeTools::new())
        }

        fn with(fake: FakeTools) -> Self {
            let usb = tempfile::tempdir().unwrap();
            let task = Task::new(
                fake.tools(),
                Some(usb.path().to_owned()),
                Duration::from_millis(20),
            );
            let (poller, events) = Poller::start_with(&Handle::current(), task);
            Self {
                fake,
                usb,
                poller,
                events,
                latest: Snapshot::default(),
                log: Vec::new(),
                restored: None,
            }
        }

        async fn next(&mut self) -> Option<(Action, Result<(), String>)> {
            let event = timeout(Duration::from_secs(8), self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out at {:?}", self.latest));
            match event.unwrap() {
                Event::Devices(snapshot) => self.latest = snapshot,
                Event::Log { text, .. } => self.log.push(text),
                Event::Finished(action, result) => return Some((action, result)),
                Event::RestoreStage { .. } => {}
                Event::RestoreFinished(result) => self.restored = Some(result),
            }
            None
        }

        async fn until(&mut self, condition: impl Fn(&Snapshot) -> bool) -> &Snapshot {
            while !condition(&self.latest) {
                self.next().await;
            }
            &self.latest
        }

        async fn ready(&mut self) -> Device {
            self.until(|s| s.devices.first().is_some_and(|d| d.access == Access::Ready))
                .await
                .devices[0]
                .clone()
        }

        async fn finish(&mut self, action: Action, device: &Device) -> Result<(), String> {
            self.poller.run(action, device.clone());
            loop {
                if let Some((finished, result)) = self.next().await {
                    assert_eq!(finished, action);
                    return result;
                }
            }
        }
    }

    #[tokio::test]
    async fn reads_a_paired_device_and_notices_unplugging() {
        let mut setup = Setup::new();
        let device = setup.ready().await;
        assert_eq!(device.name.as_deref(), Some("Test <b>iPad</b>"));
        assert_eq!(device.ecid, Some(ECID));
        assert_eq!(device.build.as_deref(), Some("21H16"));
        let battery = device.battery.unwrap();
        assert_eq!((battery.level, battery.health), (Some(81), Some(88)));
        // Not read again on every cycle.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(setup.fake.calls("ideviceinfo").len(), 2);

        setup.fake.write("idevice_id", "");
        setup.until(|s| s.devices.is_empty()).await;
    }

    #[tokio::test]
    async fn trust_is_requested_once_until_a_refresh() {
        let fake = FakeTools::new();
        fake.fail_pairing("User denied pairing (-18)");
        let mut setup = Setup::with(fake);
        let denied = |s: &Snapshot| {
            s.devices
                .first()
                .is_some_and(|d| d.access == Access::TrustDenied)
        };
        let device = &setup.until(denied).await.devices[0];
        assert_eq!(device.product_type.as_deref(), Some("iPad7,3"));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(setup.fake.calls("ideviceinfo").len(), 2); // paired, then basic

        setup.fake.pair();
        setup.poller.refresh();
        setup.ready().await;
    }

    #[tokio::test]
    async fn problems_are_reported_only_when_they_matter() {
        let fake = FakeTools::new();
        fake.write(
            "idevice_id",
            "echo 'ERROR: Unable to retrieve device list!' >&2; exit 255",
        );
        let mut setup = Setup::with(fake);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(setup.events.try_recv().is_err()); // nothing attached, nothing to say
        add_usb(setup.usb.path(), "1-1", "12ab", "x");
        let problem = setup.until(|s| s.problem.is_some()).await.problem.clone();
        assert!(problem.unwrap().contains("usbmuxd"));

        std::fs::remove_file(setup.fake.path().join("idevice_id")).unwrap();
        setup
            .until(|s| {
                s.problem
                    .as_ref()
                    .is_some_and(|p| p.contains("was not found"))
            })
            .await;
    }

    #[tokio::test]
    async fn commands_reach_the_right_device() {
        let mut setup = Setup::new();
        let device = setup.ready().await;
        assert_eq!(setup.finish(Action::EnterRecovery, &device).await, Ok(()));
        assert_eq!(
            setup.fake.calls("ideviceenterrecovery"),
            [format!("ideviceenterrecovery {UDID}")]
        );
        assert_eq!(setup.log[0], "$ ideviceenterrecovery <udid>");
        assert!(setup.log[1].contains("successfully"));

        assert_eq!(setup.finish(Action::Reboot, &device).await, Ok(()));
        assert_eq!(setup.finish(Action::ShutDown, &device).await, Ok(()));
        let calls = setup.fake.calls("idevicediagnostics");
        assert!(calls.contains(&format!("idevicediagnostics -u {UDID} restart")));
        assert!(calls.contains(&format!("idevicediagnostics -u {UDID} shutdown")));

        setup.fake.write("idevice_id", "");
        add_usb(setup.usb.path(), "1-1", "1281", RECOVERY);
        let recovery = |s: &Snapshot| s.devices.first().is_some_and(|d| d.mode == Mode::Recovery);
        let device = setup.until(recovery).await.devices[0].clone();
        assert_eq!(setup.finish(Action::ExitRecovery, &device).await, Ok(()));
        assert_eq!(
            setup.fake.calls("irecovery"),
            ["irecovery -i 0x1A2B3C4D5E6F -n"]
        );
        // Commands for the wrong mode never start a tool.
        assert!(setup.finish(Action::Reboot, &device).await.is_err());
    }

    #[tokio::test]
    async fn refusal_is_noticed_despite_exit_code_0() {
        let mut setup = Setup::new();
        let device = setup.ready().await;
        setup.fake.write(
            "ideviceenterrecovery",
            "echo 'Failed to enter recovery mode.'; echo 'Device is successfully switching...'",
        );
        let result = setup.finish(Action::EnterRecovery, &device).await;
        assert!(result.unwrap_err().contains("refused"));
        setup
            .fake
            .write("idevicediagnostics", "echo 'ERROR: nope' >&2; exit 1");
        let result = setup.finish(Action::Reboot, &device).await;
        assert_eq!(result, Err("ERROR: nope".into()));
    }

    #[tokio::test]
    async fn restores_run_while_polling_waits() {
        let mut setup = Setup::new();
        let device = setup.ready().await;
        setup.fake.write("idevicerestore", "sleep 0.5; echo DONE");
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("fw.ipsw");
        crate::core::restore::write_test_ipsw(&ipsw, "iPad7,3", "17.7");
        let info = crate::core::restore::read_ipsw(&ipsw).unwrap();
        let advice = crate::core::restore::RestoreAdvisor::analyze("iPad7,3", None, None, None);
        let stage = crate::core::restore::prepare(&crate::core::restore::Request {
            method: &advice.methods[0],
            device: &device,
            attached: 1,
            ipsw: &ipsw,
            info: &info,
            blob: None,
            erase: true,
            generation: None,
        })
        .unwrap()
        .remove(0);
        let (_stop, stop) = tokio::sync::watch::channel(false);
        setup
            .poller
            .restore(crate::core::restore::Job { stage, stop });
        let before = setup.fake.calls("idevice_id").len();
        while setup.restored.is_none() {
            setup.next().await;
        }
        assert_eq!(setup.restored, Some(Ok(())));
        // At most one poll that was already under way.
        assert!(setup.fake.calls("idevice_id").len() <= before + 1);
    }

    #[tokio::test]
    async fn a_command_interrupts_a_slow_query() {
        let mut setup = Setup::new();
        let device = setup.ready().await;
        setup.fake.write("ideviceinfo", "exec sleep 9");
        setup.poller.refresh();
        while setup.fake.calls("ideviceinfo").len() <= 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let begin = Instant::now();
        assert_eq!(setup.finish(Action::Reboot, &device).await, Ok(()));
        assert!(begin.elapsed() < Duration::from_secs(3));
    }
}
