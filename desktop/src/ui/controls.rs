//! Small elements shared by the views.

use gpui::{
    AnyView, App, Context, Div, ElementId, IntoElement, Pixels, Render, Rgba, Role, SharedString,
    Stateful, Svg, Window, div, prelude::*, px, svg,
};

use crate::core::device::{Access, Device, Mode};
use crate::theme;

pub fn icon(path: &'static str, size: Pixels, color: Rgba) -> Svg {
    svg().path(path).size(size).flex_none().text_color(color)
}

/// A focusable element that acts as a button for the mouse, keyboard and screen readers.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        // Always present, so gaining focus does not move anything.
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(|style| style.border_color(theme::accent()))
}

pub fn dot(color: Rgba) -> Div {
    div().size(px(8.)).flex_none().rounded_full().bg(color)
}

pub fn device_color(device: &Device) -> Rgba {
    match device.mode {
        _ if device.pwned.is_some() => theme::purple(),
        Mode::Normal if device.access != Access::Ready => theme::text_muted(),
        Mode::Normal => theme::green(),
        Mode::Recovery => theme::amber(),
        Mode::Dfu | Mode::Wtf => theme::blue(),
    }
}

pub fn device_icon(device: &Device) -> &'static str {
    match &device.product_type {
        Some(product) if product.starts_with("iPad") => "icons/tablet.svg",
        _ => "icons/phone.svg",
    }
}

/// A button with text. When disabled it cannot be focused or clicked.
pub fn text_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    background: Rgba,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label)
        .h(px(30.))
        .px_3()
        .rounded_md()
        .bg(background)
        // Blue primary buttons need light text on the light workspace.
        .when(background == theme::accent(), |d| {
            d.text_color(theme::on_dark())
        })
        .text_size(px(13.))
        .when(enabled, |d| {
            d.hover(|s| s.opacity(0.85))
                .on_click(move |_, window, cx| on_click(window, cx))
        })
        .when(!enabled, |d| {
            d.opacity(0.4).cursor_default().tab_stop(false)
        })
        .child(label)
}

struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(theme::rail())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::on_dark())
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}
