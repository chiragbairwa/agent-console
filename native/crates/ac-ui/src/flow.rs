//! The Flow view of one box (`web/flow.ts`): the step checklist, the hover card of a step,
//! and the advisor box. The functions that compute text are pure. They take the time
//! (`now`, in ms since 1970) and the offset of local time as arguments.

use ac_client::model::Console;
use ac_client::{Activity, Need, NeedKind, Role, Status, Worker};
use gpui::{
    AnyView, AppContext, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;

use crate::kpis::{self, Kpi};
use crate::theme::Theme;

// ---------- the step track (src/steps.ts) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub at: f64,
    pub tool: String,
    pub detail: String,
    pub end: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub key: String,
    pub text: String,
    pub active: Option<String>,
    pub note: Option<String>,
    pub status: StepStatus,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    pub tools: Vec<ToolCall>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Todo,
    Chat,
    Prompt,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub source: Source,
    pub steps: Vec<Step>,
    pub loose: Vec<ToolCall>,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn parse_tool(v: &Value) -> ToolCall {
    ToolCall {
        at: num(v, "at").unwrap_or(0.),
        tool: text(v, "tool").unwrap_or_default(),
        detail: text(v, "detail").unwrap_or_default(),
        end: num(v, "end"),
    }
}

fn parse_tools(v: Option<&Value>) -> Vec<ToolCall> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().map(parse_tool).collect())
        .unwrap_or_default()
}

fn parse_step(v: &Value) -> Step {
    let status = match v.get("status").and_then(Value::as_str) {
        Some("in_progress") => StepStatus::InProgress,
        Some("completed") => StepStatus::Completed,
        _ => StepStatus::Pending,
    };
    Step {
        key: text(v, "key").unwrap_or_default(),
        text: text(v, "text").unwrap_or_default(),
        // The web shows the active text only when it is not empty (`s.active ?? ...`).
        active: text(v, "active"),
        note: text(v, "note").filter(|n| !n.is_empty()),
        status,
        started_at: num(v, "startedAt"),
        ended_at: num(v, "endedAt"),
        tools: parse_tools(v.get("tools")),
    }
}

/// Read a step track from JSON. Missing fields get defaults. A value that is not an object gives `None`.
pub fn parse_track(v: &Value) -> Option<Track> {
    if !v.is_object() {
        return None;
    }
    let source = match v.get("source").and_then(Value::as_str) {
        Some("todo") => Source::Todo,
        Some("chat") => Source::Chat,
        _ => Source::Prompt,
    };
    let steps = v
        .get("steps")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(parse_step).collect())
        .unwrap_or_default();
    Some(Track {
        source,
        steps,
        loose: parse_tools(v.get("loose")),
    })
}

// ---------- time text ----------

/// A duration as text: "12 s", "5 min", "1 h 5 min" (`dur` in flow.ts). Rounds half up, as JS does.
pub fn dur(ms: f64) -> String {
    let s = (ms / 1000.).round().max(0.) as i64;
    if s < 60 {
        return format!("{s} s");
    }
    let m = ((s as f64) / 60. + 0.5).floor() as i64;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

/// The time on the right of a step. Empty when the start is unknown or equals the end.
pub fn step_dur(s: &Step, now: f64) -> String {
    match s.started_at {
        None => String::new(),
        Some(a) if Some(a) == s.ended_at => String::new(),
        Some(a) => dur(s.ended_at.unwrap_or(now) - a),
    }
}

/// "HH:MM" of a time, given the offset of local time from UTC in seconds.
pub fn hhmm_off(at: f64, off_secs: i64) -> String {
    let t = (at / 1000.).floor() as i64 + off_secs;
    format!(
        "{:02}:{:02}",
        (t / 3600).rem_euclid(24),
        (t / 60).rem_euclid(60)
    )
}

/// The offset of local time from UTC, read once from `date +%z`. 0 when unknown.
pub fn local_offset_secs() -> i64 {
    static OFF: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| {
        std::process::Command::new("date")
            .arg("+%z")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|z| {
                let z = z.trim();
                let sign = if z.starts_with('-') { -1 } else { 1 };
                let d = z.trim_start_matches(['+', '-']);
                let h = d.get(0..2)?.parse::<i64>().ok()?;
                let m = d.get(2..4)?.parse::<i64>().ok()?;
                Some(sign * (h * 3600 + m * 60))
            })
            .unwrap_or(0)
    })
}

