"""Read what an IPSW file is for, without extracting it."""

from __future__ import annotations

import plistlib
import zipfile
from dataclasses import dataclass
from pathlib import Path
from xml.parsers.expat import ExpatError


class IpswError(RuntimeError):
    pass


@dataclass(frozen=True)
class IpswInfo:
    version: str
    build: str
    product_types: frozenset[str]
    behaviors: frozenset[str]  # "Erase" and "Update"; empty if not stated


def inspect_ipsw(path: Path) -> IpswInfo:
    """Read BuildManifest.plist, or Restore.plist in older and custom files."""
    try:
        with zipfile.ZipFile(path) as archive:
            names = set(archive.namelist())
            for name in ("BuildManifest.plist", "Restore.plist"):
                if name in names:
                    manifest = plistlib.loads(archive.read(name))
                    break
            else:
                raise IpswError(f"{path.name} is not an iOS firmware file")
        behaviors = {
            identity.get("Info", {}).get("RestoreBehavior")
            for identity in manifest.get("BuildIdentities", ())
        }
        products = manifest.get("SupportedProductTypes") or [manifest["ProductType"]]
        return IpswInfo(
            version=manifest["ProductVersion"],
            build=manifest["ProductBuildVersion"],
            product_types=frozenset(products),
            behaviors=frozenset(b for b in behaviors if b),
        )
    except OSError as exc:
        raise IpswError(f"cannot read {path}: {exc.strerror or exc}") from exc
    except zipfile.BadZipFile as exc:
        raise IpswError(f"{path.name} is damaged or incomplete") from exc
    except (
        AttributeError,
        ExpatError,
        KeyError,
        TypeError,
        ValueError,
        plistlib.InvalidFileException,
    ) as exc:
        raise IpswError(f"{path.name} has an unreadable manifest: {exc!r}") from exc
