import pytest


@pytest.fixture(autouse=True)
def no_model_download(monkeypatch):
    """Keep windows opened by tests from contacting ipsw.me."""
    try:
        from idevice_manager.ui import firmware_view
    except ImportError:
        return  # no Qt
    monkeypatch.setattr(firmware_view, "fetch_models", firmware_view.known_models)
