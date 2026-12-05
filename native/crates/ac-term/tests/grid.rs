use ac_term::{Damage, MouseAction, MouseButton, MouseMods, TermGrid};

#[test]
fn plain_text() {
    let mut g = TermGrid::new(20, 5, 100);
    g.feed(b"hello\r\nworld");
    assert_eq!(g.row_text(0), "hello");
    assert_eq!(g.row_text(1), "world");
    assert_eq!(g.cursor(), (5, 1));
}

#[test]
fn split_escape_across_feeds() {
    let mut a = TermGrid::new(20, 5, 100);
    a.feed(b"\x1b[31mred");
    let mut b = TermGrid::new(20, 5, 100);
    b.feed(b"\x1b[3");
    b.feed(b"1mred");
    assert_eq!(a.row_text(0), b.row_text(0));
    assert_eq!(a.cells(0).next().unwrap().fg, b.cells(0).next().unwrap().fg);
}

#[test]
fn split_utf8_across_feeds() {
    let mut g = TermGrid::new(20, 5, 100);
    let s = "é".as_bytes();
    g.feed(&s[..1]);
    g.feed(&s[1..]);
    assert_eq!(g.row_text(0), "é");
}

#[test]
fn scrollback_is_capped() {
    let mut g = TermGrid::new(10, 2, 100);
    for i in 0..500 {
        g.feed(format!("{i}\r\n").as_bytes());
    }
    assert_eq!(g.history_len(), 100);
}

#[test]
fn damage_lists_changed_rows() {
    let mut g = TermGrid::new(10, 5, 10);
    g.take_damage();
    g.feed(b"\x1b[3;1Hx");
    assert_eq!(g.take_damage(), Damage::Rows(vec![2]));
    assert_eq!(g.take_damage(), Damage::None);
}

#[test]
fn resize_keeps_text() {
    let mut g = TermGrid::new(20, 5, 100);
    g.feed(b"abc");
    g.resize(40, 10);
    assert_eq!(g.row_text(0), "abc");
}

#[test]
fn cells_carry_grid_column_after_wide_char() {
    let mut g = TermGrid::new(10, 2, 10);
    g.feed("漢ab".as_bytes());
    let cols: Vec<(char, u16)> = g.cells(0).take(3).map(|c| (c.ch, c.col)).collect();
    assert_eq!(cols, vec![('漢', 0), ('a', 2), ('b', 3)]);
    assert_eq!(g.cursor(), (4, 0));
}

#[test]
fn hidden_cursor_is_reported() {
    let mut g = TermGrid::new(10, 2, 10);
    assert!(g.cursor_visible());
    g.feed(b"\x1b[?25l");
    assert!(!g.cursor_visible());
    g.feed(b"\x1b[?25h");
    assert!(g.cursor_visible());
}

#[test]
fn scroll_shows_history_and_back() {
    let mut g = TermGrid::new(10, 3, 100);
    for i in 0..10 {
        g.feed(format!("l{i}\r\n").as_bytes());
    }
    // Screen: l8, l9, "".
    assert_eq!(g.row_text(0), "l8");
    g.scroll(2);
    assert_eq!(g.row_text(0), "l6");
    assert!(g.is_scrolled());
    g.scroll(-100);
    assert_eq!(g.row_text(0), "l8");
    assert!(!g.is_scrolled());
}

#[test]
fn new_output_returns_to_bottom() {
    let mut g = TermGrid::new(10, 3, 100);
    for i in 0..10 {
        g.feed(format!("l{i}\r\n").as_bytes());
    }
    g.scroll(2);
    g.scroll_to_bottom();
    assert_eq!(g.row_text(0), "l8");
}

// ---------- K5: mouse reports (tmux runs with `mouse on`) ----------

fn grid_with(modes: &[u8]) -> TermGrid {
    let mut g = TermGrid::new(80, 24, 100);
    g.feed(modes);
    g
}

const NONE: MouseMods = MouseMods {
    shift: false,
    alt: false,
    ctrl: false,
};

#[test]
fn no_mouse_mode_gives_no_report() {
    let g = grid_with(b"");
    assert_eq!(
        g.mouse_report(MouseButton::WheelUp, MouseAction::Press, 0, 0, NONE),
        None
    );
    assert_eq!(
        g.mouse_report(MouseButton::Left, MouseAction::Press, 0, 0, NONE),
        None
    );
}

#[test]
fn sgr_mode_reports_the_wheel_and_clicks_with_1_based_cells() {
    // tmux turns on button tracking (1000) and SGR coordinates (1006).
    let g = grid_with(b"\x1b[?1000h\x1b[?1006h");
    let r = |b, a, c, row, m| {
        g.mouse_report(b, a, c, row, m)
            .map(|v| String::from_utf8(v).unwrap())
    };
    assert_eq!(
        r(MouseButton::WheelUp, MouseAction::Press, 4, 2, NONE).as_deref(),
        Some("\x1b[<64;5;3M")
    );
    assert_eq!(
        r(MouseButton::WheelDown, MouseAction::Press, 0, 0, NONE).as_deref(),
        Some("\x1b[<65;1;1M")
    );
    assert_eq!(
        r(MouseButton::Left, MouseAction::Press, 9, 9, NONE).as_deref(),
        Some("\x1b[<0;10;10M")
    );
    assert_eq!(
        r(MouseButton::Left, MouseAction::Release, 9, 9, NONE).as_deref(),
        Some("\x1b[<0;10;10m")
    );
    assert_eq!(
        r(MouseButton::Right, MouseAction::Press, 0, 0, NONE).as_deref(),
        Some("\x1b[<2;1;1M")
    );
    let ctrl = MouseMods { ctrl: true, ..NONE };
    assert_eq!(
        r(MouseButton::Middle, MouseAction::Press, 0, 0, ctrl).as_deref(),
        Some("\x1b[<17;1;1M")
    );
}

#[test]
fn x10_mode_encodes_bytes_and_a_release_is_button_3() {
    let g = grid_with(b"\x1b[?1000h");
    assert_eq!(
        g.mouse_report(MouseButton::WheelDown, MouseAction::Press, 0, 0, NONE),
        Some(vec![0x1b, b'[', b'M', 32 + 65, 33, 33])
    );
    assert_eq!(
        g.mouse_report(MouseButton::Left, MouseAction::Release, 2, 1, NONE),
        Some(vec![0x1b, b'[', b'M', 32 + 3, 35, 34])
    );
    // A cell past column 222 cannot be encoded in one byte.
    assert_eq!(
        g.mouse_report(MouseButton::Left, MouseAction::Press, 300, 0, NONE),
        None
    );
}

#[test]
fn drag_motion_is_reported_only_in_drag_or_motion_mode() {
    let click = grid_with(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(
        click.mouse_report(MouseButton::Left, MouseAction::Motion, 1, 1, NONE),
        None
    );
    let drag = grid_with(b"\x1b[?1002h\x1b[?1006h");
    assert_eq!(
        drag.mouse_report(MouseButton::Left, MouseAction::Motion, 1, 1, NONE),
        Some(b"\x1b[<32;2;2M".to_vec())
    );
}

#[test]
fn turning_the_mode_off_stops_the_reports() {
    let mut g = grid_with(b"\x1b[?1000h\x1b[?1006h");
    g.feed(b"\x1b[?1000l");
    assert_eq!(
        g.mouse_report(MouseButton::WheelUp, MouseAction::Press, 0, 0, NONE),
        None
    );
}
