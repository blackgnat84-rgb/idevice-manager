"""Searchable device picker that also accepts a typed product type."""

from __future__ import annotations

import re
from collections.abc import Mapping

from PyQt6.QtCore import Qt
from PyQt6.QtWidgets import QComboBox, QCompleter, QSizePolicy, QWidget

_FAMILY_ORDER = ("iPhone", "iPad", "iPod")


def _sort_key(identifier: str) -> tuple:
    match = re.fullmatch(r"([A-Za-z]+)(\d+),(\d+)", identifier)
    if match is None:
        return (len(_FAMILY_ORDER) + 1, identifier, 0, 0)
    family = match[1]
    known = family in _FAMILY_ORDER
    order = _FAMILY_ORDER.index(family) if known else len(_FAMILY_ORDER)
    return (order, family, -int(match[2]), int(match[3]))  # newest generation first


class ModelComboBox(QComboBox):
    def __init__(self, models: Mapping[str, str], parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setEditable(True)
        self.setInsertPolicy(QComboBox.InsertPolicy.NoInsert)
        self.setMaxVisibleItems(20)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        self.lineEdit().setPlaceholderText("Search for a device, or type iPad7,3")
        self.completer().setFilterMode(Qt.MatchFlag.MatchContains)
        self.completer().setCompletionMode(QCompleter.CompletionMode.PopupCompletion)
        self._models: dict[str, str] = {}
        self.set_models(models)

    def set_models(self, models: Mapping[str, str]) -> None:
        """Replace the list, keeping whatever is typed or selected."""
        if models == self._models:
            return
        text = self.currentText()
        self._models = dict(models)
        self.blockSignals(True)
        self.clear()
        for identifier in sorted(models, key=_sort_key):
            self.addItem(f"{models[identifier]} ({identifier})", identifier)
        self.setCurrentIndex(self.findText(text) if text else -1)
        self.setEditText(text)
        self.blockSignals(False)

    def product_type(self) -> str:
        """The product type for the current text, or the text itself if unknown."""
        text = self.currentText().strip()
        if match := re.search(r"\(([A-Za-z]+\d+,\d+)\)$", text):
            return match[1]
        wanted = text.casefold()
        for identifier, name in self._models.items():
            if wanted in (identifier.casefold(), name.casefold()):
                return identifier
        return text

    def set_product_type(self, product_type: str) -> None:
        index = self.findData(product_type)
        if index >= 0:
            self.setCurrentIndex(index)
            self.setEditText(self.itemText(index))
        else:
            self.setEditText(product_type)

    def is_being_edited(self) -> bool:
        return self.lineEdit().hasFocus() and self.lineEdit().isModified()
