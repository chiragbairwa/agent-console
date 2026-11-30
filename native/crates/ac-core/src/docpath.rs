//! Port of `src/docpath.ts`: path rules of the file viewer.
//! The regex of `doc_links` uses a look-ahead. The regex crate has none,
//! so `doc_links` scans by hand and gives the same matches.

use regex::Regex;
use std::sync::OnceLock;

/// A path with a Markdown or HTML extension (case-insensitive).
pub fn doc_ext() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\.(md|markdown|html?)$").unwrap())
}

pub fn is_markdown(p: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\.(md|markdown)$").unwrap())
        .is_match(p)
}

/// A relative path that is safe to serve below a root. `None` for an empty path, a ".." part,
/// a hidden part (".env", ".git", ".ssh") or a control character. A backslash is a separator.
pub fn safe_rel(rel: &str) -> Option<String> {
    if rel.chars().any(|c| (c as u32) <= 0x1f || c as u32 == 0x7f) {
        return None;
    }
    let norm = rel.replace('\\', "/");
    let parts: Vec<&str> = norm
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let drive = |p: &str| {
        let b = p.as_bytes();
        b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    };
    if parts.is_empty() || parts.iter().any(|p| p.starts_with('.') || drive(p)) {
        return None;
    }
    Some(parts.join("/"))
}

/// The relative path of `p` below `root`, for a path that a terminal shows. `None` when `p` is outside root.
pub fn rel_inside(root: &str, p: &str) -> Option<String> {
    let r = root.trim_end_matches('/');
    if p.starts_with('/') {
        let prefix = format!("{r}/");
        return p.strip_prefix(prefix.as_str()).and_then(safe_rel);
    }
    if p.starts_with('~') {
        return None;
    }
    safe_rel(p)
}

/// The same set of characters that JavaScript `encodeURIComponent` keeps.
fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The URL of one file below a /view/ base. Each part is encoded.
/// `theme` is the theme toggle of the console, for a rendered Markdown page.
pub fn doc_url(view: &str, rel: &str, source: bool, theme: Option<&str>) -> String {
    let mut q: Vec<String> = Vec::new();
    if source {
        q.push("source=1".into());
    }
    if let Some(t) = theme
        && (t == "light" || t == "dark")
    {
        q.push(format!("theme={t}"));
    }
    let path = rel
        .split('/')
        .map(encode_component)
        .collect::<Vec<_>>()
        .join("/");
    let qs = q.join("&");
    if qs.is_empty() {
        format!("{view}{path}")
    } else {
        format!("{view}{path}?{qs}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocLink {
    /// 0-based column of the first character (UTF-16 units, as in the web page).
    pub start: usize,
    pub path: String,
}

fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn is_prefix(c: char) -> bool {
    js_space(c) || "'\"`([<=".contains(c)
}

fn is_first(c: char) -> bool {
    c == '~' || c == '.' || c == '/' || c == '_' || c.is_ascii_alphanumeric()
}

fn is_run(c: char) -> bool {
    !(js_space(c) || "'\"`()[]<>:".contains(c))
}

fn is_after(c: char) -> bool {
    js_space(c) || "'\"`)]>:,;.!?".contains(c)
}

/// The longest path that starts at `from` and ends with a document extension,
/// with an allowed character (or the line end) after it. Returns the end index.
fn path_end(chars: &[char], from: usize) -> Option<usize> {
    if from >= chars.len() || !is_first(chars[from]) {
        return None;
    }
    let mut run_end = from + 1;
    while run_end < chars.len() && is_run(chars[run_end]) {
        run_end += 1;
    }
    for e in (from + 1..=run_end).rev() {
        let head: String = chars[from..e].iter().collect();
        // The extension dot must come after the first character of the path.
        match doc_ext().find(&head) {
            Some(m) if m.start() >= 1 => {}
            _ => continue,
        }
        if e == chars.len() || is_after(chars[e]) {
            return Some(e);
        }
    }
    None
}

/// Markdown and HTML paths in one terminal line. `start` is the 0-based column of the first character.
pub fn doc_links(line: &str) -> Vec<DocLink> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i <= chars.len() {
        // First alternative: the line start, with no character taken.
        let mut found: Option<(usize, usize)> = None;
        if i == 0
            && let Some(e) = path_end(&chars, 0)
        {
            found = Some((0, e));
        }
        if found.is_none()
            && i < chars.len()
            && is_prefix(chars[i])
            && let Some(e) = path_end(&chars, i + 1)
        {
            found = Some((i + 1, e));
        }
        match found {
            Some((s, e)) => {
                let path: String = chars[s..e].iter().collect();
                if !path.starts_with("//") {
                    // The end of a URL such as https://example.com/a.html is not a link.
                    let start = chars[..s].iter().map(|c| c.len_utf16()).sum();
                    out.push(DocLink { start, path });
                }
                i = e.max(i + 1);
            }
            None => i += 1,
        }
    }
    out
}
