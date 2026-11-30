//! Port of `tests/ssh.test.ts`.

mod hl_common;

use ac_core::ssh::{BoxFut, ExecResult, HostLink, LinkOpts, Spawner};
use ac_core::types::{Host, LinkState};
use hl_common::*;
use std::sync::{Arc, Mutex};

fn mac() -> Host {
    Host {
        id: "mac".into(),
        name: "Mac".into(),
        group: None,
        labels: None,
        color: None,
        ssh: "macmini".into(),
        port: None,
        identity_file: None,
        jump: None,
        roots: vec![],
        tunnel_port: None,
        auto_connect: None,
        reconnect: None,
        warn_sleep: None,
        notes: None,
    }
}

fn opts(spawn: Spawner) -> LinkOpts {
    let mut o = LinkOpts::new(7878, "/tmp/ac-ssh-test");
    o.spawn = Some(spawn);
    o
}
fn mk(f: &Fake) -> HostLink {
    HostLink::new(mac(), opts(f.spawner()))
}
fn mk_host(f: &Fake, h: Host) -> HostLink {
    HostLink::new(h, opts(f.spawner()))
}
fn ok_probe(f: Fake) -> Fake {
    f.on(&["ssh", "-S", "--"], res("ok\n", "", 0))
}
fn has(c: &[String], w: &str) -> bool {
    c.iter().any(|x| x == w)
}
fn pos(a: &[String], w: &str) -> usize {
    a.iter().position(|x| x == w).unwrap()
}

#[test]
fn master_args_has_control_master_batch_mode_exit_on_forward_failure_and_the_reverse_tunnel() {
    let a = mk(&Fake::new()).master_args();
    for w in [
        "-M",
        "-N",
        "-o",
        "BatchMode=yes",
        "ExitOnForwardFailure=yes",
        "-R",
        "127.0.0.1:7878:127.0.0.1:7878",
        "macmini",
    ] {
        assert!(has(&a, w), "missing {w}");
    }
    assert_eq!(a.last().unwrap(), "macmini");
    assert!(has(&a, "/tmp/ac-ssh-test/mac.sock"));
    // The exact order of the flags.
    assert_eq!(
        a,
        s(&[
            "ssh",
            "-M",
            "-N",
            "-f",
            "-o",
            "ControlPersist=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "BatchMode=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ConnectTimeout=10",
            "-S",
            "/tmp/ac-ssh-test/mac.sock",
            "-R",
            "127.0.0.1:7878:127.0.0.1:7878",
            "macmini"
        ])
    );
}

#[test]
fn tunnel_port_comes_from_the_profile_when_set() {
    let mut h = mac();
    h.tunnel_port = Some(17878);
    let l = mk_host(&Fake::new(), h);
    assert_eq!(l.tunnel_port(), 17878);
    let a = l.master_args();
    assert_eq!(a[pos(&a, "-R") + 1], "127.0.0.1:17878:127.0.0.1:7878");
}

#[test]
fn port_identity_file_and_jump_map_to_p_i_j() {
    let mut h = mac();
    h.port = Some(2222);
    h.identity_file = Some("/k/id".into());
    h.jump = Some("bastion".into());
    let a = mk_host(&Fake::new(), h).master_args();
    for (f, v) in [("-p", "2222"), ("-i", "/k/id"), ("-J", "bastion")] {
        assert_eq!(a[pos(&a, f) + 1], v);
    }
}

#[test]
fn ssh_args_quotes_the_remote_command_and_adds_t_on_request() {
    let l = mk(&Fake::new());
    assert_eq!(
        l.ssh_args(&["echo", "a b'c"], false),
        s(&[
            "ssh",
            "-S",
            &l.sock(),
            "-o",
            "BatchMode=yes",
            "macmini",
            "--",
            r"'echo' 'a b'\''c'"
        ])
    );
    assert!(has(&l.ssh_args(&["x"], true), "-t"));
}

#[tokio::test]
async fn exec_before_connect_throws_mac_is_not_connected() {
    let e = mk(&Fake::new())
        .exec(&["ls"], None, None)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("Mac is not connected"));
}

