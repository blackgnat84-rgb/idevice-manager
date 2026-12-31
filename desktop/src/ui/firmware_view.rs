//! IPSW Downloader: firmware for any model from AppleDB, downloaded with aria2c.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnimationExt, App, Context, Div, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    Render, Rgba, UniformListScrollHandle, Window, deferred, div, prelude::*, px, relative,
    uniform_list,
};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};

use super::controls::{button, dot, text_button, tooltip};
use crate::core::appledb::{AppleDb, Build, FirmwareFile, Kind};
use crate::core::device::ios_models;
use crate::core::downloader::{self, Progress};
use crate::core::process::Tools;
use crate::state::{Devices, Log};
use crate::theme::{self, Fonts};

type SendToRestore = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;

enum Builds {
    None,
    Loading,
    Ready(Vec<Build>),
    Failed(String),
}

struct Download {
    name: String,
    progress: Progress,
    stop: Option<oneshot::Sender<()>>,
}

pub struct FirmwareView {
    devices: Entity<Devices>,
    log: Entity<Log>,
    runtime: Handle,
    db: AppleDb,
    fonts: Fonts,
    product: Option<String>,
    /// Chosen by hand, so a connected device does not replace it.
    chosen: bool,
    query: String,
    search: FocusHandle,
    builds: Builds,
    signed_only: bool,
    betas: bool,
    kind: Kind,
    download: Option<Download>,
    finished: Option<Result<PathBuf, String>>,
    send_to_restore: SendToRestore,
    scroll: UniformListScrollHandle,
}

impl FirmwareView {
    pub fn new(
        devices: Entity<Devices>,
        log: Entity<Log>,
        runtime: Handle,
        fonts: Fonts,
        cx: &mut Context<Self>,
        send_to_restore: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
    ) -> Self {
        cx.observe(&devices, |this, _, cx| this.follow_device(cx))
            .detach();
        let mut this = Self {
            devices,
            log,
            runtime,
            db: AppleDb::new(),
            fonts,
            product: None,
            chosen: false,
            query: String::new(),
            search: cx.focus_handle(),
            builds: Builds::None,
            signed_only: false,
            betas: false,
            kind: Kind::Ipsw,
            download: None,
            finished: None,
            send_to_restore: Rc::new(send_to_restore),
            scroll: UniformListScrollHandle::new(),
        };
        this.follow_device(cx);
        this
    }

    fn connected(&self, cx: &App) -> Option<String> {
        self.devices.read(cx).selected()?.product_type.clone()
    }

    fn follow_device(&mut self, cx: &mut Context<Self>) {
        if !self.chosen
            && let Some(product) = self.connected(cx)
        {
            self.show(product, false, cx);
        }
    }

    fn show(&mut self, product: String, chosen: bool, cx: &mut Context<Self>) {
        self.chosen = chosen;
        self.query.clear();
        if self.product.as_ref() == Some(&product) && !matches!(self.builds, Builds::Failed(_)) {
            return cx.notify();
        }
        self.product = Some(product);
        self.builds = Builds::None;
        cx.notify();
    }

