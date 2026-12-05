//! Port of `src/tools.ts`: the MCP tool calls of the advisor, the reviewer and the workers.
//! Each call is checked against `tools_by_role` first. The texts of the refusals and results are
//! the ones of the TS code.
//!
//! The specs (descriptions and input schemas) live in `src/mcp.ts` in TS. They are here as data
//! (`tool_specs`), in the JSON Schema form that the MCP SDK makes from the zod shapes.

use std::path::Path;

use anyhow::Result;
use serde_json::{Map, Value, json};

use crate::agents::validate_agent;
use crate::external::{Role as MsgRole, last_messages, transcript_path};
use crate::repos::list_repos;
use crate::slug::resolve_name;
use crate::tmux::{CaptureOpts, TmuxApi};
use crate::types::{By, Kind, NeedKind, Role, Worker};
use crate::workers::{
    Delivery, NeedDecision, NewNeed, Registry, SpawnInput, WorktreeInput, session_name,
};

/// The result of a tool call: `{ ok: true, result }` or `{ ok: false, error }` in JSON.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolResult {
    Ok(Value),
    Err(String),
}

impl ToolResult {
    pub fn is_ok(&self) -> bool {
        matches!(self, ToolResult::Ok(_))
    }

    /// The JSON form of the TS `ToolResult`.
    pub fn to_json(&self) -> Value {
        match self {
            ToolResult::Ok(v) => json!({ "ok": true, "result": v }),
            ToolResult::Err(e) => json!({ "ok": false, "error": e }),
        }
    }
}

/// The body of a tool call. `args` is the JSON object of the arguments, or `None`.
#[derive(Clone, Debug)]
pub struct ToolBody {
    pub caller: String,
    pub tool: String,
    pub args: Option<Value>,
}

const ADVISOR_TOOLS: [&str; 10] = [
    "list_workers",
    "read_worker",
    "send_to_worker",
    "spawn_worker",
    "stop_worker",
    "interrupt_worker",
    "connect",
    "disconnect",
    "ask_user",
    "ask_second_opinion",
];
const REVIEWER_TOOLS: [&str; 3] = ["list_workers", "read_worker", "advise"];
const WORKER_TOOLS: [&str; 2] = ["send_message", "list_connections"];

/// The one table of tools for each role. Every call is checked against it first.
pub fn tools_by_role(role: Role) -> &'static [&'static str] {
    match role {
        Role::Advisor => &ADVISOR_TOOLS,
        Role::Reviewer => &REVIEWER_TOOLS,
        Role::Worker => &WORKER_TOOLS,
    }
}

const CUT_LINK: &str = "The user cut the link between the advisor and the reviewer.";
const SHELL_IN: &str = "shell boxes take input only from you";
const ASK_USER_MS: u64 = 30 * 60 * 1000;

fn ok(v: impl Into<Value>) -> ToolResult {
    ToolResult::Ok(v.into())
}

fn err(s: impl Into<String>) -> ToolResult {
    ToolResult::Err(s.into())
}

// ---------- JavaScript value rules for the arguments ----------

/// JS `String(v)` for a value that is not undefined.
fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if x.is_null() {
                    String::new()
                } else {
                    js_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// JS `String(v ?? '')`.
fn str_or_empty(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

/// JS template text `${v}`: a missing value is "undefined".
fn tpl(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(v) => js_string(v),
    }
}

/// JS truthiness of a value.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(_) => true,
    }
}

/// JS `Number(v)`, with NaN for a value that is not a number.
fn js_number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Some(_) => f64::NAN,
    }
}

/// JS `s.slice(0, n)`: n counts UTF-16 units. A cut never splits a character.
fn slice16(s: &str, n: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for c in s.chars() {
        used += c.len_utf16();
        if used > n {
            break;
        }
        out.push(c);
    }
    out
}

fn queued_note(r: Delivery) -> &'static str {
    if r == Delivery::Queued {
        " (queued)"
    } else {
        ""
    }
}

fn connections_of(reg: &Registry, id: &str) -> Vec<String> {
    reg.links()
        .iter()
        .filter(|l| l.a == id || l.b == id)
        .map(|l| reg.name_of(if l.a == id { &l.b } else { &l.a }))
        .collect()
}

