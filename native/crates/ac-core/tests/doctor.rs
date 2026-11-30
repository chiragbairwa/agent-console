//! Port of `tests/doctor.test.ts` and the two `runHostDoctor` tests of `tests/hostcheck.test.ts`.
//! No test uses the real config folder. Port tests bind a free port (port 0).

mod hl_common;

use ac_core::doctor::{
    Check, DoctorOpts, Fetch, HostDoctorOpts, HttpResp, MakeLink, host_doctor, run_doctor,
    run_host_doctor,
};
use ac_core::paths::Platform;
use ac_core::ssh::{BoxFut, ExecResult, HostLink, LinkOpts, Spawner};
use ac_core::types::Host;
use hl_common::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

const TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn opts() -> (DoctorOpts, tempfile::TempDir) {
    let cfg = tempfile::tempdir().unwrap();
    let o = DoctorOpts {
        config_dir: Some(cfg.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    (o, cfg)
}

fn names(c: &[Check]) -> Vec<&str> {
    c.iter().map(|x| x.name.as_str()).collect()
}

fn find<'a>(c: &'a [Check], n: &str) -> Option<&'a Check> {
    c.iter().find(|x| x.name == n)
}

fn empty_path() -> (String, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    (d.path().to_string_lossy().into_owned(), d)
}

fn resp(status: u16, body: &str) -> Result<HttpResp, String> {
    Ok(HttpResp {
        status,
        body: body.into(),
    })
}

