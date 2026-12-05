//! Port of `tests/mcp.test.ts` (3 tests), and the tests of the JSON-RPC wire shapes.
//!
//! Rulings:
//! - The TS tests start the real `agent-console mcp` process with the SDK client. Here the stdio loop
//!   runs in the test (`run_stdio_io` with in-memory pipes) and the client is a few lines of JSON.
//!   The console API is a small axum server on `127.0.0.1:0`.
//! - The expected wire shapes were taken from the output of the TypeScript SDK (version 1.32.2) on
//!   the same requests, in stateless mode with JSON replies.
//! - The tests use the real clock (the stdio tests use a real local socket).

use std::sync::{Arc, Mutex, OnceLock};

use ac_core::fakes::FakeTmux;
use ac_core::store::Store;
use ac_core::types::Role;
use ac_core::workers::{Registry, RegistryOpts, SpawnInput};
use ac_server::mcp::{
    check_post_headers, handle_mcp_http, handle_mcp_post, http_other_method, run_stdio_io,
};
use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn init_env() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        // SAFETY: this runs one time, before a test reads the variable.
        unsafe { std::env::set_var("AC_CONFIG_DIR", d.path()) };
        d
    });
}

struct Ctx {
    reg: Registry,
    _dir: tempfile::TempDir,
}

/// A registry with the advisor, the reviewer and one worker (Nova).
async fn setup() -> Ctx {
    init_env();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let cfg = store.load_config();
    let tmux = Arc::new(FakeTmux::new());
    let mut o = RegistryOpts::new(vec!["/b".into()], "u", "t").start_ok();
    o.inherited_otel_attrs = Some(String::new());
    o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
    o.store = Some(store);
    let reg = Registry::local(tmux.as_api(), cfg, o);
    let mut a = SpawnInput::new("Advisor", "/r/s");
    a.role = Some(Role::Advisor);
    reg.spawn(a).await.unwrap();
    let mut r = SpawnInput::new("Reviewer", "/r/s");
    r.role = Some(Role::Reviewer);
    reg.spawn(r).await.unwrap();
    reg.spawn(SpawnInput::new("Nova", "/r/s")).await.unwrap();
    Ctx { reg, _dir: dir }
}

fn id_of(role: &str) -> &'static str {
    match role {
        "advisor" => "advisor",
        "reviewer" => "reviewer",
        _ => "nova",
    }
}

/// One POST to `/mcp` of this caller.
async fn rpc(c: &Ctx, role: &str, msg: Value) -> (u16, Vec<(String, String)>, String) {
    let (s, h, b) = handle_mcp_http(&c.reg, id_of(role), msg.to_string().as_bytes()).await;
    (s, h, String::from_utf8(b).unwrap())
}

async fn rpc_json(c: &Ctx, role: &str, msg: Value) -> Value {
    let (s, _, b) = rpc(c, role, msg).await;
    assert_eq!(s, 200, "{b}");
    serde_json::from_str(&b).unwrap()
}

fn names(v: &Value) -> Vec<String> {
    let mut n: Vec<String> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    n.sort();
    n
}

fn list() -> Value {
    json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })
}

fn call(name: &str, args: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": name, "arguments": args } })
}

const SCHEMA: &str = "http://json-schema.org/draft-07/schema#";

// ---------- the stdio helper (the 3 tests of tests/mcp.test.ts) ----------

type Seen = Arc<Mutex<Vec<(Option<String>, Value)>>>;

/// A fake console API: `POST /api/tool` records the token and the body, and answers with `reply`.
async fn fake_api(reply: Value) -> (String, Seen) {
    let seen: Seen = Default::default();
    let app =
        Router::new()
            .route(
                "/api/tool",
                post(
                    |State((seen, reply)): State<(Seen, Value)>,
                     h: HeaderMap,
                     Json(b): Json<Value>| async move {
                        let t = h.get("x-ac-token").map(|v| v.to_str().unwrap().to_string());
                        seen.lock().unwrap().push((t, b));
                        Json(reply)
                    },
                ),
            )
            .with_state((seen.clone(), reply));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, seen)
}

/// A stdio client in memory. It sends lines and reads the answer lines.
struct Stdio {
    to_server: tokio::io::DuplexStream,
    from_server: tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
}

