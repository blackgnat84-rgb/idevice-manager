# Architecture

## Layout

```
src/idevice_manager/
  core/                 no Qt
    process.py          ManagedProcess, ProcessManager
    tools.py            finds external binaries
  devices/              no Qt
    info.py             Device model and output parsers
    usb.py              finds recovery and DFU devices
    poller.py           polling thread, publishes snapshots
    actions.py          recovery mode, reboot and shutdown
    models.json         product names and board IDs, from scripts/update_models.py
  firmware/             no Qt
    ipsw_api.py         ipsw.me v4 client
    aria2_parser.py     aria2c readout to progress
    downloader.py       download, resume, verify
  restore/              no Qt
    ipsw.py             reads an IPSW's manifest
    ticket.py           extracts the AP ticket from SHSH blobs
    restorer.py         checks and runs restores
    log_parser.py       log lines to restore stages
  ramdisk/              no Qt
    files.py            boot files, matched by name
    boot.py             irecovery boot sequence
    tunnel.py           iproxy lifetime, SSH readiness, terminal
  ui/                   the only package that imports Qt
    qt_bridge.py        background work to queued Qt signals
    device_view.py      attached devices and control buttons
    device_icon.py      drawn device icons
    model_combo.py      searchable device picker
    colors.py           status colours for light and dark themes
    firmware_view.py    firmware table and download panel
    restore_view.py     restore options, confirmation and progress
    ramdisk_view.py     boot files, boot and SSH tunnel
    widgets.py          file picker and shared log drawer
    app.py              main window, tab locking and shutdown
  cli.py                same core, no GUI
```

## Threading

`ManagedProcess` uses a reader thread per pipe and a supervisor thread that alone
signals and reaps the child. Callbacks run on those threads. `BackgroundJob` runs
blocking work on another thread and reports through Qt signals, which Qt queues onto
the UI thread.

## Rules for tool wrappers

- **Always set a timeout on device queries.** `irecovery` retries for 6 seconds when no
  device is attached, and a device can stop responding mid-query.
- **Hold `poller.exclusive()` while talking to a device.** Restores and ramdisk boots
  must not compete with polling.
- **Do not trust exit codes alone.** `ideviceenterrecovery` exits 0 and prints a success
  line even after a failure. `irecovery -n` reports nothing when it fails.
- **Check that output arrives live.** Tools may block-buffer piped stdout. aria2c does,
  hence `--stderr=true`.
- **Mark flashing as critical.** Set `process.critical = True` before the first
  destructive restore stage. Cancel, timeout and window close then leave it alone.
- **stdin is closed.** `idevicerestore` needs `-y`, which also disables its data-loss
  prompts, so the UI must ask for confirmation itself.
- **Target devices by ECID** (`-i`) once more than one can be attached.

## Device detection

Normal mode uses `idevice_id` and `ideviceinfo`. Recovery and DFU differ by platform:

- **Linux** reads the USB serial string from sysfs. This never opens the device and sees
  all of them.
- **macOS and Windows** run `irecovery -q` every 5 seconds. It opens the device and
  reports only the first one, so a second recovery or DFU device is not shown.

`ideviceinfo` makes an unpaired device show its Trust prompt. If the user declines, the
poller does not ask again until they press Refresh.

The device selected on the Device tab is copied to the Firmware tab once, when it is
first seen. After that the user's own choice stays until another device is selected.

Battery health is `NominalChargeCapacity` (or `AppleRawMaxCapacity`) divided by
`DesignCapacity`. It is an estimate and can differ from the figure in iOS Settings.

## Restore

- `restorer.prepare()` checks everything first and changes nothing. `Restorer.run()` then
  runs `idevicerestore -y -P -i <ECID>`.
- `-y` disables the tool's own downgrade warning, and without an Update variant it falls
  back to any variant, which may erase. `prepare()` refuses both cases.
- Stop works until `progress: 1 0.9`, when the device leaves recovery. From then on the
  process is critical and nothing in the app stops it.
- **`-T` does not install unsigned firmware.** It only replaces the root ticket sent late
  in the restore, and Apple must still sign everything else. So a blob is accepted only
  with `-c`, which skips signing and needs an exploited device and a custom IPSW.
- `-T` sends the file as it is, so `ticket.py` extracts the bare ticket from `.shsh2`.
- Upstream has no `-w` option.

## Ramdisk

- The boot order follows idevicerestore's own. After iBSS the device returns in DFU or
  recovery mode; iBEC needs `go` only in recovery mode.
- `irecovery -f` exits 0 even when the upload fails, so uploads run with `-v` and must
  report "completed successfully".
- Exploit tools stay external. The device must already be in pwned DFU mode.
- `iproxy` accepts connections whether or not the device answers, so readiness means
  receiving an SSH banner.
