//! Port of `tests/external.test.ts`. All files are in temp folders. The real `~/.claude` is not read.

use std::collections::HashMap;
use std::path::Path;

use ac_core::external::*;
use serde_json::{Value, json};

fn sess(pid: u32, over: Value) -> String {
    let mut v = json!({"pid": pid, "sessionId": format!("s-{pid}"), "cwd": format!("/r/{pid}"), "name": format!("n-{pid}"),
        "status": "idle", "kind": "interactive", "startedAt": 1, "procStart": "1"});
    for (k, x) in over.as_object().unwrap() {
        v[k] = x.clone();
    }
    v.to_string()
}

fn w(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

fn opts(dir: &Path) -> ListOpts {
    ListOpts {
        dir: dir.to_path_buf(),
        alive: Box::new(|_| true),
        env_of: Box::new(|_| HashMap::new()),
        ancestors: vec![],
        proc_start_of: None,
        cmdline_of: None,
    }
}

#[test]
fn list_external_keeps_live_interactive_sessions_the_console_did_not_start_and_marks_ancestors() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    w(dir, "1.json", &sess(1, json!({"status": "busy"})));
    w(dir, "2.json", &sess(2, json!({}))); // dead
    w(dir, "3.json", &sess(3, json!({}))); // ours (AC_ID)
    w(dir, "4.json", &sess(4, json!({"kind": "sdk"})));
    w(dir, "5.json", &sess(5, json!({}))); // ancestor
    w(dir, "6.json", "{broken");
    w(dir, "1.abc.key", "secret");
    let mut o = opts(dir);
    o.alive = Box::new(|p| p != 2);
    o.env_of = Box::new(|p| {
        if p == 3 {
            HashMap::from([("AC_ID".to_string(), "x".to_string())])
        } else {
            HashMap::new()
        }
    });
    o.ancestors = vec![5];
    o.proc_start_of = Some(Box::new(|_| Some("1".into())));
    o.cmdline_of = Some(Box::new(|_| "claude".into()));
    let out = list_external(&o);
    assert_eq!(out.iter().map(|s| s.pid).collect::<Vec<_>>(), [1, 5]);
    assert_eq!(
        out[0],
        ExternalSession {
            pid: 1,
            session_id: "s-1".into(),
            cwd: "/r/1".into(),
            name: "n-1".into(),
            status: "busy".into(),
            started_at: 1,
            ancestor: false
        }
    );
    assert!(out[1].ancestor);
}

#[test]
fn i4_list_external_drops_a_session_whose_pid_start_time_or_command_does_not_match() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    w(dir, "7.json", &sess(7, json!({"procStart": "100"})));
    w(dir, "8.json", &sess(8, json!({"procStart": "200"})));
    w(dir, "9.json", &sess(9, json!({"procStart": "300"})));
    let mut o = opts(dir);
    o.proc_start_of = Some(Box::new(|p| match p {
        7 => Some("100".into()),
        8 => Some("999".into()),
        9 => Some("300".into()),
        _ => None,
    }));
    o.cmdline_of = Some(Box::new(|p| {
        if p == 9 {
            "python evil.py".into()
        } else {
            "claude --resume x".into()
        }
    }));
    let out = list_external(&o);
    assert_eq!(out.iter().map(|s| s.pid).collect::<Vec<_>>(), [7]);
}

#[test]
fn project_dir_for_replaces_every_non_alphanumeric_character_with_a_dash() {
    assert_eq!(project_dir_for("/home/a/x.y"), "-home-a-x-y");
    assert_eq!(
        project_dir_for("/tmp/claude-1000/-home"),
        "-tmp-claude-1000--home"
    );
}

