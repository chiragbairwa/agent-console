//! The step tracks shared by the local and remote clients.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ToolCall {
    pub at: f64,
    pub tool: String,
    pub detail: String,
    pub end: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Todo,
    Chat,
    Prompt,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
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

impl<'de> serde::Deserialize<'de> for Track {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = <Value as serde::Deserialize>::deserialize(d)?;
        parse_track(&raw).ok_or_else(|| serde::de::Error::custom("expected a step track object"))
    }
}
