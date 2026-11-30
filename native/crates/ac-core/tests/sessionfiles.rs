//! Tests of `src/sessionfiles.ts` (`tests/sessionfiles.test.ts`): the session files of a Claude session.

mod agents_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

use ac_core::agents::claude::{
    claude_config_dir_in, find_transcript, project_slug, read_inherited_otel_attrs_in,
};
use ac_core::sessionfiles::{
    BASH_FAILSAFE, CURL_POST, HOOK_EVENTS, SessionFiles, SessionOpts, session_files_in,
};
use ac_core::types::{Role, Template, Worker};
use agents_support::worker as base_worker;
use serde_json::{Value, json};

const URL: &str = "http://127.0.0.1:7878";

fn worker() -> Worker {
    base_worker("nova", Role::Worker)
}

fn base() -> SessionOpts {
    SessionOpts {
        bin: vec!["/bin/agent-console".into()],
        url: URL.into(),
        token: "t0k".into(),
        // A fixed value, so no test reads the real ~/.claude/settings.json.
        inherited_otel_attrs: Some(String::new()),
        ..Default::default()
    }
}

fn run(w: &Worker, o: &SessionOpts) -> (tempfile::TempDir, SessionFiles) {
    let d = tempfile::tempdir().unwrap();
    let sf = session_files_in(&d.path().join("nova"), w, o).unwrap();
    (d, sf)
}

fn read_json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn has(args: &[String], s: &str) -> bool {
    args.iter().any(|a| a == s)
}

fn after(args: &[String], s: &str) -> String {
    args[args.iter().position(|a| a == s).unwrap() + 1].clone()
}

// ---------- describe('sessionFiles') ----------

#[test]
fn env_carries_the_console_variables() {
    let (_d, sf) = run(&worker(), &base());
    let want: std::collections::BTreeMap<String, String> = [
        ("AC_URL", URL),
        ("AC_TOKEN", "t0k"),
        ("AC_ID", "nova"),
        ("AC_ROLE", "worker"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert_eq!(sf.env, want);
}

#[test]
fn settings_env_appends_agent_attributes_to_the_inherited_otel_attributes() {
    let mut o = base();
    o.inherited_otel_attrs = Some("a=b".into());
    let (_d, sf) = run(&worker(), &o);
    let s = read_json(&sf.settings_path);
    assert_eq!(
        s["env"]["OTEL_RESOURCE_ATTRIBUTES"],
        "a=b,agent.role=worker,agent.name=nova,agent.repo=Acme.Nova"
    );
}

#[test]
fn no_leading_comma_when_nothing_is_inherited() {
    let (_d, sf) = run(&worker(), &base());
    let s = read_json(&sf.settings_path);
    assert_eq!(
        s["env"]["OTEL_RESOURCE_ATTRIBUTES"],
        "agent.role=worker,agent.name=nova,agent.repo=Acme.Nova"
    );
}

#[test]
fn settings_register_all_eight_hook_events_pre_tool_use_has_a_600_s_timeout() {
    let (_d, sf) = run(&worker(), &base());
    let s = read_json(&sf.settings_path);
    let mut keys: Vec<&String> = s["hooks"].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "Notification",
            "PostToolUse",
            "PreToolUse",
            "SessionEnd",
            "SessionStart",
            "Stop",
            "SubagentStop",
            "UserPromptSubmit"
        ]
    );
    assert_eq!(HOOK_EVENTS.len(), 8);
    assert_eq!(
        s["hooks"]["PreToolUse"][0]["hooks"][0],
        json!({ "type": "http", "url": format!("{URL}/hook/PreToolUse"), "headers": { "x-ac-token": "t0k", "x-ac-id": "nova" }, "timeout": 600 })
    );
    let stop = &s["hooks"]["Stop"][0]["hooks"][0];
    assert_eq!(stop["type"], "http");
    assert_eq!(stop["url"], format!("{URL}/hook/Stop"));
    assert_eq!(stop["timeout"], 10);
    // Claude Code skips HTTP hooks on SessionStart: curl posts that one.
    assert_eq!(
        s["hooks"]["SessionStart"][0]["hooks"][0],
        json!({ "type": "command", "command": CURL_POST("SessionStart"), "timeout": 10 })
    );
    // No hook starts the console binary any more.
    assert!(!s["hooks"].to_string().contains("agent-console"));
}

