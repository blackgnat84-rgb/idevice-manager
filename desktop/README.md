# iDevice Manager (Rust)

A native rewrite of the Python app in the parent directory, built with
[GPUI](https://gpui.rs). The window and navigation work; the tools are placeholders.
Use the Python app until they are ported.

## Build and run

On Debian or Ubuntu, with the latest stable Rust from [rustup](https://rustup.rs):

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libxcb1-dev libfontconfig-dev libssl-dev mesa-vulkan-drivers
```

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
| Tab, Shift+Tab | Move between controls |
| Ctrl+Q | Quit |

## Layout

    src/state.rs    devices and log, shared by the views
    src/tools.rs    the tools in the sidebar
    src/theme.rs    colours, sizes and fonts
    src/ui/         views; they read state and never run tools themselves

Command-line tools and network code will go in `src/core/`, without depending on GPUI views.
