"""The Restore and SSH Ramdisk tabs in the real main window, with fake tools."""

import os
import time

import pytest
from fakes import DFU, add_usb, wait_for
from test_restore import STAGES, WRITING, make_ipsw, script

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
pytest.importorskip("PyQt6.QtWidgets", exc_type=ImportError)

from PyQt6.QtWidgets import QApplication, QMessageBox

from idevice_manager.devices.usb import scan_sysfs
from idevice_manager.ramdisk.files import Component
from idevice_manager.ui.app import MainWindow

pytestmark = pytest.mark.skipif(os.name == "nt", reason="fake tools are shell scripts")


@pytest.fixture
def window(tools, tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    monkeypatch.setenv("XDG_CACHE_HOME", str(tmp_path / "cache"))
    root = tmp_path / "usb"
    root.mkdir()
    monkeypatch.setattr("idevice_manager.devices.poller.scan_sysfs", lambda: scan_sysfs(root))
    monkeypatch.setattr("idevice_manager.devices.poller.uses_sysfs", lambda: True)
    monkeypatch.setattr(QMessageBox, "question", lambda *a: QMessageBox.StandardButton.Yes)
    window = MainWindow()
    window.usb = root
    window.pump = lambda condition: wait_for(lambda: app.processEvents() or condition(), 15)
    window.show()
    yield window
    for process in window.processes.active:
        process.cancel(force=True)
    wait_for(lambda: app.processEvents() or not window.processes.active)
    window.close()


def test_restore_tab(window, tools, tmp_path, monkeypatch):
    view = window.restore
    gate = tmp_path / "gate"
    wait = f'while [ ! -e "{gate}" ]; do sleep 0.05; done\n'
    tools.write("idevicerestore", script(STAGES, WRITING, tail=wait + "echo DONE\n"))
    window.pump(lambda: "iOS 17.7" in view.target.text())
    assert not view.start_button.isEnabled()  # no file yet

    view.set_last_download(make_ipsw(tmp_path / "fw.ipsw"))
    view.last_button.click()
    view.erase_mode.setChecked(True)
    assert view.start_button.isEnabled() and not view.blob.isEnabled()

    # Declining changes nothing.
    asked = []
    monkeypatch.setattr(view, "_confirm", lambda plan: asked.append(plan))
    view.start_button.click()
    window.pump(lambda: not view.busy)
    assert asked[0].options.erase and tools.calls("idevicerestore") == []

    monkeypatch.setattr(view, "_confirm", lambda plan: True)
    view.start_button.click()
    window.pump(lambda: view._critical)
    window.pump(lambda: "Creating filesystem" in view.bar.format())
    assert "Creating filesystem (12)" in window.log.text.toPlainText()
    assert window.log.text.isVisible()
    assert not view.stop_button.isEnabled()
    assert not window.devices.enter_button.isEnabled()
    assert not window.devices.reboot_button.isEnabled()

    warned = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a: warned.append(a[2]))
    window.close()
    assert window.isVisible() and "being flashed" in warned[0]

    gate.touch()
    window.pump(lambda: not view.busy)
    assert "Restore complete" in view.status.text()
    window.pump(lambda: window.devices.reboot_button.isEnabled())


def test_restore_problem_is_shown(window, tmp_path):
    view = window.restore
    window.pump(lambda: "iOS 17.7" in view.target.text())
    view.ipsw.set_path(make_ipsw(tmp_path / "fw.ipsw", products=["iPhone9,1"]))
    view.start_button.click()
    window.pump(lambda: not view.busy)
    assert "not for iPad Pro" in view.status.text()


def test_confirmation_defaults_to_cancel(window, tmp_path, monkeypatch):
    from idevice_manager.restore.restorer import RestoreOptions, prepare

    view = window.restore
    window.pump(lambda: "iOS 17.7" in view.target.text())
    boxes = []
    monkeypatch.setattr(QMessageBox, "exec", lambda box: boxes.append(box))
    options = RestoreOptions(make_ipsw(tmp_path / "fw.ipsw"), erase=True)
    assert view._confirm(prepare(view._device, options)) is False
    (box,) = boxes
    assert "Erase" in box.text() and "permanently deleted" in box.informativeText()
    assert box.defaultButton() is box.button(QMessageBox.StandardButton.Cancel)


def test_ramdisk_tab(window, tools, tmp_path):
    view = window.ramdisk
    window.pump(lambda: "Normal mode" in view.ready_label.text())
    folder = tmp_path / "boot"
    folder.mkdir()
    for name in ("iBSS", "iBEC", "DeviceTree", "Kernelcache", "ramdisk.dmg"):
        (folder / name).touch()
    view.load_folder(folder)
    assert view.pickers[Component.RAMDISK].path() == folder / "ramdisk.dmg"
    assert not view.boot_button.isEnabled()  # normal mode

    tools.write("idevice_id", "")
    add_usb(window.usb, "1-1", "1227", DFU)
    window.pump(lambda: "Ready" in view.ready_label.text())
    assert view.boot_button.isEnabled()
    tools.write("irecovery", "echo 'Unable to upload data to device' >&2")
    view.boot_button.click()
    window.pump(lambda: not view.busy)
    assert "sending iBSS failed" in view.status.text()

    # The tunnel toggles, and notices when iproxy dies.
    tools.write("iproxy", "exec sleep 30")
    assert not view.terminal_button.isEnabled()
    view.tunnel_button.click()
    window.pump(lambda: view.terminal_button.isEnabled())
    assert view.tunnel_button.text() == "Stop SSH tunnel"
    view.tunnel_button.click()
    window.pump(lambda: not view._tunnel.running and view._tunnel_job is None)
    window.pump(lambda: view.tunnel_button.text().startswith("Start"))
    assert not view.terminal_button.isEnabled() and not view.tunnel_button.isChecked()


def test_closing_stops_a_restore_that_has_not_started_writing(window, tools, tmp_path, monkeypatch):
    view = window.restore
    tools.write("idevicerestore", script(STAGES, tail="exec sleep 30"))
    window.pump(lambda: "iOS 17.7" in view.target.text())
    view.ipsw.set_path(make_ipsw(tmp_path / "fw.ipsw"))
    monkeypatch.setattr(view, "_confirm", lambda plan: True)
    view.start_button.click()
    window.pump(lambda: view.stop_button.isEnabled() and tools.calls("idevicerestore"))
    begin = time.monotonic()
    window.close()
    assert not window.isVisible() and time.monotonic() - begin < 5
    assert window.processes.active == []
