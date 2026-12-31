"""Device detection against fake tools and a fake sysfs tree.

The fakes copy the output formats in the libimobiledevice 1.3.0 and libirecovery
1.0.0 sources. The device values are made up.
"""

import os
import plistlib
import threading
import time

import pytest

from idevice_manager.core.process import ProcessError, ProcessManager
from idevice_manager.devices import actions, usb
from idevice_manager.devices.info import (
    Access,
    Battery,
    Mode,
    access_from_error,
    known_models,
    lookup_board,
    parse_battery,
    parse_plist,
)
from idevice_manager.devices.poller import DevicePoller
from idevice_manager.devices.usb import UsbScan, scan_irecovery, scan_sysfs

pytestmark = pytest.mark.skipif(os.name == "nt", reason="fake tools are shell scripts")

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


@pytest.fixture
def tools(tmp_path, monkeypatch):
    directory = tmp_path / "tools"
    directory.mkdir()
    monkeypatch.setenv("IDM_TOOLS_DIR", str(directory))
    return FakeTools(directory)


@pytest.fixture
def make_poller():
    pollers = []

    def make(*args, **kwargs):
        kwargs.setdefault("scan_usb", UsbScan)
        kwargs.setdefault("interval", 0.05)
        pollers.append(DevicePoller(ProcessManager(), *args, **kwargs))
        return pollers[-1]

    yield make
    for p in pollers:
        p.stop()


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


# -- parsers


@pytest.mark.parametrize(
    ("message", "access"),
    [
        ("Password protected (-17)", Access.LOCKED),
        ("User denied pairing (-18)", Access.TRUST_DENIED),
        ("Pairing dialog response pending (-19)", Access.TRUST_PENDING),
        ("SSL error (-5)", Access.ERROR),
        ("", Access.ERROR),
    ],
)
def test_access_from_error(message, access):
    assert access_from_error(f"ERROR: Could not connect to lockdownd: {message}") is access


@pytest.mark.parametrize("lines", [(), ("ERROR: No device found!",), ("<plist><dict>",)])
def test_parse_plist_rejects_other_output(lines):
    assert parse_plist(lines) == {}


def test_battery_health():
    level = {"BatteryCurrentCapacity": 81, "BatteryIsCharging": False}
    assert parse_battery(level, SMART_BATTERY) == Battery(81, False, 88, 321)
    nested = {"IORegistry": {"BatteryData": {"DesignCapacity": 100, "CycleCount": 5}}}
    assert parse_battery({}, nested) == Battery(cycles=5)
    # MaxCapacity alone would wrongly suggest a perfect battery.
    flat = {"IORegistry": {"DesignCapacity": 100, "MaxCapacity": 100}}
    assert parse_battery({}, flat) is None


def test_model_table():
    assert lookup_board(0x8010, 0x08) == ("iPhone9,1", "D10AP")
    assert lookup_board(0x8003, 0x04) == ("iPhone8,1", "N71mAP")
    assert lookup_board(0xFFFF, 0) == (None, None)
    assert known_models()["iPad2,7"] == "iPad mini (Global)"


# -- recovery and DFU


def test_sysfs_finds_every_device(tmp_path):
    add_usb(tmp_path, "1-1", "1281", RECOVERY)
    add_usb(tmp_path, "1-2", "1227", DFU)
    add_usb(tmp_path, "1-3", "1281", "", vendor="1234")
    (tmp_path / "1-1:1.0").mkdir()  # interfaces have no idVendor
    scan = scan_sysfs(tmp_path)
    recovery, dfu = scan.devices
    assert not scan.normal_present
    assert (recovery.mode, recovery.ecid, recovery.serial) == (Mode.RECOVERY, ECID, "TESTSERIAL")
    assert recovery.product_type == "iPad7,3"
    assert (dfu.mode, dfu.product_type, dfu.pwned) == (Mode.DFU, "iPhone9,1", "checkm8")
    assert (recovery.hardware_model, dfu.mode_label) == ("J207AP", "Pwned DFU")
    assert dfu.ecid_hex == "0xABCDEF"

    add_usb(tmp_path, "1-4", "12a8", UDID)
    assert scan_sysfs(tmp_path).normal_present
    assert scan_sysfs(tmp_path / "missing") == UsbScan()


def test_irecovery_fallback(tools, make_poller):
    output = (
        "CPID: 0x8010\nBDID: 0x08\nECID: 0x0000000000abcdef\nSRNM: N/A\nPWND: checkm8\nMODE: DFU"
    )
    tools.write("irecovery", f"printf '{output}\\n'")
    (device,) = scan_irecovery(make_poller()._run).devices
    assert (device.mode, device.ecid, device.serial) == (Mode.DFU, 0xABCDEF, None)
    assert (device.product_type, device.pwned) == ("iPhone9,1", "checkm8")

    tools.write("irecovery", "echo 'ERROR: Unable to connect to device' >&2; exit 255")
    assert scan_irecovery(make_poller()._run) == UsbScan()


