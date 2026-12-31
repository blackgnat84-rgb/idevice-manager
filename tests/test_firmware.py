import hashlib
import json
import os
import shutil
import threading

import pytest
from range_server import serve

from idevice_manager.core.process import ProcessManager
from idevice_manager.firmware.aria2_parser import Aria2Progress, parse_progress
from idevice_manager.firmware.downloader import (
    ChecksumMismatch,
    DownloadCancelled,
    DownloadError,
    IpswDownloader,
    Phase,
)
from idevice_manager.firmware.ipsw_api import (
    Firmware,
    IpswApiError,
    fetch_device,
    fetch_models,
    is_apple_url,
    parse_device,
)

needs_aria2 = pytest.mark.skipif(not shutil.which("aria2c"), reason="aria2c not installed")
MIB = 1024**2

# Shaped after the ipsw.me v4 documentation; the values are made up.
PAYLOAD = {
    "name": "iPad 7 (WiFi)",
    "identifier": "iPad7,3",
    "firmwares": [
        {
            "identifier": "iPad7,3",
            "version": "17.7",
            "buildid": "21H16",
            "sha1sum": "AB" * 20,
            "filesize": 5000,
            "url": "https://updates.cdn-apple.com/x/iPad_17.7_21H16_Restore.ipsw",
            "releasedate": "2024-09-16T17:00:00Z",
            "signed": True,
        },
        {
            "version": "11.0",
            "buildid": "15A372",
            "sha1sum": "",
            "filesize": 4000,
            "url": "http://appldnld.apple.com/ios11/iPad_11.0_Restore.ipsw",
            "releasedate": None,
            "signed": False,
        },
    ],
}


# -- parser: lines captured from aria2c 1.37.0, then edge cases


@pytest.mark.parametrize(
    ("line", "expected"),
    [
        (
            "[#0b524d 4.2MiB/28MiB(14%) CN:16 DL:4.2MiB ETA:5s]",
            Aria2Progress(int(4.2 * MIB), 28 * MIB, int(4.2 * MIB), 16, 5),
        ),
        (
            "[#0b524d 25MiB/28MiB(89%) CN:13 DL:6.4MiB]",
            Aria2Progress(25 * MIB, 28 * MIB, int(6.4 * MIB), 13, None),
        ),
        ("[#0b524d 0B/0B CN:1 DL:0B]", Aria2Progress(0, 0, 0, 1, None)),
        (
            "[#0b524d 1.5GiB/6.0GiB(25%) CN:16 DL:512KiB ETA:2h33m7s]",
            Aria2Progress(int(1.5 * 1024 * MIB), 6 * 1024 * MIB, 512 * 1024, 16, 9187),
        ),
        (
            "[#0b524d 1MiB/2MiB(50%) CN:1 DL:1KiB ETA:17m]",
            Aria2Progress(MIB, 2 * MIB, 1024, 1, 1020),
        ),
    ],
)
def test_parse_progress(line, expected):
    assert parse_progress(line) == expected


@pytest.mark.parametrize("line", ["", "Download Results:", "0b524d|OK  |   5.4MiB/s|/a.ipsw"])
def test_other_lines_are_not_progress(line):
    assert parse_progress(line) is None


# -- API


def test_parse_device():
    new, old = parse_device(PAYLOAD).firmwares
    assert (new.version, new.signed, new.sha1) == ("17.7", True, "ab" * 20)
    assert new.filename == "iPad_17.7_21H16_Restore.ipsw"
    assert (old.identifier, old.signed, old.sha1) == ("iPad7,3", False, None)


def test_device_without_firmwares():
    assert parse_device({"identifier": "AudioAccessory1,1", "name": "HomePod"}).firmwares == ()


@pytest.mark.parametrize("bad", [None, [], {}, {"identifier": "x", "firmwares": [{}]}])
def test_malformed_payload(bad):
    with pytest.raises(IpswApiError):
        parse_device(bad)


def test_fetch_device(monkeypatch):
    monkeypatch.setenv("no_proxy", "127.0.0.1")
    files = {
        "/device/iPad7,3?type=ipsw": json.dumps(PAYLOAD).encode(),
        "/device/iPad88,8?type=ipsw": b"An error occurred.\n",  # real reply, sent as HTTP 200
    }
    with serve(files) as base:
        assert fetch_device("iPad7,3", base_url=base).name == "iPad 7 (WiFi)"
        with pytest.raises(IpswApiError, match="does not know"):
            fetch_device("iPad99,9", base_url=base)
        with pytest.raises(IpswApiError, match="check the product type"):
            fetch_device("iPad88,8", base_url=base)
    with pytest.raises(IpswApiError, match="not a product type"):
        fetch_device("../x", base_url="http://127.0.0.1:1")


