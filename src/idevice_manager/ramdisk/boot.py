"""Boot a ramdisk on a device in pwned DFU mode. Blocking: use a worker thread."""

from __future__ import annotations

import re
import threading
import time
from collections.abc import Callable, Mapping
from pathlib import Path

from ..core.process import ProcessManager, ProcessResult
from ..core.tools import find_tool
from ..devices.info import Device, Mode
from ..devices.poller import DevicePoller
from ..devices.usb import UsbScan, scan_irecovery, scan_sysfs, uses_sysfs
from .files import Component, missing

_UPLOAD_TIMEOUT = 180
_COMMAND_TIMEOUT = 20
_RECONNECT_TIMEOUT = 20
_PERCENT = re.compile(r"\]\s*[\d.]+%$")

StepCallback = Callable[[str, float], None]  # description, fraction done


class BootError(RuntimeError):
    pass


class BootCancelled(BootError):
    pass


def readiness(device: Device | None) -> tuple[bool, str]:
    """Whether ``device`` can boot a ramdisk, and what to tell the user."""
    if device is None:
        return False, "No device connected"
    if device.mode is Mode.DFU:
        if device.pwned:
            return True, f"Ready: pwned DFU ({device.pwned})"
        return False, "DFU, but not pwned. Run a tool such as gaster or ipwndfu first"
    return False, f"{device.mode.value} mode. Put the device in DFU mode and exploit it first"


class RamdiskBooter:
    def __init__(
        self,
        processes: ProcessManager,
        poller: DevicePoller,
        *,
        scan_usb: Callable[[], UsbScan] | None = None,
        settle: float = 2.0,
    ) -> None:
        self._processes = processes
        self._poller = poller
        self._scan_usb = scan_usb or (
            scan_sysfs if uses_sysfs() else lambda: scan_irecovery(self._scan_run)
        )
        self._settle = settle  # time for the device to drop off USB after a stage

    def boot(
        self,
        device: Device,
        files: Mapping[Component, Path],
        *,
        on_step: StepCallback | None = None,
        on_log: Callable[[str], None] | None = None,
        cancel: threading.Event | None = None,
    ) -> None:
        ready, reason = readiness(device)
        if not ready:
            raise BootError(reason)
        if device.ecid is None:
            raise BootError("the device's ECID is unknown, so it cannot be targeted safely")
        if absent := missing(files):
            raise BootError("missing files: " + ", ".join(c.value for c in absent))
        for path in files.values():
            if not path.is_file():
                raise BootError(f"file not found: {path}")
        with self._poller.exclusive():
            run = _BootRun(self, device, on_step, on_log, cancel or threading.Event())
            run.execute(files)

    def _scan_run(self, tool: str, *args: str, timeout: float) -> ProcessResult:
        return self._processes.run([find_tool(tool), *args], timeout=timeout)


class _BootRun:
    """One pass through the sequence idevicerestore uses for the same stages."""

    def __init__(
        self,
        booter: RamdiskBooter,
        device: Device,
        on_step: StepCallback | None,
        on_log: Callable[[str], None] | None,
        cancel: threading.Event,
    ) -> None:
        self._booter = booter
        self._device = device
        self._on_step = on_step
        self._on_log = on_log
        self._cancel = cancel

    def execute(self, files: Mapping[Component, Path]) -> None:
        self._step("Sending iBSS", 0.0)
        self._send(files[Component.IBSS])
        mode = self._wait_for({Mode.DFU, Mode.RECOVERY}, "iBSS")

        self._step("Sending iBEC", 0.15)
        self._send(files[Component.IBEC])
        if mode is Mode.RECOVERY:
            # In DFU the upload starts iBEC by itself.
            self._command("go")
        self._wait_for({Mode.RECOVERY}, "iBEC")

        stages = [
            (Component.TRUSTCACHE, "firmware", 0.35),
            (Component.RAMDISK, "ramdisk", 0.40),
            (Component.DEVICE_TREE, "devicetree", 0.75),
            (Component.KERNELCACHE, "bootx", 0.80),
        ]
        for component, command, fraction in stages:
            if component in files:
                self._step(f"Sending {component.value}", fraction)
                self._send(files[component])
                self._command(command)
        self._step("Boot command sent", 1.0)

    def _step(self, text: str, fraction: float) -> None:
        if self._cancel.is_set():
            raise BootCancelled("the boot was stopped. Force restart the device to start over")
        if self._on_step:
            self._on_step(text, fraction)

    def _irecovery(self, *args: str, timeout: float) -> ProcessResult:
        argv = [find_tool("irecovery"), "-i", str(self._device.ecid_hex), "-v", *args]
        if self._on_log:
            self._on_log("$ " + " ".join(argv))

        def handle_line(_stream: str, line: str) -> None:
            if self._on_log and not _PERCENT.search(line):
                self._on_log(line)

        result = self._booter._processes.run(
            argv, timeout=timeout, cancel_event=self._cancel, on_line=handle_line
        )
        if result.cancelled:
            raise BootCancelled("the boot was stopped. Force restart the device to start over")
        if result.timed_out:
            raise BootError("the device stopped responding")
        if not result.ok:
            detail = next((x for x in result.stderr if "ERROR" in x), "irecovery failed")
            raise BootError(detail.removeprefix("ERROR: "))
        return result

    def _send(self, path: Path) -> None:
        result = self._irecovery("-f", str(path), timeout=_UPLOAD_TIMEOUT)
        # It exits 0 even if the upload failed. Only -v reveals the outcome.
        if not any("completed successfully" in line for line in result.stderr):
            detail = result.stderr[-1] if result.stderr else "no confirmation from irecovery"
            raise BootError(f"sending {path.name} failed: {detail}")

    def _command(self, command: str) -> None:
        self._irecovery("-c", command, timeout=_COMMAND_TIMEOUT)

    def _wait_for(self, modes: set[Mode], stage: str) -> Mode:
        self._cancel.wait(self._booter._settle)
        deadline = time.monotonic() + _RECONNECT_TIMEOUT
        while time.monotonic() < deadline and not self._cancel.is_set():
            for found in self._booter._scan_usb().devices:
                if found.ecid == self._device.ecid and found.mode in modes:
                    return found.mode
            self._cancel.wait(0.5)
        if self._cancel.is_set():
            raise BootCancelled("the boot was stopped. Force restart the device to start over")
        raise BootError(
            f"the device did not come back after {stage}. The file may be unpatched "
            "or made for another model"
        )
