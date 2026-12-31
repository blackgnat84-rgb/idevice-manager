"""Boot an SSH ramdisk and connect to it."""

from __future__ import annotations

from pathlib import Path

from PyQt6.QtCore import Qt, pyqtSignal
from PyQt6.QtWidgets import (
    QFileDialog,
    QFormLayout,
    QLabel,
    QProgressBar,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from ..core.process import ProcessManager, ProcessResult
from ..devices.info import Device
from ..devices.poller import DevicePoller
from ..ramdisk.boot import BootCancelled, RamdiskBooter, readiness
from ..ramdisk.files import REQUIRED, Component, match_folder, missing
from ..ramdisk.tunnel import LOCAL_PORT, SshTunnel, TunnelError, open_terminal
from .colors import SIGNED, UNSIGNED, themed
from .qt_bridge import BackgroundJob
from .widgets import FilePicker, hbox

_BOOT_FILES = "Boot files (*.img4 *.im4p *.img3 *.dfu *.dmg *.bin *.raw *.patched *.trustcache)"


class RamdiskView(QWidget):
    log_line = pyqtSignal(str)
    busy_changed = pyqtSignal(bool)
    _tunnel_ended = pyqtSignal(object)

    def __init__(
        self, processes: ProcessManager, poller: DevicePoller, parent: QWidget | None = None
    ) -> None:
        super().__init__(parent)
        self._booter = RamdiskBooter(processes, poller)
        self._tunnel = SshTunnel(processes)
        self._device: Device | None = None
        self._job: BackgroundJob | None = None  # booting; uses the device exclusively
        self._tunnel_job: BackgroundJob | None = None
        self._locked = False

        self.ready_label = QLabel()
        self.ready_label.setTextFormat(Qt.TextFormat.PlainText)
        self.folder_button = QPushButton("Load folder…")
        self.pickers = {
            component: FilePicker(
                f"Choose {component.value}",
                _BOOT_FILES,
                "" if component in REQUIRED else "Optional, needed by some iOS versions",
            )
            for component in Component
        }
        self.bar = QProgressBar()
        self.bar.setRange(0, 1000)
        self.bar.setValue(0)
        self.bar.setFormat("")
        self.boot_button = QPushButton("Boot ramdisk")
        self.stop_button = QPushButton("Stop")
        self.tunnel_button = QPushButton(f"Start SSH tunnel ({LOCAL_PORT} → 22)")
        self.tunnel_button.setCheckable(True)
        self.terminal_button = QPushButton("Open SSH terminal")
        self.terminal_button.setToolTip("Many ramdisks use the password alpine")
        self.status = QLabel()
        self.status.setWordWrap(True)
        self.status.setTextFormat(Qt.TextFormat.PlainText)

        form = QFormLayout()
        form.addRow("Device", self.ready_label)
        form.addRow("Files", hbox(self.folder_button, stretch=True))
        for component, picker in self.pickers.items():
            form.addRow(component.value, picker)
            picker.changed.connect(self._update_controls)
        layout = QVBoxLayout(self)
        layout.addLayout(form)
        layout.addStretch()
        layout.addLayout(hbox(self.bar, self.boot_button, self.stop_button))
        layout.addLayout(hbox(self.tunnel_button, self.terminal_button, stretch=True))
        layout.addWidget(self.status)

        self.folder_button.clicked.connect(self._choose_folder)
        self.boot_button.clicked.connect(self.boot)
        self.stop_button.clicked.connect(self.stop)
        self.tunnel_button.clicked.connect(self._toggle_tunnel)
        self.terminal_button.clicked.connect(self._open_terminal)
        self._tunnel_ended.connect(self._on_tunnel_ended)
        self.set_device(None)

    @property
    def busy(self) -> bool:
        return self._job is not None

    def set_device(self, device: Device | None) -> None:
        self._device = device
        ready, text = readiness(device)
        self.ready_label.setText(text)
        color = themed(SIGNED if ready else UNSIGNED, self.palette())
        self.ready_label.setStyleSheet(f"color: {color.name()};")
        self._update_controls()

    def set_locked(self, locked: bool) -> None:
        """Disable device commands while another tab uses the device."""
        self._locked = locked
        self._update_controls()

    # -- files -------------------------------------------------------------

    def _choose_folder(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "Choose the folder with the boot files")
        if folder:
            self.load_folder(Path(folder))

    def load_folder(self, folder: Path) -> None:
        board = self._device.hardware_model if self._device else None
        try:
            matched, unclear = match_folder(folder, board)
        except OSError as exc:
            self.status.setText(f"Cannot read the folder: {exc}")
            return
        for component, picker in self.pickers.items():
            picker.set_path(matched.get(component))
        notes = [f"Found {len(matched)} files."]
        if unclear:
            names = ", ".join(c.value for c in unclear)
            notes.append(f"Several files could be {names}. Choose by hand.")
        if absent := [c.value for c in missing(matched) if c not in unclear]:
            notes.append(f"Not found: {', '.join(absent)}.")
        self.status.setText(" ".join(notes))

    def _files(self) -> dict[Component, Path]:
        paths = {c: picker.path() for c, picker in self.pickers.items()}
        return {c: path for c, path in paths.items() if path is not None}

    # -- boot --------------------------------------------------------------

    def boot(self) -> None:
        device, files = self._device, self._files()
        if self.busy or self._locked or device is None:
            return

        def work(job: BackgroundJob) -> None:
            self._booter.boot(
                device,
                files,
                on_step=lambda text, fraction: job.progress.emit((text, fraction)),
                on_log=job.log.emit,
                cancel=job.cancel_event,
            )

        self._job = job = BackgroundJob(work)
        job.progress.connect(self._on_step)
        job.log.connect(self.log_line)
        job.succeeded.connect(self._on_booted)
        job.failed.connect(self._on_boot_failed)
        self.status.setText("Booting. Do not unplug the device.")
        self._update_controls()
        self.busy_changed.emit(True)
        job.start()

    def stop(self) -> None:
        if self._job is not None:
            self._job.cancel()
            self.status.setText("Stopping…")

    def close_job(self, timeout: float = 8.0) -> None:
        """Stop everything and wait briefly. Only for application exit."""
        for job in (self._job, self._tunnel_job):
            if job is not None:
                job.cancel()
        self._tunnel.close()
        for job in (self._job, self._tunnel_job):
            if job is not None:
                job.join(timeout)

    def _on_step(self, step: tuple[str, float]) -> None:
        text, fraction = step
        self.bar.setValue(int(fraction * 1000))
        self.bar.setFormat(f"{fraction:.0%} • {text}")

    def _finish_boot(self, message: str) -> None:
        self._job = None
        self.status.setText(message)
        self._update_controls()
        self.busy_changed.emit(False)

    def _on_booted(self, _result: object) -> None:
        self._finish_boot(
            "Boot command sent. Start the SSH tunnel to check whether the ramdisk came up."
        )

    def _on_boot_failed(self, error: Exception) -> None:
        self.bar.setFormat("")
        stopped = isinstance(error, BootCancelled)
        self._finish_boot(f"Stopped: {error}" if stopped else f"Failed: {error}")

    # -- tunnel ------------------------------------------------------------

    def _toggle_tunnel(self, start: bool) -> None:
        if not start:
            if self._tunnel_job is not None:
                self._tunnel_job.cancel()
            self._tunnel.close()
            self.status.setText("Tunnel closed.")
            self._update_controls()
            return

        def work(job: BackgroundJob) -> bool:
            self._tunnel.open(on_exit=self._tunnel_ended.emit, on_log=job.log.emit)
            job.progress.emit(None)
            return self._tunnel.wait_for_ssh(job.cancel_event)

        self._tunnel_job = job = BackgroundJob(work)
        job.log.connect(self.log_line)
        job.progress.connect(self._on_tunnel_open)
        job.succeeded.connect(self._on_ssh_checked)
        job.failed.connect(self._on_tunnel_failed)
        self._update_controls()
        job.start()

    def _on_tunnel_open(self, _value: object) -> None:
        self.status.setText("Tunnel open. Waiting for SSH on the device…")
        self._update_controls()

    def _on_ssh_checked(self, answered: bool) -> None:
        cancelled = self._tunnel_job.cancel_event.is_set()
        self._tunnel_job = None
        if self._tunnel.running and not cancelled:
            self.status.setText(
                "SSH is ready." if answered else "The tunnel is open, but SSH does not answer."
            )
        self._update_controls()

    def _on_tunnel_failed(self, error: Exception) -> None:
        self._tunnel_job = None
        self.status.setText(f"Failed: {error}")
        self._update_controls()

    def _on_tunnel_ended(self, result: ProcessResult) -> None:
        if not result.cancelled and self._tunnel_job is None:
            self.status.setText("The tunnel closed unexpectedly. See the log.")
        self._update_controls()

    def _open_terminal(self) -> None:
        try:
            open_terminal(self._tunnel.port)
        except (TunnelError, OSError) as exc:
            self.status.setText(f"Failed: {exc}")

    def _update_controls(self) -> None:
        idle = not self.busy
        self.folder_button.setEnabled(idle)
        for picker in self.pickers.values():
            picker.setEnabled(idle)
        ready = readiness(self._device)[0] and not missing(self._files())
        self.boot_button.setEnabled(idle and ready and not self._locked)
        self.stop_button.setEnabled(self.busy)

        running = self._tunnel.running
        opening = self._tunnel_job is not None and not running
        self.tunnel_button.setChecked(running or opening)
        self.tunnel_button.setText(
            "Stop SSH tunnel" if running else f"Start SSH tunnel ({LOCAL_PORT} → 22)"
        )
        self.tunnel_button.setEnabled(idle and not self._locked and not opening)
        self.terminal_button.setEnabled(running)
