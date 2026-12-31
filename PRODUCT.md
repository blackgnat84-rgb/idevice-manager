# Product

<!-- impeccable:product-schema 1 -->

## Platform

desktop

Native desktop app (Rust + GPUI), not web or mobile. Linux is the primary target; macOS and Windows are nice to have.

## Users

Hobbyists and tinkerers who revive, restore, downgrade or jailbreak old iPhones, iPads and iPod touches at home. They can follow a guide (ios.cfw.guide, Legacy iOS Kit wiki) but are not experts, and each knows their own device's model and chip only loosely.

## Product Purpose

One open-source desktop front end for the community's iOS command-line tools: see what is connected and in which mode, find and download official firmware, and restore it safely. Success means a hobbyist gets from "device plugged in" to "the right restore, done" without breaking the device or reading five guides.

## Positioning

Like 3uTools or Legacy iOS Kit, but native, open source and Linux-first. Its difference is that it tells the user which restore or downgrade methods actually fit their exact device and target version (chip-aware advice from the tools' own documentation), and refuses unsafe choices before anything touches the device.

## Operating Context

A home computer with the device on a USB cable, often alongside a guide in a browser. Uses usbmuxd, libimobiledevice, irecovery, idevicerestore, futurerestore, turdus merula and aria2c; firmware data comes from AppleDB (api.appledb.dev) and files from Apple's CDN. Restores take minutes to an hour and must not be interrupted once writing starts.

## Capabilities and Constraints

- The product is the Rust app in `desktop/`. The Python app in `src/idevice_manager/` is reference only.
- Built so far: live device detection (Normal, Recovery, DFU, pwned DFU), device info with battery, recovery/reboot/shutdown commands, AppleDB firmware browser with aria2c downloads verified by SHA-256/SHA-1, restore advisor and runner (idevicerestore, futurerestore, turdus merula).
- Wraps external tools rather than reimplementing them; interactive tools (surrealra1n, Legacy iOS Kit) are explained, not run.
- Must never block the window while tools run, and must not let a critical restore be stopped or the app closed.
- Undecided: SSH ramdisk, SHSH blob tools and diagnostics are planned but not built.

## Brand Commitments

Name: iDevice Manager (repository `idevice-manager`). Layout direction requested by the owner: a dense dark desktop shell inspired by Discord's "Phoenix" layout (titlebar, device rail, tool sidebar, main view, log drawer).

## Evidence on Hand

No users, testimonials or benchmarks yet. Tested so far only with simulated tools and one iPad mini (iPad2,7) on iOS 8.4.1.

## Product Principles

1. Safety first: check before acting, say plainly what a step will erase, and never interrupt a write to the device.
2. Honest advice: only recommend methods the tools' documentation supports; say when the app only explains a method.
3. Show the real state: what is connected, in which mode, and what the tools are doing, with their output one click away.
4. Wrap, don't reinvent: lean on the community tools and credit them.