#[test]
fn bash_gets_a_curl_fail_safe_ask_when_the_console_does_not_answer() {
    let (_d, sf) = run(&worker(), &base());
    let s = read_json(&sf.settings_path);
    assert_eq!(
        s["hooks"]["PreToolUse"][1],
        json!({ "matcher": "Bash", "hooks": [{ "type": "command", "command": BASH_FAILSAFE, "timeout": 10 }] })
    );
}

#[test]
fn fail_safe_limits_2_s_to_connect_8_s_in_total_inside_the_10_s_hook_timeout() {
    assert!(BASH_FAILSAFE.contains("--connect-timeout 2"));
    assert!(BASH_FAILSAFE.contains("--max-time 8"));
}

#[cfg(unix)]
mod shell {
    use super::*;
    use agents_support::{Srv, sh};

    fn run_failsafe(url: &str) -> (i32, String) {
        let (out, code) = sh(BASH_FAILSAFE, &[("AC_URL", url), ("AC_TOKEN", "t")], "");
        (code, out)
    }

    #[test]
    fn fail_safe_console_down_prints_an_ask_decision_and_exits_0() {
        let (code, out) = run_failsafe("http://127.0.0.1:1");
        assert_eq!(code, 0);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "ask");
    }

    #[test]
    fn session_start_curl_posts_stdin_with_the_token_and_id_console_down_still_exits_0() {
        let srv = Srv::start(200, "{}", 0);
        let env = |u: &str| {
            [
                ("AC_URL", u.to_string()),
                ("AC_TOKEN", "t".into()),
                ("AC_ID", "w1".into()),
            ]
        };
        let go = |u: &str| {
            let e = env(u);
            let pairs: Vec<(&str, &str)> = e.iter().map(|(k, v)| (*k, v.as_str())).collect();
            sh(
                &CURL_POST("SessionStart"),
                &pairs,
                "{\"session_id\":\"abc\"}",
            )
            .1
        };
        assert_eq!(go(&srv.url()), 0);
        let seen = srv.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].headers.get("x-ac-id").map(String::as_str),
            Some("w1")
        );
        assert_eq!(
            seen[0].headers.get("x-ac-token").map(String::as_str),
            Some("t")
        );
        assert_eq!(
            serde_json::from_str::<Value>(&seen[0].body).unwrap(),
            json!({ "session_id": "abc" })
        );
        assert_eq!(go("http://127.0.0.1:1"), 0);
    }

    // A busy machine can make the console slow for a few seconds. Slow is not down: no "ask".
    #[test]
    fn fail_safe_console_slow_3_s_but_up_prints_nothing() {
        let srv = Srv::start(200, "{\"ok\":true}", 3000);
        assert_eq!(run_failsafe(&srv.url()), (0, String::new()));
    }

    #[test]
    fn fail_safe_console_up_prints_nothing() {
        let srv = Srv::start(200, "{\"ok\":true}", 0);
        assert_eq!(run_failsafe(&srv.url()), (0, String::new()));
    }
}

#[test]
fn mcp_config_points_at_the_console_over_http_no_helper_process() {
    let mut o = base();
    o.bin = vec!["bun".into(), "/src/cli.ts".into()];
    let (_d, sf) = run(&worker(), &o);
    let m = read_json(&sf.mcp_path);
    assert_eq!(
        m["mcpServers"]["agent-console"],
        json!({ "type": "http", "url": format!("{URL}/mcp"), "headers": { "x-ac-token": "t0k", "x-ac-id": "nova" } })
    );
}