    /// Loads only while the view is shown, so the catalog is not fetched until needed.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(product) = self
            .product
            .clone()
            .filter(|_| matches!(self.builds, Builds::None))
        else {
            return;
        };
        self.builds = Builds::Loading;
        let db = self.db.clone();
        let wanted = product.clone();
        let task = self
            .runtime
            .spawn(async move { db.firmwares(&wanted).await });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                if this.product.as_ref() == Some(&product) {
                    this.builds = match result {
                        Ok(builds) => Builds::Ready(builds),
                        Err(error) => Builds::Failed(error),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn type_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.control || keystroke.modifiers.platform {
            return;
        }
        match keystroke.key.as_str() {
            "backspace" => {
                self.query.pop();
            }
            "escape" if !self.query.is_empty() => self.query.clear(),
            "enter" => {
                if let Some((product, _)) = self.matches().first() {
                    self.show(product.to_string(), true, cx);
                }
            }
            _ => match &keystroke.key_char {
                Some(text) if !text.chars().any(char::is_control) => self.query.push_str(text),
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn matches(&self) -> Vec<(&'static str, &'static str)> {
        let query = self.query.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut found: Vec<_> = ios_models()
            .into_iter()
            .filter(|(product, name)| {
                let (product, name) = (product.to_lowercase(), name.to_lowercase());
                words
                    .iter()
                    .all(|w| product.contains(w) || name.contains(w))
            })
            .collect();
        // Whole words of the name first, so "mini 2" finds "iPad mini 2" before "iPad16,2".
        let whole = |name: &str| {
            let name = name.to_lowercase();
            let parts: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).collect();
            words.iter().filter(|w| parts.contains(w)).count()
        };
        found.sort_by_key(|(_, name)| std::cmp::Reverse(whole(name)));
        found.truncate(8);
        found
    }

    fn visible(&self) -> Vec<(Build, FirmwareFile)> {
        let Builds::Ready(builds) = &self.builds else {
            return Vec::new();
        };
        builds
            .iter()
            .filter(|b| (b.signed || !self.signed_only) && (self.betas || !b.beta))
            .filter_map(|b| {
                let file = b.files.iter().find(|f| f.kind == self.kind)?;
                Some((b.clone(), file.clone()))
            })
            .collect()
    }

    fn start(&mut self, file: FirmwareFile, cx: &mut Context<Self>) {
        if self.download.is_some() {
            return;
        }
        let dir = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Downloads"))
            .unwrap_or_default();
        let (events, mut receiver) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel::<()>();
        let tools = Tools::from_env();
        let url = file.url.clone();
        let progress = events.clone();
        let task = self.runtime.spawn(async move {
            let run = downloader::download(
                &tools,
                &file,
                &dir,
                move |p| {
                    let _ = progress.send(Ok(p));
                },
                |line| {
                    let _ = events.send(Err(line));
                },
            );
            tokio::select! {
                result = run => result,
                _ = stopped => Err("Stopped. Downloading again resumes it.".into()),
            }
        });
        self.download = Some(Download {
            name: downloader::file_name(&url),
            progress: Progress::default(),
            stop: Some(stop),
        });
        self.finished = None;
        let log = self.log.clone();
        cx.spawn(async move |this, cx| {
            while let Some(event) = receiver.recv().await {
                let alive = this.update(cx, |this, cx| {
                    match event {
                        Ok(progress) => {
                            if let Some(download) = &mut this.download {
                                download.progress = progress;
                            }
                        }
                        Err(line) => log.update(cx, |log, cx| {
                            log.push("aria2c", line);
                            cx.notify();
                        }),
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.download = None;
                if let Err(error) = &result {
                    this.log.update(cx, |log, cx| {
                        log.push("download", error.clone());
                        cx.notify();
                    });
                }
                this.finished = Some(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut Self)| {
            button(id, label)
                .aria_selected(on)
                .h(px(28.))
                .px_3()
                .rounded_full()
                .text_size(px(12.))
                .bg(if on { theme::accent() } else { theme::raised() })
                .text_color(if on { theme::on_dark() } else { theme::text() })
                .hover(|s| s.opacity(0.85))
                .on_click(cx.listener(move |this, _, _, cx| {
                    f(this);
                    cx.notify();
                }))
                .child(label)
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(toggle(
                "signed-only",
                "Signed only",
                self.signed_only,
                |t| t.signed_only = !t.signed_only,
            ))
            .child(toggle("betas", "Show betas", self.betas, |t| {
                t.betas = !t.betas
            }))
            .child(div().w(px(12.)))
            // One of two, so drawn as a single control.
            .child(
                div()
                    .flex()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded_full()
                    .bg(theme::raised())
                    .child(
                        toggle("kind-ipsw", "IPSW", self.kind == Kind::Ipsw, |t| {
                            t.kind = Kind::Ipsw
                        })
                        .h(px(24.)),
                    )
                    .child(
                        toggle("kind-ota", "OTA", self.kind == Kind::Ota, |t| {
                            t.kind = Kind::Ota
                        })
                        .h(px(24.)),
                    ),
            )
    }

    fn selector(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = self.search.is_focused(window);
        let shown = match (&self.product, self.query.is_empty()) {
            (_, false) => self.query.clone(),
            (Some(product), true) => {
                let name = ios_models()
                    .into_iter()
                    .find(|(p, _)| p == product)
                    .map_or(product.as_str(), |(_, n)| n);
                format!("{name} ({product})")
            }
            (None, true) => "Type a model name or identifier".into(),
        };
        let field = div()
            .id("device-search")
            .role(gpui::Role::SearchInput)
            .aria_label("Search models by name or identifier")
            .track_focus(&self.search)
            .tab_index(0)
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px_3()
            .flex()
            .items_center()
            .rounded_md()
            .bg(theme::raised())
            .border_1()
            .border_color(if focused {
                theme::accent()
            } else {
                theme::border()
            })
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| window.focus(&this.search, cx)))
            .on_key_down(cx.listener(|this, event, _, cx| this.type_key(event, cx)))
            .child(
                div()
                    .truncate()
                    .when(self.query.is_empty() && self.product.is_none(), |d| {
                        d.text_color(theme::text_muted())
                    })
                    .child(shown),
            )
            .when(focused, |d| {
                d.child(div().w(px(1.)).h(px(16.)).bg(theme::text()))
            });
        let connected = self.connected(cx);
        let use_connected = {
            let enabled = connected.is_some() && (self.chosen || self.product != connected);
            let view = cx.entity().downgrade();
            text_button(
                "use-connected",
                "Use connected",
                enabled,
                theme::raised(),
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(product) = this.connected(cx) {
                            this.show(product, false, cx);
                        }
                    });
                },
            )
        };
        let suggestions =
            (focused && !self.query.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .rounded_md()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::sidebar())
                    .shadow_lg()
                    .children(self.matches().into_iter().enumerate().map(
                        |(ix, (product, name))| {
                            button(("suggestion", ix), format!("{name} ({product})"))
                                .justify_start()
                                .h(px(30.))
                                .px_3()
                                .hover(|s| s.bg(theme::hover()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show(product.to_string(), true, cx)
                                }))
                                .child(format!("{name} ({product})"))
                        },
                    ))
            });
        div()
            .relative()
            .child(div().flex().gap_2().child(field).child(use_connected))
            // Floats over the filters and list instead of pushing them down.
            .children(
                suggestions.map(|list| {
                    deferred(list.occlude().absolute().top(px(36.)).left_0().right_0())
                }),
            )
    }

    fn status(&self, cx: &mut Context<Self>) -> Option<Div> {
        if let Some(download) = &self.download {
            let stop = cx.listener(|this, _, _, cx| {
                if let Some(stop) = this.download.as_mut().and_then(|d| d.stop.take()) {
                    let _ = stop.send(());
                }
                cx.notify();
            });
            return Some(
                panel()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(format!("{} → ~/Downloads", download.name)),
                            )
                            .child(
                                button("stop-download", "Stop download")
                                    .px_3()
                                    .h(px(26.))
                                    .rounded_md()
                                    .bg(theme::raised())
                                    .hover(|s| s.opacity(0.85))
                                    .on_click(stop)
                                    .child("Stop"),
                            ),
                    )
                    .child(progress_bar(
                        download.progress.fraction(),
                        download.progress.label(),
                    )),
            );
        }
        match &self.finished {
            Some(Ok(path)) => {
                let send = self.send_to_restore.clone();
                let path = path.clone();
                let is_ipsw = path.extension().is_some_and(|e| e == "ipsw");
                Some(
                    panel()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(dot(theme::green()))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(format!("Verified and saved: {}", path.display())),
                        )
                        .child({
                            let path = path.clone();
                            text_button(
                                "show-in-folder",
                                "Show in folder",
                                true,
                                theme::raised(),
                                move |_, cx| cx.reveal_path(&path),
                            )
                        })
                        .when(is_ipsw, |d| {
                            d.child(text_button(
                                "send-to-restore",
                                "Send to Restore",
                                true,
                                theme::accent(),
                                move |window, cx| send(path.clone(), window, cx),
                            ))
                        }),
                )
            }
            Some(Err(error)) => Some(
                panel()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(dot(theme::red()))
                    .child(div().flex_1().child(error.clone())),
            ),
            None => None,
        }
    }
}

