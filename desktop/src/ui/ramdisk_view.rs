//! SSH Ramdisk: boot a ramdisk on a device in pwned DFU or kDFU mode, then reach it over SSH.

use std::path::PathBuf;

use gpui::{Context, Entity, FontWeight, IntoElement, Render, Rgba, Window, div, prelude::*, px};
use tokio::runtime::Handle;

use super::controls::{button, dot, text_button};
use crate::core::device::{Device, Mode};
use crate::core::process::Tools;
use crate::core::restore::{Chip, RamdiskFiles, boot_stage};
use crate::state::Devices;
use crate::theme::{self, Fonts};

const SSH: [&str; 9] = [
    "ssh",
    "-p",
    "2222",
    // Every ramdisk has its own host key, so remembering one only causes warnings.
    "-o",
    "StrictHostKeyChecking=no",
    "-o",
    "UserKnownHostsFile=/dev/null",
    "root@localhost",
    "",
];

pub struct RamdiskView {
    devices: Entity<Devices>,
    runtime: Handle,
    fonts: Fonts,
    files: RamdiskFiles,
    tunnel: Option<tokio::process::Child>,
    message: Option<(Rgba, String)>,
}

impl RamdiskView {
    pub fn new(
        devices: Entity<Devices>,
        runtime: Handle,
        fonts: Fonts,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        Self {
            devices,
            runtime,
            fonts,
            files: RamdiskFiles::default(),
            tunnel: None,
            message: None,
        }
    }

