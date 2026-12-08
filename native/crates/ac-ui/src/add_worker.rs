//! The Add Worker form and the folder chooser. The same fields, texts and API
//! calls as the "add worker" part of `web/app.ts`.
//!
//! The first part of this file is pure logic (request bodies, defaults, labels).
//! The second part is the GPUI views `AddWorker` and `FolderChooser`.

use std::collections::HashMap;

use ac_client::Command;
use ac_client::model::HostState;
use async_channel::Sender;
use gpui::{
    Context, Entity, EventEmitter, Focusable, Hsla, IntoElement, Render, SharedString, Window, div,
    prelude::*, px,
};
use serde_json::{Map, Value, json};

use crate::input::{InputEvent, TextInput};
use crate::theme::{self, Theme};

// ---------- pure logic ----------

/// The placeholder of the From branch field when no branch list is known.
pub const BASE_PLACEHOLDER: &str = "From branch (default: current)";
/// The text of the Name field placeholder when no folder is picked.
pub const NAME_PLACEHOLDER: &str = "Name (optional)";
/// The error text when no repository and no folder is chosen.
pub const PICK_REPO_ERROR: &str = "Pick a repository, or use Browse Folders to choose any folder.";

/// One option field of an agent (`options` of `/api/agents`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptField {
    pub key: String,
    pub label: String,
    /// True for a select field. False for a text field.
    pub select: bool,
    pub choices: Vec<String>,
    pub default: Option<String>,
}

/// One agent of `/api/agents`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub color: String,
    pub options: Vec<OptField>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Read the answer of `/api/agents`.
