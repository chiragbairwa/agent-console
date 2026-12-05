//! Port of `src/hookserver.ts`: the hook events of the agents change the state of the console.
//! The agent adapter turns the native payload into one `HookEvent`. This module applies it to the
//! registry: status, task, needs, steps, and the queue of messages.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use ac_core::agents::types::{AgentAdapter, GuardDecision, HookEvent};
use ac_core::chatlist::{apply_chat, mark_current, rehome};
use ac_core::guard::is_guarded;
use ac_core::steps as st;
use ac_core::types::{Config, Kind, NeedKind, Status};
use ac_core::workers::{NeedDecision, NewNeed, Registry};
use serde_json::{Value, json};

/// The body of a hook call: the event name, the worker id and the payload of the agent.
#[derive(Clone, Debug)]
pub struct HookBody {
    pub event: String,
    pub id: String,
    pub payload: Value,
}

/// How far the transcript of each worker is read, so each hook call reads only the new lines.
/// The table is global, as in the TS. A new path starts at offset 0.
fn read_to() -> &'static Mutex<HashMap<String, (String, u64)>> {
    static T: OnceLock<Mutex<HashMap<String, (String, u64)>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// The guard wait in milliseconds, as `hookTimeoutSec * 1000` in `0.7.0`. A negative value waits 0 ms.
pub fn hook_timeout_ms(sec: f64) -> u64 {
    let ms = (sec * 1000.0).round();
    if ms > 0.0 { ms as u64 } else { 0 }
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

/// Merge the Markdown checklist lines of new replies into the steps.
fn sync_chat(reg: &Registry, ad: &dyn AgentAdapter, id: &str, path: Option<&str>, working: bool) {
    let Some(path) = path.filter(|p| !p.is_empty()) else {
        return;
    };
    let from = read_to()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .filter(|(p, _)| p == path)
        .map_or(0, |(_, o)| *o);
    // An adapter with no transcript reader returns `None`.
    let Some(r) = ad.chat(path, from) else {
        return;
    };
    read_to()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_string(), (path.to_string(), r.offset));
    for t in &r.texts {
        reg.steps(id, |s| apply_chat(s, &t.text, t.at));
    }
    if working {
        reg.steps(id, |s| mark_current(s, now_ms()));
    }
    reg.steps(id, rehome);
}

/// Collapse white space, trim, and keep the first `n` UTF-16 units.
fn clip(s: &str, n: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut units = 0;
    let mut out = String::new();
    for c in flat.chars() {
        units += c.len_utf16();
        if units > n {
            break;
        }
        out.push(c);
    }
    out
}

fn output(v: Value) -> Value {
    json!({ "output": v })
}

