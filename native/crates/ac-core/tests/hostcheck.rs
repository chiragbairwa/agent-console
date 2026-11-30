//! Port of `tests/hostcheck.test.ts`.
//! The two `runHostDoctor` tests of that file belong to `doctor.rs` (not ported yet).

mod hl_common;

use ac_core::hostcheck::{Check, check_class, check_host, check_mark};
use ac_core::ssh::{BoxFut, ExecResult, HostLink, LinkOpts, Spawner};
use ac_core::types::Host;
use hl_common::*;
use std::sync::{Arc, Mutex};

type Answers = Vec<(&'static str, ExecResult)>;

fn r(out: &str, code: i32) -> ExecResult {
    res(out, "", code)
}

/// The base answers, with a change `{ ...base, key: v }`: a key that exists keeps its place.
fn with(mut base: Answers, key: &'static str, v: ExecResult) -> Answers {
    match base.iter_mut().find(|(k, _)| *k == key) {
        Some(e) => e.1 = v,
        None => base.push((key, v)),
    }
    base
}
fn with_all(mut base: Answers, more: Vec<(&'static str, ExecResult)>) -> Answers {
    for (k, v) in more {
        base = with(base, k, v);
    }
    base
}

fn base() -> Answers {
    vec![
        ("'uname'", r("Linux\n", 0)),
        ("'curl'", r("200", 0)),
        ("'tmux'", r("tmux 3.4\n", 0)),
        ("'--version'", r("2.0\n", 0)),
    ]
}

fn answer(answers: &Answers, remote: &str) -> ExecResult {
    for (k, v) in answers {
        if remote.contains(k) {
            return v.clone();
        }
    }
    r("ok\n", 0)
}

fn host_tp() -> Host {
    let mut h = host(&["/r"]);
    h.tunnel_port = Some(17878);
    h
}

/// A spawner that answers by the remote command text (the last ssh argument).
fn link(answers: Answers) -> HostLink {
    link_h(answers, host_tp())
}
fn link_h(answers: Answers, h: Host) -> HostLink {
    let spawn: Spawner = Arc::new(
        move |cmd: Vec<String>, _s, _t| -> BoxFut<'static, ExecResult> {
            let remote = cmd.last().cloned().unwrap();
            let a = answer(&answers, &remote);
            Box::pin(async move { a })
        },
    );
    let mut o = LinkOpts::new(7878, "/tmp/ac-hc-test");
    o.spawn = Some(spawn);
    HostLink::new(h, o)
}
async fn up(l: HostLink) -> HostLink {
    l.connect().await;
    l
}
fn find<'a>(c: &'a [Check], id: &str) -> &'a Check {
    c.iter().find(|x| x.id == id).unwrap()
}
fn chk(ok: bool, warn: bool) -> Check {
    Check {
        id: "a".into(),
        ok,
        warn,
        text: String::new(),
    }
}

#[tokio::test]
async fn check_host_linux_host_has_no_sleep_check_ids_in_order() {
    let c = check_host(&up(link(base())).await, 7878).await;
    let ids: Vec<&str> = c.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["ssh", "os", "tmux", "claude", "login", "tunnel", "roots"]
    );
    assert!(c.iter().all(|x| x.ok));
}

#[tokio::test]
async fn check_host_pmset_sleep_1_warns_with_the_pmset_command() {
    let a = with_all(
        base(),
        vec![
            ("'uname'", r("Darwin\n", 0)),
            (
                "'pmset'",
                r(" sleep                1\n displaysleep 10\n", 0),
            ),
        ],
    );
    let c = check_host(&up(link(a)).await, 7878).await;
    let s = find(&c, "sleep");
    assert!(s.warn);
    assert!(s.text.contains("sudo pmset -a sleep 0"));
}

#[tokio::test]
async fn check_host_pmset_sleep_0_is_fine() {
    let a = with_all(
        base(),
        vec![
            ("'uname'", r("Darwin\n", 0)),
            ("'pmset'", r(" sleep                0\n", 0)),
        ],
    );
    let c = check_host(&up(link(a)).await, 7878).await;
    let s = find(&c, "sleep");
    assert!(s.ok);
    assert!(!s.warn);
}

#[tokio::test]
async fn check_host_no_claude_login_warns_with_claude_code_oauth_token() {
    let c = check_host(&up(link(with(base(), "'auth'", r("", 1)))).await, 7878).await;
    let l = find(&c, "login");
    assert!(l.warn);
    assert!(l.text.contains("CLAUDE_CODE_OAUTH_TOKEN"));
}

#[tokio::test]
async fn check_host_tunnel_curl_failure_gives_ok_false_and_uses_the_tunnel_port() {
    let c = check_host(&up(link(with(base(), "'curl'", r("", 7)))).await, 7878).await;
    let t = find(&c, "tunnel");
    assert!(!t.ok);
    assert!(t.text.contains("17878"));
}

#[tokio::test]
async fn check_host_a_missing_root_fails_the_roots_check() {
    let c = check_host(&up(link(with(base(), "'test'", r("", 1)))).await, 7878).await;
    assert!(!find(&c, "roots").ok);
}

