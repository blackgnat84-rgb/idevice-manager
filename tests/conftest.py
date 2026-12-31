import pytest
from fakes import FakeTools

from idevice_manager.core.process import ProcessManager
from idevice_manager.devices.poller import DevicePoller
from idevice_manager.devices.usb import UsbScan


@pytest.fixture(autouse=True)
def no_model_download(monkeypatch):
    """Keep windows opened by tests from contacting ipsw.me."""
    try:
        from idevice_manager.ui import firmware_view
    except ImportError:
        return  # no Qt
    monkeypatch.setattr(firmware_view, "fetch_models", firmware_view.known_models)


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
