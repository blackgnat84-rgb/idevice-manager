"""Simple line icons for devices, drawn in the current text colour."""

from __future__ import annotations

import re

from PyQt6.QtCore import QPointF, QRectF, Qt
from PyQt6.QtGui import QColor, QIcon, QPainter, QPalette, QPen, QPixmap

_SHAPES = {"iPhone": (0.50, 0.92), "iPod": (0.50, 0.92), "iPad": (0.72, 0.92)}
_OTHER_SHAPE = (0.84, 0.44)  # Apple TV, HomePod and anything unknown
_SCALE = 2  # stays sharp on high-density screens


def has_home_button(product_type: str) -> bool:
    match = re.fullmatch(r"([A-Za-z]+)(\d+),(\d+)", product_type)
    if match is None:
        return False
    family, major, minor = match[1], int(match[2]), int(match[3])
    if family == "iPhone":
        # iPhone X is 10,3 and 10,6. The later two are the second and third SE.
        return (
            major < 10
            or (major == 10 and minor not in (3, 6))
            or (major, minor)
            in {
                (12, 8),
                (14, 6),
            }
        )
    if family == "iPad":
        return major < 8 or major in (11, 12)
    return family == "iPod"


def _draw(product_type: str, size: int, color: QColor) -> QPixmap:
    family = re.match(r"[A-Za-z]*", product_type)[0]
    width, height = (size * part for part in _SHAPES.get(family, _OTHER_SHAPE))
    body = QRectF((size - width) / 2, (size - height) / 2, width, height)
    line = max(1.0, size / 20)

    pixmap = QPixmap(size * _SCALE, size * _SCALE)
    pixmap.setDevicePixelRatio(_SCALE)
    pixmap.fill(Qt.GlobalColor.transparent)
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    painter.setPen(QPen(color, line))
    painter.drawRoundedRect(body, size * 0.09, size * 0.09)
    if family in _SHAPES:
        side = size * 0.07
        chin = size * 0.17 if has_home_button(product_type) else side
        painter.setPen(QPen(color, line / 2))
        painter.drawRect(body.adjusted(side, chin, -side, -chin))
        if chin > side:
            centre = QPointF(body.center().x(), body.bottom() - chin / 2)
            painter.drawEllipse(centre, size * 0.045, size * 0.045)
    else:
        painter.setBrush(color)
        painter.drawEllipse(QPointF(body.right() - size * 0.14, body.center().y()), line, line)
    painter.end()
    return pixmap


def device_icon(product_type: str | None, size: int, palette: QPalette) -> QIcon:
    icon = QIcon(_draw(product_type or "", size, palette.color(QPalette.ColorRole.Text)))
    selected = palette.color(QPalette.ColorRole.HighlightedText)
    icon.addPixmap(_draw(product_type or "", size, selected), QIcon.Mode.Selected)
    return icon
