//! Port of `src/mcp.ts`: the MCP server of the console, written by hand (JSON-RPC 2.0), with no SDK.
//! There are two ways in:
//! - HTTP (`handle_mcp_http`): `POST /mcp`, stateless. One request makes one JSON answer.
//! - stdio (`run_stdio`): the old `agent-console mcp` helper. It sends each tool call to the console API.
//!
//! The wire shapes (key order, texts, schemas) are the ones that the TypeScript SDK 1.32.2 writes in
//! stateless mode with JSON replies. Claude Code and Codex read them.

use std::sync::Arc;

use ac_core::tools::{ToolBody, ToolResult, ToolSpec, handle_tool, tool_specs};
use ac_core::types::Role;
use ac_core::version::VERSION;
use ac_core::workers::Registry;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

/// The protocol versions of the SDK. The first one is the latest.
const SUPPORTED_VERSIONS: [&str; 5] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];
const MAX_BATCH: usize = 100;
const SCHEMA_URL: &str = "http://json-schema.org/draft-07/schema#";
/// The status, the headers and the body of an HTTP answer.
pub type HttpReply = (u16, Vec<(String, String)>, Vec<u8>);
const JSON_TYPE: &str = "application/json";

/// What a tool call gives back: the JSON of the TS `ToolReply`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolReply {
    pub ok: bool,
    pub result: Option<Value>,
    pub error: Option<String>,
}

impl From<ToolResult> for ToolReply {
    fn from(r: ToolResult) -> Self {
        match r {
            ToolResult::Ok(v) => ToolReply {
                ok: true,
                result: Some(v),
                error: None,
            },
            ToolResult::Err(e) => ToolReply {
                ok: false,
                result: None,
                error: Some(e),
            },
        }
    }
}

/// Where a tool call goes: into the registry (HTTP), or to the console API (stdio).
enum Backend<'a> {
    Local {
        reg: &'a Registry,
        caller: &'a str,
    },
    Api {
        url: &'a str,
        token: &'a str,
        caller: &'a str,
    },
}

impl Backend<'_> {
    /// Run one tool. `Err` is a text for "the console is not reachable".
    async fn call(&self, tool: &str, args: Value) -> Result<ToolReply, String> {
        match self {
            Backend::Local { reg, caller } => {
                let tmux = reg.local_tmux();
                let body = ToolBody {
                    caller: (*caller).into(),
                    tool: tool.into(),
                    args: Some(args),
                };
                Ok(handle_tool(reg, &*tmux, body).await.into())
            }
            Backend::Api { url, token, caller } => {
                let res = reqwest::Client::new()
                    .post(format!("{url}/api/tool"))
                    .header("x-ac-token", *token)
                    .json(&json!({ "caller": caller, "tool": tool, "args": args }))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                let v: Value = res.json().await.map_err(|e| e.to_string())?;
                Ok(ToolReply {
                    ok: v
                        .get("ok")
                        .is_some_and(|x| !matches!(x, Value::Null | Value::Bool(false))),
                    result: v.get("result").cloned(),
                    error: v.get("error").and_then(Value::as_str).map(String::from),
                })
            }
        }
    }
}

// ---------- JSON-RPC shapes ----------

/// A success answer. The key order is the one of the SDK: result, jsonrpc, id.
fn ok_msg(id: &Value, result: Value) -> Value {
    json!({ "result": result, "jsonrpc": "2.0", "id": id })
}

/// An error answer. The key order is the one of the SDK: jsonrpc, id, error.
fn err_msg(id: &Value, code: i32, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

/// The JavaScript name of the type of a value, as zod writes it in "received ...".
fn received(v: Option<&Value>) -> &'static str {
    match v {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

/// One zod issue: `expected`, `code`, `path`, `message`.
fn issue(expected: &str, path: &[&str], got: Option<&Value>) -> Value {
    json!({ "expected": expected, "code": "invalid_type", "path": path,
        "message": format!("Invalid input: expected {expected}, received {}", received(got)) })
}

/// The `-32603` answer that the SDK gives when the params of a request do not fit: the issues as JSON.
fn issues_msg(id: &Value, issues: Vec<Value>) -> Value {
    let text = serde_json::to_string_pretty(&Value::Array(issues)).unwrap_or_default();
    err_msg(id, -32603, text)
}

fn is_int(n: &serde_json::Number) -> bool {
    n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0)
}

/// A JSON-RPC message, checked as strictly as the SDK does.
enum Msg<'a> {
    Request {
        id: &'a Value,
        method: &'a str,
        params: Option<&'a Map<String, Value>>,
    },
    Notification,
    Response,
}