fn start_stdio(url: &str, id: &str, role: Role) -> Stdio {
    let (client_w, server_r) = tokio::io::duplex(64 * 1024);
    let (server_w, client_r) = tokio::io::duplex(64 * 1024);
    let (url, id) = (url.to_string(), id.to_string());
    tokio::spawn(async move {
        run_stdio_io(BufReader::new(server_r), server_w, &url, "t", &id, role).await;
    });
    Stdio {
        to_server: client_w,
        from_server: BufReader::new(client_r).lines(),
    }
}

impl Stdio {
    async fn send(&mut self, v: Value) {
        self.to_server
            .write_all(format!("{v}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn recv(&mut self) -> Value {
        let l = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.from_server.next_line(),
        )
        .await
        .expect("no answer")
        .unwrap()
        .expect("closed");
        serde_json::from_str(&l).unwrap()
    }
}

async fn tool_names(role: &str) -> Vec<String> {
    let r = match role {
        "advisor" => Role::Advisor,
        "reviewer" => Role::Reviewer,
        _ => Role::Worker,
    };
    // The TS test uses `http://127.0.0.1:1`: listing tools never calls the API.
    let mut s = start_stdio(
        "http://127.0.0.1:1",
        if role == "worker" { "nova" } else { role },
        r,
    );
    s.send(list()).await;
    names(&s.recv().await)
}

#[tokio::test]
async fn mcp_server_a_worker_sees_only_its_two_tools() {
    assert_eq!(
        tool_names("worker").await,
        vec!["list_connections", "send_message"]
    );
}

#[tokio::test]
async fn mcp_server_the_advisor_sees_the_advisor_tool_set() {
    assert_eq!(
        tool_names("advisor").await,
        vec![
            "ask_second_opinion",
            "ask_user",
            "connect",
            "disconnect",
            "interrupt_worker",
            "list_workers",
            "read_worker",
            "send_to_worker",
            "spawn_worker",
            "stop_worker"
        ]
    );
}

#[tokio::test]
async fn mcp_server_roles_the_reviewer_sees_exactly_three_tools() {
    assert_eq!(
        tool_names("reviewer").await,
        vec!["advise", "list_workers", "read_worker"]
    );
}

#[tokio::test]
async fn stdio_tools_call_posts_to_the_api_with_the_token_and_returns_text() {
    let (url, seen) = fake_api(json!({ "ok": true, "result": [{ "a": 1 }] })).await;
    let mut s = start_stdio(&url, "advisor", Role::Advisor);
    s.send(call("list_workers", json!({}))).await;
    let r = s.recv().await;
    assert_eq!(
        r,
        json!({ "result": { "content": [{ "type": "text", "text": "[\n  {\n    \"a\": 1\n  }\n]" }], "isError": false }, "jsonrpc": "2.0", "id": 3 })
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].0.as_deref(), Some("t"));
    assert_eq!(
        seen[0].1,
        json!({ "caller": "advisor", "tool": "list_workers", "args": {} })
    );
}

#[tokio::test]
async fn stdio_tools_call_error_reply_is_an_error_text() {
    let (url, _) = fake_api(json!({ "ok": false, "error": "no worker x" })).await;
    let mut s = start_stdio(&url, "advisor", Role::Advisor);
    s.send(call("stop_worker", json!({ "id": "x" }))).await;
    let r = s.recv().await;
    assert_eq!(
        r["result"],
        json!({ "content": [{ "type": "text", "text": "Error: no worker x" }], "isError": true })
    );
}

#[tokio::test]
async fn stdio_tools_call_with_the_api_down_says_not_reachable() {
    let mut s = start_stdio("http://127.0.0.1:1", "advisor", Role::Advisor);
    s.send(call("list_workers", json!({}))).await;
    let r = s.recv().await;
    assert_eq!(r["result"]["isError"], true);
    let t = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(t.starts_with("Agent Console is not reachable: "), "{t}");
}

#[tokio::test]
async fn stdio_notification_gets_no_answer_and_ping_is_answered_after_it() {
    let mut s = start_stdio("http://127.0.0.1:1", "nova", Role::Worker);
    s.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .await;
    s.send(json!({ "jsonrpc": "2.0", "id": "a", "method": "ping" }))
        .await;
    assert_eq!(
        s.recv().await,
        json!({ "result": {}, "jsonrpc": "2.0", "id": "a" })
    );
}

