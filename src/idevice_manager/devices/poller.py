"""Background polling for attached devices."""

from __future__ import annotations

import logging
import threading
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import dataclass

from ..core.process import ProcessManager, ProcessResult
from ..core.tools import ToolNotFoundError, find_tool
from .info import (
    Access,
    Battery,
    Device,
    Mode,
    access_from_error,
    device_from_lockdown,
    parse_battery,
    parse_plist,
)
from .usb import UsbScan, scan_irecovery, scan_sysfs, uses_sysfs

log = logging.getLogger(__name__)

_QUERY_TIMEOUT = 10
_IRECOVERY_INTERVAL = 5
# Seconds until a device in normal mode is read again. A denied device is left
# alone, because every attempt would show the Trust prompt again.
_REREAD_AFTER = {
    Access.READY: 60,
    Access.LOCKED: 3,
    Access.TRUST_PENDING: 3,
    Access.ERROR: 10,
}


@dataclass(frozen=True)
class Snapshot:
    devices: tuple[Device, ...] = ()
    problem: str | None = None  # why some devices may be missing


class DeviceBusyError(RuntimeError):
    """Another operation already has exclusive use of the devices."""


class _Interrupted(Exception):
    """The poller was stopped or paused in the middle of a cycle."""


class DevicePoller:
    """Calls ``on_change(snapshot)`` on its own thread whenever anything changes."""

    def __init__(
        self,
        processes: ProcessManager,
        on_change: Callable[[Snapshot], None] | None = None,
        *,
        interval: float = 2,
        scan_usb: Callable[[], UsbScan] | None = None,
    ) -> None:
        self._processes = processes
        self._on_change = on_change
        self._interval = interval
        self._scan_usb = scan_usb or (scan_sysfs if uses_sysfs() else self._probe_irecovery)
        self._snapshot = Snapshot()
        self._read_due: dict[str, float] = {}  # UDID to monotonic time
        self._usb_cache: tuple[float, UsbScan] | None = None

        self._cycle_lock = threading.Lock()  # held while tools may be running
        self._exclusive_lock = threading.Lock()
        self._interrupt = threading.Event()  # cancels the tools of a cycle
        self._refresh = threading.Event()
        self._wake = threading.Event()
        self._stopped = threading.Event()
        self._thread = threading.Thread(target=self._loop, daemon=True)

    @property
    def snapshot(self) -> Snapshot:
        return self._snapshot

    def start(self) -> None:
        self._thread.start()

    def stop(self, timeout: float = 8.0) -> None:
        self._stopped.set()
        self._interrupt.set()
        self._wake.set()
        if self._thread.is_alive():
            self._thread.join(timeout)

    def refresh(self) -> None:
        """Read every device again soon, including ones that denied trust."""
        self._refresh.set()
        self._wake.set()

    @contextmanager
    def exclusive(self) -> Iterator[None]:
        """Pause polling while the caller talks to a device.

        Hold this for recovery commands, restores and ramdisk boots. Entering it
        cancels any query in progress and waits for it to stop.

        Raises :class:`DeviceBusyError` rather than waiting for another holder, so
        that a command clicked during a restore cannot run when the restore ends.
        """
        if not self._exclusive_lock.acquire(blocking=False):
            raise DeviceBusyError("another operation is using the device")
        try:
            self._interrupt.set()
            try:
                with self._cycle_lock:
                    yield
            finally:
                if not self._stopped.is_set():
                    self._interrupt.clear()
                self.refresh()
        finally:
            self._exclusive_lock.release()

    def poll_once(self) -> Snapshot:
        """Run one full cycle on the calling thread. Not for use after start()."""
        with self._cycle_lock:
            self._cycle()
        return self._snapshot

    # -- polling thread ----------------------------------------------------

    def _loop(self) -> None:
        while not self._stopped.is_set():
            self._wake.clear()
            with self._cycle_lock:
                if not self._interrupt.is_set():
                    try:
                        self._cycle()
                    except _Interrupted:
                        pass
                    except Exception as exc:
                        if not self._stopped.is_set():
                            log.exception("device polling failed")
                            problem = f"Device polling failed: {exc}"
                            self._publish(Snapshot(self._snapshot.devices, problem))
            self._wake.wait(self._interval)

    def _cycle(self) -> None:
        if self._refresh.is_set():
            self._refresh.clear()
            self._read_due.clear()
            self._usb_cache = None

        problems: list[str] = []
        try:
            usb = self._scan_usb()
        except ToolNotFoundError as exc:
            usb = UsbScan()
            problems.append(str(exc))
        udids = self._list_udids(usb, problems)

        known = {d.key: d for d in self._snapshot.devices}
        loading = {u: Device(u, Mode.NORMAL, Access.LOADING, udid=u) for u in udids}
        devices = {u: known.get(u, loading[u]) for u in udids}
        devices |= {d.key: d for d in usb.devices}
        self._read_due = {u: t for u, t in self._read_due.items() if u in devices}

        def publish() -> None:
            self._publish(Snapshot(tuple(devices.values()), "\n".join(problems) or None))

        publish()  # show new devices at once; reading them takes seconds
        for udid in udids:
            if time.monotonic() >= self._read_due.get(udid, 0):
                device = self._read_device(udid)
                devices[udid] = device
                self._read_due[udid] = time.monotonic() + _REREAD_AFTER.get(
                    device.access, float("inf")
                )
                publish()

    def _publish(self, snapshot: Snapshot) -> None:
        if snapshot == self._snapshot:
            return
        self._snapshot = snapshot
        if self._on_change:
            self._on_change(snapshot)

    def _run(self, tool: str, *args: str, timeout: float = _QUERY_TIMEOUT) -> ProcessResult:
        result = self._processes.run(
            [find_tool(tool), *args], timeout=timeout, cancel_event=self._interrupt, grace=1
        )
        if result.cancelled:
            raise _Interrupted
        return result

    def _probe_irecovery(self) -> UsbScan:
        """``irecovery -q`` opens the device, so run it less often than each cycle."""
        now = time.monotonic()
        if self._usb_cache is None or now - self._usb_cache[0] >= _IRECOVERY_INTERVAL:
            self._usb_cache = (now, scan_irecovery(self._run))
        return self._usb_cache[1]

    def _list_udids(self, usb: UsbScan, problems: list[str]) -> list[str]:
        try:
            result = self._run("idevice_id", "-l")
        except ToolNotFoundError as exc:
            problems.append(str(exc))
            return []
        if result.ok:
            return list(dict.fromkeys(line.strip() for line in result.stdout))
        # On Linux, usbmuxd normally runs only while a device is attached, so a
        # failure matters only if there is a device it should have listed.
        if usb.normal_present or not uses_sysfs():
            problems.append(
                "Cannot reach usbmuxd, so devices in normal mode are not shown. "
                "Check that the usbmuxd service (Apple Mobile Device Service on Windows) is running."
            )
        return []

    def _read_device(self, udid: str) -> Device:
        result = self._run("ideviceinfo", "-u", udid, "-x")
        values = parse_plist(result.stdout) if result.ok else {}
        if values:
            return device_from_lockdown(udid, values, battery=self._read_battery(udid))

        # ideviceinfo reports some errors on stdout.
        message = next(iter(result.stderr or result.stdout), "")
        access = access_from_error(message)
        detail = None
        if access is Access.ERROR:
            detail = "The device did not respond in time" if result.timed_out else message or None
        # An unpaired connection still reveals the basics and never prompts.
        basic = self._run("ideviceinfo", "-u", udid, "-s", "-x")
        values = parse_plist(basic.stdout) if basic.ok else {}
        return device_from_lockdown(udid, values, access, detail)

    def _read_battery(self, udid: str) -> Battery | None:
        level = self._run("ideviceinfo", "-u", udid, "-q", "com.apple.mobile.battery", "-x")
        registry: dict = {}
        try:
            for entry in ("AppleSmartBattery", "AppleARMPMUCharger"):  # newer, then older
                result = self._run("idevicediagnostics", "-u", udid, "ioregentry", entry)
                registry = parse_plist(result.stdout) if result.ok else {}
                if registry:
                    break
        except ToolNotFoundError:
            pass  # health is optional
        return parse_battery(parse_plist(level.stdout) if level.ok else {}, registry)
