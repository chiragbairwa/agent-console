//! Port of `src/steps.ts`: the steps of one session, built from its own
//! checklist and the tool calls that the hooks report. Pure functions.
//! The functions are not ported yet; the types are.

use serde::{Deserialize, Serialize};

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
    StepTrack { source: Source::Prompt, steps: Vec::new(), loose: Vec::new() }
}
