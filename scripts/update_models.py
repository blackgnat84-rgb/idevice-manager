"""Regenerate the bundled models.json files from the ipsw.me device list."""

from __future__ import annotations

import json
import re
import urllib.request
from pathlib import Path

_ROOT = Path(__file__).parents[1]
TARGETS = [
    _ROOT / "src/idevice_manager/devices/models.json",
    _ROOT / "desktop/assets/models.json",
]


def _board_name(name: str) -> str:
    # Older entries are all lower case. In N71mAP the lower-case m is meaningful.
    return name.upper() if name.islower() else name


def main() -> None:
    request = urllib.request.Request(
        "https://api.ipsw.me/v4/devices", headers={"User-Agent": "ipsw-client/1.0"}
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        devices = json.load(response)
    names = {d["identifier"]: d["name"] for d in devices}
    boards = {
        f"{b['cpid']:04x}:{b['bdid']:02x}": [d["identifier"], _board_name(b["boardconfig"])]
        for d in devices
        for b in d.get("boards") or []
    }
    data = {"names": dict(sorted(names.items())), "boards": dict(sorted(boards.items()))}
    text = json.dumps(data, indent=1, ensure_ascii=False)
    # One board per line, to keep diffs readable.
    text = re.sub(r'\[\s+(".*?"),\s+(".*?")\s+\]', r"[\1, \2]", text)
    for target in TARGETS:
        target.write_text(text + "\n", encoding="utf-8")
    print(f"{len(names)} devices, {len(boards)} boards")


if __name__ == "__main__":
    main()
