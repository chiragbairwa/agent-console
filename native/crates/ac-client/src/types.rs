//! Serde types that match `src/types.ts`. Unknown fields are ignored, so a newer
//! server does not break an older app.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Advisor,
    Reviewer,
    Worker,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Running,
    NeedsYou,
    Waiting,
    Done,
    Idle,
    Stopped,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worker {
    pub id: String,
    pub name: String,
    pub role: Role,
    pub cwd: String,
    pub repo: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub last_sessions: Option<HashMap<String, String>>,
    #[serde(default)]
    pub options: Option<HashMap<String, String>>,
    pub status: Status,
    #[serde(default)]
    pub task: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub last_user_input_at: Option<f64>,
    #[serde(default)]
    pub w: Option<f64>,
    #[serde(default)]
    pub h: Option<f64>,
    /// "tmux" (default), "linked" or "shell".
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub host: Option<String>,
}

impl Worker {
    pub fn is_linked(&self) -> bool {
        self.kind.as_deref() == Some("linked")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub color: Option<String>,
    pub ssh: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub jump: Option<String>,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub tunnel_port: Option<u16>,
    #[serde(default)]
    pub auto_connect: Option<bool>,
    #[serde(default)]
    pub reconnect: Option<bool>,
    #[serde(default)]
    pub warn_sleep: Option<bool>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub a: String,
    pub b: String,
    /// "advisor" or "you".
    pub by: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NeedKind {
    Guard,
    Permission,
    Waiting,
    Question,
    #[serde(other)]
    Unknown,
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
    /// The step track of each worker. Kept as raw JSON in this phase.
    #[serde(default)]
    pub steps: Option<HashMap<String, serde_json::Value>>,
}

/// The body of the `snapshot` event and of `GET /api/state`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub state: State,
    #[serde(default)]
    pub needs: Vec<Need>,
    #[serde(default)]
    pub queued: HashMap<String, u32>,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum StateEvent {
    Snapshot(Snapshot),
    Worker {
        worker: Worker,
    },
    Removed {
        id: String,
    },
    Links {
        links: Vec<Link>,
        #[serde(default)]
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
        track: serde_json::Value,
    },
    Host {
        id: String,
        /// "down", "connecting", "up" or "error".
        state: String,
        #[serde(default, rename = "latencyMs")]
        latency_ms: Option<u32>,
        #[serde(default, rename = "lastError")]
        last_error: Option<String>,
    },
    /// An event that this app does not know yet.
    #[serde(other)]
    Unknown,
}
