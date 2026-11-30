//! Key presses to terminal bytes (xterm). Based on the mapping in Zed `crates/terminal`.

use gpui::Keystroke;

/// The bytes for one key press, or `None` when the key sends nothing
/// (for example a lone modifier, or a platform shortcut).
pub fn encode_key(k: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    if m.platform {
        return None;
    }
    let plain = !m.control && !m.alt && !m.shift;
    let arrow = |c: char| -> Vec<u8> {
        if plain {
            if app_cursor {
                format!("\x1bO{c}")
            } else {
                format!("\x1b[{c}")
            }
            .into_bytes()
        } else {
            format!("\x1b[1;{}{c}", xterm_mod(k)).into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if plain {
            format!("\x1b[{n}~")
        } else {
            format!("\x1b[{n};{}~", xterm_mod(k))
        }
        .into_bytes()
    };
    let bytes: Vec<u8> = match k.key.as_str() {
        "enter" if m.alt => b"\x1b\r".to_vec(),
        "enter" if m.shift => b"\n".to_vec(),
        "enter" => b"\r".to_vec(),
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => b"\t".to_vec(),
        "escape" => vec![0x1b],
        "backspace" if m.control => vec![0x08],
        "backspace" if m.alt => b"\x1b\x7f".to_vec(),
        "backspace" => vec![0x7f],
        "space" if m.control => vec![0],
        "space" => b" ".to_vec(),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        key => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                // A named key with no mapping: send the typed text, if any.
                return k.key_char.as_ref().map(|s| s.as_bytes().to_vec());
            };
            if m.control {
                let b = ctrl_byte(c)?;
                return Some(if m.alt { vec![0x1b, b] } else { vec![b] });
            }
            let text = k.key_char.clone().unwrap_or_else(|| {
                if m.shift {
                    c.to_uppercase().collect()
                } else {
                    c.to_string()
                }
            });
            if m.alt {
                let mut v = vec![0x1b];
                v.extend_from_slice(text.as_bytes());
                v
            } else {
                text.into_bytes()
            }
        }
    };
    Some(bytes)
}

/// Ctrl + key: `@`..`_` and `a`..`z` map to 0..31.
fn ctrl_byte(c: char) -> Option<u8> {
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '7' | '-' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

/// The xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
fn xterm_mod(k: &Keystroke) -> u8 {
    let m = &k.modifiers;
    1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8
}

/// The bytes of a paste, as xterm.js sends them: each line break becomes CR,
/// and the text is wrapped in ESC[200~ … ESC[201~ when the app asks for
/// bracketed paste.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let body = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{body}\x1b[201~").into_bytes()
    } else {
        body.into_bytes()
    }
}
