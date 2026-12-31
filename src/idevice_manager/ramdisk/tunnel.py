"""Forward a local port to SSH on the device, and open a terminal on it."""

from __future__ import annotations

import os
import shlex
import shutil
import socket
import subprocess
import sys
import threading
import time
from collections.abc import Callable

from ..core.process import ManagedProcess, ProcessManager, ProcessResult
from ..core.tools import find_tool

LOCAL_PORT = 2222
_SSH_PORT = 22


class TunnelError(RuntimeError):
    pass


class SshTunnel:
    def __init__(self, processes: ProcessManager, port: int = LOCAL_PORT) -> None:
        self._processes = processes
        self._process: ManagedProcess | None = None
        self.port = port

    @property
    def running(self) -> bool:
        return self._process is not None and self._process.running

    def open(
        self,
        *,
        on_exit: Callable[[ProcessResult], None] | None = None,
        on_log: Callable[[str], None] | None = None,
    ) -> None:
        """Start iproxy. Blocks briefly to catch a port that is already in use."""
        if self.running:
            return
        listed = self._processes.run([find_tool("idevice_id"), "-l"], timeout=10)
        if listed.ok and len(set(listed.stdout)) > 1:
            # iproxy would pick one, and a ramdisk's UDID is not known in advance.
            raise TunnelError("several devices are connected. Unplug all but the one to use")
        self._process = self._processes.start(
            [find_tool("iproxy"), "-s", "127.0.0.1", f"{self.port}:{_SSH_PORT}"],
            on_line=lambda _stream, line: on_log(line) if on_log else None,
            on_exit=on_exit,
        )
        try:
            result = self._process.wait(0.5)
        except TimeoutError:
            return  # still running, as it should be
        detail = result.stderr[-1] if result.stderr else f"exit code {result.returncode}"
        raise TunnelError(f"iproxy could not start: {detail}")

    def close(self) -> None:
        if self._process is not None:
            self._process.cancel()

    def wait_for_ssh(self, cancel: threading.Event, timeout: float = 45) -> bool:
        """Wait until an SSH server answers. iproxy accepts connections regardless."""
        deadline = time.monotonic() + timeout
        while self.running and time.monotonic() < deadline and not cancel.is_set():
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=3) as connection:
                    if connection.recv(4) == b"SSH-":
                        return True
            except OSError:
                pass
            cancel.wait(1)
        return False


def ssh_command(port: int = LOCAL_PORT) -> list[str]:
    return [
        "ssh",
        "-p",
        str(port),
        # Every ramdisk has its own host key, and the link is a local USB cable.
        "-o",
        "StrictHostKeyChecking=no",
        "-o",
        f"UserKnownHostsFile={os.devnull}",
        # Older ramdisks only offer ssh-rsa host keys.
        "-o",
        "HostKeyAlgorithms=+ssh-rsa",
        "root@localhost",
    ]


# Terminal programs and the arguments that precede a command.
_LINUX_TERMINALS = (
    ("x-terminal-emulator", "-e"),
    ("gnome-terminal", "--"),
    ("konsole", "-e"),
    ("xfce4-terminal", "-x"),
    ("kitty",),
    ("xterm", "-e"),
)


def terminal_command(command: list[str]) -> list[str]:
    """Wrap ``command`` so that it runs in a new terminal window."""
    if sys.platform == "win32":
        return command  # launched with its own console
    if sys.platform == "darwin":
        script = shlex.join(command).replace("\\", "\\\\").replace('"', '\\"')
        return [
            "osascript",
            "-e",
            f'tell application "Terminal" to do script "{script}"',
            "-e",
            'tell application "Terminal" to activate',
        ]
    for name, *arguments in _LINUX_TERMINALS:
        if path := shutil.which(name):
            return [path, *arguments, *command]
    raise TunnelError(f"no terminal program found. Run this yourself: {shlex.join(command)}")


def open_terminal(port: int = LOCAL_PORT) -> None:
    """Open a terminal window. Not managed: it belongs to the user from here on."""
    if shutil.which("ssh") is None:
        raise TunnelError("ssh is not installed (Debian/Ubuntu: openssh-client)")
    options: dict = (
        {"creationflags": subprocess.CREATE_NEW_CONSOLE}
        if sys.platform == "win32"
        else {
            "start_new_session": True,
            "stdin": subprocess.DEVNULL,
            "stdout": subprocess.DEVNULL,
            "stderr": subprocess.DEVNULL,
        }
    )
    process = subprocess.Popen(terminal_command(ssh_command(port)), **options)
    threading.Thread(target=process.wait, daemon=True).start()  # reap it when it closes
