//! The tests of `tests/workers.test.ts` that call `handleTool` or `ensureAdvisor` (5 tests).
//! `workers.rs` had them at registry level only, as stand-ins, while `tools.rs` and `advisor.rs`
//! did not exist. They are here in their original form and are no longer in `workers.rs`.
//!
//! Rulings:
//! - The setup follows `workers.rs`: a paused Tokio clock, one `AC_CONFIG_DIR` for the process, an own
//!   `Store` folder for each test, and the `mkRemote` pool with a fake spawner.
//! - The shell-box tests of `workers.test.ts` that call `handleHook` (the hook server) stay in
//!   `workers.rs`. They wait for the hook server batch.

use std::sync::{Arc, Mutex, OnceLock};

use ac_core::advisor::ensure_advisor;
use ac_core::fakes::{FakeRunner, FakeTmux, Reply};
use ac_core::hostpool::{HostPool, PoolOpts, TmuxPool};
use ac_core::ssh::{BoxFut, Every, ExecResult, HostLink, Spawner};
use ac_core::store::Store;
use ac_core::tools::{ToolBody, ToolResult, handle_tool};
use ac_core::types::{By, Config, Host, Kind, Role};
use ac_core::workers::{Registry, RegistryOpts, SpawnInput};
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

/// Tests that write the session files of the same worker id on a remote host take this lock.
static REMOTE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Ctx {
    tmux: Arc<FakeTmux>,
    dir: tempfile::TempDir,
}

impl Ctx {
    fn new() -> Ctx {
        init_env();
        Ctx {
            tmux: Arc::new(FakeTmux::new()),
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn store(&self) -> Store {
        Store::new(self.dir.path())
    }
    fn cfg(&self) -> Config {
        self.store().load_config()
    }
    fn opts(&self) -> RegistryOpts {
        let mut o = RegistryOpts::new(vec!["/bin/ac".into()], "http://x", "t").start_ok();
        o.inherited_otel_attrs = Some(String::new());
        o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
        o.store = Some(self.store());
        o
    }
}

/// Let the spawned tasks run until each waits again (no clock change).
async fn yield_all() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

fn spawn_in(name: &str, repo: &str) -> SpawnInput {
    SpawnInput::new(name, repo)
}

fn spawn_remote(name: &str, repo: &str) -> SpawnInput {
    let mut i = spawn_in(name, repo);
    i.host = Some("mac".into());
    i
}

async fn tool(
    r: &Registry,
    tmux: &Arc<FakeTmux>,
    caller: &str,
    tool: &str,
    args: Option<Value>,
) -> ToolResult {
    handle_tool(
        r,
        tmux.as_ref(),
        ToolBody {
            caller: caller.into(),
            tool: tool.into(),
            args,
        },
    )
    .await
}

type Rec = Arc<Mutex<Vec<(Vec<String>, Option<String>)>>>;

struct Remote {
    rec: Rec,
    hosts: HostPool,
}

impl Remote {
    fn cmds(&self) -> Vec<String> {
        self.rec
            .lock()
            .unwrap()
            .iter()
            .map(|(c, _)| c.last().cloned().unwrap_or_default())
            .collect()
    }
    /// Connect the mac host and let the discovery task of the 'up' event end.
    async fn up(&self) {
        self.link("mac").connect().await;
        yield_all().await;
    }
    fn link(&self, id: &str) -> HostLink {
        self.hosts.link(id).unwrap()
    }
}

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
        tunnel_port: Some(17878),
        auto_connect: None,
        reconnect: None,
        warn_sleep: None,
        notes: None,
    }
}

fn off_host() -> Host {
    Host {
        id: "off".into(),
        name: "Off".into(),
        ssh: "off".into(),
        tunnel_port: None,
        ..mac()
    }
}