fn valid_id(v: &Value) -> bool {
    match v {
        Value::String(_) => true,
        Value::Number(n) => is_int(n),
        _ => false,
    }
}

fn only_keys(o: &Map<String, Value>, allowed: &[&str]) -> bool {
    o.keys().all(|k| allowed.contains(&k.as_str()))
}

fn classify(v: &Value) -> Option<Msg<'_>> {
    let o = v.as_object()?;
    if o.get("jsonrpc") != Some(&json!("2.0")) {
        return None;
    }
    if let Some(m) = o.get("method") {
        let method = m.as_str()?;
        let params = match o.get("params") {
            None => None,
            Some(Value::Object(p)) => Some(p),
            Some(_) => return None,
        };
        return match o.get("id") {
            Some(id) if valid_id(id) && only_keys(o, &["jsonrpc", "id", "method", "params"]) => {
                Some(Msg::Request { id, method, params })
            }
            None if only_keys(o, &["jsonrpc", "method", "params"]) => Some(Msg::Notification),
            _ => None,
        };
    }
    let id_ok = o.get("id").is_some_and(valid_id);
    if id_ok
        && o.get("result").is_some_and(Value::is_object)
        && only_keys(o, &["jsonrpc", "id", "result"])
    {
        return Some(Msg::Response);
    }
    let e = o.get("error").and_then(Value::as_object)?;
    let e_ok = e.get("code").and_then(Value::as_i64).is_some()
        && e.get("message").is_some_and(Value::is_string);
    let id_opt = o.get("id").is_none_or(valid_id);
    (e_ok && id_opt && only_keys(o, &["jsonrpc", "id", "error"])).then_some(Msg::Response)
}

// ---------- tool schemas ----------

/// The `inputSchema` as the SDK writes it for a zod shape. ac-core keeps the plain schema of the
/// properties. The SDK adds `$schema`, the limits of an integer and `propertyNames` of a record,
/// and it writes no `additionalProperties` at the top.
fn wire_schema(input: &Value) -> Value {
    let mut out = Map::new();
    out.insert("$schema".into(), json!(SCHEMA_URL));
    out.insert("type".into(), json!("object"));
    let mut props = Map::new();
    if let Some(p) = input.get("properties").and_then(Value::as_object) {
        for (k, v) in p {
            let w = match v.get("type").and_then(Value::as_str) {
                Some("integer") => {
                    json!({ "type": "integer", "minimum": -9007199254740991i64, "maximum": 9007199254740991i64 })
                }
                Some("object") => {
                    json!({ "type": "object", "propertyNames": { "type": "string" }, "additionalProperties": { "type": "string" } })
                }
                _ => v.clone(),
            };
            props.insert(k.clone(), w);
        }
    }
    out.insert("properties".into(), Value::Object(props));
    if let Some(r) = input.get("required") {
        out.insert("required".into(), r.clone());
    }
    Value::Object(out)
}

fn tool_def(s: &ToolSpec) -> Value {
    json!({ "name": s.name, "description": s.description, "inputSchema": wire_schema(&s.input),
        "execution": { "taskSupport": "forbidden" } })
}

/// Check the arguments against the schema of a tool, as zod does. Unknown keys are dropped.
/// `Err` holds the texts of the issues, one for each line.
fn check_args(spec: &ToolSpec, args: &Map<String, Value>) -> Result<Value, String> {
    let required: Vec<&str> = spec
        .input
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut out = Map::new();
    let mut issues: Vec<String> = vec![];
    let props = spec.input.get("properties").and_then(Value::as_object);
    for (k, p) in props.into_iter().flatten() {
        let v = args.get(k);
        let Some(v) = v else {
            if required.contains(&k.as_str()) {
                issues.push(format!(
                    "Invalid input: expected string, received undefined at {k}"
                ));
            }
            continue;
        };
        match p.get("type").and_then(Value::as_str) {
            Some("integer") => match v {
                Value::Number(n) if is_int(n) => {
                    out.insert(k.clone(), v.clone());
                }
                Value::Number(_) => issues.push(format!(
                    "Invalid input: expected int, received number at {k}"
                )),
                _ => issues.push(format!(
                    "Invalid input: expected number, received {} at {k}",
                    received(Some(v))
                )),
            },
            Some("object") => match v {
                Value::Object(m) => {
                    let bad = m.iter().find(|(_, x)| !x.is_string());
                    match bad {
                        None => {
                            out.insert(k.clone(), v.clone());
                        }
                        Some((bk, bv)) => issues.push(format!(
                            "Invalid input: expected string, received {} at {k}.{bk}",
                            received(Some(bv))
                        )),
                    }
                }
                _ => issues.push(format!(
                    "Invalid input: expected record, received {} at {k}",
                    received(Some(v))
                )),
            },
            _ => match v {
                Value::String(_) => {
                    out.insert(k.clone(), v.clone());
                }
                _ => issues.push(format!(
                    "Invalid input: expected string, received {} at {k}",
                    received(Some(v))
                )),
            },
        }
    }
    if issues.is_empty() {
        Ok(Value::Object(out))
    } else {
        Err(issues.join("\n"))
    }
}

