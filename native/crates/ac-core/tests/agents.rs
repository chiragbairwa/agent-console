//! Tests of `src/agents/index.ts` and the Claude adapter (`tests/agents.test.ts`, `tests/web-agents.test.ts`).

mod agents_support;

use std::collections::BTreeMap;

use ac_core::agents::claude::Claude;
use ac_core::agents::types::{AgentAdapter, GuardDecision, HookEvent, LaunchInput};
use ac_core::agents::{ADAPTERS, adapter_by_id, adapter_of, validate_agent};
use ac_core::types::{Role, Template};
use agents_support::{config_dir, worker};
use serde_json::{Value, json};

fn input(w: ac_core::types::Worker) -> LaunchInput {
    LaunchInput {
        w,
        dir: String::new(),
        file_dir: None,
        url: "http://x".into(),
        token: "t".into(),
        rules: None,
        resume: false,
        template: None,
        options: BTreeMap::new(),
        bin: vec!["/b".into()],
        inherited_otel_attrs: Some(String::new()),
        hook_timeout_sec: None,
        has_transcript: None,
    }
}

fn claude() -> &'static dyn AgentAdapter {
    adapter_by_id("claude").unwrap()
}

#[test]
fn adapter_of_missing_agent_is_claude() {
    assert_eq!(
        adapter_of(&worker("a", Role::Worker)).unwrap().id(),
        "claude"
    );
}

#[test]
fn adapter_of_unknown_agent_throws() {
    let mut w = worker("a", Role::Worker);
    w.agent = Some("nope".into());
    let e = adapter_of(&w).err().unwrap();
    assert!(e.to_string().contains("unknown agent: nope"));
}

#[test]
fn claude_launch_cmd_starts_with_claude_and_carries_settings_and_mcp_config() {
    config_dir();
    let l = claude()
        .launch(&input(worker("nova", Role::Worker)))
        .unwrap();
    assert_eq!(l.cmd[0], "claude");
    assert!(l.cmd.contains(&"--settings".to_string()));
    assert!(l.cmd.contains(&"--mcp-config".to_string()));
}

#[test]
fn claude_launch_advisor_gets_the_rules() {
    config_dir();
    let mut i = input(worker("advisor", Role::Advisor));
    i.rules = Some("RULES".into());
    let l = claude().launch(&i).unwrap();
    let at = l
        .cmd
        .iter()
        .position(|a| a == "--append-system-prompt")
        .unwrap();
    assert_eq!(l.cmd[at..], ["--append-system-prompt", "RULES"]);
}

fn h(e: &str, p: Value) -> Option<HookEvent> {
    claude().hook(e, &p)
}

#[test]
fn claude_hook_session_start() {
    assert_eq!(
        h(
            "SessionStart",
            json!({ "session_id": "s", "transcript_path": "/t" })
        ),
        Some(HookEvent::Start {
            session_id: Some("s".into()),
            transcript: Some("/t".into())
        })
    );
}

