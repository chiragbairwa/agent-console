//! Port of `src/viewer.ts`: the file viewer. It lists and reads the Markdown and HTML files
//! in the folder of a worker, and builds the HTTP response for one file.
//! The console never shows these files in its own page. The /view/ route serves them
//! with a CSP sandbox, so a script in a file cannot reach the console API or its cookie.
//! This crate has no HTTP, so `doc_response` gives a plain `DocResponse`.

pub use crate::docpath::{doc_ext, is_markdown, safe_rel};
use crate::ssh::Spawner;
use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};
use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct DocFile {
    pub path: String,
    /// Modification time in milliseconds since the epoch.
    pub mtime: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocList {
    pub root: String,
    pub files: Vec<DocFile>,
    pub truncated: bool,
    pub error: Option<String>,
}

const MAX_FILES: usize = 1000;
/// The largest file that the viewer serves.
pub const MAX_BYTES: u64 = 20 * 1024 * 1024;
const SKIP_DIRS: [&str; 7] = [
    "node_modules",
    "dist",
    "build",
    "out",
    "target",
    "vendor",
    "coverage",
];
const GIT_ARGS: [&str; 10] = [
    "ls-files",
    "-co",
    "--exclude-standard",
    "-z",
    "--",
    "*.md",
    "*.markdown",
    "*.html",
    "*.htm",
    "*.MD",
];

fn sort_files(files: &mut [DocFile]) {
    // The newest file first: the file that an agent just wrote is the one to read.
    files.sort_by(|a, b| {
        let (ma, mb) = (a.mtime.unwrap_or(0.0), b.mtime.unwrap_or(0.0));
        mb.partial_cmp(&ma)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| locale_cmp(&a.path, &b.path))
    });
}

/// Near to the default `localeCompare` (review #18): case does not count first, then a lowercase
/// letter comes before the same uppercase letter, then byte order. Accents and punctuation weights
/// of the full collation are not copied.
pub fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| {
            for (x, y) in a.chars().zip(b.chars()) {
                if x != y {
                    return y.is_lowercase().cmp(&x.is_lowercase());
                }
            }
            std::cmp::Ordering::Equal
        })
        .then_with(|| a.cmp(b))
}

fn clean(paths: &[String]) -> (Vec<DocFile>, bool) {
    let mut seen = HashSet::new();
    let mut all: Vec<String> = Vec::new();
    for p in paths {
        if let Some(s) = safe_rel(p)
            && doc_ext().is_match(&s)
            && !s.split('/').any(|d| d == "node_modules")
            && seen.insert(s.clone())
        {
            all.push(s);
        }
    }
    let truncated = all.len() > MAX_FILES;
    let files = all
        .into_iter()
        .take(MAX_FILES)
        .map(|path| DocFile { path, mtime: None })
        .collect();
    (files, truncated)
}

/// Walk a folder that is not a Git repository. Hidden folders and build output are left out.
fn walk(root: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
    if depth > 6 || out.len() > MAX_FILES {
        return;
    }
    let dir = if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel)
    };
    let Ok(ents) = std::fs::read_dir(dir) else {
        return;
    };
    for e in ents.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let r = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                walk(root, &r, depth + 1, out);
            }
        } else if ft.is_file() && doc_ext().is_match(&name) {
            out.push(r);
        }
    }
}

fn mtime_ms(p: &Path) -> Option<f64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(match m.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64() * 1000.0,
        Err(e) => -(e.duration().as_secs_f64() * 1000.0),
    })
}

fn split_nul(s: &str) -> Vec<String> {
    s.split('\0')
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

/// The Markdown and HTML files below a local folder. Git rules (.gitignore) apply in a repository.
pub fn list_local_docs(root: &Path) -> DocList {
    let root_s = root.to_string_lossy().into_owned();
    match std::fs::metadata(root) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return DocList {
                root: root_s,
                error: Some("not a folder".into()),
                ..Default::default()
            };
        }
        Err(_) => {
            return DocList {
                root: root_s,
                error: Some("no such folder".into()),
                ..Default::default()
            };
        }
    }
    let git = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(GIT_ARGS)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let paths = match git {
        Ok(o) if o.status.success() => split_nul(&String::from_utf8_lossy(&o.stdout)),
        _ => {
            let mut out = Vec::new();
            walk(root, "", 0, &mut out);
            out
        }
    };
    let (mut files, truncated) = clean(&paths);
    // A file that is deleted but still in the index has no mtime. It is left out.
    for f in &mut files {
        f.mtime = mtime_ms(&root.join(&f.path));
    }
    files.retain(|f| f.mtime.is_some());
    sort_files(&mut files);
    DocList {
        root: root_s,
        files,
        truncated,
        error: None,
    }
}