#[tokio::test]
async fn stdio_a_bad_line_is_skipped() {
    let mut s = start_stdio("http://127.0.0.1:1", "nova", Role::Worker);
    s.to_server.write_all(b"not json\n\n").await.unwrap();
    s.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .await;
    assert_eq!(s.recv().await["id"], 1);
}

// ---------- HTTP: the JSON-RPC methods ----------

#[tokio::test]
async fn http_initialize_answers_with_the_server_info_and_echoes_a_known_version() {
    let c = setup().await;
    let (s, h, b) = rpc(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "c", "version": "1" } } }),
    )
    .await;
    assert_eq!(s, 200);
    assert!(
        h.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/json")
    );
    let v: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(
        v,
        json!({ "result": { "protocolVersion": "2025-03-26", "capabilities": { "tools": { "listChanged": true } },
                  "serverInfo": { "name": "agent-console", "version": ac_core::version::VERSION } }, "jsonrpc": "2.0", "id": 1 })
    );
    // The key order is the one of the SDK: result, jsonrpc, id.
    assert!(b.starts_with("{\"result\":{\"protocolVersion\""), "{b}");
}

#[tokio::test]
async fn http_initialize_with_an_unknown_version_answers_the_latest() {
    let c = setup().await;
    let v = rpc_json(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "1999-01-01", "capabilities": {}, "clientInfo": { "name": "c", "version": "1" } } }),
    )
    .await;
    assert_eq!(v["result"]["protocolVersion"], "2025-11-25");
    for old in ["2025-06-18", "2024-11-05"] {
        let v = rpc_json(
            &c,
            "worker",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": old, "capabilities": {}, "clientInfo": { "name": "c", "version": "1" } } }),
        )
        .await;
        assert_eq!(v["result"]["protocolVersion"], old);
    }
}

#[tokio::test]
async fn http_initialize_with_missing_params_is_an_internal_error_with_the_issues() {
    let c = setup().await;
    let v = rpc_json(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {} }),
    )
    .await;
    assert_eq!(v["id"], 0);
    assert_eq!(v["error"]["code"], -32603);
    let issues: Value = serde_json::from_str(v["error"]["message"].as_str().unwrap()).unwrap();
    assert_eq!(
        issues,
        json!([
            { "expected": "string", "code": "invalid_type", "path": ["params", "protocolVersion"], "message": "Invalid input: expected string, received undefined" },
            { "expected": "object", "code": "invalid_type", "path": ["params", "capabilities"], "message": "Invalid input: expected object, received undefined" },
            { "expected": "object", "code": "invalid_type", "path": ["params", "clientInfo"], "message": "Invalid input: expected object, received undefined" }
        ])
    );
}

#[tokio::test]
async fn http_ping_answers_an_empty_result_and_keeps_a_string_id() {
    let c = setup().await;
    let (_, _, b) = rpc(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": "a", "method": "ping" }),
    )
    .await;
    assert_eq!(b, r#"{"result":{},"jsonrpc":"2.0","id":"a"}"#);
}

#[tokio::test]
async fn http_a_notification_gets_202_and_no_body() {
    let c = setup().await;
    let (s, _, b) = rpc(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!((s, b.as_str()), (202, ""));
    let (s, _, b) = rpc(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "method": "tools/list" }),
    )
    .await;
    assert_eq!((s, b.as_str()), (202, ""));
    // A response from the client, and an empty batch, are 202 too.
    let (s, _, _) = rpc(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 1, "result": {} }),
    )
    .await;
    assert_eq!(s, 202);
    let (s, _, _) = rpc(&c, "worker", json!([])).await;
    assert_eq!(s, 202);
}

#[tokio::test]
async fn http_tools_list_worker_has_the_exact_sdk_shape() {
    let c = setup().await;
    let v = rpc_json(&c, "worker", list()).await;
    assert_eq!(
        v,
        json!({ "result": { "tools": [
            { "name": "send_message",
              "description": "Send a message to a connected session (by name). Only works when the advisor connected you.",
              "inputSchema": { "$schema": SCHEMA, "type": "object", "properties": { "to": { "type": "string" }, "text": { "type": "string" } }, "required": ["to", "text"] },
              "execution": { "taskSupport": "forbidden" } },
            { "name": "list_connections",
              "description": "List the sessions you may message, each with its name and the host it runs on (\"local\" for this computer).",
              "inputSchema": { "$schema": SCHEMA, "type": "object", "properties": {} },
              "execution": { "taskSupport": "forbidden" } }
        ] }, "jsonrpc": "2.0", "id": 2 })
    );
}

