"""Device model, and parsers for what the command-line tools report."""

from __future__ import annotations

import enum
import functools
import json
import plistlib
import re
from collections.abc import Mapping
from dataclasses import dataclass
from importlib import resources
from xml.parsers.expat import ExpatError


class Mode(enum.Enum):
    NORMAL = "Normal"
    RECOVERY = "Recovery"
    DFU = "DFU"
    WTF = "WTF"


class Access(enum.Enum):
    """How much of a device in normal mode can be read."""

    READY = "Ready"
    LOADING = "Reading device information…"
    LOCKED = "Unlock the device to continue"
    TRUST_PENDING = "Tap Trust on the device"
    TRUST_DENIED = "This computer was not trusted. Refresh to ask again"
    ERROR = "Could not read the device"


@dataclass(frozen=True)
class Battery:
    level: int | None = None  # percent
    charging: bool | None = None
    health: int | None = None  # percent of design capacity, an estimate
    cycles: int | None = None


@dataclass(frozen=True)
class Device:
    key: str  # stable while the device stays attached in one mode
    mode: Mode
    access: Access = Access.READY
    detail: str | None = None  # the tool's own message when access is ERROR
    udid: str | None = None
    ecid: int | None = None
    product_type: str | None = None
    hardware_model: str | None = None  # board name, such as J207AP
    name: str | None = None
    serial: str | None = None
    ios_version: str | None = None
    build: str | None = None
    activation: str | None = None
    battery: Battery | None = None
    pwned: str | None = None  # exploit name reported in pwned DFU

    @property
    def model_name(self) -> str:
        return model_name(self.product_type) or self.product_type or "Unknown device"

    @property
    def mode_label(self) -> str:
        return f"Pwned {self.mode.value}" if self.pwned else self.mode.value

    @property
    def ecid_hex(self) -> str | None:
        return None if self.ecid is None else f"0x{self.ecid:X}"


@functools.cache
def _models() -> dict[str, dict]:
    text = resources.files(__package__).joinpath("models.json").read_text(encoding="utf-8")
    return json.loads(text)


def model_name(product_type: str | None) -> str | None:
    return _models()["names"].get(product_type or "")


def known_models() -> dict[str, str]:
    """Every bundled product type and its marketing name."""
    return dict(_models()["names"])


def lookup_board(cpid: int, bdid: int) -> tuple[str | None, str | None]:
    """Return the product type and hardware model for a chip and board ID."""
    product, model = _models()["boards"].get(f"{cpid:04x}:{bdid:02x}", (None, None))
    return product, model


# -- normal mode ------------------------------------------------------------

# lockdownd error codes, from libimobiledevice/lockdown.h.
_ACCESS_BY_CODE = {
    -17: Access.LOCKED,
    -18: Access.TRUST_DENIED,
    -19: Access.TRUST_PENDING,
}


def access_from_error(message: str) -> Access:
    """Classify ``ERROR: Could not connect to lockdownd: <text> (<code>)``."""
    match = re.search(r"\((-\d+)\)\s*$", message)
    return _ACCESS_BY_CODE.get(int(match[1]), Access.ERROR) if match else Access.ERROR


def parse_plist(lines: tuple[str, ...]) -> dict:
    """Parse XML plist output. Returns {} if it is not a plist dictionary."""
    try:
        value = plistlib.loads("\n".join(lines).encode(), fmt=plistlib.FMT_XML)
    except (plistlib.InvalidFileException, ExpatError, ValueError, IndexError):
        return {}
    return value if isinstance(value, dict) else {}


def device_from_lockdown(
    udid: str,
    values: Mapping,
    access: Access = Access.READY,
    detail: str | None = None,
    battery: Battery | None = None,
) -> Device:
    ecid = values.get("UniqueChipID")
    return Device(
        key=udid,
        mode=Mode.NORMAL,
        access=access,
        detail=detail,
        udid=udid,
        ecid=ecid if isinstance(ecid, int) else None,
        product_type=values.get("ProductType"),
        hardware_model=values.get("HardwareModel"),
        name=values.get("DeviceName"),
        serial=values.get("SerialNumber"),
        ios_version=values.get("ProductVersion"),
        build=values.get("BuildVersion"),
        activation=values.get("ActivationState"),
        battery=battery,
    )


def parse_battery(level: Mapping, registry: Mapping) -> Battery | None:
    """Combine the lockdown battery domain with the battery's IORegistry entry."""
    entry = registry.get("IORegistry", registry)
    entry = entry if isinstance(entry, Mapping) else {}
    nested = entry.get("BatteryData")
    nested = nested if isinstance(nested, Mapping) else {}

    def number(key: str) -> int | None:
        value = entry.get(key, nested.get(key))
        return value if type(value) is int and value >= 0 else None

    design = number("DesignCapacity")
    # MaxCapacity is not used: recent iOS versions report it as a flat 100.
    current = number("NominalChargeCapacity") or number("AppleRawMaxCapacity")
    health = min(100, round(current * 100 / design)) if design and current else None

    percent = level.get("BatteryCurrentCapacity")
    battery = Battery(
        level=percent if type(percent) is int else None,
        charging=level.get("BatteryIsCharging"),
        health=health,
        cycles=number("CycleCount"),
    )
    return None if battery == Battery() else battery


# -- recovery and DFU -------------------------------------------------------


def parse_usb_serial(text: str) -> dict[str, str]:
    """Parse an iBoot USB serial string: ``CPID:8010 ... SRTG:[iBoot-2696.0.0.1.33]``."""
    return {k: v.strip("[]") for k, v in re.findall(r"([A-Z]{4}):(\[[^\]]*\]|\S+)", text)}


def parse_irecovery_query(lines: tuple[str, ...]) -> dict[str, str]:
    """Parse ``irecovery -q`` output: ``CPID: 0x8010`` and so on."""
    fields = {}
    for line in lines:
        key, separator, value = line.partition(":")
        value = value.strip()
        if separator and value and value != "N/A":
            fields[key.strip()] = value
    return fields


def _hex(value: str | None) -> int | None:
    try:
        return int(value, 16) if value else None
    except ValueError:
        return None


def device_from_iboot(mode: Mode, fields: Mapping[str, str], fallback_key: str) -> Device:
    ecid = _hex(fields.get("ECID")) or None
    cpid, bdid = _hex(fields.get("CPID")), _hex(fields.get("BDID"))
    product = model = None
    if cpid is not None and bdid is not None:
        product, model = lookup_board(cpid, bdid)
    return Device(
        key=f"{mode.name}:{ecid:x}" if ecid else fallback_key,
        mode=mode,
        ecid=ecid,
        product_type=product or fields.get("PRODUCT"),
        hardware_model=model or fields.get("MODEL"),
        serial=fields.get("SRNM"),
        pwned=fields.get("PWND"),
    )
