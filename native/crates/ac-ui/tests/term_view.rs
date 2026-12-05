//! K5: the wheel and clicks of the terminal view go to tmux as mouse reports.

use ac_term::{MouseMods, TermGrid};
use std::time::{Duration, Instant};

use ac_ui::term_view::{TILE_REPAINT, cell_at, repaint_delay, wheel_bytes};

#[test]
fn cell_at_maps_a_window_point_to_a_grid_cell() {
    // The element starts at (100, 50) with 4 px padding; a cell is 8 x 16 px.
    assert_eq!(cell_at(104., 54., (100., 50.), 4., 8., 16., 80, 24), (0, 0));
    assert_eq!(
        cell_at(
            104. + 8. * 5. + 3.,
            54. + 16. * 2. + 1.,
            (100., 50.),
            4.,
            8.,
            16.,
            80,
            24
        ),
        (5, 2)
    );
}

#[test]
fn cell_at_stays_in_the_grid() {
    assert_eq!(cell_at(0., 0., (100., 50.), 4., 8., 16., 80, 24), (0, 0));
    assert_eq!(
        cell_at(9000., 9000., (100., 50.), 4., 8., 16., 80, 24),
        (79, 23)
    );
}

#[test]
fn wheel_bytes_sends_one_report_for_each_step_when_tmux_asks_for_the_mouse() {
    let mut g = TermGrid::new(80, 24, 100);
    g.feed(b"\x1b[?1000h\x1b[?1006h");
    let none = MouseMods::default();
    assert_eq!(
        wheel_bytes(&g, 3, 1, 0, none),
        Some(b"\x1b[<64;2;1M\x1b[<64;2;1M\x1b[<64;2;1M".to_vec())
    );
    assert_eq!(
        wheel_bytes(&g, -1, 0, 0, none),
        Some(b"\x1b[<65;1;1M".to_vec())
    );
    assert_eq!(wheel_bytes(&g, 0, 0, 0, none), None);
}

#[test]
fn wheel_bytes_is_none_without_mouse_mode_so_the_view_scrolls_itself() {
    let g = TermGrid::new(80, 24, 100);
    assert_eq!(wheel_bytes(&g, 3, 0, 0, MouseMods::default()), None);
}

// ---------- B6: a canvas box repaints at most once in 100 ms ----------

#[test]
fn repaint_delay_paints_at_once_when_the_last_paint_is_old_or_missing() {
    let now = Instant::now();
    let min = Duration::from_millis(100);
    assert_eq!(repaint_delay(None, now, min), None);
    assert_eq!(
        repaint_delay(Some(now - Duration::from_millis(150)), now, min),
        None
    );
    assert_eq!(repaint_delay(Some(now - min), now, min), None);
}

#[test]
fn repaint_delay_waits_for_the_rest_of_the_interval() {
    let now = Instant::now();
    let min = Duration::from_millis(100);
    assert_eq!(
        repaint_delay(Some(now - Duration::from_millis(30)), now, min),
        Some(Duration::from_millis(70))
    );
    assert_eq!(repaint_delay(Some(now), now, min), Some(min));
}

/// B6, the user's choice on 2026-12-05: the boxes repaint at most 5 times a second.
#[test]
fn canvas_boxes_repaint_at_most_5_times_a_second() {
    assert_eq!(TILE_REPAINT, Duration::from_millis(200));
}
