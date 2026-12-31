"""Check and run a restore with idevicerestore. Blocking: use a worker thread."""

from __future__ import annotations

import os
import re
import shutil
import sys
import tempfile
import threading
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

from ..core.process import ManagedProcess, ProcessManager
from ..core.tools import find_tool
from ..devices.info import Device, Mode
from ..devices.poller import DevicePoller
from .ipsw import IpswInfo, inspect_ipsw
from .log_parser import RestoreLogParser, RestoreProgress, is_progress_line
from .ticket import load_ticket, ticket_ecid

# idevicerestore exploits these itself (chips 0x8920, 0x8922 and 0x8930).
_LIMERA1N = {
    "iPhone2,1",
    "iPhone3,1",
    "iPhone3,2",
    "iPhone3,3",
    "iPod3,1",
    "iPod4,1",
    "iPad1,1",
    "AppleTV2,1",
}


class RestoreError(RuntimeError):
    pass


class RestoreCancelled(RestoreError):
    pass


@dataclass(frozen=True)
class RestoreOptions:
    ipsw: Path
    erase: bool = False
    custom: bool = False  # skip Apple's signature; needs an exploited device
    ticket: Path | None = None  # an SHSH blob, for custom restores only


@dataclass(frozen=True)
class RestorePlan:
    """A restore that passed every check."""

    device: Device
    options: RestoreOptions
    info: IpswInfo
    ticket: bytes | None = None


def cache_directory() -> Path:
    """Where idevicerestore keeps extracted filesystems, which take several GB."""
    if sys.platform == "win32":
        base = os.environ.get("LOCALAPPDATA") or Path.home() / "AppData/Local"
    elif sys.platform == "darwin":
        base = Path.home() / "Library/Caches"
    else:
        base = os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache"
    return Path(base) / "idevice-manager" / "restore"


def _version_key(version: str) -> tuple[int, ...]:
    return tuple(int(part) for part in re.findall(r"\d+", version))


def prepare(device: Device, options: RestoreOptions) -> RestorePlan:
    """Check that ``options`` make sense for ``device``. Changes nothing."""
    if device.ecid is None:
        raise RestoreError("the device's ECID is unknown, so it cannot be targeted safely")
    if not device.product_type:
        raise RestoreError("the device model is unknown")

    info = inspect_ipsw(options.ipsw)
    if device.product_type not in info.product_types:
        raise RestoreError(f"this IPSW is not for {device.model_name} ({device.product_type})")

    if options.custom:
        exploitable = device.mode is Mode.DFU and device.product_type in _LIMERA1N
        if not device.pwned and not exploitable:
            raise RestoreError("a custom restore needs the device in pwned DFU mode")
    elif options.ticket is not None:
        # The rest of the restore would carry a different, newly signed ticket.
        raise RestoreError("an SHSH blob can only be used with a custom restore")

    if not options.erase:
        # -y turns off idevicerestore's own warning about this.
        if device.ios_version and _version_key(device.ios_version) > _version_key(info.version):
            raise RestoreError(
                f"the device runs iOS {device.ios_version}, which is newer than {info.version}. "
                "Downgrading without erasing is likely to lose all data"
            )
        # Without an Update variant idevicerestore uses whatever it finds first.
        if not options.custom and info.behaviors and "Update" not in info.behaviors:
            raise RestoreError("this IPSW has no update variant, so it would erase the device")

    ticket = None
    if options.ticket is not None:
        ticket = load_ticket(options.ticket)
        owner = ticket_ecid(ticket)
        if owner is not None and owner != device.ecid:
            raise RestoreError(f"this SHSH blob belongs to another device (ECID 0x{owner:X})")
    return RestorePlan(device, options, info, ticket)


def build_command(plan: RestorePlan, cache: Path, ticket_file: Path | None) -> list[str]:
    argv = [find_tool("idevicerestore"), "-y", "-P", "-C", str(cache)]
    argv += ["-i", str(plan.device.ecid_hex)]
    if plan.options.erase:
        argv.append("-e")
    if plan.options.custom:
        argv.append("-c")
    if ticket_file is not None:
        argv += ["-T", str(ticket_file)]
    argv.append(str(plan.options.ipsw.resolve()))
    # Log lines are block-buffered when piped. Progress lines are flushed anyway.
    stdbuf = shutil.which("stdbuf") if sys.platform.startswith("linux") else None
    return [stdbuf, "-oL", *argv] if stdbuf else argv


class Restorer:
    def __init__(self, processes: ProcessManager, poller: DevicePoller) -> None:
        self._processes = processes
        self._poller = poller

    def run(
        self,
        plan: RestorePlan,
        *,
        on_progress: Callable[[RestoreProgress], None] | None = None,
        on_log: Callable[[str], None] | None = None,
        cancel: threading.Event | None = None,
    ) -> None:
        """Restore the device. ``cancel`` works only until the critical stages begin."""
        cache = cache_directory()
        cache.mkdir(parents=True, exist_ok=True)
        parser = RestoreLogParser()
        started = threading.Event()
        process: ManagedProcess | None = None
        parse_lock = threading.Lock()  # stdout and stderr arrive on two threads

        def handle_line(_stream: str, line: str) -> None:
            with parse_lock:
                progress = parser.feed(line)
                if progress is not None and progress.critical:
                    started.wait()
                    assert process is not None
                    process.critical = True
            if progress is not None and on_progress:
                on_progress(progress)
            if on_log and not is_progress_line(line):
                on_log(line)

        with tempfile.TemporaryDirectory(prefix="idm-") as temporary:
            ticket_file = None
            if plan.ticket is not None:
                ticket_file = Path(temporary) / "ticket.der"
                ticket_file.write_bytes(plan.ticket)
            argv = build_command(plan, cache, ticket_file)
            if on_log:
                on_log("$ " + " ".join(argv))
            with self._poller.exclusive():
                process = self._processes.start(
                    argv, on_line=handle_line, cancel_event=cancel, cwd=cache
                )
                started.set()
                result = process.wait()

        if result.cancelled:
            raise RestoreCancelled("the restore was stopped before anything was written")
        finished = any(line.endswith("DONE") for line in result.stdout)
        if not result.ok or not finished:
            errors = [x.partition("ERROR: ")[2] for x in result.stderr if "ERROR: " in x]
            # The first error is the cause; later ones are its consequences.
            reason = errors[0] if errors else f"idevicerestore exited with code {result.returncode}"
            raise RestoreError(reason)
