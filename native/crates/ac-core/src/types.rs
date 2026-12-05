//! Port of `src/types.ts`. The JSON form is the same as the TypeScript one:
//! camelCase names, and an optional field that has no value is left out
//! (`state.json` of a 0.7.0 user reads and writes back the same).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::steps::StepTrack;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Advisor,
    Reviewer,
    Worker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Running,
    NeedsYou,
    Waiting,
    Done,
    Idle,
    Stopped,
}

/// "tmux" (default), "linked" (a session outside the console) or "shell".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Tmux,
    Linked,
    Shell,
}

pub type Map = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worker {
    pub id: String,
    pub name: String,
    pub role: Role,
    pub cwd: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// The agent id. `None` means claude.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The conversation id of the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The last conversation id of each agent that held this seat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sessions: Option<Map>,
    /// The agent options from Add Worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Map>,
    pub status: Status,
    #[serde(default)]
    pub task: String,
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_input_at: Option<f64>,
    /// The outer size of the box in world pixels. `None` = the default size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// The id of the host. `None` or "local" = this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// A remote machine that the console reaches over SSH.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub ssh: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_connect: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconnect: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_sleep: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    Advisor,
    You,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub a: String,
    pub b: String,
    pub by: By,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NeedKind {
    Guard,
    Permission,
    Waiting,
    Question,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Need {
    pub nid: String,
    pub id: String,
    pub kind: NeedKind,
    pub text: String,
    pub created_at: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub at: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub name: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub roots: Vec<String>,
    pub port: u16,
    pub guard_patterns: Vec<String>,
    pub templates: Vec<Template>,
    pub advisor_cwd: String,
    /// Seconds. Fractions are permitted, as in `0.7.0`.
    pub hook_timeout_sec: f64,
    /// Minutes between status checks sent to the advisor; 0 turns them off.
    pub advisor_digest_min: f64,
    /// Default options for each agent id. Worker options win.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<BTreeMap<String, Map>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_worker_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisor_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<Vec<Host>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub workers: Vec<Worker>,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub cut: Vec<String>,
    #[serde(default)]
    pub activity: Vec<Activity>,
    /// Steps per worker id, from the hooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<BTreeMap<String, StepTrack>>,
}

/// The state of an SSH link (`LinkState` in `src/ssh.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkState {
    Down,
    Connecting,
    Up,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum StateEvent {
    Snapshot {
        state: State,
        needs: Vec<Need>,
        queued: BTreeMap<String, u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    Worker {
        worker: Worker,
    },
    Removed {
        id: String,
    },
    Links {
        links: Vec<Link>,
        cut: Vec<String>,
    },
    Needs {
        needs: Vec<Need>,
    },
    Pulse {
        from: String,
        to: String,
    },
    Activity {
        item: Activity,
    },
    Queued {
        id: String,
        count: u32,
    },
    Steps {
        id: String,
        track: StepTrack,
    },
    Host {
        id: String,
        state: LinkState,
        #[serde(default, rename = "latencyMs", skip_serializing_if = "Option::is_none")]
        latency_ms: Option<u64>,
        #[serde(default, rename = "lastError", skip_serializing_if = "Option::is_none")]
        last_error: Option<String>,
    },
}
