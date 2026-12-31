//! Restore & Downgrade: pick firmware, see which methods fit, and run one.

use std::path::PathBuf;

use gpui::{
    Context, Div, Entity, FontWeight, IntoElement, Render, Rgba, Role, SharedString, Toggled,
    Window, div, prelude::*, px, relative,
};

use super::controls::{button, device_icon, dot, icon, text_button, tooltip};
use crate::core::device::Device;
use crate::core::process::Tools;
use crate::core::restore::{
    Advice, Chip, Ipsw, Method, Request, RestoreAdvisor, SavedBlob, describe, newest_ipsw, prepare,
    read_ipsw,
};
use crate::settings;
use crate::state::{Devices, Vault};
use crate::theme::{self, Fonts};

pub struct RestoreView {
    devices: Entity<Devices>,
    vault: Entity<Vault>,
    fonts: Fonts,
    tools: Tools,
    ipsw: Option<(PathBuf, Result<Ipsw, String>)>,
    blob: Option<(PathBuf, Result<SavedBlob, String>)>,
    /// The chosen method, or `None` for the recommended one.
    method: Option<usize>,
    erase: bool,
    acknowledged: bool,
    /// Why the last start was refused.
    problem: Option<String>,
}

impl RestoreView {
    pub fn new(
        devices: Entity<Devices>,
        vault: Entity<Vault>,
        fonts: Fonts,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        cx.observe(&vault, |_, _, cx| cx.notify()).detach();
        Self {
            devices,
            vault,
            fonts,
            tools: Tools::from_env(),
            ipsw: None,
            blob: None,
            method: None,
            erase: true,
            acknowledged: false,
            problem: None,
        }
    }

    /// Use this firmware file, for example one that was just downloaded.
    pub fn set_ipsw(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let info = read_ipsw(&path);
        self.ipsw = Some((path, info));
        self.method = None;
        self.reset(cx);
    }

    /// Use this SHSH blob, for example one from the vault.
    pub fn set_blob(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let info = describe(&path);
        self.blob = Some((path, info));
        self.reset(cx);
    }

    /// Pick a .shsh/.shsh2 file and copy it into the vault, then select it.
    fn import_blob(&mut self, cx: &mut Context<Self>) {
        let dialog = cx.background_spawn(async {
            rfd::FileDialog::new()
                .add_filter("SHSH blobs", &["shsh2", "shsh", "plist"])
                .pick_file()
        });
        cx.spawn(async move |this, cx| {
            let Some(path) = dialog.await else { return };
            let _ = this.update(cx, |this, cx| {
                let imported = this
                    .vault
                    .update(cx, |vault, cx| {
                        let result = vault.import(&path);
                        cx.notify();
                        result
                    });
                match imported {
                    Ok(saved) => this.blob = Some((saved.path.clone(), Ok(saved))),
                    Err(error) => this.blob = Some((path, Err(error))),
                }
                this.reset(cx);
            });
        })
        .detach();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.acknowledged = false;
        self.problem = None;
        cx.notify();
    }

    fn pick_ipsw(&mut self, cx: &mut Context<Self>) {
        // The dialog blocks, so it runs off the window's thread.
        let dialog = cx.background_spawn(async {
            rfd::FileDialog::new()
                .add_filter("Firmware", &["ipsw"])
                .pick_file()
        });
        cx.spawn(async move |this, cx| {
            if let Some(path) = dialog.await {
                let _ = this.update(cx, |this, cx| this.set_ipsw(path, cx));
            }
        })
        .detach();
    }

    fn newest_download(&mut self, cx: &mut Context<Self>) {
        let downloads = settings::download_dir();
        match newest_ipsw(&downloads) {
            Some(path) => self.set_ipsw(path, cx),
            None => {
                self.problem = Some("No .ipsw file in your Downloads folder".into());
                cx.notify();
            }
        }
    }

