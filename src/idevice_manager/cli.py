"""Command-line front end for the firmware downloader."""

from __future__ import annotations

import argparse
import sys
import threading

from .core.process import ProcessManager
from .core.tools import ToolNotFoundError
from .firmware.downloader import DownloadError, DownloadProgress, IpswDownloader, Phase
from .firmware.ipsw_api import IpswApiError, fetch_device
from .formatting import format_duration, format_size


def _show_progress(p: DownloadProgress) -> None:
    text = f"{p.phase.value} {p.fraction:6.1%}  {format_size(p.done)}/{format_size(p.total)}"
    if p.phase is Phase.DOWNLOADING:
        text += f"  {format_size(p.speed)}/s  ETA {format_duration(p.eta)}"
    print(f"\r{text:<78}", end="", file=sys.stderr, flush=True)


def _list(args: argparse.Namespace) -> None:
    device = fetch_device(args.identifier)
    print(f"{device.name} ({device.identifier})")
    for fw in device.firmwares:
        if fw.signed or not args.signed:
            status = "signed" if fw.signed else "unsigned"
            print(f"{fw.version:<10} {fw.build_id:<12} {format_size(fw.size):>10}  {status}")


def _download(args: argparse.Namespace) -> None:
    device = fetch_device(args.identifier)
    if args.build:
        matches = [f for f in device.firmwares if f.build_id.lower() == args.build.lower()]
    else:
        matches = [f for f in device.firmwares if f.signed]
    if not matches:
        raise DownloadError(f"no matching firmware for {args.identifier}")
    firmware = matches[0]
    print(f"{device.name}: {firmware.version} ({firmware.build_id})")

    processes = ProcessManager()
    cancel = threading.Event()
    try:
        result = IpswDownloader(processes).download(
            firmware, args.output, on_progress=_show_progress, cancel=cancel
        )
    except KeyboardInterrupt:
        cancel.set()
        processes.shutdown()
        raise
    finally:
        print(file=sys.stderr)
    note = "SHA-1 verified" if result.verified else "NOT verified: no SHA-1 published"
    print(f"{result.path} ({note})")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="idevice-manager")
    commands = parser.add_subparsers(required=True)

    listing = commands.add_parser("list", help="list firmware for a product type")
    listing.add_argument("identifier", help="for example iPad7,3")
    listing.add_argument("--signed", action="store_true", help="only signed firmware")
    listing.set_defaults(run=_list)

    download = commands.add_parser("download", help="download and verify an IPSW")
    download.add_argument("identifier", help="for example iPad7,3")
    download.add_argument("--build", help="build ID (default: newest signed)")
    download.add_argument("-o", "--output", default=".", help="destination directory")
    download.set_defaults(run=_download)

    args = parser.parse_args(argv)
    try:
        args.run(args)
    except (IpswApiError, DownloadError, ToolNotFoundError, OSError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("cancelled; run the same command to resume", file=sys.stderr)
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
