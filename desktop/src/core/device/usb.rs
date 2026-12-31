//! Find devices in recovery and DFU mode.
//!
//! On Linux this reads sysfs, which never opens the device, so it cannot disturb a
//! restore and sees every device at once. Elsewhere `irecovery -q` has to do, which
//! opens the device and reports only the first one.

use std::fs;
use std::path::Path;
use std::time::Duration;

use super::parse::{device_from_iboot, irecovery_query, usb_serial};
use super::{Device, Mode};
use crate::core::process::{Error, Tools};

pub const SYSFS_USB: &str = "/sys/bus/usb/devices";
const APPLE: u16 = 0x05AC;

#[derive(Clone, Debug, Default)]
pub struct UsbScan {
    pub devices: Vec<Device>,
    /// Something is attached that usbmuxd should list.
    pub normal_present: bool,
}

pub fn scan_sysfs(root: &Path) -> UsbScan {
    let mut scan = UsbScan::default();
    let Ok(entries) = fs::read_dir(root) else {
        return scan;
    };
    let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        // Interface entries have no IDs, and a device can vanish while it is read.
        let id = |file: &str| {
            let text = fs::read_to_string(path.join(file)).ok()?;
            u16::from_str_radix(text.trim(), 16).ok()
        };
        if id("idVendor") != Some(APPLE) {
            continue;
        }
        let mode = match id("idProduct") {
            // From libirecovery.h.
            Some(0x1222) => Mode::Wtf,
            Some(0x1227) => Mode::Dfu,
            Some(0x1280..=0x1283) => Mode::Recovery,
            // The IDs that usbmuxd's udev rule matches for devices running iOS.
            Some(0x1290..=0x12AF | 0x8600) => {
                scan.normal_present = true;
                continue;
            }
            _ => continue,
        };
        let Ok(serial) = fs::read(path.join("serial")) else {
            continue;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        scan.devices.push(device_from_iboot(
            mode,
            usb_serial(&String::from_utf8_lossy(&serial)),
            format!("usb:{name}"),
        ));
    }
    scan
}

pub async fn scan_irecovery(tools: &Tools) -> Result<UsbScan, Error> {
    // It connects at once if it can, then retries for 6 seconds. Skip the retries.
    let output = tools
        .run("irecovery", ["-q"], Duration::from_secs(2))
        .await?;
    let mut scan = UsbScan::default();
    if output.ok() {
        let fields = irecovery_query(&output.stdout);
        let mode = [Mode::Recovery, Mode::Dfu, Mode::Wtf]
            .into_iter()
            .find(|mode| fields.get("MODE").is_some_and(|name| name == mode.label()));
        if let Some(mode) = mode {
            scan.devices
                .push(device_from_iboot(mode, fields, "usb:irecovery".into()));
        }
    }
    Ok(scan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::device::fakes::{DFU, RECOVERY, add_usb};

    #[test]
    fn sysfs_finds_every_device() {
        let root = tempfile::tempdir().unwrap();
        add_usb(root.path(), "1-1", "1281", RECOVERY);
        add_usb(root.path(), "1-2", "1227", DFU);
        fs::create_dir(root.path().join("1-1:1.0")).unwrap();
        let scan = scan_sysfs(root.path());
        assert!(!scan.normal_present);
        let [recovery, dfu] = &scan.devices[..] else {
            panic!("{scan:?}")
        };
        assert_eq!(recovery.mode, Mode::Recovery);
        assert_eq!(recovery.hardware_model.as_deref(), Some("J207AP"));
        assert_eq!(recovery.serial.as_deref(), Some("TESTSERIAL"));
        assert_eq!(dfu.pwned.as_deref(), Some("checkm8"));

        add_usb(root.path(), "1-3", "12ab", "x");
        assert!(scan_sysfs(root.path()).normal_present);
        assert!(scan_sysfs(Path::new("/nonexistent")).devices.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn irecovery_query() {
        let fake = crate::core::device::fakes::FakeTools::new();
        fake.write(
            "irecovery",
            "printf 'CPID: 0x8011\\nBDID: 0x04\\nECID: 0x1a2b\\nSRTG: N/A\\nMODE: Recovery\\n'",
        );
        let scan = scan_irecovery(&fake.tools()).await.unwrap();
        assert_eq!(scan.devices[0].product_type.as_deref(), Some("iPad7,3"));
        assert_eq!(scan.devices[0].ecid, Some(0x1a2b));
        fake.write("irecovery", "echo 'ERROR: Unable to connect' >&2; exit 255");
        assert!(
            scan_irecovery(&fake.tools())
                .await
                .unwrap()
                .devices
                .is_empty()
        );
    }
}
