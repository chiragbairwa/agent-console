//! The window frame that the app draws itself (client-side decorations).
//!
//! GNOME on Wayland draws no frame for an app: the app draws its title bar, its window buttons
//! and its resize edges. This follows `client_side_decorations` of Zed at the same GPUI commit.
//! A desktop that draws its own frame (server-side decorations) gets none of this.

use gpui::{ResizeEdge, Tiling};

/// The band around the window for the shadow and for resizing, in pixels.
pub const INSET: f32 = 10.;
/// The corner radius of a window that is not tiled.
pub const ROUNDING: f32 = 10.;
/// A press on the title bar moves the window after the pointer moved this far.
pub const DRAG_START: f32 = 4.;

/// One window button of the title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl WinButton {
    /// The glyph of the button.
    pub fn label(self) -> &'static str {
        match self {
            WinButton::Minimize => "—",
            WinButton::Maximize => "□",
            WinButton::Restore => "❐",
            WinButton::Close => "✕",
        }
    }

    /// The tooltip and the accessible name.
    pub fn title(self) -> &'static str {
        match self {
            WinButton::Minimize => "Minimize",
            WinButton::Maximize => "Maximize",
            WinButton::Restore => "Restore",
            WinButton::Close => "Close",
        }
    }

    fn id(self) -> &'static str {
        match self {
            WinButton::Minimize => "win-min",
            WinButton::Maximize => "win-max",
            WinButton::Restore => "win-restore",
            WinButton::Close => "win-close",
        }
    }
}

/// The buttons, left to right: minimize and maximize when the window supports them, then close.
pub fn win_buttons(minimize: bool, maximize: bool, maximized: bool) -> Vec<WinButton> {
    let mut out = Vec::new();
    if minimize {
        out.push(WinButton::Minimize);
    }
    if maximize {
        out.push(if maximized {
            WinButton::Restore
        } else {
            WinButton::Maximize
        });
    }
    out.push(WinButton::Close);
    out
}

/// The resize edge under `pos`, or `None` inside the window. `size` is the window size with the
/// band. A tiled side has no band.
pub fn resize_edge(
    pos: (f32, f32),
    inset: f32,
    size: (f32, f32),
    tiling: Tiling,
) -> Option<ResizeEdge> {
    let (x, y) = pos;
    let (w, h) = size;
    let corner = inset * 1.5;
    if x > corner && x < w - corner && y > corner && y < h - corner {
        return None;
    }
    let (top, bottom) = (y < corner, y > h - corner);
    let (left, right) = (x < corner, x > w - corner);
    if !tiling.top && top && left {
        return Some(ResizeEdge::TopLeft);
    }
    if !tiling.top && top && right {
        return Some(ResizeEdge::TopRight);
    }
    if !tiling.bottom && bottom && left {
        return Some(ResizeEdge::BottomLeft);
    }
    if !tiling.bottom && bottom && right {
        return Some(ResizeEdge::BottomRight);
    }
    if !tiling.top && y < inset {
        Some(ResizeEdge::Top)
    } else if !tiling.bottom && y > h - inset {
        Some(ResizeEdge::Bottom)
    } else if !tiling.left && x < inset {
        Some(ResizeEdge::Left)
    } else if !tiling.right && x > w - inset {
        Some(ResizeEdge::Right)
    } else {
        None
    }
}

/// True when the pointer moved far enough from the press to move the window.
pub fn drag_started(from: (f32, f32), now: (f32, f32)) -> bool {
    let (dx, dy) = (now.0 - from.0, now.1 - from.1);
    dx * dx + dy * dy >= DRAG_START * DRAG_START
}

// ---------- GPUI ----------

use std::cell::Cell;

use gpui::{
    AnyElement, Bounds, Corners, CursorStyle, Decorations, Div, HitboxBehavior, Hsla, MouseButton,
    Pixels, Stateful, Window, canvas, div, point, prelude::*, px,
};

use crate::theme::Theme;

/// `AC_FORCE_CSD=1` draws the frame and the window buttons even when the desktop draws its own
/// frame. For checks on a display with no compositor (Xvfb), where GPUI keeps the desktop frame.
pub fn forced() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AC_FORCE_CSD").is_some())
}

/// True when the app draws the frame: the desktop asked for it, or `AC_FORCE_CSD` is set.
pub fn app_draws_frame(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. }) || forced()
}

fn tiling_of(window: &Window) -> Tiling {
    match window.window_decorations() {
        Decorations::Client { tiling } => tiling,
        Decorations::Server => Tiling::default(),
    }
}

fn size_of_window(window: &Window) -> (f32, f32) {
    let s = window.window_bounds().get_bounds().size;
    (f32::from(s.width), f32::from(s.height))
}

/// The corner radii for the content inside the frame. GPUI clips a child to a rectangle, not to
/// rounded corners, so a filled element at a window corner must round that corner itself. The
/// radius is 1 px smaller than the frame, for its border. Zero with a desktop frame or a tiled side.
pub fn content_radii(window: &Window) -> Corners<Pixels> {
    if !matches!(window.window_decorations(), Decorations::Client { .. }) {
        return Corners::default();
    }
    corner_radii(tiling_of(window), ROUNDING - 1.)
}

/// Round the four corners of an element with the radii of `content_radii`.
pub fn round<E: Styled>(e: E, r: Corners<Pixels>) -> E {
    e.rounded_tl(r.top_left)
        .rounded_tr(r.top_right)
        .rounded_bl(r.bottom_left)
        .rounded_br(r.bottom_right)
}

