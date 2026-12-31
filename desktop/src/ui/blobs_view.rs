//! SHSH Blobs: the local vault of saved blobs, and importing into it.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Context, Entity, FontWeight, IntoElement, Render, Window, div, prelude::*, px};

use super::controls::{dot, text_button};
use crate::state::{Devices, Vault};
use crate::theme::{self, Fonts};

type UseBlob = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;

pub struct BlobsView {
    devices: Entity<Devices>,
    vault: Entity<Vault>,
    fonts: Fonts,
    use_blob: UseBlob,
    outcome: Option<Result<String, String>>,
}

impl BlobsView {
    pub fn new(
        devices: Entity<Devices>,
        vault: Entity<Vault>,
        fonts: Fonts,
        cx: &mut Context<Self>,
        use_blob: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
    ) -> Self {
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        cx.observe(&vault, |_, _, cx| cx.notify()).detach();
        Self {
            devices,
            vault,
            fonts,
            use_blob: Rc::new(use_blob),
            outcome: None,
        }
    }

    fn import(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let (mut added, mut errors) = (0, Vec::new());
        self.vault.update(cx, |vault, cx| {
            for file in &files {
                match vault.import(file) {
                    Ok(_) => added += 1,
                    Err(error) => errors.push(format!(
                        "{}: {error}",
                        file.file_name().unwrap_or_default().to_string_lossy()
                    )),
                }
            }
            cx.notify();
        });
        self.outcome = Some(if errors.is_empty() {
            Ok(format!(
                "Imported {added} blob{}",
                if added == 1 { "" } else { "s" }
            ))
        } else {
            Err(format!(
                "Imported {added}. Not imported: {}",
                errors.join("; ")
            ))
        });
        cx.notify();
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        // The dialog blocks, so it runs off the window's thread.
        let dialog = cx.background_spawn(async {
            rfd::FileDialog::new()
                .add_filter("SHSH blobs", &["shsh2", "shsh", "plist"])
                .pick_files()
        });
        cx.spawn(async move |this, cx| {
            if let Some(files) = dialog.await {
                let _ = this.update(cx, |this, cx| this.import(files, cx));
            }
        })
        .detach();
    }
}

impl Render for BlobsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ecid = self.devices.read(cx).selected().and_then(|d| d.ecid);
        let vault = self.vault.read(cx);
        let dir = vault.dir().to_owned();
        let blobs = vault.blobs.clone();
        let view = cx.entity().downgrade();
        let toolbar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(text_button(
                "import-blobs",
                "Import blobs…",
                true,
                theme::accent(),
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.pick(cx));
                },
            ))
            .child(text_button(
                "open-vault",
                "Show vault folder",
                true,
                theme::raised(),
                move |_, cx| {
                    let _ = std::fs::create_dir_all(&dir);
                    cx.reveal_path(&dir)
                },
            ))
            .children(self.outcome.clone().map(|outcome| {
                let (color, text) = match outcome {
                    Ok(text) => (theme::green(), text),
                    Err(text) => (theme::red(), text),
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(dot(color))
                    .child(div().truncate().child(text))
            }));
        let rows = blobs.into_iter().enumerate().map(|(ix, blob)| {
            let mine = Some(blob.ecid) == ecid;
            let version = match (&blob.version, &blob.build) {
                (Some(v), Some(b)) => format!("iOS {v} ({b})"),
                (Some(v), None) => format!("iOS {v}"),
                _ => "Version unknown".into(),
            };
            let use_blob = self.use_blob.clone();
            let path = blob.path.clone();
            let shown = blob.path.clone();
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .min_h(px(48.))
                .when(ix > 0, |d| d.border_t_1().border_color(theme::border()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().font_weight(FontWeight::MEDIUM).child(version))
                                .when(mine, |d| {
                                    d.child(
                                        div()
                                            .px_2()
                                            .rounded_full()
                                            .border_1()
                                            .border_color(theme::green())
                                            .text_color(theme::green())
                                            .text_size(px(11.))
                                            .child("This device"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(theme::text_muted())
                                .font_family(self.fonts.mono.clone())
                                .child(format!(
                                    "ECID 0x{:X} • generator {} • {}",
                                    blob.ecid,
                                    blob.generator.as_deref().unwrap_or("none"),
                                    blob.path.file_name().unwrap_or_default().to_string_lossy()
                                )),
                        ),
                )
                .child(
                    gpui::div()
                        .flex()
                        .gap_2()
                        .child(
                            super::controls::button(("use-blob", ix), "Use in Restore")
                                .h(px(28.))
                                .px_3()
                                .rounded_md()
                                .bg(theme::raised())
                                .text_size(px(13.))
                                .hover(|s| s.opacity(0.85))
                                .on_click(move |_, window, cx| use_blob(path.clone(), window, cx))
                                .child("Use in Restore"),
                        )
                        .child(
                            super::controls::button(("show-blob", ix), "Show in folder")
                                .h(px(28.))
                                .px_3()
                                .rounded_md()
                                .bg(theme::raised())
                                .text_size(px(13.))
                                .hover(|s| s.opacity(0.85))
                                .on_click(move |_, _, cx| cx.reveal_path(&shown))
                                .child("Show"),
                        ),
                )
        });
        let rows: Vec<_> = rows.collect();
        let list = if rows.is_empty() {
            div()
                .p_6()
                .text_center()
                .text_color(theme::text_muted())
                .child("No saved blobs yet. Import .shsh2 or .shsh files saved with tsschecker, blobsaver or Legacy iOS Kit.")
        } else {
            div().children(rows)
        };
        div()
            .id("blobs")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(toolbar)
            .child(
                div()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::sidebar())
                    .child(list),
            )
    }
}
