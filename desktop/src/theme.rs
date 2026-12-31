//! The colour palette and fixed sizes of the shell.

use gpui::{App, Pixels, Rgba, SharedString, px, rgb, rgba};

macro_rules! colors {
    ($($(#[$doc:meta])* $name:ident = $hex:literal;)*) => {
        $($(#[$doc])* pub fn $name() -> Rgba { rgb($hex) })*
    };
}

colors! {
    /// Dark chrome: titlebar, left sidebar, tooltips.
    rail = 0x111111;
    /// Active nav pill.
    nav_active = 0x2a2a2e;
    /// Nav labels on the dark sidebar.
    nav_text = 0xf5f5f7;
    nav_muted = 0xa0a0a5;
    /// Pinned USB status box.
    usb_box = 0x1c1c1f;
    /// Charcoal action tiles on the light workspace.
    tile = 0x1c1c1e;
    /// Text and icons on a dark tile or the accent colour.
    on_dark = 0xffffff;

    /// Light workspace background.
    canvas = 0xf5f5f7;
    /// White content and log cards.
    sidebar = 0xffffff;
    drawer = 0xffffff;
    /// Card borders and dividers.
    border = 0xe5e5ea;
    /// Inner chips and recessed controls on light cards.
    raised = 0xececef;
    /// Dark body text and muted captions on light.
    text = 0x111111;
    text_muted = 0x6e6e73;

    accent = 0x5865f2;
    /// Activity progress bar.
    progress = 0x34c759;
    green = 0x34c759;
    amber = 0xf0a232;
    blue = 0x3478f6;
    purple = 0xaf52de;
    red = 0xff3b30;
}

/// Hover tint on a light surface.
pub fn hover() -> Rgba {
    rgba(0x0000000d)
}

/// Hover tint on the dark sidebar or titlebar.
pub fn nav_hover() -> Rgba {
    rgba(0xffffff14)
}

/// A selected card or chip on the light workspace.
pub fn selected() -> Rgba {
    rgba(0x5865f21f)
}

pub const TITLEBAR_HEIGHT: Pixels = px(32.);
pub const SIDEBAR_WIDTH: Pixels = px(220.);
pub const LOG_HEIGHT: Pixels = px(188.);

/// Font families that are installed on this system.
#[derive(Clone)]
pub struct Fonts {
    pub ui: SharedString,
    pub mono: SharedString,
}

impl Fonts {
    pub fn detect(cx: &App) -> Self {
        let installed = cx.text_system().all_font_names();
        let pick = |wanted: &[&'static str], fallback: &'static str| {
            wanted
                .iter()
                .copied()
                .find(|name| installed.iter().any(|font| font == name))
                .unwrap_or(fallback)
                .into()
        };
        Self {
            ui: pick(
                &[
                    "Inter",
                    "Inter Variable",
                    "Noto Sans",
                    "Ubuntu",
                    "Cantarell",
                    "DejaVu Sans",
                ],
                ".SystemUIFont",
            ),
            mono: pick(
                &[
                    "JetBrains Mono",
                    "Noto Sans Mono",
                    "Ubuntu Mono",
                    "DejaVu Sans Mono",
                    "Liberation Mono",
                ],
                "monospace",
            ),
        }
    }
}
