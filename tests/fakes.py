"""Fake command-line tools and a fake sysfs tree.

The fakes copy the output formats in the libimobiledevice 1.3.0, libirecovery 1.0.0
and idevicerestore 1.0.0 sources. The device values are made up.
"""

import plistlib
import time

UDID = "a" * 40
ECID = 0x1A2B3C4D5E6F
INFO = {
    "UniqueChipID": ECID,
    "ProductType": "iPad7,3",
    "HardwareModel": "J207AP",
    "DeviceName": "Test <b>iPad</b>",
    "SerialNumber": "TESTSERIAL",
    "ProductVersion": "17.7",
    "BuildVersion": "21H16",
    "ActivationState": "Activated",
}
SMART_BATTERY = {
    "IORegistry": {
        "DesignCapacity": 8000,
        "NominalChargeCapacity": 7000,
        "MaxCapacity": 100,
        "CycleCount": 321,
    }
}
RECOVERY = (
    "CPID:8011 CPRV:10 CPFM:03 SCEP:01 BDID:04 ECID:00001A2B3C4D5E6F IBFL:3D SRNM:[TESTSERIAL]\n"
)
DFU = (
    "CPID:8010 CPRV:11 CPFM:03 SCEP:01 BDID:08 ECID:0000000000ABCDEF IBFL:3C "
    "SRTG:[iBoot-2696.0.0.1.33] PWND:[checkm8]\n"
)


class FakeTools:
    """Shell-script stand-ins that log how they were called."""

    def __init__(self, path):
        self.path = path
        self.log = path / "calls.log"
        self.write("idevice_id", f"echo {UDID}")
        self.write("ideviceenterrecovery", "echo 'Device is successfully switching...'")
        self.write("irecovery", "")
        (path / "battery.plist").write_bytes(plistlib.dumps(SMART_BATTERY))
        self.write("idevicediagnostics", f'cat "{path}/battery.plist"')
        (path / "level.plist").write_bytes(
            plistlib.dumps({"BatteryCurrentCapacity": 81, "BatteryIsCharging": True})
        )
        (path / "info.plist").write_bytes(plistlib.dumps(INFO))
        self.pair()

    def write(self, name, body):
        tool = self.path / name
        temporary = self.path / f"{name}.new"  # never edit a script while it runs
        temporary.write_text(f'#!/bin/sh\necho "{name} $*" >> "{self.log}"\n{body}\n')
        temporary.chmod(0o755)
        temporary.replace(tool)

    def pair(self):
        p = self.path
        self.write(
            "ideviceinfo",
            f'case "$*" in *battery*) cat "{p}/level.plist";; *) cat "{p}/info.plist";; esac',
        )

    def fail_pairing(self, message):
        """A full session fails; a simple one still returns the basics."""
        (self.path / "basic.plist").write_bytes(plistlib.dumps({"ProductType": "iPad7,3"}))
        self.write(
            "ideviceinfo",
            f'case "$*" in *-s*) cat "{self.path}/basic.plist";; '
            f"*) echo 'ERROR: Could not connect to lockdownd: {message}' >&2; exit 255;; esac",
        )

    def calls(self, name):
        lines = self.log.read_text().splitlines() if self.log.exists() else []
        return [line for line in lines if line.startswith(name + " ")]


def add_usb(root, name, product, serial="", vendor="05ac"):
    path = root / name
    path.mkdir(parents=True)
    (path / "idVendor").write_text(vendor + "\n")
    (path / "idProduct").write_text(product + "\n")
    (path / "serial").write_text(serial)


def wait_for(condition, timeout=5):
    end = time.monotonic() + timeout
    while not condition():
        assert time.monotonic() < end, "timed out"
        time.sleep(0.01)
