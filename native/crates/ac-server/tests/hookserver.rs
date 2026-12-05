//! Port of `tests/hookserver.test.ts` (20 tests), and the hook part of the shell box test of
//! `tests/workers.test.ts`.
//!
//! Rulings:
//! - Every test runs with a paused Tokio clock. A `Bun.sleep(n)` is a `tokio::time::sleep(n)`.
//! - The tests that wait for the timeout use `hookTimeoutSec` 1 s; the paused clock makes them
//!   instant. One test uses a fraction (review #16).
//! - The transcript timestamp is a fixed ISO date (the test checks the steps, not the time).
//! - The events of the registry come from `subscribe()` instead of `addEventListener`.

use std::io::Write;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ac_core::fakes::FakeTmux;
use ac_core::steps::{Source, StepStatus};
use ac_core::store::Store;
use ac_core::types::{Config, Kind, NeedKind, StateEvent, Status};
use ac_core::workers::{NeedDecision, Registry, RegistryOpts, SpawnInput};
use ac_server::hookserver::{HookBody, handle_hook};
use serde_json::{Value, json};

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
    cfg: Config,
    tmux: Arc<FakeTmux>,
    _dir: tempfile::TempDir,
}

async fn setup() -> Ctx {
    init_env();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let mut cfg = store.load_config();
    cfg.hook_timeout_sec = 1.0;
    let tmux = Arc::new(FakeTmux::new());
    let mut o = RegistryOpts::new(vec!["/b".into()], "u", "t").start_ok();
    o.inherited_otel_attrs = Some(String::new());
    o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
    o.store = Some(store);
    let reg = Registry::local(tmux.as_api(), cfg.clone(), o);
    reg.spawn(SpawnInput::new("Nova", "/r/s")).await.unwrap();
    Ctx {
        reg,
        cfg,
        tmux,
        _dir: dir,
    }
}

impl Ctx {
    async fn hook(&self, event: &str, payload: Value) -> Value {
        handle_hook(
            &self.reg,
            &self.cfg,
            HookBody {
                event: event.into(),
                id: "nova".into(),
                payload,
            },
        )
        .await
    }
    fn status(&self) -> Status {
        self.reg.get("nova").unwrap().status
    }
    fn task(&self) -> String {
        self.reg.get("nova").unwrap().task
    }
    fn need_kinds(&self) -> Vec<NeedKind> {
        self.reg.needs().iter().map(|n| n.kind).collect()
    }
    fn sent_texts(&self) -> Vec<String> {
        self.tmux
            .of("sendText")
            .iter()
            .map(|c| c.args[1].as_str().unwrap().to_string())
            .collect()
    }
}

fn bash(command: &str) -> Value {
    json!({ "tool_name": "Bash", "tool_input": { "command": command } })
}

async fn ms(n: u64) {
    tokio::time::sleep(Duration::from_millis(n)).await;
}

fn ask_output(reason: &str) -> Value {
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": reason } })
}

#[tokio::test(start_paused = true)]
async fn handle_hook_session_start_stores_the_claude_session_id() {
    let c = setup().await;
    c.hook("SessionStart", json!({ "session_id": "abc" })).await;
    assert_eq!(
        c.reg.get("nova").unwrap().session_id.as_deref(),
        Some("abc")
    );
    assert_eq!((c.status(), c.task().as_str()), (Status::Idle, "Ready"));
}

#[tokio::test(start_paused = true)]
async fn handle_hook_user_prompt_submit_running_with_the_prompt_as_task() {
    let c = setup().await;
    c.hook("UserPromptSubmit", json!({ "prompt": "x".repeat(100) }))
        .await;
    assert_eq!(c.status(), Status::Running);
    assert_eq!(c.task(), "x".repeat(80));
}