impl Render for FirmwareView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.load(cx);
        let rows = self.visible();
        let busy = self.download.is_some();
        let list: gpui::AnyElement = match &self.builds {
            Builds::None => message("Choose a model to list its firmware."),
            Builds::Loading => loading(cx.reduce_motion()),
            Builds::Failed(error) => message(error),
            Builds::Ready(_) if rows.is_empty() => message("No firmware matches these filters."),
            Builds::Ready(_) => {
                let count = rows.len();
                let mono = self.fonts.mono.clone();
                let view = cx.entity().downgrade();
                uniform_list("builds", count, move |range, _, _| {
                    range
                        .map(|ix| {
                            let (build, file) = rows[ix].clone();
                            let view = view.clone();
                            div()
                                .h(px(44.))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap_3()
                                .px_3()
                                .border_b_1()
                                .border_color(theme::border())
                                .child(
                                    div()
                                        .w(px(190.))
                                        .flex_none()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(build.version.clone()),
                                )
                                .child(
                                    div()
                                        .w(px(90.))
                                        .flex_none()
                                        .font_family(mono.clone())
                                        .child(build.build.clone()),
                                )
                                .child(
                                    div()
                                        .w(px(90.))
                                        .flex_none()
                                        .text_color(theme::text_muted())
                                        .child(build.released.clone()),
                                )
                                .child(div().w(px(80.)).flex_none().child(if build.signed {
                                    badge("Signed", theme::green())
                                } else {
                                    badge("Unsigned", theme::text_muted())
                                }))
                                .child(div().flex_1().text_color(theme::text_muted()).child(
                                    file.size.map_or(String::new(), |s| {
                                        format!("{:.2} GB", s as f64 / 1e9)
                                    }),
                                ))
                                .child(
                                    button(("download", ix), "Download")
                                        .h(px(28.))
                                        .px_3()
                                        .rounded_md()
                                        .bg(theme::raised())
                                        .text_size(px(13.))
                                        .when(busy, |d| {
                                            d.opacity(0.4).cursor_default().tab_stop(false).tooltip(
                                                tooltip("Wait for the current download to finish"),
                                            )
                                        })
                                        .when(!busy, |d| {
                                            d.hover(|s| s.opacity(0.85)).on_click(
                                                move |_, _, cx| {
                                                    let _ = view.update(cx, |this, cx| {
                                                        this.start(file.clone(), cx)
                                                    });
                                                },
                                            )
                                        })
                                        .child("Download"),
                                )
                        })
                        .collect()
                })
                .track_scroll(&self.scroll)
                .flex_1()
                .into_any_element()
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.selector(window, cx))
            .child(self.toolbar(cx))
            .children(self.status(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::sidebar())
                    .child(list),
            )
    }
}

