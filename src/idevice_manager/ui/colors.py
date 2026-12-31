"""Status colours that stay readable in light and dark themes."""

from __future__ import annotations

from PyQt6.QtGui import QColor, QPalette

SIGNED = ("#1a7f37", "#4ac26b")  # light theme, dark theme
UNSIGNED = ("#8a5a5a", "#b89090")
INSTALLED = QColor(9, 105, 218, 45)  # a tint that works on either background

# White text goes on top of these.
MODE_BADGES = {
    "Normal": "#1a7f37",
    "Recovery": "#9a6700",
    "DFU": "#0969da",
    "WTF": "#57606a",
}
PWNED_BADGE = "#8250df"


def themed(pair: tuple[str, str], palette: QPalette) -> QColor:
    dark = palette.color(QPalette.ColorRole.Base).lightness() < 128
    return QColor(pair[dark])
