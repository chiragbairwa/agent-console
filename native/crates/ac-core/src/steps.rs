//! Port of `src/steps.ts`: the steps of one session, built from its own
//! checklist and the tool calls that the hooks report. Pure functions.
use std::collections::HashMap;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub at: f64,
    pub tool: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub key: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<f64>,
    #[serde(default)]
    pub tools: Vec<ToolCall>,
}

/// "todo" = TodoWrite / Task tools; "chat" = a Markdown checklist; "prompt" = one step per prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Todo,
    Chat,
    Prompt,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepTrack {
    pub source: Source,
    pub steps: Vec<Step>,
    /// Tool calls that came before any step existed.
    #[serde(default)]
    pub loose: Vec<ToolCall>,
}

impl Default for StepTrack {
    fn default() -> Self {
        empty_track()
    }
}

pub const MAX_STEPS: usize = 40;
pub const MAX_TOOLS: usize = 25;

pub fn empty_track() -> StepTrack {
    StepTrack {
        source: Source::Prompt,
        steps: Vec::new(),
        loose: Vec::new(),
    }
}

const CHECKLIST_TOOLS: [&str; 5] = [
    "TodoWrite",
    "TaskCreate",
    "TaskUpdate",
    "TaskList",
    "TaskGet",
];

/// The text of a JSON value, as `String(x ?? '')` gives it in TypeScript.
fn js_str(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(_)) => String::new(),
        Some(Value::Object(_)) => "[object Object]".to_string(),
        Some(other) => other.to_string(),
    }
}

/// True when TypeScript reads the value as true (`if (x)`).
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        _ => true,
    }
}

/// Collapse white space, trim, and cut to `n` characters.
fn clip_str(s: &str, n: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(n).collect()
}

fn clip(v: Option<&Value>, n: usize) -> String {
    clip_str(&js_str(v), n)
}

/// The last two parts of a path.
fn base(v: Option<&Value>) -> String {
    let s = js_str(v);
    let parts: Vec<&str> = s.split('/').filter(|x| !x.is_empty()).collect();
    parts[parts.len().saturating_sub(2)..].join("/")
}

fn cap_tools(mut t: Vec<ToolCall>) -> Vec<ToolCall> {
    if t.len() > MAX_TOOLS {
        t.drain(..t.len() - MAX_TOOLS);
    }
    t
}

fn cap_steps(mut s: Vec<Step>) -> Vec<Step> {
    if s.len() > MAX_STEPS {
        s.drain(..s.len() - MAX_STEPS);
    }
    s
}

fn as_status(v: Option<&Value>) -> StepStatus {
    match v.and_then(Value::as_str) {
        Some("in_progress") => StepStatus::InProgress,
        Some("completed") => StepStatus::Completed,
        _ => StepStatus::Pending,
    }
}

fn some_nonempty(s: String) -> Option<String> {
    if s.is_empty() { None } else { Some(s) }
}

/// One short line that says what a tool call does.
// Ruling: `serde_json` keeps object keys in sorted order here. The fallback case
// ("first string value") can pick a different key than Bun when keys are not sorted.
pub fn tool_detail(tool: &str, input: &Value) -> String {
    let i = |k: &str| input.get(k);
    let present = |k: &str| i(k).filter(|v| !v.is_null());
    match tool {
        "Bash" => {
            if truthy(i("description")) {
                let c = match present("command") {
                    Some(v) => js_str(Some(v)),
                    None => "undefined".to_string(),
                };
                clip_str(&format!("{c} — {}", js_str(i("description"))), 100)
            } else {
                clip(i("command"), 100)
            }
        }
        "Read" | "Edit" | "Write" | "NotebookEdit" => {
            base(present("file_path").or(i("notebook_path")))
        }
        "Grep" => {
            let path = if truthy(i("path")) {
                format!(" in {}", base(i("path")))
            } else {
                String::new()
            };
            clip_str(&format!("{}{path}", js_str(i("pattern"))), 100)
        }
        "Glob" => clip(i("pattern"), 100),
        "Agent" | "Task" => clip(present("description").or(i("prompt")), 100),
        "WebFetch" => clip(i("url"), 100),
        "WebSearch" => clip(i("query"), 100),
        "Skill" => clip(i("skill"), 100),
        _ => {
            let first = input
                .as_object()
                .and_then(|o| o.values().find(|v| v.is_string()));
            clip(first, 100)
        }
    }
}