#[tokio::test]
async fn http_tools_list_advisor_schema_of_spawn_worker_and_read_worker() {
    let c = setup().await;
    let v = rpc_json(&c, "advisor", list()).await;
    assert_eq!(
        names(&v),
        vec![
            "ask_second_opinion",
            "ask_user",
            "connect",
            "disconnect",
            "interrupt_worker",
            "list_workers",
            "read_worker",
            "send_to_worker",
            "spawn_worker",
            "stop_worker"
        ]
    );
    let tools = v["result"]["tools"].as_array().unwrap();
    let by = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap().clone();
    assert_eq!(
        by("read_worker")["inputSchema"],
        json!({ "$schema": SCHEMA, "type": "object",
            "properties": { "id": { "type": "string" }, "lines": { "type": "integer", "minimum": -9007199254740991i64, "maximum": 9007199254740991i64 } },
            "required": ["id"] })
    );
    assert_eq!(
        by("spawn_worker")["inputSchema"],
        json!({ "$schema": SCHEMA, "type": "object",
            "properties": { "name": { "type": "string" }, "repo": { "type": "string" }, "worktree_branch": { "type": "string" },
                "worktree_base": { "type": "string" }, "template": { "type": "string" }, "agent": { "type": "string" },
                "options": { "type": "object", "propertyNames": { "type": "string" }, "additionalProperties": { "type": "string" } } },
            "required": ["name", "repo"] })
    );
    assert_eq!(
        by("list_workers")["inputSchema"],
        json!({ "$schema": SCHEMA, "type": "object", "properties": {} })
    );
    // No `additionalProperties: false` at the top, as the SDK writes it.
    assert!(
        tools
            .iter()
            .all(|t| t["inputSchema"].get("additionalProperties").is_none())
    );
}

#[tokio::test]
async fn http_tools_list_reviewer_has_three_tools_in_order() {
    let c = setup().await;
    let v = rpc_json(&c, "reviewer", list()).await;
    let order: Vec<_> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(order, vec!["list_workers", "read_worker", "advise"]);
}

#[tokio::test]
async fn http_tools_list_accepts_params_with_a_cursor() {
    let c = setup().await;
    let v = rpc_json(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": { "cursor": "x" } }),
    )
    .await;
    assert_eq!(names(&v).len(), 2);
}

#[tokio::test]
async fn http_tools_call_ok_gives_text_content_and_is_error_false() {
    let c = setup().await;
    let v = rpc_json(&c, "worker", call("list_connections", json!({}))).await;
    assert_eq!(v["result"]["isError"], false);
    assert_eq!(v["result"]["content"][0]["type"], "text");
    assert_eq!(v["jsonrpc"], "2.0");
    assert_eq!(v["id"], 3);
    // The text is the JSON of the result with 2 spaces, as `JSON.stringify(x, null, 2)`.
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    let again: Value = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string_pretty(&again).unwrap(), text);
}

#[tokio::test]
async fn http_tools_call_a_string_result_is_returned_as_is() {
    let c = setup().await;
    // `ask_second_opinion` answers with a plain text when no reviewer is wired. Here it is an error text,
    // so use `connect` on two real workers, which answers with a string.
    let v = rpc_json(&c, "advisor", call("read_worker", json!({ "id": "nova" }))).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    assert!(v["result"]["content"][0]["text"].is_string());
}

#[tokio::test]
async fn http_tools_call_a_tool_error_is_is_error_true_with_an_error_prefix() {
    let c = setup().await;
    let v = rpc_json(
        &c,
        "advisor",
        call("stop_worker", json!({ "id": "nobody" })),
    )
    .await;
    assert_eq!(v["result"]["isError"], true);
    let t = v["result"]["content"][0]["text"].as_str().unwrap();
    assert!(t.starts_with("Error: "), "{t}");
}

