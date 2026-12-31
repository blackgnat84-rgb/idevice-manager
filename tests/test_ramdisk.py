import os
import socket
import threading

import pytest
from fakes import ECID, UDID

from idevice_manager.core.process import ProcessManager
from idevice_manager.devices.info import Device, Mode
from idevice_manager.devices.usb import UsbScan
from idevice_manager.ramdisk import tunnel as tunnel_module
from idevice_manager.ramdisk.boot import BootCancelled, BootError, RamdiskBooter, readiness
from idevice_manager.ramdisk.files import Component, identify, match_folder, missing
from idevice_manager.ramdisk.tunnel import SshTunnel, TunnelError, terminal_command

pytestmark = pytest.mark.skipif(os.name == "nt", reason="fake tools are shell scripts")

PWNED = Device("p", Mode.DFU, ecid=ECID, product_type="iPad7,3", pwned="checkm8")
OK = "echo 'Command completed successfully' >&2"


@pytest.fixture
def files(tmp_path):
    folder = tmp_path / "boot files"
    folder.mkdir()
    for name in (
        "iBSS.j207.img4",
        "iBEC.j207.img4",
        "devicetree.img4",
        "kernelcache.img4",
        "ramdisk.img4",
        "trustcache.img4",
        "notes.txt",
    ):
        (folder / name).write_bytes(b"x")
    matched, unclear = match_folder(folder)
    assert not unclear
    return matched


# -- files


@pytest.mark.parametrize(
    ("name", "component"),
    [
        ("iBSS.ipad7.RELEASE.im4p", Component.IBSS),
        ("pwnediBEC.dfu", Component.IBEC),
        ("DeviceTree.j207ap.img4", Component.DEVICE_TREE),
        ("kernelcache.release.ipad7", Component.KERNELCACHE),
        ("038-1234-083.dmg", Component.RAMDISK),
        ("038-1234-083.dmg.trustcache", Component.TRUSTCACHE),
        ("ramdisk_notes.txt", None),
        ("logo.img4", None),
    ],
)
def test_identify(name, component):
    assert identify(name) is component


def test_match_folder_prefers_the_connected_board(tmp_path):
    for name in ("iBSS.j207.img4", "iBSS.j120.img4", "iBEC.a.img4", "iBEC.b.img4"):
        (tmp_path / name).touch()
    matched, unclear = match_folder(tmp_path, "J207AP")
    assert matched == {Component.IBSS: tmp_path / "iBSS.j207.img4"}
    assert set(unclear) == {Component.IBEC}
    assert Component.RAMDISK in missing(matched) and Component.TRUSTCACHE not in missing(matched)


# -- readiness


@pytest.mark.parametrize(
    ("device", "ready", "text"),
    [
        (None, False, "No device"),
        (PWNED, True, "checkm8"),
        (Device("d", Mode.DFU, ecid=1), False, "not pwned"),
        (Device("r", Mode.RECOVERY, ecid=1), False, "Recovery mode"),
        (Device("n", Mode.NORMAL, ecid=1), False, "Normal mode"),
    ],
)
def test_readiness(device, ready, text):
    assert readiness(device)[0] is ready and text in readiness(device)[1]


# -- boot


def make_booter(poller, after_ibss=Mode.RECOVERY, after_ibec=Mode.RECOVERY, tools=None):
    """The fake device changes mode according to what irecovery was asked to send."""

    def scan():
        calls = " ".join(tools.calls("irecovery"))
        mode = after_ibec if "iBEC" in calls else after_ibss
        other = Device("x", Mode.RECOVERY, ecid=1)
        return UsbScan((other,) + ((Device("d", mode, ecid=ECID),) if mode else ()))

    return RamdiskBooter(ProcessManager(), poller, scan_usb=scan, settle=0)


def sent(tools):
    prefix = "irecovery -i 0x1A2B3C4D5E6F -v "
    calls = tools.calls("irecovery")
    assert all(call.startswith(prefix) for call in calls)
    return [call.removeprefix(prefix).rsplit("/", 1)[-1].removeprefix("-c ") for call in calls]


@pytest.mark.parametrize("after_ibss", [Mode.RECOVERY, Mode.DFU])
def test_boot_sequence(tools, make_poller, files, after_ibss):
    tools.write("irecovery", f"printf '\\r[===   ]  5.0%%'; {OK}")
    steps, logs = [], []
    make_booter(make_poller(), after_ibss, tools=tools).boot(
        PWNED, files, on_step=lambda *s: steps.append(s), on_log=logs.append
    )
    assert sent(tools) == [
        "iBSS.j207.img4",
        "iBEC.j207.img4",
        *(["go"] if after_ibss is Mode.RECOVERY else []),
        "trustcache.img4",
        "firmware",
        "ramdisk.img4",
        "ramdisk",
        "devicetree.img4",
        "devicetree",
        "kernelcache.img4",
        "bootx",
    ]
    assert [f for _, f in steps] == sorted(f for _, f in steps) and steps[-1][1] == 1
    assert not any("%" in line for line in logs)


