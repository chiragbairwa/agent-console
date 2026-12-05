//! Tests of `src/agents/codex.ts` (`tests/codex.test.ts`).

mod agents_support;

use std::collections::BTreeMap;

use ac_core::agents::codex::{CODEX_EVENTS, Codex, codex_pre_tool_use};
use ac_core::agents::types::{AgentAdapter, GuardDecision, HookEvent, LaunchInput};
use ac_core::types::{Role, Template, Worker};
use agents_support::{opts, worker as base_worker};
use serde_json::{Value, json};

/// Stands in for ADVISOR_PROMPT (`src/advisor.ts` is not ported yet): it has lines with SendMessage.
const SAMPLE_PROMPT: &str = "You are the advisor.\n- Some workers are linked. To message one, use your built-in SendMessage tool.\nUse send_to_worker for the others.\n\nSendMessage last line";

fn worker(role: Role) -> Worker {
    let mut w = base_worker("cx", role);
    w.name = "Cx".into();
    w.cwd = "/r/x".into();
    w.repo = "x".into();
    w.agent = Some("codex".into());
    w
}

fn input() -> LaunchInput {
    LaunchInput {
        w: worker(Role::Worker),
        dir: String::new(),
        file_dir: None,
        url: "http://u".into(),
        token: "tok".into(),
        rules: None,
        resume: false,
        template: None,
        options: BTreeMap::new(),
        bin: vec!["codex".into()],
        inherited_otel_attrs: None,
        hook_timeout_sec: None,
        has_transcript: None,
    }
}

fn launch(i: &LaunchInput) -> Vec<String> {
    Codex.launch(i).unwrap().cmd
}

/// The values that follow a `-c` flag.
fn c_values(cmd: &[String]) -> Vec<String> {
    cmd.iter()
        .enumerate()
        .filter(|(k, _)| *k > 0 && cmd[k - 1] == "-c")
        .map(|(_, a)| a.clone())
        .collect()
}

fn tmpl(prompt: &str, mode: Option<&str>) -> Option<Template> {
    Some(Template {
        name: "t".into(),
        prompt: prompt.into(),
        permission_mode: mode.map(Into::into),
    })
}

#[test]
fn launch_flags_first() {
    assert_eq!(
        launch(&input())[..3],
        [
            "codex",
            "--dangerously-bypass-approvals-and-sandbox",
            "--dangerously-bypass-hook-trust"
        ]
    );
}

#[test]
fn launch_env() {
    let env = Codex.launch(&input()).unwrap().env;
    let want: BTreeMap<String, String> = opts(&[
        ("AC_URL", "http://u"),
        ("AC_TOKEN", "tok"),
        ("AC_ID", "cx"),
        ("AC_ROLE", "worker"),
    ]);
    assert_eq!(env, want);
}

#[test]
fn launch_update_check_off_and_mcp_config() {
    let v = c_values(&launch(&input()));
    for want in [
        "check_for_update_on_startup=false",
        "mcp_servers.agent-console.url=\"http://u/mcp\"",
        "mcp_servers.agent-console.env_http_headers={ \"x-ac-token\" = \"AC_TOKEN\", \"x-ac-id\" = \"AC_ID\" }",
        "mcp_servers.agent-console.tool_timeout_sec=1800",
    ] {
        assert!(v.iter().any(|x| x == want), "{want}");
    }
}

#[test]
fn launch_the_token_is_not_on_the_command_line() {
    let l = Codex.launch(&input()).unwrap();
    assert!(
        !l.cmd
            .iter()
            .any(|a| a.contains("tok\"") || a.contains("\"tok"))
    );
    let has_http = l.cmd.iter().any(|a| a.contains("http_headers={"));
    let has_env_http = l.cmd.iter().any(|a| a.contains("env_http_headers"));
    assert_eq!(has_http, has_env_http);
    let joined = l.cmd.join(" ");
    assert!(
        !regex::Regex::new(r"(^|[^_])http_headers")
            .unwrap()
            .is_match(&joined)
    );
    assert_eq!(l.env["AC_TOKEN"], "tok");
}