    fn advice(&self, device: Option<&Device>) -> Advice {
        let Some(device) = device else {
            return Advice::default();
        };
        let target = self.ipsw.as_ref().and_then(|(_, info)| info.as_ref().ok());
        let chip = device.chip_id().and_then(Chip::from_cpid);
        if let (Some(info), Some(product)) = (target, &device.product_type)
            && !info.products.contains(product)
        {
            return Advice {
                chip,
                ..Advice::default()
            };
        }
        RestoreAdvisor::analyze(
            device.product_type.as_deref().unwrap_or_default(),
            chip,
            device.ios_version.as_deref(),
            target.map(|info| info.version.as_str()),
        )
    }

    fn start(&mut self, stage: usize, cx: &mut Context<Self>) {
        let result = self.prepare(cx).and_then(|mut stages| {
            (stage < stages.len())
                .then(|| stages.swap_remove(stage))
                .ok_or_else(|| "Choose firmware again".to_string())
        });
        match result {
            Ok(stage) => {
                self.problem = None;
                self.devices.update(cx, |devices, cx| {
                    devices.start_restore(stage);
                    cx.notify();
                });
            }
            Err(problem) => self.problem = Some(problem),
        }
        cx.notify();
    }

    fn prepare(&self, cx: &Context<Self>) -> Result<Vec<crate::core::restore::Stage>, String> {
        let devices = self.devices.read(cx);
        let device = devices.selected().ok_or("Connect a device")?;
        let advice = self.advice(Some(device));
        let method = self.chosen(&advice).ok_or("Choose a method")?;
        let (path, info) = self.ipsw.as_ref().ok_or("Choose an IPSW file")?;
        let info = info.as_ref().map_err(Clone::clone)?;
        let blob = match &self.blob {
            Some((path, Ok(saved))) => Some((path.as_path(), saved)),
            Some((_, Err(error))) if method.needs_blob => return Err(error.clone()),
            _ => None,
        };
        prepare(&Request {
            method,
            device,
            attached: devices.list().len(),
            ipsw: path,
            info,
            blob,
            erase: self.erase,
            generation: advice.chip.map(|chip| chip.generation),
        })
    }

