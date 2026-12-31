# iDevice Manager (Rust)

A native rewrite of the Python app in the parent directory, built with
[GPUI](https://gpui.rs). It detects devices, restarts them or changes their mode, and restores
firmware. The other tools are placeholders. Use the Python app until they are ported.

## Build and run

On Debian or Ubuntu, with the latest stable Rust from [rustup](https://rustup.rs):

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libxcb1-dev libfontconfig-dev libssl-dev mesa-vulkan-drivers
```

It runs these command-line tools, looking in the directory named by `IDM_TOOLS_DIR` first and
then in `PATH`:

```bash
sudo apt install libimobiledevice-utils irecovery usbmuxd idevicerestore
```

Restore / Flash also runs `futurerestore` and turdus merula (`turdusra1n`, `turdus_merula`) when
they are installed; it shows which are missing. It explains surrealra1n and Legacy iOS Kit
methods but does not run them, because both are interactive menus.

```bash
cargo run
```

The first build takes several minutes. To see the interface with made-up devices:

```bash
cargo run -- --demo
```

GPUI needs a working Vulkan or OpenGL driver. On X11 desktops without a compositor or GTK frame
support, the system titlebar appears above the app's own.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+1 to Ctrl+6 | Open a tool, in sidebar order |
| Ctrl+` | Show or hide the log |
| Esc | Cancel a confirmation |
| Tab, Shift+Tab | Move between controls |
| Ctrl+Q | Quit |

## Layout

    src/core/process.rs    finds and runs the command-line tools
    src/core/device/       device model, parsers, USB poller and device commands
    src/core/restore/      restore advisor, IPSW and blob reading, restore runner
    src/state.rs           devices and log, shared by the views
    src/tools.rs           the tools in the sidebar
    src/theme.rs           colours, sizes and fonts
    src/ui/                views; they read state and never run tools themselves

`src/core/` does not depend on GPUI. It runs on its own Tokio threads and reports through a
channel, so it cannot block the window. One task does both the polling and the device commands,
so a command never competes with a query for the device. New code that talks to a device should
go through that task too.

On Linux, devices in recovery and DFU mode are read from sysfs, which does not open the device
and sees all of them. Elsewhere `irecovery -q` reports only one.
