//! Fake command-line tools and a fake sysfs tree for tests.
//!
//! The fakes copy the output formats in the libimobiledevice 1.3.0 and libirecovery
//! 1.0.0 sources. The device values are made up.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::core::process::Tools;

pub const UDID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const ECID: u64 = 0x1A2B3C4D5E6F;
pub const RECOVERY: &str = "CPID:8011 CPRV:10 CPFM:03 SCEP:01 BDID:04 ECID:00001A2B3C4D5E6F \
     IBFL:3D SRNM:[TESTSERIAL]\n";
pub const DFU: &str = "CPID:8010 CPRV:11 CPFM:03 SCEP:01 BDID:08 ECID:0000000000ABCDEF \
     IBFL:3C SRTG:[iBoot-2696.0.0.1.33] PWND:[checkm8]\n";

const INFO: &str = "<plist version=\"1.0\"><dict>
<key>ActivationState</key><string>Activated</string>
<key>BuildVersion</key><string>21H16</string>
<key>DeviceName</key><string>Test &lt;b&gt;iPad&lt;/b&gt;</string>
<key>HardwareModel</key><string>J207AP</string>
<key>ProductType</key><string>iPad7,3</string>
<key>ProductVersion</key><string>17.7</string>
<key>SerialNumber</key><string>TESTSERIAL</string>
<key>UniqueChipID</key><integer>28772997619311</integer>
</dict></plist>";
const BASIC: &str = "<plist version=\"1.0\"><dict>
<key>ProductType</key><string>iPad7,3</string>
</dict></plist>";
const LEVEL: &str = "<plist version=\"1.0\"><dict>
<key>BatteryCurrentCapacity</key><integer>81</integer>
<key>BatteryIsCharging</key><true/>
</dict></plist>";
const REGISTRY: &str = "<plist version=\"1.0\"><dict><key>IORegistry</key><dict>
<key>CycleCount</key><integer>321</integer>
<key>DesignCapacity</key><integer>8000</integer>
<key>MaxCapacity</key><integer>100</integer>
<key>NominalChargeCapacity</key><integer>7000</integer>
</dict></dict></plist>";

/// Shell-script stand-ins that record how they were called.
pub struct FakeTools {
    directory: tempfile::TempDir,
}

impl FakeTools {
    pub fn new() -> Self {
        let fake = Self {
            directory: tempfile::tempdir().unwrap(),
        };
        for (name, text) in [
            ("info", INFO),
            ("basic", BASIC),
            ("level", LEVEL),
            ("registry", REGISTRY),
        ] {
            fs::write(fake.path().join(format!("{name}.plist")), text).unwrap();
        }
        fake.write("idevice_id", &format!("echo {UDID}"));
        fake.write(
            "ideviceenterrecovery",
            "echo 'Device is successfully switching...'",
        );
        fake.write("irecovery", "");
        fake.write("idevicediagnostics", r#"cat "$dir/registry.plist""#);
        fake.pair();
        fake
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    pub fn tools(&self) -> Tools {
        Tools::in_directory(self.path())
    }

    /// Replace a tool. A child process writes the file: if this process did, a tool
    /// started by another test could inherit it open for writing, and running it fails.
    pub fn write(&self, name: &str, body: &str) {
        let script = format!(
            "#!/bin/sh\ndir='{}'\necho \"{name} $*\" >> \"$dir/calls.log\"\n{body}\n",
            self.path().display()
        );
        let mut writer = Command::new("sh")
            .args([
                "-c",
                r#"cat > "$0.new" && chmod +x "$0.new" && mv "$0.new" "$0""#,
            ])
            .arg(self.path().join(name))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
    }

    pub fn pair(&self) {
        self.write(
            "ideviceinfo",
            r#"case "$*" in *battery*) cat "$dir/level.plist";; *) cat "$dir/info.plist";; esac"#,
        );
    }

    /// A full session fails; a simple one still returns the basics.
    pub fn fail_pairing(&self, message: &str) {
        self.write(
            "ideviceinfo",
            &format!(
                r#"case "$*" in *-s*) cat "$dir/basic.plist";;
                *) echo 'ERROR: Could not connect to lockdownd: {message}' >&2; exit 255;; esac"#
            ),
        );
    }

    pub fn calls(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.path().join("calls.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.split(' ').next() == Some(name))
            .map(str::to_string)
            .collect()
    }
}

pub fn add_usb(root: &Path, name: &str, product: &str, serial: &str) {
    let path = root.join(name);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("serial"), serial).unwrap();
    fs::write(path.join("idVendor"), "05ac\n").unwrap();
    fs::write(path.join("idProduct"), format!("{product}\n")).unwrap();
}
