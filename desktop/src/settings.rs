//! Small on-disk preferences: where downloads go, and the cache to clear.

use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn config_file() -> PathBuf {
    let base =
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home().join(".config"), PathBuf::from);
    base.join("idevice-manager").join("download_dir")
}

/// Where firmware downloads are saved. The user's choice, or ~/Downloads.
pub fn download_dir() -> PathBuf {
    match std::fs::read_to_string(config_file()) {
        Ok(text) if !text.trim().is_empty() => PathBuf::from(text.trim()),
        _ => home().join("Downloads"),
    }
}

pub fn set_download_dir(dir: &Path) -> Result<(), String> {
    let file = config_file();
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, dir.to_string_lossy().as_bytes()).map_err(|e| e.to_string())
}

/// Where a bundled-tools downloader would put binaries; also searched before PATH.
pub fn bin_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map_or_else(|| home().join(".local/share"), PathBuf::from);
    base.join("idevice-manager").join("bin")
}

/// The cache of AppleDB catalogs and posters.
pub fn cache_dir() -> PathBuf {
    let base =
        std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home().join(".cache"), PathBuf::from);
    base.join("idevice-manager")
}

/// Bytes used under `dir`, following no symlinks.
pub fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(t) if t.is_dir() => dir_size(&entry.path()),
            Ok(t) if t.is_file() => entry.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_dir_round_trips_and_size_adds_up() {
        let tmp = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", tmp.path());
            std::env::set_var("HOME", tmp.path());
        }
        assert_eq!(download_dir(), tmp.path().join("Downloads"));
        let chosen = tmp.path().join("fw");
        set_download_dir(&chosen).unwrap();
        assert_eq!(download_dir(), chosen);

        let data = tmp.path().join("cache");
        std::fs::create_dir_all(data.join("sub")).unwrap();
        std::fs::write(data.join("a"), [0u8; 100]).unwrap();
        std::fs::write(data.join("sub/b"), [0u8; 50]).unwrap();
        assert_eq!(dir_size(&data), 150);
        assert_eq!(dir_size(&tmp.path().join("missing")), 0);
    }
}
