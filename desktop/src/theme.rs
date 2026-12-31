//! The colour palette and fixed sizes of the shell.

use gpui::{App, Pixels, Rgba, SharedString, px, rgb, rgba};

macro_rules! colors {
    ($($(#[$doc:meta])* $name:ident = $hex:literal;)*) => {
        $($(#[$doc])* pub fn $name() -> Rgba { rgb($hex) })*
    };
}

colors! {
    /// Titlebar and device rail.
    rail = 0x121214;
    sidebar = 0x1a1a1e;
    canvas = 0x222226;
    drawer = 0x141417;
    raised = 0x2c2c32;
    border = 0x2e2e34;
    text = 0xe3e4e8;
    text_muted = 0x9b9ca6;
    accent = 0x5865f2;
    green = 0x3ba55d;
    amber = 0xf0a232;
    blue = 0x4aa3ff;
    purple = 0xb377f3;
    red = 0xda373c;
}

pub fn hover() -> Rgba {
    rgba(0xffffff0d)
}

pub fn selected() -> Rgba {
    rgba(0xffffff1a)
}

pub const TITLEBAR_HEIGHT: Pixels = px(32.);
pub const RAIL_WIDTH: Pixels = px(64.);
pub const SIDEBAR_WIDTH: Pixels = px(220.);
pub const DRAWER_HEIGHT: Pixels = px(200.);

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
