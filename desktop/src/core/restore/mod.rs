//! Restoring firmware: which methods fit a device, checking the files, and running the
//! tools.

mod compatibility;
mod files;
mod ramdisk;
mod runner;
mod vault;

pub use compatibility::{Advice, Backend, Chip, Generation, Method, RestoreAdvisor};
pub use files::{Blob, Ipsw, newest_ipsw, read_blob, read_ipsw};
pub use ramdisk::{Exploit, RamdiskFiles, boot_stage, can_pwn};
pub use runner::{Job, Report, Request, Stage, prepare};
pub use vault::{SavedBlob, import, list, vault_dir};

/// "10.3.3" as [10, 3, 3], for comparing versions.
pub fn version(text: &str) -> Vec<u32> {
    let mut numbers = Vec::new();
    for part in text.split('.') {
        let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let Ok(number) = part[..digits].parse() else {
            break;
        };
        numbers.push(number);
        if digits < part.len() {
            break; // "0b4"
        }
    }
    numbers
}

#[cfg(test)]
pub fn write_test_ipsw(path: &std::path::Path, product: &str, version: &str) {
    files::tests::write_ipsw(path, product, version, &["Erase", "Update"]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_compare_by_number() {
        assert_eq!(super::version("10.3.3"), [10, 3, 3]);
        assert_eq!(super::version("14.0b4"), [14, 0]);
        assert!(super::version("10.10") > super::version("10.9.9"));
    }
}
