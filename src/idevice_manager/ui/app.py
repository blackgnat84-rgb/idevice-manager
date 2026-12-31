"""GUI entry point."""

from __future__ import annotations

import sys

from PyQt6.QtGui import QCloseEvent
from PyQt6.QtWidgets import QApplication, QMainWindow, QMessageBox, QTabWidget

from ..core.process import ProcessManager
from .device_view import DeviceView
from .firmware_view import FirmwareView


class MainWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("iDevice Manager")
        self.resize(900, 660)
        self.processes = ProcessManager()
        self.firmware = FirmwareView(self.processes)
        self.devices = DeviceView(self.processes)
        self.devices.firmware_requested.connect(self._find_firmware)
        self.devices.current_changed.connect(self.firmware.set_connected)
        self.tabs = QTabWidget()
        self.tabs.addTab(self.devices, "Device")
        self.tabs.addTab(self.firmware, "Firmware")
        self.setCentralWidget(self.tabs)
        self.devices.poller.start()
        self.firmware.load_models()

    def _find_firmware(self, product_type: str) -> None:
        self.tabs.setCurrentWidget(self.firmware)
        self.firmware.show_device(product_type)

    def closeEvent(self, event: QCloseEvent) -> None:
        if any(p.critical for p in self.processes.active):
            QMessageBox.warning(
                self,
                "Operation in progress",
                "A device is being flashed. Closing now could leave it unusable "
                "until it is restored. Wait for it to finish.",
            )
            event.ignore()
            return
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