# -- poller


def test_reads_a_paired_device(tools, make_poller):
    seen = []
    poller = make_poller(seen.append)
    (device,) = poller.poll_once().devices
    assert device.model_name == "iPad Pro (10.5-inch, WiFi)"
    assert (device.ecid, device.ios_version, device.activation) == (ECID, "17.7", "Activated")
    assert device.battery == Battery(81, True, 88, 321)
    # Shown at once, then filled in.
    assert [s.devices[0].access for s in seen] == [Access.LOADING, Access.READY]

    before = len(tools.calls("ideviceinfo"))
    poller.poll_once()
    assert len(seen) == 2 and len(tools.calls("ideviceinfo")) == before

    tools.write("idevice_id", "")
    assert poller.poll_once().devices == ()


def test_trust_flow(tools, make_poller, monkeypatch):
    poller = make_poller()
    tools.fail_pairing("Pairing dialog response pending (-19)")
    (device,) = poller.poll_once().devices
    assert (device.access, device.product_type) == (Access.TRUST_PENDING, "iPad7,3")

    tools.fail_pairing("User denied pairing (-18)")
    poller._read_due.clear()
    assert poller.poll_once().devices[0].access is Access.TRUST_DENIED
    # Must not prompt again by itself, however long it takes.
    calls = len(tools.calls("ideviceinfo"))
    now = time.monotonic()
    with monkeypatch.context() as patch:
        patch.setattr(time, "monotonic", lambda: now + 1e6)
        poller.poll_once()
    assert len(tools.calls("ideviceinfo")) == calls

    tools.pair()
    poller.refresh()
    assert poller.poll_once().devices[0].access is Access.READY


def test_usbmuxd_problem_is_reported_only_when_it_matters(tools, make_poller, monkeypatch):
    monkeypatch.setattr("idevice_manager.devices.poller.uses_sysfs", lambda: True)
    tools.write("idevice_id", "echo 'ERROR: Unable to retrieve device list!' >&2; exit 255")
    assert make_poller().poll_once().problem is None
    poller = make_poller(scan_usb=lambda: UsbScan(normal_present=True))
    assert "usbmuxd" in poller.poll_once().problem


def test_missing_tool_is_reported(make_poller, monkeypatch):
    monkeypatch.setenv("IDM_IDEVICE_ID", "/nonexistent")
    assert "idevice_id" in make_poller().poll_once().problem


def test_background_attach_and_detach(tools, make_poller):
    tools.write("idevice_id", "")
    poller = make_poller()
    poller.start()
    tools.write("idevice_id", f"echo {UDID}")
    wait_for(lambda: [d.access for d in poller.snapshot.devices] == [Access.READY])
    tools.write("idevice_id", "")
    wait_for(lambda: poller.snapshot.devices == ())


def test_exclusive_interrupts_a_slow_query_and_blocks_polling(tools, make_poller):
    tools.write("ideviceinfo", "sleep 30")
    poller = make_poller()
    poller.start()
    wait_for(lambda: tools.calls("ideviceinfo"))
    begin = time.monotonic()
    with poller.exclusive():
        assert time.monotonic() - begin < 2
        count = len(tools.log.read_text())
        time.sleep(0.3)
        assert len(tools.log.read_text()) == count
    tools.pair()
    wait_for(lambda: poller.snapshot.devices[0].access is Access.READY)


def test_stop_during_a_slow_query(tools, make_poller):
    tools.write("ideviceinfo", "sleep 30")
    poller = make_poller()
    poller.start()
    wait_for(lambda: tools.calls("ideviceinfo"))
    poller.stop()
    assert not poller._thread.is_alive()


# -- actions


def test_enter_recovery(tools, make_poller):
    poller = make_poller()
    (device,) = poller.poll_once().devices
    actions.enter_recovery(ProcessManager(), poller, device)
    assert tools.calls("ideviceenterrecovery") == [f"ideviceenterrecovery {UDID}"]

    tools.write(
        "ideviceenterrecovery",
        "echo 'Failed to enter recovery mode.'; "
        "echo 'Device is successfully switching to recovery mode.'",
    )
    with pytest.raises(actions.ActionError, match="refused"):
        actions.enter_recovery(ProcessManager(), poller, device)


