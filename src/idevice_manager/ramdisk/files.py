"""The boot files of a ramdisk, and matching them by file name."""

from __future__ import annotations

import enum
from collections.abc import Mapping
from pathlib import Path


class Component(enum.Enum):
    IBSS = "iBSS"
    IBEC = "iBEC"
    DEVICE_TREE = "DeviceTree"
    KERNELCACHE = "Kernelcache"
    RAMDISK = "Ramdisk"
    TRUSTCACHE = "Trustcache"


REQUIRED = tuple(c for c in Component if c is not Component.TRUSTCACHE)

# Checked in order, so "ramdisk.dmg.trustcache" is not taken for a ramdisk.
_PATTERNS = (
    (Component.TRUSTCACHE, ("trustcache",)),
    (Component.IBSS, ("ibss",)),
    (Component.IBEC, ("ibec",)),
    (Component.DEVICE_TREE, ("devicetree", "dtree", "dtre")),
    (Component.KERNELCACHE, ("kernelcache", "kernel", "krnl")),
    (Component.RAMDISK, ("ramdisk", "rdsk", ".dmg")),
)
_IGNORED_SUFFIXES = {".txt", ".md", ".plist", ".sh", ".log", ".json", ".ipsw", ".zip"}


def identify(name: str) -> Component | None:
    lowered = name.lower()
    if lowered.startswith(".") or Path(lowered).suffix in _IGNORED_SUFFIXES:
        return None
    for component, patterns in _PATTERNS:
        if any(pattern in lowered for pattern in patterns):
            return component
    return None


def match_folder(
    folder: Path, hardware_model: str | None = None
) -> tuple[dict[Component, Path], dict[Component, list[Path]]]:
    """Return the matched files, and the candidates where the choice is unclear.

    If several files match, the ones naming the device's board win.
    """
    candidates: dict[Component, list[Path]] = {}
    for path in sorted(folder.iterdir()):
        component = identify(path.name) if path.is_file() else None
        if component is not None:
            candidates.setdefault(component, []).append(path)

    board = (hardware_model or "").lower().removesuffix("ap")
    matched, unclear = {}, {}
    for component, paths in candidates.items():
        if len(paths) > 1 and board:
            paths = [p for p in paths if board in p.name.lower()] or paths
        if len(paths) == 1:
            matched[component] = paths[0]
        else:
            unclear[component] = paths
    return matched, unclear


def missing(files: Mapping[Component, Path]) -> list[Component]:
    return [c for c in REQUIRED if c not in files]
