//! The window frame that the app draws itself (client-side decorations).

use ac_ui::frame::{INSET, WinButton, drag_started, resize_edge, win_buttons};
use gpui::{ResizeEdge, Tiling};

#[test]
fn the_buttons_are_minimize_maximize_close_and_restore_when_maximized() {
    use WinButton::*;
    assert_eq!(
        win_buttons(true, true, false),
        vec![Minimize, Maximize, Close]
    );
    assert_eq!(
        win_buttons(true, true, true),
        vec![Minimize, Restore, Close]
    );
    assert_eq!(win_buttons(false, false, false), vec![Close]);
    assert_eq!(win_buttons(true, false, false), vec![Minimize, Close]);
}

#[test]
fn each_button_has_a_glyph_and_a_title() {
    for b in [
        WinButton::Minimize,
        WinButton::Maximize,
        WinButton::Restore,
        WinButton::Close,
    ] {
        assert!(!b.label().is_empty(), "{b:?}");
        assert!(!b.title().is_empty(), "{b:?}");
    }
    assert_eq!(WinButton::Close.title(), "Close");
}

const SIZE: (f32, f32) = (1000., 800.);

#[test]
fn resize_edge_finds_the_edges_and_the_corners() {
    let free = Tiling::default();
    assert_eq!(resize_edge((500., 400.), INSET, SIZE, free), None);
    assert_eq!(
        resize_edge((2., 2.), INSET, SIZE, free),
        Some(ResizeEdge::TopLeft)
    );
    assert_eq!(
        resize_edge((998., 2.), INSET, SIZE, free),
        Some(ResizeEdge::TopRight)
    );
    assert_eq!(
        resize_edge((2., 798.), INSET, SIZE, free),
        Some(ResizeEdge::BottomLeft)
    );
    assert_eq!(
        resize_edge((998., 798.), INSET, SIZE, free),
        Some(ResizeEdge::BottomRight)
    );
    assert_eq!(
        resize_edge((500., 3.), INSET, SIZE, free),
        Some(ResizeEdge::Top)
    );
    assert_eq!(
        resize_edge((500., 797.), INSET, SIZE, free),
        Some(ResizeEdge::Bottom)
    );
    assert_eq!(
        resize_edge((3., 400.), INSET, SIZE, free),
        Some(ResizeEdge::Left)
    );
    assert_eq!(
        resize_edge((997., 400.), INSET, SIZE, free),
        Some(ResizeEdge::Right)
    );
}

#[test]
fn a_tiled_side_has_no_resize_edge() {
    let tiled = Tiling {
        top: true,
        bottom: true,
        left: true,
        right: true,
    };
    assert_eq!(resize_edge((500., 3.), INSET, SIZE, tiled), None);
    assert_eq!(resize_edge((2., 2.), INSET, SIZE, tiled), None);
    assert_eq!(resize_edge((997., 400.), INSET, SIZE, tiled), None);
}

#[test]
fn a_small_move_after_a_press_does_not_move_the_window() {
    assert!(!drag_started((10., 10.), (12., 12.)));
    assert!(drag_started((10., 10.), (14., 10.)));
    assert!(drag_started((10., 10.), (10., 5.)));
}
