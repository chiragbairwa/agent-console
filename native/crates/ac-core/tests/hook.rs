//! Tests of `src/hook.ts` (`tests/hook.test.ts`): the client side of a hook, with a fake HTTP call.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac_core::hook::{HookRequest, HookResponse, run_hook, run_hook_in, run_hook_with};
use ac_core::store::Store;
use serde_json::{Value, json};

fn env() -> HashMap<String, String> {
    [
        ("AC_URL", "http://127.0.0.1:1"),
        ("AC_TOKEN", "tok"),
        ("AC_ID", "nova"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn pre(command: &str) -> String {
    json!({ "tool_name": "Bash", "tool_input": { "command": command } }).to_string()
}

type Res = Result<HookResponse, String>;

async fn refused(_r: HookRequest) -> Res {
    Err("ECONNREFUSED".into())
}

async fn hanging(_r: HookRequest) -> Res {
    std::future::pending().await
}

fn json_res(v: Value) -> Res {
    Ok(HookResponse {
        status: 200,
        body: Some(v),
    })
}

fn ask_reason(out: &str) -> (String, String) {
    let v: Value = serde_json::from_str(out).unwrap();
    let h = &v["hookSpecificOutput"];
    (
        h["permissionDecision"].as_str().unwrap().into(),
        h["permissionDecisionReason"].as_str().unwrap_or("").into(),
    )
}

#[tokio::test]
async fn prints_nothing_when_not_started_by_the_console() {
    let out = run_hook("Stop", "{}", &HashMap::new(), |_r| async {
        json_res(json!({}))
    })
    .await;
    assert_eq!(out, "");
}

#[tokio::test]
async fn server_down_and_guarded_pre_tool_use_gives_ask_quickly() {
    let t = Instant::now();
    let out = run_hook_with(
        "PreToolUse",
        &pre("git push origin main"),
        &env(),
        &[],
        refused,
    )
    .await;
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["hookSpecificOutput"],
        json!({ "hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": "Agent Console is not running" })
    );
    assert!(t.elapsed() < Duration::from_millis(2000));
}

#[tokio::test]
async fn server_down_and_other_event_gives_nothing() {
    assert_eq!(run_hook_with("Stop", "{}", &env(), &[], refused).await, "");
    assert_eq!(
        run_hook_with("PreToolUse", &pre("ls"), &env(), &[], refused).await,
        ""
    );
}

#[tokio::test]
async fn a_hanging_server_does_not_block_a_non_guarded_hook_for_more_than_2_5_s() {
    let t = Instant::now();
    assert_eq!(
        run_hook_with("PreToolUse", &pre("ls"), &env(), &[], hanging).await,
        ""
    );
    assert!(t.elapsed() < Duration::from_millis(2500));
}

fn store_with_guards() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.json"),
        json!({ "guardPatterns": ["\\bnpm publish\\b"] }).to_string(),
    )
    .unwrap();
    let s = Store::new(dir.path());
    (dir, s)
}

#[tokio::test]
async fn c1_a_config_guard_pattern_also_gives_ask_when_the_server_is_down() {
    let (_d, store) = store_with_guards();
    let out = run_hook_in(&store, "PreToolUse", &pre("npm publish"), &env(), refused).await;
    assert_eq!(ask_reason(&out).0, "ask");
}

#[tokio::test]
async fn c1_a_config_guarded_command_waits_for_the_server_no_2_s_abort() {
    let (_d, store) = store_with_guards();
    let slow = |_r: HookRequest| async {
        tokio::time::sleep(Duration::from_millis(2600)).await;
        json_res(json!({ "output": { "hookSpecificOutput": { "permissionDecision": "deny" } } }))
    };
    let out = run_hook_in(&store, "PreToolUse", &pre("npm publish"), &env(), slow).await;
    assert_eq!(ask_reason(&out).0, "deny");
}

#[tokio::test]
async fn posts_event_id_and_payload_with_the_token_and_prints_the_output() {
    let seen: Arc<Mutex<Option<HookRequest>>> = Arc::default();
    let s2 = seen.clone();
    let f = move |r: HookRequest| async move {
        *s2.lock().unwrap() = Some(r);
        json_res(json!({ "output": { "hookSpecificOutput": { "permissionDecision": "deny" } } }))
    };
    let out = run_hook_with("PreToolUse", &pre("git push"), &env(), &[], f).await;
    let r = seen.lock().unwrap().clone().unwrap();
    assert_eq!(r.url, "http://127.0.0.1:1/api/hook");
    assert_eq!(r.token, "tok");
    assert_eq!(
        r.body,
        json!({ "event": "PreToolUse", "id": "nova", "payload": { "tool_name": "Bash", "tool_input": { "command": "git push" } } })
    );
    assert_eq!(ask_reason(&out).0, "deny");
}

#[tokio::test]
async fn bad_stdin_json_is_sent_as_an_empty_payload() {
    let body: Arc<Mutex<Value>> = Arc::default();
    let b2 = body.clone();
    let f = move |r: HookRequest| async move {
        *b2.lock().unwrap() = r.body;
        json_res(json!({}))
    };
    assert_eq!(run_hook_with("Stop", "not json", &env(), &[], f).await, "");
    assert_eq!(body.lock().unwrap()["payload"], json!({}));
}

// ---------- extra: the fail-closed rules for an HTTP error ----------

#[tokio::test]
async fn http_error_gives_ask_for_a_guarded_command_and_nothing_else() {
    let err = |_r: HookRequest| async {
        Ok(HookResponse {
            status: 503,
            body: None,
        })
    };
    let out = run_hook_with("PreToolUse", &pre("git push"), &env(), &[], err).await;
    assert_eq!(
        ask_reason(&out),
        ("ask".into(), "Agent Console answered 503".into())
    );
    let err = |_r: HookRequest| async {
        Ok(HookResponse {
            status: 503,
            body: None,
        })
    };
    assert_eq!(
        run_hook_with("PreToolUse", &pre("ls"), &env(), &[], err).await,
        ""
    );
}

#[tokio::test]
async fn an_answer_without_output_gives_nothing() {
    let f = |_r: HookRequest| async { json_res(json!({})) };
    assert_eq!(
        run_hook_with("PreToolUse", &pre("ls"), &env(), &[], f).await,
        ""
    );
}