#[test]
fn launch_one_c_hooks_item_per_event() {
    let hooks: Vec<String> = c_values(&launch(&input()))
        .into_iter()
        .filter(|v| v.starts_with("hooks."))
        .collect();
    assert_eq!(hooks.len(), 5);
    assert_eq!(CODEX_EVENTS.len(), 5);
    for ev in CODEX_EVENTS {
        let item = hooks
            .iter()
            .find(|v| v.starts_with(&format!("hooks.{ev}=")))
            .unwrap();
        if ev == "PreToolUse" {
            assert!(item.contains("timeout=600"));
            assert!(item.contains("--max-time 600"));
        } else {
            assert!(item.contains("timeout=10"));
        }
    }
}

#[test]
fn launch_toml_values_survive_quotes() {
    let weird = "a\"b\\c\nd";
    let mut i = input();
    i.options = opts(&[("model", weird)]);
    let cmd = launch(&i);
    assert!(cmd.contains(&format!("model={}", serde_json::to_string(weird).unwrap())));
}

#[test]
fn launch_no_model_or_reasoning_when_unset() {
    let v = c_values(&launch(&input()));
    assert!(!v.iter().any(|x| x.starts_with("model=")));
    assert!(!v.iter().any(|x| x.starts_with("model_reasoning_effort=")));
}

#[test]
fn launch_model_and_reasoning_when_set() {
    let mut i = input();
    i.options = opts(&[("model", "m1"), ("reasoning", "high")]);
    let v = c_values(&launch(&i));
    assert!(v.contains(&"model=\"m1\"".to_string()));
    assert!(v.contains(&"model_reasoning_effort=\"high\"".to_string()));
}

#[test]
fn launch_resume_id_when_resume_and_session_id() {
    let mut i = input();
    i.resume = true;
    i.w.session_id = Some("sid1".into());
    let cmd = launch(&i);
    assert_eq!(cmd[cmd.len() - 2..], ["resume", "sid1"]);
}

#[test]
fn launch_no_resume_without_session_id_or_without_resume_flag() {
    let mut a = input();
    a.resume = true;
    assert!(!launch(&a).contains(&"resume".to_string()));
    let mut b = input();
    b.w.session_id = Some("s".into());
    assert!(!launch(&b).contains(&"resume".to_string()));
    assert!(!launch(&a).contains(&"--last".to_string()));
}

#[test]
fn launch_rules_only_for_advisor_and_reviewer() {
    let mut i = input();
    i.w = worker(Role::Advisor);
    i.rules = Some("R\"1".into());
    assert!(launch(&i).contains(&format!(
        "developer_instructions={}",
        serde_json::to_string("R\"1").unwrap()
    )));
    i.w = worker(Role::Reviewer);
    i.rules = Some("RV".into());
    assert!(launch(&i).contains(&"developer_instructions=\"RV\"".to_string()));
    let mut wk = input();
    wk.rules = Some("R".into());
    assert!(
        !launch(&wk)
            .iter()
            .any(|a| a.starts_with("developer_instructions="))
    );
}

#[test]
fn launch_template_prompt_is_last() {
    let mut i = input();
    i.resume = true;
    i.w.session_id = Some("s".into());
    i.template = tmpl("do it", Some("plan"));
    let cmd = launch(&i);
    assert_eq!(cmd[cmd.len() - 4..], ["resume", "s", "--", "do it"]);
    assert!(!cmd.contains(&"--permission-mode".to_string()));
}

fn h(e: &str, p: Value) -> Option<HookEvent> {
    Codex.hook(e, &p)
}