    fn chosen<'a>(&self, advice: &'a Advice) -> Option<&'a Method> {
        advice.methods.get(self.method.or(advice.recommended)?)
    }

    fn banner(&self, device: Option<&Device>, chip: Option<Chip>) -> Div {
        let Some(device) = device else {
            return card().child("Connect a device to see which restore methods fit it.");
        };
        let chip = match chip {
            Some(chip) if chip.checkm8() => format!("Apple {} • checkm8 compatible", chip.name),
            Some(chip) => format!("Apple {}", chip.name),
            None => "Chip unknown".into(),
        };
        let ios = match (&device.ios_version, &device.build) {
            (Some(version), Some(build)) => format!("iOS {version} ({build})"),
            (Some(version), None) => format!("iOS {version}"),
            _ => format!("{} mode: version unknown", device.mode_label()),
        };
        card()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(icon(device_icon(device), px(28.), theme::text()))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(device.model_name().to_string()),
                    )
                    .child(div().text_color(theme::text_muted()).child(ios)),
            )
            .child(badge(chip, theme::accent()))
    }

    fn files(&self, busy: bool, cx: &mut Context<Self>) -> Div {
        let product = self
            .devices
            .read(cx)
            .selected()
            .and_then(|d| d.product_type.clone());
        let ipsw_info = match &self.ipsw {
            None => (theme::text_muted(), "No IPSW chosen".to_string()),
            Some((_, Ok(info))) if product.as_ref().is_some_and(|p| !info.products.contains(p)) => {
                (
                    theme::red(),
                    format!(
                        "This IPSW is for {}, not this device",
                        info.products.join(", ")
                    ),
                )
            }
            Some((path, Ok(info))) => (
                theme::text(),
                format!(
                    "{} • iOS {} ({}) for {}",
                    file_name(path),
                    info.version,
                    info.build,
                    info.products.join(", ")
                ),
            ),
            Some((_, Err(error))) => (theme::red(), error.clone()),
        };
        let blob_info = match &self.blob {
            None => (
                theme::text_muted(),
                "No SHSH blob (only some methods need one)".into(),
            ),
            Some((path, Ok(saved))) => (
                theme::text(),
                format!(
                    "{} • ECID 0x{:X}{}",
                    file_name(path),
                    saved.ecid,
                    saved.build.as_deref().map(|b| format!(" • {b}")).unwrap_or_default()
                ),
            ),
            Some((_, Err(error))) => (theme::red(), error.clone()),
        };
        let row = |label: &'static str,
                   (color, text): (Rgba, String),
                   buttons: Vec<gpui::Stateful<Div>>| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(90.))
                        .flex_none()
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(color)
                        .child(text),
                )
                .children(buttons)
        };
        let view = cx.entity().downgrade();
        let act = move |f: fn(&mut Self, &mut Context<Self>)| {
            let view = view.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = view.update(cx, f);
            }
        };
        let enabled = !busy;
        card()
            .gap_2()
            .child(row(
                "Firmware",
                ipsw_info,
                vec![
                    text_button(
                        "pick-ipsw",
                        "Choose…",
                        enabled,
                        theme::raised(),
                        act(Self::pick_ipsw),
                    ),
                    text_button(
                        "newest-ipsw",
                        "Newest download",
                        enabled,
                        theme::raised(),
                        act(Self::newest_download),
                    ),
                ],
            ))
            .child(row(
                "SHSH blob",
                blob_info,
                vec![
                    text_button(
                        "pick-blob",
                        "Import…",
                        enabled,
                        theme::raised(),
                        act(Self::import_blob),
                    ),
                    text_button(
                        "clear-blob",
                        "Clear",
                        enabled && self.blob.is_some(),
                        theme::raised(),
                        act(|this, cx| {
                            this.blob = None;
                            this.reset(cx);
                        }),
                    ),
                ],
            ))
            .children(self.saved_blobs(enabled, cx))
    }

    /// Blobs in the vault for the selected device, one click to use.
    fn saved_blobs(&self, enabled: bool, cx: &mut Context<Self>) -> Option<Div> {
        let ecid = self.devices.read(cx).selected()?.ecid;
        let chosen = self.blob.as_ref().map(|(path, _)| path.clone());
        let saved: Vec<_> = self.vault.read(cx).for_device(ecid).cloned().collect();
        if saved.is_empty() {
            return None;
        }
        let buttons = saved.into_iter().enumerate().map(|(ix, blob)| {
            let label = match (&blob.version, &blob.build) {
                (Some(v), Some(b)) => format!("iOS {v} ({b})"),
                (Some(v), None) => format!("iOS {v}"),
                _ => blob
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            };
            let selected = chosen.as_ref() == Some(&blob.path);
            button(("saved-blob", ix), format!("Use saved blob {label}"))
                .aria_selected(selected)
                .h(px(26.))
                .px_3()
                .rounded_full()
                .text_size(px(12.))
                .bg(if selected {
                    theme::accent()
                } else {
                    theme::raised()
                })
                .when(enabled, |d| {
                    d.hover(|s| s.opacity(0.85)).on_click(
                        cx.listener(move |this, _, _, cx| this.set_blob(blob.path.clone(), cx)),
                    )
                })
                .child(label)
        });
        Some(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .w(px(90.))
                        .flex_none()
                        .text_color(theme::text_muted())
                        .child("Saved"),
                )
                .children(buttons),
        )
    }

    fn methods(&self, advice: &Advice, busy: bool, cx: &mut Context<Self>) -> Div {
        let chosen = self.method.or(advice.recommended);
        let mut list = div().flex().flex_col().gap_2();
        for (heading, tethered) in [("UNTETHERED", false), ("TETHERED", true)] {
            let entries: Vec<_> = advice
                .methods
                .iter()
                .enumerate()
                .filter(|(_, m)| m.tethered == tethered)
                .collect();
            if entries.is_empty() {
                continue;
            }
            list = list.child(
                div()
                    .pt_2()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(heading),
            );
            if tethered {
                list = list.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child("The device needs this computer to start after every restart."),
                );
            }
            for (ix, method) in entries {
                let selected = chosen == Some(ix);
                let badges: Vec<_> = labels(method, advice.recommended == Some(ix))
                    .into_iter()
                    .enumerate()
                    .map(|(n, (text, color, explanation))| {
                        let id = SharedString::from(format!("badge-{ix}-{n}"));
                        badge(text, color).id(id).tooltip(tooltip(explanation))
                    })
                    .collect();
                list = list.child(
                    button(("method", ix), method.title.clone())
                        .aria_label(
                            std::iter::once(method.title.clone())
                                .chain(
                                    labels(method, advice.recommended == Some(ix))
                                        .into_iter()
                                        .map(|(text, _, why)| format!("{text}: {why}")),
                                )
                                .collect::<Vec<_>>()
                                .join(". "),
                        )
                        .aria_selected(selected)
                        .flex_col()
                        .items_start()
                        .gap_1()
                        .p_3()
                        .rounded_lg()
                        .bg(if selected {
                            theme::selected()
                        } else {
                            theme::raised()
                        })
                        .when(selected, |d| d.border_color(theme::accent()))
                        .when(!busy, |d| {
                            d.hover(|s| s.bg(theme::selected())).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.method = Some(ix);
                                    this.reset(cx);
                                },
                            ))
                        })
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(method.title.clone()),
                        )
                        .child(div().flex().flex_wrap().gap_1().children(badges)),
                );
            }
        }
        list
    }

    fn details(&self, method: &Method, cx: &mut Context<Self>) -> Div {
        let devices = self.devices.read(cx);
        let restoring = devices.restoring();
        let busy = restoring.is_some();
        let tools = method.tools.iter().map(|tool| {
            let found = self.tools.find(tool).is_ok();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(dot(if found { theme::green() } else { theme::red() }))
                .child(div().font_family(self.fonts.mono.clone()).child(*tool))
                .child(div().text_color(theme::text_muted()).child(if found {
                    "Found"
                } else {
                    "Missing"
                }))
        });
        // The badges' explanations, readable without hovering.
        let needs = labels(method, false).into_iter().map(|(text, color, why)| {
            div()
                .flex()
                .gap_2()
                .child(div().flex_none().child(badge(text, color)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme::text_muted())
                        .child(why),
                )
        });
        let notes = method.notes.iter().map(|note| {
            div()
                .flex()
                .gap_2()
                .child(div().flex_none().text_color(theme::text_muted()).child("•"))
                .child(div().flex_1().min_w_0().child(note.clone()))
        });
        let mut card = card()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(method.title.clone()),
            )
            .child(div().flex().flex_col().gap_1().children(needs))
            .child(div().flex().flex_col().gap_1().children(notes))
            .when(method.runs_here(), |d| {
                d.child(div().flex().gap_4().children(tools))
            });
        if let Some(url) = method.guide {
            card = card.child(div().flex().child(text_button(
                "open-guide",
                "Open guide",
                true,
                theme::raised(),
                move |_, cx| cx.open_url(url),
            )));
        }
        if !method.runs_here() {
            return card;
        }
        if method.backend == crate::core::restore::Backend::Idevicerestore {
            card = card.child(checkbox(
                "erase",
                "Erase all data (needed to downgrade)",
                self.erase,
                !busy,
                cx.listener(|this, _, _, cx| {
                    this.erase = !this.erase;
                    this.reset(cx);
                }),
            ));
        }
        let erases = method.backend != crate::core::restore::Backend::Idevicerestore || self.erase;
        let mut acknowledgement = String::from("I have read the notes.");
        if erases {
            acknowledgement += " This erases everything on the device.";
        }
        if method.tethered {
            acknowledgement += " Afterwards the device needs this computer to start every time.";
        }
        acknowledgement += " An interrupted restore can leave it unusable until restored again.";
        card = card.child(checkbox(
            "acknowledge",
            acknowledgement,
            self.acknowledged,
            !busy,
            cx.listener(|this, _, _, cx| {
                this.acknowledged = !this.acknowledged;
                cx.notify();
            }),
        ));

        if let Some(restoring) = restoring {
            let stop = self.devices.clone();
            card =
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(format!("{}: {}", restoring.title, restoring.stage))
                        .child(progress_bar(restoring.fraction))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(text_button(
                                    "stop",
                                    "Stop",
                                    !restoring.critical,
                                    theme::raised(),
                                    move |_, cx| {
                                        stop.update(cx, |devices, cx| {
                                            devices.stop_restore();
                                            cx.notify();
                                        })
                                    },
                                ))
                                .when(restoring.critical, |d| {
                                    d.child(div().text_color(theme::amber()).child(
                                        "Writing to the device: do not disconnect it or quit.",
                                    ))
                                }),
                        ),
                );
        } else {
            let stages = self.prepare(cx);
            let stages = match &stages {
                Ok(stages) => stages.iter().map(|s| (s.title, s.instruction)).collect(),
                // Before the files are chosen there is still a Start button that explains why.
                Err(_) => vec![("Start", "")],
            };
            for (ix, (title, instruction)) in stages.into_iter().enumerate() {
                let label = if title == "Restore" {
                    "Start restore"
                } else {
                    title
                };
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(text_button(
                            STAGE_IDS[ix.min(STAGE_IDS.len() - 1)],
                            label,
                            self.acknowledged,
                            theme::accent(),
                            {
                                let view = cx.entity().downgrade();
                                move |_, cx| {
                                    let _ = view.update(cx, |this, cx| this.start(ix, cx));
                                }
                            },
                        ))
                        .child(div().text_color(theme::text_muted()).child(instruction)),
                );
            }
        }
        let outcome = match (&self.problem, devices.restore_outcome()) {
            (Some(problem), _) => Some((theme::red(), SharedString::from(problem.clone()))),
            (None, Some(Ok(text))) => Some((theme::green(), text.clone())),
            (None, Some(Err(text))) => Some((theme::red(), text.clone())),
            _ => None,
        };
        card.when_some(outcome, |d, (color, text)| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot(color))
                    .child(text),
            )
        })
    }
}

