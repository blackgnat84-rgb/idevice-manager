"""GUI entry point."""

from __future__ import annotations

import sys

from PyQt6.QtGui import QCloseEvent
from PyQt6.QtWidgets import (
    QApplication,
    QMainWindow,
    QMessageBox,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

from ..core.process import ProcessManager
from .device_view import DeviceView
from .firmware_view import FirmwareView
from .ramdisk_view import RamdiskView
from .restore_view import RestoreView
from .widgets import LogDrawer


class MainWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("iDevice Manager")
        self.resize(900, 700)
        self.processes = ProcessManager()
        self.firmware = FirmwareView(self.processes)
        self.devices = DeviceView(self.processes)
        self.devices.firmware_requested.connect(self._find_firmware)
        self.devices.current_changed.connect(self.firmware.set_connected)
        self.restore = RestoreView(self.processes, self.devices.poller)
        self.ramdisk = RamdiskView(self.processes, self.devices.poller)
        for view in (self.restore, self.ramdisk):
            self.devices.current_changed.connect(view.set_device)
        self.firmware.downloaded.connect(self.restore.set_last_download)
        for view in (self.devices, self.restore, self.ramdisk):
            view.busy_changed.connect(self._update_locks)

        self.log = LogDrawer()
        for view in (self.firmware, self.restore, self.ramdisk):
            view.log_line.connect(self.log.append)
        for view in (self.restore, self.ramdisk):
            view.busy_changed.connect(self._open_log)
        self.tabs = QTabWidget()
        self.tabs.addTab(self.devices, "Device")
        self.tabs.addTab(self.firmware, "Firmware")
        self.tabs.addTab(self.restore, "Restore")
        self.tabs.addTab(self.ramdisk, "SSH Ramdisk")
        central = QWidget()
        layout = QVBoxLayout(central)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.addWidget(self.tabs, 1)
        layout.addWidget(self.log)
        self.setCentralWidget(central)
        self.devices.poller.start()
        self.firmware.load_models()

    def _find_firmware(self, product_type: str) -> None:
        self.tabs.setCurrentWidget(self.firmware)
        self.firmware.show_device(product_type)

    def _update_locks(self, _busy: bool) -> None:
        """Let only one tab at a time send commands to a device."""
        views = (self.devices, self.restore, self.ramdisk)
        for view in views:
            view.set_locked(any(other.busy for other in views if other is not view))

    def _open_log(self, busy: bool) -> None:
        if busy:
            self.log.open()

    def _is_flashing(self) -> bool:
        return any(p.critical for p in self.processes.active)

    def closeEvent(self, event: QCloseEvent) -> None:
        if not self._is_flashing() and (self.restore.busy or self.ramdisk.busy):
            answer = QMessageBox.question(
                self,
                "Operation in progress",
                "Stop the running operation and quit? The device may stay in recovery or DFU mode.",
            )
            if answer != QMessageBox.StandardButton.Yes:
                event.ignore()
                return
        # Ask the restore to stop first: it may turn critical in the meantime.
        if not self._is_flashing():
            self.restore.close_job()
        if self._is_flashing():
            QMessageBox.warning(
                self,
                "Operation in progress",
                "A device is being flashed. Closing now could leave it unusable "
                "until it is restored. Wait for it to finish.",
            )
            event.ignore()
            return
        self.ramdisk.close_job()
        self.devices.poller.stop()
        self.firmware.close_job()
        self.processes.shutdown()
        event.accept()


def main() -> int:
    app = QApplication(sys.argv)
    window = MainWindow()
    window.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
