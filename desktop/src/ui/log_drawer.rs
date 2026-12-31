//! The collapsible terminal panel at the bottom of the window.

use gpui::{
    Context, Entity, IntoElement, Pixels, Render, UniformListScrollHandle, Window, div, prelude::*,
    px, uniform_list,
};

use super::controls::{button, icon, tooltip};
use crate::state::Log;
use crate::theme::{self, Fonts};

pub struct LogDrawer {
    log: Entity<Log>,
    fonts: Fonts,
    pub(super) open: bool,
    scroll: UniformListScrollHandle,
    /// Rounds the bottom right corner to match the window.
    pub corner: Pixels,
}

impl LogDrawer {
    pub fn new(log: Entity<Log>, fonts: Fonts, cx: &mut Context<Self>) -> Self {
        cx.observe(&log, |this, _, cx| {
            this.scroll.scroll_to_bottom();
            cx.notify();
        })
        .detach();
        Self {
            log,
            fonts,
            open: false,
            scroll: UniformListScrollHandle::default(),
            corner: px(0.),
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        if self.open {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn header(&self, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let (chevron, label) = if self.open {
            ("icons/chevron-down.svg", "Hide log")
        } else {
            ("icons/chevron-up.svg", "Show log")
        };
        div()
            .h(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_2()
            .child(
                button("log-toggle", label)
                    .aria_expanded(self.open)
                    .gap_2()
                    .px_2()
                    .h(px(24.))
                    .rounded_md()
                    .hover(|s| s.bg(theme::hover()))
                    .tooltip(tooltip(format!("{label} (Ctrl+`)")))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
                    .child(icon(chevron, px(14.), theme::text_muted()))
                    .child("Log")
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child(format!("{count} lines")),
                    ),
            )
            .when(self.open && count > 0, |d| {
                d.child(
                    button("log-clear", "Clear log")
                        .px_2()
                        .h(px(24.))
                        .rounded_md()
                        .text_color(theme::text_muted())
                        .hover(|s| s.bg(theme::hover()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.log.update(cx, |log, cx| {
                                log.clear();
                                cx.notify();
                            })
                        }))
                        .child("Clear"),
                )
            })
    }

    fn lines(&self, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        uniform_list(
            "log-lines",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let log = this.log.read(cx);
                range
                    .filter_map(|ix| log.get(ix))
                    .map(|line| {
                        div()
                            .h(px(18.))
                            .flex()
                            .gap_3()
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .w(px(165.))
                                    .flex_none()
                                    .text_color(theme::text_muted())
                                    .child(line.source.clone()),
                            )
                            .child(line.text.clone())
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
    }
}

impl Render for LogDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.log.read(cx).len();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .when(self.open, |d| d.h(theme::DRAWER_HEIGHT))
            .bg(theme::drawer())
            .rounded_br(self.corner)
            .border_t_1()
            .border_color(theme::border())
            .text_size(px(12.))
            .child(self.header(count, cx))
            .when(self.open, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .px_4()
                        .pb_2()
                        .font_family(self.fonts.mono.clone())
                        .map(|d| {
                            if count == 0 {
                                d.text_color(theme::text_muted())
                                    .child("Output from the tools appears here.")
                            } else {
                                d.child(self.lines(count, cx))
                            }
                        }),
                )
            })
    }
}