fn lines(v: &[Value]) -> String {
    v.iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn last_messages_reads_user_prompts_and_assistant_text_skips_meta_sidechains_and_tools() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("t.jsonl");
    let ls = vec![
        json!({"type": "user", "message": {"content": "first question"}}),
        json!({"type": "assistant", "message": {"content": [{"type": "thinking", "thinking": "x"}, {"type": "text", "text": "first answer"}]}}),
        json!({"type": "user", "isMeta": true, "message": {"content": [{"type": "text", "text": "meta"}]}}),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "r"}]}}),
        json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "side"}]}}),
        json!({"type": "user", "message": {"content": [{"type": "text", "text": "second question"}]}}),
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Bash"}, {"type": "text", "text": "second answer"}]}}),
    ];
    std::fs::write(&f, format!("{}\n{{bad line\n", lines(&ls))).unwrap();
    let m = |role, text: &str| Message {
        role,
        text: text.into(),
    };
    assert_eq!(
        last_messages(&f, 3),
        vec![
            m(Role::Assistant, "first answer"),
            m(Role::User, "second question"),
            m(Role::Assistant, "second answer")
        ]
    );
}

#[test]
fn last_messages_skips_harness_injected_user_lines_notifications_commands_reminders() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("t.jsonl");
    let ls: Vec<Value> = [
        "<task-notification>x</task-notification>",
        "<command-name>/clear</command-name>",
        "<local-command-stdout></local-command-stdout>",
        "<system-reminder>r</system-reminder>",
        "real prompt",
    ]
    .iter()
    .map(|c| json!({"type": "user", "message": {"content": c}}))
    .collect();
    std::fs::write(&f, lines(&ls)).unwrap();
    assert_eq!(
        last_messages(&f, 5),
        vec![Message {
            role: Role::User,
            text: "real prompt".into()
        }]
    );
}

#[test]
fn last_messages_a_missing_transcript_gives_an_empty_list() {
    assert!(last_messages(Path::new("/nope/x.jsonl"), 5).is_empty());
}

// Extra checks of the readers that the TS tests do not cover. They use a fake proc folder.

fn fake_proc(root: &Path, pid: u32, stat: &str, environ: &[u8], cmdline: &[u8]) {
    let d = root.join(pid.to_string());
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("stat"), stat).unwrap();
    std::fs::write(d.join("environ"), environ).unwrap();
    std::fs::write(d.join("cmdline"), cmdline).unwrap();
}

#[test]
fn proc_readers_parse_a_fake_proc_folder() {
    let d = tempfile::tempdir().unwrap();
    // Fields after the command: state(0) ppid(1) ... starttime is index 19.
    let rest: Vec<String> = (0..24).map(|i| i.to_string()).collect();
    let mk = |ppid: u32| {
        let mut r = rest.clone();
        r[0] = "S".into();
        r[1] = ppid.to_string();
        r[19] = "4242".into();
        format!("9 (we ird) {}", r.join(" "))
    };
    fake_proc(
        d.path(),
        30,
        &mk(20),
        b"A=1\0AC_ID=zz\0B=x=y\0",
        b"/usr/bin/claude\0--resume\0x\0",
    );
    fake_proc(d.path(), 20, &mk(10), b"", b"");
    fake_proc(d.path(), 10, &mk(1), b"", b"");
    assert_eq!(ancestor_pids_in(d.path(), 30), [30, 20, 10]);
    assert_eq!(proc_start_of_in(d.path(), 30).as_deref(), Some("4242"));
    assert_eq!(proc_start_of_in(d.path(), 99), None);
    let env = env_of_in(d.path(), 30);
    assert_eq!(env.get("AC_ID").map(String::as_str), Some("zz"));
    assert_eq!(env.get("B").map(String::as_str), Some("x=y"));
    assert!(env_of_in(d.path(), 99).is_empty());
    assert_eq!(cmdline_of_in(d.path(), 30), "/usr/bin/claude --resume x ");
}

#[test]
fn pid_alive_is_true_for_this_process_and_read_session_file_reads_json() {
    assert!(cfg!(not(unix)) || pid_alive(std::process::id()));
    let d = tempfile::tempdir().unwrap();
    w(d.path(), "5.json", &sess(5, json!({})));
    assert_eq!(read_session_file(d.path(), 5).unwrap()["sessionId"], "s-5");
    assert!(read_session_file(d.path(), 6).is_none());
    assert!(
        transcript_path_in(d.path(), "/a/b", "sid").ends_with(".claude/projects/-a-b/sid.jsonl")
    );
}
