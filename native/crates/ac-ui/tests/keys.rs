use ac_ui::keys::encode_key;
use gpui::Keystroke;

fn ks(s: &'static str) -> Keystroke {
    let mut k = Keystroke::parse(s).unwrap();
    // A parsed plain key has no key_char; a real key press of "a" has one.
    if k.key.chars().count() == 1
        && !k.modifiers.control
        && !k.modifiers.alt
        && !k.modifiers.platform
    {
        k.key_char = Some(k.key.clone());
    }
    k
}

#[test]
fn enter_is_cr() {
    assert_eq!(encode_key(&ks("enter"), false), Some(b"\r".to_vec()));
}

#[test]
fn ctrl_c() {
    assert_eq!(encode_key(&ks("ctrl-c"), false), Some(vec![3]));
}

#[test]
fn arrow_up_normal_and_app_mode() {
    assert_eq!(encode_key(&ks("up"), false), Some(b"\x1b[A".to_vec()));
    assert_eq!(encode_key(&ks("up"), true), Some(b"\x1bOA".to_vec()));
}

#[test]
fn escape() {
    assert_eq!(encode_key(&ks("escape"), false), Some(vec![0x1b]));
}

#[test]
fn plain_char() {
    assert_eq!(encode_key(&ks("a"), false), Some(b"a".to_vec()));
}

#[test]
fn paste_is_bracketed_when_mode_on() {
    use ac_ui::keys::paste_bytes;
    assert_eq!(
        paste_bytes("a\nb", true),
        b"\x1b[200~a\rb\x1b[201~".to_vec()
    );
    assert_eq!(paste_bytes("a\nb", false), b"a\rb".to_vec());
    // CRLF counts as one line break, as in xterm.js.
    assert_eq!(paste_bytes("a\r\nb", false), b"a\rb".to_vec());
}

#[test]
fn drops_paste_quoted_paths_without_control_characters() {
    use std::path::PathBuf;

    let paths = [
        PathBuf::from("/tmp/plain.md"),
        PathBuf::from("/tmp/a space's.md"),
        PathBuf::from("/tmp/not\na\x1bpath"),
    ];
    assert_eq!(
        ac_ui::term_view::dropped_paths(&paths).as_deref(),
        Some("/tmp/plain.md '/tmp/a space'\\''s.md' ")
    );
    assert!(ac_ui::term_view::dropped_paths(&paths[2..]).is_none());
}
