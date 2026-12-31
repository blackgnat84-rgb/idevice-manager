//! SSH Ramdisk: boot a ramdisk on a device in pwned DFU or kDFU mode, then reach it over SSH.

use std::path::PathBuf;

use gpui::{Context, Entity, FontWeight, IntoElement, Render, Rgba, Window, div, prelude::*, px};
use tokio::runtime::Handle;

use super::controls::{button, dot, text_button};
use crate::core::device::{Device, Mode};
use crate::core::process::Tools;
use crate::core::restore::{Chip, Exploit, Generation, RamdiskFiles, boot_stage, can_pwn};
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
    exploit: Exploit,
    /// A boot this view started; the tunnel opens once it has finished.
    boot_started: bool,
    message: Option<(Rgba, String)>,
}

impl RamdiskView {
    pub fn new(
        devices: Entity<Devices>,
        runtime: Handle,
        fonts: Fonts,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&devices, |this, devices, cx| {
            let devices = devices.read(cx);
            let finished = this.boot_started && devices.restoring().is_none();
            let succeeded = matches!(devices.restore_outcome(), Some(Ok(_)));
            if finished {
                this.boot_started = false;
                if succeeded && this.tunnel.is_none() {
                    this.toggle_tunnel(cx);
                }
            }
            cx.notify();
        })
        .detach();
        Self {
            exploit: Exploit::Gaster,
            boot_started: false,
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
        match boot_stage(
            &self.files,
            &device,
            generation(Some(&device)),
            self.exploit,
        ) {
            Ok(stage) => {
                self.message = None;
                self.boot_started = true;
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

fn generation(device: Option<&Device>) -> Option<Generation> {
    device?
        .chip_id()
        .and_then(Chip::from_cpid)
        .map(|chip| chip.generation)
}

/// The status badge and what to do next.
fn readiness(device: Option<&Device>, pwnable: bool) -> (Rgba, &'static str, String) {
    let Some(d) = device else {
        return (
            theme::text_muted(),
            "No device",
            "Connect the device over USB.".into(),
        );
    };
    match d.mode {
        Mode::Dfu if d.exploited() => (
            theme::green(),
            "Pwned DFU / kDFU Ready",
            match &d.pwned {
                Some(exploit) => format!("Pwned with {exploit}. The ramdisk can be booted."),
                None => "Running a pwned iBSS (kDFU). The ramdisk can be booted.".into(),
            },
        ),
        Mode::Dfu if pwnable => (
            theme::amber(),
            "Standard DFU",
            "Booting pwns it first with the exploit chosen below, then checks that it worked."
                .into(),
        ),
        Mode::Dfu => (
            theme::amber(),
            "Standard DFU",
            "This chip cannot be pwned from here. Use one of the ways below.".into(),
        ),
        Mode::Normal => (
            theme::blue(),
            "Normal Mode",
            if pwnable {
                "Put the device in DFU mode with its buttons.".into()
            } else {
                "Enter kDFU mode from the jailbroken device, as described below.".into()
            },
        ),
        _ => (
            theme::blue(),
            "Recovery Mode",
            if pwnable {
                "Put the device in DFU mode with its buttons.".into()
            } else {
                "Start the device normally, then enter kDFU mode as described below.".into()
            },
        ),
    }
}

/// For A4 to A6: this app cannot pwn them, so the device has to be prepared first.
fn kdfu_card() -> gpui::Div {
    let step = |n: &'static str, text: &'static str| {
        div()
            .flex()
            .gap_2()
            .child(
                div()
                    .w(px(16.))
                    .flex_none()
                    .text_color(theme::text_muted())
                    .child(n),
            )
            .child(div().flex_1().min_w_0().child(text))
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded_lg()
        .bg(theme::sidebar())
        .border_1()
        .border_color(theme::border())
        .child(div().font_weight(FontWeight::SEMIBOLD).child("Prepare a 32-bit device"))
        .child(step("1.", "Jailbreak the device and install OpenSSH from Cydia (and Dropbear on iOS 10)."))
        .child(step(
            "2.",
            "Enter kDFU mode: open kDFUApp on the device and tap Enter kDFU, or run Legacy iOS \
             Kit's ./restore.sh --kdfu on this computer, which does it over SSH.",
        ))
        .child(step(
            "3.",
            "The screen turns black. Unplug and replug the cable if asked. Boot ramdisk unlocks \
             by itself once the device shows up in kDFU mode.",
        ))
        .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(
            "Without a jailbreak: pwned DFU with a checkm8-a5 board (A5) or ipwnder (A6) also works.",
        ))
}

impl Render for RamdiskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tunnel = self.tunnel_running();
        let devices = self.devices.read(cx);
        let device = devices.selected().cloned();
        let restoring = devices.restoring().map(|r| (r.title, r.stage.clone()));
        let outcome = devices.restore_outcome().cloned();
        let busy = restoring.is_some();
        let pwnable = can_pwn(generation(device.as_ref()));
        let (color, badge, ready) = readiness(device.as_ref(), pwnable);
        let exploited = device.as_ref().is_some_and(Device::exploited);
        let in_dfu = device.as_ref().is_some_and(|d| d.mode == Mode::Dfu);
        let can_boot = in_dfu && (exploited || pwnable) && !busy;
        let needs_pwn = in_dfu && !exploited && pwnable;
        let show_kdfu = device.is_some() && !exploited && !pwnable;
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
            .child(
                card()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .rounded_full()
                            .border_1()
                            .border_color(color)
                            .text_color(color)
                            .text_size(px(12.))
                            .child(dot(color))
                            .child(badge),
                    )
                    .child(div().flex_1().min_w_0().child(ready)),
            )
            .when(show_kdfu, |d| d.child(kdfu_card()))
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(text_button(
                                "boot",
                                if needs_pwn { "Pwn and boot ramdisk" } else { "Boot ramdisk" },
                                can_boot,
                                theme::accent(),
                                act(Self::boot),
                            ))
                            .when(needs_pwn, |d| {
                                let choice = |id, label, exploit: Exploit| {
                                    let on = self.exploit == exploit;
                                    button(id, label)
                                        .aria_selected(on)
                                        .h(px(24.))
                                        .px_3()
                                        .rounded_full()
                                        .text_size(px(12.))
                                        .bg(if on { theme::accent() } else { theme::raised() })
                                        .text_color(if on { theme::on_dark() } else { theme::text() })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.exploit = exploit;
                                            cx.notify();
                                        }))
                                        .child(label)
                                };
                                d.child(div().text_color(theme::text_muted()).child("Pwn with"))
                                    .child(
                                        div()
                                            .flex()
                                            .p(px(2.))
                                            .gap(px(2.))
                                            .rounded_full()
                                            .bg(theme::raised())
                                            .child(choice("exploit-gaster", "gaster", Exploit::Gaster))
                                            .child(choice("exploit-ipwndfu", "ipwndfu", Exploit::Ipwndfu)),
                                    )
                            }),
                    ),
            )
            .child(
                card()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("SSH"))
                    .child(div().text_color(theme::text_muted()).child(
                        "The tunnel starts by itself after a successful boot; then open a terminal. Most ramdisks use the password alpine.",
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
    fn readiness_names_the_state() {
        let mut device = Device::new("d", Mode::Normal);
        assert_eq!(readiness(Some(&device), false).1, "Normal Mode");
        assert!(readiness(Some(&device), false).2.contains("kDFU"));
        device.mode = Mode::Dfu;
        assert_eq!(readiness(Some(&device), true).1, "Standard DFU");
        device.kdfu = true;
        assert_eq!(readiness(Some(&device), false).1, "Pwned DFU / kDFU Ready");
    }
}
