import gzip
import os
import plistlib
import threading
import zipfile

import pytest
from fakes import ECID, wait_for

from idevice_manager.core.process import ProcessManager
from idevice_manager.devices.info import Device, Mode
from idevice_manager.devices.poller import DeviceBusyError
from idevice_manager.restore.ipsw import IpswError, inspect_ipsw
from idevice_manager.restore.log_parser import RestoreLogParser
from idevice_manager.restore.restorer import (
    RestoreCancelled,
    RestoreError,
    RestoreOptions,
    Restorer,
    prepare,
)
from idevice_manager.restore.ticket import TicketError, load_ticket, ticket_ecid

posix_only = pytest.mark.skipif(os.name == "nt", reason="fake tools are shell scripts")

DEVICE = Device("k", Mode.NORMAL, ecid=ECID, product_type="iPad7,3", ios_version="17.6.1")
PWNED = Device("p", Mode.DFU, ecid=ECID, product_type="iPad7,3", pwned="checkm8")
STAGES = "progress: 0 0.000000\nprogress: 1 0.300000\n"
WRITING = "progress: 1 0.900000\nAbout to restore device... \nCreating filesystem (12)\n"


def im4m(ecid):
    value = ecid.to_bytes(8, "big").lstrip(b"\0")
    return b"\x30\x20\x16\x04IM4M" + b"\x16\x04ECID\x02" + bytes([len(value)]) + value


def make_ipsw(path, version="17.7", products=("iPad7,3",), behaviors=("Erase", "Update")):
    manifest = {
        "ProductVersion": version,
        "ProductBuildVersion": "21H16",
        "SupportedProductTypes": list(products),
        "BuildIdentities": [{"Info": {"RestoreBehavior": b}} for b in behaviors],
    }
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("BuildManifest.plist", plistlib.dumps(manifest))
    return path


@pytest.fixture
def ipsw(tmp_path):
    return make_ipsw(tmp_path / "my firmware.ipsw")


