//! The file viewer of focus mode (`web/viewer.ts`). It lists the Markdown and HTML
//! files of one worker. A Markdown file is drawn natively from the raw text. An
//! HTML file shows "Open in Browser" and its source.
//!
//! The pure rules (filter, age text, paths, links, Markdown block model) are plain
//! functions. The GPUI view is at the end of the file.

use std::io::{Read, Write};
use std::ops::Range;

use ac_client::{Command, Endpoint};
use async_channel::Sender;
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, FontStyle, FontWeight,
    HighlightStyle, Hsla, InteractiveText, KeyDownEvent, SharedString, StrikethroughStyle,
    StyledText, UnderlineStyle, Window, div, prelude::*, px,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;

use crate::input::TextInput;
use crate::term_view::mono_font;
use crate::theme::{self, Theme};

// ---------------------------------------------------------------------------
// Paths and the file list
// ---------------------------------------------------------------------------

/// One file of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct DocFile {
    pub path: String,
    /// The change time in ms since the epoch.
    pub mtime: Option<i64>,
}

/// The answer of `GET /api/workers/<id>/docs`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocList {
    pub root: String,
    pub files: Vec<DocFile>,
    /// The `/view/<token>/<id>/` base (server relative, with a closing slash).
    pub view: String,
    pub truncated: bool,
    pub error: Option<String>,
}

/// Read the JSON answer of the docs route.
pub fn parse_list(v: &Value) -> DocList {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let files = v
        .get("files")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    let path = f.get("path")?.as_str()?.to_string();
                    let mtime = f.get("mtime").and_then(Value::as_f64).map(|m| m as i64);
                    Some(DocFile { path, mtime })
                })
                .collect()
        })
        .unwrap_or_default();
    DocList {
        root: s("root"),
        files,
        view: s("view"),
        truncated: v.get("truncated").and_then(Value::as_bool).unwrap_or(false),
        error: v.get("error").and_then(Value::as_str).map(String::from),
    }
}

/// Newest file first. Files with no time go last. The sort is stable.
pub fn sort_newest(files: &mut [DocFile]) {
    files.sort_by_key(|f| std::cmp::Reverse(f.mtime.unwrap_or(0)));
}

/// The files whose path has every word of the query, in any order. Case does not matter.
pub fn filter_docs(files: &[DocFile], q: &str) -> Vec<DocFile> {
    let words: Vec<String> = q
        .to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect();
    if words.is_empty() {
        return files.to_vec();
    }
    files
        .iter()
        .filter(|f| {
            let p = f.path.to_lowercase();
            words.iter().all(|w| p.contains(w.as_str()))
        })
        .cloned()
        .collect()
}

/// "5 min", "3 h", "2 d" since a time. Empty when there is no time.
pub fn age(t: Option<i64>, now: i64) -> String {
    let t = match t {
        Some(t) if t != 0 => t,
        _ => return String::new(),
    };
    let m = (((now - t) as f64) / 60000.).round().max(0.) as i64;
    if m < 60 {
        format!("{m} min")
    } else if m < 60 * 48 {
        format!("{} h", ((m as f64) / 60.).round() as i64)
    } else {
        format!("{} d", ((m as f64) / 1440.).round() as i64)
    }
}

/// True for `.md` and `.markdown` (case does not matter).
pub fn is_markdown(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    l.ends_with(".md") || l.ends_with(".markdown")
}