/// The first load downloads about 40 MB and reads it, which can take a minute.
fn loading(reduce_motion: bool) -> gpui::AnyElement {
    let bar = div()
        .w(px(240.))
        .h(px(4.))
        .rounded_full()
        .bg(theme::accent());
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
        .text_center()
        .text_color(theme::text_muted())
        .child("Getting the firmware list from AppleDB")
        .child("The first time it downloads about 40 MB, which can take a minute.")
        .child(if reduce_motion {
            bar.into_any_element()
        } else {
            bar.with_animation(
                "loading",
                gpui::Animation::new(std::time::Duration::from_millis(1600))
                    .repeat()
                    .with_easing(gpui::pulsating_between(0.2, 1.0)),
                |bar, delta| bar.opacity(delta),
            )
            .into_any_element()
        })
        .into_any_element()
}

fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_lg()
        .bg(theme::sidebar())
        .border_1()
        .border_color(theme::border())
}

fn message(text: &str) -> gpui::AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .text_center()
        .text_color(theme::text_muted())
        .child(text.to_string())
        .into_any_element()
}

fn badge(text: &'static str, color: Rgba) -> Div {
    div()
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(color)
        .text_color(color)
        .text_size(px(11.))
        .child(text)
}

/// The label sits inside the bar, as asked: "43.2% • 41.3 MB/s • ETA 0:26".
fn progress_bar(fraction: Option<f32>, label: String) -> Div {
    div()
        .relative()
        .h(px(22.))
        .w_full()
        .rounded_md()
        .bg(theme::raised())
        .child(
            div()
                .absolute()
                .h_full()
                .rounded_md()
                .bg(theme::accent())
                .w(relative(fraction.unwrap_or(0.0))),
        )
        .child(
            div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .child(label),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::appledb::tests::{offline, write_catalog};
    use gpui::TestAppContext;

    #[gpui::test]
    async fn lists_the_connected_model_and_filters(cx: &mut TestAppContext) {
        let runtime = crate::ui::test_runtime();
        let dir = tempfile::tempdir().unwrap();
        write_catalog(dir.path());
        let db = offline(dir.path());
        // Never rendered, so nothing is loaded in the background: the gpui test scheduler
        // cannot wait on Tokio.
        let view = cx.update(|cx| {
            let devices = cx.new(|_| Devices::demo());
            let log = cx.new(|_| Log::default());
            let fonts = Fonts {
                ui: "a".into(),
                mono: "b".into(),
            };
            cx.new(|cx| FirmwareView::new(devices, log, runtime.clone(), fonts, cx, |_, _, _| {}))
        });
        // The demo's first device is an iPad7,3.
        view.read_with(cx, |view, _| {
            assert_eq!(view.product.as_deref(), Some("iPad7,3"))
        });
        // The gpui test scheduler cannot wait on Tokio, so load the catalog directly.
        let builds = runtime.block_on(db.firmwares("iPad2,7")).unwrap();
        view.update(cx, |view, cx| {
            view.show("iPad2,7".into(), true, cx);
            view.builds = Builds::Ready(builds);
        });
        view.update(cx, |view, _| {
            let builds = |v: &FirmwareView| {
                v.visible()
                    .iter()
                    .map(|(b, _)| b.build.clone())
                    .collect::<Vec<_>>()
            };
            assert_eq!(builds(view), ["13G36"]);
            view.kind = Kind::Ota;
            assert_eq!(builds(view), ["13G37"]);
            view.signed_only = true;
            view.kind = Kind::Ipsw;
            assert!(builds(view).is_empty());
            assert!(view.chosen);
            // Whole words of the name rank first.
            view.query = "mini 2".into();
            assert!(view.matches()[0].1.starts_with("iPad mini 2 "));
        });
    }
}