/// "HH:MM" in local time.
pub fn hhmm(at: f64) -> String {
    hhmm_off(at, local_offset_secs())
}

/// The current time in ms since 1970.
pub fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.)
}

// ---------- which boxes show the flow ----------

/// Does this box show its flow? A linked or shell box never does.
/// `all` is the Terminals | Flow switch. `flipped` is true when the box is in the flip set (the ⇄ button).
pub fn is_flow(kind: Option<&str>, all: bool, flipped: bool) -> bool {
    kind != Some("linked") && kind != Some("shell") && (all != flipped)
}

/// The step that runs now: the first in progress.
pub fn current(t: &Track) -> Option<&Step> {
    t.steps.iter().find(|s| s.status == StepStatus::InProgress)
}

/// The last tool call that has no end.
pub fn open_call(s: &Step) -> Option<&ToolCall> {
    s.tools.iter().rev().find(|c| c.end.is_none())
}

/// A worker is blocked when its status is needs-you or a need other than "waiting" is open.
pub fn is_blocked(w: &Worker, needs: &[Need]) -> bool {
    w.status == Status::NeedsYou
        || needs
            .iter()
            .any(|n| n.id == w.id && n.kind != NeedKind::Waiting)
}

// ---------- the view-model of a box ----------

/// The state of a step: done (check mark), running or next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Done,
    Running,
    Next,
}

pub fn step_state(s: &Step) -> StepState {
    match s.status {
        StepStatus::Completed => StepState::Done,
        StepStatus::InProgress => StepState::Running,
        StepStatus::Pending => StepState::Next,
    }
}

/// The round marker of a step (`marker` in flow.ts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    /// "✓"
    Done,
    /// "!" (running, and the agent waits for you)
    Block,
    /// The number, running.
    Cur(usize),
    /// The number, not started.
    Num(usize),
}

impl Marker {
    pub fn label(self) -> String {
        match self {
            Marker::Done => "✓".into(),
            Marker::Block => "!".into(),
            Marker::Cur(n) | Marker::Num(n) => n.to_string(),
        }
    }
}

/// `i` is the index from 0. The number shown is `i + 1`.
pub fn marker(s: &Step, i: usize, blocked: bool) -> Marker {
    match s.status {
        StepStatus::Completed => Marker::Done,
        StepStatus::InProgress if blocked => Marker::Block,
        StepStatus::InProgress => Marker::Cur(i + 1),
        StepStatus::Pending => Marker::Num(i + 1),
    }
}

/// The colour of one cell of the progress bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarCell {
    Todo,
    Done,
    Current,
    Blocked,
}

/// The live line under a running step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Live {
    /// "⚠ Waiting for you"
    Waiting,
    /// An open tool call: bold tool name and detail.
    Call { tool: String, detail: String },
    /// The active text, or "Working…".
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub state: StepState,
    pub marker: Marker,
    pub text: String,
    /// The result after "→".
    pub note: Option<String>,
    /// The time on the right. Can be empty.
    pub dur: String,
    pub live: Option<Live>,
    pub card: StepCard,
}

/// What one box shows.
#[derive(Clone, Debug, PartialEq)]
pub enum BoxModel {
    /// Reviewer box: title (task or "Reviewer") and the fixed line.
    Reviewer { title: String },
    /// No steps yet: title (task or "No steps yet").
    Empty { title: String },
    Steps {
        done: usize,
        total: usize,
        bar: Vec<BarCell>,
        rows: Vec<Row>,
        /// true: show "No checklist yet: one step for each prompt."
        prompt_note: bool,
    },
    /// The advisor box: three KPI tiles and the last six activity lines (newest first).
    Advisor {
        tiles: Vec<Kpi>,
        events: Vec<(String, String)>,
    },
}

