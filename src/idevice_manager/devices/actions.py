"""Commands that restart a device or change its mode. Blocking: call from a worker thread."""

from __future__ import annotations

from ..core.process import ProcessManager
from ..core.tools import find_tool
from .info import Access, Device, Mode
from .poller import DevicePoller

_TIMEOUT = 20


class ActionError(RuntimeError):
    pass


def can_control(device: Device) -> bool:
    """Whether commands that need a trusted device in normal mode will work."""
    return device.mode is Mode.NORMAL and device.access is Access.READY


def can_exit_recovery(device: Device) -> bool:
    # DFU has no command interface; leaving it takes a button combination.
    return device.mode is Mode.RECOVERY and device.ecid is not None


def enter_recovery(processes: ProcessManager, poller: DevicePoller, device: Device) -> None:
    if not can_control(device) or device.udid is None:
        raise ActionError("the device must be unlocked, trusted and in normal mode")
    with poller.exclusive():
        result = processes.run(
            [find_tool("ideviceenterrecovery"), device.udid], timeout=_TIMEOUT
        ).check()
    # It exits 0 and prints a success line even after a failure.
    if any("Failed to enter recovery" in line for line in result.stdout):
        raise ActionError("the device refused to enter recovery mode")


def exit_recovery(processes: ProcessManager, poller: DevicePoller, device: Device) -> None:
    """Set auto-boot and restart. irecovery does not report whether it worked."""
    if not can_exit_recovery(device) or device.ecid_hex is None:
        raise ActionError("the device is not in recovery mode")
    with poller.exclusive():
        processes.run(
            [find_tool("irecovery"), "-i", device.ecid_hex, "-n"], timeout=_TIMEOUT
        ).check()


def reboot(processes: ProcessManager, poller: DevicePoller, device: Device) -> None:
    _diagnostics(processes, poller, device, "restart")


def shut_down(processes: ProcessManager, poller: DevicePoller, device: Device) -> None:
    _diagnostics(processes, poller, device, "shutdown")


def _diagnostics(
    processes: ProcessManager, poller: DevicePoller, device: Device, command: str
) -> None:
    if not can_control(device) or device.udid is None:
        raise ActionError("the device must be unlocked, trusted and in normal mode")
    with poller.exclusive():
        processes.run(
            [find_tool("idevicediagnostics"), "-u", device.udid, command], timeout=_TIMEOUT
        ).check()
