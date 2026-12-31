//! Application state shared by the views. Nothing here draws anything.

use std::collections::VecDeque;

use gpui::{Rgba, SharedString};

use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Recovery,
    Dfu,
    PwnedDfu,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "Normal",
            Mode::Recovery => "Recovery",
            Mode::Dfu => "DFU",
            Mode::PwnedDfu => "Pwned DFU",
        }
    }

    pub fn color(self) -> Rgba {
        match self {
            Mode::Normal => theme::green(),
            Mode::Recovery => theme::amber(),
            Mode::Dfu => theme::blue(),
            Mode::PwnedDfu => theme::purple(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Device {
    pub name: SharedString,
    pub product_type: SharedString,
    pub mode: Mode,
}

/// Connected devices and the one the tools act on.
#[derive(Default)]
pub struct Devices {
    list: Vec<Device>,
    selected: usize,
}

impl Devices {
    /// Made-up devices for trying the interface without hardware.
    pub fn demo() -> Self {
        let device = |name: &'static str, product_type: &'static str, mode| Device {
            name: name.into(),
            product_type: product_type.into(),
            mode,
        };
        Self {
            list: vec![
                device("Demo iPad", "iPad7,3", Mode::Normal),
                device("Demo iPhone", "iPhone9,1", Mode::PwnedDfu),
                device("Demo iPad mini", "iPad2,7", Mode::Recovery),
                device("Demo iPhone 5s", "iPhone6,1", Mode::Dfu),
            ],
            selected: 0,
        }
    }

    pub fn list(&self) -> &[Device] {
        &self.list
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn selected(&self) -> Option<&Device> {
        self.list.get(self.selected)
    }

    pub fn select(&mut self, index: usize) {
        if index < self.list.len() {
            self.selected = index;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub source: SharedString,
    pub text: SharedString,
}

/// Output of the command-line tools, limited to the most recent lines.
#[derive(Default)]
pub struct Log {
    lines: VecDeque<LogLine>,
}

impl Log {
    pub const CAPACITY: usize = 5000;

    pub fn push(&mut self, source: impl Into<SharedString>, text: impl Into<SharedString>) {
        if self.lines.len() == Self::CAPACITY {
            self.lines.pop_front();
        }
        self.lines.push_back(LogLine {
            source: source.into(),
            text: text.into(),
        });
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn get(&self, index: usize) -> Option<&LogLine> {
        self.lines.get(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_keeps_the_newest_lines() {
        let mut log = Log::default();
        for i in 0..Log::CAPACITY + 3 {
            log.push("test", i.to_string());
        }
        assert_eq!(log.len(), Log::CAPACITY);
        assert_eq!(log.get(0).unwrap().text, "3");
    }

    #[test]
    fn selecting_a_missing_device_changes_nothing() {
        let mut devices = Devices::demo();
        devices.select(1);
        devices.select(99);
        assert_eq!(devices.selected_index(), 1);
        assert!(Devices::default().selected().is_none());
    }
}