#[tokio::test]
async fn connect_master_ok_echo_probe_ok_state_up_and_latency_ms_set() {
    let f = ok_probe(Fake::new());
    let t = Arc::new(Mutex::new(100u64));
    let mut o = opts(f.spawner());
    let t2 = t.clone();
    o.now = Some(Arc::new(move || {
        let mut g = t2.lock().unwrap();
        *g += 7;
        *g
    }));
    let l = HostLink::new(mac(), o);
    l.connect().await;
    assert_eq!(l.state(), LinkState::Up);
    assert_eq!(l.latency_ms(), Some(7));
    // cmds[0] and [1] are the orphan check and its -O exit (the fake master always answers).
    assert_eq!(f.cmds()[2], l.master_args());
    l.exec(&["ls"], Some("in"), None).await.unwrap();
    assert_eq!(f.stdins().last().unwrap().as_deref(), Some("in"));
}

#[tokio::test]
async fn connect_forward_failure_error_naming_the_port_and_tunnel_port() {
    let f = Fake::new().on(
        &["ssh", "-M"],
        res(
            "",
            "Error: remote port forwarding failed for listen port 7878\n",
            255,
        ),
    );
    let l = mk(&f);
    l.connect().await;
    assert_eq!(l.state(), LinkState::Error);
    let e = l.last_error().unwrap();
    assert!(e.contains("7878"));
    assert!(e.contains("Tunnel port"));
}

#[tokio::test]
async fn connect_permission_denied_ssh_agent_or_key_file_no_password() {
    let f = Fake::new().on(
        &["ssh", "-M"],
        res(
            "",
            "macmini: Permission denied (publickey,password).\n",
            255,
        ),
    );
    let l = mk(&f);
    l.connect().await;
    assert_eq!(l.state(), LinkState::Error);
    let e = l.last_error().unwrap();
    assert!(e.contains("ssh-agent or a key file"));
    assert!(e.contains("does not use passwords"));
}

#[tokio::test]
async fn other_failure_last_stderr_line() {
    let f = Fake::new().on(&["ssh", "-M"], res("", "warn\nConnection refused\n", 255));
    let l = mk(&f);
    l.connect().await;
    assert_eq!(l.last_error().as_deref(), Some("Connection refused"));
}

#[tokio::test]
async fn state_changes_emit_a_state_event_disconnect_runs_o_exit() {
    let f = ok_probe(Fake::new());
    let l = mk(&f);
    let seen = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let l2 = l.clone();
    l.on_state(Arc::new(move |_| s2.lock().unwrap().push(l2.state())));
    l.connect().await;
    l.disconnect().await;
    assert_eq!(
        *seen.lock().unwrap(),
        vec![LinkState::Connecting, LinkState::Up, LinkState::Down]
    );
    assert!(f.cmds().iter().any(|c| has(c, "-O") && has(c, "exit")));
}

fn exits(f: &Fake) -> Vec<Vec<String>> {
    f.cmds()
        .into_iter()
        .filter(|c| has(c, "-O") && has(c, "exit"))
        .collect()
}

#[test]
fn connect_timeout_is_in_master_args() {
    let a = mk(&Fake::new()).master_args();
    assert_eq!(a[pos(&a, "ConnectTimeout=10") - 1], "-o");
}

#[tokio::test]
async fn a_spawner_that_never_answers_ends_in_error_not_stuck() {
    let never: Spawner =
        Arc::new(|_c, _s, _t| -> BoxFut<'static, ExecResult> { Box::pin(std::future::pending()) });
    let mut o = opts(never);
    o.timeout_ms = Some(20);
    let l = HostLink::new(mac(), o);
    l.connect().await;
    assert_eq!(l.state(), LinkState::Error);
    assert_eq!(
        l.last_error().as_deref(),
        Some("Mac did not answer in time")
    );
}

#[tokio::test]
async fn o_check_fails_master_is_stopped_with_o_exit() {
    let f = Fake::new().on(&["ssh", "-O", "check"], res("", "no master", 255));
    let l = mk(&f);
    l.connect().await;
    assert_eq!(l.state(), LinkState::Error);
    assert_eq!(exits(&f).len(), 1);
}

#[tokio::test]
async fn probe_fails_master_is_stopped_with_o_exit() {
    let f = Fake::new().on(&["ssh", "-S", "--"], res("", "boom", 1));
    let l = mk(&f);
    l.connect().await;
    assert_eq!(l.state(), LinkState::Error);
    // Count from the new master on: the -O exit before it is for an orphan master.
    let cmds = f.cmds();
    let mi = cmds.iter().position(|c| has(c, "-M")).unwrap();
    let n = cmds[mi..]
        .iter()
        .filter(|c| has(c, "-O") && has(c, "exit"))
        .count();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn connect_while_up_does_nothing() {
    let f = ok_probe(Fake::new());
    let l = mk(&f);
    l.connect().await;
    let n = f.cmds().len();
    l.connect().await;
    assert_eq!(f.cmds().len(), n);
}

#[tokio::test]
async fn exec_passes_a_per_call_timeout_to_the_spawner() {
    let seen: Arc<Mutex<Vec<Option<u64>>>> = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let sp: Spawner = Arc::new(move |_c, _s, t| -> BoxFut<'static, ExecResult> {
        s2.lock().unwrap().push(t);
        Box::pin(async { res("ok\n", "", 0) })
    });
    let l = HostLink::new(mac(), opts(sp));
    l.connect().await;
    l.exec(&["x"], None, Some(123456)).await.unwrap();
    assert_eq!(*seen.lock().unwrap().last().unwrap(), Some(123456));
}

#[tokio::test]
async fn home_reads_home_once_and_caches_it() {
    let f = ok_probe(Fake::new());
    let l = mk(&f);
    l.connect().await;
    let seen: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    l.set_spawner(Arc::new(move |c, _s, _t| -> BoxFut<'static, ExecResult> {
        s2.lock().unwrap().push(c);
        Box::pin(async { res("/Users/me", "", 0) })
    }));
    assert_eq!(l.home().await.unwrap(), "/Users/me");
    assert_eq!(l.home().await.unwrap(), "/Users/me");
    let g = seen.lock().unwrap();
    assert_eq!(g.len(), 1);
    assert!(g[0].last().unwrap().contains("HOME"));
}