pub const REVIEWER_LINE: &str = "Reviewer: gives advice to the advisor when asked.";
pub const EMPTY_LINE: &str =
    "Steps show here when the agent writes its checklist, or when you send it a prompt.";
pub const PROMPT_NOTE: &str = "No checklist yet: one step for each prompt.";
pub const NO_ACTIVITY: &str = "No activity yet.";

fn title(w: &Worker, fallback: &str) -> String {
    if w.task.is_empty() {
        fallback.to_string()
    } else {
        w.task.clone()
    }
}

/// The model of a worker or reviewer box. `track` is the JSON of `Console.steps` for this worker.
pub fn worker_model(
    w: &Worker,
    track: Option<&Value>,
    needs: &[Need],
    now: f64,
    off: i64,
) -> BoxModel {
    if w.role == Role::Reviewer {
        return BoxModel::Reviewer {
            title: title(w, "Reviewer"),
        };
    }
    let t = match track.and_then(parse_track) {
        Some(t) if !t.steps.is_empty() => t,
        _ => {
            return BoxModel::Empty {
                title: title(w, "No steps yet"),
            };
        }
    };
    let blocked = is_blocked(w, needs);
    let bar = t
        .steps
        .iter()
        .map(|s| match s.status {
            StepStatus::Completed => BarCell::Done,
            StepStatus::InProgress if blocked => BarCell::Blocked,
            StepStatus::InProgress => BarCell::Current,
            StepStatus::Pending => BarCell::Todo,
        })
        .collect();
    let done = t
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Completed)
        .count();
    let total = t.steps.len();
    let rows = t
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let live = (s.status == StepStatus::InProgress).then(|| {
                if blocked {
                    Live::Waiting
                } else if let Some(c) = open_call(s) {
                    Live::Call {
                        tool: c.tool.clone(),
                        detail: c.detail.clone(),
                    }
                } else {
                    Live::Text(s.active.clone().unwrap_or_else(|| "Working…".into()))
                }
            });
            Row {
                state: step_state(s),
                marker: marker(s, i, blocked),
                text: s.text.clone(),
                note: s.note.clone(),
                dur: step_dur(s, now),
                live,
                card: step_card(w, &t, i, blocked, now, off),
            }
        })
        .collect();
    BoxModel::Steps {
        done,
        total,
        bar,
        rows,
        prompt_note: t.source == Source::Prompt,
    }
}

/// The model of the advisor box. `activity` is in time order; the last six show, newest first.
pub fn advisor_model(c: &Console, now: f64, off: i64) -> BoxModel {
    let k = kpis::kpi_data(c, now);
    let acts: Vec<&Activity> = c.activity.iter().collect();
    let from = acts.len().saturating_sub(6);
    let events = acts[from..]
        .iter()
        .rev()
        .map(|a| (hhmm_off(a.at, off), a.text.clone()))
        .collect();
    BoxModel::Advisor {
        tiles: k.into_iter().take(3).collect(),
        events,
    }
}

/// The model of any box of the console, by role.
pub fn box_model(c: &Console, w: &Worker, now: f64, off: i64) -> BoxModel {
    if w.role == Role::Advisor {
        advisor_model(c, now, off)
    } else {
        let needs: Vec<Need> = c.needs.clone();
        worker_model(w, c.steps.get(&w.id), &needs, now, off)
    }
}

// ---------- the hover card of a step ----------

