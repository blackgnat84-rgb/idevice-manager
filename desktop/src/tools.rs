//! The tools listed in the sidebar.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    DeviceInfo,
    Diagnostics,
    Downloader,
    Restore,
    Ramdisk,
    Blobs,
}

pub const SECTIONS: &[(&str, &[Tool])] = &[
    ("OVERVIEW", &[Tool::DeviceInfo, Tool::Diagnostics]),
    ("FIRMWARE", &[Tool::Downloader, Tool::Restore]),
    ("JAILBREAK & LOW-LEVEL", &[Tool::Ramdisk, Tool::Blobs]),
];

impl Tool {
    /// All tools in sidebar order, which is also the order of the Ctrl+number shortcuts.
    pub fn all() -> impl Iterator<Item = Tool> {
        SECTIONS.iter().flat_map(|(_, tools)| tools.iter().copied())
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::DeviceInfo => "Device Info",
            Tool::Diagnostics => "Diagnostics & Logs",
            Tool::Downloader => "IPSW Downloader",
            Tool::Restore => "Restore / Flash",
            Tool::Ramdisk => "SSH Ramdisk",
            Tool::Blobs => "SHSH Blobs",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Tool::DeviceInfo => "icons/info.svg",
            Tool::Diagnostics => "icons/pulse.svg",
            Tool::Downloader => "icons/download.svg",
            Tool::Restore => "icons/flash.svg",
            Tool::Ramdisk => "icons/terminal.svg",
            Tool::Blobs => "icons/key.svg",
        }
    }

    pub fn built(self) -> bool {
        matches!(self, Tool::DeviceInfo | Tool::Downloader | Tool::Restore)
    }

    /// What the placeholder view says until the tool is built.
    pub fn placeholder(self) -> &'static str {
        match self {
            Tool::DeviceInfo => "",
            Tool::Diagnostics => "Diagnostic details and logs from the selected device.",
            Tool::Downloader => {
                "Signed and unsigned firmware for any model, with verified downloads."
            }
            Tool::Restore => "Update, erase or custom restore from an IPSW file.",
            Tool::Ramdisk => "Boot a ramdisk on a device in pwned DFU mode and connect over SSH.",
            Tool::Blobs => "Saved SHSH blobs and the devices they belong to.",
        }
    }
}
