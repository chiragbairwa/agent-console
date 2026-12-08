//! The Hosts screens: the cards in the side panel, the host manager and the
//! host editor. The same labels, texts and rules as `web/hosts.ts`.
//!
//! The pure rules (form to JSON, rows, colours, check marks) are plain
//! functions. The GPUI view `HostsDialog` only draws them and sends requests.

use std::collections::{HashMap, HashSet};

use ac_client::Command;
use async_channel::Sender;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Hsla, MouseButton, SharedString, Window, div,
    prelude::*, px,
};
use serde_json::{Map, Value, json};

use crate::input::TextInput;
use crate::theme::{self, Theme};

// ---------------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------------

/// The colours that the editor offers (`SWATCHES` in web/hosts.ts).
pub const SWATCHES: [&str; 4] = ["#9b51e0", "#3b6ef5", "#0f8f8a", "#d08a00"];
/// The colours for a host with no colour of its own (`HOST_COLORS` in web/app.ts).
pub const HOST_COLORS: [&str; 6] = [
    "#e0802b", "#2b9fe0", "#2bb673", "#d6457a", "#8a6ee0", "#c2a21f",
];

/// Read `#rgb`, `#rrggbb` or `#rrggbbaa` as `0xRRGGBB`. The alpha part is dropped.
pub fn parse_hex(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = |i: usize, n: usize| u32::from_str_radix(&h[i..i + n], 16).ok();
    match h.len() {
        3 => {
            let (r, g, b) = (v(0, 1)?, v(1, 1)?, v(2, 1)?);
            Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
        }
        6 | 8 => Some(v(0, 6)?),
        _ => None,
    }
}

/// A few CSS colour names. The web UI passes any name to the browser.
fn named_color(s: &str) -> Option<u32> {
    Some(match s.to_ascii_lowercase().as_str() {
        "red" => 0xff0000,
        "green" => 0x008000,
        "blue" => 0x0000ff,
        "orange" => 0xffa500,
        "purple" => 0x800080,
        "teal" => 0x008080,
        "gray" | "grey" => 0x808080,
        "yellow" => 0xffff00,
        "pink" => 0xffc0cb,
        "cyan" => 0x00ffff,
        "black" => 0x000000,
        "white" => 0xffffff,
        _ => return None,
    })
}

/// The test `SAFE_COLOR` of web/app.ts: `#` and 3 to 8 hex digits, or 3 to 20 letters.
pub fn is_safe_color(s: &str) -> bool {
    if let Some(h) = s.strip_prefix('#') {
        return (3..=8).contains(&h.len()) && h.chars().all(|c| c.is_ascii_hexdigit());
    }
    (3..=20).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphabetic())
}

/// The colour of a host (`hostColor` in web/app.ts) as `0xRRGGBB`.
/// A safe colour of the host wins. Else the palette entry that the id selects.
pub fn host_color(id: &str, color: Option<&str>) -> u32 {
    if let Some(c) = color.filter(|c| is_safe_color(c))
        && let Some(v) = parse_hex(c).or_else(|| named_color(c))
    {
        return v;
    }
    let sum: u32 = id.encode_utf16().map(u32::from).sum();
    parse_hex(HOST_COLORS[(sum as usize) % HOST_COLORS.len()]).unwrap_or(0xe0802b)
}

fn rgb(v: u32) -> Hsla {
    gpui::rgb(v).into()
}

/// The text of an open host card before a check ran (`noChecksText`).
pub fn no_checks_text(state: &str) -> &'static str {
    match state {
        "up" => "Connected. Use Run Doctor to check the host.",
        "connecting" => "Connecting…",
        _ => "Not connected. Use Connect or Run Doctor.",
    }
}

/// The colour class of a link state (`STATE_CLASS` in web/hosts.ts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateKind {
    /// `s-done`
    Up,
    /// `s-running`
    Connecting,
    /// `s-needs-you`
    Error,
    /// `s-stopped`
    Down,
}

pub fn state_kind(state: &str) -> StateKind {
    match state {
        "up" => StateKind::Up,
        "connecting" => StateKind::Connecting,
        "error" => StateKind::Error,
        _ => StateKind::Down,
    }
}

fn state_color(t: &Theme, state: &str) -> Hsla {
    match state_kind(state) {
        StateKind::Up => t.ok,
        StateKind::Connecting => t.run,
        StateKind::Error => t.warn,
        StateKind::Down => t.idle,
    }
}

/// True when the link is up or on its way up. The button then says Disconnect.
pub fn link_is_on(state: &str) -> bool {
    state == "up" || state == "connecting"
}

/// One line of the doctor result (`Check` in src/hostcheck.ts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub ok: bool,
    pub warn: bool,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    Ok,
    Warn,
    Bad,
}

/// A warning has `ok` true, so test `warn` first (`checkClass`).
pub fn check_kind(c: &Check) -> CheckKind {
    if c.warn {
        CheckKind::Warn
    } else if c.ok {
        CheckKind::Ok
    } else {
        CheckKind::Bad
    }
}

/// The mark before the text of a check (`checkMark`).
pub fn check_mark(c: &Check) -> &'static str {
    if c.warn {
        "!"
    } else if c.ok {
        "✓"
    } else {
        "✗"
    }
}

/// The answer of `GET /api/hosts/<id>/check`. A bad answer gives `None`.
pub fn parse_checks(v: &Value) -> Option<Vec<Check>> {
    let a = v.as_array()?;
    Some(
        a.iter()
            .map(|c| Check {
                id: c["id"].as_str().unwrap_or("").to_string(),
                ok: c["ok"].as_bool().unwrap_or(false),
                warn: c["warn"].as_bool().unwrap_or(false),
                text: c["text"].as_str().unwrap_or("").to_string(),
            })
            .collect(),
    )
}

/// The line that replaces a doctor result when the request fails.
pub fn check_failed() -> Vec<Check> {
    vec![Check {
        id: "check".into(),
        ok: false,
        warn: false,
        text: "The check failed to run.".into(),
    }]
}

