//! Port of `src/hook.ts` (the `agent-console hook` command): the client side of a Claude Code hook.
//! It never blocks the agent when the console is gone. The HTTP call is a parameter.

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};

use crate::guard::is_guarded;
use crate::store::Store;

const QUICK_MS: u64 = 2000;

/// The request that `run_hook` sends to the console: a POST of JSON to `url`.
/// The sender sets the header `content-type: application/json` and `x-ac-token`.
#[derive(Clone, Debug, PartialEq)]
pub struct HookRequest {
    pub url: String,
    pub token: String,
    pub body: Value,
}

/// The answer of the console. `body` is `None` when the body is not JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct HookResponse {
    pub status: u16,
    pub body: Option<Value>,
}

impl HookResponse {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

fn ask(reason: &str) -> String {
    json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "ask",
        "permissionDecisionReason": reason,
    } })
    .to_string()
}

/// The extra guard patterns of the user, so the client treats them like the server does (review C1).
fn config_guards(store: &Store) -> Vec<String> {
    store.load_config().guard_patterns
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// Client side of a Claude Code hook, with the guard patterns of the user in `guards`.
/// `post` sends the request. A guarded call may wait for the user; any other call must be quick.
pub async fn run_hook_with<F, Fut>(
    event: &str,
    stdin: &str,
    env: &HashMap<String, String>,
    guards: &[String],
    post: F,
) -> String
where
    F: FnOnce(HookRequest) -> Fut,
    Fut: Future<Output = Result<HookResponse, String>>,
{
    let Some(url) = env.get("AC_URL").filter(|u| !u.is_empty()) else {
        return String::new();
    };
    let payload = serde_json::from_str::<Value>(stdin)
        .ok()
        .unwrap_or_else(|| json!({}));
    let guarded = event == "PreToolUse"
        && payload.get("tool_name").and_then(Value::as_str) == Some("Bash")
        && is_guarded(
            &payload
                .get("tool_input")
                .and_then(|i| i.get("command"))
                .filter(|c| !c.is_null())
                .map(|c| match c {
                    Value::String(s) => s.clone(),
                    o => o.to_string(),
                })
                .unwrap_or_default(),
            guards,
        );
    let req = HookRequest {
        url: format!("{url}/api/hook"),
        token: env.get("AC_TOKEN").cloned().unwrap_or_default(),
        body: json!({
            "event": event,
            "id": env.get("AC_ID").cloned().unwrap_or_default(),
            "payload": payload,
        }),
    };
    let sent = if guarded {
        post(req).await
    } else {
        match tokio::time::timeout(Duration::from_millis(QUICK_MS), post(req)).await {
            Ok(r) => r,
            Err(_) => Err("timeout".to_string()),
        }
    };
    match sent {
        Err(_) => {
            if guarded {
                ask("Agent Console is not running")
            } else {
                String::new()
            }
        }
        Ok(res) if !res.ok() => {
            if guarded {
                ask(&format!("Agent Console answered {}", res.status))
            } else {
                String::new()
            }
        }
        Ok(res) => match res.body.as_ref().and_then(|b| b.get("output")) {
            Some(o) if truthy(o) => o.to_string(),
            _ => String::new(),
        },
    }
}

/// Like `run_hook_with`. The guard patterns come from the config in `store`.
pub async fn run_hook_in<F, Fut>(
    store: &Store,
    event: &str,
    stdin: &str,
    env: &HashMap<String, String>,
    post: F,
) -> String
where
    F: FnOnce(HookRequest) -> Fut,
    Fut: Future<Output = Result<HookResponse, String>>,
{
    // The config is read only for a PreToolUse call, as the guard check is the only user of it.
    let guards = if event == "PreToolUse" && env.get("AC_URL").is_some_and(|u| !u.is_empty()) {
        config_guards(store)
    } else {
        Vec::new()
    };
    run_hook_with(event, stdin, env, &guards, post).await
}

/// Like `run_hook_in`, with the config folder from `AC_CONFIG_DIR`.
pub async fn run_hook<F, Fut>(
    event: &str,
    stdin: &str,
    env: &HashMap<String, String>,
    post: F,
) -> String
where
    F: FnOnce(HookRequest) -> Fut,
    Fut: Future<Output = Result<HookResponse, String>>,
{
    run_hook_in(&Store::from_env(), event, stdin, env, post).await
}