/// A spawner whose answer to -O check the test can change.
struct Switchable {
    check_code: Arc<Mutex<i32>>,
    cmds: Arc<Mutex<Vec<Vec<String>>>>,
}
impl Switchable {
    fn new() -> Self {
        Switchable {
            check_code: Arc::new(Mutex::new(0)),
            cmds: Arc::new(Mutex::new(vec![])),
        }
    }
    fn spawner(&self) -> Spawner {
        let (cc, cmds) = (self.check_code.clone(), self.cmds.clone());
        Arc::new(move |cmd, _s, _t| -> BoxFut<'static, ExecResult> {
            cmds.lock().unwrap().push(cmd.clone());
            let code = *cc.lock().unwrap();
            Box::pin(async move {
                if has(&cmd, "-O") && has(&cmd, "check") {
                    return res("", if code != 0 { "no master" } else { "" }, code);
                }
                if has(&cmd, "--") {
                    return res("ok\n", "", 0);
                }
                res("", "", 0)
            })
        })
    }
    fn cmds(&self) -> Vec<Vec<String>> {
        self.cmds.lock().unwrap().clone()
    }
}

/// The probe answers ok. Every other remote command ends with `code`.
fn exec_code(code: i32) -> Spawner {
    Arc::new(move |cmd, _s, _t| -> BoxFut<'static, ExecResult> {
        let last = cmd.last().cloned().unwrap_or_default();
        Box::pin(async move {
            if last.contains("'echo'") {
                return res("ok\n", "", 0);
            }
            if cmd.iter().any(|c| c == "--") {
                return res("", "Connection reset", code);
            }
            res("", "", 0)
        })
    })
}

fn with_every(sp: Spawner, t: &FakeEvery) -> HostLink {
    let mut o = opts(sp);
    o.every = Some(t.every());
    HostLink::new(mac(), o)
}

mod master_watch {
    use super::*;

    #[tokio::test]
    async fn an_up_link_runs_o_check_every_15000_ms_a_failed_check_error_mac_lost_the_connection() {
        let t = FakeEvery::new();
        let sw = Switchable::new();
        let l = with_every(sw.spawner(), &t);
        l.connect().await;
        assert_eq!(l.state(), LinkState::Up);
        assert_eq!(t.ms(), 15000);
        let n = sw.cmds().len();
        t.fire();
        flush().await;
        assert_eq!(
            sw.cmds()[n..].to_vec(),
            vec![s(&["ssh", "-S", &l.sock(), "-O", "check", "macmini"])]
        );
        assert_eq!(l.state(), LinkState::Up);
        *sw.check_code.lock().unwrap() = 255;
        t.fire();
        flush().await;
        assert_eq!(l.state(), LinkState::Error);
        assert_eq!(l.last_error().as_deref(), Some("Mac lost the connection"));
        assert_eq!(t.stops(), 1);
    }

    #[tokio::test]
    async fn disconnect_stops_the_watch() {
        let t = FakeEvery::new();
        let l = with_every(Switchable::new().spawner(), &t);
        l.connect().await;
        l.disconnect().await;
        assert_eq!(t.stops(), 1);
        assert!(!t.has_fn());
    }

