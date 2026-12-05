//! The Send to Host dialog, the Import Sessions dialog and the seat pickers.
//! The texts and rules are the same as `web/sendtohost.ts` and `web/app.ts`.
//! The plain functions hold the rules. The GPUI views only draw and call the server.

use ac_client::Command;
use async_channel::Sender;
use gpui::{
    AnyElement, AnyView, Context, ElementId, EventEmitter, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Render, SharedString, Styled, Window, div, hsla, prelude::*, px,
};
use serde_json::{Value, json};

use crate::input::TextInput;
use crate::menus::{AgentChoice, REVIEWER_AGENTS, REVIEWER_CAPTION, add_reviewer_request};
use crate::theme::{self, Theme};

/// The events of every dialog view. The parent removes the view on `Close` and on `Done`.
#[derive(Clone, Debug, PartialEq)]
pub enum DialogEvent {
    /// The user closed the dialog.
    Close,
    /// The work is done. The parent can refresh and close the view.
    Done,
    /// A server call failed. The text is for the feed.
    Error(String),
}

// ---------- send to host: pure rules ----------

/// One check of a send preview.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub id: String,
    pub ok: bool,
    pub warn: bool,
    pub text: String,
}

/// The answer of `GET /api/workers/<id>/send-preview?to=`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Preview {
    pub ahead: u64,
    pub dirty_files: u64,
    pub dirty_lines: u64,
    pub repo_found: bool,
    pub checks: Vec<Check>,
    pub repo: Option<String>,
    pub host: Option<String>,
    pub roots: Option<Vec<String>>,
    pub agent: Option<String>,
}

impl Preview {
    /// Read the JSON answer of the server.
    pub fn from_json(v: &Value) -> Preview {
        let num = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Preview {
            ahead: num("ahead"),
            dirty_files: num("dirtyFiles"),
            dirty_lines: num("dirtyLines"),
            repo_found: v.get("repoFound").and_then(Value::as_bool).unwrap_or(false),
            checks: v
                .get("checks")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|c| Check {
                            id: c.get("id").and_then(Value::as_str).unwrap_or("").into(),
                            ok: c.get("ok").and_then(Value::as_bool).unwrap_or(false),
                            warn: c.get("warn").and_then(Value::as_bool).unwrap_or(false),
                            text: c.get("text").and_then(Value::as_str).unwrap_or("").into(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            repo: s("repo"),
            host: s("host"),
            roots: v.get("roots").and_then(Value::as_array).map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            }),
            agent: s("agent"),
        }
    }
}

/// Checks that stop a send when they fail, with the check of the agent of the worker.
/// The other checks (login, sleep, roots) only warn.
const BLOCKING: [&str; 3] = ["ssh", "tmux", "tunnel"];

/// The reasons why the send cannot start. An empty list means that Send is on.
pub fn send_blockers(p: &Preview) -> Vec<String> {
    let mut out = Vec::new();
    if !p.repo_found {
        let repo = p.repo.clone().unwrap_or_else(|| "The repo".into());
        let host = p.host.clone().unwrap_or_else(|| "the host".into());
        out.push(match &p.roots {
            Some(r) if r.is_empty() => format!(
                "{repo} is not on {host}: the host has no repo folders. Add one in the host profile (Edit)."
            ),
            Some(r) => format!("{repo} is not on {host} under {}.", r.join(", ")),
            None => format!("{repo} is not on {host}."),
        });
    }
    for c in &p.checks {
        let own = p.agent.as_deref() == Some(c.id.as_str());
        if !c.ok && !c.warn && (BLOCKING.contains(&c.id.as_str()) || own) {
            out.push(c.text.clone());
        }
    }
    out
}

fn count(c: u64, one: &str) -> String {
    format!("{c} {one}{}", if c == 1 { "" } else { "s" })
}

/// The summary lines of a preview: ahead, uncommitted changes, repo found.
pub fn preview_lines(p: &Preview) -> [String; 3] {
    [
        format!("{} ahead", count(p.ahead, "commit")),
        if p.dirty_files > 0 {
            format!(
                "{} · {} changed",
                count(p.dirty_files, "file"),
                count(p.dirty_lines, "line")
            )
        } else {
            "No uncommitted changes".into()
        },
        if p.repo_found {
            "Repo found"
        } else {
            "Repo not found"
        }
        .into(),
    ]
}

/// The mark of a check row: `!` for a warning, else a tick or a cross.
pub fn check_mark(c: &Check) -> &'static str {
    if c.warn {
        "!"
    } else if c.ok {
        "✓"
    } else {
        "✗"
    }
}