/// A host with its state (`HostInfo` in web/hosts.ts).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostInfo {
    pub id: String,
    pub name: String,
    pub ssh: String,
    pub group: String,
    pub labels: Vec<String>,
    pub color: Option<String>,
    pub state: String,
    pub latency_ms: Option<u64>,
    pub last_error: Option<String>,
    pub workers: usize,
    /// The saved profile, with no state fields.
    pub profile: Map<String, Value>,
}

impl HostInfo {
    /// The colour of this host as `0xRRGGBB`.
    pub fn color_rgb(&self) -> u32 {
        host_color(&self.id, self.color.as_deref())
    }
}

fn text_of(m: &Map<String, Value>, k: &str) -> String {
    match m.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Read the answer of `GET /api/hosts`: `{ hosts: [...] }`.
pub fn parse_hosts(v: &Value) -> Vec<HostInfo> {
    let Some(list) = v.get("hosts").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(Value::as_object)
        .map(|m| {
            let mut profile = m.clone();
            for k in ["state", "latencyMs", "lastError", "workers"] {
                profile.remove(k);
            }
            HostInfo {
                id: text_of(m, "id"),
                name: text_of(m, "name"),
                ssh: text_of(m, "ssh"),
                group: text_of(m, "group"),
                labels: m
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
                color: m.get("color").and_then(Value::as_str).map(String::from),
                state: m
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("down")
                    .to_string(),
                latency_ms: m.get("latencyMs").and_then(Value::as_u64),
                last_error: m.get("lastError").and_then(Value::as_str).map(String::from),
                workers: m.get("workers").and_then(Value::as_u64).unwrap_or(0) as usize,
                profile,
            }
        })
        .collect()
}

/// One row of the host manager (`HostRow`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRow {
    pub id: String,
    pub name: String,
    pub group: String,
    pub labels: Vec<String>,
    pub server: String,
    pub state: String,
    pub workers: usize,
}

/// The rows of the manager. The search is case-insensitive over name, group,
/// labels and server. Hosts with no group are last, then by group, then by name.
pub fn host_rows(hosts: &[HostInfo], query: &str) -> Vec<HostRow> {
    let q = query.trim().to_lowercase();
    let mut rows: Vec<HostRow> = hosts
        .iter()
        .map(|h| HostRow {
            id: h.id.clone(),
            name: h.name.clone(),
            group: h.group.clone(),
            labels: h.labels.clone(),
            server: h.ssh.clone(),
            state: h.state.clone(),
            workers: h.workers,
        })
        .filter(|r| {
            q.is_empty()
                || [&r.name, &r.group, &r.server]
                    .into_iter()
                    .chain(r.labels.iter())
                    .any(|s| s.to_lowercase().contains(&q))
        })
        .collect();
    rows.sort_by_key(|r| {
        (
            r.group.is_empty(),
            r.group.to_lowercase(),
            r.name.to_lowercase(),
        )
    });
    rows
}

/// The text under the manager table when there is no row.
pub fn empty_text(total: usize) -> &'static str {
    if total > 0 {
        "No host matches the search."
    } else {
        "No hosts yet. Add one, or import your ~/.ssh/config."
    }
}

/// `slugify` of src/slug.ts. A name with no letters gives "worker".
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    if out.is_empty() { "worker".into() } else { out }
}

/// `encodeURIComponent` for a host id in a path.
pub fn encode_component(s: &str) -> String {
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

/// The fields of the editor (`profileFromForm` input).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostForm {
    /// The id of the host that is edited. Empty for a new host.
    pub id: String,
    pub name: String,
    pub group: String,
    pub color: String,
    /// Comma separated.
    pub labels: String,
    pub ssh: String,
    pub port: String,
    pub identity_file: String,
    pub jump: String,
    /// One folder per line. A comma also splits.
    pub roots: String,
    pub tunnel_port: String,
    pub notes: String,
    pub auto_connect: bool,
    pub reconnect: bool,
    pub warn_sleep: bool,
}