#[tokio::test(start_paused = true)]
async fn handle_hook_pre_tool_use_not_guarded_running_with_the_tool_as_task() {
    let c = setup().await;
    assert_eq!(c.hook("PreToolUse", bash("ls -la")).await, json!({}));
    assert_eq!(c.status(), Status::Running);
    assert_eq!(c.task(), "Bash: ls -la");
    c.hook(
        "PreToolUse",
        json!({ "tool_name": "Edit", "tool_input": {} }),
    )
    .await;
    assert_eq!(c.task(), "Edit");
}

#[tokio::test(start_paused = true)]
async fn handle_hook_notification_about_permission_needs_you_other_waiting() {
    let c = setup().await;
    c.hook(
        "Notification",
        json!({ "message": "Claude needs your permission to use Bash" }),
    )
    .await;
    assert_eq!(c.status(), Status::NeedsYou);
    assert_eq!(c.need_kinds(), vec![NeedKind::Permission]);
    c.hook(
        "Notification",
        json!({ "message": "Claude is waiting for your input" }),
    )
    .await;
    assert_eq!(c.status(), Status::Waiting);
    assert_eq!(c.need_kinds(), vec![NeedKind::Waiting]);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_flow_view_todo_write_and_tool_calls_build_the_steps_and_emit_them() {
    let c = setup().await;
    let mut rx = c.reg.subscribe();
    c.hook(
        "PreToolUse",
        json!({ "tool_name": "TodoWrite", "tool_input": { "todos": [
            { "content": "Read", "status": "completed", "activeForm": "Reading" },
            { "content": "Fix", "status": "in_progress", "activeForm": "Fixing" }] } }),
    )
    .await;
    c.hook("PreToolUse", bash("bun test")).await;
    let t = c.reg.steps_of("nova");
    let st: Vec<_> = t.steps.iter().map(|s| s.status).collect();
    assert_eq!(st, vec![StepStatus::Completed, StepStatus::InProgress]);
    let calls: Vec<_> = t.steps[1]
        .tools
        .iter()
        .map(|x| (x.tool.as_str(), x.detail.as_str(), x.end))
        .collect();
    assert_eq!(calls, vec![("Bash", "bun test", None)]);
    c.hook("PostToolUse", bash("bun test")).await;
    let t = c.reg.steps_of("nova");
    assert!(t.steps[1].tools[0].end.is_some());
    let mut got_steps = false;
    while let Ok(e) = rx.try_recv() {
        got_steps |= matches!(e, StateEvent::Steps { .. });
    }
    assert!(got_steps);
    assert_eq!(c.reg.state().steps.unwrap()["nova"].steps.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_flow_view_task_create_takes_its_id_from_the_response_task_update_moves_it() {
    let c = setup().await;
    c.hook(
        "PostToolUse",
        json!({ "tool_name": "TaskCreate", "tool_input": { "subject": "Fix" }, "tool_response": "Task #4 created successfully: Fix" }),
    )
    .await;
    c.hook(
        "PreToolUse",
        json!({ "tool_name": "TaskUpdate", "tool_input": { "taskId": "4", "status": "in_progress" } }),
    )
    .await;
    let steps = c.reg.steps_of("nova").steps;
    assert_eq!(steps.len(), 1);
    assert_eq!(
        (
            steps[0].key.as_str(),
            steps[0].text.as_str(),
            steps[0].status
        ),
        ("4", "Fix", StepStatus::InProgress)
    );
}

fn asst(text: &str) -> String {
    let mut s = json!({ "type": "assistant", "timestamp": "2026-11-30T10:00:00.000Z",
        "message": { "content": [{ "type": "text", "text": text }] } })
    .to_string();
    s.push('\n');
    s
}

#[tokio::test(start_paused = true)]
async fn handle_hook_flow_view_a_markdown_checklist_in_the_transcript_becomes_the_steps() {
    let c = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("t.jsonl");
    std::fs::write(&f, asst("- [ ] 1. Read\n- [ ] 2. Fix")).unwrap();
    let fp = f.to_str().unwrap();
    let mut p = bash("ls");
    p["transcript_path"] = json!(fp);
    c.hook("PreToolUse", p).await;
    let t = c.reg.steps_of("nova");
    assert_eq!(t.source, Source::Chat);
    let st: Vec<_> = t.steps.iter().map(|s| s.status).collect();
    assert_eq!(st, vec![StepStatus::InProgress, StepStatus::Pending]);
    let d: Vec<_> = t.steps[0].tools.iter().map(|x| x.detail.as_str()).collect();
    assert_eq!(d, vec!["ls"]);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&f)
        .unwrap()
        .write_all(asst("- [x] 1. Read → 3 files").as_bytes())
        .unwrap();
    c.hook("Stop", json!({ "transcript_path": fp })).await;
    let t = c.reg.steps_of("nova");
    assert_eq!(t.steps[0].status, StepStatus::Completed);
    assert_eq!(t.steps[0].note.as_deref(), Some("3 files"));
}

#[tokio::test(start_paused = true)]
async fn handle_hook_flow_view_removing_a_worker_drops_its_steps() {
    let c = setup().await;
    c.hook("UserPromptSubmit", json!({ "prompt": "go" })).await;
    assert_eq!(c.reg.steps_of("nova").steps.len(), 1);
    c.reg.remove("nova", None).await.unwrap();
    assert!(c.reg.state().steps.is_none_or(|m| !m.contains_key("nova")));
}

#[tokio::test(start_paused = true)]
async fn handle_hook_i2_pre_tool_use_marks_a_tool_in_flight_post_tool_use_ends_it_and_flushes() {
    let c = setup().await;
    c.hook("PreToolUse", bash("ls")).await;
    assert_eq!(
        c.reg
            .deliver("advisor", "nova", "hi")
            .await
            .unwrap()
            .as_str(),
        "queued"
    );
    c.hook("PostToolUse", bash("ls")).await;
    ms(10).await;
    assert_eq!(c.sent_texts(), vec!["[from advisor] hi"]);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_i2_an_idle_input_notification_flushes_another_dialog_notification_does_not() {
    let c = setup().await;
    c.hook(
        "Notification",
        json!({ "message": "Claude needs your approval for the plan" }),
    )
    .await;
    // 'waiting' is not busy by itself ...
    assert_eq!(
        c.reg
            .deliver("advisor", "nova", "q")
            .await
            .unwrap()
            .as_str(),
        "sent"
    );
    c.tmux.calls.lock().unwrap().clear();
    c.reg.set_status("nova", Status::NeedsYou, None);
    c.reg.deliver("advisor", "nova", "later").await.unwrap();
    c.hook(
        "Notification",
        json!({ "message": "Claude needs your approval for the plan" }),
    )
    .await;
    ms(10).await;
    // ... but a dialog notification must not flush the queue
    assert_eq!(c.sent_texts().len(), 0);
    c.hook(
        "Notification",
        json!({ "message": "Claude is waiting for your input" }),
    )
    .await;
    ms(10).await;
    assert_eq!(c.sent_texts(), vec!["[from advisor] later"]);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_stop_done_and_clears_permission_waiting_needs() {
    let c = setup().await;
    c.hook(
        "Notification",
        json!({ "message": "needs your permission" }),
    )
    .await;
    c.hook("Stop", json!({})).await;
    assert_eq!(c.status(), Status::Done);
    assert!(c.reg.needs().is_empty());
}

#[tokio::test(start_paused = true)]
async fn handle_hook_session_end_stopped() {
    let c = setup().await;
    c.hook("SessionEnd", json!({})).await;
    assert_eq!(c.status(), Status::Stopped);
    assert_eq!(c.task(), "Session ended");
}

#[tokio::test(start_paused = true)]
async fn handle_hook_guarded_pre_tool_use_waits_for_allow() {
    let mut c = setup().await;
    c.cfg.hook_timeout_sec = 5.0;
    let c = Arc::new(c);
    let c2 = c.clone();
    let p = tokio::spawn(async move { c2.hook("PreToolUse", bash("git push origin main")).await });
    ms(5).await;
    let need = c.reg.needs()[0].clone();
    assert_eq!(need.kind, NeedKind::Guard);
    assert_eq!(need.text, "Allow: git push origin main");
    assert_eq!(need.id, "nova");
    assert_eq!(c.status(), Status::NeedsYou);
    c.reg.resolve_need(&need.nid, NeedDecision::Allow, None);
    assert_eq!(
        p.await.unwrap(),
        json!({ "output": { "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "allow" } } })
    );
    assert_eq!(c.status(), Status::Running);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_guarded_pre_tool_use_returns_deny_with_a_reason() {
    let mut c = setup().await;
    c.cfg.hook_timeout_sec = 5.0;
    let c = Arc::new(c);
    let c2 = c.clone();
    let p = tokio::spawn(async move { c2.hook("PreToolUse", bash("git push")).await });
    ms(5).await;
    let nid = c.reg.needs()[0].nid.clone();
    c.reg.resolve_need(&nid, NeedDecision::Deny, None);
    assert_eq!(
        p.await.unwrap(),
        json!({ "output": { "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": "Denied in Agent Console" } } })
    );
}

#[tokio::test(start_paused = true)]
async fn handle_hook_guarded_pre_tool_use_with_no_answer_ask() {
    let c = setup().await;
    let out = c.hook("PreToolUse", bash("terraform apply")).await;
    assert_eq!(
        out["output"]["hookSpecificOutput"]["permissionDecision"],
        "ask"
    );
    assert!(c.reg.needs().is_empty());
}

#[tokio::test(start_paused = true)]
async fn handle_hook_a_fractional_hook_timeout_sec_waits_that_long_review_16() {
    let mut c = setup().await;
    c.cfg.hook_timeout_sec = 0.25;
    let t0 = tokio::time::Instant::now();
    let out = c.hook("PreToolUse", bash("git push")).await;
    let waited = t0.elapsed();
    assert!(
        waited >= Duration::from_millis(250) && waited < Duration::from_secs(1),
        "waited {waited:?}"
    );
    assert_eq!(
        out["output"]["hookSpecificOutput"]["permissionDecision"],
        "ask"
    );
    assert!(c.reg.needs().is_empty());
}

#[test]
fn hook_timeout_ms_converts_seconds_with_fractions() {
    use ac_server::hookserver::hook_timeout_ms;
    assert_eq!(hook_timeout_ms(590.0), 590_000);
    assert_eq!(hook_timeout_ms(0.25), 250);
    assert_eq!(hook_timeout_ms(-1.0), 0);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_config_guard_patterns_apply() {
    let mut c = setup().await;
    c.cfg.guard_patterns = vec!["\\bnpm publish\\b".into()];
    let out = c.hook("PreToolUse", bash("npm publish")).await;
    assert_eq!(
        out["output"]["hookSpecificOutput"]["permissionDecision"],
        "ask"
    );
}

#[tokio::test(start_paused = true)]
async fn handle_hook_unknown_worker_id_empty_result() {
    let c = setup().await;
    let r = handle_hook(
        &c.reg,
        &c.cfg,
        HookBody {
            event: "Stop".into(),
            id: "nobody".into(),
            payload: json!({}),
        },
    )
    .await;
    assert_eq!(r, json!({}));
}

#[tokio::test(start_paused = true)]
async fn handle_hook_hook_for_a_worker_with_an_unknown_agent_empty_and_no_change() {
    let c = setup().await;
    c.reg.update("nova", |w| w.agent = Some("nope".into()));
    let before = serde_json::to_string(&c.reg.get("nova")).unwrap();
    assert_eq!(
        c.hook("UserPromptSubmit", json!({ "prompt": "x" })).await,
        json!({})
    );
    assert_eq!(serde_json::to_string(&c.reg.get("nova")).unwrap(), before);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_claude_no_answer_keeps_the_terminal_hint_in_the_reason() {
    let c = setup().await;
    let out = c.hook("PreToolUse", bash("terraform apply")).await;
    assert_eq!(
        out["output"],
        ask_output("No answer in Agent Console; asking in the terminal")
    );
}

#[tokio::test(start_paused = true)]
async fn handle_hook_unknown_event_empty_and_no_change() {
    let c = setup().await;
    let before = serde_json::to_string(&c.reg.get("nova")).unwrap();
    assert_eq!(c.hook("PreCompact", json!({})).await, json!({}));
    assert_eq!(serde_json::to_string(&c.reg.get("nova")).unwrap(), before);
}

// ---------- extra rules of the TS that no TS test covers ----------

#[tokio::test(start_paused = true)]
async fn handle_hook_post_tool_use_clears_a_permission_need_and_sets_running() {
    let c = setup().await;
    c.hook(
        "Notification",
        json!({ "message": "needs your permission" }),
    )
    .await;
    assert_eq!(c.status(), Status::NeedsYou);
    c.hook("PostToolUse", bash("ls")).await;
    assert_eq!(c.status(), Status::Running);
    assert!(c.reg.needs().is_empty());
}

#[tokio::test(start_paused = true)]
async fn handle_hook_the_transcript_is_read_from_the_last_offset() {
    let c = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("o.jsonl");
    std::fs::write(&f, asst("- [ ] 1. Read")).unwrap();
    let fp = f.to_str().unwrap();
    let mut p = bash("ls");
    p["transcript_path"] = json!(fp);
    c.hook("PreToolUse", p.clone()).await;
    // The same text is not read again: a new reply with one new line merges in.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&f)
        .unwrap()
        .write_all(asst("- [ ] 2. Fix").as_bytes())
        .unwrap();
    c.hook("PreToolUse", p).await;
    assert_eq!(c.reg.steps_of("nova").steps.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn handle_hook_guard_answer_deny_logs_the_activity() {
    let mut c = setup().await;
    c.cfg.hook_timeout_sec = 5.0;
    let c = Arc::new(c);
    let c2 = c.clone();
    let p = tokio::spawn(async move { c2.hook("PreToolUse", bash("git push")).await });
    ms(5).await;
    let nid = c.reg.needs()[0].nid.clone();
    c.reg.resolve_need(&nid, NeedDecision::Deny, None);
    p.await.unwrap();
    let texts: Vec<_> = c
        .reg
        .state()
        .activity
        .iter()
        .map(|a| a.text.clone())
        .collect();
    assert!(texts.contains(&"Nova asks: git push".to_string()));
    assert!(texts.contains(&"You denied Nova: git push".to_string()));
}

// ---------- the hook part of tests/workers.test.ts "shell box: the digest skips shells and hooks for a shell are ignored" ----------
// The digest part stays in `ac-core/tests/workers.rs`. A shell box needs a remote host there (a private
// fixture of that file). Here the worker `nova` becomes a shell box with `kind = shell`, `Idle`, `Shell`.

#[tokio::test(start_paused = true)]
async fn shell_box_the_digest_skips_shells_and_hooks_for_a_shell_are_ignored() {
    let c = setup().await;
    c.reg.update("nova", |w| {
        w.kind = Some(Kind::Shell);
        w.status = Status::Idle;
        w.task = "Shell".into();
    });
    let before = serde_json::to_string(&c.reg.get("nova")).unwrap();
    for ev in ["UserPromptSubmit", "PreToolUse", "Stop", "SessionEnd"] {
        let r = c
            .hook(ev, json!({ "prompt": "x", "tool_name": "Edit" }))
            .await;
        assert_eq!(r, json!({}));
    }
    let w = c.reg.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Idle, "Shell"));
    assert_eq!(serde_json::to_string(&Some(w)).unwrap(), before);
    assert!(c.reg.needs().is_empty());
}
