//! Tools: which command-line tools are installed, and how to install the rest.

use gpui::{ClipboardItem, Context, IntoElement, Render, Window, div, prelude::*, px};

use super::controls::{button, dot};
use crate::core::process::{KNOWN_TOOLS, Tools};
use crate::theme::{self, Fonts};

pub struct ToolsView {
    fonts: Fonts,
}

impl ToolsView {
    pub fn new(fonts: Fonts) -> Self {
        Self { fonts }
    }
}

impl Render for ToolsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Looked up on every render, so installing a tool shows at once.
        let tools = Tools::from_env();
        let missing = KNOWN_TOOLS
            .iter()
            .filter(|(name, _, _)| tools.find(name).is_err())
            .count();
        let rows = KNOWN_TOOLS
            .iter()
            .enumerate()
            .map(|(ix, (name, purpose, install))| {
                let found = tools.find(name).is_ok();
                let command = install.to_string();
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
                            .child(dot(if found { theme::green() } else { theme::red() }))
                            .child(
                                div()
                                    .text_color(if found { theme::text() } else { theme::red() })
                                    .child(if found { "Found" } else { "Missing" }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(170.))
                            .flex_none()
                            .font_family(self.fonts.mono.clone())
                            .child(*name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(*purpose),
                    )
                    .when(!found, |d| {
                        d.child(
                            div()
                                .max_w(px(330.))
                                .truncate()
                                .font_family(self.fonts.mono.clone())
                                .text_size(px(12.))
                                .child(*install),
                        )
                        .child(
                            button(
                                ("copy-install", ix),
                                format!("Copy install command for {name}"),
                            )
                            .h(px(26.))
                            .px_3()
                            .rounded_md()
                            .bg(theme::raised())
                            .text_size(px(12.))
                            .hover(|s| s.opacity(0.85))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()))
                            })
                            .child("Copy"),
                        )
                    })
            });
        let summary = if missing == 0 {
            "Every tool is installed.".to_string()
        } else {
            format!(
                "{missing} of {} tools are missing. Only the features that use them are affected.",
                KNOWN_TOOLS.len()
            )
        };
        let _ = cx;
        div()
            .id("tools")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_color(theme::text_muted()).child(summary))
            .child(
                div()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::sidebar())
                    .children(rows),
            )
            .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(
                "Tools are looked for in the folder named by IDM_TOOLS_DIR first, then in PATH.",
            ))
    }
}
