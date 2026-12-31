//! Boot a ramdisk on a device in pwned DFU or kDFU mode with irecovery.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::compatibility::Generation;
use super::runner::{Arg, Stage, data_dir, step, text};
use crate::core::device::{Device, Mode};

/// The files to send, in the order they are sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RamdiskFiles {
    pub ibss: Option<PathBuf>,
    pub ibec: Option<PathBuf>,
    pub ramdisk: Option<PathBuf>,
    pub devicetree: Option<PathBuf>,
    pub kernelcache: Option<PathBuf>,
}

impl RamdiskFiles {
    pub const LABELS: [&str; 5] = ["iBSS", "iBEC", "Ramdisk", "DeviceTree", "Kernelcache"];

    pub fn get(&self, ix: usize) -> Option<&PathBuf> {
        [
            &self.ibss,
            &self.ibec,
            &self.ramdisk,
            &self.devicetree,
            &self.kernelcache,
        ][ix]
            .as_ref()
    }

    pub fn set(&mut self, ix: usize, path: PathBuf) {
        *[
            &mut self.ibss,
            &mut self.ibec,
            &mut self.ramdisk,
            &mut self.devicetree,
            &mut self.kernelcache,
        ][ix] = Some(path);
    }

    /// Fill in the files of a folder whose names say what they are.
    pub fn from_folder(dir: &Path) -> Self {
        let mut files = Self::default();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return files;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            let slot = if name.starts_with("ibss") {
                0
            } else if name.starts_with("ibec") {
                1
            } else if name.contains("ramdisk") || name.ends_with(".dmg") {
                2
            } else if name.starts_with("devicetree") {
                3
            } else if name.starts_with("kernelcache") || name.starts_with("kcache") {
                4
            } else {
                continue;
            };
            if files.get(slot).is_none() {
                files.set(slot, path);
            }
        }
        files
    }
}

/// The tool that puts an A7 to A11 device in standard DFU mode into pwned DFU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exploit {
    Gaster,
    Ipwndfu,
}

/// Whether this app can pwn the device itself: checkm8 on A7 to A11.
pub fn can_pwn(generation: Option<Generation>) -> bool {
    generation.is_some_and(|g| (Generation::A7..=Generation::A11).contains(&g))
}