def test_failed_upload_is_noticed_despite_exit_code_0(tools, make_poller, files):
    tools.write("irecovery", "echo 'Unable to upload data to device' >&2")
    with pytest.raises(BootError, match=r"iBSS.*Unable to upload"):
        make_booter(make_poller(), tools=tools).boot(PWNED, files)
    assert len(tools.calls("irecovery")) == 1


def test_device_that_does_not_return(tools, make_poller, files, monkeypatch):
    monkeypatch.setattr("idevice_manager.ramdisk.boot._RECONNECT_TIMEOUT", 0.6)
    tools.write("irecovery", OK)
    with pytest.raises(BootError, match="did not come back after iBSS"):
        make_booter(make_poller(), after_ibss=None, tools=tools).boot(PWNED, files)


def test_boot_refuses_unsuitable_input(tools, make_poller, files):
    booter = make_booter(make_poller(), tools=tools)
    with pytest.raises(BootError, match="not pwned"):
        booter.boot(Device("d", Mode.DFU, ecid=1), files)
    with pytest.raises(BootError, match="missing files: Ramdisk"):
        booter.boot(PWNED, {c: p for c, p in files.items() if c is not Component.RAMDISK})
    assert tools.calls("irecovery") == []


def test_boot_can_be_cancelled(tools, make_poller, files):
    tools.write("irecovery", "sleep 30")
    cancel = threading.Event()
    with pytest.raises(BootCancelled):
        make_booter(make_poller(), tools=tools).boot(
            PWNED, files, on_step=lambda *_: cancel.set(), cancel=cancel
        )


# -- tunnel


@pytest.fixture
def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def fake_iproxy(tools, banner):
    code = (
        "import socket,sys\n"
        "s=socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\n"
        "s.bind(('127.0.0.1', int(sys.argv[1]))); s.listen()\n"
        f"while 1: c=s.accept()[0]; c.sendall({banner!r}); c.close()\n"
    )
    (tools.path / "proxy.py").write_text(code)
    tools.write("iproxy", f'exec python3 "{tools.path}/proxy.py" "${{3%%:*}}"')


def test_tunnel(tools, port):
    fake_iproxy(tools, b"SSH-2.0-dropbear\r\n")
    ended = threading.Event()
    tunnel = SshTunnel(ProcessManager(), port)
    tunnel.open(on_exit=lambda r: ended.set())
    assert tunnel.running and tunnel.wait_for_ssh(threading.Event(), 5)
    assert tools.calls("iproxy") == [f"iproxy -s 127.0.0.1 {port}:22"]
    tunnel.close()
    assert ended.wait(5) and not tunnel.running


def test_open_port_without_ssh_is_not_ready(tools, port):
    fake_iproxy(tools, b"")
    tunnel = SshTunnel(ProcessManager(), port)
    tunnel.open()
    assert not tunnel.wait_for_ssh(threading.Event(), 1.5)
    tunnel.close()


def test_tunnel_errors(tools, port):
    tools.write("iproxy", "echo 'Error creating socket: Address already in use' >&2; exit 1")
    with pytest.raises(TunnelError, match="already in use"):
        SshTunnel(ProcessManager(), port).open()
    tools.write("idevice_id", f"echo {UDID}; echo {'b' * 40}")
    with pytest.raises(TunnelError, match="several devices"):
        SshTunnel(ProcessManager(), port).open()


def test_terminal_command(monkeypatch):
    monkeypatch.setattr("sys.platform", "linux")
    monkeypatch.setattr(
        tunnel_module.shutil, "which", lambda n: "/usr/bin/xterm" if n == "xterm" else None
    )
    assert terminal_command(["ssh", "x"]) == ["/usr/bin/xterm", "-e", "ssh", "x"]
    monkeypatch.setattr(tunnel_module.shutil, "which", lambda n: None)
    with pytest.raises(TunnelError, match="ssh x"):
        terminal_command(["ssh", "x"])
    monkeypatch.setattr("sys.platform", "darwin")
    assert "do script \"ssh 'a b'\"" in terminal_command(["ssh", "a b"])[2]
