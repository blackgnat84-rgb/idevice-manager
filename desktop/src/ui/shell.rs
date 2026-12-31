//! The window: titlebar, device rail, tool sidebar, main view and log drawer.

use gpui::{
    App, Context, Decorations, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyBinding,
    MouseButton, Pixels, Render, Rgba, Window, WindowControlArea, actions, div, prelude::*, px,
    white,
};

use super::blobs_view::BlobsView;
use super::controls::{button, device_color, device_icon, dot, icon, text_button, tooltip};
use super::device_info::DeviceInfo;
use super::firmware_view::FirmwareView;
use super::log_drawer::LogDrawer;
use super::ramdisk_view::RamdiskView;
use super::restore_view::RestoreView;
use super::tools_view::ToolsView;
use super::window_frame::{corner_radius, window_frame};
use crate::core::appledb::AppleDb;
use crate::core::device::Action;
use crate::core::restore::vault_dir;
use crate::state::{Devices, Log, Vault};
use crate::theme::{self, Fonts};
use crate::tools::{SECTIONS, Tool};
use tokio::runtime::Handle;

actions!(shell, [Quit, Cancel, ToggleLog, FocusNext, FocusPrevious]);

/// Show the tool at this position in the sidebar.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = shell, no_json)]
pub struct ShowTool(pub usize);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-`", ToggleLog, None),
        KeyBinding::new("escape", Cancel, None),
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
    ]);
    let numbers = ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6"];
    cx.bind_keys(
        numbers
            .into_iter()
            .enumerate()
            .map(|(ix, keys)| KeyBinding::new(keys, ShowTool(ix), None)),
    );
}

/// Dims the window behind a dialog.
fn overlay(dialog: impl IntoElement) -> impl IntoElement {
    div()
        .id("overlay")
        .occlude()
        .absolute()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::rgba(0x00000099))
        .child(dialog)
}

/// A command waiting for the user to confirm it.
struct Confirm {
    action: Action,
    device_key: String,
    device_name: String,
    focus: FocusHandle,
}

pub struct Shell {
    devices: Entity<Devices>,
    device_info: Entity<DeviceInfo>,
    restore: Entity<RestoreView>,
    firmware: Entity<FirmwareView>,
    blobs: Entity<BlobsView>,
    ramdisk: Entity<RamdiskView>,
    tools: Entity<ToolsView>,
    drawer: Entity<LogDrawer>,
    confirm: Option<Confirm>,
    fonts: Fonts,
    tool: Tool,
    demo: bool,
    /// The left button went down on the titlebar; moving now drags the window.
    titlebar_pressed: bool,
    /// Quitting was refused because a restore is writing to the device.
    quit_blocked: bool,
    focus: FocusHandle,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    pub fn new(
        devices: Entity<Devices>,
        log: Entity<Log>,
        runtime: Handle,
        demo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let fonts = Fonts::detect(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        let shell = cx.entity().downgrade();
        let device_info = cx.new(|cx| {
            DeviceInfo::new(
                devices.clone(),
                fonts.clone(),
                (!demo).then(|| (runtime.clone(), AppleDb::new())),
                cx,
                move |action, window, cx| {
                    let _ = shell.update(cx, |shell, cx| shell.request(action, window, cx));
                },
            )
        });
        let vault = cx.new(|_| Vault::new(vault_dir()));
        let restore =
            cx.new(|cx| RestoreView::new(devices.clone(), vault.clone(), fonts.clone(), cx));
        let blobs = {
            let shell = cx.entity().downgrade();
            let restore = restore.clone();
            cx.new(|cx| {
                BlobsView::new(
                    devices.clone(),
                    vault,
                    fonts.clone(),
                    cx,
                    move |path, window, cx| {
                        restore.update(cx, |restore, cx| restore.set_blob(path, cx));
                        let _ = shell.update(cx, |shell, cx| {
                            shell.show(Tool::Restore, cx);
                            // The clicked button is gone; keep keyboard shortcuts working.
                            window.focus(&shell.focus, cx);
                        });
                    },
                )
            })
        };
        let ramdisk =
            cx.new(|cx| RamdiskView::new(devices.clone(), runtime.clone(), fonts.clone(), cx));
        let tools = cx.new(|_| ToolsView::new(fonts.clone()));
        let firmware = {
            let shell = cx.entity().downgrade();
            let restore = restore.clone();
            cx.new(|cx| {
                FirmwareView::new(
                    devices.clone(),
                    log.clone(),
                    runtime.clone(),
                    fonts.clone(),
                    cx,
                    move |path, window, cx| {
                        restore.update(cx, |restore, cx| restore.set_ipsw(path, cx));
                        let _ = shell.update(cx, |shell, cx| {
                            shell.show(Tool::Restore, cx);
                            // The clicked button is gone; keep keyboard shortcuts working.
                            window.focus(&shell.focus, cx);
                        });
                    },
                )
            })
        };
        // Closing during the critical part of a restore could leave the device unusable.
        let guard = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            guard
                .update(cx, |shell, cx| shell.allow_quit(cx))
                .unwrap_or(true)
        });
        Self {
            devices,
            device_info,
            restore,
            firmware,
            blobs,
            ramdisk,
            tools,
            confirm: None,
            drawer: cx.new(|cx| LogDrawer::new(log, fonts.clone(), cx)),
            fonts,
            tool: Tool::DeviceInfo,
            demo,
            titlebar_pressed: false,
            quit_blocked: false,
            focus,
        }
    }

    /// Refuse to quit while a restore writes to the device, and say why.
    fn allow_quit(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.devices.read(cx).restore_critical() {
            return true;
        }
        self.quit_blocked = true;
        self.drawer.update(cx, |drawer, cx| {
            drawer.open = true;
            cx.notify();
        });
        cx.notify();
        false
    }

    fn quit_notice(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let close = cx.listener(|this, _, _, cx| {
            this.quit_blocked = false;
            cx.notify();
        });
        overlay(
            div()
                .w(px(400.))
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .rounded_lg()
                .bg(theme::sidebar())
                .border_1()
                .border_color(theme::border())
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("A restore is writing to the device"),
                )
                .child(div().text_color(theme::text_muted()).child(
                    "Quitting now could leave the device unusable until it is restored again. \
                     Keep the app open and the cable connected until the restore finishes.",
                ))
                .child(
                    div().flex().justify_end().child(
                        button("quit-notice-ok", "Keep waiting")
                            .h(px(30.))
                            .px_3()
                            .rounded_md()
                            .bg(theme::accent())
                            .text_size(px(13.))
                            .hover(|s| s.opacity(0.85))
                            .on_click(close)
                            .child("Keep waiting"),
                    ),
                ),
        )
    }

    fn show(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        cx.notify();
    }

    // -- device commands ---------------------------------------------------

    /// Run a command on the selected device, after a confirmation if it interrupts its user.
    fn request(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(device) = self.devices.read(cx).selected() else {
            return;
        };
        let key = device.key.clone();
        let device_name = device.display_name().to_string();
        if action == Action::ExitRecovery {
            self.run(action, &key, cx);
            return;
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.confirm = Some(Confirm {
            action,
            device_key: key,
            device_name,
            focus,
        });
        cx.notify();
    }

    fn run(&mut self, action: Action, key: &str, cx: &mut Context<Self>) {
        self.tool = Tool::DeviceInfo; // shows the result
        self.devices.update(cx, |devices, cx| {
            devices.run(action, key);
            cx.notify();
        });
        cx.notify();
    }

    fn answer(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm.take() {
            window.focus(&self.focus, cx);
            if confirmed {
                self.run(confirm.action, &confirm.device_key, cx);
            }
            cx.notify();
        }
    }

    fn confirm_dialog(&self, confirm: &Confirm, cx: &mut Context<Self>) -> impl IntoElement {
        let effect = match confirm.action {
            Action::EnterRecovery => {
                "It restarts to a screen showing a cable or computer. No data is erased. \
                 Use Exit Recovery to go back."
            }
            Action::ShutDown => "It turns off. It may start again by itself while plugged in.",
            _ => "It restarts. Anything unsaved on it is lost.",
        };
        let answer = |confirmed| {
            let shell = cx.entity().downgrade();
            move |window: &mut Window, cx: &mut App| {
                let _ = shell.update(cx, |shell, cx| shell.answer(confirmed, window, cx));
            }
        };
        let label = confirm.action.label();
        overlay(
            div()
                .track_focus(&confirm.focus)
                .w(px(400.))
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .rounded_lg()
                .bg(theme::sidebar())
                .border_1()
                .border_color(theme::border())
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{label}: {}?", confirm.device_name)),
                )
                .child(div().text_color(theme::text_muted()).child(effect))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(text_button(
                            "confirm-cancel",
                            "Cancel",
                            true,
                            theme::raised(),
                            answer(false),
                        ))
                        .child(text_button(
                            "confirm-run",
                            label,
                            true,
                            theme::accent(),
                            answer(true),
                        )),
                ),
        )
    }

    // -- titlebar ----------------------------------------------------------

    fn titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Without client decorations on Linux, the window manager adds its own controls.
        let own_controls = cfg!(target_os = "windows")
            || matches!(window.window_decorations(), Decorations::Client { .. });
        let corner = corner_radius(window);

        let drag_area = div()
            .id("titlebar-drag")
            .window_control_area(WindowControlArea::Drag)
            .absolute()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.titlebar_pressed = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.titlebar_pressed = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.titlebar_pressed = false),
            )
            .on_mouse_move(cx.listener(|this, _, window, _| {
                // Waiting for a movement leaves double-clicks intact.
                if std::mem::take(&mut this.titlebar_pressed) {
                    window.start_window_move();
                }
            }))
            .on_click(|event, window, _| {
                if event.is_right_click() {
                    window.show_window_menu(event.position());
                } else if event.click_count() == 2 {
                    window.zoom_window();
                }
            });

        div()
            .relative()
            .h(theme::TITLEBAR_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .bg(theme::rail())
            .rounded_t(corner)
            .pl(if cfg!(target_os = "macos") {
                px(80.)
            } else {
                px(12.)
            })
            .child(drag_area)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("iDevice Manager"),
                    )
                    .child(self.status_pill(cx)),
            )
            .when(own_controls, |d| {
                d.child(self.window_controls(window, corner, cx))
            })
    }

    fn status_pill(&self, cx: &App) -> impl IntoElement {
        let (color, text) = match self.devices.read(cx).selected() {
            Some(device) => {
                let demo = if self.demo { "Demo • " } else { "" };
                (
                    device_color(device),
                    format!("{demo}{} • {}", device.model_name(), device.mode_label()),
                )
            }
            None => (theme::text_muted(), "No device connected".to_string()),
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(20.))
            .px_2()
            .rounded_full()
            .bg(theme::raised())
            .text_size(px(11.))
            .child(dot(color))
            .child(text)
    }

    fn window_controls(
        &self,
        window: &Window,
        corner: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let supported = window.window_controls();
        let control = |id, label, path, area, hover: Rgba| {
            button(id, label)
                .window_control_area(area)
                .w(px(44.))
                .h_full()
                .hover(move |s| s.bg(hover))
                .child(icon(path, px(14.), theme::text()))
        };
        let (label, path) = if window.is_maximized() {
            ("Restore window", "icons/restore.svg")
        } else {
            ("Maximize", "icons/maximize.svg")
        };
        div()
            .relative()
            .h_full()
            .flex()
            .when(supported.minimize, |d| {
                d.child(
                    control(
                        "minimize",
                        "Minimize",
                        "icons/minimize.svg",
                        WindowControlArea::Min,
                        theme::selected(),
                    )
                    .on_click(|_, window, _| window.minimize_window()),
                )
            })
            .when(supported.maximize, |d| {
                d.child(
                    control(
                        "maximize",
                        label,
                        path,
                        WindowControlArea::Max,
                        theme::selected(),
                    )
                    .on_click(|_, window, _| window.zoom_window()),
                )
            })
            .child(
                control(
                    "close",
                    "Close",
                    "icons/close.svg",
                    WindowControlArea::Close,
                    theme::red(),
                )
                .rounded_tr(corner)
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.allow_quit(cx) {
                        window.remove_window();
                    }
                })),
            )
    }

    // -- device rail -------------------------------------------------------

    fn device_rail(&self, corner: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let devices = self.devices.read(cx);
        let selected = devices.selected_index();
        let entries: Vec<_> = devices
            .list()
            .iter()
            .enumerate()
            .map(|(ix, device)| {
                let text = format!("{}, {}", device.display_name(), device.mode_label());
                (
                    ix,
                    device_icon(device),
                    text,
                    device_color(device),
                    device.mode_label(),
                )
            })
            .collect();

        div()
            .id("device-rail")
            .w(theme::RAIL_WIDTH)
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_2()
            .bg(theme::rail())
            .rounded_bl(corner)
            .overflow_y_scroll()
            .children(entries.into_iter().map(|(ix, path, text, color, mode)| {
                self.rail_device(ix, path, text, color, mode, ix == selected, cx)
            }))
            .child(
                button("offline-lookup", "Browse firmware without a device")
                    .size(px(44.))
                    .rounded_full()
                    .bg(theme::sidebar())
                    .hover(|s| s.bg(theme::raised()))
                    .tooltip(tooltip("Browse firmware without a device"))
                    .on_click(cx.listener(|this, _, _, cx| this.show(Tool::Downloader, cx)))
                    .child(icon("icons/plus.svg", px(20.), theme::green())),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn rail_device(
        &self,
        ix: usize,
        path: &'static str,
        text: String,
        color: Rgba,
        mode: String,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(8.))
                        .w(px(4.))
                        .h(px(28.))
                        .rounded_r(px(4.))
                        .bg(white()),
                )
            })
            .child(
                button(("device", ix), text.clone())
                    .aria_selected(selected)
                    .relative()
                    .size(px(44.))
                    .rounded_full()
                    .bg(if selected {
                        theme::accent()
                    } else {
                        theme::raised()
                    })
                    .when(!selected, |d| d.hover(|s| s.bg(theme::border())))
                    .tooltip(tooltip(text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.devices.update(cx, |devices, cx| {
                            devices.select(ix);
                            cx.notify();
                        })
                    }))
                    .child(icon(path, px(22.), theme::text()))
                    .child(
                        div()
                            .absolute()
                            .right(px(-2.))
                            .bottom(px(-2.))
                            .size(px(14.))
                            .rounded_full()
                            .border_2()
                            .border_color(theme::rail())
                            .bg(color),
                    ),
            )
            // Tells several devices apart without hovering.
            .child(
                div()
                    .w_full()
                    .px_1()
                    .text_center()
                    .truncate()
                    .text_size(px(10.))
                    .text_color(theme::text_muted())
                    .child(mode),
            )
    }

    // -- sidebar -----------------------------------------------------------

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div()
            .id("tools")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .py_3()
            .flex()
            .flex_col()
            .gap(px(2.));
        for (ix, (title, tools)) in SECTIONS.iter().enumerate() {
            nav = nav.child(
                div()
                    .px_2()
                    .pb_1()
                    .when(ix > 0, |d| d.pt_4())
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(*title),
            );
            for tool in *tools {
                nav = nav.child(self.nav_item(*tool, cx));
            }
        }
        div()
            .w(theme::SIDEBAR_WIDTH)
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme::sidebar())
            .child(nav)
            .child(self.quick_actions(cx))
    }

    fn nav_item(&self, tool: Tool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active = self.tool == tool;
        let color = if active {
            theme::text()
        } else {
            theme::text_muted()
        };
        button(tool.label(), tool.label())
            .aria_selected(active)
            .justify_start()
            .gap(px(10.))
            .h(px(34.))
            .px_2()
            .rounded_md()
            .text_color(color)
            .when(active, |d| {
                d.bg(theme::selected()).font_weight(FontWeight::MEDIUM)
            })
            .when(!active, |d| d.hover(|s| s.bg(theme::hover())))
            .on_click(cx.listener(move |this, _, _, cx| this.show(tool, cx)))
            .child(icon(tool.icon(), px(18.), color))
            .child(div().flex_1().min_w_0().truncate().child(tool.label()))
    }

    fn quick_actions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let devices = self.devices.read(cx);
        let selected = devices.selected();
        let name = selected
            .map_or("No device", |d| d.display_name())
            .to_string();
        let enabled = |action| selected.is_some_and(|device| devices.can_run(action, device));
        let reason = |action: Action| match selected {
            None => "Connect a device first",
            Some(_) if devices.running().is_some() || devices.restoring().is_some() => {
                "Wait for the current command to finish"
            }
            Some(device) => action.unavailable(device),
        };
        let actions = [
            (Action::EnterRecovery, "icons/recovery.svg"),
            (Action::ExitRecovery, "icons/exit.svg"),
            (Action::Reboot, "icons/reboot.svg"),
        ]
        .map(|(action, path)| (action, path, enabled(action), reason(action)));
        let buttons = actions.map(|(action, path, enabled, reason)| {
            button(action.label(), action.label())
                .flex_1()
                .flex_col()
                .gap_1()
                .py(px(6.))
                .rounded_md()
                .when(enabled, |d| {
                    d.hover(|s| s.bg(theme::hover())).on_click(
                        cx.listener(move |this, _, window, cx| this.request(action, window, cx)),
                    )
                })
                .when(!enabled, |d| {
                    d.opacity(0.4)
                        .cursor_default()
                        .tab_stop(false)
                        .aria_label(format!("{}, unavailable: {reason}", action.label()))
                        .tooltip(tooltip(reason))
                })
                .child(icon(path, px(16.), theme::text()))
                .child(
                    div()
                        .w(px(56.))
                        .text_center()
                        .text_size(px(11.))
                        .line_height(px(13.))
                        .child(action.label()),
                )
        });
        div()
            .flex_none()
            .px_2()
            .py_2()
            .bg(theme::drawer())
            .child(
                div()
                    .px_2()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(name),
            )
            .child(div().flex().children(buttons))
    }

    // -- main view ---------------------------------------------------------

    fn main_view(&self) -> impl IntoElement {
        let tool = self.tool;
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .border_b_1()
                    .border_color(theme::border())
                    .child(icon(tool.icon(), px(20.), theme::text_muted()))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tool.label()),
                    ),
            )
            .child(match tool {
                Tool::DeviceInfo => self.device_info.clone().into_any_element(),
                Tool::Restore => self.restore.clone().into_any_element(),
                Tool::Downloader => self.firmware.clone().into_any_element(),
                Tool::Diagnostics => self.tools.clone().into_any_element(),
                Tool::Ramdisk => self.ramdisk.clone().into_any_element(),
                Tool::Blobs => self.blobs.clone().into_any_element(),
            })
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let corner = corner_radius(window);
        self.drawer.update(cx, |drawer, _| drawer.corner = corner);
        let content = div()
            .id("shell")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleLog, _, cx| {
                this.drawer.update(cx, |drawer, cx| drawer.toggle(cx))
            }))
            .on_action(cx.listener(|this, action: &ShowTool, _, cx| {
                if let Some(tool) = Tool::all().nth(action.0) {
                    this.show(tool, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                this.quit_blocked = false;
                this.answer(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Quit, _, cx| {
                if this.allow_quit(cx) {
                    cx.quit();
                }
            }))
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevious, window, cx| window.focus_prev(cx))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::canvas())
            .rounded(corner)
            .font_family(self.fonts.ui.clone())
            .text_size(px(14.))
            .text_color(theme::text())
            .child(self.titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.device_rail(corner, cx))
                    .child(self.sidebar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.main_view())
                            .child(self.drawer.clone()),
                    ),
            )
            .when_some(self.confirm.as_ref(), |d, confirm| {
                d.child(self.confirm_dialog(confirm, cx))
            })
            .when(self.quit_blocked, |d| d.child(self.quit_notice(cx)));
        window_frame(content, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    async fn open_demo(cx: &mut TestAppContext) -> (Entity<Shell>, VisualTestContext) {
        cx.update(bind_keys);
        let window = cx
            .update(|cx| {
                cx.open_window(Default::default(), |window, cx| {
                    let devices = cx.new(|_| Devices::demo());
                    let log = cx.new(|_| Log::default());
                    let runtime = crate::ui::test_runtime();
                    cx.new(|cx| Shell::new(devices, log, runtime, true, window, cx))
                })
            })
            .await
            .unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let shell = window.root(&mut cx).unwrap();
        (shell, cx)
    }

    #[gpui::test]
    async fn commands_wait_for_confirmation(cx: &mut TestAppContext) {
        let (shell, mut cx) = open_demo(cx).await;
        let request = |cx: &mut VisualTestContext| {
            shell.update_in(cx, |shell, window, cx| {
                shell.request(Action::Reboot, window, cx);
                assert!(shell.confirm.is_some());
            })
        };
        let sent = |cx: &VisualTestContext| {
            shell.read_with(cx, |shell, cx| {
                assert!(shell.confirm.is_none());
                shell.devices.read(cx).outcome().is_some()
            })
        };
        request(&mut cx);
        cx.simulate_keystrokes("escape");
        assert!(!sent(&cx));
        request(&mut cx);
        shell.update_in(&mut cx, |shell, window, cx| shell.answer(true, window, cx));
        assert!(sent(&cx));
    }

    #[gpui::test]
    async fn quitting_during_a_critical_restore_explains_itself(cx: &mut TestAppContext) {
        let (shell, mut cx) = open_demo(cx).await;
        shell.update(&mut cx, |shell, cx| {
            assert!(shell.allow_quit(cx));
            shell
                .devices
                .update(cx, |devices, _| devices.fake_critical_restore());
            assert!(!shell.allow_quit(cx));
            assert!(shell.quit_blocked && shell.drawer.read(cx).open);
        });
        cx.simulate_keystrokes("escape");
        shell.read_with(&cx, |shell, _| assert!(!shell.quit_blocked));
    }

    #[gpui::test]
    async fn keyboard_shortcuts(cx: &mut TestAppContext) {
        let (shell, mut cx) = open_demo(cx).await;
        cx.simulate_keystrokes("ctrl-4");
        shell.read_with(&cx, |shell, _| assert_eq!(shell.tool, Tool::Restore));

        let open =
            |cx: &VisualTestContext| shell.read_with(cx, |shell, cx| shell.drawer.read(cx).open);
        assert!(!open(&cx));
        cx.simulate_keystrokes("ctrl-`");
        assert!(open(&cx));
        cx.simulate_keystrokes("ctrl-`");
        assert!(!open(&cx));
    }
}