fn split_list(s: &str, seps: &[char]) -> Vec<String> {
    s.split(|c| seps.contains(&c))
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

fn number(s: &str) -> Option<Value> {
    let f: f64 = s.parse().ok().filter(|f: &f64| f.is_finite())?;
    Some(if f.fract() == 0. && f.abs() < 1e15 {
        json!(f as i64)
    } else {
        json!(f)
    })
}

/// Turn the form into a host (`profileFromForm`). It never has a password or a key.
pub fn profile_from_form(f: &HostForm) -> Value {
    let mut o = Map::new();
    for (k, v) in [
        ("name", &f.name),
        ("group", &f.group),
        ("color", &f.color),
        ("ssh", &f.ssh),
        ("identityFile", &f.identity_file),
        ("jump", &f.jump),
        ("notes", &f.notes),
    ] {
        if !v.trim().is_empty() {
            o.insert(k.into(), json!(v.trim()));
        }
    }
    let id = if f.id.trim().is_empty() {
        slugify(f.name.trim())
    } else {
        f.id.trim().to_string()
    };
    o.insert("id".into(), json!(id));
    let labels = split_list(&f.labels, &[',']);
    if !labels.is_empty() {
        o.insert("labels".into(), json!(labels));
    }
    let roots = split_list(&f.roots, &['\n', ',']);
    if !roots.is_empty() {
        o.insert("roots".into(), json!(roots));
    }
    for (k, v) in [("port", &f.port), ("tunnelPort", &f.tunnel_port)] {
        if let Some(n) = number(v.trim()).filter(|_| !v.trim().is_empty()) {
            o.insert(k.into(), n);
        }
    }
    o.insert("autoConnect".into(), json!(f.auto_connect));
    o.insert("reconnect".into(), json!(f.reconnect));
    o.insert("warnSleep".into(), json!(f.warn_sleep));
    Value::Object(o)
}

impl HostForm {
    /// The form of a new host with no seed: the first colour, Reconnect on.
    pub fn blank() -> Self {
        Self {
            color: SWATCHES[0].into(),
            reconnect: true,
            ..Self::default()
        }
    }

    /// The form of a saved host (`edit` true) or of an import seed (`edit` false).
    /// A colour that is not a swatch stays as it is.
    pub fn from_profile(p: &Map<String, Value>, edit: bool) -> Self {
        let flag = |k: &str, def: bool| p.get(k).and_then(Value::as_bool).unwrap_or(def);
        let labels = p
            .get("labels")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let roots = p
            .get("roots")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        Self {
            id: if edit {
                text_of(p, "id")
            } else {
                String::new()
            },
            name: text_of(p, "name"),
            group: text_of(p, "group"),
            color: text_of(p, "color"),
            labels,
            ssh: text_of(p, "ssh"),
            port: text_of(p, "port"),
            identity_file: text_of(p, "identityFile"),
            jump: text_of(p, "jump"),
            roots,
            tunnel_port: text_of(p, "tunnelPort"),
            notes: text_of(p, "notes"),
            auto_connect: flag("autoConnect", false),
            reconnect: flag("reconnect", true),
            warn_sleep: flag("warnSleep", false),
        }
    }
}

/// The body of `POST /api/hosts`. An edit replaces the host by id and keeps the
/// order. A new host goes last. The error is the text of the editor.
pub fn hosts_payload(existing: Option<&str>, all: &[HostInfo], p: &Value) -> Result<Value, String> {
    let pid = p["id"].as_str().unwrap_or("");
    if existing.is_none() && all.iter().any(|x| x.id == pid) {
        return Err(format!("A host with the id \"{pid}\" exists already."));
    }
    let plain = |x: &HostInfo| Value::Object(x.profile.clone());
    let mut out: Vec<Value> = all
        .iter()
        .map(|x| {
            if existing == Some(x.id.as_str()) {
                p.clone()
            } else {
                plain(x)
            }
        })
        .collect();
    if existing.is_none() {
        out.push(p.clone());
    }
    Ok(json!({ "hosts": out }))
}

/// The entries of `~/.ssh/config` that are not a host yet.
pub fn fresh_imports(found: &Value, hosts: &[HostInfo]) -> Vec<Value> {
    let Some(a) = found.as_array() else {
        return Vec::new();
    };
    a.iter()
        .filter(|f| {
            let ssh = f["ssh"].as_str().unwrap_or("");
            if ssh.is_empty() {
                return false;
            }
            let name = f["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(ssh);
            let slug = slugify(name);
            !hosts.iter().any(|h| h.ssh == ssh || h.id == slug)
        })
        .cloned()
        .collect()
}

/// The two lines of an import row: the title and the server with the port.
pub fn import_lines(f: &Value) -> (String, String) {
    let ssh = f["ssh"].as_str().unwrap_or("");
    let title = f["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(ssh);
    let meta = match &f["port"] {
        Value::Number(n) => format!("{ssh}:{n}"),
        Value::String(s) if !s.is_empty() => format!("{ssh}:{s}"),
        _ => ssh.to_string(),
    };
    (title.to_string(), meta)
}

/// The text of an error answer for the editor.
pub fn save_error(e: &str) -> String {
    if e.trim().is_empty() {
        "The host could not be saved.".into()
    } else {
        e.to_string()
    }
}

// ---------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------

/// What the dialog tells the main window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostsEvent {
    /// A shell box opened. The value is the id of the worker.
    OpenShell(String),
    /// A line for the activity feed (an error of Open Shell).
    Feed(String),
    /// The host list changed. Redraw the Host switch and the host badges.
    Reloaded,
    /// The manager or the editor closed.
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    None,
    Manager,
    Profile,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Basic,
    Advanced,
    Behaviour,
    Notes,
}

enum Checks {
    Loading,
    Done(Vec<Check>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveMode {
    Save,
    SaveConnect,
    Test,
}

struct Profile {
    existing: Option<String>,
    tab: Tab,
    color: String,
    name: Entity<TextInput>,
    group: Entity<TextInput>,
    labels: Entity<TextInput>,
    ssh: Entity<TextInput>,
    port: Entity<TextInput>,
    identity: Entity<TextInput>,
    jump: Entity<TextInput>,
    tunnel: Entity<TextInput>,
    notes: Entity<TextInput>,
    roots: Vec<Entity<TextInput>>,
    auto_connect: bool,
    reconnect: bool,
    warn_sleep: bool,
    err: String,
    checks: Option<Checks>,
    busy: bool,
}

/// The host manager, the editor and the state of the host cards.
/// Make one with `cx.new(|cx| HostsDialog::new(tx, cx))`.
pub struct HostsDialog {
    tx: Sender<Command>,
    theme: Theme,
    hosts: Vec<HostInfo>,
    open: HashSet<String>,
    checks: HashMap<String, Checks>,
    screen: Screen,
    query: Entity<TextInput>,
    imports: Option<Vec<Value>>,
    profile: Option<Profile>,
    shell_busy: bool,
}

impl EventEmitter<HostsEvent> for HostsDialog {}

type Then = Box<dyn FnOnce(&mut HostsDialog, &mut Context<HostsDialog>)>;

fn input(cx: &mut Context<HostsDialog>, ph: &str, text: &str) -> Entity<TextInput> {
    let e = cx.new(|cx| {
        let mut i = TextInput::new(ph.to_string(), cx);
        i.set_text(text.to_string(), cx);
        i
    });
    cx.observe(&e, |_, _, cx| cx.notify()).detach();
    e
}

impl HostsDialog {
    pub fn new(tx: Sender<Command>, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new("Search name, group, label or server", cx));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        Self {
            tx,
            theme: theme::dark(),
            hosts: Vec::new(),
            open: HashSet::new(),
            checks: HashMap::new(),
            screen: Screen::None,
            query,
            imports: None,
            profile: None,
            shell_busy: false,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// The hosts from the last load.
    pub fn hosts(&self) -> &[HostInfo] {
        &self.hosts
    }

    /// The colour of a host as `0xRRGGBB`. `None` for "local" or an unknown id.
    pub fn color_of(&self, id: &str) -> Option<u32> {
        self.hosts
            .iter()
            .find(|h| h.id == id)
            .map(HostInfo::color_rgb)
    }

    /// True while the manager or the editor shows.
    pub fn is_open(&self) -> bool {
        self.screen != Screen::None
    }

    /// Send a request and run `then` with the answer.
    fn request(
        &self,
        cx: &mut Context<Self>,
        path: String,
        body: Option<Value>,
        then: impl FnOnce(&mut Self, Result<Value, String>, &mut Context<Self>) + 'static,
    ) {
        let (reply, rx) = async_channel::bounded(1);
        let _ = self.tx.try_send(Command::Request { path, body, reply });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("the request failed".to_string()));
            let _ = this.update(cx, |t, cx| then(t, r, cx));
        })
        .detach();
    }

    /// Load the host list (`loadHosts`). Call it also for each `host` event.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_then(cx, Box::new(|_, _| {}));
    }

    fn reload_then(&mut self, cx: &mut Context<Self>, then: Then) {
        self.request(cx, "/api/hosts".into(), None, move |t, r, cx| {
            if let Ok(v) = r {
                t.hosts = parse_hosts(&v);
                cx.emit(HostsEvent::Reloaded);
                cx.notify();
            }
            then(t, cx);
        });
    }

    // ----- screens -----

    /// Open the host manager (the Hosts button).
    pub fn open_manager(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Manager;
        self.profile = None;
        self.imports = None;
        self.query.update(cx, |q, cx| q.clear(cx));
        cx.notify();
    }

    /// Close the manager or the editor.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.screen != Screen::None {
            self.screen = Screen::None;
            self.profile = None;
            cx.emit(HostsEvent::Closed);
            cx.notify();
        }
    }

    /// Open the editor: a new host, or the host with this id.
    pub fn open_editor(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        let host = id
            .and_then(|i| self.hosts.iter().find(|h| h.id == i))
            .cloned();
        self.open_profile(host.as_ref(), None, cx);
    }

    fn open_profile(
        &mut self,
        existing: Option<&HostInfo>,
        seed: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let form = match (existing, seed) {
            (Some(h), _) => HostForm::from_profile(&h.profile, true),
            (None, Some(Value::Object(m))) => HostForm::from_profile(m, false),
            _ => HostForm::blank(),
        };
        // A colour that is not a swatch stays only for a saved host or a seed.
        let color =
            if SWATCHES.contains(&form.color.as_str()) || existing.is_some() || seed.is_some() {
                form.color.clone()
            } else {
                SWATCHES[0].to_string()
            };
        let mut roots: Vec<Entity<TextInput>> = form
            .roots
            .split('\n')
            .filter(|r| !r.is_empty())
            .map(|r| input(cx, "", r))
            .collect();
        if roots.is_empty() {
            roots.push(input(cx, "", ""));
        }
        self.profile = Some(Profile {
            existing: existing.map(|h| h.id.clone()),
            tab: Tab::Basic,
            color,
            name: input(cx, "Mac mini", &form.name),
            group: input(cx, "Lab", &form.group),
            labels: input(cx, "mac, worker", &form.labels),
            ssh: input(cx, "mini or me@10.0.0.5", &form.ssh),
            port: input(cx, "22", &form.port),
            identity: input(cx, "~/.ssh/id_ed25519", &form.identity_file),
            jump: input(cx, "", &form.jump),
            tunnel: input(cx, "same as the console port", &form.tunnel_port),
            notes: input(cx, "", &form.notes),
            roots,
            auto_connect: form.auto_connect,
            reconnect: form.reconnect,
            warn_sleep: form.warn_sleep,
            err: String::new(),
            checks: None,
            busy: false,
        });
        self.screen = Screen::Profile;
        cx.notify();
    }

    /// Read the editor fields into a form.
    fn read_form(&self, cx: &App) -> Option<HostForm> {
        let p = self.profile.as_ref()?;
        let t = |e: &Entity<TextInput>| e.read(cx).text();
        let roots: Vec<String> = p
            .roots
            .iter()
            .map(&t)
            .filter(|r| !r.trim().is_empty())
            .collect();
        Some(HostForm {
            id: p.existing.clone().unwrap_or_default(),
            name: t(&p.name),
            group: t(&p.group),
            color: p.color.clone(),
            labels: t(&p.labels),
            ssh: t(&p.ssh),
            port: t(&p.port),
            identity_file: t(&p.identity),
            jump: t(&p.jump),
            roots: roots.join("\n"),
            tunnel_port: t(&p.tunnel),
            notes: t(&p.notes),
            auto_connect: p.auto_connect,
            reconnect: p.reconnect,
            warn_sleep: p.warn_sleep,
        })
    }

    // ----- actions -----

    /// Run the doctor on a host (`runCheck`).
    pub fn run_check(&mut self, id: &str, cx: &mut Context<Self>) {
        self.checks.insert(id.to_string(), Checks::Loading);
        cx.notify();
        let key = id.to_string();
        self.request(
            cx,
            format!("/api/hosts/{}/check", encode_component(id)),
            None,
            move |t, r, cx| {
                let list = r
                    .ok()
                    .and_then(|v| parse_checks(&v))
                    .unwrap_or_else(check_failed);
                t.checks.insert(key, Checks::Done(list));
                cx.notify();
            },
        );
    }

    /// Open a plain shell box on a connected host (`openShell`).
    pub fn open_shell(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.shell_busy {
            return;
        }
        self.shell_busy = true;
        cx.notify();
        self.request(
            cx,
            format!("/api/hosts/{}/shell", encode_component(id)),
            Some(json!({})),
            |t, r, cx| {
                t.shell_busy = false;
                match r {
                    Ok(v) => {
                        if let Some(w) = v["id"].as_str() {
                            cx.emit(HostsEvent::OpenShell(w.to_string()));
                        }
                    }
                    Err(e) => {
                        let why = if e.trim().is_empty() {
                            "the request failed".to_string()
                        } else {
                            e
                        };
                        cx.emit(HostsEvent::Feed(format!("Could not open a shell: {why}")));
                    }
                }
                cx.notify();
            },
        );
    }

    /// Connect a host that is down. Disconnect a host that is up (`toggleLink`).
    pub fn toggle_link(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(h) = self.hosts.iter().find(|h| h.id == id) else {
            return;
        };
        let act = if link_is_on(&h.state) {
            "disconnect"
        } else {
            "connect"
        };
        let path = format!("/api/hosts/{}/{act}", encode_component(id));
        self.request(cx, path, Some(json!({})), |t, _, cx| t.reload(cx));
    }

    fn toggle_card(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.open.remove(id) {
            self.open.insert(id.to_string());
            let up = self.hosts.iter().any(|h| h.id == id && h.state == "up");
            if up && !self.checks.contains_key(id) {
                self.run_check(id, cx);
            }
        }
        cx.notify();
    }

    fn run_import(&mut self, cx: &mut Context<Self>) {
        self.request(cx, "/api/hosts/import".into(), None, |t, r, cx| {
            let found = r.unwrap_or(Value::Array(Vec::new()));
            t.imports = Some(fresh_imports(&found, &t.hosts));
            cx.notify();
        });
    }

    /// Save the editor. The three buttons differ in what they do after the save.
    fn save(&mut self, mode: SaveMode, cx: &mut Context<Self>) {
        let Some(form) = self.read_form(cx) else {
            return;
        };
        let Some(p) = self.profile.as_mut() else {
            return;
        };
        if p.busy {
            return;
        }
        let existing = p.existing.clone();
        let prof = profile_from_form(&form);
        let body = match hosts_payload(existing.as_deref(), &self.hosts, &prof) {
            Ok(b) => b,
            Err(e) => {
                p.err = e;
                cx.notify();
                return;
            }
        };
        p.busy = true;
        cx.notify();
        let id = prof["id"].as_str().unwrap_or("").to_string();
        self.request(
            cx,
            "/api/hosts".into(),
            Some(body),
            move |t, r, cx| match r {
                Err(e) => t.profile_done(Some(save_error(&e)), cx),
                Ok(_) => {
                    t.profile_done(Some(String::new()), cx);
                    if let Some(p) = t.profile.as_mut() {
                        p.busy = true;
                    }
                    t.reload_then(
                        cx,
                        Box::new(move |t, cx| {
                            if mode == SaveMode::Save {
                                t.close(cx);
                                return;
                            }
                            let url = format!("/api/hosts/{}", encode_component(&id));
                            let id2 = id.clone();
                            t.request(
                                cx,
                                format!("{url}/connect"),
                                Some(json!({})),
                                move |t, _, cx| {
                                    t.reload_then(
                                        cx,
                                        Box::new(move |t, cx| {
                                            if mode == SaveMode::SaveConnect {
                                                t.close(cx);
                                                return;
                                            }
                                            if let Some(p) = t.profile.as_mut() {
                                                p.checks = Some(Checks::Loading);
                                            }
                                            cx.notify();
                                            t.request(
                                                cx,
                                                format!(
                                                    "/api/hosts/{}/check",
                                                    encode_component(&id2)
                                                ),
                                                None,
                                                |t, r, cx| {
                                                    if let Some(p) = t.profile.as_mut() {
                                                        p.checks = Some(
                                                            match r
                                                                .ok()
                                                                .and_then(|v| parse_checks(&v))
                                                            {
                                                                Some(l) => Checks::Done(l),
                                                                None => {
                                                                    Checks::Done(check_failed())
                                                                }
                                                            },
                                                        );
                                                        p.busy = false;
                                                    }
                                                    cx.notify();
                                                },
                                            );
                                        }),
                                    );
                                },
                            );
                        }),
                    );
                }
            },
        );
    }

    /// Set the error text of the editor and free the buttons.
    fn profile_done(&mut self, err: Option<String>, cx: &mut Context<Self>) {
        if let Some(p) = self.profile.as_mut() {
            if let Some(e) = err {
                p.err = e;
            }
            p.busy = false;
        }
        cx.notify();
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// A plain button (`.tb`).
fn tb(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let accent = t.accent;
    let id: SharedString = id.into();
    div()
        .id(id)
        .px(px(10.))
        .py(px(4.))
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(13.))
        .hover(move |s| s.border_color(accent))
        .child(label.into())
}