#[derive(Clone, Debug, PartialEq)]
pub struct CallRow {
    /// true = finished ("✓"), false = running ("▶").
    pub done: bool,
    pub tool: String,
    pub detail: String,
    pub time: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepCard {
    pub marker: Marker,
    /// "Step 2 of 5: text"
    pub title: String,
    /// "name · 10:00 → now · 3 min"
    pub sub: String,
    /// "Running tests…" (only for a running step).
    pub active: Option<String>,
    /// "→ note"
    pub result: Option<String>,
    /// The heading: "Actions in this step".
    pub caption: &'static str,
    pub calls: Vec<CallRow>,
    /// The grey line: "Only the last 25 actions are kept." after the list,
    /// or "Not started yet." / "No tool calls in this step." instead of the list.
    pub note: Option<String>,
}

pub const ACTIONS_CAPTION: &str = "Actions in this step";

pub fn step_card(w: &Worker, t: &Track, i: usize, blocked: bool, now: f64, off: i64) -> StepCard {
    let s = &t.steps[i];
    let when = match s.started_at {
        None => "Not started".to_string(),
        Some(a) => {
            let end = match s.ended_at {
                Some(e) if e != 0. => hhmm_off(e, off),
                _ => "now".to_string(),
            };
            format!("{} → {} · {}", hhmm_off(a, off), end, step_dur(s, now))
        }
    };
    let calls: Vec<CallRow> = s
        .tools
        .iter()
        .map(|c| CallRow {
            done: c.end.is_some(),
            tool: c.tool.clone(),
            detail: c.detail.clone(),
            time: hhmm_off(c.at, off),
        })
        .collect();
    let note = if s.tools.is_empty() {
        Some(
            if s.status == StepStatus::Pending {
                "Not started yet."
            } else {
                "No tool calls in this step."
            }
            .to_string(),
        )
    } else if s.tools.len() >= 25 {
        Some("Only the last 25 actions are kept.".to_string())
    } else {
        None
    };
    StepCard {
        marker: marker(s, i, s.status == StepStatus::InProgress && blocked),
        title: format!("Step {} of {}: {}", i + 1, t.steps.len(), s.text),
        sub: format!("{} · {}", w.name, when),
        active: s
            .active
            .clone()
            .filter(|a| !a.is_empty() && s.status == StepStatus::InProgress),
        result: s.note.as_ref().map(|n| format!("→ {n}")),
        caption: ACTIONS_CAPTION,
        calls,
        note,
    }
}

// ---------- GPUI ----------

const FLOW_W: f32 = 600.;
const FLOW_ADV_W: f32 = 520.;
const FLOW_MAX_H: f32 = 460.;

fn marker_el(m: Marker, size: f32, font: f32, t: &Theme) -> impl IntoElement {
    let (bg, border, fg) = match m {
        Marker::Done => (t.ok, t.ok, gpui::white()),
        Marker::Cur(_) => (t.panel, t.run, t.run),
        Marker::Block => (t.panel, t.warn, t.warn),
        Marker::Num(_) => (t.panel, t.line, t.muted),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .border_2()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(font))
        .child(m.label())
}

/// The hover card as a view. Use it in `.tooltip(...)` or show it yourself near the pointer.
pub struct StepCardView {
    pub card: StepCard,
    pub theme: Theme,
}

impl Render for StepCardView {
    fn render(&mut self, _w: &mut gpui::Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        step_card_el(&self.card, &self.theme)
    }
}

/// The content of the hover card (`#hc` in styles.css): 380 px wide.
pub fn step_card_el(c: &StepCard, t: &Theme) -> gpui::Div {
    let mut d = card_shell(t)
        .child(
            div()
                .flex()
                .gap(px(6.))
                .items_center()
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .child(marker_el(c.marker, 18., 11., t))
                .child(c.title.clone()),
        )
        .child(
            div()
                .text_color(t.muted)
                .text_size(px(11.))
                .mt(px(2.))
                .mb(px(6.))
                .child(c.sub.clone()),
        );
    if let Some(a) = &c.active {
        d = d.child(
            div()
                .text_size(px(12.))
                .text_color(t.run)
                .mb(px(4.))
                .child(format!("{a}…")),
        );
    }
    if let Some(r) = &c.result {
        d = d.child(
            div()
                .text_size(px(12.))
                .text_color(t.ok)
                .mb(px(4.))
                .child(r.clone()),
        );
    }
    d = d.child(caption_el(c.caption, t));
    let mut list = div().flex().flex_col().mt(px(4.));
    for r in &c.calls {
        list = list.child(
            div()
                .flex()
                .gap(px(6.))
                .py(px(2.))
                .text_size(px(12.))
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .text_color(if r.done { t.ok } else { t.run })
                        .child(if r.done { "✓" } else { "▶" }),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family("monospace")
                        .text_color(t.accent)
                        .child(r.tool.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family("monospace")
                        .text_color(t.muted)
                        .child(r.detail.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(r.time.clone()),
                ),
        );
    }
    d = d.child(list);
    if let Some(n) = &c.note {
        d = d.child(
            div()
                .text_size(px(12.))
                .text_color(t.muted)
                .mt(px(4.))
                .child(n.clone()),
        );
    }
    d
}

/// The frame of a hover card (`#hc`).
pub fn card_shell(t: &Theme) -> gpui::Div {
    div()
        .w(px(380.))
        .max_h(px(0.7 * 900.))
        .overflow_hidden()
        .bg(t.panel)
        .border_1()
        .border_color(t.line)
        .rounded(px(10.))
        .px(px(12.))
        .py(px(10.))
        .text_color(t.ink)
        .shadow_lg()
}

/// The small upper-case heading in a hover card (`.cap`).
pub fn caption_el(text: &'static str, t: &Theme) -> gpui::Div {
    div()
        .text_size(px(10.))
        .text_color(t.muted)
        .border_t_1()
        .border_color(t.line)
        .pt(px(6.))
        .mt(px(4.))
        .child(text.to_uppercase())
}

fn bar_color(c: BarCell, t: &Theme) -> Hsla {
    match c {
        BarCell::Todo => t.line,
        BarCell::Done => t.ok,
        BarCell::Current => t.run,
        BarCell::Blocked => t.warn,
    }
}

/// Render one box of the Flow view. `id` must be unique for the box. `advisor` picks the
/// 520 px width (advisor and reviewer boxes). The box scrolls when it is longer than 460 px.
/// Each step shows the hover card ("Actions in this step") as a tooltip.
pub fn flow_box(
    model: &BoxModel,
    t: &Theme,
    id: &str,
    wide: bool,
    zoom: f32,
) -> impl IntoElement + use<> {
    let scaled = |n| px(n * zoom);
    let width = if wide { FLOW_ADV_W } else { FLOW_W };
    let base = div()
        .id(SharedString::from(format!("flow-{id}")))
        .mx(scaled(8.))
        .mb(scaled(8.))
        .flex_1()
        .min_h_0()
        .max_w(scaled(width))
        .max_h(scaled(FLOW_MAX_H))
        .overflow_y_scroll()
        .text_size(scaled(16.))
        .text_color(t.ink);
    match model {
        BoxModel::Reviewer { title } => base.child(empty_el(title, REVIEWER_LINE, t, zoom)),
        BoxModel::Empty { title } => base.child(empty_el(title, EMPTY_LINE, t, zoom)),
        BoxModel::Advisor { tiles, events } => {
            let mut grid = div().flex().gap(scaled(8.)).mt(scaled(2.)).mb(scaled(10.));
            for k in tiles {
                let bg = if k.warn {
                    t.warn.opacity(0.14)
                } else {
                    t.accent.opacity(0.10)
                };
                grid = grid.child(
                    div()
                        .flex_1()
                        .rounded(scaled(8.))
                        .px(scaled(10.))
                        .py(scaled(8.))
                        .bg(bg)
                        .child(
                            div()
                                .text_size(scaled(11.))
                                .text_color(t.muted)
                                .child(k.label.to_uppercase()),
                        )
                        .child(
                            div()
                                .text_size(scaled(24.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(if k.warn { t.warn } else { t.ink })
                                .child(k.value.clone()),
                        ),
                );
            }
            let mut ev = div().flex().flex_col();
            if events.is_empty() {
                ev = ev.child(div().text_color(t.muted).child(NO_ACTIVITY));
            }
            for (time, text) in events {
                ev = ev.child(
                    div()
                        .flex()
                        .gap(scaled(8.))
                        .py(scaled(3.))
                        .text_size(scaled(14.))
                        .border_b_1()
                        .border_color(t.line)
                        .child(div().flex_none().text_color(t.muted).child(time.clone()))
                        .child(div().child(text.clone())),
                );
            }
            base.child(grid).child(ev)
        }
        BoxModel::Steps {
            done,
            total,
            bar,
            rows,
            prompt_note,
        } => {
            let mut cells = div().flex_1().flex().gap(scaled(3.));
            for c in bar {
                cells = cells.child(
                    div()
                        .flex_1()
                        .h(scaled(8.))
                        .rounded(scaled(4.))
                        .bg(bar_color(*c, t)),
                );
            }
            let head = div()
                .flex()
                .items_center()
                .gap(scaled(10.))
                .text_color(t.muted)
                .text_size(scaled(13.))
                .mt(scaled(2.))
                .mb(scaled(8.))
                .child(format!("{done} of {total} steps"))
                .child(cells);
            let mut out = base.child(head);
            let last = rows.len().saturating_sub(1);
            for (i, r) in rows.iter().enumerate() {
                out = out.child(step_row(id, i, i == last, r, t, zoom));
                if let Some(l) = &r.live {
                    out = out.child(live_el(l, t, zoom));
                }
            }
            if *prompt_note {
                out = out.child(
                    div()
                        .text_size(scaled(12.))
                        .text_color(t.muted)
                        .mt(scaled(6.))
                        .child(PROMPT_NOTE),
                );
            }
            out
        }
    }
}

fn empty_el(title: &str, line: &str, t: &Theme, zoom: f32) -> gpui::Div {
    let scaled = |n| px(n * zoom);
    div()
        .flex()
        .flex_col()
        .gap(scaled(6.))
        .px(scaled(8.))
        .py(scaled(16.))
        .text_size(scaled(14.))
        .text_color(t.muted)
        .child(
            div()
                .text_size(scaled(16.))
                .font_weight(FontWeight::BOLD)
                .text_color(t.ink)
                .child(title.to_string()),
        )
        .child(line.to_string())
}

fn step_row(
    id: &str,
    i: usize,
    last: bool,
    r: &Row,
    t: &Theme,
    zoom: f32,
) -> impl IntoElement + use<> {
    let scaled = |n| px(n * zoom);
    let theme = *t;
    let card = r.card.clone();
    let hover_bg = t.accent.opacity(0.10);
    let mut text = div()
        .flex_1()
        .min_w_0()
        .text_color(if r.state == StepState::Next {
            t.muted
        } else {
            t.ink
        })
        .child(
            div()
                .font_weight(if r.state == StepState::Running {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(r.text.clone()),
        );
    if let Some(n) = &r.note {
        text = text.child(
            div()
                .text_size(scaled(13.))
                .text_color(t.muted)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(format!("→ {n}")),
        );
    }
    let mut row = div()
        .id(SharedString::from(format!("fs-{id}-{i}")))
        .relative()
        .flex()
        .gap(scaled(10.))
        .items_start()
        .px(scaled(6.))
        .py(scaled(5.))
        .rounded(scaled(7.))
        .hover(move |s| s.bg(hover_bg))
        .child(marker_el(r.marker, 24. * zoom, 13. * zoom, t))
        .child(text)
        .child(
            div()
                .flex_none()
                .text_size(scaled(13.))
                .text_color(t.muted)
                .child(r.dur.clone()),
        );
    if !last {
        let line = if r.state == StepState::Done {
            t.ok
        } else {
            t.line
        };
        row = row.child(
            div()
                .absolute()
                .left(scaled(17.))
                .top(scaled(30.))
                .bottom(scaled(-6.))
                .w(scaled(2.))
                .bg(line),
        );
    }
    row.tooltip(move |_, cx| {
        let card = card.clone();
        AnyView::from(cx.new(|_| StepCardView { card, theme }))
    })
}

fn live_el(l: &Live, t: &Theme, zoom: f32) -> impl IntoElement + use<> {
    let scaled = |n| px(n * zoom);
    let base = div()
        .flex()
        .gap(scaled(4.))
        .ml(scaled(40.))
        .mb(scaled(4.))
        .pl(scaled(10.))
        .border_l(scaled(3.))
        .border_color(t.run.opacity(0.6))
        .font_family("monospace")
        .text_size(scaled(13.))
        .text_color(t.muted)
        .overflow_hidden()
        .whitespace_nowrap();
    match l {
        Live::Waiting => base.child("⚠ Waiting for you"),
        Live::Call { tool, detail } => base
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.accent)
                    .child(tool.clone()),
            )
            .child(detail.clone()),
        Live::Text(s) => base.child(s.clone()),
    }
}