fn find(reg: &Registry, q: Option<&Value>) -> Option<Worker> {
    let ws = reg.workers();
    resolve_name(&str_or_empty(q), &ws).cloned()
}

/// Run one tool call. `tmux` is the local tmux. A worker on another host is read through the registry.
pub async fn handle_tool(reg: &Registry, tmux: &dyn TmuxApi, body: ToolBody) -> ToolResult {
    let Some(caller) = reg.get(&body.caller) else {
        return err(format!("unknown caller {}", body.caller));
    };
    let args = match body.args {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    if !tools_by_role(caller.role).contains(&body.tool.as_str()) {
        let known = [Role::Advisor, Role::Reviewer, Role::Worker]
            .into_iter()
            .any(|r| tools_by_role(r).contains(&body.tool.as_str()));
        return err(if known {
            format!(
                "{} is not allowed for the {}",
                body.tool,
                role_name(caller.role)
            )
        } else {
            format!("unknown tool {}", body.tool)
        });
    }
    match run(reg, tmux, &caller, &body.tool, &args).await {
        Ok(r) => r,
        Err(e) => err(e.to_string()),
    }
}

fn role_name(r: Role) -> &'static str {
    match r {
        Role::Advisor => "advisor",
        Role::Reviewer => "reviewer",
        Role::Worker => "worker",
    }
}

