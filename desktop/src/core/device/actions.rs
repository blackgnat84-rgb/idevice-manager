//! Commands that restart a device or change its mode.

use std::time::Duration;

use super::{Access, Device, Mode};
use crate::core::process::Tools;

const LIMIT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    EnterRecovery,
    ExitRecovery,
    Reboot,
    ShutDown,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::EnterRecovery => "Enter Recovery",
            Action::ExitRecovery => "Exit Recovery",
            Action::Reboot => "Reboot",
            Action::ShutDown => "Shut Down",
        }
    }

    pub fn allowed(self, device: &Device) -> bool {
        match self {
            // DFU has no command interface; leaving it takes a button combination.
            Action::ExitRecovery => device.mode == Mode::Recovery && device.ecid.is_some(),
            _ => {
                device.mode == Mode::Normal
                    && device.access == Access::Ready
                    && device.udid.is_some()
            }
        }
    }

    /// Why the command cannot run on this device now, for a disabled button's tooltip.
    pub fn unavailable(self, device: &Device) -> &'static str {
        match self {
            Action::ExitRecovery => "Only for a device in recovery mode",
            _ if device.mode != Mode::Normal => "Only for a device that has started normally",
            _ => "Unlock the device and tap Trust first",
        }
    }

    pub(super) async fn run(
        self,
        tools: &Tools,
        device: &Device,
        mut on_line: impl FnMut(&'static str, &str),
    ) -> Result<(), String> {
        if !self.allowed(device) {
            return Err(format!(
                "{} is not possible in the device's current state",
                self.label()
            ));
        }
        let udid = device.udid.as_deref().unwrap_or_default();
        let ecid = format!("0x{:X}", device.ecid.unwrap_or_default());
        let (tool, args) = match self {
            Action::EnterRecovery => ("ideviceenterrecovery", vec![udid]),
            Action::ExitRecovery => ("irecovery", vec!["-i", &ecid, "-n"]),
            Action::Reboot => ("idevicediagnostics", vec!["-u", udid, "restart"]),
            Action::ShutDown => ("idevicediagnostics", vec!["-u", udid, "shutdown"]),
        };
        // People paste logs into bug reports, so leave the identifiers out.
        let shown: Vec<_> = args
            .iter()
            .map(|&arg| match arg {
                _ if arg == udid => "<udid>",
                _ if arg == ecid => "<ecid>",
                _ => arg,
            })
            .collect();
        let shown = shown.join(" ");
        on_line(tool, &format!("$ {tool} {shown}"));
        let output = tools
            .run_streaming(tool, args, LIMIT, |line| on_line(tool, line))
            .await
            .map_err(|error| error.to_string())?;
        if !output.ok() {
            return Err(output.failure());
        }
        // ideviceenterrecovery exits 0 and prints a success line even after a failure.
        let refused = |line: &String| line.contains("Failed to enter recovery");
        if output.stdout.iter().chain(&output.stderr).any(refused) {
            return Err("The device refused to enter recovery mode".into());
        }
        Ok(())
    }
}
