//! The modes shown in the sidebar.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Device,
    Firmware,
    Restore,
    Ramdisk,
    Blobs,
    Dependencies,
}

/// The nav rows, in order, which is also the order of the Ctrl+number shortcuts.
pub const NAV: &[Tool] = &[
    Tool::Device,
    Tool::Firmware,
    Tool::Restore,
    Tool::Ramdisk,
    Tool::Blobs,
    Tool::Dependencies,
];

impl Tool {
    pub fn all() -> impl Iterator<Item = Tool> {
        NAV.iter().copied()
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Device => "Device Info",
            Tool::Firmware => "Firmware Catalog",
            Tool::Restore => "Restore Manager",
            Tool::Ramdisk => "Ramdisk Loader",
            Tool::Blobs => "SHSH Tickets",
            Tool::Dependencies => "Dependencies",
        }
    }

    /// The muted line under the page title.
    pub fn subtitle(self) -> &'static str {
        match self {
            Tool::Device => "Connected device, its details and mode commands",
            Tool::Firmware => "Signed and unsigned firmware from AppleDB, downloaded with aria2c",
            Tool::Restore => "Restore or downgrade with the method that fits the device",
            Tool::Ramdisk => "Prepare pwned DFU or kDFU and boot an SSH ramdisk",
            Tool::Blobs => "Saved SHSH blobs and the devices they belong to",
            Tool::Dependencies => "The command-line tools the app uses, and how to install them",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Tool::Device => "icons/info.svg",
            Tool::Firmware => "icons/download.svg",
            Tool::Restore => "icons/flash.svg",
            Tool::Ramdisk => "icons/terminal.svg",
            Tool::Blobs => "icons/key.svg",
            Tool::Dependencies => "icons/pulse.svg",
        }
    }
}
