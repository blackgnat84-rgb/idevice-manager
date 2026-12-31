"""Client for the ipsw.me v4 API."""

from __future__ import annotations

import http.client
import json
import re
import urllib.error
import urllib.request
from dataclasses import dataclass
from urllib.parse import unquote, urlsplit

API_BASE = "https://api.ipsw.me/v4"
_USER_AGENT = "ipsw-client/1.0"
_IDENTIFIER = re.compile(r"[A-Za-z]+\d+,\d+")
# The edgesuite.net host appears in links for very old firmware.
_APPLE_DOMAINS = ("apple.com", "cdn-apple.com", "appldnld.apple.com.edgesuite.net")


class IpswApiError(RuntimeError):
    pass


@dataclass(frozen=True)
class Firmware:
    identifier: str
    version: str
    build_id: str
    size: int
    signed: bool
    url: str
    sha1: str | None = None
    release_date: str | None = None

    @property
    def filename(self) -> str:
        """The CDN file name, reduced to characters safe on every platform."""
        name = unquote(urlsplit(self.url).path).rsplit("/", 1)[-1]
        name = re.sub(r"[^\w.,+-]", "_", name).lstrip(".-")
        return name or f"{self.identifier}_{self.version}_{self.build_id}_Restore.ipsw"


@dataclass(frozen=True)
class DeviceFirmwares:
    identifier: str
    name: str
    firmwares: tuple[Firmware, ...]  # in API order, newest first


def is_apple_url(url: str) -> bool:
    parts = urlsplit(url)
    host = (parts.hostname or "").lower()
    return parts.scheme in ("http", "https") and any(
        host == domain or host.endswith("." + domain) for domain in _APPLE_DOMAINS
    )


def parse_device(payload: object) -> DeviceFirmwares:
    """Validate and convert the JSON body of ``/device/{identifier}``."""
    try:
        identifier = payload["identifier"]  # type: ignore[index]
        firmwares = tuple(
            Firmware(
                identifier=item.get("identifier") or identifier,
                version=item["version"],
                build_id=item["buildid"],
                size=int(item.get("filesize") or 0),
                signed=item["signed"] is True,
                url=item["url"],
                sha1=(item.get("sha1sum") or "").lower() or None,
                release_date=item.get("releasedate"),
            )
            # Omitted for devices that have no IPSW, such as AudioAccessory1,1.
            for item in payload.get("firmwares") or ()  # type: ignore[attr-defined]
        )
        return DeviceFirmwares(identifier, payload.get("name") or identifier, firmwares)  # type: ignore[attr-defined]
    except (KeyError, TypeError, ValueError, AttributeError) as exc:
        raise IpswApiError(f"unexpected response from ipsw.me: {exc!r}") from exc


def fetch_device(
    identifier: str, *, base_url: str = API_BASE, timeout: float = 20
) -> DeviceFirmwares:
    """Fetch every IPSW known for ``identifier`` (e.g. ``iPad7,3``). Blocking."""
    if not _IDENTIFIER.fullmatch(identifier):
        raise IpswApiError(f"'{identifier}' is not a product type such as iPad7,3")
    try:
        body = _get(f"{base_url}/device/{identifier}?type=ipsw", timeout)
    except urllib.error.HTTPError as exc:
        if exc.code == 404:
            raise IpswApiError(f"ipsw.me does not know the device '{identifier}'") from exc
        raise IpswApiError(f"ipsw.me returned HTTP {exc.code}") from exc
    try:
        payload = json.loads(body)
    except ValueError as exc:
        # Unknown devices get HTTP 200 with the plain text "An error occurred."
        raise IpswApiError(
            f"ipsw.me returned no firmware data for '{identifier}'; check the product type"
        ) from exc
    return parse_device(payload)


def fetch_models(*, base_url: str = API_BASE, timeout: float = 20) -> dict[str, str]:
    """Fetch every product type ipsw.me knows and its marketing name. Blocking."""
    try:
        payload = json.loads(_get(f"{base_url}/devices", timeout))
        return {str(item["identifier"]): str(item["name"]) for item in payload}
    except urllib.error.HTTPError as exc:
        raise IpswApiError(f"ipsw.me returned HTTP {exc.code}") from exc
    except (KeyError, TypeError, ValueError) as exc:
        raise IpswApiError(f"unexpected response from ipsw.me: {exc!r}") from exc


def _get(url: str, timeout: float) -> bytes:
    """Raises HTTPError for error statuses and IpswApiError if unreachable."""
    request = urllib.request.Request(
        url, headers={"Accept": "application/json", "User-Agent": _USER_AGENT}
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return response.read()
    except urllib.error.HTTPError:
        raise
    except (OSError, http.client.HTTPException) as exc:
        raise IpswApiError(f"could not reach ipsw.me: {getattr(exc, 'reason', exc)}") from exc
