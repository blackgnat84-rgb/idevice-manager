//! Turn a chosen method into checked commands, and run them.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::SystemTime;

use tokio::sync::watch;

use super::compatibility::{Backend, Generation, Method};
use super::files::Ipsw;
use super::vault::SavedBlob;
use super::version;
use crate::core::device::{Device, Mode};
use crate::core::process::Tools;

/// What a restore reports while it runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Log(&'static str, String),
    /// `fraction` is unknown for tools that do not report progress. Once `critical` is
    /// set, stopping could leave the device half written, so it cannot be stopped.
    Stage {
        text: String,
        fraction: Option<f32>,
        critical: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Check {
    /// Exit code 0 and a line ending "DONE".
    Idevicerestore,
    /// It can exit with 0 after a failure, so only its last words count.
    Futurerestore,
    ExitCode,
    /// `irecovery -q` names an exploit.
    Pwned,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Arg {
    Text(String),
    Path(PathBuf),
    /// Hidden in the log.
    Ecid(String),
    /// A file this app saved in the job's `block` folder.
    Block(&'static str),
    /// The newest file in the `image4` folder whose name ends with this.
    Image4(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) tool: &'static str,
    pub(super) args: Vec<Arg>,
    pub(super) check: Check,
    /// Writes to the device from the start.
    pub(super) critical: bool,
    /// Keep the file this step adds to the `block` folder under this name.
    pub(super) saves: Option<&'static str>,
    /// Wait this long afterwards, for example while the device restarts into a new mode.
    pub(super) pause: Option<std::time::Duration>,
}

pub(super) fn step(tool: &'static str, args: Vec<Arg>) -> Step {
    Step {
        tool,
        args,
        check: Check::ExitCode,
        critical: false,
        saves: None,
        pause: None,
    }
}

pub(super) fn text(args: &[&str]) -> Vec<Arg> {
    args.iter().map(|a| Arg::Text(a.to_string())).collect()
}

/// Commands to run together. turdus merula needs several stages, with the device put
/// back into recovery mode by hand in between.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub title: &'static str,
    /// What the user does before starting it.
    pub instruction: &'static str,
    pub(super) steps: Vec<Step>,
    pub(super) dir: PathBuf,
}

/// What the user chose, for [`prepare`].
pub struct Request<'a> {
    pub method: &'a Method,
    pub device: &'a Device,
    /// Devices attached in all. Some tools cannot be told which one to use.
    pub attached: usize,
    pub ipsw: &'a Path,
    pub info: &'a Ipsw,
    pub blob: Option<(&'a Path, &'a SavedBlob)>,
    pub erase: bool,
    pub generation: Option<Generation>,
}

/// Check the choice against the device and the files, and return the stages to run.
/// Changes nothing.
pub fn prepare(request: &Request) -> Result<Vec<Stage>, String> {
    let Request {
        method,
        device,
        ipsw,
        info,
        ..
    } = *request;
    let product = device
        .product_type
        .as_deref()
        .ok_or("The device model is unknown")?;
    let ecid = device
        .ecid
        .ok_or("The device's ECID is unknown, so it cannot be targeted safely")?;
    if !info.products.iter().any(|p| p == product) {
        return Err(format!(
            "This IPSW is not for {} ({product})",
            device.model_name()
        ));
    }
    if !method.runs_here() {
        return Err("This method is not run from this app; see its notes".into());
    }
    if method.backend != Backend::Idevicerestore && request.attached != 1 {
        return Err(
            "Disconnect every other device first: this tool cannot be told which \
                    device to use"
                .into(),
        );
    }
    let blob = match request.blob {
        Some((path, blob)) if method.needs_blob => {
            if blob.ecid != ecid {
                return Err("This SHSH blob belongs to another device".into());
            }
            let generator = blob
                .generator
                .clone()
                .ok_or("This SHSH blob has no generator, so the device's nonce cannot match it")?;
            Some((path.to_owned(), generator))
        }
        None if method.needs_blob => return Err("Choose the SHSH blob for this version".into()),
        _ => None,
    };
    let ipsw = Arg::Path(ipsw.to_owned());

    match method.backend {
        Backend::Idevicerestore => {
            if !request.erase {
                // -y turns off idevicerestore's own warning about this.
                if let Some(current) = &device.ios_version
                    && version(current) > version(&info.version)
                {
                    return Err(format!(
                        "The device runs iOS {current}, newer than {}. Downgrading without \
                         erasing loses all data, so choose Erase.",
                        info.version
                    ));
                }
                if !info.behaviors.is_empty() && !info.behaviors.iter().any(|b| b == "Update") {
                    return Err("This IPSW cannot update without erasing; choose Erase".into());
                }
            }
            let cache = cache_dir();
            let mut args = text(&["-y", "-P", "-C"]);
            args.push(Arg::Path(cache.clone()));
            args.push(Arg::Text("-i".into()));
            args.push(Arg::Ecid(format!("0x{ecid:X}")));
            if request.erase {
                args.push(Arg::Text("-e".into()));
            }
            args.push(ipsw);
            let step = Step {
                check: Check::Idevicerestore,
                ..step("idevicerestore", args)
            };
            Ok(vec![Stage {
                title: "Restore",
                instruction: "",
                steps: vec![step],
                dir: cache,
            }])
        }
        Backend::Futurerestore => {
            if !matches!(device.mode, Mode::Normal | Mode::Recovery) {
                return Err(
                    "Start futurerestore with the device in normal or recovery mode".into(),
                );
            }
            let (blob, _) = blob.expect("checked above");
            let cellular =
                product.starts_with("iPhone") || device.model_name().contains("Cellular");
            let baseband = if cellular {
                "--latest-baseband"
            } else {
                "--no-baseband"
            };
            let mut args = vec![Arg::Text("-t".into()), Arg::Path(blob)];
            args.extend(text(&["--latest-sep", baseband]));
            args.push(ipsw);
            let step = Step {
                check: Check::Futurerestore,
                ..step("futurerestore", args)
            };
            Ok(vec![Stage {
                title: "Restore",
                instruction: "Set the device's generator to the blob's first.",
                steps: vec![step],
                dir: cache_dir(),
            }])
        }
        Backend::TurdusMerula => {
            let a9 = match request.generation {
                Some(Generation::A9) => true,
                Some(Generation::A10) => false,
                _ => return Err("turdus merula supports only A9(X) and A10(X) devices".into()),
            };
            Ok(turdus_stages(a9, method.tethered, ipsw, blob))
        }
        Backend::Surrealra1n | Backend::LegacyIosKit => unreachable!("not run here"),
    }
}

/// The steps of the ios.cfw.guide turdus merula guides for Linux.
fn turdus_stages(
    a9: bool,
    tethered: bool,
    ipsw: Arg,
    blob: Option<(PathBuf, String)>,
) -> Vec<Stage> {
    let dir = data_dir().join("turdus");
    let stage = |title, instruction, steps| Stage {
        title,
        instruction,
        steps,
        dir: dir.clone(),
    };
    let ra1n = |args: &[&str]| step("turdusra1n", text(args));
    let merula = |mut args: Vec<Arg>, critical| Step {
        critical,
        ..step("turdus_merula", {
            args.push(ipsw.clone());
            args
        })
    };
    let shcblock = |name| Step {
        saves: Some(name),
        ..merula(text(&["--get-shcblock"]), false)
    };
    const RECOVERY: &str = "Put the device in recovery mode.";
    const AGAIN: &str = "The device restarted. Put it in recovery mode again.";
    match (tethered, blob) {
        (false, Some((blob, generator))) => {
            let mut args = vec![
                Arg::Text("-w".into()),
                Arg::Text("--load-shsh".into()),
                Arg::Path(blob),
            ];
            let pwn = ra1n(&["-Db", &generator]);
            if a9 {
                args.extend([
                    Arg::Text("--load-shcblock".into()),
                    Arg::Block("shcblock.bin"),
                ]);
                vec![
                    stage(
                        "Get the shcblock",
                        RECOVERY,
                        vec![ra1n(&["-D"]), shcblock("shcblock.bin")],
                    ),
                    stage("Restore", AGAIN, vec![pwn, merula(args, true)]),
                ]
            } else {
                vec![stage("Restore", RECOVERY, vec![pwn, merula(args, true)])]
            }
        }
        _ if a9 => {
            let mut args = text(&["-o", "--load-shcblock"]);
            args.push(Arg::Block("shcblock_pre.bin"));
            let saving = |name, args: &[&str]| Step {
                saves: Some(name),
                ..ra1n(args)
            };
            let mut pteblock = saving("pteblock.bin", &["-g", "-i"]);
            pteblock.args.extend([
                Arg::Image4("signed-SEP.img4"),
                Arg::Text("-C".into()),
                Arg::Block("shcblock_post.bin"),
            ]);
            vec![
                stage(
                    "Get the shcblock",
                    RECOVERY,
                    vec![ra1n(&["-D"]), shcblock("shcblock_pre.bin")],
                ),
                stage("Restore", AGAIN, vec![ra1n(&["-D"]), merula(args, true)]),
                stage(
                    "Get the post-restore shcblock",
                    "Once the restore has finished.",
                    vec![saving("shcblock_post.bin", &["-g"])],
                ),
                stage("Get the pteblock", "", vec![pteblock]),
                stage(
                    "Just Boot",
                    "Needed after every restart.",
                    vec![{
                        let mut boot = ra1n(&["-TP"]);
                        boot.args.push(Arg::Block("pteblock.bin"));
                        boot
                    }],
                ),
            ]
        }
        _ => {
            let mut boot = ra1n(&["-t"]);
            boot.args.extend([
                Arg::Image4("iBoot.img4"),
                Arg::Text("-i".into()),
                Arg::Image4("signed-SEP.img4"),
                Arg::Text("-p".into()),
                Arg::Image4("target-SEP.im4p"),
            ]);
            vec![
                stage(
                    "Restore",
                    RECOVERY,
                    vec![ra1n(&["-D"]), merula(text(&["-o"]), true)],
                ),
                stage("Just Boot", "Needed after every restart.", vec![boot]),
            ]
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Where extracted firmware goes, several GB per restore.
fn cache_dir() -> PathBuf {
    let base =
        std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home().join(".cache"), PathBuf::from);
    base.join("idevice-manager").join("restore")
}

pub(super) fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map_or_else(|| home().join(".local/share"), PathBuf::from);
    base.join("idevice-manager")
}

/// A stage on its way to the poller, which runs it while polling is paused.
pub struct Job {
    pub stage: Stage,
    /// Set to true to stop. Ignored once the restore is critical.
    pub stop: watch::Receiver<bool>,
}

impl Job {
    pub async fn run(
        mut self,
        tools: &Tools,
        report: &mut impl FnMut(Report),
    ) -> Result<(), String> {
        let dir = self.stage.dir.clone();
        std::fs::create_dir_all(dir.join("block"))
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        for step in std::mem::take(&mut self.stage.steps) {
            self.run_step(&step, tools, report).await?;
        }
        Ok(())
    }

    async fn run_step(
        &mut self,
        step: &Step,
        tools: &Tools,
        report: &mut impl FnMut(Report),
    ) -> Result<(), String> {
        let dir = &self.stage.dir;
        let (args, shown) = resolve(&step.args, dir)?;
        let tool = step.tool;
        report(Report::Log(tool, format!("$ {tool} {shown}")));
        let critical = AtomicBool::new(step.critical);
        report(Report::Stage {
            text: format!("Running {tool}"),
            fraction: None,
            critical: step.critical,
        });
        let started = SystemTime::now();
        let mut progress = Progress::default();
        let output = {
            let run = tools.run_job(tool, args, dir, |line| {
                if let Some(stage) = progress.feed(line) {
                    critical.fetch_or(stage.2, Relaxed);
                    report(Report::Stage {
                        text: stage.0,
                        fraction: stage.1,
                        critical: critical.load(Relaxed),
                    });
                }
                if !line.starts_with("progress: ") {
                    report(Report::Log(tool, line.to_string()));
                }
            });
            tokio::pin!(run);
            loop {
                tokio::select! {
                    output = &mut run => break output.map_err(|e| e.to_string())?,
                    changed = self.stop.changed() => {
                        if changed.is_err() {
                            break run.await.map_err(|e| e.to_string())?;
                        }
                        if *self.stop.borrow() && !critical.load(Relaxed) {
                            return Err("Stopped before anything was written to the device".into());
                        }
                    }
                }
            }
        };
        let lines = || output.stdout.iter().chain(&output.stderr);
        match step.check {
            Check::Idevicerestore
                if output.ok() && output.stdout.iter().any(|l| l.ends_with("DONE")) => {}
            Check::Futurerestore if lines().any(|l| l.trim() == "Done: restoring succeeded!") => {}
            Check::ExitCode if output.ok() => {}
            Check::Pwned => {
                let pwned = |l: &String| {
                    l.strip_prefix("PWND:")
                        .is_some_and(|v| !v.trim().is_empty())
                };
                if !(output.ok() && output.stdout.iter().any(pwned)) {
                    return Err(
                        "The device is still not in pwned DFU mode. Force restart it into \
                                DFU mode and try again."
                            .into(),
                    );
                }
            }
            _ => {
                // The first error is the cause; later ones are its consequences.
                let error = lines().find_map(|line| {
                    let (_, rest) = line
                        .split_once("ERROR: ")
                        .or_else(|| line.split_once("[Error] "))?;
                    Some(rest.to_string())
                });
                return Err(error.unwrap_or_else(|| format!("{tool} failed: {}", output.failure())));
            }
        }
        if let Some(name) = step.saves {
            save_new_block(dir, started, name)?;
        }
        if let Some(pause) = step.pause {
            tokio::time::sleep(pause).await;
        }
        Ok(())
    }
}

fn resolve(args: &[Arg], dir: &Path) -> Result<(Vec<OsString>, String), String> {
    let mut resolved = Vec::new();
    let mut shown = Vec::new();
    for arg in args {
        let (value, show) = match arg {
            Arg::Text(text) => (OsString::from(text), text.clone()),
            Arg::Ecid(ecid) => (OsString::from(ecid), "<ecid>".into()),
            Arg::Path(path) => (path.clone().into(), path.display().to_string()),
            Arg::Block(name) => {
                let path = dir.join("block").join(name);
                if !path.exists() {
                    return Err(format!("{name} is missing: run the earlier steps first"));
                }
                (path.clone().into(), path.display().to_string())
            }
            Arg::Image4(suffix) => {
                let path = newest(&dir.join("image4"), |name| name.ends_with(suffix)).ok_or_else(
                    || {
                        format!(
                            "No *{suffix} in {}: run the restore first",
                            dir.join("image4").display()
                        )
                    },
                )?;
                (path.clone().into(), path.display().to_string())
            }
        };
        resolved.push(value);
        shown.push(show);
    }
    Ok((resolved, shown.join(" ")))
}

fn newest(dir: &Path, wanted: impl Fn(&str) -> bool) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| wanted(&e.file_name().to_string_lossy()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max()
        .map(|(_, path)| path)
}

/// turdus merula names its block files itself; give the new one a fixed name.
fn save_new_block(dir: &Path, since: SystemTime, name: &str) -> Result<(), String> {
    let block = dir.join("block");
    // File times come from a coarse clock and can lag `since` by a few milliseconds.
    let since = since - std::time::Duration::from_secs(2);
    let fresh = newest(&block, |file| file.ends_with(".bin")).filter(|path| {
        path.metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t >= since)
    });
    let fresh =
        fresh.ok_or_else(|| format!("The tool saved no new file in {}", block.display()))?;
    std::fs::rename(&fresh, block.join(name)).map_err(|e| format!("Cannot keep {name}: {e}"))
}

/// Restore stages from idevicerestore's `-P` lines and the operation lines that it and
/// futurerestore print in restore mode.
#[derive(Default)]
struct Progress {
    fraction: f32,
}

/// Name and share of the bar of idevicerestore's RESTORE_STEP_* values.
const STEPS: [(&str, f32); 7] = [
    ("Detecting device", 0.03),
    ("Preparing and sending boot files", 0.17),
    ("Restoring filesystem", 0.50),
    ("Verifying filesystem", 0.12),
    ("Flashing firmware (NOR)", 0.08),
    ("Updating baseband", 0.07),
    ("Finishing", 0.03),
];

impl Progress {
    /// The stage, the fraction done if known, and whether it is now critical.
    fn feed(&mut self, line: &str) -> Option<(String, Option<f32>, bool)> {
        if let Some(rest) = line.strip_prefix("progress: ") {
            let (step, value) = rest.split_once(' ')?;
            let (step, value): (usize, f32) = (step.parse().ok()?, value.parse().ok()?);
            let value = value.min(1.0);
            let (name, share) = *STEPS.get(step)?;
            let done: f32 = STEPS[..step].iter().map(|s| s.1).sum::<f32>() + share * value;
            self.fraction = self.fraction.max(done.min(1.0));
            // Past 0.9 of step 1 the device has been told to boot the restore ramdisk.
            let critical = step > 1 || (step == 1 && value >= 0.9);
            return Some((name.into(), Some(self.fraction), critical));
        }
        // For example "Creating filesystem (12)": these run only in restore mode.
        let (name, number) = line.trim_end().strip_suffix(')')?.rsplit_once(" (")?;
        let operation = number.chars().all(|c| c.is_ascii_digit())
            && name.starts_with(|c: char| c.is_ascii_uppercase())
            && !name.contains(':');
        operation.then(|| {
            (
                name.to_string(),
                (self.fraction > 0.0).then_some(self.fraction),
                true,
            )
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::compatibility::RestoreAdvisor;
    use super::super::files::{
        read_ipsw,
        tests::{write_blob, write_ipsw},
    };
    use super::*;
    use crate::core::device::fakes::{ECID, FakeTools};

    struct Setup {
        fake: FakeTools,
        device: Device,
        info: Ipsw,
        ipsw: PathBuf,
        blob: PathBuf,
    }

    fn setup(product: &str, current: &str, target: &str) -> Setup {
        let fake = FakeTools::new();
        let ipsw = fake.path().join("fw.ipsw");
        write_ipsw(&ipsw, product, target, &["Erase", "Update"]);
        let blob = fake.path().join("b.shsh2");
        write_blob(&blob, ECID, "0x1111111111111111");
        // Keeps the tests out of the real cache and data folders. Set once, because the
        // tests run in parallel.
        static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            unsafe {
                std::env::set_var("XDG_CACHE_HOME", dir.path());
                std::env::set_var("XDG_DATA_HOME", dir.path());
            }
            dir
        });
        let device = Device {
            product_type: Some(product.into()),
            ecid: Some(ECID),
            ios_version: Some(current.into()),
            ..Device::new("u", Mode::Normal)
        };
        Setup {
            info: read_ipsw(&ipsw).unwrap(),
            fake,
            device,
            ipsw,
            blob,
        }
    }

    fn stages(
        s: &Setup,
        backend: Backend,
        tethered: bool,
        erase: bool,
        generation: Generation,
    ) -> Result<Vec<Stage>, String> {
        let advice =
            RestoreAdvisor::analyze(s.device.product_type.as_deref().unwrap(), None, None, None);
        let mut method = advice.methods[0].clone();
        method.backend = backend;
        method.tethered = tethered;
        method.needs_blob = backend != Backend::Idevicerestore && !tethered;
        let blob = super::super::describe(&s.blob).unwrap();
        prepare(&Request {
            method: &method,
            device: &s.device,
            attached: 1,
            ipsw: &s.ipsw,
            info: &s.info,
            blob: Some((&s.blob, &blob)),
            erase,
            generation: Some(generation),
        })
    }

    async fn run(s: &Setup, stage: Stage) -> (Result<(), String>, Vec<Report>) {
        let (_stop, receiver) = watch::channel(false);
        let mut reports = Vec::new();
        let job = Job {
            stage,
            stop: receiver,
        };
        let result = job.run(&s.fake.tools(), &mut |r| reports.push(r)).await;
        (result, reports)
    }

    #[test]
    fn refuses_unsafe_choices() {
        let s = setup("iPad7,3", "17.7", "16.0");
        let error = stages(&s, Backend::Idevicerestore, false, false, Generation::A10).unwrap_err();
        assert!(error.contains("choose Erase"));
        assert!(stages(&s, Backend::Idevicerestore, false, true, Generation::A10).is_ok());
        let other = setup("iPhone9,1", "15.0", "15.0");
        let s = Setup {
            ipsw: other.ipsw.clone(),
            info: other.info.clone(),
            ..s
        };
        assert!(
            stages(&s, Backend::Idevicerestore, false, true, Generation::A10)
                .unwrap_err()
                .contains("not for")
        );
    }

    #[tokio::test]
    async fn idevicerestore_reports_progress_and_hides_the_ecid() {
        let s = setup("iPad7,3", "16.0", "17.7");
        s.fake.write("idevicerestore", "echo 'progress: 1 0.95'; echo 'Creating filesystem (12)'; echo 'progress: 2 0.5'; echo DONE");
        let stage = stages(&s, Backend::Idevicerestore, false, false, Generation::A10)
            .unwrap()
            .remove(0);
        let (result, reports) = run(&s, stage).await;
        assert_eq!(result, Ok(()));
        let call = &s.fake.calls("idevicerestore")[0];
        assert!(call.contains("-i 0x1A2B3C4D5E6F") && !call.contains(" -e "));
        let Report::Log(_, command) = &reports[0] else {
            panic!()
        };
        assert!(command.contains("<ecid>") && !command.contains("1A2B"));
        let critical = reports
            .iter()
            .any(|r| matches!(r, Report::Stage { critical: true, .. }));
        let last = reports.iter().rev().find_map(|r| match r {
            Report::Stage { fraction, .. } => *fraction,
            _ => None,
        });
        assert!(critical && (last.unwrap() - 0.45).abs() < 0.01);

        s.fake.write(
            "idevicerestore",
            "echo 'ERROR: Unable to send iBEC' >&2; echo 'ERROR: later' >&2; exit 255",
        );
        let stage = stages(&s, Backend::Idevicerestore, false, false, Generation::A10)
            .unwrap()
            .remove(0);
        assert_eq!(run(&s, stage).await.0, Err("Unable to send iBEC".into()));
    }

    #[tokio::test]
    async fn futurerestore_failure_with_exit_code_0_is_caught() {
        let s = setup("iPhone9,1", "15.0", "14.0");
        s.fake
            .write("futurerestore", "echo 'Done: restoring failed!'");
        let stage = stages(&s, Backend::Futurerestore, false, true, Generation::A10)
            .unwrap()
            .remove(0);
        let (result, _) = run(&s, stage.clone()).await;
        assert!(result.is_err());
        assert!(s.fake.calls("futurerestore")[0].contains("--latest-sep --latest-baseband"));
        s.fake
            .write("futurerestore", "echo 'Done: restoring succeeded!'");
        assert_eq!(run(&s, stage).await.0, Ok(()));
    }

    #[tokio::test]
    async fn turdus_merula_a9_tethered_keeps_its_blocks() {
        let s = setup("iPhone8,1", "15.0", "12.4");
        let stages = stages(&s, Backend::TurdusMerula, true, true, Generation::A9).unwrap();
        assert_eq!(
            stages.iter().map(|s| s.title).collect::<Vec<_>>(),
            [
                "Get the shcblock",
                "Restore",
                "Get the post-restore shcblock",
                "Get the pteblock",
                "Just Boot"
            ]
        );
        s.fake.write(
            "turdus_merula",
            r#"mkdir -p block; echo x > block/random-name.bin"#,
        );
        s.fake.write("turdusra1n", "");
        // Restoring needs the block of the first stage.
        let _ = std::fs::remove_file(stages[0].dir.join("block/shcblock_pre.bin"));
        assert!(
            run(&s, stages[1].clone())
                .await
                .0
                .unwrap_err()
                .contains("shcblock_pre.bin")
        );
        assert_eq!(run(&s, stages[0].clone()).await.0, Ok(()));
        assert!(stages[0].dir.join("block/shcblock_pre.bin").exists());
        assert_eq!(run(&s, stages[1].clone()).await.0, Ok(()));
        let calls = s.fake.calls("turdus_merula");
        assert!(
            calls[1].starts_with("turdus_merula -o --load-shcblock ")
                && calls[1].ends_with("fw.ipsw")
        );
    }

    #[tokio::test]
    async fn turdus_merula_untethered_uses_the_generator_and_stop_works() {
        let s = setup("iPhone9,1", "15.0", "14.0");
        let stage = stages(&s, Backend::TurdusMerula, false, true, Generation::A10)
            .unwrap()
            .remove(0);
        s.fake.write("turdusra1n", "exec sleep 20");
        let (stop, receiver) = watch::channel(false);
        let job = Job {
            stage,
            stop: receiver,
        };
        let tools = s.fake.tools();
        let mut reports = Vec::new();
        let mut report = |r| reports.push(r);
        let run = job.run(&tools, &mut report);
        let (result, _) = tokio::join!(run, async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            stop.send(true).unwrap();
        });
        assert!(result.unwrap_err().contains("Stopped"));
        assert_eq!(
            s.fake.calls("turdusra1n"),
            ["turdusra1n -Db 0x1111111111111111"]
        );
    }
}
