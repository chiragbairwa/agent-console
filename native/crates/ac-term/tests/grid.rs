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