/// Move a step to a new status and keep its start and end times true.
fn set_status(s: &Step, next: StepStatus, now: f64) -> Step {
    if s.status == next {
        return s.clone();
    }
    let mut out = s.clone();
    out.status = next;
    match next {
        StepStatus::InProgress => {
            out.started_at.get_or_insert(now);
            out.ended_at = None;
        }
        StepStatus::Completed => {
            out.started_at.get_or_insert(now);
            out.ended_at = Some(now);
        }
        StepStatus::Pending => {
            out.started_at = None;
            out.ended_at = None;
        }
    }
    out
}

/// The first checklist replaces the prompt steps; later lists keep the times of matching items.
fn from_prompt(t: &StepTrack) -> StepTrack {
    if t.source == Source::Todo {
        t.clone()
    } else {
        StepTrack {
            source: Source::Todo,
            steps: Vec::new(),
            loose: t.loose.clone(),
        }
    }
}

fn new_step(key: String, text: String) -> Step {
    Step {
        key,
        text,
        active: None,
        note: None,
        status: StepStatus::Pending,
        started_at: None,
        ended_at: None,
        tools: Vec::new(),
    }
}

/// TodoWrite sends the whole list each time.
pub fn apply_todo_write(t: &StepTrack, todos: &Value, now: f64) -> StepTrack {
    let Some(list) = todos.as_array() else {
        return t.clone();
    };
    let cur = from_prompt(t);
    let old: HashMap<&str, &Step> = cur.steps.iter().map(|s| (s.key.as_str(), s)).collect();
    let steps: Vec<Step> = list
        .iter()
        .map(|x| {
            let key = clip(x.get("content"), 200);
            let prev = old
                .get(key.as_str())
                .map(|s| (*s).clone())
                .unwrap_or_else(|| new_step(key.clone(), key.clone()));
            let mut s = set_status(&prev, as_status(x.get("status")), now);
            s.text = key;
            s.active = some_nonempty(clip(x.get("activeForm"), 100));
            s
        })
        .collect();
    StepTrack {
        steps: cap_steps(steps),
        ..cur
    }
}