#[test]
fn args_settings_and_mcp_for_a_worker_advisor_gets_the_system_prompt() {
    let (_d, w) = run(&worker(), &base());
    assert_eq!(
        w.args,
        [
            "--settings",
            &w.settings_path.to_string_lossy(),
            "--mcp-config",
            &w.mcp_path.to_string_lossy()
        ]
    );
    let mut o = base();
    o.advisor_prompt = Some("ROLE".into());
    let (_d2, a) = run(&base_worker("advisor", Role::Advisor), &o);
    assert!(has(&a.args, "--append-system-prompt"));
    assert_eq!(after(&a.args, "--append-system-prompt"), "ROLE");
    o.advisor_prompt = Some("REV".into());
    let (_d3, r) = run(&base_worker("reviewer", Role::Reviewer), &o);
    assert_eq!(after(&r.args, "--append-system-prompt"), "REV");
}

#[test]
fn resume_uses_the_known_session_id_when_its_transcript_exists_else_continue() {
    let mut w = worker();
    w.session_id = Some("abc".into());
    let mut o = base();
    o.resume = true;
    o.has_transcript = Some(Arc::new(|_| true));
    assert!(has(&run(&w, &o).1.args, "abc"));
    let mut o2 = base();
    o2.resume = true;
    assert!(has(&run(&worker(), &o2).1.args, "--continue"));
}

#[test]
fn a_template_adds_its_permission_mode_and_first_prompt() {
    let mut o = base();
    o.template = Some(Template {
        name: "qa".into(),
        prompt: "Run QA".into(),
        permission_mode: Some("plan".into()),
    });
    let (_d, sf) = run(&worker(), &o);
    assert_eq!(
        sf.args[sf.args.len() - 4..],
        ["--permission-mode", "plan", "--", "Run QA"]
    );
}

// ---------- describe('sessionFiles fileDir') ----------

#[test]
fn file_dir_puts_the_remote_paths_in_the_args_the_local_files_are_still_written() {
    let mut o = base();
    o.file_dir = Some("/Users/me/.config/agent-console/sessions/nova".into());
    let (_d, sf) = run(&worker(), &o);
    assert_eq!(
        sf.args[..4],
        [
            "--settings",
            "/Users/me/.config/agent-console/sessions/nova/settings.json",
            "--mcp-config",
            "/Users/me/.config/agent-console/sessions/nova/mcp.json"
        ]
    );
    assert!(
        std::fs::read_to_string(&sf.settings_path)
            .unwrap()
            .contains("hooks")
    );
}

// ---------- describe('resume of a session with no transcript') ----------

fn mk_base() -> tempfile::TempDir {
    let b = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(b.path().join("projects").join("-r-Acme-Nova")).unwrap();
    std::fs::create_dir_all(b.path().join("projects").join("-private-tmp-other")).unwrap();
    b
}

#[test]
fn project_slug_replaces_each_character_that_is_not_a_letter_or_a_digit_with_dash() {
    assert_eq!(project_slug("/home/a/b.c"), "-home-a-b-c");
}

#[test]
fn claude_config_dir_honours_claude_config_dir_else_dot_claude() {
    assert_eq!(claude_config_dir_in(Some("/cc"), "/home/u"), "/cc");
    assert_eq!(
        claude_config_dir_in(None, "/home/u"),
        PathBuf::from("/home/u").join(".claude").to_string_lossy()
    );
}

#[test]
fn find_transcript_finds_id_jsonl_in_any_project_folder() {
    let b = mk_base();
    let bs = b.path().to_string_lossy().into_owned();
    let p = b
        .path()
        .join("projects")
        .join("-private-tmp-other")
        .join("abc.jsonl");
    std::fs::write(&p, "{}\n").unwrap();
    assert_eq!(find_transcript("abc", Some(&bs)), Some(p));
    assert_eq!(find_transcript("zzz", Some(&bs)), None);
    assert_eq!(find_transcript("../x", Some(&bs)), None);
    let missing = b.path().join("missing").to_string_lossy().into_owned();
    assert_eq!(find_transcript("abc", Some(&missing)), None);
}