// Ruling: the two `runHostDoctor` tests (unknown host exits 1; prints marks, exit 0 on warn only, 1 on
// failure) test `src/doctor.ts`. They belong to `tests/doctor.rs`. The nearest check here is
// `check_mark` (next test) and the warn-only rule in `check_class`.

#[test]
fn check_mark_marks() {
    assert_eq!(
        [
            check_mark(&chk(true, false)),
            check_mark(&chk(true, true)),
            check_mark(&chk(false, false))
        ],
        ["\u{2713}", "!", "\u{2717}"]
    );
}

#[tokio::test]
async fn check_host_tmux_or_claude_not_found_names_the_non_interactive_ssh_path_and_zshenv() {
    let a = with_all(
        base(),
        vec![("'tmux'", r("", 127)), ("'--version'", r("", 127))],
    );
    let c = check_host(&up(link(a)).await, 7878).await;
    for id in ["tmux", "claude"] {
        let x = find(&c, id);
        assert!(!x.ok);
        assert!(x.text.contains(&format!(
            "{id} not found on the PATH of a non-interactive SSH login"
        )));
        assert!(x.text.contains("export PATH=/opt/homebrew/bin:$PATH"));
        assert!(x.text.contains("~/.zshenv"));
    }
}

#[tokio::test]
async fn check_host_a_401_or_403_from_the_console_means_the_tunnel_works() {
    for code in ["401", "403"] {
        let c = check_host(&up(link(with(base(), "'curl'", r(code, 0)))).await, 7878).await;
        assert!(find(&c, "tunnel").ok);
    }
    let c = check_host(&up(link(with(base(), "'curl'", r("000", 7)))).await, 7878).await;
    assert!(!find(&c, "tunnel").ok);
}

#[tokio::test]
async fn check_host_claude_not_found_gives_no_false_not_logged_in_login_is_not_checked() {
    let a = with_all(
        base(),
        vec![("'--version'", r("", 127)), ("'auth'", r("", 127))],
    );
    let c = check_host(&up(link(a)).await, 7878).await;
    let l = find(&c, "login");
    assert!(l.ok && l.warn);
    assert!(!l.text.contains("not logged in"));
    assert!(l.text.contains("cannot be checked"));
}

#[tokio::test]
async fn check_host_the_path_hint_names_local_bin_of_the_native_installer() {
    let c = check_host(
        &up(link(with(base(), "'--version'", r("", 127)))).await,
        7878,
    )
    .await;
    assert!(find(&c, "claude").text.contains("$HOME/.local/bin"));
}

#[test]
fn check_class_a_warning_is_never_painted_as_ok() {
    assert_eq!(
        [
            check_class(&chk(true, false)),
            check_class(&chk(true, true)),
            check_class(&chk(false, false))
        ],
        ["ok", "wn", "bad"]
    );
}

#[tokio::test]
async fn check_host_a_root_with_tilde_is_tested_at_the_home_folder_of_the_host_not_as_a_quoted_tilde()
 {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let b = base();
    let mut h = host_tp();
    h.roots = vec!["~/code".into()];
    let spawn: Spawner = Arc::new(
        move |cmd: Vec<String>, _s, _t| -> BoxFut<'static, ExecResult> {
            let remote = cmd.last().cloned().unwrap();
            let a = if remote.contains("HOME") {
                r("/Users/me", 0)
            } else if remote.contains("'test'") {
                s2.lock().unwrap().push(remote.clone());
                r(
                    "",
                    if remote.contains("'/Users/me/code'") {
                        0
                    } else {
                        1
                    },
                )
            } else {
                match b.iter().find(|(k, _)| remote.contains(k)) {
                    Some((_, v)) => v.clone(),
                    None => r("ok\n", 0),
                }
            };
            Box::pin(async move { a })
        },
    );
    let mut o = LinkOpts::new(7878, "/tmp/ac-hc-test");
    o.spawn = Some(spawn);
    let c = check_host(&up(HostLink::new(h, o)).await, 7878).await;
    assert_eq!(
        *find(&c, "roots"),
        Check {
            id: "roots".into(),
            ok: true,
            warn: false,
            text: "~/code".into()
        }
    );
    assert!(seen.lock().unwrap()[0].contains("'/Users/me/code'"));
}

#[tokio::test]
async fn check_host_no_login_on_macos_names_the_keychain_that_an_ssh_login_cannot_read() {
    let a = with_all(
        base(),
        vec![
            ("'uname'", r("Darwin\n", 0)),
            ("'pmset'", r(" sleep 0\n", 0)),
            ("'auth'", r("", 1)),
        ],
    );
    let c = check_host(&up(link(a)).await, 7878).await;
    let l = find(&c, "login");
    assert!(l.ok && l.warn);
    assert!(l.text.contains("Keychain"));
    assert!(l.text.contains("claude setup-token"));
    assert!(l.text.contains("~/.zshenv"));
}

#[tokio::test]
async fn check_host_the_login_is_not_checked_when_the_claude_check_failed_for_any_reason() {
    let a = with(base(), "'--version'", res("", "timed out", 255));
    let c = check_host(&up(link(a)).await, 7878).await;
    assert_eq!(
        find(&c, "login").text,
        "The login cannot be checked until the claude check passes."
    );
}