/// The state of the send form.
#[derive(Clone, Debug, PartialEq)]
pub struct SendForm {
    pub to: String,
    pub branch: bool,
    pub patch: bool,
    pub brief_on: bool,
    pub brief: String,
    pub folder_on: bool,
    pub folder: String,
    pub stop_source: bool,
}

impl SendForm {
    pub fn new() -> Self {
        SendForm {
            to: String::new(),
            branch: true,
            patch: false,
            brief_on: false,
            brief: String::new(),
            folder_on: false,
            folder: String::new(),
            stop_source: true,
        }
    }
}

impl Default for SendForm {
    fn default() -> Self {
        Self::new()
    }
}

/// The body of the send POST. Brief and folder are trimmed and left out when off or empty.
pub fn send_body(f: &SendForm) -> Value {
    let mut b =
        json!({ "to": f.to, "branch": f.branch, "patch": f.patch, "stopSource": f.stop_source });
    let brief = if f.brief_on { f.brief.trim() } else { "" };
    let folder = if f.folder_on { f.folder.trim() } else { "" };
    if !brief.is_empty() {
        b["brief"] = json!(brief);
    }
    if !folder.is_empty() {
        b["folder"] = json!(folder);
    }
    b
}

/// The text under the Send button when it is off. Empty while the checks run.
pub fn send_why(to: &str, preview: Option<&Preview>) -> String {
    if to.is_empty() {
        return "Pick a host.".into();
    }
    match preview {
        None => String::new(),
        Some(p) => {
            let b = send_blockers(p);
            if b.is_empty() {
                String::new()
            } else {
                format!("Cannot send: {}", b.join(" "))
            }
        }
    }
}

/// True when the Send button is on.
pub fn send_enabled(to: &str, preview: Option<&Preview>, running: bool, done: bool) -> bool {
    !to.is_empty() && preview.is_some_and(|p| send_blockers(p).is_empty()) && !running && !done
}

/// The label of the Send button.
pub fn send_label(running: bool, host_name: &str) -> String {
    if running {
        "Sending…".into()
    } else {
        format!(
            "Send and Start on {}",
            if host_name.is_empty() {
                "Host"
            } else {
                host_name
            }
        )
    }
}

/// The title of the dialog.
pub fn send_title(worker_name: &str) -> String {
    format!("Send {worker_name} to another host")
}

/// The two "After the copy" options, as (stop the source, text).
pub fn after_options(host_name: &str) -> [(bool, String); 2] {
    [
        (
            true,
            format!("Start a new worker on {host_name} and stop this one"),
        ),
        (
            false,
            format!("Start a new worker on {host_name} and keep this one"),
        ),
    ]
}

/// The text under a host name: online with the latency, offline, or the state.
pub fn host_meta(state: &str, latency_ms: Option<u32>) -> String {
    if state == "up" {
        match latency_ms {
            Some(ms) => format!("● online · {ms} ms"),
            None => "● online".into(),
        }
    } else if state == "down" {
        "offline".into()
    } else {
        state.into()
    }
}

/// The step list of the Result section, as (ok, "name: text").
/// An error of the call gives one failed `check` step.
pub fn send_steps(reply: &Result<Value, String>) -> Vec<(bool, String)> {
    let fail = |t: String| vec![(false, format!("check: {t}"))];
    match reply {
        Err(e) => fail(if e.is_empty() {
            "The send failed.".into()
        } else {
            e.clone()
        }),
        Ok(v) => match v.get("steps").and_then(Value::as_array) {
            Some(a) => a
                .iter()
                .map(|s| {
                    let g = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or("");
                    (
                        s.get("ok").and_then(Value::as_bool).unwrap_or(false),
                        format!("{}: {}", g("name"), g("text")),
                    )
                })
                .collect(),
            None => fail(
                v.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("The send failed.")
                    .to_string(),
            ),
        },
    }
}

/// A host that the user can pick.
#[derive(Clone, Debug, PartialEq)]
pub struct HostChoice {
    pub id: String,
    pub name: String,
    pub state: String,
    pub latency_ms: Option<u32>,
}

// ---------- import: pure rules ----------

/// What to do with one session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportMode {
    Link,
    Adopt,
    Skip,
}

impl ImportMode {
    /// The value of `mode` in the POST body. `Skip` sends nothing.
    pub fn api(self) -> Option<&'static str> {
        match self {
            ImportMode::Link => Some("link"),
            ImportMode::Adopt => Some("adopt"),
            ImportMode::Skip => None,
        }
    }
}