@pytest.fixture(autouse=True)
def cache(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_CACHE_HOME", str(tmp_path / "cache"))


# -- files


def test_inspect_ipsw(ipsw, tmp_path):
    info = inspect_ipsw(ipsw)
    assert (info.version, info.build, info.product_types) == ("17.7", "21H16", {"iPad7,3"})

    (tmp_path / "bad.ipsw").write_bytes(b"not a zip")
    with pytest.raises(IpswError, match="damaged"):
        inspect_ipsw(tmp_path / "bad.ipsw")
    with zipfile.ZipFile(tmp_path / "other.ipsw", "w") as archive:
        archive.writestr("hello.txt", "x")
    with pytest.raises(IpswError, match="not an iOS firmware"):
        inspect_ipsw(tmp_path / "other.ipsw")
    with pytest.raises(IpswError, match="cannot read"):
        inspect_ipsw(tmp_path / "missing.ipsw")


def test_tickets(tmp_path):
    path = tmp_path / "blob.shsh2"
    path.write_bytes(plistlib.dumps({"ApImg4Ticket": im4m(ECID), "generator": "0x1"}))
    assert load_ticket(path) == im4m(ECID)
    assert ticket_ecid(load_ticket(path)) == ECID
    path.write_bytes(gzip.compress(plistlib.dumps({"APTicket": b"old"})))
    assert load_ticket(path) == b"old" and ticket_ecid(b"old") is None
    path.write_bytes(im4m(1))
    assert load_ticket(path) == im4m(1)
    for bad in (b"", b"junk", plistlib.dumps({"other": 1}), b"\x1f\x8bjunk"):
        path.write_bytes(bad)
        with pytest.raises(TicketError):
            load_ticket(path)


# -- checks before anything touches the device


def test_prepare_accepts_an_update(ipsw):
    plan = prepare(DEVICE, RestoreOptions(ipsw))
    assert plan.info.version == "17.7" and plan.ticket is None


@pytest.mark.parametrize(
    ("ipsw_args", "options", "device", "message"),
    [
        ({"products": ["iPhone9,1"]}, {}, DEVICE, "not for"),
        ({"version": "16.0"}, {}, DEVICE, "newer than"),
        ({"version": "17.6"}, {}, DEVICE, "newer than"),
        ({"behaviors": ["Erase"]}, {}, DEVICE, "would erase"),
        ({}, {"custom": True}, DEVICE, "pwned DFU"),
        ({}, {"ticket": True}, DEVICE, "only be used with a custom"),
        ({}, {}, Device("k", Mode.NORMAL, product_type="iPad7,3"), "ECID"),
        ({}, {}, Device("k", Mode.NORMAL, ecid=1), "model is unknown"),
    ],
)
def test_prepare_refuses(tmp_path, ipsw_args, options, device, message):
    path = make_ipsw(tmp_path / "x.ipsw", **ipsw_args)
    with pytest.raises(RestoreError, match=message):
        prepare(device, RestoreOptions(path, **options))


def test_erase_may_downgrade(tmp_path):
    prepare(DEVICE, RestoreOptions(make_ipsw(tmp_path / "x.ipsw", version="16.0"), erase=True))


def test_blob_of_another_device_is_refused(ipsw, tmp_path):
    blob = tmp_path / "b.shsh2"
    blob.write_bytes(plistlib.dumps({"ApImg4Ticket": im4m(0xBAD)}))
    with pytest.raises(RestoreError, match="another device.*0xBAD"):
        prepare(PWNED, RestoreOptions(ipsw, custom=True, ticket=blob))


# -- parser


def test_log_parser():
    parser = RestoreLogParser()
    assert parser.feed("Extracting BuildManifest from IPSW") is None
    early = parser.feed("progress: 1 0.300000")
    assert not early.critical
    late = parser.feed("progress: 1 0.900000")
    assert late.critical and late.fraction > early.fraction
    creating = parser.feed("Creating filesystem (12)")
    assert creating.stage == "Creating filesystem"
    halfway = parser.feed("progress: 2 0.500000")
    assert halfway.stage == "Restoring filesystem"
    # Steps can report out of order; the bar must not run backwards.
    assert parser.feed("progress: 4 0.100000").fraction > halfway.fraction
    back = parser.feed("progress: 3 0.100000")
    assert back.stage == "Verifying filesystem" and back.critical
    assert parser.feed("progress: 6 1.000000").fraction == pytest.approx(1)


# -- running


def script(*blocks, tail=""):
    return "".join(f"cat <<'EOF'\n{block}EOF\n" for block in blocks) + tail


@posix_only
def test_restore_runs_with_the_right_arguments(tools, make_poller, ipsw):
    tools.write("idevicerestore", script(STAGES, WRITING, "DONE\nprogress: 6 1.000000\n"))
    progress, logs = [], []
    Restorer(ProcessManager(), make_poller()).run(
        prepare(DEVICE, RestoreOptions(ipsw, erase=True)),
        on_progress=progress.append,
        on_log=logs.append,
    )
    (call,) = tools.calls("idevicerestore")
    assert " -y -P " in call and " -i 0x1A2B3C4D5E6F " in call and " -e " in call
    assert " -c " not in call and " -T " not in call and call.endswith("/my firmware.ipsw")
    assert progress[-1].fraction == pytest.approx(1)
    assert "Creating filesystem (12)" in logs
    assert not any(line.startswith("progress:") for line in logs)


@posix_only
def test_custom_restore_passes_the_bare_ticket(tools, make_poller, ipsw, tmp_path):
    blob = tmp_path / "b.shsh2"
    blob.write_bytes(plistlib.dumps({"ApImg4Ticket": im4m(ECID)}))
    copy = tmp_path / "seen.der"
    tools.write(
        "idevicerestore",
        f'while [ "$1" != -T ]; do shift; done; cp "$2" "{copy}"; echo DONE',
    )
    options = RestoreOptions(ipsw, custom=True, ticket=blob)
    Restorer(ProcessManager(), make_poller()).run(prepare(PWNED, options))
    assert copy.read_bytes() == im4m(ECID)
    assert " -c " in tools.calls("idevicerestore")[0]


@posix_only
@pytest.mark.parametrize(
    ("tail", "message"),
    [
        ("echo 'ERROR: Unable to get SHSH blobs' >&2; echo 'ERROR: later' >&2; exit 255", "SHSH"),
        ("exit 3", "code 3"),
        ("exit 0", "code 0"),  # claims success without ever printing DONE
    ],
)
def test_restore_failures(tools, make_poller, ipsw, tail, message):
    tools.write("idevicerestore", script(STAGES, tail=tail))
    with pytest.raises(RestoreError, match=message):
        Restorer(ProcessManager(), make_poller()).run(prepare(DEVICE, RestoreOptions(ipsw)))


@posix_only
def test_cancel_works_only_before_writing(tools, make_poller, ipsw, tmp_path):
    restorer = Restorer(ProcessManager(), make_poller())
    plan = prepare(DEVICE, RestoreOptions(ipsw))
    cancel = threading.Event()
    tools.write("idevicerestore", script(STAGES, tail="sleep 30"))
    with pytest.raises(RestoreCancelled):
        restorer.run(plan, on_progress=lambda p: cancel.set(), cancel=cancel)

    cancel.clear()
    tools.write("idevicerestore", script(STAGES, WRITING, tail="sleep 1; echo DONE"))
    restorer.run(plan, on_progress=lambda p: p.critical and cancel.set(), cancel=cancel)
    assert cancel.is_set()  # asked to stop while writing, and finished anyway


@posix_only
def test_other_device_commands_are_refused_during_a_restore(tools, make_poller, ipsw, tmp_path):
    gate = tmp_path / "gate"
    tools.write("idevicerestore", f'while [ ! -e "{gate}" ]; do sleep 0.05; done; echo DONE')
    poller = make_poller()
    restorer = Restorer(ProcessManager(), poller)
    plan = prepare(DEVICE, RestoreOptions(ipsw))
    thread = threading.Thread(target=restorer.run, args=(plan,))
    thread.start()
    wait_for(lambda: tools.calls("idevicerestore"))
    with pytest.raises(DeviceBusyError), poller.exclusive():
        pass
    gate.touch()
    thread.join(5)
    with poller.exclusive():
        pass  # released again
