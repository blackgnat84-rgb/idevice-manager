"""Spawn, monitor and stop external CLI tools without blocking the caller.

Each :class:`ManagedProcess` owns one reader thread per output pipe and one
supervisor thread. Only the supervisor signals or reaps the child, so a cancel
can never hit a recycled PID.

Callbacks run on those background threads, never on the caller's thread. Qt code
must go through ``ui.qt_bridge``, which re-emits them as queued signals.

Lines can only be delivered once the tool flushes them. Many tools block-buffer
stdout when it is a pipe, so check each new tool for live output.
"""

from __future__ import annotations

import codecs
import logging
import os
import re
import signal
import subprocess
import threading
import time
from collections import deque
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from typing import IO, Literal

log = logging.getLogger(__name__)

Stream = Literal["stdout", "stderr"]
LineCallback = Callable[[Stream, str], None]

_WINDOWS = os.name == "nt"
_POLL_INTERVAL = 0.1
# How long to wait for the pipes to close once the child itself has exited.
_DRAIN_TIMEOUT = 2.0


class ProcessError(RuntimeError):
    """A tool failed, timed out or was cancelled."""

    def __init__(self, message: str, result: ProcessResult) -> None:
        super().__init__(message)
        self.result = result


class CriticalSectionError(RuntimeError):
    """Refused to stop a process that must not be interrupted."""


@dataclass(frozen=True)
class ProcessResult:
    argv: tuple[str, ...]
    returncode: int
    stdout: tuple[str, ...]  # the most recent lines, see ``max_lines``
    stderr: tuple[str, ...]
    cancelled: bool = False
    timed_out: bool = False

    @property
    def ok(self) -> bool:
        return self.returncode == 0 and not self.cancelled and not self.timed_out

    def check(self) -> ProcessResult:
        if self.ok:
            return self
        tool = os.path.basename(self.argv[0])
        if self.cancelled:
            raise ProcessError(f"{tool} was cancelled", self)
        if self.timed_out:
            raise ProcessError(f"{tool} timed out", self)
        detail = next((x for x in reversed(self.stderr or self.stdout) if x.strip()), "")
        message = f"{tool} exited with code {self.returncode}"
        raise ProcessError(f"{message}: {detail}" if detail else message, self)


class LineSplitter:
    """Incrementally split decoded output on ``\\n``, ``\\r`` or ``\\r\\n``.

    Progress bars redraw with a bare ``\\r``, which readline() would buffer
    until the tool exits. Blank lines are dropped.
    """

    def __init__(self) -> None:
        self._decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self._pending = ""

    def feed(self, data: bytes, final: bool = False) -> list[str]:
        text = self._pending + self._decoder.decode(data, final)
        *lines, self._pending = re.split(r"[\r\n]", text)
        if final:
            lines.append(self._pending)
            self._pending = ""
        return [line for line in lines if line.strip()]


