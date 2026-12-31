"""Locate the external command-line tools the application wraps."""

from __future__ import annotations

import os
import shutil
from pathlib import Path

INSTALL_HINTS = {
    "aria2c": "aria2",
    "idevice_id": "libimobiledevice (Debian/Ubuntu: libimobiledevice-utils)",
    "ideviceinfo": "libimobiledevice (Debian/Ubuntu: libimobiledevice-utils)",
    "ideviceenterrecovery": "libimobiledevice (Debian/Ubuntu: libimobiledevice-utils)",
    "idevicediagnostics": "libimobiledevice (Debian/Ubuntu: libimobiledevice-utils)",
    "irecovery": "libirecovery (Debian/Ubuntu: irecovery)",
    "idevicerestore": "idevicerestore",
    "iproxy": "libusbmuxd (Debian/Ubuntu: libusbmuxd-tools)",
}


class ToolNotFoundError(RuntimeError):
    def __init__(self, name: str) -> None:
        self.name = name
        super().__init__(f"'{name}' was not found. Install {INSTALL_HINTS.get(name, name)}.")


def find_tool(name: str) -> str:
    """Return the path of ``name``.

    Order: ``IDM_<NAME>`` (e.g. ``IDM_ARIA2C``), the ``IDM_TOOLS_DIR`` directory
    (for bundled builds), then ``PATH``.
    """
    override = os.environ.get(f"IDM_{name.upper()}")
    if override:
        if not Path(override).is_file():
            raise ToolNotFoundError(name)
        return override
    bundled = os.environ.get("IDM_TOOLS_DIR")
    path = (shutil.which(name, path=bundled) if bundled else None) or shutil.which(name)
    if path is None:
        raise ToolNotFoundError(name)
    return path