#[test]
fn hook_mapping() {
    assert_eq!(
        h(
            "SessionStart",
            json!({ "session_id": "s", "transcript_path": "/t" })
        ),
        Some(HookEvent::Start {
            session_id: Some("s".into()),
            transcript: None
        })
    );
    assert_eq!(
        h("UserPromptSubmit", json!({ "prompt": "hi" })),
        Some(HookEvent::Prompt {
            text: "hi".into(),
            transcript: None
        })
    );
    assert_eq!(
        h(
            "PreToolUse",
            json!({ "tool_name": "Bash", "tool_input": { "command": "ls" } })
        ),
        Some(HookEvent::ToolStart {
            tool: "Bash".into(),
            input: json!({ "command": "ls" }),
            shell: Some("ls".into()),
            transcript: None
        })
    );
    assert_eq!(
        h(
            "PreToolUse",
            json!({ "tool_name": "mcp__agent_console__list_connections", "tool_input": {} })
        ),
        Some(HookEvent::ToolStart {
            tool: "mcp__agent_console__list_connections".into(),
            input: json!({}),
            shell: None,
            transcript: None
        })
    );
    assert_eq!(
        h(
            "PostToolUse",
            json!({ "tool_name": "Bash", "tool_input": { "command": "ls" }, "tool_response": "x\n" })
        ),
        Some(HookEvent::ToolEnd {
            tool: "Bash".into(),
            input: Some(json!({ "command": "ls" })),
            output: Some(json!("x\n")),
            transcript: None
        })
    );
    assert_eq!(
        h("PermissionRequest", json!({})),
        Some(HookEvent::Notice {
            text: String::new(),
            permission: true,
            idle: false
        })
    );
    assert_eq!(
        h("Stop", json!({ "last_assistant_message": "x" })),
        Some(HookEvent::Stop { transcript: None })
    );
    assert_eq!(h("PreCompact", json!({})), None);
}

fn deny(reason: &str) -> Value {
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason } })
}

#[test]
fn guard_reply_ask_becomes_deny() {
    assert_eq!(Codex.guard_reply(GuardDecision::Ask, Some("x")), deny("x"));
    // Codex rejects permissionDecision allow, and an empty object means allow.
    assert_eq!(Codex.guard_reply(GuardDecision::Allow, None), json!({}));
    assert_eq!(Codex.guard_reply(GuardDecision::Deny, Some("n")), deny("n"));
}

#[test]
fn rules_removes_the_send_message_line_only() {
    let out = Codex.rules(Role::Advisor, SAMPLE_PROMPT);
    let before: Vec<&str> = SAMPLE_PROMPT.split('\n').collect();
    assert!(before.iter().any(|l| l.contains("SendMessage")));
    assert!(!out.contains("SendMessage"));
    let want: Vec<&str> = before
        .into_iter()
        .filter(|l| !l.contains("SendMessage"))
        .collect();
    assert_eq!(out.split('\n').collect::<Vec<_>>(), want);
}

#[test]
fn no_checklist_no_chat() {
    let t = ac_core::steps::empty_track();
    let ev = HookEvent::ToolStart {
        tool: "TodoWrite".into(),
        input: json!({ "todos": [] }),
        shell: None,
        transcript: None,
    };
    assert_eq!(Codex.checklist(&ev, &t, 0.0), None);
    assert_eq!(Codex.chat("/nope", 0), None);
}

// ---------- the fail-closed hook: the real shell command against a local server ----------

#[cfg(unix)]
mod fail_closed {
    use super::*;
    use agents_support::{Srv, sh};

    fn run_hook(url: &str) -> (String, i32) {
        sh(
            &codex_pre_tool_use(600),
            &[("AC_URL", url), ("AC_TOKEN", "t"), ("AC_ID", "cx")],
            "{}",
        )
    }

    fn decision(out: &str) -> String {
        let v: Value = serde_json::from_str(out).unwrap();
        v["hookSpecificOutput"]["permissionDecision"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn fail_closed_hook_console_down() {
        let (out, code) = run_hook("http://127.0.0.1:1");
        assert_eq!(code, 0);
        assert_eq!(decision(&out), "deny");
    }

    #[test]
    fn fail_closed_hook_console_up() {
        let srv = Srv::start(200, "{}", 0);
        assert_eq!(run_hook(&srv.url()).0.trim(), "{}");
        let body = Codex.guard_reply(GuardDecision::Deny, Some("no"));
        srv.set_reply(200, &body.to_string());
        let (out, _) = run_hook(&srv.url());
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), body);
    }

