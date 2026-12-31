import hashlib
import os
import shutil
import time

import pytest
from range_server import serve

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
pytest.importorskip("PyQt6.QtWidgets", exc_type=ImportError)

from PyQt6.QtWidgets import QApplication

from idevice_manager.firmware.downloader import IpswDownloader
from idevice_manager.firmware.ipsw_api import DeviceFirmwares, Firmware
from idevice_manager.ui import firmware_view
from idevice_manager.ui.app import MainWindow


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

        view.identifier.setText("iPad7,3")
        view.fetch()
        assert pump(app, lambda: view._job is None) < 0.4
        assert [view.table.item(r, 3).text() for r in (0, 1)] == ["Signed", "Unsigned"]
        view.signed_only.setChecked(True)
        assert view.table.rowCount() == 1

        view.folder.setText(str(tmp_path))
        view.table.selectRow(0)
        assert view.download_button.isEnabled()
        view.download()
        pump(app, lambda: 0 < view.bar.value() < 1000 and "/s" in view.status.text())
        if path := os.environ.get("IDM_SCREENSHOT"):
            window.grab().save(path)
        assert pump(app, lambda: view._job is None) < 0.4
        assert "SHA-1 verified" in view.status.text()
        assert (tmp_path / "fw.ipsw").read_bytes() == data
        window.close()
