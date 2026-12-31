# Architecture

## Layout

Files marked `*` are planned.

```
src/idevice_manager/
  core/                 no Qt
    process.py          ManagedProcess, ProcessManager
    tools.py            finds external binaries
  devices/              no Qt
    poller.py *         polls normal, recovery and DFU modes; emits attach/detach/change
    info.py *           parses ideviceinfo and irecovery -q output
  firmware/             no Qt
    ipsw_api.py         ipsw.me v4 client
    aria2_parser.py     aria2c readout to progress
    downloader.py       download, resume, verify
  restore/              no Qt
    restorer.py *       builds and runs idevicerestore commands
    log_parser.py *     log lines to restore stages
  ramdisk/              no Qt
    boot.py *           irecovery boot sequence
    tunnel.py *         iproxy lifetime and SSH readiness
  ui/                   the only package that imports Qt
    qt_bridge.py        background work to queued Qt signals
    firmware_view.py    firmware table and download panel
    app.py              main window and shutdown
  cli.py                same core, no GUI
```

## Threading

`ManagedProcess` uses a reader thread per pipe and a supervisor thread that alone
signals and reaps the child. Callbacks run on those threads. `BackgroundJob` runs
blocking work on another thread and reports through Qt signals, which Qt queues onto
the UI thread.

## Rules for tool wrappers

- **Always set a timeout on device queries.** `irecovery -q` waits forever when no
  device is attached.
- **Check that output arrives live.** Tools may block-buffer piped stdout. aria2c does,
  hence `--stderr=true`.
- **Mark flashing as critical.** Set `process.critical = True` before the first
  destructive restore stage. Cancel, timeout and window close then leave it alone.
- **stdin is closed.** `idevicerestore` needs `-y`, which also disables its data-loss
  prompts, so the UI must ask for confirmation itself.
- **Target devices by ECID** (`-i`) once more than one can be attached.

## Notes for the planned modules

- **`-w` is not an upstream `idevicerestore` option.** Upstream 1.0 has `-T/--ticket`
  for an AP ticket and `-c/--custom` for custom firmware. If `-w` is required, choose
  which fork to bundle and detect its options from `--help`.
- **A saved SHSH blob is not enough for most downgrades.** On 64-bit devices the nonce
  must match too, and SEP and baseband compatibility limits the usable versions. The UI
  should explain this before starting.
- **`irecovery` has no `bootx` option.** It is a device command: `irecovery -c bootx`.
- **Ramdisk boot** starts from an existing pwned DFU state. Exploit tools stay external.