const STAGE_IDS: [&str; 5] = ["stage-0", "stage-1", "stage-2", "stage-3", "stage-4"];

impl Render for RestoreView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Side by side needs room; the details column is unreadable below this.
        let stacked = window.viewport_size().width < px(1100.);
        let devices = self.devices.read(cx);
        let device = devices.selected().cloned();
        let busy = devices.restoring().is_some();
        let advice = self.advice(device.as_ref());
        let page = div()
            .id("restore")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.banner(device.as_ref(), advice.chip))
            .child(self.files(busy, cx));
        if device.is_none() {
            return page;
        }
        let details = self.chosen(&advice).cloned().map(|m| self.details(&m, cx));
        let mismatch = advice.methods.is_empty();
        page.child(
            div()
                .flex()
                .when(stacked, |d| d.flex_col())
                .gap_4()
                .items_start()
                .child(
                    div()
                        .when(stacked, |d| d.w_full())
                        .when(!stacked, |d| d.w(px(300.)).flex_none())
                        .child(self.methods(&advice, busy, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(stacked, |d| d.w_full())
                        .children(details)
                        .when(mismatch, |d| {
                            d.child(card().child(
                                "Choose firmware for this device to see how it can be restored.",
                            ))
                        })
                        .when(
                            !mismatch && advice.recommended.is_none() && self.method.is_none(),
                            |d| {
                                d.child(card().child(
                                    "No method can install this version on this device. Choose a \
                                 method to see why, or pick a version Apple still signs.",
                                ))
                            },
                        ),
                ),
        )
    }
}