/// One session of `GET /api/external`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtSession {
    pub pid: u32,
    pub name: String,
    pub cwd: String,
    pub status: String,
    pub started_at: f64,
    pub ancestor: bool,
    pub known: bool,
}

/// Read the sessions of the answer of `GET /api/external`.
pub fn parse_external(v: &Value) -> Vec<ExtSession> {
    v.get("sessions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|s| ExtSession {
                    pid: s.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32,
                    name: s.get("name").and_then(Value::as_str).unwrap_or("").into(),
                    cwd: s.get("cwd").and_then(Value::as_str).unwrap_or("").into(),
                    status: s.get("status").and_then(Value::as_str).unwrap_or("").into(),
                    started_at: s.get("startedAt").and_then(Value::as_f64).unwrap_or(0.),
                    ancestor: s.get("ancestor").and_then(Value::as_bool).unwrap_or(false),
                    known: s.get("known").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The text that replaces `/home/<user>` with `~`.
pub fn home_path(p: &str) -> String {
    match p.strip_prefix("/home/") {
        Some(rest) => match rest.find('/') {
            Some(i) => format!("~{}", &rest[i..]),
            None => "~".into(),
        },
        None => p.into(),
    }
}

/// The age of a start time: minutes below one hour, else hours.
pub fn ago(started_ms: f64, now_ms: f64) -> String {
    let m = ((now_ms - started_ms) / 60000.).round() as i64;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h", (m as f64 / 60.).round() as i64)
    }
}

/// The meta line of a session row.
pub fn session_meta(s: &ExtSession, now_ms: f64) -> String {
    format!(
        "{} · pid {} · started {} ago{}",
        home_path(&s.cwd),
        s.pid,
        ago(s.started_at, now_ms),
        if s.ancestor {
            " · runs this console"
        } else {
            ""
        }
    )
}

/// True when the status dot is the running colour (busy or shell).
pub fn session_running(status: &str) -> bool {
    status == "busy" || status == "shell"
}

/// The reason why Move into Console is off for a session, if any.
pub fn adopt_disabled_reason(s: &ExtSession) -> Option<&'static str> {
    s.ancestor
        .then_some("This session runs the console; moving it would stop the console.")
}

/// The text of the intro paragraph.
pub const IMPORT_INTRO: &str = "Claude Code sessions that run in your own terminal tabs. For each one, choose how to add it. Link shows it as a card that the advisor can message; nothing is stopped. Move into Console stops it in its tab and resumes the same conversation here as a live terminal.";
/// The text when no session is new.
pub const IMPORT_EMPTY: &str =
    "No other Claude sessions are running (or all of them are on the canvas already).";

/// The text of the "already on the canvas" line, or None when there are none.
pub fn known_note(total: usize, fresh: usize) -> Option<String> {
    (total > fresh).then(|| format!("{} session(s) are on the canvas already.", total - fresh))
}

/// The label of the Import button.
pub fn import_label(modes: &[ImportMode], importing: bool) -> String {
    if importing {
        return "Importing…".into();
    }
    let moves = modes.iter().filter(|m| **m == ImportMode::Adopt).count();
    if moves > 0 {
        format!("Import ({moves} will be stopped in their tabs)")
    } else {
        "Import".into()
    }
}

/// The server calls of an import, as (path, body), in row order. Skipped rows give no call.
pub fn import_calls(rows: &[(u32, ImportMode)]) -> Vec<(String, Value)> {
    rows.iter()
        .filter_map(|(pid, m)| {
            m.api()
                .map(|a| (format!("/api/external/{pid}"), json!({ "mode": a })))
        })
        .collect()
}

// ---------- seat pickers: pure rules ----------

/// The text of the advisor button in the top bar.
pub fn advisor_button_label(icon: &str, label: &str) -> String {
    format!("Advisor: {icon} {label} ▾")
}

/// The caption of the advisor picker.
pub const ADVISOR_CAPTION: &str = "Advisor agent";

/// The place of the Advisor agent menu for a click at `click_x`, below the top bar at `top`.
pub fn seat_anchor(click_x: f32, top: f32) -> (f32, f32) {
    ((click_x - 12.).max(0.), top)
}
/// The note under the advisor picker.
pub const ADVISOR_NOTE: &str = "The current conversation is kept. It resumes when you switch back.";

/// The text of one picker row. The current advisor has a tick.
pub fn seat_row_label(a: &AgentChoice, current: Option<&str>) -> String {
    format!(
        "{} {}{}",
        a.icon,
        a.label,
        if current == Some(a.id) { " ✓" } else { "" }
    )
}

