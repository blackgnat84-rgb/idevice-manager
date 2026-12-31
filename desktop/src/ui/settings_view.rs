//! Settings: command-line dependencies, and the download and cache folders.

use std::path::PathBuf;

use gpui::{
    ClipboardItem, Context, Div, IntoElement, Render, Window, div, prelude::*, px,
};

use super::controls::{button, dot, text_button};
use crate::core::process::{KNOWN_TOOLS, Tools};
use crate::settings;
use crate::theme::{self, Fonts};

pub struct SettingsView {
    fonts: Fonts,
    download_dir: PathBuf,
    message: Option<(gpui::Rgba, String)>,
}

impl SettingsView {
    pub fn new(fonts: Fonts) -> Self {
        Self {
            fonts,
            download_dir: settings::download_dir(),
            message: None,
        }
    }

    /// The apt packages behind the missing tools, deduplicated.
    fn missing_apt_packages(tools: &Tools) -> Vec<String> {
        let mut pkgs: Vec<String> = Vec::new();
        for (name, _, install) in KNOWN_TOOLS {
            if tools.find(name).is_ok() {
                continue;
            }
            if let Some(list) = install.strip_prefix("sudo apt install ") {
                for pkg in list.split_whitespace() {
                    if !pkgs.iter().any(|p| p == pkg) {
                        pkgs.push(pkg.to_string());
                    }
                }
            }
        }
        pkgs
    }

    fn install_missing(&mut self, cx: &mut Context<Self>) {
        let tools = Tools::from_env();
        let pkgs = Self::missing_apt_packages(&tools);
        if pkgs.is_empty() {
            self.message = Some((
                theme::text_muted(),
                "Nothing to install with apt. The remaining tools are downloaded manually; \
                 copy their links below."
                    .into(),
            ));
            cx.notify();
            return;
        }
        // A visible terminal, so the user sees pkexec's password prompt and apt's output.
        let mut command = vec!["pkexec", "apt-get", "install", "-y"];
        command.extend(pkgs.iter().map(String::as_str));
        self.message = Some(match tools.open_in_terminal(&command) {
            Ok(()) => (
                theme::green(),
                format!("Installing {} in a terminal, then Refresh.", pkgs.join(", ")),
            ),
            Err(error) => (theme::red(), error),
        });
        cx.notify();
    }

