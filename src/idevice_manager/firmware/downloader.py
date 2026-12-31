"""Download an IPSW with aria2c, then verify its SHA-1."""

from __future__ import annotations

import enum
import hashlib
import os
import shutil
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

from ..core.process import ProcessManager
from ..core.tools import find_tool
from .aria2_parser import describe_exit, parse_progress
from .ipsw_api import Firmware, is_apple_url

_HASH_CHUNK = 4 * 1024 * 1024
_HASH_REPORT_INTERVAL = 0.2


class DownloadError(RuntimeError):
    pass


class DownloadCancelled(DownloadError):
    pass


class ChecksumMismatch(DownloadError):
    pass


class Phase(enum.Enum):
    DOWNLOADING = "Downloading"
    VERIFYING = "Verifying"


@dataclass(frozen=True)
class DownloadProgress:
    phase: Phase
    done: int
    total: int
    speed: int = 0
    eta: int | None = None
    connections: int = 0

    @property
    def fraction(self) -> float:
        return min(1.0, self.done / self.total) if self.total else 0.0


@dataclass(frozen=True)
class DownloadResult:
    path: Path
    verified: bool  # False only when ipsw.me published no SHA-1


ProgressCallback = Callable[[DownloadProgress], None]


def sha1_file(
    path: Path,
    on_progress: ProgressCallback | None = None,
    cancel: threading.Event | None = None,
) -> str:
    digest = hashlib.sha1(usedforsecurity=False)
    total = path.stat().st_size
    done, last_report = 0, 0.0
    with path.open("rb") as file:
        while chunk := file.read(_HASH_CHUNK):
            if cancel is not None and cancel.is_set():
                raise DownloadCancelled("verification was cancelled")
            digest.update(chunk)
            done += len(chunk)
            now = time.monotonic()
            if on_progress and (done == total or now - last_report >= _HASH_REPORT_INTERVAL):
                last_report = now
                on_progress(DownloadProgress(Phase.VERIFYING, done, total))
    return digest.hexdigest()


class IpswDownloader:
    def __init__(
        self,
        processes: ProcessManager,
        *,
        url_allowed: Callable[[str], bool] = is_apple_url,
        extra_args: tuple[str, ...] = (),
    ) -> None:
        self._processes = processes
        self._url_allowed = url_allowed
        self._extra_args = extra_args

    def download(
        self,
        firmware: Firmware,
        directory: str | os.PathLike[str],
        *,
        on_progress: ProgressCallback | None = None,
        on_log: Callable[[str], None] | None = None,
        cancel: threading.Event | None = None,
    ) -> DownloadResult:
        """Download and verify ``firmware``. Blocking: call from a worker thread.

        Data goes to ``<name>.part`` and is renamed only once verified, so a file
        with the final name is always complete. A cancelled or failed transfer
        resumes on the next call.
        """
        if not self._url_allowed(firmware.url):
            raise DownloadError(f"refusing to download from a non-Apple address: {firmware.url}")
        cancel = cancel or threading.Event()
        directory = Path(directory).expanduser().resolve()
        directory.mkdir(parents=True, exist_ok=True)
        final = directory / firmware.filename
        part = final.with_name(final.name + ".part")
        control = part.with_name(part.name + ".aria2")

        if (
            firmware.sha1
            and final.exists()
            and sha1_file(final, on_progress, cancel) == firmware.sha1
        ):
            return DownloadResult(final, verified=True)

        self._check_space(firmware, directory, part)
        self._run_aria2(firmware, part, on_progress, on_log, cancel)

        if firmware.sha1:
            actual = sha1_file(part, on_progress, cancel)
            if actual != firmware.sha1:
                part.unlink()
                control.unlink(missing_ok=True)
                raise ChecksumMismatch(
                    f"SHA-1 mismatch for {final.name}: expected {firmware.sha1}, got {actual}. "
                    "The corrupt download was deleted."
                )
        os.replace(part, final)
        return DownloadResult(final, verified=firmware.sha1 is not None)

    @staticmethod
    def _check_space(firmware: Firmware, directory: Path, part: Path) -> None:
        present = 0
        if part.exists():
            stat = part.stat()
            # Partial files are sparse, so st_size overstates what is on disk.
            present = getattr(stat, "st_blocks", stat.st_size // 512) * 512
        needed = firmware.size - present
        free = shutil.disk_usage(directory).free
        if needed > free:
            raise DownloadError(
                f"not enough disk space in {directory}: "
                f"{needed / 1e9:.1f} GB needed, {free / 1e9:.1f} GB free"
            )

    def _run_aria2(
        self,
        firmware: Firmware,
        part: Path,
        on_progress: ProgressCallback | None,
        on_log: Callable[[str], None] | None,
        cancel: threading.Event,
    ) -> None:
        argv = [
            find_tool("aria2c"),
            "--no-conf",
            "--max-connection-per-server=16",  # -x 16
            "--split=16",  # -s 16
            "--min-split-size=1M",
            "--continue=true",
            "--auto-file-renaming=false",
            "--allow-overwrite=true",
            "--file-allocation=none",
            "--auto-save-interval=10",
            "--max-tries=5",
            "--retry-wait=3",
            "--summary-interval=0",
            "--console-log-level=warn",
            "--enable-color=false",
            # Piped stdout is block-buffered, which would hold every progress line
            # back until aria2c exits. stderr is not.
            "--stderr=true",
            f"--stop-with-process={os.getpid()}",
            f"--dir={part.parent}",
            f"--out={part.name}",
            *self._extra_args,
            firmware.url,
        ]

        def handle_line(_stream: str, line: str) -> None:
            progress = parse_progress(line)
            if progress is None:
                if on_log:
                    on_log(line)
            elif on_progress:
                on_progress(
                    DownloadProgress(
                        Phase.DOWNLOADING,
                        progress.downloaded,
                        firmware.size or progress.total,
                        progress.speed,
                        progress.eta,
                        progress.connections,
                    )
                )

        result = self._processes.run(argv, on_line=handle_line, cancel_event=cancel)
        if result.cancelled:
            raise DownloadCancelled("the download was cancelled; it can be resumed")
        if not result.ok:
            raise DownloadError(f"download failed: {describe_exit(result.returncode)}")
