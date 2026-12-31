//! Desktop utility for managing iOS devices.

mod assets;
mod core;
mod state;
mod theme;
mod tools;
mod ui;

use gpui::{
    App, Bounds, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, prelude::*, px, size,
};
use tokio::runtime::Handle;

use core::device::Poller;
use core::process::Tools;
use state::{Devices, Log};
use ui::Shell;

fn main() {
    let mut demo = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--demo" => demo = true,
            _ => {
                eprintln!("usage: idevice-manager [--demo]\n\n  --demo  show made-up devices");
                std::process::exit(if arg == "--help" { 0 } else { 2 });
            }
        }
    }
    // Runs the command-line tools. Dropping it, after the last window has closed, kills
    // any that are still running.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("could not start the async runtime");
    let handle = runtime.handle().clone();
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx| open_main_window((!demo).then_some(handle), cx));
}

/// Without a runtime, show made-up devices.
fn open_main_window(runtime: Option<Handle>, cx: &mut App) {
    ui::bind_keys(cx);
    // This is a one-window app on every platform, including macOS.
    cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1160.), px(740.)),
            cx,
        ))),
        window_min_size: Some(size(px(820.), px(520.))),
        titlebar: Some(TitlebarOptions {
            title: Some("iDevice Manager".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        app_owns_titlebar_drag: true,
        app_id: Some("idevice-manager".into()),
        ..Default::default()
    };
    let window = cx.open_window(options, move |window, cx| {
        let demo = runtime.is_none();
        let log = cx.new(|_| {
            let mut log = Log::default();
            if demo {
                for i in 1..=200 {
                    log.push("demo", format!("Sample log line {i}"));
                }
            }
            log
        });
        let devices = cx.new(|cx| match runtime {
            Some(runtime) => {
                let (poller, events) = Poller::start(&runtime, Tools::from_env());
                Devices::live(poller, events, log.clone(), cx)
            }
            None => Devices::demo(),
        });
        cx.new(|cx| Shell::new(devices, log, demo, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Err(error) = window.await {
            eprintln!("Could not open the window: {error:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    cx.activate(true);
}
