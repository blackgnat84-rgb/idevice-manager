//! Saved SHSH blobs, kept in `~/.local/share/idevice-manager/blobs/<ECID>/`.
//!
//! The folder is the index: each file is read again when listed, so nothing can drift.

use std::path::{Path, PathBuf};

use super::files::read_blob;
use super::runner::data_dir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedBlob {
    pub path: PathBuf,
    pub ecid: u64,
    pub version: Option<String>,
    pub build: Option<String>,
    pub generator: Option<String>,
}

pub fn vault_dir() -> PathBuf {
    data_dir().join("blobs")
}

/// Read a blob and what its file name says. tsschecker names blobs
/// `<ECID>_<model>_<board>_<version>-<build>_<apnonce>.shsh2` and Legacy iOS Kit
/// `<ECID>-<model>-<version>-<build>.shsh2`; 32-bit tickets do not contain the ECID.
pub fn describe(path: &Path) -> Result<SavedBlob, String> {
    let blob = read_blob(path)?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let words: Vec<&str> = stem.split(['_', '-']).collect();
    let version = words.iter().find(|w| is_version(w)).map(|w| w.to_string());
    let build = words.iter().find(|w| is_build(w)).map(|w| w.to_string());
    let named_ecid = words.first().and_then(|w| {
        let hex = w.strip_prefix("0x").or(w.strip_prefix("0X"));
        match hex {
            Some(hex) => u64::from_str_radix(hex, 16).ok(),
            None if w.len() >= 10 => w.parse().ok(),
            None => None,
        }
    });
    let ecid = blob.ecid.or(named_ecid).ok_or_else(|| {
        "This blob does not say which device it is for. Name the file starting with the \
         device's ECID, such as 1234567890123-iPad2,7-8.4.1.shsh2."
            .to_string()
    })?;
    Ok(SavedBlob {
        path: path.to_owned(),
        ecid,
        version,
        build,
        generator: blob.generator,
    })
}

fn is_version(word: &str) -> bool {
    let parts: Vec<&str> = word.split('.').collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Such as 12H321, 21H16 or 14A5261v.
fn is_build(word: &str) -> bool {
    let digits = word.chars().take_while(char::is_ascii_digit).count();
    let rest = &word[digits..];
    let mut chars = rest.chars();
    (1..=2).contains(&digits) && chars.next().is_some_and(|c| c.is_ascii_uppercase()) && {
        let tail: String = chars.collect();
        let numbers = tail.trim_end_matches(|c: char| c.is_ascii_lowercase());
        !numbers.is_empty() && numbers.len() <= 4 && numbers.chars().all(|c| c.is_ascii_digit())
    }
}

/// Copy a blob into the vault, under its device's ECID.
pub fn import(vault: &Path, file: &Path) -> Result<SavedBlob, String> {
    let blob = describe(file)?;
    let dir = vault.join(format!("{:X}", blob.ecid));
    let target = dir.join(file.file_name().ok_or("The file has no name")?);
    if target.exists() {
        return Err(format!("{} is already in the vault", target.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    std::fs::copy(file, &target).map_err(|e| format!("Cannot copy the blob: {e}"))?;
    Ok(SavedBlob { path: target, ..blob })
}

/// Every readable blob in the vault, newest version first.
pub fn list(vault: &Path) -> Vec<SavedBlob> {
    let mut blobs: Vec<SavedBlob> = std::fs::read_dir(vault)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|device| {
            std::fs::read_dir(device.path())
                .into_iter()
                .flatten()
                .flatten()
        })
        .filter_map(|file| describe(&file.path()).ok())
        .collect();
    blobs.sort_by(|a, b| {
        let key = |b: &SavedBlob| b.version.as_deref().map(super::version);
        a.ecid.cmp(&b.ecid).then(key(b).cmp(&key(a)))
    });
    blobs
}

#[cfg(test)]
mod tests {
    use super::super::files::tests::write_blob;
    use super::*;

    #[test]
    fn lists_blobs_newest_first_with_names_read() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path();
        let ecid = std::path::Path::new("1A2B3C4D5E6F");
        std::fs::create_dir_all(vault.join(ecid)).unwrap();
        write_blob(
            &vault.join(ecid).join("1A2B3C4D5E6F_iPhone9,1_d10ap_14.0-18A373_abcd.shsh2"),
            0x1A2B3C4D5E6F,
            "0x1111111111111111",
        );
        write_blob(
            &vault.join(ecid).join("x-iPhone9,1-12.4-16G77.shsh2"),
            0x1A2B3C4D5E6F,
            "0x1",
        );
        let saved = describe(&vault.join(ecid).join("x-iPhone9,1-12.4-16G77.shsh2")).unwrap();
        assert_eq!((saved.version.as_deref(), saved.build.as_deref()), (Some("12.4"), Some("16G77")));
        let versions: Vec<_> = list(vault).into_iter().map(|b| b.version.unwrap()).collect();
        assert_eq!(versions, ["14.0", "12.4"]);
    }

    #[test]
    fn import_copies_into_the_ecid_folder() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("x-iPhone9,1-14.0-18A373.shsh2");
        write_blob(&src, 0x1A2B3C4D5E6F, "0x1");
        let vault = dir.path().join("vault");
        let saved = import(&vault, &src).unwrap();
        assert!(saved.path.starts_with(vault.join("1A2B3C4D5E6F")));
        assert_eq!(saved.build.as_deref(), Some("18A373"));
        assert!(import(&vault, &src).unwrap_err().contains("already"));
        assert_eq!(list(&vault).len(), 1);
    }

    #[test]
    fn builds_and_versions() {
        assert!(is_build("12H321") && is_build("21H16") && is_build("14A5261v"));
        assert!(!is_build("iPhone9,1") && !is_build("d10ap") && !is_build("8.4.1"));
        assert!(is_version("8.4.1") && !is_version("8") && !is_version("1A2B"));
    }
}