/// Check the device and files, and return the commands: pwn first if needed (A7 to A11),
/// then the irecovery uploads. Changes nothing.
pub fn boot_stage(
    files: &RamdiskFiles,
    device: &Device,
    generation: Option<Generation>,
    exploit: Exploit,
) -> Result<Stage, String> {
    if device.mode != Mode::Dfu {
        return Err("Put the device in DFU mode first".into());
    }
    if !device.exploited() && !can_pwn(generation) {
        return Err(
            "This device must be in kDFU or pwned DFU mode first; see the steps above".into(),
        );
    }
    let ecid = device.ecid.ok_or("The device's ECID is unknown")?;
    let missing: Vec<_> = (0..5)
        .filter(|&ix| files.get(ix).is_none())
        .map(|ix| RamdiskFiles::LABELS[ix])
        .collect();
    if !missing.is_empty() {
        return Err(format!("Choose these files first: {}", missing.join(", ")));
    }
    let irecovery = |args: Vec<Arg>, pause: u64| {
        let mut all = vec![Arg::Text("-i".into()), Arg::Ecid(format!("0x{ecid:X}"))];
        all.extend(args);
        let mut step = step("irecovery", all);
        // iBSS and iBEC restart the device into a new mode before it can take more.
        step.pause = (pause > 0).then(|| Duration::from_secs(pause));
        step
    };
    let send = |ix: usize, pause| {
        let path = files.get(ix).expect("checked above").clone();
        irecovery(vec![Arg::Text("-f".into()), Arg::Path(path)], pause)
    };
    let command = |c: &str| irecovery(text(&["-c", c]), 0);
    let mut steps = Vec::new();
    if !device.exploited() {
        // As in SSHRD_Script and Legacy iOS Kit: pwn, reset, then check it took.
        match exploit {
            Exploit::Gaster => {
                steps.push(step("gaster", text(&["pwn"])));
                steps.push(step("gaster", text(&["reset"])));
            }
            Exploit::Ipwndfu => steps.push(step("ipwndfu", text(&["-p"]))),
        }
        let mut check = irecovery(text(&["-q"]), 0);
        check.check = super::runner::Check::Pwned;
        steps.push(check);
    }
    steps.extend([send(0, 3), send(1, 3)]);
    // A10 and A11 iBEC waits for "go" (as in SSHRD_Script).
    if matches!(generation, Some(Generation::A10 | Generation::A11)) {
        steps.push(irecovery(text(&["-c", "go"]), 3));
    }
    steps.extend([
        send(2, 0),
        command("ramdisk"),
        send(3, 0),
        command("devicetree"),
        send(4, 0),
        command("bootx"),
    ]);
    Ok(Stage {
        title: "Boot ramdisk",
        instruction: "",
        steps,
        dir: data_dir().join("ramdisk"),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::core::device::fakes::{ECID, FakeTools};
    use crate::core::restore::runner::{Job, Step};

    fn folder() -> (tempfile::TempDir, RamdiskFiles) {
        let dir = tempfile::tempdir().unwrap();
        let names = [
            "iBSS.n61.img4",
            "iBEC.n61.img4",
            "ramdisk.img4",
            "devicetree.img4",
            "kernelcache.img4",
            "notes.txt",
        ];
        for name in names {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let files = RamdiskFiles::from_folder(dir.path());
        (dir, files)
    }

    async fn run(fake: &FakeTools, stage: Stage) -> Result<(), String> {
        let steps = stage
            .steps
            .into_iter()
            .map(|step| Step {
                pause: None,
                ..step
            }) // keep the test fast
            .collect();
        let (_stop, stop) = tokio::sync::watch::channel(false);
        let stage = Stage {
            steps,
            dir: fake.path().join("rd"),
            ..stage
        };
        Job { stage, stop }.run(&fake.tools(), &mut |_| {}).await
    }

    #[tokio::test]
    async fn matches_a_folder_and_boots_in_order() {
        let (dir, files) = folder();
        assert!(files.get(1).unwrap().ends_with("iBEC.n61.img4"));
        assert!(files.get(2).unwrap().ends_with("ramdisk.img4"));

        let gaster = Exploit::Gaster;
        let mut device = Device {
            ecid: Some(ECID),
            ..Device::new("d", Mode::Recovery)
        };
        assert!(
            boot_stage(&files, &device, None, gaster)
                .unwrap_err()
                .contains("DFU")
        );
        device.mode = Mode::Dfu;
        // A 32-bit device in standard DFU cannot be pwned from here.
        let error = boot_stage(&files, &device, Some(Generation::A5), gaster).unwrap_err();
        assert!(error.contains("kDFU"));
        device.kdfu = true;
        let error = boot_stage(&RamdiskFiles::default(), &device, None, gaster).unwrap_err();
        assert!(error.contains("iBSS, iBEC"));
        // A10 iBEC needs "go".
        assert_eq!(
            boot_stage(&files, &device, Some(Generation::A10), gaster)
                .unwrap()
                .steps
                .len(),
            9
        );

        let fake = FakeTools::new();
        run(
            &fake,
            boot_stage(&files, &device, Some(Generation::A5), gaster).unwrap(),
        )
        .await
        .unwrap();
        let prefix = dir.path().display().to_string();
        let calls: Vec<String> = fake
            .calls("irecovery")
            .iter()
            .map(|c| {
                c.replace(&prefix, "")
                    .replace("irecovery -i 0x1A2B3C4D5E6F ", "")
            })
            .collect();
        assert_eq!(
            calls,
            [
                "-f /iBSS.n61.img4",
                "-f /iBEC.n61.img4",
                "-f /ramdisk.img4",
                "-c ramdisk",
                "-f /devicetree.img4",
                "-c devicetree",
                "-f /kernelcache.img4",
                "-c bootx"
            ]
        );
    }

    #[tokio::test]
    async fn standard_dfu_on_a10_is_pwned_and_checked_first() {
        let (_dir, files) = folder();
        let device = Device {
            ecid: Some(ECID),
            ..Device::new("d", Mode::Dfu)
        };
        let stage = boot_stage(&files, &device, Some(Generation::A10), Exploit::Gaster).unwrap();
        let fake = FakeTools::new();
        fake.write("gaster", "");
        // irecovery -q without PWND: nothing is sent.
        let error = run(&fake, stage.clone()).await.unwrap_err();
        assert!(error.contains("still not in pwned DFU"));
        assert_eq!(fake.calls("gaster"), ["gaster pwn", "gaster reset"]);
        assert_eq!(fake.calls("irecovery").len(), 1);
        fake.write("irecovery", "echo 'MODE: DFU'; echo 'PWND: checkm8'");
        run(&fake, stage).await.unwrap();
        let stage = boot_stage(&files, &device, Some(Generation::A10), Exploit::Ipwndfu).unwrap();
        assert_eq!(stage.steps[0].tool, "ipwndfu");
    }
}