    fn pick(&mut self, slot: Option<usize>, cx: &mut Context<Self>) {
        let dialog = cx.background_spawn(async move {
            let dialog = rfd::FileDialog::new();
            match slot {
                Some(_) => dialog.pick_file(),
                None => dialog.pick_folder(),
            }
        });
        cx.spawn(async move |this, cx| {
            let Some(path) = dialog.await else { return };
            let _ = this.update(cx, |this, cx| {
                match slot {
                    Some(slot) => this.files.set(slot, path),
                    None => this.load_folder(path),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_folder(&mut self, dir: PathBuf) {
        let found = RamdiskFiles::from_folder(&dir);
        let count = (0..5).filter(|&ix| found.get(ix).is_some()).count();
        for ix in 0..5 {
            if let Some(path) = found.get(ix) {
                self.files.set(ix, path.clone());
            }
        }
        self.message = Some(if count == 5 {
            (theme::green(), "Found all five files".into())
        } else {
            (
                theme::amber(),
                format!("Found {count} of 5 files; choose the rest by hand"),
            )
        });
    }

    fn boot(&mut self, cx: &mut Context<Self>) {
        let devices = self.devices.read(cx);
        let Some(device) = devices.selected().cloned() else {
            return;
        };
        let generation = device
            .chip_id()
            .and_then(Chip::from_cpid)
            .map(|c| c.generation);
        match boot_stage(&self.files, &device, generation) {
            Ok(stage) => {
                self.message = None;
                self.devices.update(cx, |devices, cx| {
                    devices.start_restore(stage);
                    cx.notify();
                });
            }
            Err(error) => self.message = Some((theme::red(), error)),
        }
        cx.notify();
    }

    fn toggle_tunnel(&mut self, cx: &mut Context<Self>) {
        if self.tunnel.take().is_some() {
            self.message = Some((theme::text_muted(), "SSH tunnel stopped".into()));
        } else {
            let _runtime = self.runtime.enter();
            self.message = Some(match Tools::from_env().spawn("iproxy", ["2222", "22"]) {
                Ok(child) => {
                    self.tunnel = Some(child);
                    (
                        theme::green(),
                        "Port 2222 on this computer now leads to port 22 on the device".into(),
                    )
                }
                Err(error) => (theme::red(), error.to_string()),
            });
        }
        cx.notify();
    }

    fn open_terminal(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = Tools::from_env().open_in_terminal(&SSH[..SSH.len() - 1]) {
            self.message = Some((theme::red(), error));
            cx.notify();
        }
    }

    /// Whether the tunnel is still running; iproxy exits at once if the port is taken.
    fn tunnel_running(&mut self) -> bool {
        match self.tunnel.as_mut().map(|child| child.try_wait()) {
            Some(Ok(None)) => true,
            Some(_) => {
                self.tunnel = None;
                self.message = Some((
                    theme::red(),
                    "The SSH tunnel stopped. Check that port 2222 is free and usbmuxd is running."
                        .into(),
                ));
                false
            }
            None => false,
        }
    }
}

fn readiness(device: Option<&Device>) -> (Rgba, String) {
    match device {
        None => (
            theme::red(),
            "Connect a device in pwned DFU or kDFU mode.".into(),
        ),
        Some(d) if d.mode == Mode::Dfu && d.pwned.is_some() => (
            theme::green(),
            format!(
                "Ready: pwned DFU ({})",
                d.pwned.as_deref().unwrap_or_default()
            ),
        ),
        Some(d) if d.mode == Mode::Dfu => (
            theme::amber(),
            "In DFU mode, but not reported as pwned. Continue only if it is in kDFU mode.".into(),
        ),
        Some(d) => (
            theme::red(),
            format!(
                "The device is in {} mode. Put it in pwned DFU first (gaster or ipwndfu), or kDFU on 32-bit devices.",
                d.mode_label()
            ),
        ),
    }
}

impl Render for RamdiskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tunnel = self.tunnel_running();
        let devices = self.devices.read(cx);
        let device = devices.selected().cloned();
        let restoring = devices.restoring().map(|r| (r.title, r.stage.clone()));
        let outcome = devices.restore_outcome().cloned();
        let busy = restoring.is_some();
        let (color, ready) = readiness(device.as_ref());
        let can_boot = device.as_ref().is_some_and(|d| d.mode == Mode::Dfu) && !busy;
        let card = || {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded_lg()
                .bg(theme::sidebar())
                .border_1()
                .border_color(theme::border())
        };
        let rows = (0..5).map(|ix| {
            let file = self.files.get(ix).map(|p| {
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(100.))
                        .flex_none()
                        .text_color(theme::text_muted())
                        .child(RamdiskFiles::LABELS[ix]),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(self.fonts.mono.clone())
                        .when(file.is_none(), |d| d.text_color(theme::text_muted()))
                        .child(file.unwrap_or_else(|| "Not chosen".into())),
                )
                .child(
                    button(
                        ("pick-file", ix),
                        format!("Choose {}", RamdiskFiles::LABELS[ix]),
                    )
                    .h(px(28.))
                    .px_3()
                    .rounded_md()
                    .bg(theme::raised())
                    .text_size(px(13.))
                    .hover(|s| s.opacity(0.85))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(Some(ix), cx)))
                    .child("Choose…"),
                )
        });
        let view = cx.entity().downgrade();
        let act = move |f: fn(&mut Self, &mut Context<Self>)| {
            let view = view.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = view.update(cx, f);
            }
        };
        let status = match (&restoring, &outcome, &self.message) {
            (Some((title, stage)), _, _) => Some((theme::blue(), format!("{title}: {stage}"))),
            (_, _, Some(message)) => Some(message.clone()),
            (_, Some(Ok(text)), _) => Some((theme::green(), text.to_string())),
            (_, Some(Err(text)), _) => Some((theme::red(), text.to_string())),
            _ => None,
        };
        div()
            .id("ramdisk")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(card().flex_row().items_center().gap_2().child(dot(color)).child(div().flex_1().child(ready)))
            .children(status.map(|(color, text)| {
                div().flex().items_center().gap_2().child(dot(color)).child(div().flex_1().child(text))
            }))
            .child(
                card()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Ramdisk files"))
                            .child(text_button("load-folder", "Load folder…", true, theme::raised(), act(|this, cx| this.pick(None, cx)))),
                    )
                    .children(rows)
                    .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(
                        "Use files built for this exact model, for example with SSHRD_Script or Legacy iOS Kit. They are sent in the order shown.",
                    ))
                    .child(div().flex().child(text_button("boot", "Boot ramdisk", can_boot, theme::accent(), act(Self::boot)))),
            )
            .child(
                card()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("SSH"))
                    .child(div().text_color(theme::text_muted()).child(
                        "Once the ramdisk has booted, start the tunnel, then open a terminal. Most ramdisks use the password alpine.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(text_button(
                                "tunnel",
                                if tunnel { "Stop SSH tunnel" } else { "Start SSH tunnel" },
                                true,
                                if tunnel { theme::raised() } else { theme::accent() },
                                act(Self::toggle_tunnel),
                            ))
                            .child(text_button("open-ssh", "Open SSH Terminal", tunnel, theme::raised(), act(Self::open_terminal))),
                    )
                    .child(div().font_family(self.fonts.mono.clone()).text_size(px(12.)).text_color(theme::text_muted()).child(
                        "iproxy 2222 22  •  ssh -p 2222 root@localhost",
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_explains_the_mode() {
        let mut device = Device::new("d", Mode::Recovery);
        assert!(readiness(Some(&device)).1.contains("Recovery mode"));
        device.mode = Mode::Dfu;
        assert!(readiness(Some(&device)).1.contains("kDFU"));
        device.pwned = Some("checkm8".into());
        assert_eq!(readiness(Some(&device)).1, "Ready: pwned DFU (checkm8)");
    }
}