/// The badges of a method: text, colour and a one-sentence explanation.
fn labels(method: &Method, recommended: bool) -> Vec<(String, Rgba, &'static str)> {
    let mut labels = Vec::new();
    if recommended {
        labels.push((
            "Recommended".into(),
            theme::green(),
            "The best fit for this device and firmware.",
        ));
    }
    if method.needs_blob {
        labels.push(("SHSH blob".into(), theme::amber(), "A signing ticket (.shsh2) saved for this exact device and version. Blobs can only be saved while Apple still signs that version."));
    }
    if method.needs_pwned_dfu {
        labels.push(("Pwned DFU".into(), theme::amber(), "The device must be in DFU mode with a bootrom exploit applied first, for example checkm8."));
    }
    if let Some(hardware) = method.hardware {
        labels.push((
            format!("Needs {hardware}"),
            theme::red(),
            "This chip can only be exploited with extra USB hardware.",
        ));
    }
    if !method.runs_here() {
        labels.push((
            "Guide only".into(),
            theme::text_muted(),
            "This app explains this method but does not run it.",
        ));
    }
    labels
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .p_4()
        .rounded_lg()
        .bg(theme::sidebar())
        .border_1()
        .border_color(theme::border())
}

fn badge(text: String, color: Rgba) -> Div {
    div()
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(color)
        .text_color(color)
        .text_size(px(11.))
        .child(text)
}

