"""Extract the AP ticket from a saved SHSH blob.

``idevicerestore -T`` sends the file as it is, so it needs the bare ticket and not
the ``.shsh2`` property list around it.
"""

from __future__ import annotations

import gzip
import plistlib
import zlib
from pathlib import Path
from xml.parsers.expat import ExpatError

_MAX_SIZE = 16 * 1024 * 1024


class TicketError(RuntimeError):
    pass


def load_ticket(path: Path) -> bytes:
    """Return the ticket in a .shsh, .shsh2 or bare IM4M file."""
    try:
        if path.stat().st_size > _MAX_SIZE:
            raise TicketError(f"{path.name} is too large to be an SHSH blob")
        data = path.read_bytes()
        if data[:2] == b"\x1f\x8b":
            data = gzip.decompress(data)
    except (OSError, EOFError, zlib.error) as exc:
        raise TicketError(f"cannot read {path.name}: {exc}") from exc

    if data[:1] == b"\x30" and b"IM4M" in data[:32]:
        return data
    try:
        blob = plistlib.loads(data)
    except (ExpatError, ValueError, plistlib.InvalidFileException) as exc:
        raise TicketError(f"{path.name} is not an SHSH blob") from exc
    if isinstance(blob, dict):
        for key in ("ApImg4Ticket", "APTicket"):  # 64-bit, then 32-bit devices
            if isinstance(blob.get(key), bytes) and blob[key]:
                return blob[key]
    raise TicketError(f"{path.name} does not contain an AP ticket")


def ticket_ecid(ticket: bytes) -> int | None:
    """Return the ECID an IM4M ticket was issued for. None for 32-bit tickets."""
    marker = b"\x16\x04ECID\x02"  # IA5String "ECID", then an INTEGER
    start = ticket.find(marker)
    if start < 0:
        return None
    start += len(marker)
    length = ticket[start] if start < len(ticket) else 0
    value = ticket[start + 1 : start + 1 + length]
    return int.from_bytes(value, "big") if 0 < length <= 9 and len(value) == length else None