/// The text of a row after the first click (advisor only).
pub fn seat_armed_label(a: &AgentChoice) -> String {
    format!("Click Again to Switch to {}", a.label)
}

/// The server call that switches the advisor.
pub fn set_advisor_request(agent: &str) -> (String, Value) {
    ("/api/advisor".into(), json!({ "agent": agent }))
}

/// What a click on a row does.
#[derive(Clone, Debug, PartialEq)]
pub enum SeatStep {
    /// Close with no change (the agent is the current advisor).
    Close,
    /// Show the confirm text and wait for a second click.
    Arm,
    /// Make the call and close.
    Call(String, Value),
}

/// The step for a click on agent `id`. `armed` is the row that has the confirm text.
pub fn seat_click(kind: &SeatKind, id: &str, armed: Option<&str>) -> SeatStep {
    match kind {
        SeatKind::Reviewer => {
            let (p, b) = add_reviewer_request(id);
            SeatStep::Call(p, b)
        }
        SeatKind::Advisor { current } => {
            if current.as_deref() == Some(id) {
                SeatStep::Close
            } else if armed != Some(id) {
                SeatStep::Arm
            } else {
                let (p, b) = set_advisor_request(id);
                SeatStep::Call(p, b)
            }
        }
    }
}

// ---------- shared view parts ----------

/// Send one request and run `then` with the answer.
fn call<T: 'static>(
    tx: &Sender<Command>,
    path: String,
    body: Option<Value>,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, Result<Value, String>, &mut Context<T>) + 'static,
) {
    let (rtx, rrx) = async_channel::bounded(1);
    let _ = tx.try_send(Command::Request {
        path,
        body,
        reply: rtx,
    });
    cx.spawn(async move |this, cx| {
        let r = rrx
            .recv()
            .await
            .unwrap_or_else(|_| Err("The client stopped.".into()));
        let _ = this.update(cx, |t, cx| then(t, r, cx));
    })
    .detach();
}

/// A small view for a tooltip text.
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = theme::dark();
        div()
            .px_2()
            .py_1()
            .rounded(px(4.))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .text_color(t.ink)
            .text_size(px(12.))
            .max_w(px(360.))
            .child(self.0.clone())
    }
}

fn tip(text: String) -> impl Fn(&mut Window, &mut gpui::App) -> AnyView + 'static {
    move |_, cx| cx.new(|_| Tip(text.clone().into())).into()
}

fn eid(s: String) -> ElementId {
    SharedString::from(s).into()
}

fn cap(t: &Theme, text: &str) -> gpui::Div {
    div()
        .mt_2()
        .text_size(px(11.))
        .text_color(t.muted)
        .child(text.to_uppercase())
}

fn meta(t: &Theme, text: String) -> gpui::Div {
    div().text_size(px(11.)).text_color(t.muted).child(text)
}

/// A button with the look of `.tb`. `on` = accent border. `enabled` = false dims it.
fn tb(
    t: &Theme,
    id: ElementId,
    label: String,
    on: bool,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let mut d = div()
        .id(id)
        .px_2()
        .py_1()
        .border_1()
        .border_color(if on { t.accent } else { t.line })
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(t.ink)
        .child(label);
    if enabled {
        d = d.cursor_pointer();
    } else {
        d = d.opacity(0.45);
    }
    d
}

/// The dim layer and the panel of a modal dialog.
fn modal(t: &Theme, id: &'static str, w: f32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap_1()
        .w(px(w))
        .max_h(px(640.))
        .overflow_y_scroll()
        .p_4()
        .rounded(px(10.))
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .text_color(t.ink)
        .text_size(px(13.))
        .occlude()
}

fn overlay(panel: impl IntoElement) -> AnyElement {
    div()
        .absolute()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(hsla(0., 0., 0., 0.45))
        .child(panel)
        .into_any_element()
}

fn check_row(t: &Theme, ok: bool, warn: bool, mark: &str, text: &str) -> gpui::Div {
    let c = if warn {
        t.run
    } else if ok {
        t.ok
    } else {
        t.warn
    };
    div()
        .text_size(px(12.))
        .text_color(c)
        .child(format!("{mark} {text}"))
}

// ---------- the Send to Host dialog ----------

enum PState {
    None,
    Loading,
    Failed,
    Ready(Preview),
}

#[derive(Clone, Copy)]
enum Toggle {
    Branch,
    Patch,
    Brief,
    Folder,
}

