"""Firmware browser and download panel."""

from __future__ import annotations

from pathlib import Path

from PyQt6.QtCore import Qt
from PyQt6.QtGui import QBrush
from PyQt6.QtWidgets import (
    QAbstractItemView,
    QCheckBox,
    QFileDialog,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QPlainTextEdit,
    QProgressBar,
    QPushButton,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

from ..core.process import ProcessManager
from ..devices.info import Device, known_models
from ..firmware.downloader import (
    DownloadCancelled,
    DownloadProgress,
    DownloadResult,
    IpswDownloader,
    Phase,
)
from ..firmware.ipsw_api import DeviceFirmwares, Firmware, fetch_device, fetch_models
from ..formatting import format_duration, format_size
from .colors import INSTALLED, SIGNED, UNSIGNED, themed
from .model_combo import ModelComboBox
from .qt_bridge import BackgroundJob

_STATUS_COLUMN = 3


class FirmwareView(QWidget):
    def __init__(self, processes: ProcessManager, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._downloader = IpswDownloader(processes)
        self._device: DeviceFirmwares | None = None
        self._shown: list[Firmware] = []
        self._job: BackgroundJob | None = None
        self._models_job: BackgroundJob | None = None
        self._connected: Device | None = None
        self._synced: int | str | None = None  # the device last copied to the picker

        self.identifier = ModelComboBox(known_models())
        self.fetch_button = QPushButton("Find firmware")
        self.connected_button = QPushButton("Use connected")
        self.signed_only = QCheckBox("Signed only")
        self.table = QTableWidget(0, 5)
        self.table.setHorizontalHeaderLabels(["Version", "Build", "Size", "Status", "Released"])
        self.table.setSelectionBehavior(QAbstractItemView.SelectionBehavior.SelectRows)
        self.table.setSelectionMode(QAbstractItemView.SelectionMode.SingleSelection)
        self.table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        self.table.verticalHeader().hide()
        self.table.horizontalHeader().setSectionResizeMode(QHeaderView.ResizeMode.Stretch)
        self.folder = QLineEdit(str(Path.home() / "Downloads"))
        self.browse_button = QPushButton("Browse…")
        self.download_button = QPushButton("Download")
        self.cancel_button = QPushButton("Cancel")
        self.bar = QProgressBar()
        self.bar.setRange(0, 1000)
        self.bar.setValue(0)
        self.bar.setFormat("")
        self.status = QLabel()
        self.status.setWordWrap(True)
        self.status.setTextFormat(Qt.TextFormat.PlainText)
        self.log_toggle = QCheckBox("Show log")
        self.log = QPlainTextEdit(readOnly=True)
        self.log.setMaximumBlockCount(5000)
        self.log.hide()

        layout = QVBoxLayout(self)
        layout.addLayout(
            _row(self.identifier, self.connected_button, self.fetch_button, self.signed_only)
        )
        layout.addWidget(self.table, 1)
        layout.addLayout(_row(QLabel("Save to"), self.folder, self.browse_button))
        layout.addLayout(_row(self.bar, self.download_button, self.cancel_button))
        layout.addWidget(self.status)
        layout.addWidget(self.log_toggle)
        layout.addWidget(self.log)

        self.identifier.lineEdit().returnPressed.connect(self.fetch)
        self.fetch_button.clicked.connect(self.fetch)
        self.connected_button.clicked.connect(self._use_connected)
        self.signed_only.toggled.connect(self._fill_table)
        self.table.itemSelectionChanged.connect(self._update_buttons)
        self.browse_button.clicked.connect(self._browse)
        self.download_button.clicked.connect(self.download)
        self.cancel_button.clicked.connect(self.cancel)
        self.log_toggle.toggled.connect(self.log.setVisible)
        self._update_buttons()

    # -- actions -----------------------------------------------------------

    def load_models(self) -> None:
        """Update the picker from ipsw.me. The bundled list stays if that fails."""
        self._models_job = BackgroundJob(lambda job: fetch_models())
        self._models_job.succeeded.connect(self.identifier.set_models)
        self._models_job.start()

    def set_connected(self, device: Device | None) -> None:
        """Follow the device selected on the Device tab."""
        self._connected = device
        if device is not None and device.product_type:
            identity = device.ecid or device.key
            # Only once per device, so later choices by the user are left alone.
            if identity != self._synced and not self.identifier.is_being_edited():
                self._synced = identity
                self.identifier.set_product_type(device.product_type)
        self._mark_installed()
        self._update_buttons()

    def _use_connected(self) -> None:
        if self._connected and self._connected.product_type:
            self.show_device(self._connected.product_type)

    def fetch(self) -> None:
        identifier = self.identifier.product_type()
        if self._job or not identifier:
            return
        self.status.setText(f"Looking up {identifier}…")
        self._start(BackgroundJob(lambda job: fetch_device(identifier)), self._on_fetched)

    def show_device(self, product_type: str) -> None:
        """Look up ``product_type``, unless a download is in progress."""
        if self._job is None:
            self.identifier.set_product_type(product_type)
            self.fetch()

    def download(self) -> None:
        firmware = self._selected()
        if self._job or firmware is None:
            return
        folder = self.folder.text()

        def work(job: BackgroundJob) -> DownloadResult:
            return self._downloader.download(
                firmware,
                folder,
                on_progress=job.progress.emit,
                on_log=job.log.emit,
                cancel=job.cancel_event,
            )

        self.bar.setValue(0)
        self.bar.setFormat("Starting…")
        self.status.setText(f"Starting {firmware.filename}…")
        self._start(BackgroundJob(work), self._on_downloaded)

    def cancel(self) -> None:
        if self._job:
            self._job.cancel()
            self.status.setText("Cancelling…")

    def close_job(self, timeout: float = 8.0) -> None:
        """Cancel and wait briefly. Only for application exit."""
        if self._job:
            self._job.cancel()
            self._job.join(timeout)

    # -- job results (UI thread) -------------------------------------------

    def _start(self, job: BackgroundJob, on_success) -> None:
        job.progress.connect(self._on_progress)
        job.log.connect(self.log.appendPlainText)
        job.succeeded.connect(on_success)
        job.failed.connect(self._on_failed)
        self._job = job
        self._update_buttons()
        job.start()

    def _finish(self) -> None:
        self._job = None
        self._update_buttons()

    def _on_fetched(self, device: DeviceFirmwares) -> None:
        self._device = device
        self._fill_table()
        installed = self._installed_row()
        if installed is not None:
            self.table.scrollToItem(self.table.item(installed, 0))
        self.status.setText(f"{device.name}: {len(device.firmwares)} firmware versions")
        self._finish()

    def _on_progress(self, p: DownloadProgress) -> None:
        if self._job is None or self._job.cancel_event.is_set():
            return
        self.bar.setValue(int(p.fraction * 1000))
        percent = f"{p.fraction:.1%}"
        if p.phase is Phase.DOWNLOADING:
            eta = format_duration(p.eta)
            self.bar.setFormat(f"{percent} • {p.speed / 1e6:.1f} MB/s • ETA {eta}")
        else:
            self.bar.setFormat(f"{p.phase.value} {percent}")
        self.status.setText(f"{p.phase.value}: {format_size(p.done)} of {format_size(p.total)}")

    def _on_downloaded(self, result: DownloadResult) -> None:
        self.bar.setValue(1000)
        self.bar.setFormat("Complete")
        note = "SHA-1 verified" if result.verified else "not verified, no SHA-1 was published"
        self.status.setText(f"Saved {result.path} ({note})")
        self._finish()

    def _on_failed(self, error: Exception) -> None:
        self.bar.setFormat("")
        if isinstance(error, DownloadCancelled):
            self.status.setText("Cancelled. Download again to resume.")
        else:
            self.status.setText(f"Failed: {error}")
        self._finish()

    # -- widgets -----------------------------------------------------------

    def _fill_table(self) -> None:
        firmwares = self._device.firmwares if self._device else ()
        self._shown = [f for f in firmwares if f.signed or not self.signed_only.isChecked()]
        self.table.clearSelection()
        self.table.setRowCount(len(self._shown))
        for row, fw in enumerate(self._shown):
            values = (
                fw.version,
                fw.build_id,
                format_size(fw.size),
                "Signed" if fw.signed else "Unsigned",
                (fw.release_date or "")[:10],
            )
            for column, value in enumerate(values):
                self.table.setItem(row, column, QTableWidgetItem(value))
            color = themed(SIGNED if fw.signed else UNSIGNED, self.palette())
            self.table.item(row, _STATUS_COLUMN).setForeground(QBrush(color))
        self._mark_installed()
        self._update_buttons()

    def _installed_row(self) -> int | None:
        """The row holding the build that the connected device runs now."""
        device = self._connected
        if device is None or not device.build:
            return None
        installed = (device.product_type, device.build)
        for row, fw in enumerate(self._shown):
            if (fw.identifier, fw.build_id) == installed:
                return row
        return None

    def _mark_installed(self) -> None:
        installed = self._installed_row()
        for row, fw in enumerate(self._shown):
            here = row == installed
            # Say it in words too, so the highlight does not rely on colour.
            self.table.item(row, 0).setText(f"{fw.version} (installed)" if here else fw.version)
            for column in range(self.table.columnCount()):
                item = self.table.item(row, column)
                item.setBackground(QBrush(INSTALLED) if here else QBrush())
                font = item.font()
                font.setBold(here)
                item.setFont(font)

    def _selected(self) -> Firmware | None:
        rows = self.table.selectionModel().selectedRows()
        return self._shown[rows[0].row()] if rows else None

    def _update_buttons(self) -> None:
        idle = self._job is None
        self.fetch_button.setEnabled(idle)
        connected = self._connected is not None and bool(self._connected.product_type)
        self.connected_button.setEnabled(idle and connected)
        self.download_button.setEnabled(idle and self._selected() is not None)
        self.cancel_button.setEnabled(not idle)

    def _browse(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "Save firmware to", self.folder.text())
        if folder:
            self.folder.setText(folder)


def _row(*widgets: QWidget) -> QHBoxLayout:
    row = QHBoxLayout()
    for widget in widgets:
        row.addWidget(widget)
    return row