/// The Markdown and HTML files below a folder on a host. `exec` runs a command on that host.
pub async fn list_remote_docs(exec: &Spawner, root: &str) -> DocList {
    let mut cmd: Vec<String> = vec!["git".into(), "-C".into(), root.into()];
    cmd.extend(GIT_ARGS.iter().map(|s| s.to_string()));
    let git = exec(cmd, None, None).await;
    let paths: Vec<String> = if git.code == 0 {
        split_nul(&git.out)
    } else {
        let script = r#"cd -- "$1" && find . -maxdepth 7 \( -name ".*" ! -name . -o -name node_modules -o -name dist \) -prune -o -type f \( -iname "*.md" -o -iname "*.markdown" -o -iname "*.html" -o -iname "*.htm" \) -print | head -n 2000"#;
        let f = exec(
            vec![
                "sh".into(),
                "-c".into(),
                script.into(),
                "_".into(),
                root.into(),
            ],
            None,
            None,
        )
        .await;
        if f.code != 0 {
            let e = f.err.trim();
            let error = if e.is_empty() {
                "cannot read this folder"
            } else {
                e
            };
            return DocList {
                root: root.into(),
                error: Some(error.into()),
                ..Default::default()
            };
        }
        f.out
            .split('\n')
            .map(|s| s.strip_prefix("./").unwrap_or(s).to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let (mut files, truncated) = clean(&paths);
    sort_files(&mut files);
    DocList {
        root: root.into(),
        files,
        truncated,
        error: None,
    }
}

/// Read a local file below root. `None` when it is missing, too big, or a symbolic link points out of root.
pub fn read_local_doc(root: &Path, rel: &str) -> Option<Vec<u8>> {
    let s = safe_rel(rel)?;
    let base = std::fs::canonicalize(root).ok()?;
    let real = std::fs::canonicalize(base.join(&s)).ok()?;
    // The file must be below the root. The root itself is not a file.
    if real == base || !real.starts_with(&base) {
        return None;
    }
    let st = std::fs::metadata(&real).ok()?;
    if !st.is_file() || st.len() > MAX_BYTES {
        return None;
    }
    std::fs::read(&real).ok()
}

fn base64_decode(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// Read a file below root on a host. The same checks as `read_local_doc` run on the host.
/// The TS call has a time limit of 30 seconds.
pub async fn read_remote_doc(exec: &Spawner, root: &str, rel: &str) -> Option<Vec<u8>> {
    let s = safe_rel(rel)?;
    let script = "b=$(cd -- \"$1\" && pwd -P) || exit 3; f=$(realpath -- \"$1/$2\" 2>/dev/null) || exit 3; \
case \"$f\" in \"$b\"/*) ;; *) exit 3;; esac; [ -f \"$f\" ] || exit 3; \
[ \"$(wc -c < \"$f\")\" -le \"$3\" ] || exit 4; base64 < \"$f\"";
    let cmd = vec![
        "sh".to_string(),
        "-c".into(),
        script.into(),
        "_".into(),
        root.into(),
        s,
        MAX_BYTES.to_string(),
    ];
    let r = exec(cmd, None, Some(30000)).await;
    if r.code != 0 {
        return None;
    }
    Some(base64_decode(&r.out))
}

const MD_CSS: &str = r##"
:root{color-scheme:light;--bg:#fff;--ink:#1d2330;--muted:#6b7385;--line:#d8dde6;--code:#f3f5f8;--accent:#3b6ef5}
@media (prefers-color-scheme:dark){:root:not([data-theme="light"]){color-scheme:dark;--bg:#0d1117;--ink:#e6edf3;--muted:#8b949e;--line:#30363d;--code:#161b22;--accent:#6e9bff}}
:root[data-theme="dark"]{color-scheme:dark;--bg:#0d1117;--ink:#e6edf3;--muted:#8b949e;--line:#30363d;--code:#161b22;--accent:#6e9bff}
*{box-sizing:border-box}
html{background:var(--bg)}
body{margin:0 auto;max-width:900px;padding:24px 28px 64px;color:var(--ink);background:var(--bg);
  font:15px/1.6 system-ui,-apple-system,"Segoe UI",sans-serif;word-wrap:break-word}
h1,h2,h3,h4{line-height:1.25;margin:1.6em 0 .6em}h1{font-size:1.9em}h2{font-size:1.45em}h3{font-size:1.2em}
h1,h2{padding-bottom:.3em;border-bottom:1px solid var(--line)}
body>:first-child{margin-top:0}
a{color:var(--accent)}
code{font:.88em ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;background:var(--code);padding:.15em .35em;border-radius:5px}
pre{background:var(--code);border:1px solid var(--line);border-radius:8px;padding:12px 14px;overflow:auto;line-height:1.45}
pre code{background:none;padding:0;font-size:.85em}
blockquote{margin:0 0 1em;padding:0 1em;color:var(--muted);border-left:4px solid var(--line)}
table{border-collapse:collapse;margin:0 0 1em;display:block;overflow:auto;max-width:100%}
th,td{border:1px solid var(--line);padding:6px 12px;text-align:left}
th{background:var(--code)}
img{max-width:100%}
hr{border:0;border-top:1px solid var(--line);margin:2em 0}
li.task-list-item{list-style:none}li.task-list-item input{margin:0 .5em 0 -1.4em}
"##;

const MERMAID_SCRIPT: &str = r##"<script type="module">import m from 'https://cdn.jsdelivr.net/npm/mermaid@11.4.1/dist/mermaid.esm.min.mjs';
for (const c of document.querySelectorAll('pre>code.language-mermaid')) { const d = document.createElement('div'); d.className = 'mermaid'; d.textContent = c.textContent; c.parentElement.replaceWith(d); }
m.initialize({ startOnLoad: false, theme: getComputedStyle(document.documentElement).colorScheme === 'dark' ? 'dark' : 'default' }); m.run();</script>"##;

fn esc_html(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

/// The id of a heading: lower case, spaces to "-", other punctuation removed.
/// A repeated id gets "-1", "-2" and so on.
fn slug(text: &str, used: &mut HashSet<String>) -> String {
    let mut s = String::new();
    for c in text.trim().chars().flat_map(|c| c.to_lowercase()) {
        if c.is_alphanumeric() || c == '-' || c == '_' {
            s.push(c);
        } else if c.is_whitespace() {
            s.push('-');
        }
    }
    let mut id = s.clone();
    let mut n = 1;
    while !used.insert(id.clone()) {
        id = format!("{s}-{n}");
        n += 1;
    }
    id
}

/// Render Markdown to HTML with tables, strikethrough, task lists, autolinks and heading ids.
fn render_markdown(md: &str) -> String {
    // Ruling: Bun renders with md4c. pulldown-cmark is the nearest CommonMark and GFM renderer.
    // The markup of some elements differs in small details (for example the checkbox attributes).
    // Autolinks are added by `autolink`, because pulldown-cmark has no such option.
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut events: Vec<Event> = Parser::new_ext(md, opts).collect();
    let mut used = HashSet::new();
    let mut i = 0;
    while i < events.len() {
        if matches!(events[i], Event::Start(Tag::Heading { .. })) {
            let mut text = String::new();
            let mut j = i + 1;
            while j < events.len() && !matches!(events[j], Event::End(TagEnd::Heading(_))) {
                if let Event::Text(t) | Event::Code(t) = &events[j] {
                    text.push_str(t);
                }
                j += 1;
            }
            if let Event::Start(Tag::Heading { id, .. }) = &mut events[i]
                && id.is_none()
            {
                *id = Some(CowStr::from(slug(&text, &mut used)));
            }
        }
        i += 1;
    }
    let events = autolink(events);
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

/// The `autolinks` option of md4c: a bare `http://` or `https://` URL in text
/// becomes a link. Text inside a link or a code block stays as it is. Trailing
/// punctuation (`.,:;!?)'"`) is not part of the URL.
fn autolink(events: Vec<Event<'_>>) -> Vec<Event<'_>> {
    use pulldown_cmark::LinkType;
    static URL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = URL.get_or_init(|| regex::Regex::new(r"https?://[^\s<>]+").expect("a valid regex"));
    let mut out = Vec::with_capacity(events.len());
    let (mut in_link, mut in_code) = (0usize, 0usize);
    for ev in events {
        match &ev {
            Event::Start(Tag::Link { .. }) => in_link += 1,
            Event::End(TagEnd::Link) => in_link = in_link.saturating_sub(1),
            Event::Start(Tag::CodeBlock(_)) => in_code += 1,
            Event::End(TagEnd::CodeBlock) => in_code = in_code.saturating_sub(1),
            _ => {}
        }
        let Event::Text(t) = &ev else {
            out.push(ev);
            continue;
        };
        if in_link > 0 || in_code > 0 || !t.contains("://") {
            out.push(ev);
            continue;
        }
        let text = t.to_string();
        let mut last = 0;
        for m in re.find_iter(&text) {
            let url = m
                .as_str()
                .trim_end_matches(['.', ',', ':', ';', '!', '?', ')', '\'', '"']);
            if url.len() <= "https://".len() {
                continue;
            }
            let start = m.start();
            if start > last {
                out.push(Event::Text(CowStr::from(text[last..start].to_string())));
            }
            let u = CowStr::from(url.to_string());
            out.push(Event::Start(Tag::Link {
                link_type: LinkType::Autolink,
                dest_url: u.clone(),
                title: CowStr::from(""),
                id: CowStr::from(""),
            }));
            out.push(Event::Text(u));
            out.push(Event::End(TagEnd::Link));
            last = start + url.len();
        }
        if last == 0 {
            out.push(ev);
        } else if last < text.len() {
            out.push(Event::Text(CowStr::from(text[last..].to_string())));
        }
    }
    out
}

/// A full HTML page for a Markdown file. A ```mermaid block loads Mermaid (it needs the network).
pub fn markdown_page(md: &str, title: &str, theme: Option<&str>) -> String {
    let th = match theme {
        Some(t @ ("light" | "dark")) => format!(" data-theme=\"{t}\""),
        _ => String::new(),
    };
    let body = render_markdown(md);
    let mermaid = if body.contains("class=\"language-mermaid\"") {
        MERMAID_SCRIPT
    } else {
        ""
    };
    format!(
        "<!doctype html><html{th}><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{}</title><style>{MD_CSS}</style></head><body>\n{body}\n{mermaid}</body></html>",
        esc_html(title)
    )
}

/// The headers of every /view/ response. The sandbox gives the page an opaque origin:
/// it cannot read the console cookie or call the console API.
pub const VIEW_HEADERS: [(&str, &str); 5] = [
    (
        "content-security-policy",
        "sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads",
    ),
    ("x-content-type-options", "nosniff"),
    ("cache-control", "no-store"),
    ("referrer-policy", "no-referrer"),
    // A module script or a fetch() of the page comes from the opaque origin "null".
    // Only a holder of the view token gets here, so the file may go to that origin.
    ("access-control-allow-origin", "null"),
];

/// A plain HTTP response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The media type of a file name, as Bun gives it. Text types carry a charset.
fn mime_of(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html;charset=utf-8",
        "md" | "markdown" => "text/markdown;charset=utf-8",
        "txt" => "text/plain;charset=utf-8",
        "css" => "text/css;charset=utf-8",
        "js" | "mjs" => "text/javascript;charset=utf-8",
        "json" => "application/json;charset=utf-8",
        "xml" => "text/xml;charset=utf-8",
        "csv" => "text/csv;charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "pdf" => "application/pdf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// The response for one file. A Markdown file is rendered unless `source` is set.
pub fn doc_response(rel: &str, data: &[u8], source: bool, theme: Option<&str>) -> DocResponse {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let mut headers: Vec<(String, String)> = VIEW_HEADERS
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    if is_markdown(rel) && !source {
        headers.push(("content-type".into(), "text/html; charset=utf-8".into()));
        let page = markdown_page(&String::from_utf8_lossy(data), name, theme);
        return DocResponse {
            status: 200,
            headers,
            body: page.into_bytes(),
        };
    }
    let ty = if source {
        "text/plain; charset=utf-8"
    } else {
        mime_of(name)
    };
    let ty = if ty.starts_with("text/") && !ty.contains("charset") {
        format!("{ty}; charset=utf-8")
    } else {
        ty.to_string()
    };
    headers.push(("content-type".into(), ty));
    DocResponse {
        status: 200,
        headers,
        body: data.to_vec(),
    }
}
