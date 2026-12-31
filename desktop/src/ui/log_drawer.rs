//! The docked Activity Log at the bottom of the workspace.

use gpui::{
    Context, Entity, IntoElement, Render, UniformListScrollHandle, Window, div, prelude::*, px,
    relative, uniform_list,
};

use super::controls::{button, dot};
use crate::state::{Devices, Log};
use crate::theme::{self, Fonts};

pub struct LogDrawer {
    log: Entity<Log>,
    devices: Entity<Devices>,
    fonts: Fonts,
    /// Collapsed to its header bar when false.
    pub(super) open: bool,
    scroll: UniformListScrollHandle,
}

impl LogDrawer {
    pub fn new(
        log: Entity<Log>,
        devices: Entity<Devices>,
        fonts: Fonts,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&log, |this, _, cx| {
            this.scroll.scroll_to_bottom();
            cx.notify();
        })
        .detach();
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        Self {
            log,
            devices,
            fonts,
            open: true,
            scroll: UniformListScrollHandle::default(),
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
        div()
            .h(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .child(
                button("log-toggle", "Activity Log")
                    .aria_expanded(self.open)
                    .gap_2()
                    .h(px(24.))
                    .rounded_md()
                    .hover(|s| s.bg(theme::hover()))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
                    .child(dot(theme::green()))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Activity Log"),
                    )
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child(format!("{count} lines")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        button("log-copy", "Copy log")
                            .px_2()
                            .h(px(24.))
                            .rounded_md()
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()))
                            .when(count == 0, |d| d.opacity(0.4).tab_stop(false))
                            .when(count > 0, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    let text = this.log.read(cx).text();
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                                }))
                            })
                            .child("Copy"),
                    )
                    .child(
                        button("log-clear", "Clear log")
                            .px_2()
                            .h(px(24.))
                            .rounded_md()
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()))
                            .when(count == 0, |d| d.opacity(0.4).tab_stop(false))
                            .when(count > 0, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    this.log.update(cx, |log, cx| {
                                        log.clear();
                                        cx.notify();
                                    })
                                }))
                            })
                            .child("Clear"),
                    ),
            )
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

    /// The bottom bar: the restore stage and its progress, or Idle.
    fn status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let devices = self.devices.read(cx);
        let (text, fraction) = match devices.restoring() {
            Some(restoring) => (
                format!("{}: {}", restoring.title, restoring.stage),
                restoring.fraction,
            ),
            None => match devices.restore_outcome() {
                Some(Ok(done)) => (done.to_string(), None),
                Some(Err(error)) => (error.to_string(), None),
                None => ("Ready".into(), None),
            },
        };
        div()
            .h(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .border_t_1()
            .border_color(theme::border())
            .child(
                div()
                    .w(px(220.))
                    .flex_none()
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(text),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme::raised())
                    .when_some(fraction, |d, fraction| {
                        d.child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(theme::progress())
                                .w(relative(fraction.clamp(0.0, 1.0))),
                        )
                    }),
            )
    }
}

impl Render for LogDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.log.read(cx).len();
        div()
            .flex_none()
            .mx_4()
            .mb_4()
            .flex()
            .flex_col()
            .when(self.open, |d| d.h(theme::LOG_HEIGHT))
            .bg(theme::drawer())
            .rounded(px(10.))
            .border_1()
            .border_color(theme::border())
            .text_size(px(12.))
            .child(self.header(count, cx))
            .when(self.open, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .px_3()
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
                .child(self.status_bar(cx))
            })
    }
}
