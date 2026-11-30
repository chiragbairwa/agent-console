use ac_term::{Damage, TermGrid};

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