fn checkbox(
    id: &'static str,
    label: impl Into<SharedString>,
    checked: bool,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    button(id, label.clone())
        .role(Role::CheckBox)
        .aria_toggled(if checked {
            Toggled::True
        } else {
            Toggled::False
        })
        .justify_start()
        .items_start()
        .gap_2()
        .p_1()
        .rounded_md()
        .when(enabled, |d| {
            d.hover(|s| s.bg(theme::hover())).on_click(on_click)
        })
        .when(!enabled, |d| {
            d.opacity(0.5).cursor_default().tab_stop(false)
        })
        .child(
            div()
                .mt(px(2.))
                .size(px(16.))
                .flex_none()
                .rounded_sm()
                .border_1()
                .border_color(theme::text_muted())
                .when(checked, |d| {
                    d.bg(theme::accent()).border_color(theme::accent())
                }),
        )
        .child(div().flex_1().min_w_0().child(label))
}

fn progress_bar(fraction: Option<f32>) -> Div {
    div()
        .h(px(8.))
        .w_full()
        .rounded_full()
        .bg(theme::raised())
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(theme::accent())
                // Unknown progress shows a short bar.
                .w(relative(fraction.unwrap_or(0.05).clamp(0.02, 1.0))),
        )
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::restore::Backend;
    use gpui::{TestAppContext, VisualTestContext};

    #[gpui::test]
    async fn advice_follows_the_firmware_and_unsafe_starts_are_refused(cx: &mut TestAppContext) {
        let window = cx
            .update(|cx| {
                cx.open_window(Default::default(), |_, cx| {
                    let devices = cx.new(|_| Devices::demo());
                    let fonts = Fonts {
                        ui: "a".into(),
                        mono: "b".into(),
                    };
                    let vault = cx.new(|_| Vault::new(std::path::PathBuf::from("/nonexistent")));
                    cx.new(|cx| RestoreView::new(devices, vault, fonts, cx))
                })
            })
            .await
            .unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let view = window.root(&mut cx).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("fw.ipsw");
        crate::core::restore::write_test_ipsw(&ipsw, "iPad7,3", "16.0");
        view.update(&mut cx, |view, cx| {
            view.set_ipsw(ipsw, cx);
            // The demo iPad (iPad7,3, A10X) runs 17.7, so this is a downgrade.
            let device = view.devices.read(cx).selected().cloned();
            let advice = view.advice(device.as_ref());
            let method = view.chosen(&advice).unwrap();
            assert_eq!(
                (method.backend, method.tethered),
                (Backend::TurdusMerula, false)
            );
            view.start(0, cx);
            // The demo has four devices, and turdus merula cannot be told which to use.
            assert!(
                view.problem
                    .as_ref()
                    .unwrap()
                    .contains("Disconnect every other device")
            );
            // Firmware for another model offers no method.
            let other = dir.path().join("other.ipsw");
            crate::core::restore::write_test_ipsw(&other, "iPad2,7", "9.3.5");
            view.set_ipsw(other, cx);
            assert!(view.advice(device.as_ref()).methods.is_empty());
            view.set_ipsw(dir.path().join("fw.ipsw"), cx);
        });
        cx.run_until_parked();
    }
}
