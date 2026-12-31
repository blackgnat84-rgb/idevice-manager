//! Download firmware with aria2c and verify it, as the Python app does.
//!
//! Data goes to `<name>.part` and gets its final name only once its hash matches, so a
//! file with the final name is always complete. A stopped or failed download resumes.

use std::io::Read;
use std::path::{Path, PathBuf};

use sha1::Digest;

use crate::core::appledb::FirmwareFile;
use crate::core::process::Tools;

const APPLE_DOMAINS: [&str; 3] = [
    "apple.com",
    "cdn-apple.com",
    "appldnld.apple.com.edgesuite.net",
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub verifying: bool,
    pub done: u64,
    pub total: u64,
    /// Bytes per second.
    pub speed: u64,
    pub eta: Option<u64>,
}

impl Progress {
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f32 / self.total as f32).min(1.0))
    }

    /// For example "43.2% • 41.3 MB/s • ETA 0:26".
    pub fn label(&self) -> String {
        let percent = self
            .fraction()
            .map_or("…".into(), |f| format!("{:.1}%", f * 100.0));
        if self.verifying {
            return format!("Verifying {percent}");
        }
        let mut parts = vec![percent, format!("{:.1} MB/s", self.speed as f64 / 1e6)];
        if let Some(eta) = self.eta {
            let (h, m, s) = (eta / 3600, eta / 60 % 60, eta % 60);
            parts.push(if h > 0 {
                format!("ETA {h}:{m:02}:{s:02}")
            } else {
                format!("ETA {m}:{s:02}")
            });
        }
        parts.join(" • ")
    }
}

/// The file name in the URL, with only characters safe on every platform.
pub fn file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let name: String = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "._,+-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    name.trim_start_matches(['.', '-']).to_string()
}