    #[test]
    fn fail_closed_hook_console_answers_http_403_and_500() {
        for (status, text) in [(403, "Forbidden"), (500, "oops")] {
            let srv = Srv::start(status, text, 0);
            let (out, code) = run_hook(&srv.url());
            assert_eq!(code, 0, "{status}");
            assert_eq!(decision(&out), "deny", "{status}");
        }
    }
}

#[test]
fn guard_timeout_codex_denies_with_the_neutral_reason() {
    assert_eq!(
        Codex.guard_reply(GuardDecision::Ask, Some("No answer in Agent Console")),
        deny("No answer in Agent Console")
    );
}

fn pre_hook(i: &LaunchInput) -> String {
    c_values(&launch(i))
        .into_iter()
        .find(|v| v.starts_with("hooks.PreToolUse="))
        .unwrap()
}

#[test]
fn hook_timeout_sec_900_gives_pre_tool_use_limits_930() {
    let mut i = input();
    i.hook_timeout_sec = Some(900.0);
    let h = pre_hook(&i);
    assert!(h.contains("timeout=930"));
    assert!(h.contains("--max-time 930"));
}

#[test]
fn hook_timeout_sec_default_gives_600() {
    let h = pre_hook(&input());
    assert!(h.contains("timeout=600"));
    assert!(h.contains("--max-time 600"));
    assert!(codex_pre_tool_use(600).contains("--max-time 600"));
}

#[test]
fn hook_timeout_sec_590_the_config_default_gives_620() {
    let mut i = input();
    i.hook_timeout_sec = Some(590.0);
    assert!(pre_hook(&i).contains("timeout=620"));
}

#[test]
fn hook_timeout_sec_fraction_rounds_the_limit_up_review_16() {
    let mut i = input();
    i.hook_timeout_sec = Some(590.5);
    let h = pre_hook(&i);
    assert!(h.contains("timeout=621"));
    assert!(h.contains("--max-time 621"));
    i.hook_timeout_sec = Some(0.5);
    assert!(pre_hook(&i).contains("timeout=600"));
}

#[test]
fn trusts_the_box_folder_for_this_launch_for_a_folder_with_dots_and_spaces() {
    let cwd = "/tmp/a b/repo.dot test";
    let mut i = input();
    i.w.cwd = cwd.into();
    let want = format!(
        "projects={{ {} = {{ trust_level = \"trusted\" }} }}",
        serde_json::to_string(cwd).unwrap()
    );
    assert!(c_values(&launch(&i)).contains(&want));
}

#[test]
fn launch_a_prompt_that_starts_with_dash_stays_after_dashdash() {
    let mut i = input();
    i.template = tmpl("--model x", None);
    let cmd = launch(&i);
    assert_eq!(cmd[cmd.len() - 2..], ["--", "--model x"]);
}

// ---------- extra: the whole command is the same as the TypeScript one (golden from bun) ----------

#[test]
fn launch_matches_the_typescript_output() {
    let mut i = input();
    i.w = worker(Role::Advisor);
    i.w.cwd = "/r/a b/x".into();
    i.w.session_id = Some("sid1".into());
    i.resume = true;
    i.options = opts(&[("model", "m\"1"), ("reasoning", "high")]);
    i.rules = Some("R\n\"1\"".into());
    i.hook_timeout_sec = Some(900.0);
    i.template = tmpl("--x", None);
    let l = Codex.launch(&i).unwrap();
    let golden: Value =
        serde_json::from_str(include_str!("agents_fixtures/codex.golden.json")).unwrap();
    assert_eq!(json!(l.cmd), golden["cmd"]);
    assert_eq!(json!(l.env), golden["env"]);
}

#[test]
fn codex_adapter_facts() {
    assert_eq!(
        (Codex.label(), Codex.icon(), Codex.color(), Codex.bin()),
        ("Codex", "◎", "#10a37f", "codex")
    );
    assert!(!Codex.required());
    assert_eq!(Codex.install_hint(), None);
    let c = Codex.caps();
    assert!(c.hooks && c.guard && c.mcp && c.resume && c.advisor && !c.steps && !c.import);
    let keys: Vec<String> = Codex.options().into_iter().map(|o| o.key).collect();
    assert_eq!(keys, ["model", "reasoning"]);
}