/// The Send to Host dialog of one worker. Add it as a child of the root view.
pub struct SendToHostDialog {
    tx: Sender<Command>,
    worker_id: String,
    worker_name: String,
    hosts: Vec<HostChoice>,
    form: SendForm,
    preview: PState,
    running: bool,
    steps: Option<Vec<(bool, String)>>,
    brief: gpui::Entity<TextInput>,
    folder: gpui::Entity<TextInput>,
    theme: Theme,
}

impl EventEmitter<DialogEvent> for SendToHostDialog {}

impl SendToHostDialog {
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn new(
        tx: Sender<Command>,
        worker_id: String,
        worker_name: String,
        hosts: Vec<HostChoice>,
        cx: &mut Context<Self>,
    ) -> Self {
        let brief = cx.new(|cx| TextInput::new("", cx));
        let folder = cx.new(|cx| TextInput::new("folder inside the worker folder", cx));
        cx.observe(&brief, |_, _, cx| cx.notify()).detach();
        cx.observe(&folder, |_, _, cx| cx.notify()).detach();
        SendToHostDialog {
            tx,
            worker_id,
            worker_name,
            hosts,
            form: SendForm::new(),
            preview: PState::None,
            running: false,
            steps: None,
            brief,
            folder,
            theme: theme::dark(),
        }
    }

    /// True while a send runs. The parent must ignore Escape then.
    pub fn busy(&self) -> bool {
        self.running
    }

    /// Close the dialog (Cancel or Escape). It does nothing while a send runs.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.running {
            cx.emit(DialogEvent::Close);
        }
    }

    fn host_name(&self) -> String {
        self.hosts
            .iter()
            .find(|h| h.id == self.form.to)
            .map(|h| h.name.clone())
            .unwrap_or_else(|| self.form.to.clone())
    }

    fn ready(&self) -> Option<&Preview> {
        match &self.preview {
            PState::Ready(p) => Some(p),
            _ => None,
        }
    }

    fn pick(&mut self, id: String, cx: &mut Context<Self>) {
        self.form.to = id.clone();
        self.preview = PState::Loading;
        cx.notify();
        let path = format!(
            "/api/workers/{}/send-preview?to={}",
            enc(&self.worker_id),
            enc(&id)
        );
        call(&self.tx, path, None, cx, move |this, r, cx| {
            if this.form.to != id {
                return; // the user picked another host meanwhile
            }
            match r {
                Ok(v) => {
                    let p = Preview::from_json(&v);
                    this.form.patch = p.dirty_files > 0;
                    this.preview = PState::Ready(p);
                }
                Err(e) => {
                    this.preview = PState::Failed;
                    cx.emit(DialogEvent::Error(e));
                }
            }
            cx.notify();
        });
    }

    fn toggle(&mut self, k: Toggle, cx: &mut Context<Self>) {
        let f = &mut self.form;
        match k {
            Toggle::Branch => f.branch = !f.branch,
            Toggle::Patch => f.patch = !f.patch,
            Toggle::Brief => f.brief_on = !f.brief_on,
            Toggle::Folder => f.folder_on = !f.folder_on,
        }
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        self.form.brief = self.brief.read(cx).text();
        self.form.folder = self.folder.read(cx).text();
        self.running = true;
        cx.notify();
        let path = format!("/api/workers/{}/send", enc(&self.worker_id));
        let body = send_body(&self.form);
        call(&self.tx, path, Some(body), cx, |this, r, cx| {
            this.running = false;
            if let Err(e) = &r {
                cx.emit(DialogEvent::Error(e.clone()));
            }
            this.steps = Some(send_steps(&r));
            cx.emit(DialogEvent::Done);
            cx.notify();
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn opt(
        &self,
        id: &'static str,
        on: bool,
        locked: bool,
        title: &'static str,
        rest: &'static str,
        subs: Vec<String>,
        k: Toggle,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = &self.theme;
        let mut col = div().flex().flex_col().child(
            div()
                .flex()
                .child(div().font_weight(FontWeight::BOLD).child(title))
                .child(rest),
        );
        for s in subs {
            col = col.child(meta(t, s));
        }
        let mut row = div()
            .id(id)
            .flex()
            .gap_2()
            .py_1()
            .child(if on { "☑" } else { "☐" })
            .child(col);
        if locked {
            row = row.opacity(0.6);
        } else {
            row = row.cursor_pointer().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| this.toggle(k, cx)),
            );
        }
        row
    }
}

/// Percent-encode a path or query part.
fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