#[tokio::test]
async fn http_tools_call_invalid_arguments_use_the_zod_texts() {
    let c = setup().await;
    let msg = |v: &Value| {
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let p = "MCP error -32602: Input validation error: Invalid arguments for tool";
    let v = rpc_json(
        &c,
        "advisor",
        call("read_worker", json!({ "id": "x", "lines": "no" })),
    )
    .await;
    assert_eq!(v["result"]["isError"], true);
    assert_eq!(
        msg(&v),
        format!("{p} read_worker: Invalid input: expected number, received string at lines")
    );
    let v = rpc_json(
        &c,
        "advisor",
        call("read_worker", json!({ "id": "x", "lines": 1.5 })),
    )
    .await;
    assert_eq!(
        msg(&v),
        format!("{p} read_worker: Invalid input: expected int, received number at lines")
    );
    let v = rpc_json(&c, "advisor", call("read_worker", json!({ "id": 5 }))).await;
    assert_eq!(
        msg(&v),
        format!("{p} read_worker: Invalid input: expected string, received number at id")
    );
    let v = rpc_json(&c, "advisor", call("spawn_worker", json!({}))).await;
    assert_eq!(
        msg(&v),
        format!(
            "{p} spawn_worker: Invalid input: expected string, received undefined at name\nInvalid input: expected string, received undefined at repo"
        )
    );
    let v = rpc_json(
        &c,
        "advisor",
        call(
            "spawn_worker",
            json!({ "name": "a", "repo": "b", "options": { "a": 1 } }),
        ),
    )
    .await;
    assert_eq!(
        msg(&v),
        format!("{p} spawn_worker: Invalid input: expected string, received number at options.a")
    );
    let v = rpc_json(
        &c,
        "advisor",
        call(
            "spawn_worker",
            json!({ "name": "a", "repo": "b", "options": [] }),
        ),
    )
    .await;
    assert_eq!(
        msg(&v),
        format!("{p} spawn_worker: Invalid input: expected record, received array at options")
    );
    // A missing `arguments` is `{}`.
    let v = rpc_json(&c, "advisor", json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "stop_worker" } })).await;
    assert_eq!(
        msg(&v),
        format!("{p} stop_worker: Invalid input: expected string, received undefined at id")
    );
}

#[tokio::test]
async fn http_tools_call_extra_arguments_are_ignored_and_a_tool_of_another_role_is_not_found() {
    let c = setup().await;
    let v = rpc_json(
        &c,
        "advisor",
        call("stop_worker", json!({ "id": "nobody", "extra": 1 })),
    )
    .await;
    assert_eq!(v["result"]["isError"], true);
    let v = rpc_json(
        &c,
        "advisor",
        call("send_message", json!({ "to": "a", "text": "b" })),
    )
    .await;
    assert_eq!(
        v["result"],
        json!({ "content": [{ "type": "text", "text": "MCP error -32602: Tool send_message not found" }], "isError": true })
    );
    let v = rpc_json(&c, "worker", call("nope", json!({}))).await;
    assert_eq!(
        v["result"]["content"][0]["text"],
        "MCP error -32602: Tool nope not found"
    );
}

#[tokio::test]
async fn http_tools_call_with_bad_params_is_an_internal_error_with_the_issues() {
    let c = setup().await;
    let v = rpc_json(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call" }),
    )
    .await;
    assert_eq!(v["error"]["code"], -32603);
    assert_eq!(
        v["error"]["message"],
        "[\n  {\n    \"expected\": \"object\",\n    \"code\": \"invalid_type\",\n    \"path\": [\n      \"params\"\n    ],\n    \"message\": \"Invalid input: expected object, received undefined\"\n  }\n]"
    );
    let v = rpc_json(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {} }),
    )
    .await;
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("expected string, received undefined")
    );
    let v = rpc_json(&c, "worker", json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "list_connections", "arguments": "x" } })).await;
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Invalid input: expected record, received string")
    );
}

#[tokio::test]
async fn http_an_unknown_method_is_method_not_found() {
    let c = setup().await;
    let (_, _, b) = rpc(
        &c,
        "worker",
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }),
    )
    .await;
    assert_eq!(
        b,
        r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"Method not found"}}"#
    );
}