async fn run(
    reg: &Registry,
    tmux: &dyn TmuxApi,
    caller: &Worker,
    tool: &str,
    a: &Map<String, Value>,
) -> Result<ToolResult> {
    Ok(match tool {
        "list_workers" => {
            let needs = reg.needs();
            let list: Vec<Value> = reg
                .workers()
                .iter()
                .filter(|w| w.role == Role::Worker && w.kind != Some(Kind::Shell))
                .map(|w| {
                    let mut o = Map::new();
                    o.insert("id".into(), json!(w.id));
                    o.insert("name".into(), json!(w.name));
                    o.insert("kind".into(), json!(w.kind.unwrap_or(Kind::Tmux)));
                    o.insert(
                        "agent".into(),
                        json!(w.agent.as_deref().unwrap_or("claude")),
                    );
                    o.insert("repo".into(), json!(w.repo));
                    o.insert("cwd".into(), json!(w.cwd));
                    // An unset value is left out, as JSON.stringify leaves out undefined.
                    if let Some(b) = &w.branch {
                        o.insert("branch".into(), json!(b));
                    }
                    o.insert("status".into(), json!(w.status));
                    o.insert("task".into(), json!(w.task));
                    o.insert("connections".into(), json!(connections_of(reg, &w.id)));
                    let ns: Vec<String> = needs
                        .iter()
                        .filter(|n| n.id == w.id)
                        .map(|n| format!("{}: {}", need_kind(n.kind), n.text))
                        .collect();
                    o.insert("needs".into(), json!(ns));
                    Value::Object(o)
                })
                .collect();
            ok(list)
        }
        "read_worker" => {
            let Some(w) = find(reg, a.get("id")) else {
                return Ok(err(format!("no worker {}", tpl(a.get("id")))));
            };
            if w.kind == Some(Kind::Shell) {
                return Ok(err("shell boxes are private to you"));
            }
            if w.kind == Some(Kind::Linked) {
                let path = transcript_path(&w.cwd, w.session_id.as_deref().unwrap_or(""));
                let msgs = last_messages(Path::new(&path), 12);
                let text = msgs
                    .iter()
                    .map(|m| {
                        format!(
                            "{}: {}",
                            if m.role == MsgRole::User {
                                "USER"
                            } else {
                                "CLAUDE"
                            },
                            slice16(&m.text, 600)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                return Ok(ok(if text.is_empty() {
                    "(no transcript yet)".to_string()
                } else {
                    text
                }));
            }
            let n = js_number(a.get("lines"));
            // `Number(a.lines) || 80`, then `Math.min(.., 500)`. A negative value cannot be a line count: it is 0.
            let n = if n.is_nan() || n == 0.0 {
                80.0
            } else {
                n.min(500.0)
            };
            let opts = CaptureOpts {
                escapes: false,
                lines: Some(n.max(0.0) as usize),
            };
            let remote = w
                .host
                .as_deref()
                .is_some_and(|h| !h.is_empty() && h != "local");
            let screen = if remote {
                reg.tmux_of(&w.id)?
                    .capture(&session_name(&w.id), opts)
                    .await?
            } else {
                tmux.capture(&session_name(&w.id), opts).await?
            };
            ok(screen)
        }
        "send_to_worker" => {
            let Some(w) = find(reg, a.get("id")) else {
                return Ok(err(format!("no worker {}", tpl(a.get("id")))));
            };
            if w.role == Role::Advisor {
                return Ok(err("The advisor is not a worker."));
            }
            if w.role == Role::Reviewer {
                return Ok(err("The reviewer is not a worker. Use ask_second_opinion."));
            }
            if w.kind == Some(Kind::Linked) {
                return Ok(err(format!(
                    "{} is a linked session outside the console. Use your SendMessage tool with to: \"{}\" to message it.",
                    w.name, w.name
                )));
            }
            if w.kind == Some(Kind::Shell) {
                return Ok(err(SHELL_IN));
            }
            if !reg.linked("advisor", &w.id) && !reg.connect("advisor", &w.id, By::Advisor) {
                return Ok(err(format!(
                    "The link to {} was cut by the user. Ask the user with ask_user.",
                    w.name
                )));
            }
            let text = str_or_empty(a.get("text"));
            let r = reg.deliver("advisor", &w.id, &text).await?;
            reg.activity(&format!(
                "Advisor → {}: {}{}",
                w.name,
                slice16(&text, 80),
                queued_note(r)
            ));
            ok(r.as_str())
        }
        "spawn_worker" => {
            let want = tpl(a.get("repo")).to_lowercase();
            let by_name = list_repos(&reg.config().roots)
                .into_iter()
                .find(|r| r.name.to_lowercase() == want);
            let repo = match &by_name {
                Some(r) => r.path.clone(),
                None => str_or_empty(a.get("repo")),
            };
            if !Path::new(&repo).exists() {
                return Ok(err(format!("repo not found: {}", tpl(a.get("repo")))));
            }
            let agent = match a.get("agent") {
                None => reg.config().default_worker_agent,
                Some(v) => Some(js_string(v)),
            };
            let v = validate_agent(agent.as_deref(), a.get("options"))?;
            let mut input = SpawnInput::new(
                if truthy(a.get("name")) {
                    js_string(&a["name"])
                } else {
                    by_name
                        .as_ref()
                        .map(|r| r.name.clone())
                        .unwrap_or_else(|| "Worker".into())
                },
                repo,
            );
            input.agent = v.agent;
            input.options = Some(v.options);
            if truthy(a.get("worktree_branch")) {
                input.worktree = Some(WorktreeInput {
                    branch: js_string(&a["worktree_branch"]),
                    base: truthy(a.get("worktree_base")).then(|| js_string(&a["worktree_base"])),
                    existing: false,
                });
            }
            input.template = match a.get("template") {
                None | Some(Value::Null) => None,
                Some(v) => Some(js_string(v)),
            };
            let w = reg.spawn(input).await?;
            ok(json!({ "id": w.id, "name": w.name, "cwd": w.cwd }))
        }
        "stop_worker" => {
            let Some(w) = find(reg, a.get("id")) else {
                return Ok(err(format!("no worker {}", tpl(a.get("id")))));
            };
            reg.stop(&w.id).await?;
            ok("stopped")
        }
        "interrupt_worker" => {
            let Some(w) = find(reg, a.get("id")) else {
                return Ok(err(format!("no worker {}", tpl(a.get("id")))));
            };
            if w.kind == Some(Kind::Shell) {
                return Ok(err(SHELL_IN));
            }
            reg.interrupt(&w.id).await?;
            ok("interrupted")
        }
        "connect" => {
            let (Some(x), Some(y)) = (find(reg, a.get("a")), find(reg, a.get("b"))) else {
                return Ok(err("unknown worker"));
            };
            if x.kind == Some(Kind::Shell) || y.kind == Some(Kind::Shell) {
                return Ok(err(SHELL_IN));
            }
            // The reviewer links only to the advisor: tell this refusal apart from a cut by the user.
            if (x.role == Role::Reviewer && y.role != Role::Advisor)
                || (y.role == Role::Reviewer && x.role != Role::Advisor)
            {
                return Ok(err("the reviewer links only to the advisor"));
            }
            if reg.connect(&x.id, &y.id, By::Advisor) {
                ok("connected")
            } else {
                err(format!("{} ↔ {} was cut by the user", x.name, y.name))
            }
        }
        "disconnect" => {
            let (Some(x), Some(y)) = (find(reg, a.get("a")), find(reg, a.get("b"))) else {
                return Ok(err("unknown worker"));
            };
            reg.disconnect(&x.id, &y.id);
            ok("disconnected")
        }
        "ask_user" => {
            let r = reg
                .request_need(
                    NewNeed {
                        id: caller.id.clone(),
                        kind: NeedKind::Question,
                        text: str_or_empty(a.get("question")),
                    },
                    ASK_USER_MS,
                )
                .await;
            ok(match r.decision {
                NeedDecision::Answer => r.text.unwrap_or_default(),
                NeedDecision::Timeout => "(no answer)".to_string(),
                d => format!("({})", d.as_str()),
            })
        }
        "advise" => {
            let text = str_or_empty(a.get("text"));
            let Some(lead) = reg.workers().into_iter().find(|w| w.role == Role::Advisor) else {
                return Ok(err("There is no advisor."));
            };
            if !reg.linked(&lead.id, &caller.id) {
                return Ok(err(CUT_LINK));
            }
            let r = reg.deliver(&caller.id, &lead.id, &text).await?;
            reg.activity(&format!(
                "{} → {}: {}{}",
                caller.name,
                reg.name_of("advisor"),
                slice16(&text, 80),
                queued_note(r)
            ));
            ok(r.as_str())
        }
        "ask_second_opinion" => {
            let Some(rv) = reg.reviewer() else {
                return Ok(err(
                    "No reviewer. The user can add one in the advisor menu.",
                ));
            };
            if !reg.linked(&caller.id, &rv.id) {
                return Ok(err(CUT_LINK));
            }
            let text = str_or_empty(a.get("text"));
            let r = reg.deliver(&caller.id, &rv.id, &text).await?;
            reg.activity(&format!(
                "{} → {}: {}{}",
                caller.name,
                rv.name,
                slice16(&text, 80),
                queued_note(r)
            ));
            ok(if r == Delivery::Queued {
                "asked (queued)"
            } else {
                "asked"
            })
        }
        "send_message" => {
            let Some(to) = find(reg, a.get("to")) else {
                return Ok(err(format!("no worker {}", tpl(a.get("to")))));
            };
            if to.kind == Some(Kind::Shell) {
                return Ok(err(SHELL_IN));
            }
            if !reg.linked(&caller.id, &to.id) {
                return Ok(err(format!(
                    "You are not connected to {}; ask the advisor to connect you.",
                    to.name
                )));
            }
            let text = str_or_empty(a.get("text"));
            let r = reg.deliver(&caller.id, &to.id, &text).await?;
            reg.activity(&format!(
                "{} → {}: {}",
                caller.name,
                to.name,
                slice16(&text, 80)
            ));
            ok(r.as_str())
        }
        "list_connections" => {
            let list: Vec<Value> = reg
                .links()
                .iter()
                .filter(|l| l.a == caller.id || l.b == caller.id)
                .filter_map(|l| {
                    let other = if l.a == caller.id { &l.b } else { &l.a };
                    let w = reg.get(other);
                    (w.as_ref().and_then(|w| w.kind) != Some(Kind::Shell)).then(|| {
                        json!({
                            "name": reg.name_of(w.as_ref().map(|w| w.id.as_str()).unwrap_or("")),
                            "host": w.and_then(|w| w.host).unwrap_or_else(|| "local".into()),
                        })
                    })
                })
                .collect();
            ok(list)
        }
        _ => err(format!("unknown tool {tool}")),
    })
}

fn need_kind(k: NeedKind) -> &'static str {
    match k {
        NeedKind::Guard => "guard",
        NeedKind::Permission => "permission",
        NeedKind::Waiting => "waiting",
        NeedKind::Question => "question",
    }
}

// ---------- tool specs ----------

/// The name, description and input schema of one tool. `input` is the JSON Schema of the arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input: Value,
}

/// The kind of one property in a spec.
enum P {
    Str,
    Int,
    Rec,
}

/// The schema of an object with `(name, kind, required)` properties, as the zod conversion writes it.
fn schema(props: &[(&str, P, bool)]) -> Value {
    let mut p = Map::new();
    let mut required = vec![];
    for (name, kind, req) in props {
        p.insert(
            (*name).into(),
            match kind {
                P::Str => json!({ "type": "string" }),
                P::Int => json!({ "type": "integer" }),
                P::Rec => json!({ "type": "object", "additionalProperties": { "type": "string" } }),
            },
        );
        if *req {
            required.push(*name);
        }
    }
    let mut o = Map::new();
    o.insert("type".into(), json!("object"));
    o.insert("properties".into(), Value::Object(p));
    if !required.is_empty() {
        o.insert("required".into(), json!(required));
    }
    o.insert("additionalProperties".into(), json!(false));
    Value::Object(o)
}

fn spec(name: &'static str, description: &'static str, props: &[(&str, P, bool)]) -> ToolSpec {
    ToolSpec {
        name,
        description,
        input: schema(props),
    }
}

fn advisor_specs() -> Vec<ToolSpec> {
    use P::*;
    vec![
        spec(
            "list_workers",
            "List all workers with status, task, repo, connections and open needs.",
            &[],
        ),
        spec(
            "read_worker",
            "Read the last lines of a worker terminal screen.",
            &[("id", Str, true), ("lines", Int, false)],
        ),
        spec(
            "send_to_worker",
            "Type a message or task into a worker. It waits in a queue if the worker is busy with the user.",
            &[("id", Str, true), ("text", Str, true)],
        ),
        spec(
            "spawn_worker",
            "Start a new worker (agent: claude by default, or codex) in a repo (name or path), optionally in a new git worktree branch cut from worktree_base (default: the current branch).",
            &[
                ("name", Str, true),
                ("repo", Str, true),
                ("worktree_branch", Str, false),
                ("worktree_base", Str, false),
                ("template", Str, false),
                ("agent", Str, false),
                ("options", Rec, false),
            ],
        ),
        spec(
            "stop_worker",
            "Stop a worker session.",
            &[("id", Str, true)],
        ),
        spec(
            "interrupt_worker",
            "Interrupt what a worker is doing (Escape).",
            &[("id", Str, true)],
        ),
        spec(
            "connect",
            "Let two workers message each other.",
            &[("a", Str, true), ("b", Str, true)],
        ),
        spec(
            "disconnect",
            "Remove the link between two sessions.",
            &[("a", Str, true), ("b", Str, true)],
        ),
        spec(
            "ask_user",
            "Ask the user a question in the console and wait for the answer.",
            &[("question", Str, true)],
        ),
        spec(
            "ask_second_opinion",
            "Ask the reviewer for a second opinion. The answer comes later as a message from the reviewer.",
            &[("text", Str, true)],
        ),
    ]
}

/// The tool specs of one role, in the order of `tools_by_role`.
pub fn tool_specs(role: Role) -> Vec<ToolSpec> {
    use P::*;
    match role {
        Role::Advisor => advisor_specs(),
        Role::Worker => vec![
            spec(
                "send_message",
                "Send a message to a connected session (by name). Only works when the advisor connected you.",
                &[("to", Str, true), ("text", Str, true)],
            ),
            spec(
                "list_connections",
                "List the sessions you may message, each with its name and the host it runs on (\"local\" for this computer).",
                &[],
            ),
        ],
        Role::Reviewer => {
            let adv = advisor_specs();
            vec![
                adv[0].clone(),
                adv[1].clone(),
                spec(
                    "advise",
                    "Send advice to the lead advisor. You cannot give orders to workers.",
                    &[("text", Str, true)],
                ),
            ]
        }
    }
}