/// The result of a tool call, as the TS builds it from a `ToolReply`.
fn tool_result(r: Result<ToolReply, String>) -> Value {
    match r {
        Ok(r) => {
            let text = if r.ok {
                match &r.result {
                    Some(Value::String(s)) => s.clone(),
                    Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
                    None => "null".into(),
                }
            } else {
                format!("Error: {}", r.error.as_deref().unwrap_or("undefined"))
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": !r.ok })
        }
        Err(e) => {
            json!({ "content": [{ "type": "text", "text": format!("Agent Console is not reachable: {e}") }], "isError": true })
        }
    }
}

/// A tool error that the SDK builds itself (unknown tool, bad arguments).
fn tool_error(text: String) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

// ---------- one request ----------

async fn handle_request(
    role: Role,
    be: &Backend<'_>,
    id: &Value,
    method: &str,
    params: Option<&Map<String, Value>>,
) -> Value {
    let p = |k: &str| params.and_then(|p| p.get(k));
    match method {
        "initialize" => {
            let mut issues = vec![];
            if !p("protocolVersion").is_some_and(Value::is_string) {
                issues.push(issue(
                    "string",
                    &["params", "protocolVersion"],
                    p("protocolVersion"),
                ));
            }
            for k in ["capabilities", "clientInfo"] {
                if !p(k).is_some_and(Value::is_object) {
                    issues.push(issue("object", &["params", k], p(k)));
                }
            }
            // The SDK `Implementation` schema: `name` and `version` are strings (review #13).
            if let Some(Value::Object(info)) = p("clientInfo") {
                for k in ["name", "version"] {
                    if !info.get(k).is_some_and(Value::is_string) {
                        issues.push(issue("string", &["params", "clientInfo", k], info.get(k)));
                    }
                }
            }
            if !issues.is_empty() {
                return issues_msg(id, issues);
            }
            let asked = p("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let version = SUPPORTED_VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&SUPPORTED_VERSIONS[0]);
            ok_msg(
                id,
                json!({ "protocolVersion": version, "capabilities": { "tools": { "listChanged": true } },
                "serverInfo": { "name": "agent-console", "version": VERSION } }),
            )
        }
        "ping" => ok_msg(id, json!({})),
        "tools/list" => ok_msg(
            id,
            json!({ "tools": tool_specs(role).iter().map(tool_def).collect::<Vec<_>>() }),
        ),
        "tools/call" => {
            let mut issues = vec![];
            if params.is_none() {
                issues.push(issue("object", &["params"], None));
            } else {
                if !p("name").is_some_and(Value::is_string) {
                    issues.push(issue("string", &["params", "name"], p("name")));
                }
                if let Some(a) = p("arguments")
                    && !a.is_object()
                {
                    issues.push(issue("record", &["params", "arguments"], Some(a)));
                }
            }
            if !issues.is_empty() {
                return issues_msg(id, issues);
            }
            let name = p("name").and_then(Value::as_str).unwrap_or_default();
            let specs = tool_specs(role);
            let Some(spec) = specs.iter().find(|s| s.name == name) else {
                return ok_msg(
                    id,
                    tool_error(format!("MCP error -32602: Tool {name} not found")),
                );
            };
            let empty = Map::new();
            let args = p("arguments").and_then(Value::as_object).unwrap_or(&empty);
            match check_args(spec, args) {
                Err(t) => ok_msg(
                    id,
                    tool_error(format!(
                        "MCP error -32602: Input validation error: Invalid arguments for tool {name}: {t}"
                    )),
                ),
                Ok(args) => ok_msg(id, tool_result(be.call(name, args).await)),
            }
        }
        _ => err_msg(id, -32601, "Method not found"),
    }
}

/// The answers to one message or a batch. `None` means that there is nothing to answer (202).
/// `Err` is a ready HTTP/transport error: (status, code, message).
/// `protocol` is the `mcp-protocol-version` header of an HTTP request (`None` for stdio). As in the
/// SDK, it is checked after the body is decoded, and only when no message is a valid initialize.
async fn process(
    role: Role,
    be: &Backend<'_>,
    body: &Value,
    protocol: Option<&str>,
) -> Result<Option<Value>, (u16, i32, String)> {
    let items: Vec<&Value> = match body {
        Value::Array(a) => {
            if a.len() > MAX_BATCH {
                return Err((
                    400,
                    -32600,
                    "Invalid Request: Batch must not exceed 100 messages".into(),
                ));
            }
            a.iter().collect()
        }
        v => vec![v],
    };
    let mut msgs = vec![];
    for i in items {
        match classify(i) {
            Some(m) => msgs.push(m),
            None => {
                return Err((400, -32700, "Parse error: Invalid JSON-RPC message".into()));
            }
        }
    }
    // The SDK counts a message as initialization only when it fits the whole schema.
    let inits = msgs.iter().filter(|m| is_valid_initialize(m)).count();
    if inits > 0 && msgs.len() > 1 {
        return Err((
            400,
            -32600,
            "Invalid Request: Only one initialization request is allowed".into(),
        ));
    }
    if inits == 0
        && let Some(e) = protocol_error(protocol)
    {
        return Err((400, -32000, e));
    }
    // The SDK starts the handlers of a batch together and waits for all replies (review #14).
    let mut out: Vec<Value> =
        futures_util::future::join_all(msgs.into_iter().filter_map(|m| match m {
            Msg::Request { id, method, params } => {
                Some(handle_request(role, be, id, method, params))
            }
            _ => None,
        }))
        .await;
    Ok(match out.len() {
        0 => None,
        1 => out.pop(),
        _ => Some(Value::Array(out)),
    })
}

/// True for an `initialize` request that passes the SDK `InitializeRequestSchema`.
fn is_valid_initialize(m: &Msg<'_>) -> bool {
    let Msg::Request {
        method: "initialize",
        params: Some(p),
        ..
    } = m
    else {
        return false;
    };
    let info = p.get("clientInfo").and_then(Value::as_object);
    p.get("protocolVersion").is_some_and(Value::is_string)
        && p.get("capabilities").is_some_and(Value::is_object)
        && info.is_some_and(|i| {
            i.get("name").is_some_and(Value::is_string)
                && i.get("version").is_some_and(Value::is_string)
        })
}

/// The message of the SDK `validateProtocolVersion`, or `None` when the header is missing or known.
fn protocol_error(protocol: Option<&str>) -> Option<String> {
    let v = protocol?;
    if SUPPORTED_VERSIONS.contains(&v) {
        return None;
    }
    Some(format!(
        "Bad Request: Unsupported protocol version: {v} (supported versions: {})",
        SUPPORTED_VERSIONS.join(", ")
    ))
}

// ---------- HTTP ----------

/// A JSON-RPC error with a status, as the SDK transport writes it (`id` is null).
pub fn http_error(status: u16, code: i32, message: &str) -> HttpReply {
    let v = json!({ "jsonrpc": "2.0", "error": { "code": code, "message": message }, "id": null });
    (
        status,
        vec![("content-type".into(), JSON_TYPE.into())],
        v.to_string().into_bytes(),
    )
}

/// The checks of the headers of a POST that the SDK transport does before it reads the body.
/// `None` means that the request can go on to `handle_mcp_post`. The protocol version is checked
/// later, after the body is decoded (review #13).
pub fn check_post_headers(accept: Option<&str>, content_type: Option<&str>) -> Option<HttpReply> {
    if !accept.is_some_and(|a| a.contains("application/json") && a.contains("text/event-stream")) {
        return Some(http_error(
            406,
            -32000,
            "Not Acceptable: Client must accept both application/json and text/event-stream",
        ));
    }
    let media = content_type.map(|c| {
        c.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    });
    if media.as_deref() != Some(JSON_TYPE) {
        return Some(http_error(
            415,
            -32000,
            "Unsupported Media Type: Content-Type must be application/json",
        ));
    }
    None
}

/// The answer for a method of `/mcp` other than POST, as the stateless SDK transport gives it
/// (review #12). GET needs `text/event-stream` in Accept (else 406) and a known protocol version
/// (else 400). Then it gets an empty event stream that ends at once: the TS handler closes the
/// server when the request ends. DELETE checks the protocol version, then answers 200.
/// Other methods get 405.
pub fn http_other_method(
    method: &str,
    accept: Option<&str>,
    protocol_version: Option<&str>,
) -> HttpReply {
    if method.eq_ignore_ascii_case("GET") {
        if !accept.is_some_and(|a| a.contains("text/event-stream")) {
            return http_error(
                406,
                -32000,
                "Not Acceptable: Client must accept text/event-stream",
            );
        }
        if let Some(e) = protocol_error(protocol_version) {
            return http_error(400, -32000, &e);
        }
        return (
            200,
            vec![
                ("content-type".into(), "text/event-stream".into()),
                ("cache-control".into(), "no-cache, no-transform".into()),
                ("x-accel-buffering".into(), "no".into()),
            ],
            vec![],
        );
    }
    if method.eq_ignore_ascii_case("DELETE") {
        if let Some(e) = protocol_error(protocol_version) {
            return http_error(400, -32000, &e);
        }
        return (200, vec![], vec![]);
    }
    let v = json!({ "jsonrpc": "2.0", "error": { "code": -32000, "message": "Method not allowed." }, "id": null });
    (
        405,
        vec![
            ("allow".into(), "GET, POST, DELETE".into()),
            ("content-type".into(), JSON_TYPE.into()),
        ],
        v.to_string().into_bytes(),
    )
}

/// MCP over HTTP, served by the console itself. Stateless: nothing is kept between calls.
/// `caller_id` is the `x-ac-id` header; the token was checked before this runs.
/// Returns the status, the headers and the body.
pub async fn handle_mcp_http(reg: &Registry, caller_id: &str, body: &[u8]) -> HttpReply {
    handle_mcp_post(reg, caller_id, body, None).await
}

/// `handle_mcp_http` with the `mcp-protocol-version` header of the request.
pub async fn handle_mcp_post(
    reg: &Registry,
    caller_id: &str,
    body: &[u8],
    protocol_version: Option<&str>,
) -> HttpReply {
    let Some(role) = reg.get(caller_id).map(|w| w.role) else {
        return (
            404,
            vec![(
                "content-type".into(),
                "application/json;charset=utf-8".into(),
            )],
            json!({ "error": "unknown session (x-ac-id)" })
                .to_string()
                .into_bytes(),
        );
    };
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return http_error(400, -32700, "Parse error: Invalid JSON");
    };
    let be = Backend::Local {
        reg,
        caller: caller_id,
    };
    match process(role, &be, &v, protocol_version).await {
        Err((s, c, m)) => http_error(s, c, &m),
        Ok(None) => (202, vec![], vec![]),
        Ok(Some(a)) => (
            200,
            vec![("content-type".into(), JSON_TYPE.into())],
            a.to_string().into_bytes(),
        ),
    }
}

// ---------- stdio ----------

/// Run the stdio loop on any reader and writer: one JSON-RPC message in each line. A line that is not
/// a message is skipped. The loop ends when the reader ends.
pub async fn run_stdio_io<R, W>(reader: R, writer: W, url: &str, token: &str, id: &str, role: Role)
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let out = Arc::new(tokio::sync::Mutex::new(writer));
    let mut tasks = tokio::task::JoinSet::new();
    let mut lines = reader.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        // Drop the finished tasks, so a long session does not keep every record (review #14).
        while tasks.try_join_next().is_some() {}
        let line = line.trim_end_matches('\r');
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        // The SDK reads one message in each line. A batch is not a message.
        if v.is_array() {
            continue;
        }
        let (url, token, id, out) = (
            url.to_string(),
            token.to_string(),
            id.to_string(),
            out.clone(),
        );
        // A request can wait long (ask_user), so each one has its own task.
        tasks.spawn(async move {
            let be = Backend::Api {
                url: &url,
                token: &token,
                caller: &id,
            };
            let Ok(Some(answer)) = process(role, &be, &v, None).await else {
                return;
            };
            let mut w = out.lock().await;
            let _ = w.write_all(format!("{answer}\n").as_bytes()).await;
            let _ = w.flush().await;
        });
    }
    // The input ended. Let the answers that are nearly done go out.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
}

/// The old stdio helper (`agent-console mcp`). It reads stdin until the end. Sessions that started
/// before HTTP MCP still use it.
pub async fn run_stdio(url: &str, token: &str, id: &str, role: Role) {
    run_stdio_io(
        tokio::io::BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        url,
        token,
        id,
        role,
    )
    .await;
}
