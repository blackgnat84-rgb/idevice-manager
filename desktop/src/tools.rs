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
            Tool::Diagnostics => "Tools",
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
}