pub fn parse_agents(v: &Value) -> Vec<Agent> {
    let Some(list) = v.as_array() else {
        return vec![];
    };
    list.iter()
        .map(|a| Agent {
            id: s(a, "id"),
            label: s(a, "label"),
            icon: s(a, "icon"),
            color: s(a, "color"),
            options: a
                .get("options")
                .and_then(Value::as_array)
                .map(|o| {
                    o.iter()
                        .map(|f| OptField {
                            key: s(f, "key"),
                            label: s(f, "label"),
                            select: f.get("kind").and_then(Value::as_str) == Some("select"),
                            choices: f
                                .get("choices")
                                .and_then(Value::as_array)
                                .map(|c| {
                                    c.iter()
                                        .filter_map(|x| x.as_str().map(String::from))
                                        .collect()
                                })
                                .unwrap_or_default(),
                            default: f.get("default").and_then(Value::as_str).map(String::from),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

/// The rows of a select option field as (value, label). Without a default the
/// first row is "Config default" with an empty value.
pub fn select_items(o: &OptField) -> Vec<(String, String)> {
    let mut v = vec![];
    if o.default.is_none() {
        v.push((String::new(), "Config default".to_string()));
    }
    v.extend(o.choices.iter().map(|c| (c.clone(), c.clone())));
    v
}

/// The row that a select option field shows first.
pub fn initial_choice(o: &OptField) -> usize {
    select_items(o)
        .iter()
        .position(|(v, _)| Some(v) == o.default.as_ref())
        .unwrap_or(0)
}

/// The text a text option field has first.
pub fn initial_text(o: &OptField) -> String {
    o.default.clone().unwrap_or_default()
}

/// The placeholder of a text option field.
pub fn opt_placeholder(o: &OptField) -> String {
    format!("{} (optional)", o.label)
}

/// The `options` object of the request: the fields with a value that is not empty.
pub fn collect_options(fields: &[OptField], values: &[String]) -> Value {
    let mut m = Map::new();
    for (f, v) in fields.iter().zip(values) {
        if !v.trim().is_empty() {
            m.insert(f.key.clone(), json!(v.trim()));
        }
    }
    Value::Object(m)
}

/// The text of the Start button.
pub fn start_label(a: Option<&Agent>) -> String {
    match a {
        Some(a) => format!("Start {} Worker", a.label),
        None => "Start Worker".to_string(),
    }
}

/// The last part of a path (both `/` and `\` split it).
pub fn base_name(p: &str) -> String {
    p.split(['/', '\\'])
        .rfind(|x| !x.is_empty())
        .unwrap_or(p)
        .to_string()
}

/// The placeholder of the Name field.
pub fn name_placeholder(picked: &str) -> String {
    if picked.is_empty() {
        NAME_PLACEHOLDER.to_string()
    } else {
        format!("Name (default: {})", base_name(picked))
    }
}

/// The From branch field shows only when a branch name is typed.
pub fn show_base(branch: &str) -> bool {
    !branch.trim().is_empty()
}

/// Like `encodeURIComponent`.
pub fn enc(s: &str) -> String {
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

/// The query part that names the host. Empty for this computer.
pub fn host_query(host: &str) -> String {
    if host == "local" {
        String::new()
    } else {
        format!("host={}", enc(host))
    }
}

pub fn repos_path(host: &str) -> String {
    format!("/api/repos?{}", host_query(host))
}

pub fn branches_path(repo: &str, host: &str) -> String {
    let q = host_query(host);
    format!(
        "/api/branches?path={}{}",
        enc(repo),
        if q.is_empty() { q } else { format!("&{q}") }
    )
}

pub fn dirs_path(path: Option<&str>, hidden: bool, host: &str) -> String {
    let mut q = vec![];
    if let Some(p) = path {
        q.push(format!("path={}", enc(p)));
    }
    if hidden {
        q.push("hidden=1".to_string());
    }
    if host != "local" {
        q.push(host_query(host));
    }
    format!("/api/dirs?{}", q.join("&"))
}

/// A repository of `/api/repos`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub name: String,
    pub path: String,
}

/// Read the answer of `/api/repos`: the repositories and the template names.
pub fn parse_repos(v: &Value) -> (Vec<Repo>, Vec<String>) {
    let repos = v
        .get("repos")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|r| Repo {
                    name: s(r, "name"),
                    path: s(r, "path"),
                })
                .collect()
        })
        .unwrap_or_default();
    let tpls = v
        .get("templates")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    (repos, tpls)
}

/// The answer of `/api/branches`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchInfo {
    pub current: Option<String>,
    pub local: Vec<String>,
    pub remote: Vec<String>,
    pub error: Option<String>,
}

pub fn parse_branches(v: &Value) -> BranchInfo {
    let list = |k: &str| -> Vec<String> {
        v.get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    BranchInfo {
        current: v.get("current").and_then(Value::as_str).map(String::from),
        local: list("local"),
        remote: list("remote"),
        error: v.get("error").and_then(Value::as_str).map(String::from),
    }
}

/// The placeholder of the From branch field.
pub fn base_placeholder(b: Option<&BranchInfo>) -> String {
    match b {
        Some(b) if b.error.is_some() => "Not a Git repository: no worktree".to_string(),
        Some(BranchInfo {
            current: Some(c), ..
        }) => format!("From branch (default: {c})"),
        _ => BASE_PLACEHOLDER.to_string(),
    }
}

/// The suggestions of the From branch field as (name, kind). The kind is
/// "current", "local" or "remote". Local branches come first.
pub fn base_choices(b: &BranchInfo) -> Vec<(String, &'static str)> {
    let mut v: Vec<(String, &'static str)> = b
        .local
        .iter()
        .map(|x| {
            (
                x.clone(),
                if Some(x) == b.current.as_ref() {
                    "current"
                } else {
                    "local"
                },
            )
        })
        .collect();
    v.extend(b.remote.iter().map(|x| (x.clone(), "remote")));
    v
}

/// The suggestions that match the typed text (not case sensitive). At most `max`.
/// Nothing shows when the text is already the name of one suggestion.
pub fn filter_choices(
    all: &[(String, &'static str)],
    typed: &str,
    max: usize,
) -> Vec<(String, &'static str)> {
    let t = typed.trim().to_lowercase();
    if all.iter().any(|(n, _)| n.to_lowercase() == t) && !t.is_empty() {
        return vec![];
    }
    all.iter()
        .filter(|(n, _)| n.to_lowercase().contains(&t))
        .take(max)
        .cloned()
        .collect()
}

/// What the form holds when the user presses Start Worker.
#[derive(Clone, Debug, Default)]
pub struct FormData {
    /// The folder from Browse Folders. It wins over the repository select.
    pub picked: String,
    pub repo_path: String,
    pub repo_label: String,
    pub name: String,
    pub branch: String,
    pub base: String,
    pub template: String,
    pub host: String,
    pub agent: String,
    pub options: Value,
}

/// The body of `POST /api/workers`, or the error text to show.
pub fn build_body(f: &FormData) -> Result<Value, String> {
    let repo = if f.picked.is_empty() {
        f.repo_path.clone()
    } else {
        f.picked.clone()
    };
    if repo.is_empty() {
        return Err(PICK_REPO_ERROR.to_string());
    }
    let name = if !f.name.trim().is_empty() {
        f.name.trim().to_string()
    } else if !f.picked.is_empty() {
        base_name(&f.picked)
    } else {
        f.repo_label.clone()
    };
    let mut m = Map::new();
    m.insert("name".into(), json!(name));
    m.insert("repo".into(), json!(repo));
    let branch = f.branch.trim();
    if !branch.is_empty() {
        let mut w = Map::new();
        w.insert("branch".into(), json!(branch));
        if !f.base.trim().is_empty() {
            w.insert("base".into(), json!(f.base.trim()));
        }
        m.insert("worktree".into(), Value::Object(w));
    }
    if !f.template.is_empty() {
        m.insert("template".into(), json!(f.template));
    }
    if f.host != "local" && !f.host.is_empty() {
        m.insert("host".into(), json!(f.host));
    }
    if !f.agent.is_empty() {
        m.insert("agent".into(), json!(f.agent));
    }
    m.insert(
        "options".into(),
        if f.options.is_object() {
            f.options.clone()
        } else {
            json!({})
        },
    );
    Ok(Value::Object(m))
}

/// A host button of the Host switch.
#[derive(Clone, Debug, PartialEq)]
pub struct HostBtn {
    pub id: String,
    pub name: String,
    pub state: String,
    pub color: Option<u32>,
}

const HOST_COLORS: [u32; 6] = [0xe0802b, 0x2b9fe0, 0x2bb673, 0xd6457a, 0x8a6ee0, 0xc2a21f];

/// Read a `#rgb` or `#rrggbb` colour. Other texts give `None`.
pub fn parse_color(c: &str) -> Option<u32> {
    let h = c.strip_prefix('#')?;
    if !h.chars().all(|x| x.is_ascii_hexdigit()) {
        return None;
    }
    match h.len() {
        6 => u32::from_str_radix(h, 16).ok(),
        3 => {
            let v = u32::from_str_radix(h, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 15, (v >> 4) & 15, v & 15);
            Some((r * 17) << 16 | (g * 17) << 8 | (b * 17))
        }
        _ => None,
    }
}

/// The colour of a host: its own colour, else one of six by the id.
pub fn host_color(h: &HostBtn) -> u32 {
    h.color.unwrap_or_else(|| {
        let n: u32 = h.id.chars().map(|c| c as u32).sum();
        HOST_COLORS[n as usize % HOST_COLORS.len()]
    })
}

/// Read the answer of `/api/hosts`.
pub fn parse_hosts(v: &Value) -> Vec<HostBtn> {
    v.get("hosts")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|h| HostBtn {
                    id: s(h, "id"),
                    name: s(h, "name"),
                    state: s(h, "state"),
                    color: h.get("color").and_then(Value::as_str).and_then(parse_color),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The tooltip of a host button.
pub fn host_title(h: &HostBtn) -> String {
    if h.state == "up" {
        h.name.clone()
    } else {
        format!("{} is {}", h.name, h.state)
    }
}

/// A folder row of the chooser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirRow {
    pub name: String,
    pub path: String,
    pub git: bool,
}

/// The answer of `/api/dirs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    pub dirs: Vec<DirRow>,
    pub places: Vec<(String, String)>,
    pub error: Option<String>,
}

pub fn parse_dirs(v: &Value) -> DirListing {
    DirListing {
        path: s(v, "path"),
        parent: v.get("parent").and_then(Value::as_str).map(String::from),
        dirs: v
            .get("dirs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|d| DirRow {
                        name: s(d, "name"),
                        path: s(d, "path"),
                        git: d.get("git").and_then(Value::as_bool).unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        places: v
            .get("places")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|p| (s(p, "name"), s(p, "path"))).collect())
            .unwrap_or_default(),
        error: v.get("error").and_then(Value::as_str).map(String::from),
    }
}

/// Sort folders by name, not case sensitive. The sort is stable.
pub fn sort_dirs(d: &mut [DirRow]) {
    d.sort_by_key(|x| x.name.to_lowercase());
}

/// The text of a folder row.
pub fn dir_label(d: &DirRow) -> String {
    if d.git {
        format!("📁 {} ⎇ git", d.name)
    } else {
        format!("📁 {}", d.name)
    }
}

/// The text of the path line. An empty path shows the computer name.
pub fn crumb_text(path: &str, host: &str, host_name: Option<&str>) -> String {
    if !path.is_empty() {
        path.to_string()
    } else if host == "local" {
        "This computer".to_string()
    } else {
        host_name.unwrap_or(host).to_string()
    }
}

/// The text of the empty folder list or the error.
pub fn list_note(d: &DirListing) -> Option<String> {
    if let Some(e) = &d.error {
        Some(format!("Cannot open this folder ({e})."))
    } else if d.dirs.is_empty() {
        Some("No sub-folders.".to_string())
    } else {
        None
    }
}

// ---------- views ----------

fn hue(c: u32) -> Hsla {
    gpui::rgb(c).into()
}

/// Send a request to the client thread and call `then` with the answer.
fn request<T: 'static>(
    tx: &Sender<Command>,
    path: String,
    body: Option<Value>,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, Result<Value, String>, &mut Context<T>) + 'static,
) {
    let (rtx, rrx) = async_channel::bounded(1);
    if tx
        .try_send(Command::Request {
            path,
            body,
            reply: rtx,
        })
        .is_err()
    {
        return;
    }
    cx.spawn(async move |this, cx| {
        if let Ok(r) = rrx.recv().await {
            let _ = this.update(cx, |t, cx| then(t, r, cx));
        }
    })
    .detach();
}

fn bordered(t: &Theme, input: &Entity<TextInput>) -> gpui::Div {
    div()
        .border_1()
        .border_color(t.line)
        .bg(t.bg)
        .rounded(px(6.))
        .child(input.clone())
}

fn tb(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .child(label.into())
}

/// The events of `AddWorker`.
pub enum AddWorkerEvent {
    /// A worker started. The text is its id (empty when the server gave none).
    Started(String),
    /// The text to show in the activity feed.
    Error(String),
}

impl EventEmitter<AddWorkerEvent> for AddWorker {}

/// The events of `FolderChooser`.
pub enum ChooserEvent {
    Picked(String),
    Cancelled,
}

impl EventEmitter<ChooserEvent> for FolderChooser {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sel {
    Repo,
    Tpl,
    Opt(usize),
}

pub struct AddWorker {
    tx: Sender<Command>,
    theme: Theme,
    hosts: Vec<HostBtn>,
    host: String,
    agents: Vec<Agent>,
    agent: String,
    opt_inputs: Vec<Option<Entity<TextInput>>>,
    opt_sel: Vec<usize>,
    repos: Vec<Repo>,
    repo_sel: usize,
    templates: Vec<String>,
    tpl_sel: usize,
    open: Option<Sel>,
    picked: String,
    name: Entity<TextInput>,
    branch: Entity<TextInput>,
    base: Entity<TextInput>,
    branches: Option<BranchInfo>,
    chooser: Option<Entity<FolderChooser>>,
    busy: bool,
}

impl AddWorker {
    pub fn new(tx: Sender<Command>, cx: &mut Context<Self>) -> Self {
        let name = Self::input(NAME_PLACEHOLDER, cx);
        let branch = Self::input("New worktree branch (optional)", cx);
        let base = Self::input(BASE_PLACEHOLDER, cx);
        cx.observe(&branch, |_, _, cx| cx.notify()).detach();
        let mut me = Self {
            tx,
            theme: theme::dark(),
            hosts: vec![],
            host: "local".into(),
            agents: vec![],
            agent: String::new(),
            opt_inputs: vec![],
            opt_sel: vec![],
            repos: vec![],
            repo_sel: 0,
            templates: vec![],
            tpl_sel: 0,
            open: None,
            picked: String::new(),
            name,
            branch,
            base,
            branches: None,
            chooser: None,
            busy: false,
        };
        me.load_agents(cx);
        me.load_hosts(cx);
        me.load_repos(cx);
        me
    }

    /// A text input of the form. Enter starts the worker.
    fn input(placeholder: &str, cx: &mut Context<Self>) -> Entity<TextInput> {
        let i = cx.new(|cx| TextInput::new(placeholder.to_string(), cx));
        cx.subscribe(&i, |this, _, _: &InputEvent, cx| this.start(cx))
            .detach();
        cx.observe(&i, |_, _, cx| cx.notify()).detach();
        i
    }

    /// The folder chooser to show over the canvas, when it is open. Put it in a
    /// parent that has `.relative()`. Observe the `AddWorker` to repaint that parent.
    pub fn dialog(&self) -> Option<Entity<FolderChooser>> {
        self.chooser.clone()
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        if let Some(chooser) = &self.chooser {
            chooser.update(cx, |c, cx| {
                c.theme = theme;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// The host of the new worker: "local" or a host id.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Call this when the console state changes. It updates the host states.
    /// An unknown host id loads the host list again.
    pub fn sync_hosts(&mut self, states: &HashMap<String, HostState>, cx: &mut Context<Self>) {
        let mut changed = false;
        let mut unknown = false;
        for (id, st) in states {
            match self.hosts.iter_mut().find(|h| &h.id == id) {
                Some(h) => {
                    if h.state != st.state {
                        h.state = st.state.clone();
                        changed = true;
                    }
                }
                None => unknown = true,
            }
        }
        if self.hosts.iter().any(|h| !states.contains_key(&h.id)) {
            unknown = true;
        }
        if unknown {
            self.load_hosts(cx);
        }
        if changed {
            self.check_host(cx);
            cx.notify();
        }
    }

    /// The chosen host must exist and be up. If not, go back to this computer.
    fn check_host(&mut self, cx: &mut Context<Self>) {
        if self.host == "local" {
            return;
        }
        let ok = self
            .hosts
            .iter()
            .any(|h| h.id == self.host && h.state == "up");
        if !ok {
            self.host = "local".into();
            self.set_picked(String::new(), cx);
            self.load_repos(cx);
        }
    }

    pub fn load_hosts(&mut self, cx: &mut Context<Self>) {
        let tx = self.tx.clone();
        request(
            &tx,
            "/api/hosts".into(),
            None,
            cx,
            |this: &mut Self, r, cx| {
                if let Ok(v) = r {
                    this.hosts = parse_hosts(&v);
                    this.check_host(cx);
                    cx.notify();
                }
            },
        );
    }

    fn load_agents(&mut self, cx: &mut Context<Self>) {
        let tx = self.tx.clone();
        request(
            &tx,
            "/api/agents".into(),
            None,
            cx,
            |this: &mut Self, r, cx| {
                if let Ok(v) = r {
                    this.agents = parse_agents(&v);
                    let first = this
                        .agents
                        .first()
                        .map(|a| a.id.clone())
                        .unwrap_or_default();
                    this.pick_agent(first, cx);
                }
            },
        );
    }

    fn load_repos(&mut self, cx: &mut Context<Self>) {
        let tx = self.tx.clone();
        let host = self.host.clone();
        request(
            &tx,
            repos_path(&host),
            None,
            cx,
            move |this: &mut Self, r, cx| {
                if this.host != host {
                    return;
                }
                match r {
                    Ok(v) => {
                        let (repos, tpls) = parse_repos(&v);
                        this.repos = repos;
                        this.templates = tpls;
                    }
                    Err(_) => {
                        this.repos.clear();
                        if host != "local" {
                            let n = this
                                .hosts
                                .iter()
                                .find(|h| h.id == host)
                                .map(|h| h.name.clone())
                                .unwrap_or(host.clone());
                            cx.emit(AddWorkerEvent::Error(format!(
                                "Cannot list repositories on {n}."
                            )));
                        }
                    }
                }
                this.repo_sel = 0;
                this.tpl_sel = 0;
                this.load_branches(cx);
                cx.notify();
            },
        );
    }

    /// Fill the From branch field with the branches of the chosen repository.
    fn load_branches(&mut self, cx: &mut Context<Self>) {
        self.branches = None;
        self.base = Self::input(BASE_PLACEHOLDER, cx);
        let repo = if !self.picked.is_empty() {
            self.picked.clone()
        } else if self.repo_sel > 0 {
            self.repos
                .get(self.repo_sel - 1)
                .map(|r| r.path.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        cx.notify();
        if repo.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let want = repo.clone();
        request(
            &tx,
            branches_path(&repo, &self.host),
            None,
            cx,
            move |this: &mut Self, r, cx| {
                let still = if this.picked.is_empty() {
                    this.repos
                        .get(this.repo_sel.wrapping_sub(1))
                        .map(|r| r.path.as_str())
                        == Some(want.as_str())
                } else {
                    this.picked == want
                };
                if let (Ok(v), true) = (r, still) {
                    let b = parse_branches(&v);
                    this.base = Self::input(&base_placeholder(Some(&b)), cx);
                    this.branches = Some(b);
                    cx.notify();
                }
            },
        );
    }

    fn pick_agent(&mut self, id: String, cx: &mut Context<Self>) {
        self.agent = id;
        let opts = self
            .agent_info()
            .map(|a| a.options.clone())
            .unwrap_or_default();
        self.opt_sel = opts
            .iter()
            .map(|o| if o.select { initial_choice(o) } else { 0 })
            .collect();
        self.opt_inputs = opts
            .iter()
            .map(|o| {
                (!o.select).then(|| {
                    let i = Self::input(&opt_placeholder(o), cx);
                    let text = initial_text(o);
                    i.update(cx, |i, cx| i.set_text(text, cx));
                    i
                })
            })
            .collect();
        self.open = None;
        cx.notify();
    }

    fn agent_info(&self) -> Option<&Agent> {
        self.agents.iter().find(|a| a.id == self.agent)
    }

    fn set_picked(&mut self, p: String, cx: &mut Context<Self>) {
        if !p.is_empty() {
            self.repo_sel = 0;
        }
        self.picked = p;
        self.load_branches(cx);
    }

    fn pick_host(&mut self, id: String, cx: &mut Context<Self>) {
        if id == self.host {
            return;
        }
        self.host = id;
        self.set_picked(String::new(), cx);
        self.load_repos(cx);
    }

    fn open_chooser(&mut self, cx: &mut Context<Self>) {
        let start = (!self.picked.is_empty()).then(|| self.picked.clone());
        let host = self.host.clone();
        let host_name = self
            .hosts
            .iter()
            .find(|h| h.id == host)
            .map(|h| h.name.clone());
        let tx = self.tx.clone();
        let c = cx.new(|cx| FolderChooser::new(tx, host, host_name, start, self.theme, cx));
        cx.subscribe(&c, |this, _, ev: &ChooserEvent, cx| {
            if let ChooserEvent::Picked(p) = ev {
                let had_name = !this.name.read(cx).text().is_empty();
                this.set_picked(p.clone(), cx);
                if !had_name {
                    this.name = Self::input(&name_placeholder(p), cx);
                }
            }
            this.chooser = None;
            cx.notify();
        })
        .detach();
        self.chooser = Some(c);
        cx.notify();
    }

    fn form_data(&self, cx: &Context<Self>) -> FormData {
        let repo = (self.repo_sel > 0)
            .then(|| self.repos.get(self.repo_sel - 1))
            .flatten();
        let opts = self
            .agent_info()
            .map(|a| a.options.clone())
            .unwrap_or_default();
        let values: Vec<String> = opts
            .iter()
            .enumerate()
            .map(
                |(i, o)| match self.opt_inputs.get(i).and_then(|x| x.as_ref()) {
                    Some(inp) => inp.read(cx).text(),
                    None => select_items(o)
                        .get(self.opt_sel[i])
                        .map(|x| x.0.clone())
                        .unwrap_or_default(),
                },
            )
            .collect();
        FormData {
            picked: self.picked.clone(),
            repo_path: repo.map(|r| r.path.clone()).unwrap_or_default(),
            repo_label: repo.map(|r| r.name.clone()).unwrap_or_default(),
            name: self.name.read(cx).text(),
            branch: self.branch.read(cx).text(),
            base: self.base.read(cx).text(),
            template: if self.tpl_sel > 0 {
                self.templates
                    .get(self.tpl_sel - 1)
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            },
            host: self.host.clone(),
            agent: self.agent.clone(),
            options: collect_options(&opts, &values),
        }
    }

    /// Validate the form and send `POST /api/workers`.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let body = match build_body(&self.form_data(cx)) {
            Ok(b) => b,
            Err(e) => {
                cx.emit(AddWorkerEvent::Error(e));
                return;
            }
        };
        self.busy = true;
        cx.notify();
        let tx = self.tx.clone();
        request(
            &tx,
            "/api/workers".into(),
            Some(body),
            cx,
            |this: &mut Self, r, cx| {
                this.busy = false;
                match r {
                    Ok(v) => {
                        let id = v
                            .get("id")
                            .or_else(|| v.pointer("/worker/id"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        this.reset(cx);
                        cx.emit(AddWorkerEvent::Started(id));
                    }
                    Err(e) => cx.emit(AddWorkerEvent::Error(format!("Error: {e}"))),
                }
                cx.notify();
            },
        );
    }

    /// Clear the form after a worker started.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.name = Self::input(NAME_PLACEHOLDER, cx);
        self.branch = Self::input("New worktree branch (optional)", cx);
        cx.observe(&self.branch.clone(), |_, _, cx| cx.notify())
            .detach();
        self.repo_sel = 0;
        self.tpl_sel = 0;
        let a = self.agent.clone();
        self.pick_agent(a, cx);
        self.set_picked(String::new(), cx);
    }

    fn select(
        &self,
        id: Sel,
        key: &'static str,
        label: String,
        items: Vec<String>,
        cur: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = &self.theme;
        let open = self.open == Some(id);
        let mut col = div().flex().flex_col().gap_1().child(
            div()
                .id(key)
                .flex()
                .justify_between()
                .px(px(8.))
                .py(px(5.))
                .border_1()
                .border_color(t.line)
                .bg(t.bg)
                .rounded(px(6.))
                .text_size(px(13.))
                .cursor_pointer()
                .child(div().overflow_hidden().child(label))
                .child(div().text_color(t.muted).child("▾"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open = if this.open == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                    cx.notify();
                })),
        );
        if open {
            let mut list = div()
                .id(SharedString::from(format!("{key}-list")))
                .max_h(px(180.))
                .overflow_y_scroll()
                .border_1()
                .border_color(t.line)
                .bg(t.panel)
                .rounded(px(6.));
            for (i, it) in items.into_iter().enumerate() {
                list = list.child(
                    div()
                        .id((key, i))
                        .px(px(8.))
                        .py(px(4.))
                        .text_size(px(13.))
                        .cursor_pointer()
                        .when(i == cur, |d| d.bg(t.accent.opacity(0.18)))
                        .hover(|d| d.bg(t.accent.opacity(0.10)))
                        .child(it)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match id {
                                Sel::Repo => {
                                    this.repo_sel = i;
                                    if i > 0 {
                                        this.set_picked(String::new(), cx);
                                    } else {
                                        this.load_branches(cx);
                                    }
                                }
                                Sel::Tpl => this.tpl_sel = i,
                                Sel::Opt(n) => this.opt_sel[n] = i,
                            }
                            this.open = None;
                            cx.notify();
                        })),
                );
            }
            col = col.child(list);
        }
        col
    }
}

impl Render for AddWorker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let (ink, muted, line, panel, accent) = (t.ink, t.muted, t.line, t.panel, t.accent);
        let mut form = div().flex().flex_col().gap(px(6.));

        // The Host switch. Hidden when there are no hosts.
        if !self.hosts.is_empty() {
            let mut sw = div()
                .flex()
                .border_1()
                .border_color(line)
                .rounded(px(7.))
                .overflow_hidden();
            let mut b = div()
                .id("host-local")
                .flex_1()
                .flex()
                .justify_center()
                .py(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .child("This computer")
                .on_click(cx.listener(|this, _, _, cx| this.pick_host("local".into(), cx)));
            b = if self.host == "local" {
                b.bg(accent).text_color(gpui::white())
            } else {
                b.bg(panel).text_color(muted)
            };
            let n = self.hosts.len() + 1;
            sw = sw.child(crate::frame::segment(b, 0, n, 6.));
            for (i, h) in self.hosts.iter().enumerate() {
                let up = h.state == "up";
                let on = self.host == h.id;
                let col = hue(host_color(h));
                let id = h.id.clone();
                let mut b = div()
                    .id(("host", i))
                    .flex_1()
                    .flex()
                    .justify_center()
                    .py(px(4.))
                    .text_size(px(12.))
                    .child(h.name.clone());
                b = if on {
                    b.bg(col).text_color(gpui::white())
                } else {
                    b.bg(panel).text_color(muted)
                };
                b = if up {
                    b.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.pick_host(id.clone(), cx)))
                } else {
                    b.opacity(0.45)
                };
                sw = sw.child(crate::frame::segment(b, i + 1, n, 6.));
            }
            form = form.child(sw);
        }

        // The Agent switch.
        let mut sw = div()
            .flex()
            .border_1()
            .border_color(line)
            .rounded(px(7.))
            .overflow_hidden();
        for (i, a) in self.agents.iter().enumerate() {
            let on = a.id == self.agent;
            let col = parse_color(&a.color).map(hue).unwrap_or(accent);
            let id = a.id.clone();
            let b = div()
                .id(("agent", i))
                .flex_1()
                .flex()
                .justify_center()
                .py(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .child(format!("{} {}", a.icon, a.label))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_agent(id.clone(), cx)));
            let b = crate::frame::segment(b, i, self.agents.len(), 6.);
            sw = sw.child(if on {
                b.bg(col).text_color(gpui::white())
            } else {
                b.bg(panel).text_color(muted)
            });
        }
        form = form.child(sw);

        // Repository select and Browse Folders.
        let repo_items: Vec<String> = std::iter::once("Repository…".to_string())
            .chain(self.repos.iter().map(|r| r.name.clone()))
            .collect();
        let repo_label = repo_items.get(self.repo_sel).cloned().unwrap_or_default();
        form =
            form.child(self.select(Sel::Repo, "repo", repo_label, repo_items, self.repo_sel, cx));
        form = form.child(
            tb(&self.theme, "browse", "Browse Folders…")
                .on_click(cx.listener(|this, _, _, cx| this.open_chooser(cx))),
        );

        // The picked folder line.
        if !self.picked.is_empty() {
            let p = self.picked.clone();
            form = form.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px(px(8.))
                    .py(px(3.))
                    .text_size(px(12.))
                    .bg(accent.opacity(0.10))
                    .border_1()
                    .border_color(accent.opacity(0.40))
                    .rounded(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child("📁")
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .child(base_name(&p)),
                                    )
                                    .child(div().text_color(muted).child(p)),
                            ),
                    )
                    .child(
                        div()
                            .id("unpick")
                            .px(px(6.))
                            .cursor_pointer()
                            .child("✕")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_picked(String::new(), cx)),
                            ),
                    ),
            );
        }

        form = form.child(bordered(&self.theme, &self.name));
        form = form.child(bordered(&self.theme, &self.branch));

        // The From branch field shows when a branch name is typed.
        if show_base(&self.branch.read(cx).text()) {
            form = form.child(bordered(&self.theme, &self.base));
            let focused = self.base.read(cx).focus_handle(cx).is_focused(window);
            if let (true, Some(b)) = (focused, &self.branches) {
                let typed = self.base.read(cx).text();
                let list = filter_choices(&base_choices(b), &typed, 8);
                if !list.is_empty() {
                    let mut col = div()
                        .border_1()
                        .border_color(line)
                        .bg(panel)
                        .rounded(px(6.));
                    for (i, (n, kind)) in list.into_iter().enumerate() {
                        let pick = n.clone();
                        col = col.child(
                            div()
                                .id(("base", i))
                                .flex()
                                .justify_between()
                                .px(px(8.))
                                .py(px(3.))
                                .text_size(px(12.))
                                .cursor_pointer()
                                .hover(|d| d.bg(accent.opacity(0.10)))
                                .child(n)
                                .child(div().text_color(muted).child(kind))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let p = pick.clone();
                                    this.base.update(cx, |i, cx| i.set_text(p, cx));
                                })),
                        );
                    }
                    form = form.child(col);
                }
            }
        }

        // The option fields of the agent.
        if let Some(a) = self.agent_info().filter(|a| !a.options.is_empty()) {
            let col = parse_color(&a.color).map(hue).unwrap_or(accent);
            let n = a.options.len();
            let fields: Vec<OptField> = a.options.clone();
            let mut grid = div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .p(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(col.opacity(0.45))
                .bg(col.opacity(0.07));
            for (i, o) in fields.iter().enumerate() {
                let full = i + 1 == n && n % 2 == 1;
                let body = if o.select {
                    let items: Vec<String> = select_items(o).into_iter().map(|x| x.1).collect();
                    let cur = self.opt_sel.get(i).copied().unwrap_or(0);
                    let label = items.get(cur).cloned().unwrap_or_default();
                    self.select(Sel::Opt(i), "opt", label, items, cur, cx)
                } else if let Some(Some(inp)) = self.opt_inputs.get(i) {
                    bordered(&self.theme, inp)
                } else {
                    div()
                };
                let cell = div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child(o.label.clone())
                    .child(div().text_color(ink).child(body));
                grid = grid.child(if full {
                    cell.w_full()
                } else {
                    cell.w(gpui::relative(0.485))
                });
            }
            form = form.child(grid);
        }

        // The Template select.
        let tpl_items: Vec<String> = std::iter::once("No template".to_string())
            .chain(self.templates.iter().cloned())
            .collect();
        let tpl_label = tpl_items.get(self.tpl_sel).cloned().unwrap_or_default();
        form = form.child(self.select(Sel::Tpl, "tpl", tpl_label, tpl_items, self.tpl_sel, cx));

        // The Start button.
        let col = self
            .agent_info()
            .and_then(|a| parse_color(&a.color))
            .map(hue)
            .unwrap_or(accent);
        let label = if self.busy {
            "Starting…".to_string()
        } else {
            start_label(self.agent_info())
        };
        let mut start = div()
            .id("start")
            .flex()
            .justify_center()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .bg(col)
            .text_color(gpui::white())
            .text_size(px(12.))
            .child(label);
        start = if self.busy {
            start.opacity(0.6)
        } else {
            start
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        };
        form.child(start)
    }
}