class ManagedProcess:
    """A running external tool. Construction spawns it and returns at once."""

    def __init__(
        self,
        argv: Sequence[str | os.PathLike[str]],
        *,
        on_line: LineCallback | None = None,
        on_exit: Callable[[ProcessResult], None] | None = None,
        cwd: str | os.PathLike[str] | None = None,
        env: Mapping[str, str] | None = None,
        timeout: float | None = None,
        cancel_event: threading.Event | None = None,
        critical: bool = False,
        grace: float = 5.0,
        max_lines: int = 20_000,
    ) -> None:
        """
        ``timeout``       stop the tool after this many seconds.
        ``cancel_event``  an event that also cancels the tool when set. Use it to
                          share one cancel switch across a multi-step job.
        ``critical``      start with cancellation blocked, see :attr:`critical`.
        ``grace``         seconds between the polite stop and the forced kill.
        ``max_lines``     output lines kept per stream for the result.
        """
        self.argv = tuple(os.fspath(a) for a in argv)
        self.critical = critical
        """While True, :meth:`cancel` refuses unless forced. Set it around stages
        where stopping can leave a device needing a restore, such as flashing."""

        self._on_line = on_line
        self._on_exit = on_exit
        self._grace = grace
        self._deadline = None if timeout is None else time.monotonic() + timeout
        self._shared_cancel = cancel_event
        self._cancel = threading.Event()
        self._force = False
        self._done = threading.Event()
        self._result: ProcessResult | None = None
        self._output: dict[Stream, deque[str]] = {
            "stdout": deque(maxlen=max_lines),
            "stderr": deque(maxlen=max_lines),
        }

        # Its own session/group lets us stop helper processes the tool spawns.
        platform_args: dict = (
            {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP | subprocess.CREATE_NO_WINDOW}
            if _WINDOWS
            else {"start_new_session": True}
        )
        self._popen = subprocess.Popen(
            self.argv,
            stdin=subprocess.DEVNULL,  # a tool that prompts gets EOF, not a hang
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd,
            # Parsers depend on untranslated messages.
            env={**os.environ, "LC_ALL": "C", **(env or {})},
            **platform_args,
        )
        self._readers = [
            threading.Thread(target=self._read, args=(name, pipe), daemon=True)
            for name, pipe in (("stdout", self._popen.stdout), ("stderr", self._popen.stderr))
        ]
        for reader in self._readers:
            reader.start()
        threading.Thread(target=self._supervise, daemon=True).start()

    @property
    def pid(self) -> int:
        return self._popen.pid

    @property
    def running(self) -> bool:
        return not self._done.is_set()

    def cancel(self, *, force: bool = False) -> None:
        """Ask the process to stop. Returns immediately; use :meth:`wait`.

        Raises :class:`CriticalSectionError` in a critical section unless
        ``force`` is set. ``force`` also skips the grace period.
        """
        if self.critical and not force and self.running:
            raise CriticalSectionError(
                f"{os.path.basename(self.argv[0])} is in a stage that must not be interrupted"
            )
        self._force = self._force or force
        self._cancel.set()

    def wait(self, timeout: float | None = None) -> ProcessResult:
        """Block until exit. Never call this on the UI thread."""
        if not self._done.wait(timeout):
            raise TimeoutError(f"{self.argv[0]} is still running")
        assert self._result is not None
        return self._result

    # -- background threads ------------------------------------------------

    def _read(self, name: Stream, pipe: IO[bytes]) -> None:
        splitter = LineSplitter()
        with pipe:
            while True:
                chunk = pipe.read1(65536)  # type: ignore[attr-defined]
                for line in splitter.feed(chunk, final=not chunk):
                    self._output[name].append(line)
                    self._call(self._on_line, name, line)
                if not chunk:
                    return

    def _supervise(self) -> None:
        cancelled = timed_out = False
        while True:
            try:
                self._popen.wait(_POLL_INTERVAL)
                break
            except subprocess.TimeoutExpired:
                pass
            cancelled = self._cancel_requested()
            timed_out = (
                not cancelled
                and not self.critical
                and self._deadline is not None
                and time.monotonic() >= self._deadline
            )
            if cancelled or timed_out:
                self._stop()
                break

        self._join_readers()
        if any(r.is_alive() for r in self._readers) and not _WINDOWS:
            # The tool is gone but a descendant still holds its pipes.
            self._signal_group(signal.SIGKILL)
            self._join_readers()

        self._result = ProcessResult(
            argv=self.argv,
            returncode=self._popen.returncode,
            stdout=tuple(self._output["stdout"].copy()),
            stderr=tuple(self._output["stderr"].copy()),
            cancelled=cancelled,
            timed_out=timed_out,
        )
        self._done.set()
        self._call(self._on_exit, self._result)

    def _cancel_requested(self) -> bool:
        if self._cancel.is_set():
            return True
        shared = self._shared_cancel is not None and self._shared_cancel.is_set()
        return shared and not self.critical

    def _stop(self) -> None:
        if _WINDOWS:
            # Windows has no polite signal for a windowless console tool.
            subprocess.run(
                ["taskkill", "/T", "/F", "/PID", str(self.pid)],
                capture_output=True,
                check=False,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            self._popen.wait()
            return
        self._signal_group(signal.SIGTERM)
        deadline = time.monotonic() + self._grace
        while not self._force and time.monotonic() < deadline:
            try:
                self._popen.wait(_POLL_INTERVAL)
                return
            except subprocess.TimeoutExpired:
                pass
        self._signal_group(signal.SIGKILL)
        self._popen.wait()

    def _signal_group(self, sig: int) -> None:
        try:
            os.killpg(self.pid, sig)
        except (ProcessLookupError, PermissionError):
            pass

    def _join_readers(self) -> None:
        deadline = time.monotonic() + _DRAIN_TIMEOUT
        for reader in self._readers:
            reader.join(max(0.0, deadline - time.monotonic()))

    def _call(self, callback: Callable | None, *args: object) -> None:
        """A broken callback must not kill the thread draining the pipe."""
        if callback is None:
            return
        try:
            callback(*args)
        except Exception:
            log.exception("callback failed for %s", self.argv[0])


class ProcessManager:
    """Tracks every running tool so the application can shut down cleanly."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._active: set[ManagedProcess] = set()
        self._closed = False

    def start(self, argv: Sequence[str | os.PathLike[str]], **options) -> ManagedProcess:
        """Spawn ``argv``. Accepts the options of :class:`ManagedProcess`."""
        with self._lock:
            if self._closed:
                raise RuntimeError("the process manager has been shut down")
            self._active = {p for p in self._active if p.running}
            process = ManagedProcess(argv, **options)
            self._active.add(process)
            return process

    def run(self, argv: Sequence[str | os.PathLike[str]], **options) -> ProcessResult:
        """Spawn and wait. For worker threads only.

        Pass ``timeout`` for device queries: ``irecovery -q`` waits forever when
        no device is attached.
        """
        return self.start(argv, **options).wait()

    @property
    def active(self) -> list[ManagedProcess]:
        with self._lock:
            return [p for p in self._active if p.running]

    def shutdown(self, timeout: float = 10.0) -> list[ManagedProcess]:
        """Stop everything that may be stopped and refuse new work.

        Returns the processes still running. If any are critical, the application
        should stay open, and call :meth:`reopen` if the user carries on.
        """
        with self._lock:
            self._closed = True
        for process in self.active:
            try:
                process.cancel()
            except CriticalSectionError:
                log.warning("not stopping critical process %s", process.argv[0])
        deadline = time.monotonic() + timeout
        for process in self.active:
            if not process.critical:
                try:
                    process.wait(max(0.0, deadline - time.monotonic()))
                except TimeoutError:
                    log.error("%s did not stop in time", process.argv[0])
        return self.active

    def reopen(self) -> None:
        with self._lock:
            self._closed = False