/// Task ids are in the response text: "Task #3 created successfully: ...".
pub fn task_id_from(response: &Value) -> Option<String> {
    let s = match response {
        Value::String(s) => s.clone(),
        Value::Null => "\"\"".to_string(),
        other => other.to_string(),
    };
    let created = Regex::new(r"Task #([A-Za-z0-9_]+) created").unwrap();
    if let Some(c) = created.captures(&s) {
        return Some(c[1].to_string());
    }
    let id = Regex::new(r#""id"\s*:\s*"?([A-Za-z0-9_]+)"#).unwrap();
    id.captures(&s).map(|c| c[1].to_string())
}

pub fn apply_task_create(t: &StepTrack, input: &Value, response: &Value) -> StepTrack {
    let cur = from_prompt(t);
    let key = task_id_from(response).unwrap_or_else(|| (cur.steps.len() + 1).to_string());
    let mut step = new_step(key.clone(), clip(input.get("subject"), 200));
    step.active = some_nonempty(clip(input.get("activeForm"), 100));
    let mut steps: Vec<Step> = cur.steps.iter().filter(|s| s.key != key).cloned().collect();
    steps.push(step);
    StepTrack {
        steps: cap_steps(steps),
        ..cur
    }
}

pub fn apply_task_update(t: &StepTrack, input: &Value, now: f64) -> StepTrack {
    let key = js_str(input.get("taskId"));
    if !t.steps.iter().any(|s| s.key == key) {
        return t.clone();
    }
    if input.get("status").and_then(Value::as_str) == Some("deleted") {
        return StepTrack {
            steps: t.steps.iter().filter(|s| s.key != key).cloned().collect(),
            ..t.clone()
        };
    }
    let steps = t
        .steps
        .iter()
        .map(|s| {
            if s.key != key {
                return s.clone();
            }
            let mut n = if truthy(input.get("status")) {
                set_status(s, as_status(input.get("status")), now)
            } else {
                s.clone()
            };
            if truthy(input.get("subject")) {
                n.text = clip(input.get("subject"), 200);
            }
            if truthy(input.get("activeForm")) {
                n.active = Some(clip(input.get("activeForm"), 100));
            }
            n
        })
        .collect();
    StepTrack { steps, ..t.clone() }
}

/// No checklist: each prompt is one step, the one before it is done.
pub fn apply_prompt(t: &StepTrack, prompt: &Value, now: f64) -> StepTrack {
    if t.source != Source::Prompt {
        return t.clone();
    }
    let mut steps: Vec<Step> = t
        .steps
        .iter()
        .map(|s| set_status(s, StepStatus::Completed, s.ended_at.unwrap_or(now)))
        .collect();
    let all = js_str(Some(prompt));
    let text = some_nonempty(clip_str(all.split('\n').next().unwrap_or(""), 120))
        .unwrap_or_else(|| "Prompt".to_string());
    let mut step = new_step(format!("p{now}"), text);
    step.status = StepStatus::InProgress;
    step.started_at = Some(now);
    steps.push(step);
    StepTrack {
        steps: cap_steps(steps),
        ..t.clone()
    }
}

/// The agent stopped: a prompt step is done; a checklist keeps its own state.
pub fn apply_stop(t: &StepTrack, now: f64) -> StepTrack {
    let tracks = close_tools(t, now);
    if tracks.source != Source::Prompt {
        return tracks;
    }
    let steps = tracks
        .steps
        .iter()
        .map(|s| set_status(s, StepStatus::Completed, now))
        .collect();
    StepTrack { steps, ..tracks }
}

/// The step that owns new tool calls: the running one, else the last one that started.
fn owner_index(t: &StepTrack) -> Option<usize> {
    if let Some(i) = t
        .steps
        .iter()
        .position(|s| s.status == StepStatus::InProgress)
    {
        return Some(i);
    }
    t.steps.iter().rposition(|s| s.started_at.is_some())
}

pub fn tool_start(t: &StepTrack, tool: &str, input: &Value, now: f64) -> StepTrack {
    if CHECKLIST_TOOLS.contains(&tool) {
        return t.clone();
    }
    let call = ToolCall {
        at: now,
        tool: tool.to_string(),
        detail: tool_detail(tool, input),
        end: None,
    };
    let mut out = t.clone();
    match owner_index(t) {
        None => {
            out.loose.push(call);
            out.loose = cap_tools(out.loose);
        }
        Some(i) => {
            out.steps[i].tools.push(call);
            out.steps[i].tools = cap_tools(std::mem::take(&mut out.steps[i].tools));
        }
    }
    out
}

/// Close the newest open call of this tool (or any open call when the tool is unknown).
pub fn tool_end(t: &StepTrack, tool: Option<&str>, now: f64) -> StepTrack {
    let tool = tool.filter(|s| !s.is_empty());
    let close = |list: &[ToolCall]| -> Vec<ToolCall> {
        let mut n = list.to_vec();
        if let Some(k) = n
            .iter()
            .rposition(|c| c.end.is_none() && tool.is_none_or(|x| c.tool == x))
        {
            n[k].end = Some(now);
        }
        n
    };
    let mut out = t.clone();
    out.loose = close(&t.loose);
    for s in &mut out.steps {
        if s.tools.iter().any(|c| c.end.is_none()) {
            s.tools = close(&s.tools);
        }
    }
    out
}

fn close_tools(t: &StepTrack, now: f64) -> StepTrack {
    let all = |l: &[ToolCall]| -> Vec<ToolCall> {
        l.iter()
            .map(|c| ToolCall {
                end: c.end.or(Some(now)),
                ..c.clone()
            })
            .collect()
    };
    let mut out = t.clone();
    out.loose = all(&t.loose);
    for s in &mut out.steps {
        s.tools = all(&s.tools);
    }
    out
}