/// The folder chooser (`openBrowser` of web/app.ts). Show it over the canvas.
pub struct FolderChooser {
    tx: Sender<Command>,
    theme: Theme,
    host: String,
    host_name: Option<String>,
    hidden: bool,
    listing: Option<DirListing>,
}

impl FolderChooser {
    pub fn new(
        tx: Sender<Command>,
        host: String,
        host_name: Option<String>,
        start: Option<String>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut me = Self {
            tx,
            theme,
            host,
            host_name,
            hidden: false,
            listing: None,
        };
        me.show(start, cx);
        me
    }

    /// Load a folder. `None` starts on the Desktop.
    fn show(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let p = dirs_path(path.as_deref(), self.hidden, &self.host);
        let tx = self.tx.clone();
        request(&tx, p, None, cx, |this: &mut Self, r, cx| {
            if let Ok(v) = r {
                this.listing = Some(parse_dirs(&v));
                cx.notify();
            }
        });
    }
}

impl Render for FolderChooser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let (muted, line, panel, accent, ok) = (t.muted, t.line, t.panel, t.accent, t.ok);
        let mut p = div()
            .id("chooser")
            .occlude()
            .w(px(560.))
            .max_h(px(560.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .bg(panel)
            .border_1()
            .border_color(line)
            .rounded(px(12.))
            .text_color(t.ink)
            .text_size(px(13.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child("Choose a Folder"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("Claude starts in the folder you choose. ⎇ marks a Git repository."),
            );
        let Some(d) = self.listing.clone() else {
            return div()
                .absolute()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(60.))
                .child(p.child(div().text_color(muted).child("Loading…")));
        };

        // The places and the Show hidden switch.
        let mut places = div().flex().flex_wrap().items_center().gap(px(6.));
        for (i, (name, path)) in d.places.iter().enumerate() {
            let go = path.clone();
            places = places.child(
                tb(&self.theme, ("place", i), name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.show(Some(go.clone()), cx))),
            );
        }
        let cur = d.path.clone();
        places = places.child(
            div()
                .id("hidden")
                .ml_auto()
                .text_size(px(12.))
                .text_color(muted)
                .cursor_pointer()
                .child(format!(
                    "{} Show hidden",
                    if self.hidden { "☑" } else { "☐" }
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hidden = !this.hidden;
                    this.show(Some(cur.clone()), cx);
                })),
        );
        p = p.child(places);

        // The path line with Up one folder.
        let mut crumb = div().flex().items_center().gap(px(6.));
        if let Some(par) = d.parent.clone() {
            crumb = crumb.child(
                tb(&self.theme, "up", "⬆")
                    .on_click(cx.listener(move |this, _, _, cx| this.show(Some(par.clone()), cx))),
            );
        }
        crumb = crumb.child(div().text_size(px(12.)).child(crumb_text(
            &d.path,
            &self.host,
            self.host_name.as_deref(),
        )));
        p = p.child(crumb);

        // The folder list.
        let mut list = div()
            .id("dlist")
            .max_h(px(300.))
            .overflow_y_scroll()
            .border_1()
            .border_color(line)
            .rounded(px(8.));
        if let Some(note) = list_note(&d) {
            list = list.child(div().p(px(10.)).text_color(muted).child(note));
        } else {
            for (i, x) in d.dirs.iter().enumerate() {
                let go = x.path.clone();
                list = list.child(
                    div()
                        .id(("dir", i))
                        .px(px(10.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(line)
                        .cursor_pointer()
                        .hover(|d| d.bg(accent.opacity(0.10)))
                        .child(dir_label(x))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.show(Some(go.clone()), cx)),
                        ),
                );
            }
        }
        p = p.child(list);

        // The Cancel and Use This Folder buttons.
        let usable = !d.path.is_empty();
        let path = d.path.clone();
        let mut use_btn = div()
            .id("use")
            .px_2()
            .py_1()
            .rounded(px(6.))
            .bg(ok)
            .text_color(gpui::white())
            .text_size(px(12.))
            .child("Use This Folder");
        use_btn = if usable {
            use_btn.cursor_pointer().on_click(
                cx.listener(move |_, _, _, cx| cx.emit(ChooserEvent::Picked(path.clone()))),
            )
        } else {
            use_btn.opacity(0.5)
        };
        p = p.child(
            div()
                .flex()
                .justify_end()
                .gap(px(6.))
                .child(
                    tb(&self.theme, "cancel", "Cancel")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChooserEvent::Cancelled))),
                )
                .child(use_btn),
        );
        div()
            .absolute()
            .size_full()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(60.))
            .child(p)
    }
}