def test_fetch_models(monkeypatch):
    monkeypatch.setenv("no_proxy", "127.0.0.1")
    body = b'[{"name": "iPad", "identifier": "iPad7,3", "boards": []}]'
    with serve({"/devices": body, "/bad/devices": b"An error occurred."}) as base:
        assert fetch_models(base_url=base) == {"iPad7,3": "iPad"}
        with pytest.raises(IpswApiError, match="unexpected response"):
            fetch_models(base_url=base + "/bad")


def test_filename_cannot_escape_directory():
    fw = Firmware("i", "1", "b", 0, True, "https://a.apple.com/x/..%2F..%2Fevil.ipsw")
    assert fw.filename == "evil.ipsw"
    assert Firmware("iPad7,3", "1", "b", 0, True, "https://a.apple.com/").filename == (
        "iPad7,3_1_b_Restore.ipsw"
    )


@pytest.mark.parametrize(
    ("url", "ok"),
    [
        ("https://updates.cdn-apple.com/a", True),
        ("http://appldnld.apple.com.edgesuite.net/a", True),
        ("https://evilapple.com/a", False),
        ("https://apple.com.evil.net/a", False),
        ("https://apple.com@evil.net/a", False),
        ("file:///etc/passwd", False),
        ("--conf-path=x", False),
    ],
)
def test_is_apple_url(url, ok):
    assert is_apple_url(url) is ok


# -- end to end with the real aria2c


@pytest.fixture
def downloader():
    return IpswDownloader(
        ProcessManager(), url_allowed=lambda u: True, extra_args=("--no-proxy=127.0.0.1",)
    )


def firmware(base, data, sha1=None, name="fw.ipsw"):
    sha1 = sha1 or hashlib.sha1(data).hexdigest()
    return Firmware("iPad7,3", "1.0", "1A1", len(data), True, f"{base}/{name}", sha1)


@needs_aria2
def test_download_reports_progress_and_verifies(downloader, tmp_path):
    data = os.urandom(24 * MIB)
    seen = []
    with serve({"/fw.ipsw": data}, 500_000) as base:
        result = downloader.download(firmware(base, data), tmp_path, on_progress=seen.append)
        assert result.verified and result.path.read_bytes() == data
        assert [p.name for p in tmp_path.iterdir()] == ["fw.ipsw"]
        first = [p for p in seen if p.phase is Phase.DOWNLOADING]
        assert len(first) >= 2 and first[-1].connections > 1 and first[0].speed > 0
        assert seen[-1].phase is Phase.VERIFYING and seen[-1].fraction == 1

    # The server is gone, so this only passes if the verified file is reused.
    assert downloader.download(firmware(base, data), tmp_path).verified


@needs_aria2
def test_cancel_then_resume(downloader, tmp_path):
    data = os.urandom(24 * MIB)
    cancel = threading.Event()
    with serve({"/fw.ipsw": data}, 400_000) as base:
        with pytest.raises(DownloadCancelled):
            downloader.download(
                firmware(base, data), tmp_path, on_progress=lambda p: cancel.set(), cancel=cancel
            )
        assert {p.name for p in tmp_path.iterdir()} == {"fw.ipsw.part", "fw.ipsw.part.aria2"}
        seen = []
        result = downloader.download(firmware(base, data), tmp_path, on_progress=seen.append)
    assert result.path.read_bytes() == data
    assert seen[0].done > 4 * MIB  # did not start again from zero


@needs_aria2
def test_corrupt_download_is_deleted(downloader, tmp_path):
    data = os.urandom(1000)
    with serve({"/fw.ipsw": data}) as base, pytest.raises(ChecksumMismatch):
        downloader.download(firmware(base, data, sha1="0" * 40), tmp_path)
    assert list(tmp_path.iterdir()) == []


@needs_aria2
def test_missing_file_has_readable_error(downloader, tmp_path):
    with serve({}) as base, pytest.raises(DownloadError, match="not found on the server"):
        downloader.download(firmware(base, b"x"), tmp_path)


def test_refuses_foreign_host_and_full_disk(tmp_path):
    with pytest.raises(DownloadError, match="non-Apple"):
        IpswDownloader(ProcessManager()).download(firmware("http://x.test", b""), tmp_path)
    huge = Firmware("i", "1", "b", 10**18, True, "https://updates.cdn-apple.com/a.ipsw")
    with pytest.raises(DownloadError, match="disk space"):
        IpswDownloader(ProcessManager()).download(huge, tmp_path)