    #[tokio::test]
    async fn an_exec_that_ends_with_ssh_code_255_error_mac_lost_the_connection_the_result_still_returns()
     {
        let l = with_every(exec_code(255), &FakeEvery::new());
        l.connect().await;
        assert_eq!(l.state(), LinkState::Up);
        let r = l.exec(&["ls"], None, None).await.unwrap();
        assert_eq!(r.code, 255);
        assert_eq!(l.state(), LinkState::Error);
        assert_eq!(l.last_error().as_deref(), Some("Mac lost the connection"));
    }

    #[tokio::test]
    async fn an_exec_with_another_failure_code_keeps_the_link_up() {
        let l = with_every(exec_code(2), &FakeEvery::new());
        l.connect().await;
        l.exec(&["ls"], None, None).await.unwrap();
        assert_eq!(l.state(), LinkState::Up);
    }
}

mod orphan_master {
    use super::*;

    #[tokio::test]
    async fn connect_first_runs_o_check_a_master_that_answers_gets_o_exit_before_the_new_master_starts()
     {
        let sw = Switchable::new();
        let l = with_every(sw.spawner(), &FakeEvery::new());
        l.connect().await;
        assert_eq!(
            sw.cmds()[..3].to_vec(),
            vec![
                s(&["ssh", "-S", &l.sock(), "-O", "check", "macmini"]),
                s(&["ssh", "-S", &l.sock(), "-O", "exit", "macmini"]),
                l.master_args(),
            ]
        );
        assert_eq!(l.state(), LinkState::Up);
    }

    #[tokio::test]
    async fn no_master_answers_and_a_stale_socket_file_exists_the_file_is_removed_no_o_exit() {
        let dir = tempfile::tempdir().unwrap();
        let sw = Switchable::new();
        *sw.check_code.lock().unwrap() = 255;
        let mut o = opts(sw.spawner());
        o.sock_dir = dir.path().to_string_lossy().into();
        o.every = Some(FakeEvery::new().every());
        let l = HostLink::new(mac(), o);
        std::fs::write(l.sock(), "").unwrap();
        let seen: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
        let (s2, inner, sock) = (seen.clone(), sw.spawner(), l.sock());
        l.set_spawner(Arc::new(move |cmd, st, t| {
            if has(&cmd, "-M") {
                *s2.lock().unwrap() = Some(std::path::Path::new(&sock).exists());
            }
            inner(cmd, st, t)
        }));
        l.connect().await;
        assert_eq!(*seen.lock().unwrap(), Some(false));
        assert_eq!(sw.cmds()[1], l.master_args());
    }
}

mod disconnect_during_connect {
    use super::*;

    #[tokio::test]
    async fn a_disconnect_while_the_master_starts_ends_in_down_not_up_and_stops_the_master() {
        let cell: Arc<Mutex<Option<HostLink>>> = Arc::new(Mutex::new(None));
        let f = ok_probe(Fake::new());
        let (inner, c2) = (f.spawner(), cell.clone());
        let sp: Spawner = Arc::new(move |cmd, st, t| -> BoxFut<'static, ExecResult> {
            let (inner, c2) = (inner.clone(), c2.clone());
            Box::pin(async move {
                let r = inner(cmd.clone(), st, t).await;
                if has(&cmd, "-M") {
                    let l = c2.lock().unwrap().clone().unwrap();
                    l.disconnect().await;
                }
                r
            })
        });
        let l = with_every(sp, &FakeEvery::new());
        *cell.lock().unwrap() = Some(l.clone());
        let seen = Arc::new(Mutex::new(vec![]));
        let (s2, l2) = (seen.clone(), l.clone());
        l.on_state(Arc::new(move |_| s2.lock().unwrap().push(l2.state())));
        l.connect().await;
        assert_eq!(l.state(), LinkState::Down);
        assert!(!seen.lock().unwrap().contains(&LinkState::Up));
        let cmds = f.cmds();
        let mi = cmds.iter().position(|c| has(c, "-M")).unwrap();
        assert!(cmds[mi + 1..].iter().filter(|c| has(c, "exit")).count() >= 1);
        // Ruling: the TS check `includes('echo')` tests one array element, so it never fails.
        // Here the check is on the quoted probe text, which is a real check.
        assert!(!cmds.iter().any(|c| c.last().unwrap().contains("'echo'")));
    }
}
