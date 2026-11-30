//! Port of `tests/tmux.test.ts`.
//! Ruling: the TS file shares one tmux socket for all real tests, in one order. Rust runs tests
//! in parallel, so each real-tmux test makes its own private socket and kills its server at the end.
//! Ruling: the three `remoteTmux` tests use `HostLink`, which is not ported yet (ssh.rs body). They
//! test `remote_tmux_with`, which takes the exec function of a link. The ssh quoting is a `HostLink` test.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac_core::fakes::{FakeRunner, Reply};
use ac_core::ssh::ExecResult;
use ac_core::tmux::{CaptureOpts, Tmux, TmuxApi, remote_tmux_with, settle_ms, still_in_input};

fn has_tmux() -> bool {
    std::process::Command::new("tmux")
        .arg("-V")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn new_socket(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    )
}

fn tmux_out(sock: &str, args: &[&str]) -> String {
    let o = std::process::Command::new("tmux")
        .arg("-L")
        .arg(sock)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// Kills the private tmux server when the test ends, also after a failure.
struct Kill(String);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux")
            .args(["-L", &self.0, "kill-server"])
            .stderr(std::process::Stdio::null())
            .output();
    }
}

async fn wait_for<F, Fut>(mut f: F, ms: u64) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        if f().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn bash() -> Vec<String> {
    vec!["bash".into(), "--norc".into(), "--noprofile".into()]
}

fn cwd() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn caps(name: &str) -> (Arc<Tmux>, Kill) {
    let sock = new_socket(name);
    (Arc::new(Tmux::new(&sock)), Kill(sock))
}

#[tokio::test]
async fn new_session_creates_a_session_that_list_returns() {
    if !has_tmux() {
        return;
    }
    let (t, _k) = caps("ac-test");
    let dir = cwd();
    let env = vec![("FOO".to_string(), "bar".to_string())];
    t.new_session("ac-t1", dir.path().to_str().unwrap(), &env, &bash())
        .await
        .unwrap();
    assert!(t.list().await.unwrap().contains(&"ac-t1".to_string()));
    assert!(t.has("ac-t1").await.unwrap());
}

#[tokio::test]
async fn mouse_is_on_so_clicks_and_the_wheel_reach_claude_code() {
    if !has_tmux() {
        return;
    }
    let (t, k) = caps("ac-test");
    let dir = cwd();
    t.new_session("ac-t1", dir.path().to_str().unwrap(), &[], &bash())
        .await
        .unwrap();
    assert_eq!(tmux_out(&k.0, &["show", "-gv", "mouse"]).trim(), "on");
}

#[tokio::test]
async fn configure_sets_the_options_on_a_server_that_a_different_process_started() {
    if !has_tmux() {
        return;
    }
    let sock = new_socket("ac-test");
    let _k = Kill(sock.clone());
    std::process::Command::new("tmux")
        .args([
            "-L",
            &sock,
            "new-session",
            "-d",
            "-s",
            "ac-x",
            "bash --norc --noprofile",
        ])
        .status()
        .unwrap();
    Tmux::new(&sock).configure().await.unwrap();
    assert_eq!(tmux_out(&sock, &["show", "-gv", "mouse"]).trim(), "on");
}

#[tokio::test]
async fn send_text_runs_in_the_session_with_its_env() {
    if !has_tmux() {
        return;
    }
    let (t, _k) = caps("ac-test");
    let dir = cwd();
    let env = vec![("FOO".to_string(), "bar".to_string())];
    t.new_session("ac-t1", dir.path().to_str().unwrap(), &env, &bash())
        .await
        .unwrap();
    t.send_text("ac-t1", "echo val=$FOO").await.unwrap();
    assert!(
        wait_for(
            || async {
                t.capture("ac-t1", CaptureOpts::default())
                    .await
                    .unwrap()
                    .contains("val=bar")
            },
            2000
        )
        .await
    );
}