/// `mkRemote`: a pool with two hosts, and a spawner that answers the HOME, SHELL and list-sessions calls.
fn mk_remote(c: &Ctx) -> (Registry, Remote) {
    let runner = FakeRunner::new().on(
        &["ssh", "-S", "--"],
        Reply {
            out: "ok\n".into(),
            ..Default::default()
        },
    );
    let rec: Rec = Default::default();
    let list_out = Arc::new(Mutex::new(String::new()));
    let list_code = Arc::new(Mutex::new(0i32));
    let list_err = Arc::new(Mutex::new(String::new()));
    let shell_out = Arc::new(Mutex::new("/bin/zsh".to_string()));
    let (rec2, lo, lc, le, so) = (
        rec.clone(),
        list_out.clone(),
        list_code.clone(),
        list_err.clone(),
        shell_out.clone(),
    );
    let base = runner.spawn();
    let spawn: Spawner = Arc::new(
        move |cmd: Vec<String>, stdin: Option<String>, ms: Option<u64>| {
            let last = cmd.last().cloned().unwrap_or_default();
            rec2.lock().unwrap().push((cmd.clone(), stdin.clone()));
            let r = if cmd[0] == "ssh" && last.contains("HOME") {
                Some(ExecResult {
                    out: "/Users/me".into(),
                    err: String::new(),
                    code: 0,
                })
            } else if cmd[0] == "ssh" && last.contains("$SHELL") {
                Some(ExecResult {
                    out: so.lock().unwrap().clone(),
                    err: String::new(),
                    code: 0,
                })
            } else if cmd[0] == "ssh" && last.contains("list-sessions") {
                Some(ExecResult {
                    out: lo.lock().unwrap().clone(),
                    err: le.lock().unwrap().clone(),
                    code: *lc.lock().unwrap(),
                })
            } else {
                None
            };
            match r {
                Some(r) => {
                    let f: BoxFut<'static, ExecResult> = Box::pin(async move { r });
                    f
                }
                None => base(cmd, stdin, ms),
            }
        },
    );
    let every: Every = Arc::new(|_, _| Box::new(|| {}));
    let mut po = PoolOpts::new(
        7878,
        c.dir.path().join("ssh").to_string_lossy().into_owned(),
    );
    po.spawn = Some(spawn.clone());
    po.every = Some(every);
    let hosts = HostPool::new(vec![mac(), off_host()], po);
    let mut o = c.opts();
    o.hosts = Some(hosts.clone());
    let tp = TmuxPool::new(c.tmux.clone(), hosts.clone());
    let r = Registry::new(tp, c.cfg(), o);
    (r, Remote { rec, hosts })
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_capture_tool_reads_through_the_worker_host() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let mut adv = spawn_in("Advisor", "/l");
    adv.role = Some(Role::Advisor);
    r.spawn(adv).await.unwrap();
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    tool(
        &r,
        &c.tmux,
        "advisor",
        "read_worker",
        Some(json!({"id": "rem"})),
    )
    .await;
    assert_eq!(c.tmux.of("capture").len(), 0);
    assert!(rm.cmds().iter().any(|s| s.contains("capture-pane")));
}

#[tokio::test(start_paused = true)]
async fn shell_box_send_message_to_a_shell_is_refused() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_in("Nova", "/r")).await.unwrap();
    r.open_shell("mac").await.unwrap();
    r.connect("nova", "shell-mac", By::You);
    let res = tool(
        &r,
        &c.tmux,
        "nova",
        "send_message",
        Some(json!({"to": "shell-mac", "text": "hi"})),
    )
    .await;
    assert_eq!(
        res,
        ToolResult::Err("shell boxes take input only from you".into())
    );
}

#[tokio::test(start_paused = true)]
async fn shell_box_send_to_worker_read_worker_and_interrupt_worker_refuse_a_shell() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let mut cfg = c.cfg();
    cfg.advisor_cwd = "/r".into();
    ensure_advisor(&r, &cfg).await.unwrap();
    r.open_shell("mac").await.unwrap();
    let call = |t: &'static str, a: Value| {
        let (r, tmux) = (r.clone(), c.tmux.clone());
        async move { tool(&r, &tmux, "advisor", t, Some(a)).await }
    };
    assert_eq!(
        call("send_to_worker", json!({"id": "shell-mac", "text": "ls"})).await,
        ToolResult::Err("shell boxes take input only from you".into())
    );
    assert_eq!(
        call("read_worker", json!({"id": "shell-mac"})).await,
        ToolResult::Err("shell boxes are private to you".into())
    );
    assert_eq!(
        call("interrupt_worker", json!({"id": "shell-mac"})).await,
        ToolResult::Err("shell boxes take input only from you".into())
    );
}

#[tokio::test(start_paused = true)]
async fn shell_box_connect_to_a_shell_is_refused_and_deliver_refuses_a_shell_for_any_sender_but_you()
 {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let mut cfg = c.cfg();
    cfg.advisor_cwd = "/r".into();
    ensure_advisor(&r, &cfg).await.unwrap();
    r.spawn(spawn_in("Nova", "/r")).await.unwrap();
    r.open_shell("mac").await.unwrap();
    assert_eq!(
        tool(
            &r,
            &c.tmux,
            "advisor",
            "connect",
            Some(json!({"a": "nova", "b": "shell-mac"}))
        )
        .await,
        ToolResult::Err("shell boxes take input only from you".into())
    );
    for from in ["nova", "advisor"] {
        let e = r
            .deliver(from, "shell-mac", "x")
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(e, "shell boxes take input only from you");
    }
}

#[tokio::test(start_paused = true)]
async fn shell_box_list_connections_leaves_shells_out() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_in("Nova", "/r")).await.unwrap();
    r.spawn(spawn_in("Pal", "/r")).await.unwrap();
    r.open_shell("mac").await.unwrap();
    r.connect("nova", "shell-mac", By::You);
    r.connect("nova", "pal", By::You);
    let res = tool(&r, &c.tmux, "nova", "list_connections", None).await;
    assert_eq!(
        res,
        ToolResult::Ok(json!([{"name": "Pal", "host": "local"}]))
    );
    assert_eq!(r.get("shell-mac").unwrap().kind, Some(Kind::Shell));
}
