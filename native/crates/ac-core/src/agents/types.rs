//! Port of `src/agents/types.ts`: the shapes that all agent adapters share.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chatlist::TranscriptText;
use crate::steps::StepTrack;
use crate::types::{Template, Worker};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCaps {
    /// The status dot and the task line come from hooks.
    pub hooks: bool,
    /// PreToolUse can wait for Allow or Deny.
    pub guard: bool,
    /// The agent can use the console tools.
    pub mcp: bool,
    /// A restart can resume the same conversation.
    pub resume: bool,
    /// The Flow view gets real steps. Else it shows one step for each prompt.
    pub steps: bool,
    /// Import Sessions can find outside sessions.
    pub import: bool,
    /// The agent can sit in the advisor or reviewer seat.
    pub advisor: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptionKind {
    Select,
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionField {
    pub key: String,
    pub label: String,
    pub kind: OptionKind,
    /// The choices for a select field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    /// Shown as "(config)" when the value comes from the agent's own config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// A check that tells if a session has a local transcript.
pub type HasTranscript = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Clone)]
pub struct LaunchInput {
    pub w: Worker,
    /// The session folder.
    pub dir: String,
    /// The session folder on a remote host. Only the Claude adapter uses it.
    pub file_dir: Option<String>,
    pub url: String,
    pub token: String,
    /// The rules for an advisor or a reviewer.
    pub rules: Option<String>,
    pub resume: bool,
    pub template: Option<Template>,
    pub options: BTreeMap<String, String>,
    /// The command that starts the agent.
    pub bin: Vec<String>,
    /// The OTEL attributes that the console inherits.
    pub inherited_otel_attrs: Option<String>,
    /// How long the console waits for a guard answer, in seconds. Fractions are permitted.
    pub hook_timeout_sec: Option<f64>,
    /// True when the session has a local transcript (resume). Default: a search in the Claude projects folder.
    pub has_transcript: Option<HasTranscript>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub cmd: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// One event shape for the hook server. Each adapter maps its native payload to this.
/// The JSON form has the tag "t", as in TypeScript. An optional field with no value is left out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum HookEvent {
    #[serde(rename_all = "camelCase")]
    Start {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<String>,
    },
    Prompt {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<String>,
    },
    ToolStart {
        tool: String,
        #[serde(default)]
        input: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<String>,
    },
    ToolEnd {
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<String>,
    },
    /// permission: a permission prompt is on screen.
    /// idle: the input prompt is ready, so the queue can flush.
    Notice {
        text: String,
        permission: bool,
        idle: bool,
    },
    Stop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<String>,
    },
    End,
}

/// The decision of the guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardDecision {
    Allow,
    Deny,
    Ask,
}

impl GuardDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            GuardDecision::Allow => "allow",
            GuardDecision::Deny => "deny",
            GuardDecision::Ask => "ask",
        }
    }
}

/// The assistant texts that are new, and the offset to use for the next read.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatRead {
    pub texts: Vec<TranscriptText>,
    pub offset: u64,
}

pub trait AgentAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn icon(&self) -> &'static str;
    fn color(&self) -> &'static str;
    fn bin(&self) -> &'static str;
    /// Doctor reports an error, not a warning, when the bin is missing.
    fn required(&self) -> bool {
        false
    }
    /// Added to the doctor message when the bin is missing.
    fn install_hint(&self) -> Option<&'static str> {
        None
    }
    fn caps(&self) -> AgentCaps;
    fn options(&self) -> Vec<OptionField>;
    /// Write the session files. Return the command.
    fn launch(&self, i: &LaunchInput) -> Result<Launch>;
    fn hook(&self, event: &str, payload: &Value) -> Option<HookEvent>;
    /// The answer that the hook command prints for a guard decision, in the format of this agent.
    fn guard_reply(&self, d: GuardDecision, reason: Option<&str>) -> Value;
    /// Apply the checklist tool calls of the agent to the steps.
    /// `None` means that the agent has no checklist tools.
    fn checklist(&self, _ev: &HookEvent, _track: &StepTrack, _now: f64) -> Option<StepTrack> {
        None
    }
    /// Read the assistant texts that are new since `from`.
    /// `None` means that the agent has no transcript reader.
    fn chat(&self, _transcript: &str, _from: u64) -> Option<ChatRead> {
        None
    }
    /// Write the role rules in the words of this agent. The default keeps the base text.
    fn rules(&self, _role: crate::types::Role, base: &str) -> String {
        base.to_string()
    }
}
