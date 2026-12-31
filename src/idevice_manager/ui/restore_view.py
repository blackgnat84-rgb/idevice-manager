"""Restore a device from an IPSW file."""

from __future__ import annotations

from pathlib import Path

from PyQt6.QtCore import Qt, pyqtSignal
from PyQt6.QtWidgets import (
    QCheckBox,
    QFormLayout,
    QLabel,
    QMessageBox,
    QProgressBar,
    QPushButton,
    QRadioButton,
    QVBoxLayout,
    QWidget,
)

from ..core.process import ProcessManager
from ..devices.info import Device
from ..devices.poller import DevicePoller
from ..restore.log_parser import RestoreProgress
from ..restore.restorer import (
    RestoreCancelled,
    RestoreOptions,
    RestorePlan,
    Restorer,
    prepare,
)
from .qt_bridge import BackgroundJob
from .widgets import FilePicker, hbox

_CUSTOM_HELP = (
    "Skips Apple's signature check. Needs a custom IPSW and a device in pwned DFU mode. "
    "An SHSH blob alone does not make Apple's own unsigned IPSWs installable."
)


class RestoreView(QWidget):
    log_line = pyqtSignal(str)
    busy_changed = pyqtSignal(bool)

    def __init__(
        self, processes: ProcessManager, poller: DevicePoller, parent: QWidget | None = None
    ) -> None:
        super().__init__(parent)
        self._restorer = Restorer(processes, poller)
        self._device: Device | None = None
        self._last_download: Path | None = None
        self._download_folder = Path.home() / "Downloads"
        self._job: BackgroundJob | None = None
        self._critical = False
        self._locked = False

        self.target = QLabel()
        self.target.setTextFormat(Qt.TextFormat.PlainText)
        self.ipsw = FilePicker("Choose firmware", "iOS firmware (*.ipsw)")
        self.last_button = QPushButton("Load last downloaded")
        self.update_mode = QRadioButton("Update, keep data")
        self.erase_mode = QRadioButton("Erase all user data (-e)")
        self.update_mode.setChecked(True)
        self.custom = QCheckBox("Custom firmware (-c)")
        self.custom.setToolTip(_CUSTOM_HELP)
        self.custom_help = QLabel(_CUSTOM_HELP)
        self.custom_help.setWordWrap(True)
        self.blob = FilePicker(
            "Choose SHSH blob", "SHSH blobs (*.shsh2 *.shsh)", "Optional, used with -T"
        )
        self.bar = QProgressBar()
        self.bar.setRange(0, 1000)
        self.bar.setValue(0)
        self.bar.setFormat("")
        self.start_button = QPushButton("Start restore")
        self.stop_button = QPushButton("Stop")
        self.status = QLabel()
        self.status.setWordWrap(True)
        self.status.setTextFormat(Qt.TextFormat.PlainText)

        form = QFormLayout()
        form.addRow("Device", self.target)
        form.addRow("Firmware", hbox(self.ipsw, self.last_button))
        form.addRow("Mode", hbox(self.update_mode, self.erase_mode, stretch=True))
        form.addRow("", self.custom)
        form.addRow("", self.custom_help)
        form.addRow("SHSH blob", self.blob)
        layout = QVBoxLayout(self)
        layout.addLayout(form)
        layout.addStretch()
        layout.addLayout(hbox(self.bar, self.start_button, self.stop_button))
        layout.addWidget(self.status)

        self.ipsw.changed.connect(self._update_controls)
        self.last_button.clicked.connect(self._load_last)
        self.custom.toggled.connect(self._update_controls)
        self.start_button.clicked.connect(self.start)
        self.stop_button.clicked.connect(self.stop)
        self.set_device(None)

    @property
    def busy(self) -> bool:
        return self._job is not None

    def set_device(self, device: Device | None) -> None:
        self._device = device
        if self.busy:
            return  # keep showing the device being restored
        if device is None:
            self.target.setText("No device connected")
        else:
            version = f", iOS {device.ios_version}" if device.ios_version else ""
            self.target.setText(
                f"{device.name or device.model_name} ({device.model_name}{version}), "
                f"{device.mode_label}"
            )
        self._update_controls()

    def set_locked(self, locked: bool) -> None:
        """Disable device commands while another tab uses the device."""
        self._locked = locked
        self._update_controls()

    def set_last_download(self, path: Path) -> None:
        self._last_download = path
        self._download_folder = path.parent

    def _load_last(self) -> None:
        path = self._last_download
        if path is None or not path.is_file():
            files = [p for p in self._download_folder.glob("*.ipsw") if p.is_file()]
            path = max(files, key=lambda p: p.stat().st_mtime, default=None)
        if path is None:
            self.status.setText(f"No IPSW found in {self._download_folder}.")
        else:
            self.ipsw.set_path(path)

    # -- restore -----------------------------------------------------------

    def start(self) -> None:
        ipsw = self.ipsw.path()
        device = self._device
        if self.busy or self._locked or device is None or ipsw is None:
            return
        custom = self.custom.isChecked()
        options = RestoreOptions(
            ipsw=ipsw,
            erase=self.erase_mode.isChecked(),
            custom=custom,
            ticket=self.blob.path() if custom else None,
        )
        self.status.setText("Checking the firmware file…")
        job = BackgroundJob(lambda job: prepare(device, options))
        job.succeeded.connect(self._on_prepared)
        self._run(job)

    def _on_prepared(self, plan: RestorePlan) -> None:
        if self._job.cancel_event.is_set() or not self._confirm(plan):
            self._finish("Nothing was changed.")
            return

        def work(job: BackgroundJob) -> None:
            self._restorer.run(
                plan,
                on_progress=job.progress.emit,
                on_log=job.log.emit,
                cancel=job.cancel_event,
            )

        self.status.setText("Starting the restore. Do not unplug the device.")
        job = BackgroundJob(work)
        job.progress.connect(self._on_progress)
        job.log.connect(self.log_line)
        job.succeeded.connect(self._on_restored)
        self._run(job)

    def _confirm(self, plan: RestorePlan) -> bool:
        device, erase = plan.device, plan.options.erase
        name = device.name or device.model_name
        box = QMessageBox(self)
        box.setIcon(QMessageBox.Icon.Warning)
        box.setTextFormat(Qt.TextFormat.PlainText)
        if erase:
            box.setWindowTitle("Erase and restore")
            box.setText(f"Erase {name} and install iOS {plan.info.version}?")
            details = (
                "Everything on the device will be permanently deleted. If Find My is on, "
                "you will need the Apple Account it is linked to afterwards."
            )
        else:
            box.setWindowTitle("Update")
            box.setText(f"Update {name} to iOS {plan.info.version}?")
            details = "Your data should be kept, but back it up first: an update can fail."
            if device.ios_version is None:
                details += (
                    " The installed iOS version is unknown in this mode. Installing an older "
                    "version this way is likely to lose all data."
                )
        details += (
            f"\n\nDevice: {device.model_name}, ECID {device.ecid_hex}"
            f"\nFirmware: {plan.info.version} ({plan.info.build})"
        )
        box.setInformativeText(details)
        accept = box.addButton(
            "Erase and restore" if erase else "Update", QMessageBox.ButtonRole.DestructiveRole
        )
        cancel = box.addButton(QMessageBox.StandardButton.Cancel)
        box.setDefaultButton(cancel)
        box.exec()
        return box.clickedButton() is accept

    def stop(self) -> None:
        if self._job is not None and not self._critical:
            self._job.cancel()
            self.status.setText("Stopping…")

    def close_job(self, timeout: float = 8.0) -> None:
        """Stop if that is still safe, and wait briefly. Only for application exit."""
        if self._job is not None:
            self._job.cancel()
            self._job.join(timeout)

    # -- job results (UI thread) -------------------------------------------

    def _run(self, job: BackgroundJob) -> None:
        job.failed.connect(self._on_failed)
        was_busy, self._job = self.busy, job
        self._update_controls()
        if not was_busy:
            self.busy_changed.emit(True)
        job.start()

    def _finish(self, message: str) -> None:
        self._job = None
        self._critical = False
        self.status.setText(message)
        self.set_device(self._device)
        self.busy_changed.emit(False)

    def _on_progress(self, progress: RestoreProgress) -> None:
        self.bar.setValue(int(progress.fraction * 1000))
        self.bar.setFormat(f"{progress.fraction:.0%} • {progress.stage}")
        if progress.critical and not self._critical:
            self._critical = True
            self.status.setText("Writing to the device. Do not unplug it or close the app.")
            self._update_controls()

    def _on_restored(self, _result: object) -> None:
        self.bar.setValue(1000)
        self.bar.setFormat("Complete")
        self._finish("Restore complete. The device is restarting.")

    def _on_failed(self, error: Exception) -> None:
        self.bar.setFormat("")
        hint = " If the device is in recovery mode, use Exit recovery mode on the Device tab."
        if isinstance(error, RestoreCancelled):
            self._finish("Stopped before anything was written." + hint)
        elif self._critical:
            self._finish(
                f"Failed: {error}. The device probably needs another restore before it can start."
            )
        else:
            self._finish(f"Failed: {error}")

    def _update_controls(self) -> None:
        idle = not self.busy
        for widget in (
            self.ipsw,
            self.last_button,
            self.update_mode,
            self.erase_mode,
            self.custom,
        ):
            widget.setEnabled(idle)
        self.blob.setEnabled(idle and self.custom.isChecked())
        self.custom_help.setVisible(self.custom.isChecked())
        ready = self._device is not None and self.ipsw.path() is not None
        self.start_button.setEnabled(idle and ready and not self._locked)
        self.stop_button.setEnabled(self.busy and not self._critical)
