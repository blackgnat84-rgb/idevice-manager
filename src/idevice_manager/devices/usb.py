"""Find devices in recovery and DFU mode.

On Linux this reads sysfs, which never opens the device, so it cannot disturb a
restore and sees every device at once. Elsewhere it falls back to ``irecovery -q``,
which opens the device and reports only the first one.
"""

from __future__ import annotations

import sys
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

from ..core.process import ProcessResult
from .info import Device, Mode, device_from_iboot, parse_irecovery_query, parse_usb_serial

SYSFS_USB = Path("/sys/bus/usb/devices")
_APPLE = 0x05AC
# Product IDs from libirecovery.h.
_MODES = {
    0x1222: Mode.WTF,
    0x1227: Mode.DFU,
    0x1280: Mode.RECOVERY,
    0x1281: Mode.RECOVERY,
    0x1282: Mode.RECOVERY,
    0x1283: Mode.RECOVERY,
}
# The IDs usbmuxd's udev rule matches for devices running iOS.
_NORMAL_IDS = {*range(0x1290, 0x12B0), 0x8600}


@dataclass(frozen=True)
class UsbScan:
    devices: tuple[Device, ...] = ()
    normal_present: bool = False  # something is attached that usbmuxd should list


def uses_sysfs() -> bool:
    return sys.platform.startswith("linux")


def scan_sysfs(root: Path = SYSFS_USB) -> UsbScan:
    devices, normal_present = [], False
    for path in sorted(root.glob("*")):
        try:
            if int((path / "idVendor").read_text(), 16) != _APPLE:
                continue
            product = int((path / "idProduct").read_text(), 16)
            if product in _NORMAL_IDS:
                normal_present = True
            elif product in _MODES:
                serial = (path / "serial").read_text(errors="replace")
                fields = parse_usb_serial(serial)
                devices.append(device_from_iboot(_MODES[product], fields, f"usb:{path.name}"))
        except (OSError, ValueError):
            continue  # an interface entry, or unplugged while reading
    return UsbScan(tuple(devices), normal_present)


def scan_irecovery(run: Callable[..., ProcessResult]) -> UsbScan:
    # It connects at once if it can, then retries for 6 seconds. Skip the retries.
    result = run("irecovery", "-q", timeout=2)
    if not result.ok:
        return UsbScan()
    fields = parse_irecovery_query(result.stdout)
    mode = next((m for m in Mode if m.value == fields.get("MODE")), None)
    if mode is None or mode is Mode.NORMAL:
        return UsbScan()
    return UsbScan((device_from_iboot(mode, fields, "usb:irecovery"),))