/// A relative path that is safe to serve below a root. `None` for an empty path, a
/// ".." part, a hidden part or a control character. A backslash is a separator.
pub fn safe_rel(rel: &str) -> Option<String> {
    if rel.chars().any(|c| c < ' ' || c == '\x7f') {
        return None;
    }
    let n = rel.replace('\\', "/");
    let parts: Vec<&str> = n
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

/// The relative path of `p` below `root`, for a path that a terminal shows.
/// `None` when `p` is outside the root.
pub fn rel_inside(root: &str, p: &str) -> Option<String> {
    let r = root.trim_end_matches('/');
    if p.starts_with('/') {
        return p
            .strip_prefix(r)
            .and_then(|x| x.strip_prefix('/'))
            .and_then(safe_rel);
    }
    if p.starts_with('~') {
        return None;
    }
    safe_rel(p)
}

fn encode_component(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// The URL of one file below a `/view/` base. Each part is encoded.
pub fn doc_url(view: &str, rel: &str, source: bool, theme: Option<&str>) -> String {
    let mut q: Vec<&str> = Vec::new();
    if source {
        q.push("source=1");
    }
    match theme {
        Some("light") => q.push("theme=light"),
        Some("dark") => q.push("theme=dark"),
        _ => {}
    }
    let path: Vec<String> = rel.split('/').map(encode_component).collect();
    let mut u = format!("{view}{}", path.join("/"));
    if !q.is_empty() {
        u.push('?');
        u.push_str(&q.join("&"));
    }
    u
}

/// Markdown and HTML paths in one terminal line (the same rules as `docLinks` in
/// `src/docpath.ts`; `ac_core::docpath::doc_links` has the same result). `start`
/// is the 0-based column of the first character.
pub fn doc_links(line: &str) -> Vec<(usize, String)> {
    let c: Vec<char> = line.chars().collect();
    let n = c.len();
    let is_pre = |ch: char| ch.is_whitespace() || "'\"`([<=".contains(ch);
    let is_first =
        |ch: char| ch.is_ascii_alphanumeric() || ch == '_' || ch == '~' || ch == '.' || ch == '/';
    let in_run = |ch: char| !(ch.is_whitespace() || "'\"`()[]<>:".contains(ch));
    let lower = |i: usize| c[i].to_ascii_lowercase();
    let ext_at = |end: usize| -> Option<usize> {
        // The length of the extension (with the dot) that ends at `end`.
        for e in ["markdown", "html", "htm", "md"] {
            let l = e.len() + 1;
            if end >= l
                && c[end - l] == '.'
                && (0..e.len()).all(|k| lower(end - l + 1 + k) == e.as_bytes()[k] as char)
            {
                return Some(l);
            }
        }
        None
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let ok_pre = i == 0 || is_pre(c[i - 1]);
        if !(ok_pre && is_first(c[i])) {
            i += 1;
            continue;
        }
        let mut e = i;
        while e < n && in_run(c[e]) {
            e += 1;
        }
        let mut found = None;
        let mut k = e;
        while k > i + 1 {
            if let Some(l) = ext_at(k)
                && k - l > i
            {
                let next_ok = if k == e {
                    k == n || c[k].is_whitespace() || "'\"`)]>:".contains(c[k])
                } else {
                    ",;.!?".contains(c[k])
                };
                if next_ok {
                    found = Some(k);
                    break;
                }
            }
            k -= 1;
        }
        match found {
            Some(k) => {
                let path: String = c[i..k].iter().collect();
                if !path.starts_with("//") {
                    out.push((i, path));
                }
                i = k;
            }
            None => i += 1,
        }
    }
    out
}

/// UTF-8 byte ranges for GPUI hit testing.
pub fn doc_link_ranges(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut chars = text.char_indices().enumerate();
    doc_links(text)
        .into_iter()
        .filter_map(|(column, path)| {
            let (_, (start, _)) = chars.find(|(i, _)| *i == column)?;
            Some((start..start + path.len(), path))
        })
        .collect()
}

/// What a link of a Markdown file opens.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// A web link or a mail link: the browser opens it.
    Web(String),
    /// Another document below the root: the viewer shows it.
    Doc(String),
}

/// Resolve a link of the file `cur` (a path below the root).
pub fn resolve_link(cur: &str, href: &str) -> Option<LinkTarget> {
    let h = href.trim();
    let lower = h.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return Some(LinkTarget::Web(h.to_string()));
    }
    let path = h.split(['#', '?']).next().unwrap_or("");
    if path.is_empty()
        || lower.contains("://")
        || !{
            let l = path.to_ascii_lowercase();
            is_markdown(&l) || l.ends_with(".html") || l.ends_with(".htm")
        }
    {
        return None;
    }
    let mut parts: Vec<&str> = if path.starts_with('/') {
        Vec::new()
    } else {
        let mut d: Vec<&str> = cur.split('/').collect();
        d.pop();
        d
    };
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            x => parts.push(x),
        }
    }
    safe_rel(&parts.join("/")).map(LinkTarget::Doc)
}

