import hashlib
import os
import re
import shutil
import time

import pytest
from range_server import serve

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
pytest.importorskip("PyQt6.QtWidgets", exc_type=ImportError)

from PyQt6.QtCore import Qt
from PyQt6.QtWidgets import QApplication

from idevice_manager.devices.info import Device, Mode
from idevice_manager.firmware.downloader import IpswDownloader
from idevice_manager.firmware.ipsw_api import DeviceFirmwares, Firmware
from idevice_manager.ui import firmware_view
from idevice_manager.ui.app import MainWindow
from idevice_manager.ui.colors import INSTALLED
from idevice_manager.ui.model_combo import ModelComboBox


@pytest.fixture(scope="module")
def app():
    return QApplication.instance() or QApplication([])


def pump(app, until, timeout=20):
    """Run the event loop, returning the longest time one iteration blocked it."""
    worst, end = 0.0, time.monotonic() + timeout
    while not until():
        assert time.monotonic() < end, "timed out"
        begin = time.monotonic()
        app.processEvents()
        worst = max(worst, time.monotonic() - begin)
        time.sleep(0.005)
    return worst


@pytest.mark.skipif(not shutil.which("aria2c"), reason="aria2c not installed")
def test_fetch_and_download_without_blocking_the_ui(app, tmp_path, monkeypatch):
    data = os.urandom(16 * 1024 * 1024)
    with serve({"/fw.ipsw": data}, 400_000) as base:
        good = Firmware(
            "iPad7,3",
            "17.7",
            "21H16",
            len(data),
            True,
            f"{base}/fw.ipsw",
            hashlib.sha1(data).hexdigest(),
            "2024-09-16T17:00:00Z",
        )
        old = Firmware("iPad7,3", "11.0", "15A372", 1, False, f"{base}/old.ipsw")

        def slow_fetch(identifier):
            time.sleep(0.5)
            return DeviceFirmwares(identifier, "iPad", (good, old))

        monkeypatch.setattr(firmware_view, "fetch_device", slow_fetch)
        window = MainWindow()
        view = window.firmware
        view._downloader = IpswDownloader(
            window.processes, url_allowed=lambda u: True, extra_args=("--no-proxy=127.0.0.1",)
        )
        window.show()
        app.processEvents()

        view.set_connected(Device("k", Mode.NORMAL, product_type="iPad7,3", build="15A372"))
        assert view.identifier.currentText() == "iPad Pro (10.5-inch, WiFi) (iPad7,3)"
        view.fetch()
        assert pump(app, lambda: view._job is None) < 0.4
        assert [view.table.item(r, 3).text() for r in (0, 1)] == ["Signed", "Unsigned"]
        assert [view.table.item(r, 0).text() for r in (0, 1)] == ["17.7", "11.0 (installed)"]
        assert view.table.item(1, 0).background().color() == INSTALLED
        assert view.table.item(0, 0).background().style() == Qt.BrushStyle.NoBrush
        view.set_connected(None)
        assert view.table.item(1, 0).text() == "11.0"
        assert not view.connected_button.isEnabled()
        view.signed_only.setChecked(True)
        assert view.table.rowCount() == 1

        view.folder.setText(str(tmp_path))
        view.table.selectRow(0)
        assert view.download_button.isEnabled()
        view.download()
        pump(app, lambda: 0 < view.bar.value() < 1000 and "MB/s" in view.bar.text())
        assert re.fullmatch(r"\d+\.\d% • \d+\.\d MB/s • ETA (--|\d+:\d\d)", view.bar.text())
        if path := os.environ.get("IDM_SCREENSHOT"):
            window.grab().save(path)
        assert pump(app, lambda: view._job is None) < 0.4
        assert "SHA-1 verified" in view.status.text()
        assert (tmp_path / "fw.ipsw").read_bytes() == data
        window.close()


MODELS = {"iPad7,3": "iPad Pro", "iPhone9,1": "iPhone 7", "iPhone17,1": "iPhone 16 Pro"}


def test_model_picker(app):
    combo = ModelComboBox(MODELS)
    assert combo.currentText() == ""
    assert [combo.itemData(i) for i in range(3)] == ["iPhone17,1", "iPhone9,1", "iPad7,3"]
    for text, expected in {
        "iPad Pro (iPad7,3)": "iPad7,3",
        "ipad7,3": "iPad7,3",
        "iphone 7": "iPhone9,1",
        " iPad99,1 ": "iPad99,1",  # newer than the list
    }.items():
        combo.setEditText(text)
        assert combo.product_type() == expected

    completer = combo.completer()
    completer.setCompletionPrefix("16 pro")
    assert completer.completionCount() == 1

    combo.setEditText("half typ")
    combo.set_models({**MODELS, "iPad99,1": "iPad Future"})
    assert combo.currentText() == "half typ" and combo.count() == 4
    combo.set_product_type("iPad99,1")
    assert combo.currentText() == "iPad Future (iPad99,1)"


def test_models_are_refreshed_in_the_background(app, monkeypatch):
    monkeypatch.setattr(firmware_view, "fetch_models", lambda: {"iPad99,1": "iPad Future"})
    view = firmware_view.FirmwareView(None)
    bundled = view.identifier.count()
    view.load_models()
    pump(app, lambda: view.identifier.count() == 1)
    assert bundled > 200


def test_typing_is_not_overwritten_by_a_new_device(app):
    view = firmware_view.FirmwareView(None)
    view.identifier.is_being_edited = lambda: True
    view.identifier.setEditText("iPho")
    view.set_connected(Device("k", Mode.NORMAL, product_type="iPad7,3"))
    assert view.identifier.currentText() == "iPho"
    assert view.connected_button.isEnabled()