    fn pick_download_dir(&mut self, cx: &mut Context<Self>) {
        let dialog = cx.background_spawn(async { rfd::FileDialog::new().pick_folder() });
        cx.spawn(async move |this, cx| {
            let Some(dir) = dialog.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.message = Some(match settings::set_download_dir(&dir) {
                    Ok(()) => {
                        this.download_dir = dir;
                        (theme::green(), "Saved the download folder".into())
                    }
                    Err(error) => (theme::red(), error),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_cache(&mut self, cx: &mut Context<Self>) {
        let dir = settings::cache_dir();
        self.message = Some(match std::fs::remove_dir_all(&dir) {
            Ok(()) => (theme::green(), "Cleared the cache".into()),
            // Nothing to clear is success, not an error.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (theme::text_muted(), "The cache is already empty".into())
            }
            Err(e) => (theme::red(), format!("Could not clear the cache: {e}")),
        });
        cx.notify();
    }

    fn dependencies(&self, cx: &mut Context<Self>) -> Div {
        let tools = Tools::from_env();
        let missing = KNOWN_TOOLS
            .iter()
            .filter(|(name, _, _)| tools.find(name).is_err())
            .count();
        let rows = KNOWN_TOOLS.iter().enumerate().map(|(ix, (name, purpose, install))| {
            let found = tools.find(name);
            let right = match &found {
                Ok(path) => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(theme::text_muted())
                    .font_family(self.fonts.mono.clone())
                    .child(path.display().to_string()),
                Err(_) => div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .font_family(self.fonts.mono.clone())
                            .child(*install),
                    )
                    .child({
                        let command = install.to_string();
                        button(("copy-install", ix), format!("Copy install command for {name}"))
                            .h(px(26.))
                            .px_3()
                            .rounded_md()
                            .bg(theme::raised())
                            .text_size(px(12.))
                            .hover(|s| s.opacity(0.85))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()))
                            })
                            .child("Copy")
                    }),
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .min_h(px(44.))
                .when(ix > 0, |d| d.border_t_1().border_color(theme::border()))
                .child(
                    div()
                        .w(px(90.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(dot(if found.is_ok() { theme::green() } else { theme::amber() }))
                        .child(
                            div()
                                .text_color(if found.is_ok() {
                                    theme::text()
                                } else {
                                    theme::amber()
                                })
                                .child(if found.is_ok() { "Installed" } else { "Missing" }),
                        ),
                )
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .font_family(self.fonts.mono.clone())
                        .child(*name),
                )
                .child(
                    div()
                        .w(px(220.))
                        .flex_none()
                        .truncate()
                        .text_color(theme::text_muted())
                        .child(*purpose),
                )
                .child(right)
        });
        card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("Dependencies & CLI tools"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(text_button("deps-refresh", "Refresh", true, theme::raised(), {
                                let view = cx.entity().downgrade();
                                move |_, cx| {
                                    let _ = view.update(cx, |_, cx| cx.notify());
                                }
                            }))
                            .child(text_button(
                                "deps-install",
                                "Install Missing Dependencies",
                                missing > 0,
                                theme::accent(),
                                {
                                    let view = cx.entity().downgrade();
                                    move |_, cx| {
                                        let _ = view.update(cx, |this, cx| this.install_missing(cx));
                                    }
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::border())
                    .children(rows),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::text_muted())
                    .child(format!(
                        "Looked for in {} first, then in PATH. Install Missing runs apt with \
                         pkexec; download the rest from the links shown.",
                        settings::bin_dir().display()
                    )),
            )
    }

    fn paths(&self, cx: &mut Context<Self>) -> Div {
        let row = |label: &'static str, value: String, buttons: Vec<gpui::Stateful<Div>>| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(160.)).flex_none().text_color(theme::text_muted()).child(label))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(self.fonts.mono.clone())
                        .child(value),
                )
                .children(buttons)
        };
        let view = cx.entity().downgrade();
        let download = self.download_dir.clone();
        let cache = settings::cache_dir();
        let cache_size = settings::dir_size(&cache);
        card()
            .child(section_title("Paths & cache"))
            .child(row(
                "IPSW downloads",
                self.download_dir.display().to_string(),
                vec![
                    text_button("dir-change", "Change…", true, theme::raised(), {
                        let view = view.clone();
                        move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.pick_download_dir(cx));
                        }
                    }),
                    text_button("dir-show", "Show", true, theme::raised(), move |_, cx| {
                        let _ = std::fs::create_dir_all(&download);
                        cx.reveal_path(&download)
                    }),
                ],
            ))
            .child(row(
                "Bundled tools",
                settings::bin_dir().display().to_string(),
                vec![text_button("bin-show", "Show", true, theme::raised(), |_, cx| {
                    let dir = settings::bin_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    cx.reveal_path(&dir)
                })],
            ))
            .child(row(
                "Cache",
                format!("{} • {:.1} MB", cache.display(), cache_size as f64 / 1e6),
                vec![text_button("cache-clear", "Clear Cache", cache_size > 0, theme::raised(), {
                    let view = view.clone();
                    move |_, cx| {
                        let _ = view.update(cx, |this, cx| this.clear_cache(cx));
                    }
                })],
            ))
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_6()
            .pb_6()
            .flex()
            .flex_col()
            .gap_4()
            .children(self.message.clone().map(|(color, text)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot(color))
                    .child(div().flex_1().min_w_0().child(text))
            }))
            .child(self.dependencies(cx))
            .child(self.paths(cx))
    }
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .bg(theme::sidebar())
        .border_1()
        .border_color(theme::border())
}

fn section_title(text: &'static str) -> Div {
    div().font_weight(gpui::FontWeight::SEMIBOLD).child(text)
}