def test_reboot_and_shut_down(tools, make_poller):
    poller = make_poller()
    (device,) = poller.poll_once().devices
    tools.write("idevicediagnostics", "echo 'Restarting device.'")
    actions.reboot(ProcessManager(), poller, device)
    actions.shut_down(ProcessManager(), poller, device)
    assert tools.calls("idevicediagnostics")[-2:] == [
        f"idevicediagnostics -u {UDID} restart",
        f"idevicediagnostics -u {UDID} shutdown",
    ]
    tools.write("idevicediagnostics", "echo 'ERROR: Failed to restart device.'; exit 1")
    with pytest.raises(ProcessError, match="Failed to restart"):
        actions.reboot(ProcessManager(), poller, device)


def test_exit_recovery_targets_the_right_device(tools, make_poller, tmp_path):
    add_usb(tmp_path / "usb", "1-1", "1281", RECOVERY)
    add_usb(tmp_path / "usb", "1-2", "1227", DFU)
    recovery, dfu = scan_sysfs(tmp_path / "usb").devices
    actions.exit_recovery(ProcessManager(), make_poller(), recovery)
    assert tools.calls("irecovery") == ["irecovery -i 0x1A2B3C4D5E6F -n"]
    with pytest.raises(actions.ActionError):
        actions.exit_recovery(ProcessManager(), make_poller(), dfu)


# -- UI


def test_device_view(tools, tmp_path, monkeypatch):
    os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
    pytest.importorskip("PyQt6.QtWidgets", exc_type=ImportError)
    from PyQt6.QtWidgets import QApplication, QMessageBox

    from idevice_manager.ui import firmware_view
    from idevice_manager.ui.app import MainWindow

    app = QApplication.instance() or QApplication([])

    def pump(condition):
        wait_for(lambda: app.processEvents() or condition())

    root = tmp_path / "usb"
    root.mkdir()
    monkeypatch.setattr("idevice_manager.devices.poller.scan_sysfs", lambda: scan_sysfs(root))
    monkeypatch.setattr("idevice_manager.devices.poller.uses_sysfs", lambda: True)
    ui_threads = []
    window = MainWindow()
    view = window.devices
    original = view._select_row
    monkeypatch.setattr(
        view, "_select_row", lambda r: (ui_threads.append(threading.current_thread()), original(r))
    )
    window.show()
    pump(lambda: view.fields["Battery"].text() == "81%, charging")
    assert view.fields["ECID (decimal)"].text() == str(ECID)
    assert view.fields["Hardware model"].text() == "J207AP"
    assert view.badge.text() == "Normal"
    assert view.reboot_button.isEnabled() and view.shutdown_button.isEnabled()
    assert window.firmware.identifier.product_type() == "iPad7,3"
    assert view.enter_button.isEnabled() and not view.exit_button.isEnabled()
    assert view.picture.isVisible() and not view.list.item(0).icon().isNull()
    if path := os.environ.get("IDM_SCREENSHOT_DEVICE"):
        window.grab().save(path)

    window.firmware.identifier.setEditText("iPhone9,1")  # must survive the mode change

    # Entering recovery: the device disappears, then returns with the same ECID.
    monkeypatch.setattr(QMessageBox, "question", lambda *a: QMessageBox.StandardButton.Yes)
    view.enter_button.click()
    pump(lambda: view.status.text().startswith("Command sent"))
    tools.write("idevice_id", "")
    pump(lambda: view.title.text() == "No device")
    add_usb(root, "1-0", "1227", DFU)
    add_usb(root, "1-1", "1281", RECOVERY)
    pump(lambda: view.list.count() == 2)
    pump(lambda: view.badge.text() == "Recovery")
    assert view.exit_button.isEnabled() and not view.enter_button.isEnabled()

    assert window.firmware.identifier.product_type() == "iPhone9,1"
    assert not view.reboot_button.isEnabled()

    requested = []
    monkeypatch.setattr(
        firmware_view.FirmwareView, "fetch", lambda s: requested.append(s.identifier.product_type())
    )
    view.firmware_button.click()
    assert requested == ["iPad7,3"]
    assert window.tabs.currentWidget() is window.firmware
    assert set(ui_threads) == {threading.main_thread()}
    window.close()
    assert not view.poller._thread.is_alive()


def test_linux_uses_sysfs(monkeypatch):
    monkeypatch.setattr("sys.platform", "linux")
    assert usb.uses_sysfs()
    monkeypatch.setattr("sys.platform", "darwin")
    assert not usb.uses_sysfs()


def test_home_button():
    pytest.importorskip("PyQt6.QtGui", exc_type=ImportError)
    from idevice_manager.ui.device_icon import has_home_button

    with_button = ["iPad2,7", "iPad7,3", "iPad12,1", "iPhone10,1", "iPhone14,6", "iPod9,1"]
    without = ["iPad8,1", "iPad13,1", "iPhone10,3", "iPhone14,5", "AppleTV5,3", ""]
    assert all(map(has_home_button, with_button))
    assert not any(map(has_home_button, without))