#[tokio::test]
async fn send_text_types_special_characters_literally() {
    if !has_tmux() {
        return;
    }
    let (t, _k) = caps("ac-test");
    let dir = cwd();
    t.new_session("ac-t1", dir.path().to_str().unwrap(), &[], &bash())
        .await
        .unwrap();
    t.send_text("ac-t1", r#"echo 'a;b "c" $(x)'"#)
        .await
        .unwrap();
    assert!(
        wait_for(
            || async {
                t.capture("ac-t1", CaptureOpts::default())
                    .await
                    .unwrap()
                    .contains("a;b \"c\" $(x)\n")
            },
            2000
        )
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn i3_concurrent_send_text_calls_never_merge_two_messages_into_one_line() {
    if !has_tmux() {
        return;
    }
    let (t, _k) = caps("ac-test");
    let dir = cwd();
    t.new_session("ac-t3", dir.path().to_str().unwrap(), &[], &bash())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let out = dir.path().join("lines.txt");
    let mut hs = vec![];
    for i in 0..30 {
        let t = t.clone();
        let cmd = format!("echo L{i}-END >> {}", out.display());
        hs.push(tokio::spawn(
            async move { t.send_text("ac-t3", &cmd).await },
        ));
    }
    for h in hs {
        h.await.unwrap().unwrap();
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    let text = std::fs::read_to_string(&out).unwrap();
    let lines: Vec<&str> = text.trim().split('\n').collect();
    assert_eq!(lines.len(), 30);
    let re = regex::Regex::new(r"^L\d+-END$").unwrap();
    for l in lines {
        assert!(re.is_match(l), "{l}");
    }
    t.kill("ac-t3").await.unwrap();
}

#[tokio::test]
async fn capture_with_lines_limits_the_output() {
    if !has_tmux() {
        return;
    }
    let (t, _k) = caps("ac-test");
    let dir = cwd();
    t.new_session("ac-t1", dir.path().to_str().unwrap(), &[], &bash())
        .await
        .unwrap();
    let out = t
        .capture(
            "ac-t1",
            CaptureOpts {
                escapes: false,
                lines: Some(3),
            },
        )
        .await
        .unwrap();
    assert!(out.trim_end().split('\n').count() <= 3);
}

#[tokio::test]
async fn attach_args_targets_the_socket_and_session() {
    let t = Tmux::new("sock-x");
    assert_eq!(
        t.attach_args("ac-t1"),
        ["tmux", "-L", "sock-x", "attach", "-t", "ac-t1"]
    );
}

#[tokio::test]
async fn kill_removes_the_session() {
    if !has_tmux() {
        return;
    }
    let (t, _k) = caps("ac-test");
    let dir = cwd();
    t.new_session("ac-t1", dir.path().to_str().unwrap(), &[], &bash())
        .await
        .unwrap();
    t.kill("ac-t1").await.unwrap();
    assert!(!t.has("ac-t1").await.unwrap());
}

#[tokio::test]
async fn list_on_a_socket_with_no_server_is_empty() {
    if !has_tmux() {
        return;
    }
    let sock = new_socket("ac-test-none");
    assert_eq!(Tmux::new(&sock).list().await.unwrap(), Vec::<String>::new());
}

const RULE: &str = "────────────────────────────────────────────────────────────";
fn screen(input: &str) -> String {
    format!("● Done.\n\n{RULE}\n❯ {input}\n{RULE}\n  ⏵⏵ auto mode on\n")
}

#[test]
fn still_in_input_the_message_is_still_in_the_box_true() {
    assert!(still_in_input(
        &screen("Fifth read-only task, no file changes"),
        "Fifth read-only task, no file changes, no logging."
    ));
}

#[test]
fn still_in_input_a_long_message_shown_as_a_paste_placeholder_true() {
    assert!(still_in_input(
        &screen("[Pasted text #1 +3 lines]"),
        "anything"
    ));
}

#[test]
fn still_in_input_an_empty_box_or_a_grey_suggestion_of_other_text_false() {
    assert!(!still_in_input(&screen(""), "hello there"));
    assert!(!still_in_input(
        &screen("Try \"fix lint errors\""),
        "hello there"
    ));
}

#[test]
fn still_in_input_no_box_on_the_screen_false_so_nothing_is_retried() {
    assert!(!still_in_input("$ echo hi\nhi\n$ ", "echo hi"));
}

#[test]
fn still_in_input_a_box_that_wraps_over_two_lines_still_matches() {
    let s = format!(
        "{RULE}\n❯ Read-only test, do not change any file. First make\n  a checklist\n{RULE}\n"
    );
    assert!(still_in_input(
        &s,
        "Read-only test, do not change any file. First make a checklist"
    ));
}

#[test]
fn settle_ms_grows_with_the_length_with_a_cap() {
    assert_eq!(settle_ms("hi"), 80);
    assert_eq!(settle_ms(&"x".repeat(1000)), 180);
    assert_eq!(settle_ms(&"x".repeat(100000)), 580);
}

#[tokio::test]
async fn a_long_line_pasted_into_a_reader_arrives_whole_and_is_submitted() {
    if !has_tmux() {
        return;
    }
    let (t, _k) = caps("ac-test");
    let dir = cwd();
    t.new_session("ac-t5", dir.path().to_str().unwrap(), &[], &bash())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let long = "x".repeat(900);
    let out = dir.path().join("long.txt");
    t.send_text("ac-t5", &format!("echo {long} > {}", out.display()))
        .await
        .unwrap();
    let ok = wait_for(
        || async {
            std::fs::read_to_string(&out)
                .map(|s| s.trim() == long)
                .unwrap_or(false)
        },
        3000,
    )
    .await;
    assert!(ok);
}

#[tokio::test]
async fn a_new_tmux_server_gets_path_changes_made_after_start_up() {
    if !has_tmux() {
        return;
    }
    let sock = new_socket("ac-test-env");
    let _k = Kill(sock.clone());
    let t = Tmux::new(&sock);
    let dir = cwd();
    let old = std::env::var("PATH").unwrap_or_default();
    // Ruling: `set_var` is unsafe in Rust 2024. Only the tmux tests of this file read PATH in parallel.
    unsafe { std::env::set_var("PATH", format!("/ac-marker-bin:{old}")) };
    let r = t
        .new_session(
            "ac-env",
            dir.path().to_str().unwrap(),
            &[],
            &["sh".into(), "-c".into(), "echo \"P=$PATH\"; sleep 5".into()],
        )
        .await;
    unsafe { std::env::set_var("PATH", &old) };
    r.unwrap();
    assert!(
        wait_for(
            || async {
                t.capture("ac-env", CaptureOpts::default())
                    .await
                    .unwrap()
                    .contains("P=/ac-marker-bin:")
            },
            2000
        )
        .await
    );
}

#[tokio::test]
async fn sends_its_args_to_the_runner_not_to_a_real_process() {
    let r = FakeRunner::new().on(
        &["list-sessions"],
        Reply {
            out: "a\nb\n".into(),
            ..Default::default()
        },
    );
    let t = Tmux::with_runner("s", Some(r.tmux_runner()), None);
    assert_eq!(t.list().await.unwrap(), ["a", "b"]);
    assert_eq!(r.cmds()[0][..3], ["-L", "s", "list-sessions"]);
}

#[tokio::test]
async fn run_throws_tmux_cmd_failed_on_a_non_zero_code_unless_allow_fail() {
    let r = FakeRunner::new()
        .on(
            &["kill-session"],
            Reply {
                code: 1,
                err: "nope\n".into(),
                ..Default::default()
            },
        )
        .on(
            &["send-keys"],
            Reply {
                code: 1,
                err: "bad\n".into(),
                ..Default::default()
            },
        );
    let t = Tmux::with_runner("s", Some(r.tmux_runner()), None);
    t.kill("x").await.unwrap(); // allow_fail
    let e = t.send_key("x", "a").await.unwrap_err();
    assert!(e.to_string().contains("tmux send-keys failed: bad"), "{e}");
}

fn remote(f: &FakeRunner, up: bool) -> Tmux {
    let f = f.clone();
    let exec: ac_core::tmux::RemoteExec = Arc::new(move |cmd, stdin| {
        let f = f.clone();
        Box::pin(async move {
            if !up {
                return Err("link down".to_string());
            }
            let mut c = vec!["ssh".to_string(), "mac".to_string()];
            c.push(ac_core::shq::sh_join(&cmd));
            let sp = f.spawn();
            Ok::<ExecResult, String>(sp(c, stdin, None).await)
        })
    });
    let attach: ac_core::tmux::AttachFn = Arc::new(|name| {
        vec![
            "ssh".into(),
            "-S".into(),
            "/tmp/sock".into(),
            "-t".into(),
            "mac".into(),
            ac_core::shq::sh_join(&["tmux", "-L", "agent-console", "attach", "-t", name]),
        ]
    });
    remote_tmux_with("agent-console", exec, attach)
}

#[tokio::test]
async fn remote_new_session_runs_ssh_tmux_l_agent_console_new_session_with_quoted_args() {
    let f = FakeRunner::new();
    let t = remote(&f, true);
    let env = vec![("A".to_string(), "b c".to_string())];
    t.new_session("ac-x", "/r/my repo", &env, &["claude".into(), "--x".into()])
        .await
        .unwrap();
    let cmds = f.cmds();
    let c = cmds
        .iter()
        .find(|x| x.last().unwrap().contains("new-session"))
        .unwrap();
    assert_eq!(c[0], "ssh");
    assert!(
        c.last().unwrap().contains(
            "'tmux' '-L' 'agent-console' 'new-session' '-d' '-s' 'ac-x' '-c' '/r/my repo'"
        )
    );
    assert!(c.last().unwrap().contains("'-e' 'A=b c'"));
}

#[tokio::test]
async fn remote_attach_args_starts_with_ssh_s_sock_and_has_t() {
    let f = FakeRunner::new();
    let a = remote(&f, true).attach_args("ac-x");
    assert_eq!(a[..2], ["ssh", "-S"]);
    assert_eq!(a[2], "/tmp/sock");
    assert!(a.contains(&"-t".to_string()));
    assert!(a.last().unwrap().contains("'attach' '-t' 'ac-x'"));
}

#[tokio::test]
async fn remote_a_link_that_is_not_up_throws_but_list_allow_fail_gives_empty() {
    let f = FakeRunner::new();
    let t = remote(&f, false);
    assert_eq!(t.list().await.unwrap(), Vec::<String>::new());
    let e = t.send_key("x", "a").await.unwrap_err();
    assert!(e.to_string().contains("tmux send-keys failed"), "{e}");
}
