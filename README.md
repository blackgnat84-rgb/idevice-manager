# iDevice Manager

Desktop utility for managing iOS devices and firmware on Linux, macOS and Windows.
Python 3.10+ with a PyQt6 front end, wrapping standard open-source tools.

**Status:** device detection and firmware downloads have been used with real devices and
servers. Restore, reboot, shutdown and SSH ramdisk boots have only been tested against
simulated tools. Back up a device before restoring it. See
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

A Rust version with a new interface is being built in [desktop/](desktop/README.md).

## Setup

On Debian or Ubuntu:

```bash
sudo apt install aria2 libimobiledevice-utils irecovery usbmuxd idevicerestore libusbmuxd-tools openssh-client libxcb-cursor0
```

```bash
python3 -m venv .venv && .venv/bin/pip install -e '.[gui,dev]'
```

## Use

```bash
.venv/bin/idevice-manager-gui
```

```bash
.venv/bin/idevice-manager devices
```

```bash
.venv/bin/idevice-manager list iPad7,3 --signed
```

```bash
.venv/bin/idevice-manager download iPad7,3 -o ~/Downloads
```

Interrupted downloads resume. Files are renamed from `.part` only after their SHA-1
matches the one published by ipsw.me.

Tools are found on `PATH`. Set `IDM_TOOLS_DIR` to a directory of bundled tools, or
`IDM_ARIA2C` and similar to one specific binary.

## Test

```bash
.venv/bin/pytest
```