/// The corners of segment `i` of `n` in a row with rounded ends: the first rounds its left
/// corners and the last its right corners. GPUI clips a child to a rectangle, so a filled
/// segment paints over the rounded border of the row without this. `radius` is the radius of
/// the row minus its border.
pub fn segment<E: Styled>(e: E, i: usize, n: usize, radius: f32) -> E {
    let e = if i == 0 { e.rounded_l(px(radius)) } else { e };
    if i + 1 == n {
        e.rounded_r(px(radius))
    } else {
        e
    }
}

/// The radius of each corner: zero when one of its two sides is tiled.
pub fn corner_radii(tiling: Tiling, radius: f32) -> Corners<Pixels> {
    let r = |tiled: bool| if tiled { px(0.) } else { px(radius) };
    Corners {
        top_left: r(tiling.top || tiling.left),
        top_right: r(tiling.top || tiling.right),
        bottom_left: r(tiling.bottom || tiling.left),
        bottom_right: r(tiling.bottom || tiling.right),
    }
}

/// Wrap the whole window content in the frame: a transparent band for the shadow and the resize
/// edges, then a border with rounded corners. With a desktop frame, the content is returned as is.
pub fn decorate(content: AnyElement, window: &mut Window, t: &Theme) -> Stateful<Div> {
    let client = matches!(window.window_decorations(), Decorations::Client { .. });
    let tiling = tiling_of(window);
    let radii = corner_radii(tiling, ROUNDING);
    if client {
        window.set_client_inset(px(INSET));
        window.set_client_corner_radii(radii);
    } else {
        window.set_client_inset(px(0.));
        window.set_client_corner_radii(Corners::default());
    }
    let backdrop = div().id("window-backdrop").size_full();
    if !client {
        return backdrop.child(content);
    }
    thread_local! {
        static EDGE: Cell<Option<ResizeEdge>> = const { Cell::new(None) };
    }
    let inner = div()
        .cursor(CursorStyle::Arrow)
        .size_full()
        .overflow_hidden()
        .rounded_tl(radii.top_left)
        .rounded_tr(radii.top_right)
        .rounded_bl(radii.bottom_left)
        .rounded_br(radii.bottom_right)
        .border_color(t.line)
        .when(!tiling.top, |d| d.border_t_1())
        .when(!tiling.bottom, |d| d.border_b_1())
        .when(!tiling.left, |d| d.border_l_1())
        .when(!tiling.right, |d| d.border_r_1())
        .when(!tiling.is_tiled(), |d| {
            d.shadow(vec![
                gpui::BoxShadow::new(
                    px(0.),
                    px(0.),
                    Hsla {
                        h: 0.,
                        s: 0.,
                        l: 0.,
                        a: 0.4,
                    },
                )
                .blur_radius(px(INSET / 2.)),
            ])
        })
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .child(content);
    backdrop
        .when(!tiling.top, |d| d.pt(px(INSET)))
        .when(!tiling.bottom, |d| d.pb(px(INSET)))
        .when(!tiling.left, |d| d.pl(px(INSET)))
        .when(!tiling.right, |d| d.pr(px(INSET)))
        .on_mouse_move(move |e, window, _| {
            let p = (f32::from(e.position.x), f32::from(e.position.y));
            let edge = resize_edge(p, INSET, size_of_window(window), tiling);
            if EDGE.with(|c| c.replace(edge)) != edge {
                window.refresh();
            }
        })
        .on_mouse_down(MouseButton::Left, move |e, window, _| {
            let p = (f32::from(e.position.x), f32::from(e.position.y));
            if let Some(edge) = resize_edge(p, INSET, size_of_window(window), tiling) {
                window.start_window_resize(edge);
            }
        })
        .child(inner)
        .child(
            canvas(
                |_, window, _| {
                    let s = window.window_bounds().get_bounds().size;
                    window.insert_hitbox(
                        Bounds::new(point(px(0.), px(0.)), s),
                        HitboxBehavior::Normal,
                    )
                },
                move |_, hitbox, window, _| {
                    let m = window.mouse_position();
                    let p = (f32::from(m.x), f32::from(m.y));
                    let Some(edge) = resize_edge(p, INSET, size_of_window(window), tiling) else {
                        return;
                    };
                    let style = match edge {
                        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
                        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
                        ResizeEdge::TopLeft | ResizeEdge::BottomRight => {
                            CursorStyle::ResizeUpLeftDownRight
                        }
                        ResizeEdge::TopRight | ResizeEdge::BottomLeft => {
                            CursorStyle::ResizeUpRightDownLeft
                        }
                    };
                    window.set_cursor_style(style, &hitbox);
                },
            )
            .size_full()
            .absolute(),
        )
}

/// The minimize, maximize (or restore) and close buttons at the right end of the title bar.
pub fn window_buttons(window: &Window, t: &Theme) -> Div {
    let c = window.window_controls();
    let maximized = window.is_maximized();
    let hover = Hsla { a: 0.12, ..t.ink };
    let warn = t.warn;
    let ink = t.ink;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(6.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(
            win_buttons(c.minimize, c.maximize, maximized)
                .into_iter()
                .map(move |b| {
                    let close = b == WinButton::Close;
                    div()
                        .id(b.id())
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .text_size(px(13.))
                        .text_color(ink)
                        .cursor_pointer()
                        .hover(move |s| {
                            if close {
                                s.bg(warn).text_color(gpui::white())
                            } else {
                                s.bg(hover)
                            }
                        })
                        .child(b.label())
                        .on_click(move |_, window, _| match b {
                            WinButton::Minimize => window.minimize_window(),
                            WinButton::Maximize | WinButton::Restore => window.zoom_window(),
                            WinButton::Close => window.remove_window(),
                        })
                }),
        )
}