#[tokio::test]
async fn http_a_batch_answers_the_requests_only() {
    let c = setup().await;
    let (s, _, b) = rpc(
        &c,
        "worker",
        json!([{ "jsonrpc": "2.0", "id": 5, "method": "ping" }, { "jsonrpc": "2.0", "method": "notifications/initialized" }, { "jsonrpc": "2.0", "id": 6, "method": "ping" }]),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        b,
        r#"[{"result":{},"jsonrpc":"2.0","id":5},{"result":{},"jsonrpc":"2.0","id":6}]"#
    );
    let (_, _, b) = rpc(&c, "worker", json!([{ "jsonrpc": "2.0", "method": "notifications/initialized" }, { "jsonrpc": "2.0", "id": 9, "method": "ping" }])).await;
    assert_eq!(b, r#"{"result":{},"jsonrpc":"2.0","id":9}"#);
}

#[tokio::test]
async fn http_bad_input_gets_a_400_with_a_json_rpc_error() {
    let c = setup().await;
    let (s, h, b) = handle_mcp_http(&c.reg, "nova", b"{bad").await;
    assert_eq!(s, 400);
    assert!(
        h.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/json")
    );
    assert_eq!(
        String::from_utf8(b).unwrap(),
        r#"{"jsonrpc":"2.0","error":{"code":-32700,"message":"Parse error: Invalid JSON"},"id":null}"#
    );
    for bad in [
        json!({ "foo": 1 }),
        json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }),
        json!({ "jsonrpc": "1.0", "id": 1, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 1.5, "method": "ping" }),
    ] {
        let (s, _, b) = rpc(&c, "worker", bad).await;
        assert_eq!(s, 400);
        assert_eq!(
            b,
            r#"{"jsonrpc":"2.0","error":{"code":-32700,"message":"Parse error: Invalid JSON-RPC message"},"id":null}"#
        );
    }
}

#[tokio::test]
async fn http_two_initialize_requests_in_one_batch_are_refused() {
    let c = setup().await;
    let init = |id| json!({ "jsonrpc": "2.0", "id": id, "method": "initialize", "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "c", "version": "1" } } });
    let (s, _, b) = rpc(&c, "worker", json!([init(1), init(2)])).await;
    assert_eq!(s, 400);
    assert_eq!(
        b,
        r#"{"jsonrpc":"2.0","error":{"code":-32600,"message":"Invalid Request: Only one initialization request is allowed"},"id":null}"#
    );
}

#[tokio::test]
async fn http_an_unknown_caller_gets_404() {
    let c = setup().await;
    let (s, h, b) = handle_mcp_http(&c.reg, "nobody", b"{}").await;
    assert_eq!(s, 404);
    assert!(
        h.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-type")
                && v.starts_with("application/json"))
    );
    assert_eq!(b, br#"{"error":"unknown session (x-ac-id)"}"#);
}

#[tokio::test]
async fn http_header_checks_follow_the_sdk_transport() {
    let ok = check_post_headers(
        Some("application/json, text/event-stream"),
        Some("application/json; charset=utf-8"),
    );
    assert!(ok.is_none());
    assert_eq!(
        check_post_headers(Some("application/json"), Some("application/json"))
            .unwrap()
            .0,
        406
    );
    assert_eq!(
        check_post_headers(None, Some("application/json"))
            .unwrap()
            .0,
        406
    );
    let acc = Some("application/json, text/event-stream");
    assert_eq!(check_post_headers(acc, Some("text/plain")).unwrap().0, 415);
}

fn header_of(h: &[(String, String)], k: &str) -> Option<String> {
    h.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(k))
        .map(|(_, v)| v.clone())
}

/// Review #12: GET and DELETE answer as the stateless SDK transport does.
#[tokio::test]
async fn http_get_and_delete_follow_the_sdk_transport_review_12() {
    let sse = Some("text/event-stream");
    let (s, _, b) = http_other_method("GET", Some("application/json"), None);
    assert_eq!(s, 406);
    assert!(
        String::from_utf8(b)
            .unwrap()
            .contains("Not Acceptable: Client must accept text/event-stream")
    );
    assert_eq!(http_other_method("GET", None, None).0, 406);
    let (s, _, b) = http_other_method("GET", sse, Some("1999-01-01"));
    assert_eq!(s, 400);
    assert!(
        String::from_utf8(b)
            .unwrap()
            .contains("Unsupported protocol version: 1999-01-01")
    );
    let (s, h, b) = http_other_method("GET", sse, Some("2025-06-18"));
    assert_eq!(s, 200);
    assert_eq!(
        header_of(&h, "content-type").as_deref(),
        Some("text/event-stream")
    );
    assert_eq!(
        header_of(&h, "cache-control").as_deref(),
        Some("no-cache, no-transform")
    );
    assert!(b.is_empty());
    assert_eq!(http_other_method("GET", sse, None).0, 200);
    assert_eq!(http_other_method("DELETE", None, None).0, 200);
    assert_eq!(http_other_method("DELETE", None, Some("1999-01-01")).0, 400);
    let (s, h, _) = http_other_method("PUT", sse, None);
    assert_eq!(s, 405);
    assert_eq!(header_of(&h, "allow").as_deref(), Some("GET, POST, DELETE"));
}

fn init_msg(client_info: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client_info } })
}

