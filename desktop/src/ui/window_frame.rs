//! Rounded corners, shadow and resize edges for windows without system decorations.

use gpui::{
    AnyElement, Bounds, BoxShadow, CursorStyle, Decorations, HitboxBehavior, IntoElement,
    MouseButton, Pixels, Point, ResizeEdge, Size, Window, canvas, div, hsla, point, prelude::*, px,
};

use crate::theme;

const SHADOW: Pixels = px(10.);
const ROUNDING: Pixels = px(10.);

/// Wrap the window's content. With system decorations the content is used as it is.
pub fn window_frame(content: impl IntoElement, window: &mut Window) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else {
        window.set_client_inset(px(0.));
        return content.into_any_element();
    };
    window.set_client_inset(SHADOW);

    let cursor_area = canvas(
        |_, window, _| {
            let size = window.window_bounds().get_bounds().size;
            window.insert_hitbox(
                Bounds::new(point(px(0.), px(0.)), size),
                HitboxBehavior::Normal,
            )
        },
        |_, hitbox, window, _| {
            let size = window.window_bounds().get_bounds().size;
            if let Some(edge) = resize_edge(window.mouse_position(), size) {
                window.set_cursor_style(resize_cursor(edge), &hitbox);
            }
        },
    );

    div()
        .id("window-frame")
        .size_full()
        .when(!tiling.top, |d| d.pt(SHADOW))
        .when(!tiling.bottom, |d| d.pb(SHADOW))
        .when(!tiling.left, |d| d.pl(SHADOW))
        .when(!tiling.right, |d| d.pr(SHADOW))
        .on_mouse_move(|_, window, _| window.refresh())
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            let size = window.window_bounds().get_bounds().size;
            if let Some(edge) = resize_edge(event.position, size) {
                window.start_window_resize(edge);
            }
        })
        .child(cursor_area.size_full().absolute().top_0().left_0())
        .child(
            div()
                .size_full()
                .overflow_hidden()
                .cursor(CursorStyle::Arrow)
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .when(!tiling.is_tiled(), |d| {
                    d.border_1().border_color(theme::border()).shadow(vec![
                        BoxShadow::new(px(0.), px(0.), hsla(0., 0., 0., 0.5))
                            .blur_radius(SHADOW / 2.),
                    ])
                })
                .when(!(tiling.top || tiling.left), |d| d.rounded_tl(ROUNDING))
                .when(!(tiling.top || tiling.right), |d| d.rounded_tr(ROUNDING))
                .when(!(tiling.bottom || tiling.left), |d| d.rounded_bl(ROUNDING))
                .when(!(tiling.bottom || tiling.right), |d| d.rounded_br(ROUNDING))
                .child(content),
        )
        .into_any_element()
}

/// Content does not clip to rounded corners, so the outermost panels round their own.
pub fn corner_radius(window: &Window) -> Pixels {
    match window.window_decorations() {
        Decorations::Client { tiling } if !tiling.is_tiled() => ROUNDING - px(1.),
        _ => px(0.),
    }
}

fn resize_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

fn resize_edge(at: Point<Pixels>, size: Size<Pixels>) -> Option<ResizeEdge> {
    let (top, bottom) = (at.y < SHADOW, at.y > size.height - SHADOW);
    let (left, right) = (at.x < SHADOW, at.x > size.width - SHADOW);
    Some(match (top, bottom, left, right) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (true, _, _, true) => ResizeEdge::TopRight,
        (_, true, true, _) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Top,
        (_, true, ..) => ResizeEdge::Bottom,
        (_, _, true, _) => ResizeEdge::Left,
        (_, _, _, true) => ResizeEdge::Right,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn edges_and_corners() {
        let edge = |x: f32, y: f32| resize_edge(point(px(x), px(y)), size(px(800.), px(600.)));
        assert_eq!(edge(2., 2.), Some(ResizeEdge::TopLeft));
        assert_eq!(edge(798., 598.), Some(ResizeEdge::BottomRight));
        assert_eq!(edge(400., 2.), Some(ResizeEdge::Top));
        assert_eq!(edge(2., 300.), Some(ResizeEdge::Left));
        assert_eq!(edge(400., 300.), None);
    }
}