// The one test that changes a process variable. A lock keeps other env readers out.
static ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn the_default_check_uses_claude_config_dir() {
    let _g = ENV_LOCK.lock().unwrap();
    let b = mk_base();
    std::fs::write(
        b.path()
            .join("projects")
            .join("-r-Acme-Nova")
            .join("abc.jsonl"),
        "{}\n",
    )
    .unwrap();
    let old = std::env::var("CLAUDE_CONFIG_DIR").ok();
    // SAFETY: only this test writes the variable, and the lock stops a second writer.
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", b.path()) };
    let mut w = worker();
    w.session_id = Some("abc".into());
    let mut o = base();
    o.resume = true;
    let args = run(&w, &o).1.args;
    let at = args.iter().position(|a| a == "--resume").unwrap();
    assert_eq!(args[at..at + 2], ["--resume", "abc"]);
    w.session_id = Some("nope".into());
    let fresh = run(&w, &o).1.args;
    assert!(!has(&fresh, "--resume"));
    assert!(!has(&fresh, "--continue"));
    match old {
        Some(v) => unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", v) },
        None => unsafe { std::env::remove_var("CLAUDE_CONFIG_DIR") },
    }
}

#[test]
fn an_injected_check_a_transcript_resumes_none_starts_fresh() {
    let asked = Arc::new(Mutex::new(String::new()));
    let a2 = asked.clone();
    let mut w = worker();
    w.session_id = Some("abc".into());
    let mut o = base();
    o.resume = true;
    o.has_transcript = Some(Arc::new(move |id| {
        *a2.lock().unwrap() = id.to_string();
        true
    }));
    assert!(has(&run(&w, &o).1.args, "--resume"));
    assert_eq!(*asked.lock().unwrap(), "abc");
    o.has_transcript = Some(Arc::new(|_| false));
    let fresh = run(&w, &o).1.args;
    assert!(!has(&fresh, "--resume"));
    assert!(!has(&fresh, "--continue"));
}

#[test]
fn a_remote_worker_keeps_resume_its_transcript_is_on_the_host() {
    let mut w = worker();
    w.session_id = Some("abc".into());
    w.host = Some("mac".into());
    let mut o = base();
    o.resume = true;
    o.file_dir = Some("/Users/me/x".into());
    o.has_transcript = Some(Arc::new(|_| false));
    assert!(has(&run(&w, &o).1.args, "--resume"));
}

// ---------- extra: the files are the same as the TypeScript ones (golden from bun) ----------

#[test]
fn settings_and_mcp_files_are_byte_equal_to_the_typescript_files() {
    let mut o = base();
    o.inherited_otel_attrs = Some("a=b".into());
    let (_d, sf) = run(&worker(), &o);
    assert_eq!(
        std::fs::read_to_string(&sf.settings_path).unwrap(),
        include_str!("agents_fixtures/settings.golden.json")
    );
    assert_eq!(
        std::fs::read_to_string(&sf.mcp_path).unwrap(),
        include_str!("agents_fixtures/mcp.golden.json")
    );
}

#[cfg(unix)]
#[test]
fn the_session_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, sf) = run(&worker(), &base());
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&sf.settings_path), 0o600);
    assert_eq!(mode(&sf.mcp_path), 0o600);
    assert_eq!(mode(sf.settings_path.parent().unwrap()), 0o700);
}

#[test]
fn read_inherited_otel_attrs_reads_the_settings_file_of_the_user() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".claude")).unwrap();
    std::fs::write(
        home.path().join(".claude").join("settings.json"),
        r#"{"env":{"OTEL_RESOURCE_ATTRIBUTES":"x=y"}}"#,
    )
    .unwrap();
    assert_eq!(
        read_inherited_otel_attrs_in(&home.path().to_string_lossy()),
        "x=y"
    );
}