// ---------------------------------------------------------------------------
// The HTTP read of a file
// ---------------------------------------------------------------------------

/// The largest file that the viewer reads, in bytes.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

/// `GET path` on `base` (`http://host:port`) and return the body. The `/view/` URL
/// holds its own token, so there is no header. The client uses HTTP/1.0, so the
/// answer is never chunked.
pub fn http_get(base: &str, path: &str) -> Result<Vec<u8>, String> {
    let hostport = base
        .strip_prefix("http://")
        .ok_or_else(|| format!("only http is supported: {base}"))?
        .trim_end_matches('/');
    let mut s = std::net::TcpStream::connect(hostport).map_err(|e| e.to_string())?;
    let t = Some(std::time::Duration::from_secs(30));
    let _ = s.set_read_timeout(t);
    let _ = s.set_write_timeout(t);
    // One write: `write!` on a TcpStream can send the request in parts.
    let req = format!("GET {path} HTTP/1.0\r\nHost: {hostport}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    s.take(MAX_BYTES as u64 + 16 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    let cut = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("bad answer")?;
    let head = String::from_utf8_lossy(&buf[..cut]).to_string();
    let code: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or("bad status line")?;
    if code != 200 {
        return Err(format!("HTTP {code}"));
    }
    let body = buf[cut + 4..].to_vec();
    if body.len() > MAX_BYTES {
        return Err("the file is too large".into());
    }
    Ok(body)
}

// ---------------------------------------------------------------------------
// The Markdown block model
// ---------------------------------------------------------------------------

/// A run of text with one style.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    /// `Some(done)` for a task list item.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Para(Vec<Span>),
    Code {
        lang: String,
        text: String,
    },
    /// The source of a ```mermaid block. The browser page draws the diagram.
    Mermaid(String),
    Quote(Vec<Block>),
    /// `start` is `Some(n)` for an ordered list.
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Table {
        head: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Rule,
}

#[derive(Default)]
struct TableB {
    head: Vec<Vec<Span>>,
    rows: Vec<Vec<Vec<Span>>>,
    row: Vec<Vec<Span>>,
}

#[derive(Default)]
struct Builder {
    stack: Vec<Vec<Block>>,
    lists: Vec<(Option<u64>, Vec<ListItem>)>,
    tasks: Vec<Option<bool>>,
    spans: Vec<Span>,
    bold: u32,
    italic: u32,
    strike: u32,
    links: Vec<String>,
    code: Option<(String, String)>,
    table: Option<TableB>,
}

impl Builder {
    fn push_block(&mut self, b: Block) {
        if let Some(top) = self.stack.last_mut() {
            top.push(b);
        }
    }

    fn take_spans(&mut self) -> Vec<Span> {
        std::mem::take(&mut self.spans)
    }

    /// Close the text of a tight list item or an HTML block as a paragraph.
    fn flush_para(&mut self) {
        let s = self.take_spans();
        if s.iter().any(|x| !x.text.trim().is_empty()) {
            self.push_block(Block::Para(s));
        }
    }

    fn add_text(&mut self, text: &str, code: bool) {
        self.spans.push(Span {
            text: text.to_string(),
            bold: self.bold > 0,
            italic: self.italic > 0,
            code,
            strike: self.strike > 0,
            link: self.links.last().cloned(),
        });
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::BlockQuote(_) => {
                self.flush_para();
                self.stack.push(Vec::new());
            }
            Tag::CodeBlock(kind) => {
                self.flush_para();
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => {
                        l.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(s) => {
                self.flush_para();
                self.lists.push((s, Vec::new()));
            }
            Tag::Item => {
                self.stack.push(Vec::new());
                self.tasks.push(None);
            }
            Tag::Table(_) => self.table = Some(TableB::default()),
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.links.push(dest_url.to_string())
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush_para(),
            TagEnd::Heading(l) => {
                let s = self.take_spans();
                self.push_block(Block::Heading(l as u8, s));
            }
            TagEnd::BlockQuote(_) => {
                self.flush_para();
                let b = self.stack.pop().unwrap_or_default();
                self.push_block(Block::Quote(b));
            }
            TagEnd::CodeBlock => {
                if let Some((lang, text)) = self.code.take() {
                    let text = text.trim_end_matches('\n').to_string();
                    if lang.eq_ignore_ascii_case("mermaid") {
                        self.push_block(Block::Mermaid(text));
                    } else {
                        self.push_block(Block::Code { lang, text });
                    }
                }
            }
            TagEnd::List(_) => {
                if let Some((start, items)) = self.lists.pop() {
                    self.push_block(Block::List { start, items });
                }
            }
            TagEnd::Item => {
                self.flush_para();
                let blocks = self.stack.pop().unwrap_or_default();
                let task = self.tasks.pop().flatten();
                if let Some(l) = self.lists.last_mut() {
                    l.1.push(ListItem { task, blocks });
                }
            }
            TagEnd::TableCell => {
                let c = self.take_spans();
                if let Some(t) = self.table.as_mut() {
                    t.row.push(c);
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.head = std::mem::take(&mut t.row);
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    let r = std::mem::take(&mut t.row);
                    t.rows.push(r);
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.push_block(Block::Table {
                        head: t.head,
                        rows: t.rows,
                    });
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link | TagEnd::Image => {
                self.links.pop();
            }
            TagEnd::HtmlBlock => self.flush_para(),
            _ => {}
        }
    }

    fn event(&mut self, ev: Event) {
        match ev {
            Event::Start(t) => self.start(t),
            Event::End(t) => self.end(t),
            Event::Text(t) => match self.code.as_mut() {
                Some(c) => c.1.push_str(&t),
                None => self.add_text(&t, false),
            },
            Event::Code(t) => self.add_text(&t, true),
            Event::Html(t) | Event::InlineHtml(t) => self.add_text(&t, false),
            Event::SoftBreak => self.add_text(" ", false),
            Event::HardBreak => self.add_text("\n", false),
            Event::Rule => {
                self.flush_para();
                self.push_block(Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(t) = self.tasks.last_mut() {
                    *t = Some(done);
                }
            }
            _ => {}
        }
    }
}

/// Parse Markdown text into blocks.
pub fn parse_markdown(src: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::default();
    b.stack.push(Vec::new());
    for ev in Parser::new_ext(src, opts) {
        b.event(ev);
    }
    b.flush_para();
    b.stack.into_iter().next().unwrap_or_default()
}

/// The plain text of some spans.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

// ---------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------

/// The events of the view.
pub enum FilesEvent {
    /// Esc or the Close button: the host hides the view. The terminal keeps running.
    Close,
}

/// The worker whose files the view shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewerWorker {
    pub id: String,
    pub name: String,
    pub cwd: String,
}

enum Content {
    Empty,
    Loading,
    Failed(String),
    Text { raw: String, blocks: Vec<Block> },
}

pub struct FilesView {
    tx: Sender<Command>,
    ep: Endpoint,
    theme: Theme,
    focus: FocusHandle,
    filter: Entity<TextInput>,
    worker: Option<ViewerWorker>,
    list: Option<DocList>,
    list_error: Option<String>,
    loading: bool,
    current: Option<String>,
    source: bool,
    content: Content,
    /// Counts each load. A late answer of an older load is dropped.
    gen_list: u64,
    gen_file: u64,
}

impl EventEmitter<FilesEvent> for FilesView {}

impl Focusable for FilesView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FilesView {
    pub fn new(tx: Sender<Command>, ep: Endpoint, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| TextInput::new("Filter .md and .html files", cx));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self {
            tx,
            ep,
            theme: theme::dark(),
            focus: cx.focus_handle(),
            filter,
            worker: None,
            list: None,
            list_error: None,
            loading: false,
            current: None,
            source: false,
            content: Content::Empty,
            gen_list: 0,
            gen_file: 0,
        }
    }

    /// The id of the worker whose files show.
    pub fn worker_id(&self) -> Option<&str> {
        self.worker.as_ref().map(|w| w.id.as_str())
    }

    /// Show the files of a worker. With `rel`, open that file too.
    pub fn open(
        &mut self,
        w: ViewerWorker,
        rel: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self.worker.as_ref().map(|x| x.id.as_str()) == Some(w.id.as_str())
            && self.list.is_some();
        self.worker = Some(w);
        if !same {
            self.current = None;
            self.source = false;
            self.list = None;
            self.content = Content::Empty;
        }
        match rel {
            Some(r) => {
                self.focus.focus(window, cx);
                self.show(Some(r), cx);
            }
            None => {
                let fh = self.filter.read(cx).focus_handle(cx);
                fh.focus(window, cx);
            }
        }
        self.reload(cx);
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Hide the view. The host gets `FilesEvent::Close`.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.current = None;
        self.content = Content::Empty;
        cx.emit(FilesEvent::Close);
        cx.notify();
    }

    /// Read the file list again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.worker.clone() else { return };
        self.gen_list += 1;
        let g = self.gen_list;
        self.loading = true;
        self.list_error = None;
        let (rtx, rrx) = async_channel::bounded(1);
        let path = format!("/api/workers/{}/docs", encode_component(&w.id));
        let _ = self.tx.try_send(Command::Request {
            path,
            body: None,
            reply: rtx,
        });
        cx.spawn(async move |this, cx| {
            let r = rrx.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.gen_list != g {
                    return;
                }
                this.loading = false;
                match r {
                    Ok(Ok(v)) => {
                        let mut l = parse_list(&v);
                        sort_newest(&mut l.files);
                        this.list = Some(l);
                        this.list_error = None;
                        // The file may wait for the /view/ base.
                        if let Some(c) = this.current.clone() {
                            this.show(Some(c), cx);
                        }
                    }
                    Ok(Err(e)) => this.list_error = Some(e),
                    Err(_) => this.list_error = Some("offline".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show(&mut self, rel: Option<String>, cx: &mut Context<Self>) {
        self.current = rel.clone();
        self.gen_file += 1;
        let g = self.gen_file;
        let (Some(rel), Some(view)) = (rel, self.list.as_ref().map(|l| l.view.clone())) else {
            self.content = if self.current.is_some() {
                Content::Loading
            } else {
                Content::Empty
            };
            cx.notify();
            return;
        };
        self.content = Content::Loading;
        let base = self.ep.base.clone();
        let url = doc_url(&view, &rel, true, None);
        let (rtx, rrx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = rtx.send_blocking(http_get(&base, &url));
        });
        let md = is_markdown(&rel);
        cx.spawn(async move |this, cx| {
            let r = rrx.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.gen_file != g {
                    return;
                }
                this.content = match r {
                    Ok(Ok(bytes)) => {
                        let raw = String::from_utf8_lossy(&bytes).to_string();
                        let blocks = if md { parse_markdown(&raw) } else { Vec::new() };
                        Content::Text { raw, blocks }
                    }
                    Ok(Err(e)) => Content::Failed(e),
                    Err(_) => Content::Failed("offline".into()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The URL that the browser opens for the current file.
    fn browser_url(&self, source: bool) -> Option<String> {
        let l = self.list.as_ref()?;
        let c = self.current.as_ref()?;
        Some(format!(
            "{}{}",
            self.ep.base,
            doc_url(&l.view, c, source, Some("dark"))
        ))
    }

    fn follow(&mut self, href: &str, cx: &mut Context<Self>) {
        let cur = self.current.clone().unwrap_or_default();
        match resolve_link(&cur, href) {
            Some(LinkTarget::Web(u)) => cx.open_url(&u),
            Some(LinkTarget::Doc(r)) => self.show(Some(r), cx),
            None => {}
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && !e.keystroke.modifiers.shift {
            cx.stop_propagation();
            self.close(cx);
        }
    }
}

// --- drawing ---------------------------------------------------------------

struct Rcx<'a> {
    t: &'a Theme,
    me: Entity<FilesView>,
    n: usize,
    /// The browser URL of the current file (for a mermaid block).
    browser: Option<String>,
}

const BODY: f32 = 14.;

fn link_button(id: SharedString, label: &str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .border_1()
        .border_color(t.line)
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .child(label.to_string())
}

fn inline(spans: &[Span], rc: &mut Rcx, color: Hsla, size: f32, bold: bool) -> AnyElement {
    let mut text = String::new();
    let mut hl: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    for s in spans {
        if s.text.is_empty() {
            continue;
        }
        let a = text.len();
        text.push_str(&s.text);
        let r = a..text.len();
        let mut h = HighlightStyle::default();
        if s.bold {
            h.font_weight = Some(FontWeight::BOLD);
        }
        if s.italic {
            h.font_style = Some(FontStyle::Italic);
        }
        if s.code {
            h.background_color = Some(rc.t.line);
        }
        if s.strike {
            h.strikethrough = Some(StrikethroughStyle {
                thickness: px(1.),
                color: None,
            });
        }
        if let Some(l) = &s.link {
            h.color = Some(rc.t.accent);
            h.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            });
            links.push((r.clone(), l.clone()));
        }
        if h != HighlightStyle::default() {
            hl.push((r, h));
        }
    }
    let st = StyledText::new(text).with_highlights(hl);
    let base = div()
        .text_size(px(size))
        .text_color(color)
        .line_height(px(size * 1.5));
    let base = if bold {
        base.font_weight(FontWeight::BOLD)
    } else {
        base
    };
    if links.is_empty() {
        return base.child(st).into_any_element();
    }
    rc.n += 1;
    let ranges: Vec<Range<usize>> = links.iter().map(|l| l.0.clone()).collect();
    let hrefs: Vec<String> = links.into_iter().map(|l| l.1).collect();
    let me = rc.me.clone();
    base.child(
        InteractiveText::new(SharedString::from(format!("md-{}", rc.n)), st).on_click(
            ranges,
            move |i, _, cx| {
                let h = hrefs[i].clone();
                me.update(cx, |this, cx| this.follow(&h, cx));
            },
        ),
    )
    .into_any_element()
}

fn code_lines(text: &str, t: &Theme) -> AnyElement {
    let lines: Vec<AnyElement> = text
        .split('\n')
        .map(|l| {
            div()
                .whitespace_nowrap()
                .child(if l.is_empty() {
                    " ".to_string()
                } else {
                    l.to_string()
                })
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .p_3()
        .bg(t.term)
        .border_1()
        .border_color(t.line)
        .rounded(px(6.))
        .font(mono_font())
        .text_size(px(13.))
        .text_color(t.ink)
        .children(lines)
        .into_any_element()
}

fn block(b: &Block, rc: &mut Rcx) -> AnyElement {
    let t = rc.t;
    match b {
        Block::Heading(l, s) => {
            let size = match l {
                1 => 26.,
                2 => 21.,
                3 => 17.,
                4 => 15.,
                _ => BODY,
            };
            let color = if *l == 6 { t.muted } else { t.ink };
            let h = inline(s, rc, color, size, true);
            let w = div().mt_3().pb_1().child(h);
            if *l <= 2 {
                w.border_b_1().border_color(t.line).into_any_element()
            } else {
                w.into_any_element()
            }
        }
        Block::Para(s) => inline(s, rc, t.ink, BODY, false),
        Block::Code { text, .. } => code_lines(text, t),
        Block::Mermaid(src) => {
            let mut w = div().flex().flex_col().gap_2().child(code_lines(src, t));
            w = w.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child("The browser page draws this diagram.")
                    .children(rc.browser.clone().map(|u| {
                        rc.n += 1;
                        link_button(
                            SharedString::from(format!("mm-{}", rc.n)),
                            "Open in Browser",
                            t,
                        )
                        .text_color(t.accent)
                        .on_click(move |_, _, cx| cx.open_url(&u))
                    })),
            );
            w.into_any_element()
        }
        Block::Quote(bs) => {
            let kids: Vec<AnyElement> = bs.iter().map(|x| block(x, rc)).collect();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .pl_3()
                .border_l_2()
                .border_color(t.line)
                .text_color(t.muted)
                .children(kids)
                .into_any_element()
        }
        Block::List { start, items } => {
            let mut rows: Vec<AnyElement> = Vec::new();
            for (i, it) in items.iter().enumerate() {
                let marker = match (it.task, start) {
                    (Some(true), _) => "\u{2611}".to_string(),
                    (Some(false), _) => "\u{2610}".to_string(),
                    (None, Some(s)) => format!("{}.", s + i as u64),
                    (None, None) => "\u{2022}".to_string(),
                };
                let kids: Vec<AnyElement> = it.blocks.iter().map(|x| block(x, rc)).collect();
                rows.push(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .min_w(px(20.))
                                .text_size(px(BODY))
                                .text_color(t.muted)
                                .child(marker),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .flex_1()
                                .min_w_0()
                                .children(kids),
                        )
                        .into_any_element(),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pl_2()
                .children(rows)
                .into_any_element()
        }
        Block::Table { head, rows } => {
            let mut trs: Vec<AnyElement> = Vec::new();
            let row = |cells: &[Vec<Span>], header: bool, rc: &mut Rcx| {
                let tds: Vec<AnyElement> = cells
                    .iter()
                    .map(|c| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .border_1()
                            .border_color(rc.t.line)
                            .child(inline(c, rc, rc.t.ink, 13., header))
                            .into_any_element()
                    })
                    .collect();
                let r = div().flex().children(tds);
                (if header { r.bg(rc.t.panel) } else { r }).into_any_element()
            };
            if !head.is_empty() {
                trs.push(row(head, true, rc));
            }
            for r in rows {
                trs.push(row(r, false, rc));
            }
            div().flex().flex_col().children(trs).into_any_element()
        }
        Block::Rule => div()
            .h(px(1.))
            .w_full()
            .bg(t.line)
            .my_2()
            .into_any_element(),
    }
}

impl gpui::Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let q = self.filter.read(cx).text();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        // The list.
        let mut rows: Vec<AnyElement> = Vec::new();
        let note = |s: String| {
            div()
                .p_2()
                .text_size(px(12.))
                .text_color(t.muted)
                .child(s)
                .into_any_element()
        };
        match (&self.list, &self.list_error) {
            (_, Some(e)) if self.list.is_none() => {
                rows.push(note(format!("Cannot read the files ({e}).")))
            }
            (None, _) => rows.push(note("Reading the folder\u{2026}".into())),
            (Some(l), _) if l.error.is_some() => rows.push(note(format!(
                "Cannot read the folder ({}).",
                l.error.clone().unwrap_or_default()
            ))),
            (Some(l), _) => {
                let shown = filter_docs(&l.files, &q);
                if l.files.is_empty() {
                    rows.push(note("No Markdown or HTML files in this folder.".into()));
                } else if shown.is_empty() {
                    rows.push(note("No file matches the filter.".into()));
                }
                for (i, f) in shown.iter().enumerate() {
                    let (dir, name) = match f.path.rfind('/') {
                        Some(p) => (&f.path[..=p], &f.path[p + 1..]),
                        None => ("", f.path.as_str()),
                    };
                    let on = self.current.as_deref() == Some(f.path.as_str());
                    let path = f.path.clone();
                    let mut r = div()
                        .id(SharedString::from(format!("vrow-{i}")))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .child(
                            div()
                                .flex_none()
                                .px_1()
                                .rounded(px(3.))
                                .bg(t.line)
                                .text_size(px(10.))
                                .text_color(t.muted)
                                .child(if is_markdown(&f.path) { "MD" } else { "HTML" }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(name.to_string())
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(t.muted)
                                        .child(dir.to_string()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(t.muted)
                                .child(age(f.mtime, now)),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.show(Some(path.clone()), cx)),
                        );
                    if on {
                        r = r.bg(t.line);
                    }
                    rows.push(r.into_any_element());
                }
                if l.truncated {
                    rows.push(note(
                        "The list shows the first 1000 files. Use the filter.".into(),
                    ));
                }
            }
        }
        let side = div()
            .w(px(280.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(t.panel)
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().font_weight(FontWeight::BOLD).child("Files"))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("vreload")
                            .px_2()
                            .cursor_pointer()
                            .child("\u{27F3}")
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(6.))
                    .child(self.filter.clone()),
            )
            .child(
                div()
                    .id("vlist")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            );

        // The bar above the file.
        let title = match (&self.current, &self.worker) {
            (Some(c), _) => c.clone(),
            (None, Some(w)) => format!("{} \u{b7} {}", w.name, w.cwd),
            _ => String::new(),
        };
        let seg = |id: &'static str, label: &'static str, on: bool, src: bool| {
            let mut b = div()
                .id(id)
                .px_2()
                .py_1()
                .cursor_pointer()
                .text_size(px(12.))
                .child(label);
            if on {
                b = b.bg(t.line);
            }
            b.on_click(cx.listener(move |this, _, _, cx| {
                this.source = src;
                cx.notify();
            }))
        };
        let has = self.current.is_some();
        let tab_url = self.browser_url(self.source);
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font(mono_font())
                    .text_size(px(12.))
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(6.))
                    .child(seg("vrendered", "Rendered", !self.source, false))
                    .child(seg("vsource", "Source", self.source, true)),
            )
            .child({
                let b = link_button("vtab".into(), "Open in New Tab", t);
                match (has, tab_url) {
                    (true, Some(u)) => b.on_click(move |_, _, cx| cx.open_url(&u)),
                    _ => b.opacity(0.4),
                }
            })
            .child(
                link_button("vclose".into(), "Close  Esc", t)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );

        // The body.
        let browser = self.browser_url(false);
        let mut rc = Rcx {
            t,
            me: cx.entity(),
            n: 0,
            browser: browser.clone(),
        };
        let body: AnyElement = match (&self.content, has) {
            (_, false) => div()
                .p_4()
                .text_color(t.muted)
                .child("Choose a file on the left.")
                .into_any_element(),
            (Content::Loading, _) | (Content::Empty, _) => div()
                .p_4()
                .text_color(t.muted)
                .child("Reading the file\u{2026}")
                .into_any_element(),
            (Content::Failed(e), _) => div()
                .p_4()
                .text_color(t.warn)
                .child(format!("Cannot read the file ({e})."))
                .into_any_element(),
            (Content::Text { raw, .. }, _) if self.source => code_lines(raw, t),
            (Content::Text { blocks, .. }, _) => {
                let md = self.current.as_deref().map(is_markdown).unwrap_or(false);
                if md {
                    let kids: Vec<AnyElement> = blocks.iter().map(|b| block(b, &mut rc)).collect();
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .max_w(px(900.))
                        .children(kids)
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(
                            div()
                                .text_color(t.muted)
                                .child("The browser shows an HTML file in a sandbox."),
                        )
                        .children(browser.map(|u| {
                            link_button("vopen".into(), "Open in Browser", t)
                                .text_color(t.accent)
                                .on_click(move |_, _, cx| cx.open_url(&u))
                        }))
                        .into_any_element()
                }
            }
        };
        let main = div().flex_1().min_w_0().flex().flex_col().child(bar).child(
            div()
                .id("vbody")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .child(body),
        );

        div()
            .key_context("FilesView")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .bg(t.bg)
            .text_color(t.ink)
            .child(side)
            .child(main)
    }
}
