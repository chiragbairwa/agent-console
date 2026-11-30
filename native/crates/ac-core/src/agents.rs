//! Port of `src/agents/index.ts`: the table of the agent adapters.

pub mod claude;
pub mod codex;
pub mod types;

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde_json::Value;

use crate::types::Worker;
use types::AgentAdapter;

/// The adapters by id, in the order claude, codex.
pub static ADAPTERS: [&dyn AgentAdapter; 2] = [&claude::Claude, &codex::Codex];

/// The adapter with this id, or `None`.
pub fn adapter_by_id(id: &str) -> Option<&'static dyn AgentAdapter> {
    ADAPTERS.iter().copied().find(|a| a.id() == id)
}

/// The ids of all adapters.
pub fn agent_ids() -> Vec<&'static str> {
    ADAPTERS.iter().map(|a| a.id()).collect()
}

/// The result of `validate_agent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidAgent {
    pub agent: Option<String>,
    pub options: BTreeMap<String, String>,
}

fn js_json(v: &Value) -> String {
    v.to_string()
}

/// Check the agent id and the options of a new worker. A missing agent means claude.
pub fn validate_agent(agent: Option<&str>, options: Option<&Value>) -> Result<ValidAgent> {
    if let Some(a) = agent
        && adapter_by_id(a).is_none()
    {
        bail!("unknown agent: {a} (known: {})", agent_ids().join(", "));
    }
    let obj = match options {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => bail!("bad option options: must be an object"),
    };
    let fields = adapter_by_id(agent.unwrap_or("claude"))
        .expect("known agent")
        .options();
    let mut out = BTreeMap::new();
    if let Some(m) = obj {
        for (k, v) in m {
            let f = fields.iter().find(|x| &x.key == k);
            let ok = match (f, v) {
                (Some(f), Value::String(s)) => {
                    f.kind != types::OptionKind::Select
                        || f.choices.as_ref().is_some_and(|c| c.contains(s))
                }
                _ => false,
            };
            if !ok {
                let shown = match v {
                    Value::String(s) => s.clone(),
                    other => js_json(other),
                };
                bail!("bad option {k}: {shown}");
            }
            if let Value::String(s) = v {
                out.insert(k.clone(), s.clone());
            }
        }
    }
    Ok(ValidAgent {
        agent: agent.map(str::to_string),
        options: out,
    })
}

/// Find the adapter of a worker. A missing agent means claude.
pub fn adapter_of(w: &Worker) -> Result<&'static dyn AgentAdapter> {
    let id = w.agent.as_deref().unwrap_or("claude");
    match adapter_by_id(id) {
        Some(a) => Ok(a),
        None => bail!("unknown agent: {id}"),
    }
}