#[test]
fn claude_hook_bash_pre_tool_use_carries_shell() {
    let ev = h(
        "PreToolUse",
        json!({ "tool_name": "Bash", "tool_input": { "command": "ls" } }),
    );
    match ev {
        Some(HookEvent::ToolStart { tool, shell, .. }) => {
            assert_eq!(tool, "Bash");
            assert_eq!(shell.as_deref(), Some("ls"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn claude_hook_edit_pre_tool_use_has_no_shell() {
    match h(
        "PreToolUse",
        json!({ "tool_name": "Edit", "tool_input": {} }),
    ) {
        Some(HookEvent::ToolStart { shell, .. }) => assert_eq!(shell, None),
        other => panic!("{other:?}"),
    }
}

#[test]
fn claude_hook_idle_notice() {
    match h(
        "Notification",
        json!({ "message": "Claude is waiting for your input" }),
    ) {
        Some(HookEvent::Notice {
            idle, permission, ..
        }) => assert!(idle && !permission),
        other => panic!("{other:?}"),
    }
}

#[test]
fn claude_hook_permission_notice() {
    match h(
        "Notification",
        json!({ "message": "Claude needs your permission to use Bash" }),
    ) {
        Some(HookEvent::Notice {
            idle, permission, ..
        }) => assert!(permission && !idle),
        other => panic!("{other:?}"),
    }
}

#[test]
fn claude_hook_unknown_event_is_null() {
    assert_eq!(h("PreCompact", json!({})), None);
}

#[test]
fn claude_guard_reply_deny() {
    assert_eq!(
        claude().guard_reply(GuardDecision::Deny, Some("x")),
        json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": "x" } })
    );
}

#[test]
fn claude_rules_unchanged() {
    assert_eq!(claude().rules(Role::Advisor, "BASE"), "BASE");
}

#[test]
fn contract_every_adapter() {
    config_dir();
    for a in ADAPTERS {
        let c = a.caps();
        if c.guard {
            assert!(c.hooks);
        }
        if c.advisor {
            assert!(c.mcp);
        }
        assert_eq!(a.hook("UnknownEvent", &json!({})), None);
        let mut w = worker("nova", Role::Worker);
        w.agent = Some(a.id().into());
        let l = a.launch(&input(w)).unwrap();
        assert!(!l.cmd.is_empty());
        assert_eq!(l.cmd[0], a.bin());
    }
}

#[test]
fn claude_launch_a_prompt_that_starts_with_dash_stays_after_dashdash() {
    config_dir();
    let mut i = input(worker("nova", Role::Worker));
    i.template = Some(Template {
        name: "p".into(),
        prompt: "--model x".into(),
        permission_mode: None,
    });
    let l = claude().launch(&i).unwrap();
    assert_eq!(l.cmd[l.cmd.len() - 2..], ["--", "--model x"]);
}

// ---------- extra tests for the Rust port (validate_agent has no TypeScript test of its own) ----------

#[test]
fn validate_agent_rules() {
    let v = validate_agent(None, None).unwrap();
    assert_eq!((v.agent, v.options.len()), (None, 0));
    let e = validate_agent(Some("nope"), None)
        .err()
        .unwrap()
        .to_string();
    assert_eq!(e, "unknown agent: nope (known: claude, codex)");
    let ok = validate_agent(
        Some("codex"),
        Some(&json!({ "model": "m", "reasoning": "high" })),
    )
    .unwrap();
    assert_eq!(
        ok.options.get("reasoning").map(String::as_str),
        Some("high")
    );
    let bad = |a: Option<&str>, o: Value| validate_agent(a, Some(&o)).err().unwrap().to_string();
    assert_eq!(
        bad(Some("codex"), json!({ "reasoning": "max" })),
        "bad option reasoning: max"
    );
    assert_eq!(
        bad(Some("codex"), json!({ "model": 5 })),
        "bad option model: 5"
    );
    assert_eq!(bad(None, json!({ "model": "x" })), "bad option model: x");
    assert_eq!(
        bad(None, json!([1])),
        "bad option options: must be an object"
    );
    assert!(validate_agent(None, Some(&Value::Null)).is_ok());
}

#[test]
fn claude_adapter_facts() {
    let c = Claude;
    assert_eq!((c.label(), c.icon(), c.color()), ("Claude", "✻", "#d9773a"));
    assert!(c.required());
    assert_eq!(c.install_hint(), Some("Install Claude Code."));
    assert!(c.options().is_empty());
}

#[test]
fn hook_event_json_uses_the_t_tag() {
    let v = serde_json::to_value(HookEvent::ToolStart {
        tool: "Bash".into(),
        input: json!({}),
        shell: None,
        transcript: None,
    })
    .unwrap();
    assert_eq!(v, json!({ "t": "toolStart", "tool": "Bash", "input": {} }));
}

// ---------- tests/web-agents.test.ts ----------

fn web_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../web")
}

#[test]
fn web_has_no_agent_id_literal() {
    let re = regex::Regex::new(r#"['"`](claude|codex)['"`]"#).unwrap();
    let mut bad = Vec::new();
    for f in std::fs::read_dir(web_dir()).unwrap() {
        let f = f.unwrap();
        let text = std::fs::read_to_string(f.path()).unwrap();
        if re.is_match(&text) {
            bad.push(f.file_name().to_string_lossy().into_owned());
        }
    }
    assert_eq!(bad, Vec::<String>::new());
}

#[test]
fn add_worker_has_the_agent_switch_and_the_option_box() {
    let html = std::fs::read_to_string(web_dir().join("index.html")).unwrap();
    assert!(html.contains("id=\"addAgent\""));
    assert!(html.contains("id=\"addOpts\""));
}
