//! Everything known about the selected device.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, ClipboardItem, Context, Entity, FontWeight, IntoElement, Render, Rgba, Window, div,
    prelude::*, px, relative,
};

use super::controls::{button, device_color, device_icon, dot, icon, text_button, tooltip};
use crate::core::appledb::{AppleDb, Jailbreak};
use crate::core::device::{Access, Action, Battery, Device, Mode};
use crate::state::Devices;
use crate::theme::{self, Fonts};

type RequestAction = Rc<dyn Fn(Action, &mut Window, &mut App)>;

/// What AppleDB says about a model and build.
enum Lookup {
    Loading,
    Done {
        chip: Option<String>,
        jailbreaks: Result<Vec<Jailbreak>, String>,
    },
}

pub struct DeviceInfo {
    devices: Entity<Devices>,
    fonts: Fonts,
    request: RequestAction,
    /// `None` in demo mode, which looks nothing up.
    appledb: Option<(tokio::runtime::Handle, AppleDb)>,
    /// By "product/build".
    lookups: HashMap<String, Lookup>,
}

impl DeviceInfo {
    pub fn new(
        devices: Entity<Devices>,
        fonts: Fonts,
        appledb: Option<(tokio::runtime::Handle, AppleDb)>,
        cx: &mut Context<Self>,
        request: impl Fn(Action, &mut Window, &mut App) + 'static,
    ) -> Self {
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        Self {
            devices,
            fonts,
            request: Rc::new(request),
            appledb,
            lookups: HashMap::new(),
        }
    }

    /// Look up the chip and jailbreaks of a device in normal mode, once per build.
    fn look_up(&mut self, device: &Device, cx: &mut Context<Self>) -> Option<&Lookup> {
        let (product, build) = (device.product_type.clone()?, device.build.clone()?);
        let key = format!("{product}/{build}");
        if !self.lookups.contains_key(&key) {
            let (runtime, db) = self.appledb.clone()?;
            self.lookups.insert(key.clone(), Lookup::Loading);
            let task = runtime.spawn(async move {
                let chip = db.device(&product).await.ok().flatten().and_then(|meta| {
                    let soc = meta.soc.first()?.to_string();
                    Some(match meta.arch {
                        Some(arch) => format!("{soc} ({arch})"),
                        None => soc,
                    })
                });
                (chip, db.jailbreaks(&product, &build).await)
            });
            let pending = key.clone();
            cx.spawn(async move |this, cx| {
                let Ok((chip, jailbreaks)) = task.await else {
                    return;
                };
                let _ = this.update(cx, |this, cx| {
                    this.lookups
                        .insert(pending, Lookup::Done { chip, jailbreaks });
                    cx.notify();
                });
            })
            .detach();
        }
        self.lookups.get(&key)
    }

    fn appledb_rows(lookup: Option<&Lookup>) -> Vec<(&'static str, Option<String>)> {
        match lookup {
            None => Vec::new(),
            Some(Lookup::Loading) => vec![("Jailbreaks", Some("Looking up on AppleDB…".into()))],
            Some(Lookup::Done { chip, jailbreaks }) => {
                let jailbreaks = match jailbreaks {
                    Ok(list) if list.is_empty() => "None listed on AppleDB".into(),
                    Ok(list) => list
                        .iter()
                        .map(|jb| jb.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    Err(error) => error.clone(),
                };
                vec![("Chip", chip.clone()), ("Jailbreaks", Some(jailbreaks))]
            }
        }
    }

    fn header(&self, device: &Device) -> impl IntoElement + use<> {
        let color = device_color(device);
        div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .size(px(56.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .bg(theme::raised())
                    .child(icon(device_icon(device), px(32.), theme::text())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(device.model_name().to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(13.))
                            .child(dot(color))
                            .child(device.mode_label()),
                    ),
            )
            .child(self.refresh_button())
    }

    /// The mode commands as a three-column grid of pill tiles.
    fn action_tiles(&self, device: &Device, cx: &Context<Self>) -> impl IntoElement + use<> {
        let devices = self.devices.read(cx);
        let busy = devices.running().is_some() || devices.restoring().is_some();
        let tiles = [
            (Action::EnterRecovery, "icons/recovery.svg"),
            (Action::ExitRecovery, "icons/exit.svg"),
            (Action::Reboot, "icons/reboot.svg"),
            (Action::ShutDown, "icons/close.svg"),
        ]
        .map(|(action, path)| {
            let enabled = devices.can_run(action, device);
            let reason = if busy {
                "Wait for the current command to finish"
            } else {
                action.unavailable(device)
            };
            let request = self.request.clone();
            button(action.label(), action.label())
                .h(px(48.))
                .px_3()
                .gap(px(10.))
                .justify_start()
                .rounded_lg()
                .bg(theme::sidebar())
                .border_1()
                .border_color(theme::border())
                .child(
                    div()
                        .size(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .bg(theme::raised())
                        .child(icon(path, px(16.), theme::text())),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(action.label()))
                .when(enabled, |d| {
                    d.hover(|s| s.border_color(theme::accent()))
                        .on_click(move |_, window, cx| request(action, window, cx))
                })
                .when(!enabled, |d| {
                    d.opacity(0.4)
                        .cursor_default()
                        .tab_stop(false)
                        .aria_label(format!("{}, unavailable: {reason}", action.label()))
                        .tooltip(tooltip(reason))
                })
        });
        div().flex().flex_wrap().gap_3().children(
            tiles
                .into_iter()
                .map(|tile| div().w(relative(0.315)).flex_none().child(tile.w_full())),
        )
    }

    fn refresh_button(&self) -> impl IntoElement + use<> {
        let devices = self.devices.clone();
        text_button("refresh", "Refresh", true, theme::raised(), move |_, cx| {
            devices.read(cx).refresh()
        })
    }

    fn fields(
        &self,
        device: &Device,
        extra: Vec<(&'static str, Option<String>)>,
    ) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .children(rows(device).into_iter().chain(extra).enumerate().map(
                |(ix, (label, value))| {
                    let mono = matches!(label, "ECID" | "Serial number" | "UDID");
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(34.))
                        .px_3()
                        .when(ix > 0, |d| d.border_t_1().border_color(theme::border()))
                        .child(
                            div()
                                .w(px(150.))
                                .flex_none()
                                .text_color(theme::text_muted())
                                .child(label),
                        )
                        .child(match value {
                            Some(value) => button(("copy", ix), format!("Copy {label}"))
                                .min_w_0()
                                .flex_shrink_1()
                                .px_1()
                                .rounded_sm()
                                .hover(|s| s.bg(theme::raised()))
                                .tooltip(tooltip("Click to copy"))
                                .when(mono, |d| d.font_family(self.fonts.mono.clone()))
                                .child(div().min_w_0().truncate().child(value.clone()))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
                                })
                                .into_any_element(),
                            None => div()
                                .px_1()
                                .text_color(theme::text_muted())
                                .child("–")
                                .into_any_element(),
                        })
                },
            ))
    }
}

