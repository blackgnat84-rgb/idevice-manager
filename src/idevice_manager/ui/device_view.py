"""Attached devices, their details and control buttons."""

from __future__ import annotations

from collections.abc import Callable

from PyQt6.QtCore import QObject, QSize, Qt, pyqtSignal
from PyQt6.QtWidgets import (
    QFormLayout,
    QFrame,
    QHBoxLayout,
    QLabel,
    QListWidget,
    QListWidgetItem,
    QMessageBox,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from ..core.process import ProcessManager
from ..devices import actions
from ..devices.info import Access, Battery, Device, Mode
from ..devices.poller import DevicePoller, Snapshot
from .colors import MODE_BADGES, PWNED_BADGE
from .device_icon import device_icon
from .qt_bridge import BackgroundJob
from .widgets import hbox

_NO_DEVICE = "Connect an iPhone, iPad or iPod touch with a USB cable."
_LIST_ICON = 36
_LARGE_ICON = 72


class _Bridge(QObject):
    changed = pyqtSignal(object)


class DeviceView(QWidget):
    firmware_requested = pyqtSignal(str)  # product type
    busy_changed = pyqtSignal(bool)
    current_changed = pyqtSignal(object)  # the selected Device, or None

    def __init__(self, processes: ProcessManager, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._processes = processes
        self._devices: tuple[Device, ...] = ()
        self._current: Device | None = None
        self._problem: str | None = None
        self._job: BackgroundJob | None = None
        self._locked = False
        self._bridge = _Bridge()
        self._bridge.changed.connect(self.show_snapshot)
        self.poller = DevicePoller(processes, self._bridge.changed.emit)

        self.list = QListWidget()
        self.list.setMaximumWidth(260)
        self.list.setIconSize(QSize(_LIST_ICON, _LIST_ICON))
        self.picture = QLabel()
        self.title = QLabel()
        font = self.title.font()
        font.setPointSizeF(font.pointSizeF() * 1.4)
        font.setBold(True)
        self.title.setFont(font)
        self.badge = QLabel()
        self.message = QLabel()
        self.message.setWordWrap(True)
        self.fields = {
            name: QLabel()
            for name in (
                "Name",
                "Product type",
                "Hardware model",
                "ECID (hex)",
                "ECID (decimal)",
                "Serial number",
                "UDID",
                "iOS version",
                "Activation",
                "Battery",
                "Battery health",
            )
        }
        form = QFormLayout()
        for name, label in self.fields.items():
            label.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
            form.addRow(name, label)
        # Device names are free text; never let one be rendered as markup.
        for label in (self.title, self.message, *self.fields.values()):
            label.setTextFormat(Qt.TextFormat.PlainText)

        self.enter_button = QPushButton("Enter recovery mode")
        self.exit_button = QPushButton("Exit recovery mode")
        self.reboot_button = QPushButton("Reboot")
        self.shutdown_button = QPushButton("Shut down")
        self.firmware_button = QPushButton("Find firmware")
        self.refresh_button = QPushButton("Refresh")
        self.status = QLabel()
        self.status.setWordWrap(True)
        self.status.setTextFormat(Qt.TextFormat.PlainText)

        controls = hbox(
            self.enter_button,
            self.exit_button,
            self.reboot_button,
            self.shutdown_button,
            stretch=True,
        )
        tools = hbox(self.firmware_button, self.refresh_button, stretch=True)
        heading = QVBoxLayout()
        heading.addWidget(self.title)
        heading.addWidget(self.badge, 0, Qt.AlignmentFlag.AlignLeft)
        heading.addWidget(self.message)
        header = QHBoxLayout()
        header.addWidget(self.picture)
        header.addLayout(heading, 1)
        card = QFrame()
        card.setFrameShape(QFrame.Shape.StyledPanel)
        card_layout = QVBoxLayout(card)
        card_layout.setSpacing(14)
        card_layout.addLayout(header)
        card_layout.addLayout(form)
        details = QVBoxLayout()
        details.addWidget(card)
        details.addStretch()
        details.addWidget(self.status)
        details.addLayout(controls)
        details.addLayout(tools)
        layout = QHBoxLayout(self)
        layout.addWidget(self.list)
        layout.addLayout(details, 1)

        self.list.currentRowChanged.connect(self._select_row)
        self.enter_button.clicked.connect(self.enter_recovery)
        self.exit_button.clicked.connect(self.exit_recovery)
        self.reboot_button.clicked.connect(self.reboot)
        self.shutdown_button.clicked.connect(self.shut_down)
        self.firmware_button.clicked.connect(self._request_firmware)
        self.refresh_button.clicked.connect(self.poller.refresh)
        self.show_snapshot(Snapshot())

    @property
    def busy(self) -> bool:
        return self._job is not None

    def show_snapshot(self, snapshot: Snapshot) -> None:
        self._devices = snapshot.devices
        row = self._row_to_select()
        self.list.blockSignals(True)
        self.list.clear()
        for d in self._devices:
            icon = device_icon(d.product_type, _LIST_ICON, self.palette())
            self.list.addItem(QListWidgetItem(icon, f"{d.name or d.model_name}\n{d.mode_label}"))
        self.list.setCurrentRow(row)
        self.list.blockSignals(False)
        self._problem = snapshot.problem
        self._select_row(row)

    def _row_to_select(self) -> int:
        """Keep the selection, following a device by ECID when it changes mode."""
        old = self._current
        if old is not None:
            for row, device in enumerate(self._devices):
                if device.key == old.key or (old.ecid and device.ecid == old.ecid):
                    return row
        return 0 if self._devices else -1

    def _select_row(self, row: int) -> None:
        device = self._devices[row] if 0 <= row < len(self._devices) else None
        if device is None:
            # Keep the last device in mind: it vanishes briefly while changing mode.
            self.picture.hide()
            self.badge.hide()
            self.title.setText("No device")
            self.message.setText(self._problem or _NO_DEVICE)
            for label in self.fields.values():
                label.setText("–")
        else:
            self._current = device
            icon = device_icon(device.product_type, _LARGE_ICON, self.palette())
            self.picture.setPixmap(icon.pixmap(QSize(_LARGE_ICON, _LARGE_ICON)))
            self.picture.show()
            self.title.setText(device.model_name)
            color = PWNED_BADGE if device.pwned else MODE_BADGES[device.mode.value]
            self.badge.setText(device.mode_label)
            self.badge.setStyleSheet(
                f"background: {color}; color: white; border-radius: 8px; padding: 2px 10px;"
            )
            self.badge.show()
            lines = [_access_message(device), self._problem]
            self.message.setText("\n".join(line for line in lines if line))
            for name, value in _describe(device).items():
                self.fields[name].setText(value or "–")
        self._update_buttons()
        self.current_changed.emit(device)

    def _selected(self) -> Device | None:
        row = self.list.currentRow()
        return self._devices[row] if 0 <= row < len(self._devices) else None

    def set_locked(self, locked: bool) -> None:
        """Disable device commands while another tab uses the device."""
        self._locked = locked
        self._update_buttons()

    def _update_buttons(self) -> None:
        device = self._selected()
        idle = device is not None and self._job is None and not self._locked
        controllable = idle and actions.can_control(device)
        for button in (self.enter_button, self.reboot_button, self.shutdown_button):
            button.setEnabled(controllable)
        self.exit_button.setEnabled(idle and actions.can_exit_recovery(device))
        self.firmware_button.setEnabled(device is not None and bool(device.product_type))

    def _request_firmware(self) -> None:
        device = self._selected()
        if device and device.product_type:
            self.firmware_requested.emit(device.product_type)

    # -- actions -----------------------------------------------------------

    def enter_recovery(self) -> None:
        self._confirm_and_start(
            actions.enter_recovery,
            "Enter recovery mode",
            "Restart {name} into recovery mode? It cannot be used normally until it "
            "leaves recovery mode. No data is erased.",
            "Restarting into recovery mode…",
        )

    def exit_recovery(self) -> None:
        device = self._selected()
        if device is not None and self._job is None and not self._locked:
            self._start(actions.exit_recovery, device, "Restarting into iOS…")

    def reboot(self) -> None:
        self._confirm_and_start(actions.reboot, "Reboot", "Restart {name} now?", "Restarting…")

    def shut_down(self) -> None:
        self._confirm_and_start(
            actions.shut_down,
            "Shut down",
            "Shut down {name}? A device on USB power may start again by itself.",
            "Shutting down…",
        )

    def _confirm_and_start(self, action: Callable, title: str, question: str, status: str) -> None:
        device = self._selected()
        if device is None or self._job or self._locked:
            return
        name = device.name or device.model_name
        answer = QMessageBox.question(self, title, question.replace("{name}", name))
        if answer == QMessageBox.StandardButton.Yes:
            self._start(action, device, status)

    def _start(self, action: Callable, device: Device, status: str) -> None:
        self.status.setText(status)
        self._job = BackgroundJob(lambda job: action(self._processes, self.poller, device))
        self._job.succeeded.connect(self._on_done)
        self._job.failed.connect(self._on_failed)
        self._update_buttons()
        self.busy_changed.emit(True)
        self._job.start()

    def _on_done(self, _result: object) -> None:
        self._job = None
        self.status.setText("Command sent. The device can take a minute to respond.")
        self._update_buttons()
        self.busy_changed.emit(False)

    def _on_failed(self, error: Exception) -> None:
        self._job = None
        self.status.setText(f"Failed: {error}")
        self._update_buttons()
        self.busy_changed.emit(False)


def _access_message(device: Device) -> str | None:
    if device.pwned:
        return f"Exploited with {device.pwned}"
    if device.mode is Mode.DFU:
        return "To leave DFU mode, force restart the device with its buttons."
    if device.access is Access.READY:
        return None
    return f"{device.access.value}: {device.detail}" if device.detail else device.access.value


def _describe(device: Device) -> dict[str, str | None]:
    battery = device.battery or Battery()
    level = None if battery.level is None else f"{battery.level}%"
    if level and battery.charging:
        level += ", charging"
    health = None if battery.health is None else f"about {battery.health}%"
    if battery.cycles is not None:
        health = f"{health or 'unknown'}, {battery.cycles} cycles"
    version = device.ios_version
    if version and device.build:
        version += f" ({device.build})"
    return {
        "Name": device.name,
        "Product type": device.product_type,
        "Hardware model": device.hardware_model,
        "ECID (hex)": device.ecid_hex,
        "ECID (decimal)": None if device.ecid is None else str(device.ecid),
        "Serial number": device.serial,
        "UDID": device.udid,
        "iOS version": version,
        "Activation": device.activation,
        "Battery": level,
        "Battery health": health,
    }