/// The main button (`.send`).
fn primary(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    div()
        .id(id)
        .px(px(14.))
        .py(px(5.))
        .bg(t.accent)
        .text_color(gpui::white())
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(13.))
        .child(label.into())
}

fn dot(color: Hsla) -> gpui::Div {
    div().flex_none().size(px(9.)).rounded_full().bg(color)
}

fn check_color(t: &Theme, c: &Check) -> Hsla {
    match check_kind(c) {
        CheckKind::Ok => t.ok,
        CheckKind::Warn => t.run,
        CheckKind::Bad => t.warn,
    }
}

fn check_lines(t: &Theme, cs: &Checks) -> Vec<AnyElement> {
    match cs {
        Checks::Loading => vec![
            div()
                .text_size(px(12.))
                .text_color(t.muted)
                .child("Checking…")
                .into_any_element(),
        ],
        Checks::Done(list) => list
            .iter()
            .map(|c| {
                div()
                    .text_size(px(12.))
                    .text_color(check_color(t, c))
                    .child(format!("{} {}", check_mark(c), c.text))
                    .into_any_element()
            })
            .collect(),
    }
}

/// The section "Hosts" of the side panel: the title with + Add Host, then one
/// card for each host. Put it in `render_aside`. Observe the entity so the
/// window redraws when a card changes.
pub fn host_cards(dlg: &Entity<HostsDialog>, cx: &App) -> AnyElement {
    let this = dlg.read(cx);
    let t = &this.theme;
    let add = {
        let d = dlg.clone();
        tb(t, "hosts-add", "+ Add Host")
            .py(px(1.))
            .px(px(8.))
            .text_size(px(11.))
            .on_click(move |_, _, cx| d.update(cx, |h, cx| h.open_editor(None, cx)))
    };
    let mut sec = div().flex().flex_col().gap_1().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_size(px(13.))
                    .child("Hosts"),
            )
            .child(add),
    );
    for h in &this.hosts {
        let is_open = this.open.contains(&h.id);
        let on = link_is_on(&h.state);
        let colour = rgb(h.color_rgb());
        // Rebuild the card body with the optional rows.
        let mut body = div().flex().flex_col().gap_1();
        if let (Some(e), "error") = (&h.last_error, h.state.as_str()) {
            body = body.child(div().text_size(px(12.)).text_color(t.warn).child(e.clone()));
        }
        if is_open {
            let lines = this
                .checks
                .get(&h.id)
                .map(|c| check_lines(t, c))
                .unwrap_or_else(|| {
                    vec![
                        div()
                            .text_size(px(12.))
                            .text_color(t.muted)
                            .child(no_checks_text(&h.state))
                            .into_any_element(),
                    ]
                });
            let mut acts = div().flex().flex_wrap().gap(px(6.));
            if h.state == "up" {
                let (d, id) = (dlg.clone(), h.id.clone());
                acts = acts.child(
                    tb(t, format!("hsh-{}", h.id), "Open Shell")
                        .when(this.shell_busy, |b| b.opacity(0.5))
                        .on_click(move |_, _, cx| d.update(cx, |t, cx| t.open_shell(&id, cx))),
                );
            }
            {
                let (d, id) = (dlg.clone(), h.id.clone());
                acts = acts.child(
                    tb(t, format!("hdr-{}", h.id), "Run Doctor")
                        .on_click(move |_, _, cx| d.update(cx, |t, cx| t.run_check(&id, cx))),
                );
            }
            {
                let (d, id) = (dlg.clone(), h.id.clone());
                acts = acts.child(
                    tb(
                        t,
                        format!("hln-{}", h.id),
                        if on { "Disconnect" } else { "Connect" },
                    )
                    .on_click(move |_, _, cx| d.update(cx, |t, cx| t.toggle_link(&id, cx))),
                );
            }
            {
                let (d, id) = (dlg.clone(), h.id.clone());
                acts = acts.child(
                    tb(t, format!("hed-{}", h.id), "Edit").on_click(move |_, _, cx| {
                        d.update(cx, |t, cx| t.open_editor(Some(&id), cx))
                    }),
                );
            }
            body = body
                .child(div().flex().flex_col().mt(px(2.)).children(lines))
                .child(acts);
        }
        // The card: a coloured strip on the left, then the head and the body.
        let card = div()
            .flex()
            .mb(px(6.))
            .border_1()
            .border_color(t.line)
            .rounded(px(8.))
            .overflow_hidden()
            .bg(t.panel)
            // The card has a radius of 8 and a 1 px border: the strip rounds its left corners to 7.
            .child(div().flex_none().w(px(3.)).bg(colour).rounded_l(px(7.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px(px(8.))
                    .py(px(6.))
                    .child(card_head(dlg, t, h))
                    .child(body),
            );
        sec = sec.child(card);
    }
    sec.into_any_element()
}

/// The head of a card: the dot, the name with the server, the worker count.
fn card_head(dlg: &Entity<HostsDialog>, t: &Theme, h: &HostInfo) -> gpui::Stateful<gpui::Div> {
    let (d, id) = (dlg.clone(), h.id.clone());
    div()
        .id(SharedString::from(format!("hhead-{}", h.id)))
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .child(dot(state_color(t, &h.state)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_size(px(13.))
                        .child(h.name.clone()),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(h.ssh.clone()),
                ),
        )
        .child(
            div()
                .px(px(7.))
                .border_1()
                .border_color(t.line)
                .rounded_full()
                .text_size(px(11.))
                .text_color(t.muted)
                .child(h.workers.to_string()),
        )
        .on_click(move |_, _, cx| d.update(cx, |t, cx| t.toggle_card(&id, cx)))
}

impl HostsDialog {
    fn frame(&self, content: gpui::Div) -> AnyElement {
        let t = &self.theme;
        div()
            .absolute()
            .top(px(60.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("hosts-dialog")
                    .occlude()
                    .w(px(760.))
                    .max_h(px(560.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px(px(16.))
                    .py(px(14.))
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(12.))
                    .text_color(t.ink)
                    .child(content),
            )
            .into_any_element()
    }

    fn cell(w: Option<f32>) -> gpui::Div {
        let c = div()
            .px(px(6.))
            .py(px(6.))
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(13.));
        match w {
            Some(w) => c.w(px(w)).flex_none(),
            None => c.flex_1(),
        }
    }

    fn render_manager(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let q = self.query.read(cx).text();
        let rows = host_rows(&self.hosts, &q);
        let me = cx.entity();
        let bar = div()
            .flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .border_1()
                    .border_color(t.line)
                    .bg(t.bg)
                    .rounded(px(6.))
                    .child(self.query.clone()),
            )
            .child({
                let d = me.clone();
                tb(t, "hm-import", "Import ~/.ssh/config")
                    .on_click(move |_, _, cx| d.update(cx, |h, cx| h.run_import(cx)))
            })
            .child({
                let d = me.clone();
                tb(t, "hm-new", "+ Add Host")
                    .on_click(move |_, _, cx| d.update(cx, |h, cx| h.open_editor(None, cx)))
            });
        let mut c = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_size(px(16.))
                    .child("Hosts"),
            )
            .child(bar);
        if let Some(list) = &self.imports {
            c = c.child(self.render_imports(list, &me));
        }
        // The table.
        if rows.is_empty() {
            c = c.child(
                div()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(empty_text(self.hosts.len())),
            );
        } else {
            let head = div()
                .flex()
                .border_b_1()
                .border_color(t.line)
                .text_color(t.muted)
                .child(Self::cell(Some(110.)).child("Name"))
                .child(Self::cell(Some(70.)).child("Group"))
                .child(Self::cell(Some(110.)).child("Labels"))
                .child(Self::cell(None).child("Server"))
                .child(Self::cell(Some(78.)).child("Status"))
                .child(Self::cell(Some(70.)).child("Workers"))
                .child(Self::cell(Some(130.)));
            let mut tbl = div().flex().flex_col().child(head);
            for r in rows {
                let hover = t.accent.opacity(0.08);
                let labels = div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .children(r.labels.iter().map(|l| {
                        div()
                            .px(px(6.))
                            .border_1()
                            .border_color(t.line)
                            .rounded_full()
                            .text_size(px(11.))
                            .child(l.clone())
                    }));
                let status = div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(dot(state_color(t, &r.state)))
                    .child(r.state.clone());
                let mut acts = div().flex().flex_wrap().gap(px(4.));
                if r.state == "up" {
                    let (d, id) = (me.clone(), r.id.clone());
                    acts = acts.child(
                        tb(t, format!("hm-sh-{}", r.id), "Open Shell")
                            .px(px(6.))
                            .on_click(move |_, _, cx| d.update(cx, |h, cx| h.open_shell(&id, cx))),
                    );
                }
                {
                    let (d, id) = (me.clone(), r.id.clone());
                    acts = acts.child(
                        tb(t, format!("hm-ed-{}", r.id), "Edit")
                            .px(px(6.))
                            .on_click(move |_, _, cx| {
                                d.update(cx, |h, cx| h.open_editor(Some(&id), cx))
                            }),
                    );
                }
                let (d, id) = (me.clone(), r.id.clone());
                let row = div()
                    .id(SharedString::from(format!("hm-row-{}", r.id)))
                    .flex()
                    .border_t_1()
                    .border_color(t.line)
                    .hover(move |s| s.bg(hover))
                    // Double-click connects a host that is not up.
                    .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                        if e.click_count >= 2 {
                            d.update(cx, |h, cx| {
                                let down =
                                    h.hosts.iter().any(|x| x.id == id && !link_is_on(&x.state));
                                if down {
                                    h.toggle_link(&id, cx);
                                }
                            });
                        }
                    })
                    .child(
                        Self::cell(Some(110.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(r.name.clone()),
                    )
                    .child(Self::cell(Some(70.)).child(r.group.clone()))
                    .child(Self::cell(Some(110.)).child(labels))
                    .child(Self::cell(None).child(r.server.clone()))
                    .child(Self::cell(Some(78.)).child(status))
                    .child(Self::cell(Some(70.)).child(r.workers.to_string()))
                    .child(Self::cell(Some(130.)).child(acts));
                tbl = tbl.child(row);
            }
            c = c.child(tbl);
        }
        let d = me.clone();
        c = c.child(div().flex().justify_end().mt(px(4.)).child(
            tb(t, "hm-close", "Close").on_click(move |_, _, cx| d.update(cx, |h, cx| h.close(cx))),
        ));
        self.frame(c)
    }

    fn render_imports(&self, list: &[Value], me: &Entity<HostsDialog>) -> AnyElement {
        let t = &self.theme;
        if list.is_empty() {
            return div()
                .text_size(px(12.))
                .text_color(t.muted)
                .child("No new entries in ~/.ssh/config.")
                .into_any_element();
        }
        let mut c = div().flex().flex_col().child(
            div()
                .text_size(px(12.))
                .text_color(t.muted)
                .mb(px(6.))
                .child("Pick an entry to review it as a new host. Nothing is saved until you press Save."),
        );
        for (i, f) in list.iter().enumerate() {
            let (title, meta) = import_lines(f);
            let (d, seed) = (me.clone(), f.clone());
            c = c.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .py(px(8.))
                    .border_t_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_size(px(13.))
                                    .child(title),
                            )
                            .child(div().text_size(px(12.)).text_color(t.muted).child(meta)),
                    )
                    .child(
                        tb(t, format!("hm-pick-{i}"), "Add…").on_click(move |_, _, cx| {
                            let s = seed.clone();
                            d.update(cx, |h, cx| h.open_profile(None, Some(&s), cx));
                        }),
                    ),
            );
        }
        c.into_any_element()
    }

    fn field(&self, label: &str, e: &Entity<TextInput>) -> gpui::Div {
        let t = &self.theme;
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .border_1()
                    .border_color(t.line)
                    .bg(t.bg)
                    .rounded(px(6.))
                    .child(e.clone()),
            )
    }

    fn check_box(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        me: &Entity<HostsDialog>,
        set: fn(&mut Profile, bool),
    ) -> gpui::Stateful<gpui::Div> {
        let t = &self.theme;
        let d = me.clone();
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_size(px(13.))
            .child(
                div()
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(if on { t.accent } else { t.line })
                    .bg(if on { t.accent } else { t.bg })
                    .rounded(px(3.))
                    .text_size(px(10.))
                    .text_color(gpui::white())
                    .child(if on { "✓" } else { "" }),
            )
            .child(label)
            .on_click(move |_, _, cx| {
                d.update(cx, |h, cx| {
                    if let Some(p) = h.profile.as_mut() {
                        set(p, !on);
                    }
                    cx.notify();
                });
            })
    }

    fn render_profile(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity();
        let t = &self.theme;
        let Some(p) = self.profile.as_ref() else {
            return div().into_any_element();
        };
        let tabs = [
            (Tab::Basic, "Basic"),
            (Tab::Advanced, "Advanced"),
            (Tab::Behaviour, "Behaviour"),
            (Tab::Notes, "Notes"),
        ];
        let seg = div()
            .flex()
            .border_1()
            .border_color(t.line)
            .rounded(px(7.))
            .overflow_hidden()
            .my(px(4.))
            .children(tabs.into_iter().enumerate().map(|(i, (tab, label))| {
                let on = p.tab == tab;
                let d = me.clone();
                crate::frame::segment(div(), i, 4, 6.)
                    .id(label)
                    .px(px(12.))
                    .py(px(4.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .bg(if on { t.accent } else { t.panel })
                    .text_color(if on { gpui::white() } else { t.muted })
                    .child(label)
                    .on_click(move |_, _, cx| {
                        d.update(cx, |h, cx| {
                            if let Some(p) = h.profile.as_mut() {
                                p.tab = tab;
                            }
                            cx.notify();
                        });
                    })
            }));
        let mut pane = div().flex().flex_col().gap_2();
        match p.tab {
            Tab::Basic => {
                let sw = div().flex().gap_2().children(SWATCHES.iter().map(|c| {
                    let on = p.color == *c;
                    let d = me.clone();
                    let col = c.to_string();
                    let v = rgb(parse_hex(c).unwrap_or(0));
                    div()
                        .id(SharedString::from(format!("sw-{c}")))
                        .size(px(24.))
                        .rounded_full()
                        .border_2()
                        .border_color(if on { t.ink } else { gpui::transparent_black() })
                        .p(px(2.))
                        .cursor_pointer()
                        .child(div().size_full().rounded_full().bg(v))
                        .on_click(move |_, _, cx| {
                            let col = col.clone();
                            d.update(cx, |h, cx| {
                                if let Some(p) = h.profile.as_mut() {
                                    p.color = col;
                                }
                                cx.notify();
                            });
                        })
                }));
                pane = pane
                    .child(self.field("Name", &p.name))
                    .child(self.field("Group", &p.group))
                    .child(self.field("Labels (comma separated)", &p.labels))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(12.)).text_color(t.muted).child("Colour"))
                            .child(sw),
                    )
                    .child(self.field("Server (SSH alias or user@host)", &p.ssh));
            }
            Tab::Advanced => {
                let mut roots = div().flex().flex_col().gap(px(2.)).child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.muted)
                        .child("Repo folders (one per line)"),
                );
                for r in &p.roots {
                    roots = roots.child(
                        div()
                            .border_1()
                            .border_color(t.line)
                            .bg(t.bg)
                            .rounded(px(6.))
                            .child(r.clone()),
                    );
                }
                let d = me.clone();
                roots = roots.child(div().flex().child(
                    tb(t, "hp-addroot", "+ Add Folder").on_click(move |_, _, cx| {
                        d.update(cx, |h, cx| {
                            let e = input(cx, "", "");
                            if let Some(p) = h.profile.as_mut() {
                                p.roots.push(e);
                            }
                            cx.notify();
                        });
                    }),
                ));
                pane = pane
                    .child(self.field("Port", &p.port))
                    .child(self.field("Identity file (path, no password)", &p.identity))
                    .child(self.field("Jump host (ProxyJump)", &p.jump))
                    .child(roots)
                    .child(self.field("Tunnel port", &p.tunnel));
            }
            Tab::Behaviour => {
                pane = pane
                    .child(self.check_box(
                        "ck-auto",
                        "Connect when the console starts",
                        p.auto_connect,
                        &me,
                        |p, v| p.auto_connect = v,
                    ))
                    .child(self.check_box(
                        "ck-rec",
                        "Reconnect after a lost link",
                        p.reconnect,
                        &me,
                        |p, v| p.reconnect = v,
                    ))
                    .child(self.check_box(
                        "ck-sleep",
                        "Warn when the host may sleep",
                        p.warn_sleep,
                        &me,
                        |p, v| p.warn_sleep = v,
                    ));
            }
            Tab::Notes => {
                pane = pane.child(self.field("Notes", &p.notes));
            }
        }
        let mut c = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_size(px(16.))
                    .child(if p.existing.is_some() {
                        "Edit Host"
                    } else {
                        "Add Host"
                    }),
            )
            .child(div().flex().child(seg))
            .child(pane);
        if !p.err.is_empty() {
            c = c.child(
                div()
                    .mt(px(8.))
                    .text_size(px(12.))
                    .text_color(t.warn)
                    .child(p.err.clone()),
            );
        }
        if let Some(cs) = &p.checks {
            c = c.child(
                div()
                    .mt(px(8.))
                    .flex()
                    .flex_col()
                    .children(check_lines(t, cs)),
            );
        }
        let busy = p.busy;
        let btn =
            |b: gpui::Stateful<gpui::Div>, mode: Option<SaveMode>, me: &Entity<HostsDialog>| {
                let d = me.clone();
                b.when(busy, |b| b.opacity(0.5)).on_click(move |_, _, cx| {
                    d.update(cx, |h, cx| match mode {
                        Some(m) => h.save(m, cx),
                        None => h.close(cx),
                    })
                })
            };
        c = c.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .mt(px(12.))
                .child(btn(tb(t, "hp-cancel", "Cancel"), None, &me).opacity(1.))
                .child(btn(
                    tb(t, "hp-test", "Test Connection"),
                    Some(SaveMode::Test),
                    &me,
                ))
                .child(btn(tb(t, "hp-save", "Save"), Some(SaveMode::Save), &me))
                .child(btn(
                    primary(t, "hp-saveconnect", "Save and Connect"),
                    Some(SaveMode::SaveConnect),
                    &me,
                )),
        );
        self.frame(c)
    }
}

impl Render for HostsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.screen {
            Screen::None => div().into_any_element(),
            Screen::Manager => self.render_manager(cx),
            Screen::Profile => self.render_profile(cx),
        }
    }
}