impl Render for SendToHostDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.running || self.steps.is_some();
        let p = self.ready().cloned();
        let lines = p.as_ref().map(preview_lines);
        let host_name = self.host_name();
        let why = send_why(&self.form.to, p.as_ref());
        let ok = send_enabled(
            &self.form.to,
            p.as_ref(),
            self.running,
            self.steps.is_some(),
        );
        let t = &self.theme;

        let mut panel = modal(t, "send-dlg", 540.)
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(send_title(&self.worker_name)),
            )
            .child(cap(t, "Host"));
        let mut hosts = div().flex().flex_wrap().gap_2();
        for h in &self.hosts {
            let up = h.state == "up";
            let on = h.id == self.form.to;
            let id = h.id.clone();
            let mut card = div()
                .id(eid(format!("host-{}", h.id)))
                .px_2()
                .py_1()
                .min_w(px(120.))
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .rounded(px(6.))
                .child(div().font_weight(FontWeight::BOLD).child(h.name.clone()))
                .child(meta(t, host_meta(&h.state, h.latency_ms)));
            if up && !locked {
                card = card.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| this.pick(id.clone(), cx)),
                );
            } else {
                card = card.opacity(0.45);
            }
            hosts = hosts.child(card);
        }
        panel = panel.child(hosts);

        if !self.form.to.is_empty() {
            let l = |i: usize| lines.as_ref().map(|l| l[i].clone());
            panel = panel.child(cap(t, "What to send"));
            match self.preview {
                PState::Loading => {
                    panel = panel.child(div().text_color(t.muted).child("Checking…"))
                }
                PState::Failed => {
                    panel = panel.child(check_row(
                        t,
                        false,
                        false,
                        "",
                        "The preview failed to load.",
                    ))
                }
                _ => {}
            }
            panel = panel
                .child(self.opt(
                    "o-branch",
                    self.form.branch,
                    locked,
                    "Branch",
                    " as a git bundle",
                    l(0).into_iter().collect(),
                    Toggle::Branch,
                    cx,
                ))
                .child(
                    self.opt(
                        "o-patch",
                        self.form.patch,
                        locked,
                        "Uncommitted changes",
                        " as a patch",
                        l(1).into_iter()
                            .chain(["Untracked files are not sent.".to_string()])
                            .collect(),
                        Toggle::Patch,
                        cx,
                    ),
                )
                .child(self.opt(
                    "o-brief",
                    self.form.brief_on,
                    locked,
                    "Handover brief",
                    "",
                    vec!["The first prompt of the new worker".into()],
                    Toggle::Brief,
                    cx,
                ));
            let t = &self.theme;
            if self.form.brief_on {
                panel = panel.child(input_box(t, &self.brief));
            }
            panel = panel.child(self.opt(
                "o-folder",
                self.form.folder_on,
                locked,
                "Extra folder",
                "",
                vec!["Copied with rsync".into()],
                Toggle::Folder,
                cx,
            ));
            let t = &self.theme;
            if self.form.folder_on {
                panel = panel.child(input_box(t, &self.folder));
            }
            panel = panel.child(cap(t, "After the copy"));
            for (stop, text) in after_options(&host_name) {
                let on = self.form.stop_source == stop;
                let mut r = div()
                    .id(eid(format!("after-{stop}")))
                    .flex()
                    .gap_2()
                    .py_1()
                    .child(if on { "◉" } else { "○" })
                    .child(text);
                if locked {
                    r = r.opacity(0.6);
                } else {
                    r = r.cursor_pointer().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.form.stop_source = stop;
                            cx.notify();
                        }),
                    );
                }
                panel = panel.child(r);
            }
            let t = &self.theme;
            if let (Some(p), Some(l)) = (&p, &lines) {
                panel = panel.child(cap(t, &format!("Checks on {host_name}")));
                panel = panel.child(check_row(
                    t,
                    p.repo_found,
                    false,
                    if p.repo_found { "✓" } else { "✗" },
                    &l[2],
                ));
                for c in &p.checks {
                    panel = panel.child(check_row(t, c.ok, c.warn, check_mark(c), &c.text));
                }
            }
        }
        let t = &self.theme;
        if let Some(steps) = &self.steps {
            panel = panel.child(cap(t, "Result"));
            for (ok, text) in steps {
                panel = panel.child(check_row(t, *ok, false, if *ok { "✓" } else { "✗" }, text));
            }
        }
        if !why.is_empty() && self.steps.is_none() && !self.running {
            panel = panel.child(check_row(t, false, false, "", &why));
        }
        let mut foot = div().flex().justify_end().gap_2().mt_2();
        if self.steps.is_some() {
            foot = foot.child(
                tb(t, "s-close".into(), "Close".into(), false, true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| this.cancel(cx)),
                ),
            );
        } else {
            let mut cancel = tb(t, "s-cancel".into(), "Cancel".into(), false, !self.running);
            if !self.running {
                cancel = cancel.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| this.cancel(cx)),
                );
            }
            let mut go = tb(
                t,
                "s-go".into(),
                send_label(self.running, &host_name),
                true,
                ok,
            );
            if ok {
                go = go.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| this.send(cx)),
                );
            } else {
                let reason = if why.is_empty() {
                    "Wait for the checks.".to_string()
                } else {
                    why.clone()
                };
                go = go.tooltip(tip(reason));
            }
            foot = foot.child(cancel).child(go);
        }
        overlay(panel.child(foot))
    }
}

