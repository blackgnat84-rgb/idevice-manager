"""GUI entry point."""

from __future__ import annotations

import sys

from PyQt6.QtGui import QCloseEvent
from PyQt6.QtWidgets import QApplication, QMainWindow, QMessageBox

from ..core.process import ProcessManager
from .firmware_view import FirmwareView


class MainWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("iDevice Manager")
        self.resize(860, 600)
        self.processes = ProcessManager()
        self.firmware = FirmwareView(self.processes)
        self.setCentralWidget(self.firmware)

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
