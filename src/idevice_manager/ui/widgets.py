"""Small widgets shared by the tabs."""

from __future__ import annotations

from pathlib import Path

from PyQt6.QtCore import pyqtSignal
from PyQt6.QtWidgets import (
    QCheckBox,
    QFileDialog,
    QHBoxLayout,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QVBoxLayout,
    QWidget,
)


def hbox(*widgets: QWidget, stretch: bool = False) -> QHBoxLayout:
    layout = QHBoxLayout()
    for widget in widgets:
        layout.addWidget(widget)
    if stretch:
        layout.addStretch()
    return layout


class FilePicker(QWidget):
    """A path field with a Browse button."""

    changed = pyqtSignal()

    def __init__(self, title: str, name_filter: str, placeholder: str = "") -> None:
        super().__init__()
        self._title = title
        self._filter = f"{name_filter};;All files (*)"
        self.edit = QLineEdit(placeholderText=placeholder)
        self.edit.setClearButtonEnabled(True)
        self.button = QPushButton("Browse…")
        layout = QHBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.addWidget(self.edit, 1)
        layout.addWidget(self.button)
        self.edit.textChanged.connect(self.changed)
        self.button.clicked.connect(self._browse)

    def path(self) -> Path | None:
        text = self.edit.text().strip()
        return Path(text).expanduser() if text else None

    def set_path(self, path: Path | None) -> None:
        self.edit.setText(str(path) if path else "")

    def _browse(self) -> None:
        current = self.path()
        start = str(current.parent) if current else ""
        name, _ = QFileDialog.getOpenFileName(self, self._title, start, self._filter)
        if name:
            self.edit.setText(name)


class LogDrawer(QWidget):
    """The collapsible log at the bottom of the window, shared by every tab."""

    def __init__(self) -> None:
        super().__init__()
        self.toggle = QCheckBox("Show log")
        self.text = QPlainTextEdit(readOnly=True)
        self.text.setMaximumBlockCount(5000)
        self.text.setFixedHeight(170)
        self.text.hide()
        layout = QVBoxLayout(self)
        layout.setContentsMargins(9, 0, 9, 6)
        layout.addWidget(self.toggle)
        layout.addWidget(self.text)
        self.toggle.toggled.connect(self.text.setVisible)

    def append(self, line: str) -> None:
        self.text.appendPlainText(line)

    def open(self) -> None:
        self.toggle.setChecked(True)