#[tokio::test]
async fn run_doctor_returns_the_six_named_checks_with_boolean_ok() {
    let (o, _c) = opts();
    let checks = run_doctor(None, 0, o).await;
    assert_eq!(
        names(&checks),
        ["bun", "tmux", "claude", "codex", "config-dir", "port"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn run_doctor_missing_codex_is_a_warning_missing_claude_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("claude");
    std::fs::write(&fake, "#!/bin/sh\necho 1.0\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (o, _c) = opts();
    let checks = run_doctor(Some(&dir.path().to_string_lossy()), 0, o).await;
    let codex = find(&checks, "codex").unwrap();
    assert!(codex.ok && codex.warn);
    assert_eq!(
        codex.detail,
        "codex not found on PATH (Codex workers will not start)"
    );
    assert!(find(&checks, "claude").unwrap().ok);
    let (p, _d) = empty_path();
    let (o, _c) = opts();
    let checks = run_doctor(Some(&p), 0, o).await;
    let claude = find(&checks, "claude").unwrap();
    assert!(!claude.ok);
    assert_eq!(
        claude.detail,
        "claude not found on PATH. Install Claude Code."
    );
}

#[tokio::test]
async fn run_doctor_tmux_check_fails_with_an_install_hint_when_tmux_is_not_on_path() {
    let (p, _d) = empty_path();
    let (o, _c) = opts();
    let checks = run_doctor(Some(&p), 0, o).await;
    let tmux = find(&checks, "tmux").unwrap();
    assert!(!tmux.ok);
    assert!(tmux.detail.contains("sudo apt install tmux"));
}

// ---- hostDoctor ----

fn mac() -> Host {
    host(&[])
}

type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

fn fetch_fn(
    seen: Seen,
    f: impl Fn(&str) -> Result<HttpResp, String> + Send + Sync + 'static,
) -> Fetch {
    Arc::new(move |url, token, _ms| {
        seen.lock().unwrap().push((url.clone(), token));
        let r = f(&url);
        Box::pin(async move { r })
    })
}

type Lines = Arc<Mutex<Vec<String>>>;
type PrintFn = Arc<dyn Fn(&str) + Send + Sync>;

fn printer() -> (Lines, PrintFn) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let l2 = lines.clone();
    (
        lines,
        Arc::new(move |s: &str| l2.lock().unwrap().push(s.into())),
    )
}

fn host_opts(hosts: Vec<Host>, port: u16, fetch: Fetch) -> HostDoctorOpts {
    HostDoctorOpts {
        hosts,
        port,
        token: TOKEN.into(),
        sock_dir: "/tmp/ac-doc".into(),
        fetch: Some(fetch),
        make_link: None,
        print: None,
    }
}

#[tokio::test]
async fn host_doctor_a_running_console_answers_its_checks_are_printed_and_no_ssh_link_starts() {
    let seen: Seen = Default::default();
    let fetch = fetch_fn(seen.clone(), |url| {
        if url.ends_with("/api/health") {
            resp(200, r#"{"ok":true}"#)
        } else {
            resp(
                200,
                r#"[{"id":"ssh","ok":true,"text":"connected, 9 ms"},{"id":"tmux","ok":true,"text":"tmux 3.4"}]"#,
            )
        }
    });
    let (lines, print) = printer();
    let made = Arc::new(Mutex::new(0));
    let m2 = made.clone();
    let make: MakeLink = Arc::new(move |_h, _d| {
        *m2.lock().unwrap() += 1;
        panic!("no");
    });
    let mut o = host_opts(vec![mac()], 7999, fetch);
    o.print = Some(print);
    o.make_link = Some(make);
    assert_eq!(host_doctor("mac", o).await, 0);
    assert_eq!(*made.lock().unwrap(), 0);
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(),
        [
            "http://127.0.0.1:7999/api/health",
            "http://127.0.0.1:7999/api/hosts/mac/check"
        ]
    );
    assert!(seen.iter().all(|s| s.1.as_deref() == Some(TOKEN)));
    let lines = lines.lock().unwrap();
    assert!(lines[0].contains("connected, 9 ms"));
    assert_eq!(lines.len(), 2);
}

#[tokio::test]
async fn host_doctor_a_running_console_that_does_not_know_the_host_gives_unknown_host_code_1() {
    let fetch = fetch_fn(Default::default(), |url| {
        if url.ends_with("/api/health") {
            resp(200, r#"{"ok":true}"#)
        } else {
            resp(404, r#"{"error":"unknown host"}"#)
        }
    });
    let (lines, print) = printer();
    let mut o = host_opts(vec![], 1, fetch);
    o.print = Some(print);
    assert_eq!(host_doctor("nope", o).await, 1);
    assert!(
        lines
            .lock()
            .unwrap()
            .join("\n")
            .contains("unknown host nope")
    );
}

#[tokio::test]
async fn host_doctor_no_console_running_a_private_socket_folder_is_used_and_only_that_master_gets_exit()
 {
    let fetch = fetch_fn(Default::default(), |_| Err("ECONNREFUSED".into()));
    let f = Fake::new().on(&["ssh", "-O", "check"], res("", "no master", 255));
    let dirs = Arc::new(Mutex::new(Vec::<String>::new()));
    let (d2, sp) = (dirs.clone(), f.spawner());
    let make: MakeLink = Arc::new(move |h, sock_dir| {
        d2.lock().unwrap().push(sock_dir.to_string());
        let mut lo = LinkOpts::new(7878, sock_dir);
        lo.spawn = Some(sp.clone());
        HostLink::new(h.clone(), lo)
    });
    let (lines, print) = printer();
    let mut o = host_opts(vec![mac()], 7878, fetch);
    o.print = Some(print);
    o.make_link = Some(make);
    assert_eq!(host_doctor("mac", o).await, 1);
    let want = format!("/tmp/ac-doc/doctor-{}", std::process::id());
    assert_eq!(*dirs.lock().unwrap(), std::slice::from_ref(&want));
    let cmds = f.cmds();
    let socks: Vec<String> = cmds
        .iter()
        .filter_map(|c| {
            let i = c.iter().position(|x| x == "-S")?;
            c.get(i + 1).cloned()
        })
        .collect();
    assert!(socks.iter().all(|s| *s == format!("{want}/mac.sock")));
    assert!(cmds.iter().any(|c| c.iter().any(|x| x == "exit")));
    assert!(lines.lock().unwrap().join("\n").contains("ssh"));
}

#[tokio::test]
async fn host_doctor_no_console_running_and_no_such_host_in_the_config_gives_unknown_host_code_1() {
    let fetch = fetch_fn(Default::default(), |_| Err("ECONNREFUSED".into()));
    let (lines, print) = printer();
    let mut o = host_opts(vec![mac()], 1, fetch);
    o.print = Some(print);
    assert_eq!(host_doctor("nope", o).await, 1);
    assert_eq!(*lines.lock().unwrap(), ["✗ unknown host nope"]);
}

// ---- run_doctor port check ----

/// A server on a free port. It answers every request with this status and body.
fn serve(body: &'static str, status: u16) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = write!(
                s,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

async fn port_check(port: u16, mut o: DoctorOpts) -> Check {
    let cfg = tempfile::tempdir().unwrap();
    o.config_dir = Some(cfg.path().to_string_lossy().into_owned());
    find(&run_doctor(Some(""), port, o).await, "port")
        .unwrap()
        .clone()
}

#[tokio::test]
async fn run_doctor_port_used_by_the_running_agent_console_403_forbidden_without_a_token_is_ok() {
    let port = serve("Forbidden", 403);
    let c = port_check(port, DoctorOpts::default()).await;
    assert_eq!(
        c,
        Check {
            name: "port".into(),
            ok: true,
            warn: false,
            detail: format!("{port} used by the running Agent Console")
        }
    );
}

#[tokio::test]
async fn run_doctor_200_ok_true_from_api_health_is_the_console_too_the_check_asks_api_health() {
    let asked = Arc::new(Mutex::new(String::new()));
    let a2 = asked.clone();
    let fetch: Fetch = Arc::new(move |url, _t, _ms| {
        *a2.lock().unwrap() = url;
        Box::pin(async { resp(200, r#"{"ok":true}"#) })
    });
    // A held listener: the port is in use, and nobody answers.
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let o = DoctorOpts {
        fetch: Some(fetch),
        ..Default::default()
    };
    assert!(port_check(port, o).await.ok);
    assert_eq!(
        *asked.lock().unwrap(),
        format!("http://127.0.0.1:{port}/api/health")
    );
}

#[tokio::test]
async fn run_doctor_port_used_by_another_program_stays_not_ok() {
    let port = serve("<html>other</html>", 200);
    let c = port_check(port, DoctorOpts::default()).await;
    assert_eq!(
        c,
        Check {
            name: "port".into(),
            ok: false,
            warn: false,
            detail: format!("{port} is in use (is agent-console already running?)")
        }
    );
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let p2 = held.local_addr().unwrap().port();
    let fail: Fetch = Arc::new(|_u, _t, _m| Box::pin(async { Err("refused".to_string()) }));
    let o = DoctorOpts {
        fetch: Some(fail),
        ..Default::default()
    };
    assert!(!port_check(p2, o).await.ok);
}

// ---- run_doctor folder access (macOS) ----

fn eperm(p: &str) -> std::io::Result<()> {
    if p.contains("Desktop") {
        Err(std::io::Error::from_raw_os_error(1))
    } else {
        Ok(())
    }
}

fn folder_opts(
    platform: Platform,
    folders: &[&str],
    rd: fn(&str) -> std::io::Result<()>,
) -> (DoctorOpts, tempfile::TempDir) {
    let (mut o, c) = opts();
    o.platform = Some(platform);
    o.folders = folders.iter().map(|s| s.to_string()).collect();
    o.read_dir = Some(Arc::new(rd));
    (o, c)
}

#[tokio::test]
async fn run_doctor_on_macos_a_blocked_root_or_advisor_cwd_is_a_warning_with_the_system_settings_hint()
 {
    let (o, _c) = folder_opts(
        Platform::Darwin,
        &["/Users/me/code", "/Users/me/Desktop/app"],
        eperm,
    );
    let checks = run_doctor(Some(""), 0, o).await;
    assert_eq!(
        find(&checks, "folders").unwrap(),
        &Check {
            name: "folders".into(),
            ok: true,
            warn: true,
            detail: "macOS blocks access to /Users/me/Desktop/app. Give Agent Console access in System Settings → Privacy & Security → Files and Folders (or Full Disk Access), then restart the session.".into()
        }
    );
}

#[tokio::test]
async fn run_doctor_on_macos_readable_folders_pass() {
    let (o, _c) = folder_opts(
        Platform::Darwin,
        &["/Users/me/code", "/Users/me/code"],
        |_| Ok(()),
    );
    let checks = run_doctor(Some(""), 0, o).await;
    assert_eq!(
        find(&checks, "folders").unwrap(),
        &Check {
            name: "folders".into(),
            ok: true,
            warn: false,
            detail: "the roots and advisorCwd are readable".into()
        }
    );
}

#[tokio::test]
async fn run_doctor_on_linux_there_is_no_folder_check() {
    let (o, _c) = folder_opts(Platform::Linux, &["/x/Desktop"], eperm);
    let checks = run_doctor(Some(""), 0, o).await;
    assert!(find(&checks, "folders").is_none());
}

// ---- the two runHostDoctor tests of hostcheck.test.ts ----

fn answers_link(answers: Vec<(&'static str, ExecResult)>) -> HostLink {
    let spawn: Spawner = Arc::new(
        move |cmd: Vec<String>, _s, _t| -> BoxFut<'static, ExecResult> {
            let remote = cmd.last().cloned().unwrap();
            let a = answers
                .iter()
                .find(|(k, _)| remote.contains(k))
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| res("ok\n", "", 0));
            Box::pin(async move { a })
        },
    );
    let mut o = LinkOpts::new(7878, "/tmp/ac-hc-test");
    o.spawn = Some(spawn);
    let mut h = host(&["/r"]);
    h.tunnel_port = Some(17878);
    HostLink::new(h, o)
}

fn base() -> Vec<(&'static str, ExecResult)> {
    vec![
        ("'uname'", res("Linux\n", "", 0)),
        ("'curl'", res("200", "", 0)),
        ("'tmux'", res("tmux 3.4\n", "", 0)),
        ("'--version'", res("2.0\n", "", 0)),
    ]
}

#[tokio::test]
async fn run_host_doctor_unknown_host_exits_1() {
    let (lines, print) = printer();
    assert_eq!(run_host_doctor(None, "x", 7878, &*print).await, 1);
    assert!(lines.lock().unwrap()[0].contains("unknown host x"));
}

#[tokio::test]
async fn run_host_doctor_prints_marks_exit_0_on_warn_only_1_on_failure() {
    let (lines, print) = printer();
    let mut a = vec![("'auth'", res("", "", 1))];
    a.extend(base());
    let ok = answers_link(a);
    // The TS test connects first and disconnects. The doctor then connects again.
    ok.connect().await;
    ok.disconnect().await;
    assert_eq!(run_host_doctor(Some(&ok), "mac", 7878, &*print).await, 0);
    {
        let l = lines.lock().unwrap();
        assert!(l.iter().any(|x| x.starts_with("! login")));
        assert!(l.iter().any(|x| x.starts_with("✓ ssh")));
    }
    let mut b = vec![("'curl'", res("", "", 7))];
    b.extend(base());
    let bad = answers_link(b);
    let (l2, print2) = printer();
    assert_eq!(run_host_doctor(Some(&bad), "mac", 7878, &*print2).await, 1);
    assert!(l2.lock().unwrap().iter().any(|x| x.starts_with("✗ tunnel")));
}
