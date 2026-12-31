"""Parse aria2c's console readout.

Example line: ``[#0b524d 11MiB/28MiB(40%) CN:16 DL:5.8MiB ETA:2s]``
"""

from __future__ import annotations

import re
from dataclasses import dataclass

_UNITS = {"": 1, "Ki": 1024, "Mi": 1024**2, "Gi": 1024**3}
_SIZE = r"([\d.]+)((?:[KMG]i)?)B"
_READOUT = re.compile(rf"\[#[0-9a-f]+ {_SIZE}/{_SIZE}(?:\(\d+%\))?(?P<rest>[^\]]*)")
_SPEED = re.compile(rf"\bDL:{_SIZE}")
_CONNECTIONS = re.compile(r"\bCN:(\d+)")
_ETA = re.compile(r"\bETA:(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?")

# From the EXIT STATUS section of aria2c(1).
_EXIT_REASONS = {
    2: "the connection timed out",
    3: "the file was not found on the server",
    5: "the download was too slow",
    6: "a network problem occurred",
    7: "the download was interrupted",
    8: "the server does not support resuming",
    9: "there is not enough disk space",
    16: "the file could not be created",
    17: "a disk I/O error occurred",
    19: "the server name could not be resolved",
    22: "the server returned an unexpected response",
    24: "the server refused authorization",
    29: "the server is overloaded or under maintenance",
}


@dataclass(frozen=True)
class Aria2Progress:
    downloaded: int  # bytes, as rounded by aria2c
    total: int  # 0 until aria2c knows the size
    speed: int  # bytes per second
    connections: int
    eta: int | None  # seconds; aria2c omits it when unknown or nearly done


def _to_bytes(number: str, unit: str) -> int:
    return int(float(number) * _UNITS[unit])


def parse_progress(line: str) -> Aria2Progress | None:
    """Return the progress in ``line``, or None if it is not a readout."""
    match = _READOUT.search(line)
    if match is None:
        return None
    rest = match["rest"]
    speed = _SPEED.search(rest)
    connections = _CONNECTIONS.search(rest)
    eta = _ETA.search(rest)
    seconds = None
    if eta and any(eta.groups()):
        h, m, s = (int(g or 0) for g in eta.groups())
        seconds = h * 3600 + m * 60 + s
    return Aria2Progress(
        downloaded=_to_bytes(match[1], match[2]),
        total=_to_bytes(match[3], match[4]),
        speed=_to_bytes(speed[1], speed[2]) if speed else 0,
        connections=int(connections[1]) if connections else 0,
        eta=seconds,
    )


def describe_exit(code: int) -> str:
    return _EXIT_REASONS.get(code, f"aria2c exited with code {code}")