/// Apply one hook event. The reply is `{}` or `{ "output": ... }`.
pub async fn handle_hook(reg: &Registry, cfg: &Config, body: HookBody) -> Value {
    let Some(w) = reg.get(&body.id) else {
        return json!({});
    };
    // A shell box runs no agent. Its hooks are ignored.
    if w.kind == Some(Kind::Shell) {
        return json!({});
    }
    let Some(ad) = reg.adapter(w.agent.as_deref().unwrap_or("claude")) else {
        return json!({});
    };
    let payload = if body.payload.is_null() {
        json!({})
    } else {
        body.payload
    };
    let Some(ev) = ad.hook(&body.event, &payload) else {
        return json!({});
    };
    let id = w.id.as_str();
    // Apply the agent checklist tools to the steps, when the adapter has them.
    let checklist = |now: f64| {
        reg.steps(id, |t| {
            ad.checklist(&ev, t, now).unwrap_or_else(|| t.clone())
        });
    };
    match &ev {
        HookEvent::Start { session_id, .. } => {
            reg.update(id, |w| {
                w.session_id = session_id.clone();
                w.status = Status::Idle;
                w.task = "Ready".into();
            });
            json!({})
        }
        HookEvent::Prompt { text, .. } => {
            reg.set_status(id, Status::Running, Some(&clip(text, 80)));
            reg.steps(id, |t| st::apply_prompt(t, &json!(text), now_ms()));
            json!({})
        }
        HookEvent::ToolStart {
            tool,
            input,
            shell,
            transcript,
        } => {
            let cmd = shell.as_deref().unwrap_or("");
            reg.tool_start(id);
            sync_chat(reg, ad, id, transcript.as_deref(), true);
            let now = now_ms();
            checklist(now);
            reg.steps(id, |t| st::tool_start(t, tool, input, now));
            if !cmd.is_empty() && is_guarded(cmd, &cfg.guard_patterns) {
                let pending = reg.request_need(
                    NewNeed {
                        id: id.to_string(),
                        kind: NeedKind::Guard,
                        text: format!("Allow: {cmd}"),
                    },
                    hook_timeout_ms(cfg.hook_timeout_sec),
                );
                reg.set_status(
                    id,
                    Status::NeedsYou,
                    Some(&format!("Waiting for you: {}", clip(cmd, 80))),
                );
                reg.activity(&format!("{} asks: {}", w.name, clip(cmd, 120)));
                let r = pending.await;
                reg.set_status(
                    id,
                    Status::Running,
                    Some(&format!("Bash: {}", clip(cmd, 80))),
                );
                return match r.decision {
                    NeedDecision::Allow => {
                        reg.activity(&format!("You allowed {}: {}", w.name, clip(cmd, 120)));
                        output(ad.guard_reply(GuardDecision::Allow, None))
                    }
                    NeedDecision::Deny => {
                        reg.activity(&format!("You denied {}: {}", w.name, clip(cmd, 120)));
                        output(ad.guard_reply(GuardDecision::Deny, Some("Denied in Agent Console")))
                    }
                    _ => output(
                        ad.guard_reply(GuardDecision::Ask, Some("No answer in Agent Console")),
                    ),
                };
            }
            let task = if cmd.is_empty() {
                tool.clone()
            } else {
                format!("Bash: {}", clip(cmd, 80))
            };
            reg.set_status(id, Status::Running, Some(&task));
            json!({})
        }
        HookEvent::ToolEnd {
            tool, transcript, ..
        } => {
            // The TS reads the live worker object here, so the status is read again.
            if reg.get(id).is_some_and(|w| w.status == Status::NeedsYou) {
                reg.clear_needs(id, &[NeedKind::Permission]);
                reg.set_status(id, Status::Running, None);
            }
            reg.tool_end(id);
            checklist(now_ms());
            let tool = Some(tool.as_str()).filter(|t| !t.is_empty());
            reg.steps(id, |t| st::tool_end(t, tool, now_ms()));
            sync_chat(reg, ad, id, transcript.as_deref(), true);
            json!({})
        }
        HookEvent::Notice {
            text,
            permission,
            idle,
        } => {
            reg.clear_needs(id, &[NeedKind::Permission, NeedKind::Waiting]);
            if *permission {
                let t = if text.is_empty() {
                    "Permission prompt"
                } else {
                    text
                };
                reg.add_need(NewNeed {
                    id: id.to_string(),
                    kind: NeedKind::Permission,
                    text: t.to_string(),
                });
                reg.set_status(id, Status::NeedsYou, None);
            } else {
                let t = if text.is_empty() {
                    "Waiting for input"
                } else {
                    text
                };
                reg.add_need(NewNeed {
                    id: id.to_string(),
                    kind: NeedKind::Waiting,
                    text: t.to_string(),
                });
                reg.set_status(id, Status::Waiting, None);
                // Only the plain idle prompt is safe to type into. Other notices can be a dialog.
                if *idle {
                    let (reg, id) = (reg.clone(), id.to_string());
                    tokio::spawn(async move {
                        if let Err(e) = reg.flush_queue(&id).await {
                            eprintln!("queue of {id}: {e}");
                        }
                    });
                }
            }
            json!({})
        }
        HookEvent::Stop { transcript } => {
            reg.tool_end(id);
            sync_chat(reg, ad, id, transcript.as_deref(), false);
            reg.steps(id, |t| st::apply_stop(t, now_ms()));
            reg.clear_needs(id, &[NeedKind::Permission, NeedKind::Waiting]);
            reg.set_status(id, Status::Done, None);
            json!({})
        }
        HookEvent::End => {
            reg.clear_needs(id, &[NeedKind::Permission, NeedKind::Waiting]);
            reg.set_status(id, Status::Stopped, Some("Session ended"));
            json!({})
        }
    }
}