impl Render for DeviceInfo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self
            .devices
            .read(cx)
            .selected()
            .filter(|d| d.mode == Mode::Normal && d.access == Access::Ready)
            .cloned();
        let extra = match ready {
            Some(device) => Self::appledb_rows(self.look_up(&device, cx)),
            None => Vec::new(),
        };
        let devices = self.devices.read(cx);
        let mut notes: Vec<(Rgba, String)> = Vec::new();
        if let Some(action) = devices.running() {
            notes.push((theme::blue(), format!("{}…", action.label())));
        }
        match devices.outcome() {
            Some(Ok(text)) => notes.push((theme::green(), text.to_string())),
            Some(Err(text)) => notes.push((theme::red(), text.to_string())),
            None => {}
        }
        if let Some(device) = devices.selected()
            && let Some(text) = status_message(device)
        {
            // Being exploited is a state, not a warning.
            let color = if device.pwned.is_some() {
                theme::purple()
            } else {
                theme::amber()
            };
            notes.push((color, text));
        }
        if let Some(problem) = devices.problem() {
            notes.extend(problem.lines().map(|line| (theme::red(), line.to_string())));
        }
        let notes = notes.into_iter().map(|(color, text)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(theme::raised())
                .child(dot(color))
                .child(div().flex_1().min_w_0().child(text))
        });

        let page = div()
            .id("device-info")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_4();
        match devices.selected() {
            Some(device) => page
                .child(self.header(device))
                .child(self.action_tiles(device, cx))
                .children(notes)
                .child(self.fields(device, extra)),
            None => page.children(notes).child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .text_center()
                    .child(icon("icons/phone.svg", px(40.), theme::text_muted()))
                    .child("Connect a device over USB")
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child("It appears here in normal, recovery or DFU mode."),
                    )
                    .child(self.refresh_button()),
            ),
        }
    }
}

fn status_message(device: &Device) -> Option<String> {
    if let Some(exploit) = &device.pwned {
        return Some(format!("Exploited with {exploit}"));
    }
    if device.mode == Mode::Dfu {
        return Some("To leave DFU mode, force restart the device with its buttons.".into());
    }
    match &device.access {
        Access::Ready => None,
        Access::Loading => Some("Reading device information…".into()),
        Access::Locked => Some("Unlock the device to continue".into()),
        Access::TrustPending => Some("Tap Trust on the device".into()),
        Access::TrustDenied => Some("This computer was not trusted. Refresh to ask again.".into()),
        Access::Error(detail) if detail.is_empty() => Some("Could not read the device".into()),
        Access::Error(detail) => Some(format!("Could not read the device: {detail}")),
    }
}

/// The fields that apply in the device's mode. `None` is unknown.
fn rows(device: &Device) -> Vec<(&'static str, Option<String>)> {
    let mut rows = vec![
        ("Product type", device.product_type.clone()),
        ("Hardware model", device.hardware_model.clone()),
        (
            "ECID",
            device.ecid.map(|ecid| format!("0x{ecid:X} ({ecid})")),
        ),
        ("Serial number", device.serial.clone()),
    ];
    if device.mode == Mode::Normal {
        rows.insert(0, ("Name", device.name.clone()));
        let ios = device
            .ios_version
            .as_ref()
            .map(|version| match &device.build {
                Some(build) => format!("{version} ({build})"),
                None => version.clone(),
            });
        let battery = device.battery.unwrap_or_default();
        rows.extend([
            ("UDID", device.udid.clone()),
            ("iOS", ios),
            ("Activation", device.activation.clone()),
            ("Battery", charge(battery)),
            ("Battery health", health(battery)),
        ]);
    }
    rows
}

fn charge(battery: Battery) -> Option<String> {
    let charging = if battery.charging == Some(true) {
        ", charging"
    } else {
        ""
    };
    battery.level.map(|level| format!("{level}%{charging}"))
}

fn health(battery: Battery) -> Option<String> {
    let health = battery.health.map(|health| format!("about {health}%"));
    let cycles = battery.cycles.map(|cycles| format!("{cycles} cycles"));
    let parts: Vec<_> = health.into_iter().chain(cycles).collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}