fn input_box(t: &Theme, input: &gpui::Entity<TextInput>) -> gpui::Div {
    div()
        .px_2()
        .py_1()
        .border_1()
        .border_color(t.line)
        .rounded(px(6.))
        .bg(t.term)
        .child(input.clone())
}

// ---------- the Import Sessions dialog ----------

/// The Import Running Sessions dialog. It loads `GET /api/external` at start.
pub struct ImportDialog {
    tx: Sender<Command>,
    loaded: bool,
    total: usize,
    sessions: Vec<ExtSession>,
    modes: Vec<ImportMode>,
    importing: bool,
    theme: Theme,
}

impl EventEmitter<DialogEvent> for ImportDialog {}

impl ImportDialog {
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn new(tx: Sender<Command>, cx: &mut Context<Self>) -> Self {
        call(
            &tx,
            "/api/external".into(),
            None,
            cx,
            |this: &mut Self, r, cx| match r {
                Ok(v) => {
                    let all = parse_external(&v);
                    this.total = all.len();
                    this.sessions = all.into_iter().filter(|s| !s.known).collect();
                    this.modes = vec![ImportMode::Link; this.sessions.len()];
                    this.loaded = true;
                    cx.notify();
                }
                Err(e) => {
                    cx.emit(DialogEvent::Error(e));
                    cx.emit(DialogEvent::Close);
                }
            },
        );
        ImportDialog {
            tx,
            loaded: false,
            total: 0,
            sessions: Vec::new(),
            modes: Vec::new(),
            importing: false,
            theme: theme::dark(),
        }
    }

    /// True while the import runs. The parent must ignore Escape then.
    pub fn busy(&self) -> bool {
        self.importing
    }

    /// Close the dialog (Cancel or Escape). It does nothing while the import runs.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.importing {
            cx.emit(DialogEvent::Close);
        }
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let rows: Vec<(u32, ImportMode)> = self
            .sessions
            .iter()
            .map(|s| s.pid)
            .zip(self.modes.iter().copied())
            .collect();
        let calls = import_calls(&rows);
        self.importing = true;
        cx.notify();
        let tx = self.tx.clone();
        cx.spawn(async move |this, cx| {
            let mut first_err = None;
            for (path, body) in calls {
                let (rtx, rrx) = async_channel::bounded(1);
                let _ = tx.try_send(Command::Request {
                    path,
                    body: Some(body),
                    reply: rtx,
                });
                if let Ok(Err(e)) = rrx.recv().await {
                    first_err.get_or_insert(e);
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                if let Some(e) = first_err {
                    cx.emit(DialogEvent::Error(e));
                }
                cx.emit(DialogEvent::Done);
            });
        })
        .detach();
    }
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as f64)
            .unwrap_or(0.);
        let mut panel = modal(t, "import-dlg", 640.)
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child("Import Running Sessions"),
            )
            .child(div().text_color(t.muted).child(IMPORT_INTRO));
        if !self.loaded {
            panel = panel.child(div().text_color(t.muted).child("Loading…"));
        } else if self.sessions.is_empty() {
            panel = panel.child(div().text_color(t.muted).child(IMPORT_EMPTY));
        }
        for (i, s) in self.sessions.iter().enumerate() {
            let mode = self.modes[i];
            let dot = if session_running(&s.status) {
                t.run
            } else {
                t.ok
            };
            let mut acts = div().flex().gap_1();
            for (m, label) in [
                (ImportMode::Link, "Link"),
                (ImportMode::Adopt, "Move into Console"),
                (ImportMode::Skip, "Skip"),
            ] {
                let off = m == ImportMode::Adopt && s.ancestor;
                let mut b = tb(
                    t,
                    eid(format!("imp-{i}-{label}")),
                    label.into(),
                    mode == m,
                    !off,
                );
                if off {
                    if let Some(r) = adopt_disabled_reason(s) {
                        b = b.tooltip(tip(r.to_string()));
                    }
                } else if !self.importing {
                    b = b.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.modes[i] = m;
                            cx.notify();
                        }),
                    );
                }
                acts = acts.child(b);
            }
            panel = panel.child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .border_t_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div().font_weight(FontWeight::BOLD).child(s.name.clone()),
                                    )
                                    .child(div().size(px(8.)).rounded_full().bg(dot))
                                    .child(s.status.clone()),
                            )
                            .child(meta(t, session_meta(s, now))),
                    )
                    .child(acts),
            );
        }
        let note = known_note(self.total, self.sessions.len()).filter(|_| self.loaded);
        if let Some(n) = note {
            panel = panel.child(div().text_color(t.muted).child(n));
        }
        let mut foot = div().flex().justify_end().gap_2().mt_2();
        let mut cancel = tb(
            t,
            "i-cancel".into(),
            "Cancel".into(),
            false,
            !self.importing,
        );
        if !self.importing {
            cancel = cancel.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.cancel(cx)),
            );
        }
        foot = foot.child(cancel);
        if !self.sessions.is_empty() {
            let mut go = tb(
                t,
                "i-go".into(),
                import_label(&self.modes, self.importing),
                true,
                !self.importing,
            );
            if !self.importing {
                go = go.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| this.run(cx)),
                );
            }
            foot = foot.child(go);
        }
        overlay(panel.child(foot))
    }
}