fn is_apple(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest
        .split(['/', ':', '?'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    APPLE_DOMAINS
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Download `file` into `dir` and return where it is. Dropping the future stops aria2c;
/// calling again resumes.
pub async fn download(
    tools: &Tools,
    file: &FirmwareFile,
    dir: &Path,
    mut on_progress: impl FnMut(Progress) + Send + 'static,
    mut on_log: impl FnMut(String),
) -> Result<PathBuf, String> {
    if !is_apple(&file.url) {
        return Err(format!(
            "Refusing to download from a non-Apple address: {}",
            file.url
        ));
    }
    let name = file_name(&file.url);
    if name.is_empty() {
        return Err("The download address has no file name".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let final_path = dir.join(&name);
    let part = dir.join(format!("{name}.part"));
    let expected = expected_hash(file);

    if final_path.exists() {
        // Already downloaded and checked: its name says so.
        return Ok(final_path);
    }
    if let (Some(size), Some(free)) = (file.size, free_space(dir)) {
        // Partial files are sparse, so count only the blocks already on disk.
        let needed = size.saturating_sub(on_disk(&part));
        if needed > free {
            return Err(format!(
                "Not enough space in {}: {:.1} GB needed, {:.1} GB free",
                dir.display(),
                needed as f64 / 1e9,
                free as f64 / 1e9
            ));
        }
    }
    let args = [
        "--no-conf",
        "--max-connection-per-server=16",
        "--split=16",
        "--min-split-size=1M",
        "--continue=true",
        "--auto-file-renaming=false",
        "--allow-overwrite=true",
        "--file-allocation=none",
        "--auto-save-interval=10",
        "--max-tries=5",
        "--retry-wait=3",
        // The live readout already updates every second; summaries would only flood the log.
        "--summary-interval=0",
        "--console-log-level=warn",
        "--enable-color=false",
        // Piped stdout is block-buffered, which would hold progress back until the end.
        "--stderr=true",
    ]
    .map(String::from)
    .into_iter()
    .chain([
        format!("--stop-with-process={}", std::process::id()),
        format!("--dir={}", dir.display()),
        format!("--out={}", part.file_name().unwrap().to_string_lossy()),
        file.url.clone(),
    ]);
    on_log(format!("$ aria2c … {}", file.url));
    let size = file.size.unwrap_or(0);
    let output = tools
        .run_job("aria2c", args, dir, |line| match parse_readout(line) {
            Some(mut progress) => {
                if size > 0 {
                    progress.total = size;
                }
                on_progress(progress);
            }
            None => on_log(line.to_string()),
        })
        .await
        .map_err(|e| e.to_string())?;
    if !output.ok() {
        let code = output.status.and_then(|s| s.code()).unwrap_or(-1);
        return Err(format!("The download failed: {}", describe_exit(code)));
    }

    if let Some((kind, hash)) = expected {
        let part_path = part.clone();
        let actual = tokio::task::spawn_blocking(move || {
            hash_file(&part_path, kind, size, &mut on_progress)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("Cannot read the download: {e}"))?;
        if actual != hash {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(dir.join(format!("{name}.part.aria2")));
            return Err(format!(
                "{kind} mismatch for {name}: expected {hash}, got {actual}. The damaged download \
                 was deleted."
            ));
        }
    } else {
        on_log(format!(
            "AppleDB has no SHA hash for {name}, so it was not verified"
        ));
    }
    std::fs::rename(&part, &final_path).map_err(|e| format!("Cannot rename the download: {e}"))?;
    Ok(final_path)
}

#[cfg(unix)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a zeroed struct for statvfs to fill.
    (unsafe { libc::statvfs(path.as_ptr(), &mut stat) } == 0)
        .then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// shortcut: no free-space check on Windows; add GetDiskFreeSpaceExW if it matters there.
#[cfg(not(unix))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

fn on_disk(path: &Path) -> u64 {
    let Ok(metadata) = path.metadata() else {
        return 0;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.blocks() * 512
    }
    #[cfg(not(unix))]
    metadata.len()
}

fn expected_hash(file: &FirmwareFile) -> Option<(&'static str, String)> {
    match (&file.sha256, &file.sha1) {
        (Some(sha256), _) => Some(("SHA-256", sha256.clone())),
        (None, Some(sha1)) => Some(("SHA-1", sha1.clone())),
        _ => None,
    }
}

fn hash_file(
    path: &Path,
    kind: &str,
    size: u64,
    on_progress: &mut impl FnMut(Progress),
) -> std::io::Result<String> {
    fn run<D: Digest>(
        path: &Path,
        size: u64,
        on_progress: &mut impl FnMut(Progress),
    ) -> std::io::Result<String> {
        let mut file = std::fs::File::open(path)?;
        let total = file.metadata()?.len().max(size);
        let mut digest = D::new();
        let mut buffer = vec![0; 1 << 20];
        let (mut done, mut reported) = (0u64, 0u64);
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            done += read as u64;
            if done - reported >= 64 << 20 {
                reported = done;
                on_progress(Progress {
                    verifying: true,
                    done,
                    total,
                    ..Progress::default()
                });
            }
        }
        Ok(digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }
    if kind == "SHA-256" {
        run::<sha2::Sha256>(path, size, on_progress)
    } else {
        run::<sha1::Sha1>(path, size, on_progress)
    }
}

/// aria2c's console readout, such as `[#0b524d 11MiB/28MiB(40%) CN:16 DL:5.8MiB ETA:2s]`.
fn parse_readout(line: &str) -> Option<Progress> {
    let start = line.find("[#")?;
    let inner = line[start + 2..].split(']').next()?;
    let mut words = inner.split_whitespace();
    words.next()?; // the GID
    let sizes = words.next()?;
    let sizes = sizes.split('(').next()?;
    let (done, total) = sizes.split_once('/')?;
    let mut progress = Progress {
        done: bytes(done)?,
        total: bytes(total)?,
        ..Progress::default()
    };
    for word in words {
        if let Some(speed) = word.strip_prefix("DL:") {
            progress.speed = bytes(speed)?;
        } else if let Some(eta) = word.strip_prefix("ETA:") {
            progress.eta = Some(seconds(eta)?);
        }
    }
    Some(progress)
}

fn bytes(text: &str) -> Option<u64> {
    let number = text.strip_suffix('B')?;
    let (number, unit) = match number.find(|c: char| c.is_ascii_alphabetic()) {
        Some(at) => number.split_at(at),
        None => (number, ""),
    };
    let unit: u64 = match unit {
        "" => 1,
        "Ki" => 1 << 10,
        "Mi" => 1 << 20,
        "Gi" => 1 << 30,
        _ => return None,
    };
    Some((number.parse::<f64>().ok()? * unit as f64) as u64)
}

fn seconds(text: &str) -> Option<u64> {
    let mut total = 0;
    let mut number = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            number.push(c);
        } else {
            let n: u64 = std::mem::take(&mut number).parse().ok()?;
            total += n * match c {
                'h' => 3600,
                'm' => 60,
                's' => 1,
                _ => return None,
            };
        }
    }
    Some(total)
}

/// From the EXIT STATUS section of aria2c(1).
fn describe_exit(code: i32) -> String {
    match code {
        2 => "the connection timed out".into(),
        3 => "the file was not found on the server".into(),
        5 => "the download was too slow".into(),
        6 => "a network problem occurred".into(),
        7 => "the download was interrupted".into(),
        8 => "the server does not support resuming".into(),
        9 => "there is not enough disk space".into(),
        16 => "the file could not be created".into(),
        17 => "a disk I/O error occurred".into(),
        19 => "the server name could not be resolved".into(),
        22 => "the server returned an unexpected response".into(),
        24 => "the server refused authorization".into(),
        29 => "the server is overloaded or under maintenance".into(),
        _ => format!("aria2c exited with code {code}"),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::core::appledb::Kind;
    use crate::core::device::fakes::FakeTools;

    #[test]
    fn readouts_and_labels() {
        let p = parse_readout("[#0b524d 11MiB/28MiB(40%) CN:16 DL:5.8MiB ETA:1m2s]").unwrap();
        assert_eq!((p.done, p.total, p.eta), (11 << 20, 28 << 20, Some(62)));
        assert_eq!(p.speed, (5.8 * 1048576.0) as u64);
        assert_eq!(p.label(), "39.3% • 6.1 MB/s • ETA 1:02");
        assert!(parse_readout("Download complete").is_none());
        assert_eq!(
            file_name("https://x.apple.com/a/iPad2,7_9.3.5 (x).ipsw?y"),
            "iPad2,7_9.3.5__x_.ipsw"
        );
        assert!(
            is_apple("https://updates.cdn-apple.com/x")
                && !is_apple("https://cdn-apple.com.evil.io/x")
        );
    }

    fn firmware(sha1: Option<&str>) -> FirmwareFile {
        FirmwareFile {
            kind: Kind::Ipsw,
            url: "https://updates.cdn-apple.com/a/fw.ipsw".into(),
            sha256: None,
            sha1: sha1.map(String::from),
            size: Some(6),
        }
    }

    #[tokio::test]
    async fn verified_downloads_get_their_name_and_bad_ones_are_deleted() {
        let fake = FakeTools::new();
        // Writes "hello\n" to --dir/--out, the way aria2c does, with a readout.
        fake.write(
            "aria2c",
            r#"for a; do case $a in --dir=*) d=${a#--dir=};; --out=*) o=${a#--out=};; esac; done
            echo '[#1 3B/6B(50%) CN:1 DL:3B ETA:1s]' >&2; echo hello > "$d/$o""#,
        );
        let dir = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        let good = "f572d396fae9206628714fb2ce00f72e94f2258f"; // SHA-1 of "hello\n"
        let path = download(
            &fake.tools(),
            &firmware(Some(good)),
            dir.path(),
            move |p| record.lock().unwrap().push(p),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(path, dir.path().join("fw.ipsw"));
        assert_eq!(seen.lock().unwrap()[0].total, 6);
        // A second call finds it done.
        std::fs::remove_file(fake.path().join("calls.log")).unwrap();
        download(
            &fake.tools(),
            &firmware(Some(good)),
            dir.path(),
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        assert!(fake.calls("aria2c").is_empty());

        std::fs::remove_file(&path).unwrap();
        let error = download(
            &fake.tools(),
            &firmware(Some("00")),
            dir.path(),
            |_| {},
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(error.contains("SHA-1 mismatch"));
        assert!(!dir.path().join("fw.ipsw.part").exists() && !path.exists());

        let mut huge = firmware(None);
        huge.size = Some(u64::MAX / 2);
        let error = download(&fake.tools(), &huge, dir.path(), |_| {}, |_| {})
            .await
            .unwrap_err();
        assert!(error.contains("Not enough space"));

        let mut bad = firmware(None);
        bad.url = "https://example.com/fw.ipsw".into();
        assert!(
            download(&fake.tools(), &bad, dir.path(), |_| {}, |_| {})
                .await
                .unwrap_err()
                .contains("non-Apple")
        );
        fake.write("aria2c", "exit 9");
        let error = download(&fake.tools(), &firmware(None), dir.path(), |_| {}, |_| {})
            .await
            .unwrap_err();
        assert!(error.contains("disk space"));
    }
}