/// Review #13: `clientInfo` needs a string name and version. The protocol header is checked after the
/// body is decoded, and not for a valid initialize.
#[tokio::test]
async fn http_initialize_schema_and_protocol_header_order_review_13() {
    let c = setup().await;
    let v = rpc_json(&c, "worker", init_msg(json!({}))).await;
    assert_eq!(v["error"]["code"], -32603);
    let issues: Value = serde_json::from_str(v["error"]["message"].as_str().unwrap()).unwrap();
    let paths: Vec<Value> = issues
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].clone())
        .collect();
    assert_eq!(
        paths,
        vec![
            json!(["params", "clientInfo", "name"]),
            json!(["params", "clientInfo", "version"])
        ]
    );

    let bad = Some("1999-01-01");
    let body = |m: Value| m.to_string().into_bytes();
    let good_init = init_msg(json!({ "name": "c", "version": "1" }));
    let (s, _, _) = handle_mcp_post(&c.reg, "nova", &body(good_init), bad).await;
    assert_eq!(s, 200, "a valid initialize skips the protocol check");
    let (s, _, b) = handle_mcp_post(&c.reg, "nova", &body(list()), bad).await;
    assert_eq!(s, 400);
    assert!(
        String::from_utf8(b)
            .unwrap()
            .contains("Unsupported protocol version: 1999-01-01")
    );
    // An initialize that fails the schema is not an initialization: the header check applies.
    let (s, _, _) = handle_mcp_post(&c.reg, "nova", &body(init_msg(json!({}))), bad).await;
    assert_eq!(s, 400);
    // A body that is not JSON fails first.
    let (s, _, b) = handle_mcp_post(&c.reg, "nova", b"{", bad).await;
    assert_eq!(s, 400);
    assert!(String::from_utf8(b).unwrap().contains("-32700"));
    // A known header passes.
    assert_eq!(
        handle_mcp_post(&c.reg, "nova", &body(list()), Some("2025-06-18"))
            .await
            .0,
        200
    );
}

/// Review #14: the requests of a batch run together. Two `ask_user` calls wait at the same time.
#[tokio::test]
async fn http_batch_members_run_together_review_14() {
    let c = Arc::new(setup().await);
    let ask = |id: u32, q: &str| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": "ask_user", "arguments": { "question": q } } })
    };
    let batch = json!([ask(1, "Q1"), ask(2, "Q2")]).to_string();
    let c2 = c.clone();
    let p =
        tokio::spawn(async move { handle_mcp_http(&c2.reg, "advisor", batch.as_bytes()).await });
    let mut needs = vec![];
    for _ in 0..100 {
        needs = c.reg.needs();
        if needs.len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(needs.len(), 2, "both questions wait together: {needs:?}");
    for n in &needs {
        c.reg.resolve_need(
            &n.nid,
            ac_core::workers::NeedDecision::Answer,
            Some(&format!("A-{}", n.text)),
        );
    }
    let (s, _, b) = p.await.unwrap();
    assert_eq!(s, 200);
    let v: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(v[0]["id"], 1);
    assert_eq!(v[0]["result"]["content"][0]["text"], "A-Q1");
    assert_eq!(v[1]["result"]["content"][0]["text"], "A-Q2");
}