// ---------- the seat pickers ----------

/// Which seat the picker fills.
#[derive(Clone, Debug, PartialEq)]
pub enum SeatKind {
    /// Switch the advisor. `current` is the id of the agent that holds the seat now.
    Advisor { current: Option<String> },
    /// Add the reviewer.
    Reviewer,
}

/// The agent picker of the advisor button or of Add Reviewer…. It is a popup at (x, y)
/// in the coordinates of its parent. Close it on `Close` and on `Done`.
pub struct SeatPicker {
    tx: Sender<Command>,
    kind: SeatKind,
    pos: (f32, f32),
    armed: Option<&'static str>,
    theme: Theme,
}

impl EventEmitter<DialogEvent> for SeatPicker {}

impl SeatPicker {
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn new(tx: Sender<Command>, kind: SeatKind, x: f32, y: f32) -> Self {
        SeatPicker {
            tx,
            kind,
            pos: (x, y),
            armed: None,
            theme: theme::dark(),
        }
    }

    fn click(&mut self, a: AgentChoice, cx: &mut Context<Self>) {
        match seat_click(&self.kind, a.id, self.armed) {
            SeatStep::Close => cx.emit(DialogEvent::Close),
            SeatStep::Arm => {
                self.armed = Some(a.id);
                cx.notify();
            }
            SeatStep::Call(path, body) => {
                let _ = self.tx.try_send(Command::Post { path, body });
                cx.emit(DialogEvent::Done);
            }
        }
    }
}

impl Render for SeatPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let (caption, current) = match &self.kind {
            SeatKind::Advisor { current } => (ADVISOR_CAPTION, current.as_deref()),
            SeatKind::Reviewer => (REVIEWER_CAPTION, None),
        };
        let mut pop = div()
            .id("seat-picker")
            .absolute()
            .left(px(self.pos.0))
            .top(px(self.pos.1))
            .flex()
            .flex_col()
            .min_w(px(200.))
            .p_1()
            .rounded(px(8.))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .text_color(t.ink)
            .text_size(px(12.))
            .occlude()
            .child(div().px_2().py_1().text_color(t.muted).child(caption));
        for a in REVIEWER_AGENTS {
            let label = if self.armed == Some(a.id) {
                seat_armed_label(&a)
            } else {
                seat_row_label(&a, current)
            };
            pop = pop.child(
                div()
                    .id(eid(format!("seat-{}", a.id)))
                    .px_2()
                    .py_1()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(hsla(0., 0., 1., 0.08)))
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| this.click(a, cx)),
                    ),
            );
        }
        if matches!(self.kind, SeatKind::Advisor { .. }) {
            pop = pop.child(
                div()
                    .px_2()
                    .py_1()
                    .max_w(px(220.))
                    .text_color(t.muted)
                    .child(ADVISOR_NOTE),
            );
        }
        pop
    }
}
