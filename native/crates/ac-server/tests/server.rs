//! Port of `tests/server.test.ts` (84 tests). The names are the TS names in snake_case.
//!
//! Rulings:
//! - Each test starts a real server on a free port and talks to it over HTTP (`reqwest`) and
//!   WebSocket (`tokio-tungstenite`). The tmux is a `FakeTmux`. The config folder is a temp folder.
//! - `a body beforeStart is ignored`: Rust cannot wrap `reg.spawn`. The test checks the result:
//!   the worker has the role `worker`, and the body fields `beforeStart` and `evil` change nothing.
//! - `defaultWorkerAgent`: the registry keeps its own copy of the config. The tests set the field
//!   in the config of the server, which is the config that the route reads.
//! - The MCP tests send JSON-RPC over HTTP by hand. There is no MCP client SDK in Rust.
//! - The tests that block a new tmux session use `GateTmux`, a `FakeTmux` with a gate.
//! - Timers are real. The sleeps are short.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ac_core::fakes::FakeTmux;
use ac_core::hostpool::{HostPool, PoolOpts};
use ac_core::ssh::{ExecResult, Spawner};
use ac_core::store::Store;
use ac_core::tmux::{CaptureOpts, TmuxApi};
use ac_core::types::{Config, Host, LinkState, NeedKind, Role, Status};
use ac_core::workers::{NeedDecision, NewNeed, Registry, RegistryOpts, Seat, SpawnInput};
use ac_server::routes::{ServerHandle, ServerOpts, start_server};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMsg;

const TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AUTH: (&str, &str) = ("x-ac-token", TOKEN);

/// The pid of the fake outside session. It is above the Linux `pid_max`, so no
/// process has it: `env_of` then reads no environment. With the pid of the test
/// process, an `AC_ID` from the shell (a run inside a console worker) hides the
/// session, because `/proc/<pid>/environ` keeps the start environment.
const EXT_PID: u32 = 999_999_999;

static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();

/// The log of the fake `code` command.
fn code_log() -> PathBuf {
    init_env();
    DIR.get().unwrap().path().join("code.log")
}

fn init_env() {
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        // SAFETY: this runs one time, before a test reads the variable.
        unsafe {
            std::env::set_var("AC_CONFIG_DIR", d.path());
            // A fake `code` comes first on PATH, so open-editor never starts the real editor.
            let bin = d.path().join("fake-bin");
            std::fs::create_dir_all(&bin).unwrap();
            #[cfg(windows)]
            std::fs::write(
                bin.join("code.cmd"),
                format!(
                    "@echo off\r\n>>\"{}\" echo %~1\r\n",
                    d.path().join("code.log").display()
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let code = bin.join("code");
                std::fs::write(
                    &code,
                    format!(
                        "#!/bin/sh\necho \"$@\" >> '{}'\n",
                        d.path().join("code.log").display()
                    ),
                )
                .unwrap();
                std::fs::set_permissions(&code, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let path = std::env::var_os("PATH").unwrap_or_default();
            let paths = std::iter::once(bin).chain(std::env::split_paths(&path));
            std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
            // The console sets AC_ID in a session. A session file of a managed process is skipped then.
            std::env::remove_var("AC_ID");
        }
        d
    });
}

// ---------- a FakeTmux with a gate on new sessions ----------

struct GateTmux {
    inner: FakeTmux,
    block: AtomicBool,
    pending: Mutex<Vec<oneshot::Sender<()>>>,
}

impl GateTmux {
    fn new() -> Arc<Self> {
        Arc::new(GateTmux {
            inner: FakeTmux::new(),
            block: AtomicBool::new(false),
            pending: Mutex::new(vec![]),
        })
    }
    fn of(&self, f: &str) -> Vec<ac_core::fakes::FakeCall> {
        self.inner.of(f)
    }
    fn block_new(&self) {
        self.block.store(true, Ordering::SeqCst);
    }
    /// Let every waiting new session go on. New sessions keep waiting until `unblock`.
    fn release(&self) {
        for tx in self.pending.lock().unwrap().drain(..) {
            let _ = tx.send(());
        }
    }
    fn unblock(&self) {
        self.block.store(false, Ordering::SeqCst);
        self.release();
    }
}

#[async_trait::async_trait]
impl TmuxApi for GateTmux {
    fn socket(&self) -> String {
        self.inner.socket()
    }
    async fn new_session(
        &self,
        name: &str,
        cwd: &str,
        env: &[(String, String)],
        cmd: &[String],
    ) -> anyhow::Result<()> {
        if self.block.load(Ordering::SeqCst) {
            let (tx, rx) = oneshot::channel();
            self.pending.lock().unwrap().push(tx);
            let _ = rx.await;
        }
        self.inner.new_session(name, cwd, env, cmd).await
    }
    async fn configure(&self) -> anyhow::Result<()> {
        self.inner.configure().await
    }
    async fn list(&self) -> anyhow::Result<Vec<String>> {
        self.inner.list().await
    }
    async fn has(&self, n: &str) -> anyhow::Result<bool> {
        self.inner.has(n).await
    }
    async fn kill(&self, n: &str) -> anyhow::Result<()> {
        self.inner.kill(n).await
    }
    async fn send_text(&self, n: &str, t: &str) -> anyhow::Result<()> {
        self.inner.send_text(n, t).await
    }
    async fn send_key(&self, n: &str, k: &str) -> anyhow::Result<()> {
        self.inner.send_key(n, k).await
    }
    async fn capture(&self, n: &str, o: CaptureOpts) -> anyhow::Result<String> {
        self.inner.capture(n, o).await
    }
    fn attach_args(&self, n: &str) -> Vec<String> {
        if cfg!(windows) {
            vec!["cmd.exe".into(), "/D".into(), "/Q".into()]
        } else {
            self.inner.attach_args(n)
        }
    }
}

// ---------- the context ----------

struct Ctx {
    reg: Registry,
    tmux: Arc<GateTmux>,
    server: ServerHandle,
    base: String,
    root: PathBuf,
    sessions: PathBuf,
    store: Store,
    cfg: Config,
    _dirs: Vec<tempfile::TempDir>,
}

fn mk_registry(
    tmux: &Arc<GateTmux>,
    cfg: &Config,
    store: &Store,
    sessions: &Path,
    hosts: Option<HostPool>,
) -> Registry {
    let mut o = RegistryOpts::new(vec!["/b".into()], "u", TOKEN).start_ok();
    o.inherited_otel_attrs = Some(String::new());
    o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
    o.store = Some(store.clone());
    o.sessions_dir = Some(sessions.to_path_buf());
    o.alive = Some(Arc::new(|_| true));
    o.ancestors = Some(vec![]);
    o.proc_start_of = Some(Arc::new(|_| Some("1".to_string())));
    o.cmdline_of = Some(Arc::new(|_| "claude".to_string()));
    o.hosts = hosts;
    let api: Arc<dyn TmuxApi> = tmux.clone();
    Registry::local(api, cfg.clone(), o)
}

async fn setup() -> Ctx {
    setup_with(|_| {}).await
}

/// `f` changes the config of the server. The registry keeps the original config.
async fn setup_with(f: impl FnOnce(&mut Config)) -> Ctx {
    init_env();
    let cfg_dir = tempfile::tempdir().unwrap();
    let store = Store::new(cfg_dir.path());
    let root_dir = tempfile::tempdir().unwrap();
    let root = root_dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("RepoA").join(".git")).unwrap();
    std::fs::create_dir_all(root.join("NotRepo")).unwrap();
    let sess_dir = tempfile::tempdir().unwrap();
    let sessions = sess_dir.path().to_path_buf();
    let pid = EXT_PID;
    std::fs::write(
        sessions.join(format!("{pid}.json")),
        json!({ "pid": pid, "sessionId": "ext-1", "cwd": "/r/Acme.Atlas", "name": "atlas-tab",
            "status": "busy", "kind": "interactive", "startedAt": 1, "procStart": "1" })
        .to_string(),
    )
    .unwrap();
    let mut cfg = store.load_config();
    cfg.roots = vec![root.to_string_lossy().into_owned()];
    let tmux = GateTmux::new();
    let reg = mk_registry(&tmux, &cfg, &store, &sessions, None);
    reg.spawn(SpawnInput::new("Nova", repo_a(&root)))
        .await
        .unwrap();
    let mut scfg = cfg.clone();
    f(&mut scfg);
    let server = start_server(ServerOpts {
        reg: reg.clone(),
        cfg: scfg,
        token: TOKEN.into(),
        port: 0,
        hosts: None,
        hostname: None,
    })
    .await
    .unwrap();
    let base = format!("http://127.0.0.1:{}", server.port());
    Ctx {
        reg,
        tmux,
        server,
        base,
        root,
        sessions,
        store,
        cfg,
        _dirs: vec![cfg_dir, root_dir, sess_dir],
    }
}

fn repo_a(root: &Path) -> String {
    root.join("RepoA").to_string_lossy().into_owned()
}

impl Ctx {
    fn repo(&self) -> String {
        repo_a(&self.root)
    }
    /// A second server for the same registry.
    async fn server2(
        &self,
        reg: Registry,
        cfg: Config,
        hosts: Option<HostPool>,
    ) -> (ServerHandle, String) {
        let s = start_server(ServerOpts {
            reg,
            cfg,
            token: TOKEN.into(),
            port: 0,
            hosts,
            hostname: None,
        })
        .await
        .unwrap();
        let b = format!("http://127.0.0.1:{}", s.port());
        (s, b)
    }
    /// A new registry on a new config folder, with a host pool.
    fn reg_with_hosts(&self, hosts: HostPool) -> (Registry, tempfile::TempDir) {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = self.cfg.clone();
        cfg.roots = vec![];
        let r = mk_registry(
            &self.tmux,
            &cfg,
            &Store::new(d.path()),
            &self.sessions,
            Some(hosts),
        );
        (r, d)
    }
    async fn add_lead(&self) -> ac_core::types::Worker {
        let mut i = SpawnInput::new("Advisor", self.repo());
        i.role = Some(Role::Advisor);
        self.reg.spawn(i).await.unwrap()
    }
}

// ---------- the HTTP client ----------

struct Res {
    status: u16,
    headers: reqwest::header::HeaderMap,
    text: String,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }
    fn h(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    }
}

async fn req(
    base: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<String>,
) -> Res {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut b = client.request(method.parse().unwrap(), format!("{base}{path}"));
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    if let Some(body) = body {
        b = b.body(body);
    }
    let r = b.send().await.unwrap();
    let status = r.status().as_u16();
    let headers = r.headers().clone();
    let text = r.text().await.unwrap_or_default();
    Res {
        status,
        headers,
        text,
    }
}

async fn get(base: &str, path: &str, headers: &[(&str, &str)]) -> Res {
    req(base, "GET", path, headers, None).await
}

async fn post(base: &str, path: &str, headers: &[(&str, &str)], body: Value) -> Res {
    req(base, "POST", path, headers, Some(body.to_string())).await
}

async fn ms(n: u64) {
    tokio::time::sleep(Duration::from_millis(n)).await;
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn ws_connect(port: u16, path: &str) -> Ws {
    let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}{path}"))
        .await
        .unwrap();
    ws
}

/// Read the text messages that come in `wait` milliseconds.
async fn read_json(ws: &mut Ws, wait: u64) -> Vec<Value> {
    let mut out = vec![];
    let end = tokio::time::Instant::now() + Duration::from_millis(wait);
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, ws.next()).await {
            Ok(Some(Ok(WsMsg::Text(t)))) => {
                if let Ok(v) = serde_json::from_str(&t) {
                    out.push(v);
                }
            }
            Ok(Some(Ok(_))) => {}
            _ => break,
        }
    }
    out
}

fn mk_host(id: &str, name: &str, ssh: &str, roots: &[&str], tunnel: Option<u16>) -> Host {
    Host {
        id: id.into(),
        name: name.into(),
        group: None,
        labels: None,
        color: None,
        ssh: ssh.into(),
        port: None,
        identity_file: None,
        jump: None,
        roots: roots.iter().map(|s| s.to_string()).collect(),
        tunnel_port: tunnel,
        auto_connect: None,
        reconnect: None,
        warn_sleep: None,
        notes: None,
    }
}

fn err_of(r: &Res) -> String {
    r.json()["error"].as_str().unwrap_or("").to_string()
}

fn temp_dir_string() -> String {
    std::env::temp_dir().to_string_lossy().into_owned()
}

// ---------- POST /api/workers allow-list ----------

#[tokio::test]
async fn post_api_workers_allow_list_a_body_before_start_is_ignored() {
    let c = setup().await;
    let r = post(
        &c.base,
        "/api/workers",
        &[AUTH, ("content-type", "application/json")],
        json!({ "name": "Zed", "repo": c.repo(), "beforeStart": "x", "evil": 1 }),
    )
    .await;
    assert_eq!(r.status, 200);
    let w = c.reg.get("zed").unwrap();
    assert_eq!(w.role, Role::Worker);
    assert_eq!(r.json()["role"], "worker");
    assert!(r.json().get("beforeStart").is_none());
    assert!(r.json().get("evil").is_none());
}

// ---------- server auth ----------

#[tokio::test]
async fn server_auth_no_token_403() {
    let c = setup().await;
    assert_eq!(get(&c.base, "/api/state", &[]).await.status, 403);
}

#[tokio::test]
async fn server_auth_foreign_origin_403_even_with_a_token() {
    let c = setup().await;
    assert_eq!(
        get(
            &c.base,
            "/api/state",
            &[AUTH, ("origin", "http://evil.example")]
        )
        .await
        .status,
        403
    );
}

#[tokio::test]
async fn server_auth_foreign_host_403_even_with_a_token() {
    let c = setup().await;
    let host = format!("evil.example:{}", c.server.port());
    assert_eq!(
        get(&c.base, "/api/state", &[AUTH, ("host", &host)])
            .await
            .status,
        403
    );
}

#[tokio::test]
async fn server_auth_get_slash_token_sets_an_http_only_strict_cookie_and_redirects_to_the_app() {
    let c = setup().await;
    let r = get(&c.base, &format!("/?token={TOKEN}"), &[]).await;
    assert_eq!(r.status, 302);
    assert_eq!(r.h("location").as_deref(), Some("/app"));
    let cookie = r.h("set-cookie").unwrap();
    assert!(cookie.contains(&format!("ac_token={TOKEN}")));
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Strict"));
}

#[tokio::test]
async fn server_auth_get_slash_with_a_bad_token_403() {
    let c = setup().await;
    assert_eq!(get(&c.base, "/?token=nope", &[]).await.status, 403);
}

#[tokio::test]
async fn server_auth_the_cookie_authorises_api_calls() {
    let c = setup().await;
    let cookie = format!("ac_token={TOKEN}");
    assert_eq!(
        get(&c.base, "/api/state", &[("cookie", &cookie)])
            .await
            .status,
        200
    );
}

// ---------- server API ----------

#[tokio::test]
async fn server_api_get_api_agents_lists_claude_then_codex_with_caps_and_options() {
    let c = setup().await;
    let a = get(&c.base, "/api/agents", &[AUTH]).await.json();
    let a = a.as_array().unwrap();
    let ids: Vec<&str> = a.iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["claude", "codex"]);
    let keys: Vec<&String> = a[1].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["id", "label", "icon", "color", "caps", "options"]);
    assert_eq!(a[1]["caps"]["guard"], true);
    let opts: Vec<&str> = a[1]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["key"].as_str().unwrap())
        .collect();
    assert_eq!(opts, ["model", "reasoning"]);
}

#[tokio::test]
async fn server_api_post_api_workers_rejects_agent_nope_with_400_and_starts_no_session() {
    let c = setup().await;
    let n = c.tmux.of("newSession").len();
    let r = post(
        &c.base,
        "/api/workers",
        &[AUTH],
        json!({ "name": "X", "repo": c.repo(), "agent": "nope" }),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(err_of(&r).contains("unknown agent: nope"));
    assert_eq!(c.tmux.of("newSession").len(), n);
}

#[tokio::test]
async fn server_api_post_api_workers_rejects_reasoning_max_with_400() {
    let c = setup().await;
    let r = post(&c.base, "/api/workers", &[AUTH],
        json!({ "name": "X", "repo": c.repo(), "agent": "codex", "options": { "reasoning": "max" } })).await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn server_api_post_api_workers_with_agent_codex_starts_tmux_with_a_codex_command() {
    let c = setup().await;
    let r = post(
        &c.base,
        "/api/workers",
        &[AUTH],
        json!({ "name": "Cx", "repo": c.repo(), "agent": "codex", "options": { "model": "m1" } }),
    )
    .await;
    assert_eq!(r.status, 200);
    let call = c.tmux.of("newSession").last().cloned().unwrap();
    let cmd: Vec<String> = call.args[3]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(cmd[0], "codex");
    assert!(cmd.contains(&"model=\"m1\"".to_string()));
}

#[tokio::test]
async fn server_api_post_api_workers_with_default_worker_agent_codex_accepts_codex_options() {
    let c = setup_with(|cfg| cfg.default_worker_agent = Some("codex".into())).await;
    let r = post(
        &c.base,
        "/api/workers",
        &[AUTH],
        json!({ "name": "Dx", "repo": c.repo(), "options": { "reasoning": "high" } }),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(c.reg.get("dx").unwrap().agent.as_deref(), Some("codex"));
    let call = c.tmux.of("newSession").last().cloned().unwrap();
    assert_eq!(call.args[3][0], "codex");
}

#[tokio::test]
async fn server_api_post_api_workers_with_an_unknown_default_worker_agent_400_no_session() {
    let c = setup_with(|cfg| cfg.default_worker_agent = Some("nope".into())).await;
    let n = c.tmux.of("newSession").len();
    let r = post(
        &c.base,
        "/api/workers",
        &[AUTH],
        json!({ "name": "Dx", "repo": c.repo(), "worktree": { "branch": "fix/x" } }),
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(c.tmux.of("newSession").len(), n);
}

#[tokio::test]
async fn server_api_post_api_workers_with_a_non_string_agent_400() {
    let c = setup().await;
    let r = post(
        &c.base,
        "/api/workers",
        &[AUTH],
        json!({ "name": "Dx", "repo": c.repo(), "agent": 5 }),
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(err_of(&r), "agent must be a string");
}

#[tokio::test]
async fn server_api_get_api_state_returns_a_snapshot() {
    let c = setup().await;
    let s = get(&c.base, "/api/state", &[AUTH]).await.json();
    assert_eq!(s["t"], "snapshot");
    let ids: Vec<&str> = s["state"]["workers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["nova"]);
}

#[tokio::test]
async fn server_api_get_api_repos_lists_git_repos_one_level_under_the_roots() {
    let c = setup().await;
    let r = get(&c.base, "/api/repos", &[AUTH]).await.json();
    assert_eq!(r["repos"], json!([{ "name": "RepoA", "path": c.repo() }]));
}

#[tokio::test]
async fn server_api_post_api_hook_routes_to_the_hook_handler() {
    let c = setup().await;
    let r = post(
        &c.base,
        "/api/hook",
        &[AUTH],
        json!({ "event": "UserPromptSubmit", "id": "nova", "payload": { "prompt": "do x" } }),
    )
    .await;
    assert_eq!(r.status, 200);
    let w = c.reg.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Running, "do x"));
}

#[tokio::test]
async fn server_api_post_api_send_types_into_the_resolved_worker() {
    let c = setup().await;
    post(
        &c.base,
        "/api/send",
        &[AUTH],
        json!({ "targets": ["Nova"], "text": "run tests", "via": "you" }),
    )
    .await;
    let last = c.tmux.of("sendText").last().cloned().unwrap();
    assert_eq!(last.args, vec![json!("ac-nova"), json!("run tests")]);
}

#[tokio::test]
async fn server_api_post_api_send_to_an_unknown_target_404() {
    let c = setup().await;
    let r = post(
        &c.base,
        "/api/send",
        &[AUTH],
        json!({ "targets": ["zzz"], "text": "x", "via": "you" }),
    )
    .await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn server_api_post_api_workers_id_move_saves_the_position() {
    let c = setup().await;
    post(
        &c.base,
        "/api/workers/nova/move",
        &[AUTH],
        json!({ "x": 5, "y": 6 }),
    )
    .await;
    let w = c.reg.get("nova").unwrap();
    assert_eq!((w.x, w.y), (5.0, 6.0));
}

async fn resize(c: &Ctx, id: &str, body: Value) -> Res {
    post(&c.base, &format!("/api/workers/{id}/resize"), &[AUTH], body).await
}

#[tokio::test]
async fn server_api_resize_clamps_and_saves_w_h() {
    let c = setup().await;
    assert_eq!(
        resize(&c, "nova", json!({ "w": 800.6, "h": 500.2 }))
            .await
            .status,
        200
    );
    let w = c.reg.get("nova").unwrap();
    assert_eq!((w.w, w.h), (Some(801.0), Some(500.0)));
    resize(&c, "nova", json!({ "w": 10, "h": 99999 })).await;
    let w = c.reg.get("nova").unwrap();
    assert_eq!((w.w, w.h), (Some(360.0), Some(1600.0)));
    resize(&c, "nova", json!({ "w": 99999, "h": 10 })).await;
    let w = c.reg.get("nova").unwrap();
    assert_eq!((w.w, w.h), (Some(2400.0), Some(220.0)));
}

#[tokio::test]
async fn server_api_resize_reset_removes_w_h() {
    let c = setup().await;
    resize(&c, "nova", json!({ "w": 800, "h": 500 })).await;
    assert_eq!(
        resize(&c, "nova", json!({ "reset": true })).await.status,
        200
    );
    let w = c.reg.get("nova").unwrap();
    assert!(w.w.is_none() && w.h.is_none());
}

#[tokio::test]
async fn server_api_resize_with_non_numbers_400() {
    let c = setup().await;
    assert_eq!(
        resize(&c, "nova", json!({ "w": "big", "h": 500 }))
            .await
            .status,
        400
    );
    assert_eq!(resize(&c, "nova", json!({ "w": 800 })).await.status, 400);
    assert_eq!(
        resize(&c, "nova", json!({ "w": null, "h": null }))
            .await
            .status,
        400
    );
    assert!(c.reg.get("nova").unwrap().w.is_none());
}

#[tokio::test]
async fn server_api_resize_unknown_worker_404() {
    let c = setup().await;
    assert_eq!(
        resize(&c, "nobody", json!({ "w": 800, "h": 500 }))
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn server_api_post_api_needs_nid_resolves_a_need() {
    let c = setup().await;
    let n = c.reg.add_need(NewNeed {
        id: "nova".into(),
        kind: NeedKind::Guard,
        text: "x".into(),
    });
    let p = c.reg.wait_need(&n.nid, 2000);
    post(
        &c.base,
        &format!("/api/needs/{}", n.nid),
        &[AUTH],
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(p.await.decision, NeedDecision::Deny);
}

/// Review #19: the send route turns the text into a string as JavaScript `String` does.
#[tokio::test]
async fn post_api_send_coerces_the_text_as_javascript_string_review_19() {
    let c = setup().await;
    let cases = [
        (json!({ "a": 1 }), "[object Object]"),
        (json!([1, null, "x", [2, 3]]), "1,,x,2,3"),
        (json!(1.5), "1.5"),
        (json!(2.0), "2"),
        (json!(1e21), "1e+21"),
        (json!(true), "true"),
    ];
    for (text, want) in cases {
        let r = post(
            &c.base,
            "/api/send",
            &[AUTH],
            json!({ "targets": ["nova"], "text": text }),
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.text);
        let last = c.tmux.of("sendText").last().unwrap().args[1].clone();
        assert_eq!(last, json!(want));
    }
}

/// E6: each need kind reaches the state through its own route and takes its own action.
#[tokio::test]
async fn needs_of_each_kind_come_from_hooks_and_tools_and_resolve_by_route() {
    let c = setup().await;
    c.add_lead().await;
    c.reg
        .spawn(SpawnInput::new("Vega", c.repo()))
        .await
        .unwrap();
    let base = c.base.clone();
    let guard = tokio::spawn(async move {
        post(
            &base,
            "/api/hook",
            &[AUTH],
            json!({ "event": "PreToolUse", "id": "nova",
                "payload": { "tool_name": "Bash", "tool_input": { "command": "git push" } } }),
        )
        .await
        .json()
    });
    let base = c.base.clone();
    let question = tokio::spawn(async move {
        post(
            &base,
            "/api/tool",
            &[AUTH],
            json!({ "caller": "advisor", "tool": "ask_user", "args": { "question": "Which branch?" } }),
        )
        .await
        .json()
    });
    let notice = |id: &str, message: &str| json!({ "event": "Notification", "id": id, "payload": { "message": message } });
    post(
        &c.base,
        "/api/hook",
        &[AUTH],
        notice("advisor", "Claude needs your permission to use Bash"),
    )
    .await;
    post(
        &c.base,
        "/api/hook",
        &[AUTH],
        notice("vega", "Claude is waiting for your input"),
    )
    .await;
    ms(100).await;
    let state = get(&c.base, "/api/state", &[AUTH]).await.json();
    let needs = state["needs"].as_array().unwrap().clone();
    let by_kind = |k: &str| {
        needs
            .iter()
            .find(|n| n["kind"] == k)
            .unwrap_or_else(|| panic!("no {k} need in {needs:?}"))
            .clone()
    };
    let (g, q, p, w) = (
        by_kind("guard"),
        by_kind("question"),
        by_kind("permission"),
        by_kind("waiting"),
    );
    assert_eq!(
        (g["id"].as_str(), g["text"].as_str()),
        (Some("nova"), Some("Allow: git push"))
    );
    assert_eq!(
        (q["id"].as_str(), q["text"].as_str()),
        (Some("advisor"), Some("Which branch?"))
    );
    assert_eq!(p["id"], "advisor");
    assert_eq!(w["id"], "vega");
    assert_eq!(c.reg.get("advisor").unwrap().status, Status::NeedsYou);
    assert_eq!(c.reg.get("vega").unwrap().status, Status::Waiting);

    // Guard: Allow. Question: Answer with text.
    let nid = |n: &Value| n["nid"].as_str().unwrap().to_string();
    let r = post(
        &c.base,
        &format!("/api/needs/{}", nid(&g)),
        &[AUTH],
        json!({ "decision": "allow" }),
    )
    .await;
    assert_eq!((r.status, r.json()), (200, json!({ "ok": true })));
    assert_eq!(
        guard.await.unwrap()["output"]["hookSpecificOutput"]["permissionDecision"],
        "allow"
    );
    let r = post(
        &c.base,
        &format!("/api/needs/{}", nid(&q)),
        &[AUTH],
        json!({ "decision": "answer", "text": "main" }),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        question.await.unwrap(),
        json!({ "ok": true, "result": "main" })
    );

    // Permission and waiting: Open is a client action. The session clears them when it moves on.
    post(
        &c.base,
        "/api/hook",
        &[AUTH],
        json!({ "event": "PostToolUse", "id": "advisor",
        "payload": { "tool_name": "Bash", "tool_input": { "command": "ls" } } }),
    )
    .await;
    post(
        &c.base,
        "/api/hook",
        &[AUTH],
        json!({ "event": "Stop", "id": "vega", "payload": {} }),
    )
    .await;
    assert!(c.reg.needs().is_empty(), "{:?}", c.reg.needs());
    // A resolved need is gone: a second answer is 404.
    let r = post(
        &c.base,
        &format!("/api/needs/{}", nid(&g)),
        &[AUTH],
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!((r.status, r.json()), (404, json!({ "ok": false })));
}

#[tokio::test]
async fn server_api_ws_state_sends_a_snapshot_first_then_live_events() {
    let c = setup().await;
    let mut ws = ws_connect(c.server.port(), &format!("/ws/state?token={TOKEN}")).await;
    ms(50).await;
    c.reg.set_status("nova", Status::Done, None);
    let got = read_json(&mut ws, 300).await;
    let _ = ws.close(None).await;
    assert_eq!(got[0]["t"], "snapshot");
    assert!(
        got.iter()
            .any(|e| e["t"] == "worker" && e["worker"]["status"] == "done")
    );
}

/// G3, review #10: a state socket that falls behind closes. The next connection starts with a fresh
/// snapshot. The test runtime has one thread, so the socket cannot read while the loop runs.
#[tokio::test]
async fn server_api_ws_state_closes_on_lag_and_a_new_socket_gets_a_snapshot() {
    let c = setup().await;
    let path = format!("/ws/state?token={TOKEN}");
    let mut ws = ws_connect(c.server.port(), &path).await;
    let first = read_json(&mut ws, 300).await;
    assert_eq!(first[0]["t"], "snapshot");
    for _ in 0..5000 {
        c.reg.pulse("nova", "nova");
    }
    let mut pulses = 0;
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                Some(Ok(WsMsg::Text(t))) if t.contains("\"pulse\"") => pulses += 1,
                Some(Ok(WsMsg::Close(_))) | None | Some(Err(_)) => return true,
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(closed, "the socket stayed open after lag");
    assert!(pulses < 5000, "no event was dropped: {pulses}");
    let mut again = ws_connect(c.server.port(), &path).await;
    let got = read_json(&mut again, 300).await;
    assert_eq!(got[0]["t"], "snapshot");
    let _ = again.close(None).await;
}

#[tokio::test]
async fn server_api_terminal_bytes_alone_do_not_count_as_typing_the_typing_frame_does() {
    let c = setup().await;
    let mut ws = ws_connect(c.server.port(), &format!("/ws/term/nova?token={TOKEN}")).await;
    // An automatic terminal reply.
    ws.send(WsMsg::Binary(b"\x1b[?1;2c".to_vec()))
        .await
        .unwrap();
    ms(100).await;
    assert!(c.reg.get("nova").unwrap().last_user_input_at.is_none());
    ws.send(WsMsg::Text("{\"typing\":1}".into())).await.unwrap();
    ms(100).await;
    assert!(c.reg.get("nova").unwrap().last_user_input_at.is_some());
    let _ = ws.close(None).await;
}

#[tokio::test]
async fn server_api_get_api_external_lists_outside_sessions() {
    let c = setup().await;
    let r = get(&c.base, "/api/external", &[AUTH]).await.json();
    assert_eq!(
        r["sessions"],
        json!([{ "pid": EXT_PID, "sessionId": "ext-1",
        "cwd": "/r/Acme.Atlas", "name": "atlas-tab", "status": "busy", "startedAt": 1,
        "ancestor": false, "known": false }])
    );
}

#[tokio::test]
async fn server_api_post_api_external_pid_link_adds_a_linked_card_sending_to_it_is_refused_with_409()
 {
    let c = setup().await;
    let r = post(
        &c.base,
        &format!("/api/external/{}", EXT_PID),
        &[AUTH],
        json!({ "mode": "link" }),
    )
    .await;
    assert_eq!(r.status, 200);
    let w = c.reg.get("atlas-tab").unwrap();
    assert_eq!(
        (w.kind, w.status),
        (Some(ac_core::types::Kind::Linked), Status::Running)
    );
    let s = post(
        &c.base,
        "/api/send",
        &[AUTH],
        json!({ "targets": ["atlas-tab"], "text": "x", "via": "you" }),
    )
    .await;
    assert_eq!(s.status, 409);
    let t = get(&c.base, "/api/workers/atlas-tab/transcript", &[AUTH])
        .await
        .json();
    assert_eq!(t["messages"], json!([]));
}

#[tokio::test]
async fn server_api_post_api_external_pid_for_an_unknown_pid_404() {
    let c = setup().await;
    let r = req(
        &c.base,
        "POST",
        "/api/external/1",
        &[AUTH],
        Some("{\"mode\":\"link\"}".into()),
    )
    .await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn server_api_ws_without_a_token_is_refused() {
    let c = setup().await;
    let r = connect_async(format!("ws://127.0.0.1:{}/ws/state", c.server.port())).await;
    assert!(r.is_err());
}

// ---------- MCP over HTTP (/mcp) ----------

async fn mcp(c: &Ctx, id: &str, token: Option<&str>, body: Value) -> Res {
    let mut h = vec![
        ("content-type", "application/json"),
        ("accept", "application/json, text/event-stream"),
        ("x-ac-id", id),
    ];
    if let Some(t) = token {
        h.push(("x-ac-token", t));
    }
    post(&c.base, "/mcp", &h, body).await
}

#[tokio::test]
async fn mcp_body_limit_matches_the_sdk() {
    const LIMIT: usize = 4 * 1024 * 1024;
    let c = setup().await;
    let headers = [
        AUTH,
        ("x-ac-id", "nova"),
        ("content-type", "application/json"),
        ("accept", "application/json, text/event-stream"),
    ];
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let at_limit = format!("{ping}{}", " ".repeat(LIMIT - ping.len()));
    let response = req(&c.base, "POST", "/mcp", &headers, Some(at_limit)).await;
    assert_eq!(response.status, 200);
    // Send the size in the headers. The server rejects it before consuming a body.
    let size = (LIMIT + 1).to_string();
    let headers = [headers.as_slice(), &[("content-length", size.as_str())]].concat();
    let response = req(&c.base, "POST", "/mcp", &headers, None).await;
    assert_eq!(response.status, 413);
    assert_eq!(
        response.h("content-type").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        response.text,
        r#"{"jsonrpc":"2.0","error":{"code":-32000,"message":"Payload Too Large: Request body must not exceed 4194304 bytes"},"id":null}"#
    );
}

/// Review #12 and #13 through the HTTP entry point.
#[tokio::test]
async fn mcp_get_delete_and_protocol_header_follow_the_sdk_over_http() {
    let c = setup().await;
    let base = [AUTH, ("x-ac-id", "nova")];
    let with = |extra: &[(&'static str, &'static str)]| {
        let mut h = base.to_vec();
        h.extend_from_slice(extra);
        h
    };
    let r = req(
        &c.base,
        "GET",
        "/mcp",
        &with(&[("accept", "text/event-stream")]),
        None,
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.h("content-type").as_deref(), Some("text/event-stream"));
    assert_eq!(r.text, "");
    let r = req(
        &c.base,
        "GET",
        "/mcp",
        &with(&[("accept", "application/json")]),
        None,
    )
    .await;
    assert_eq!(r.status, 406);
    let bad = ("mcp-protocol-version", "1999-01-01");
    let r = req(&c.base, "DELETE", "/mcp", &with(&[bad]), None).await;
    assert_eq!(r.status, 400);
    assert_eq!(
        req(&c.base, "DELETE", "/mcp", &base, None).await.status,
        200
    );
    let post_h = with(&[
        ("content-type", "application/json"),
        ("accept", "application/json, text/event-stream"),
        bad,
    ]);
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "c", "version": "1" } } });
    let r = req(&c.base, "POST", "/mcp", &post_h, Some(init.to_string())).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let ping = json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" });
    let r = req(&c.base, "POST", "/mcp", &post_h, Some(ping.to_string())).await;
    assert_eq!(r.status, 400);
    assert!(r.text.contains("Unsupported protocol version: 1999-01-01"));
}

#[tokio::test]
async fn api_and_hook_post_reject_large_bodies() {
    let c = setup().await;
    let size = (4 * 1024 * 1024 + 1).to_string();
    let headers = [AUTH, ("content-length", size.as_str())];
    for path in ["/api/hook", "/hook/Stop"] {
        let response = req(&c.base, "POST", path, &headers, None).await;
        assert_eq!(response.status, 413, "{path}");
        assert_eq!(
            response.json(),
            json!({ "error": "Request body too large" })
        );
    }
}

fn tool_names(r: &Res) -> Vec<String> {
    let mut v: Vec<String> = r.json()["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn mcp_over_http_a_worker_lists_its_two_tools_and_calls_one_in_the_server_process() {
    let c = setup().await;
    let init = mcp(&c, "nova", Some(TOKEN), json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } } })).await;
    assert_eq!(init.status, 200);
    let l = mcp(
        &c,
        "nova",
        Some(TOKEN),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    assert_eq!(tool_names(&l), ["list_connections", "send_message"]);
    let r = mcp(
        &c,
        "nova",
        Some(TOKEN),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": { "name": "list_connections", "arguments": {} } }),
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(!r.json()["result"]["isError"].as_bool().unwrap_or(false));
}

#[tokio::test]
async fn mcp_over_http_the_advisor_gets_the_advisor_tools() {
    let c = setup().await;
    c.add_lead().await;
    let l = mcp(
        &c,
        "advisor",
        Some(TOKEN),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await;
    assert!(tool_names(&l).contains(&"spawn_worker".to_string()));
    let r = mcp(
        &c,
        "advisor",
        Some(TOKEN),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "list_workers", "arguments": {} } }),
    )
    .await;
    assert!(r.json()["result"]["content"].to_string().contains("Nova"));
}

#[tokio::test]
async fn mcp_over_http_no_token_403_unknown_session_id_404() {
    let c = setup().await;
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    assert_eq!(mcp(&c, "nova", None, body.clone()).await.status, 403);
    assert_eq!(mcp(&c, "nobody", Some(TOKEN), body).await.status, 404);
}

// ---------- HTTP hooks (/hook/<Event>) ----------

async fn hook(c: &Ctx, event: &str, payload: Value, h: &[(&str, &str)]) -> Res {
    let mut hs = vec![("content-type", "application/json")];
    hs.extend_from_slice(h);
    post(&c.base, &format!("/hook/{event}"), &hs, payload).await
}

#[tokio::test]
async fn http_hooks_an_event_updates_the_worker_the_same_as_the_old_command_hook() {
    let c = setup().await;
    let r = hook(
        &c,
        "UserPromptSubmit",
        json!({ "prompt": "fix the bug" }),
        &[AUTH, ("x-ac-id", "nova")],
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json(), json!({}));
    let w = c.reg.get("nova").unwrap();
    assert_eq!(
        (w.status, w.task.as_str()),
        (Status::Running, "fix the bug")
    );
}

#[tokio::test]
async fn http_hooks_a_guarded_bash_command_waits_for_the_user_deny_comes_back_as_the_hook_output() {
    let c = setup().await;
    let base = c.base.clone();
    let pending = tokio::spawn(async move {
        post(
            &base,
            "/hook/PreToolUse",
            &[
                AUTH,
                ("x-ac-id", "nova"),
                ("content-type", "application/json"),
            ],
            json!({ "tool_name": "Bash", "tool_input": { "command": "git push origin main" } }),
        )
        .await
    });
    let mut need = None;
    for _ in 0..50 {
        ms(10).await;
        need = c
            .reg
            .needs()
            .into_iter()
            .find(|n| n.kind == NeedKind::Guard);
        if need.is_some() {
            break;
        }
    }
    let need = need.expect("a guard need");
    c.reg.resolve_need(&need.nid, NeedDecision::Deny, None);
    let out = pending.await.unwrap().json();
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
}

#[tokio::test]
async fn http_hooks_post_hook_pre_tool_use_for_a_worker_with_an_unknown_agent_200_and_empty_object()
{
    let c = setup().await;
    c.reg.update("nova", |w| w.agent = Some("nope".into()));
    let r = hook(
        &c,
        "PreToolUse",
        json!({ "tool_name": "Bash", "tool_input": { "command": "git push" } }),
        &[AUTH, ("x-ac-id", "nova")],
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json(), json!({}));
}

#[tokio::test]
async fn http_hooks_no_token_403_health_answers_with_a_token() {
    let c = setup().await;
    assert_eq!(
        hook(&c, "Stop", json!({}), &[("x-ac-id", "nova")])
            .await
            .status,
        403
    );
    assert_eq!(
        get(&c.base, "/api/health", &[AUTH]).await.json(),
        json!({ "ok": true })
    );
}

// ---------- app window files ----------

#[tokio::test]
async fn app_window_files_manifest_and_icon_need_no_token_chrome_fetches_them_without_cookies() {
    let c = setup().await;
    let m = get(&c.base, "/manifest.webmanifest", &[]).await;
    assert_eq!(m.status, 200);
    assert_eq!(m.json()["name"], "Agent Console");
    let i = get(&c.base, "/icon.svg", &[]).await;
    assert_eq!(i.h("content-type").as_deref(), Some("image/svg+xml"));
}

#[tokio::test]
async fn app_window_files_a_foreign_host_still_gets_403() {
    let c = setup().await;
    let host = format!("evil.example:{}", c.server.port());
    assert_eq!(
        get(&c.base, "/icon.svg", &[("host", &host)]).await.status,
        403
    );
}

// ---------- POST /api/advisor ----------

#[tokio::test]
async fn post_api_advisor_post_api_advisor_codex_200() {
    let c = setup().await;
    c.add_lead().await;
    let r = post(
        &c.base,
        "/api/advisor",
        &[AUTH],
        json!({ "agent": "codex" }),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["agent"], "codex");
}

#[tokio::test]
async fn post_api_advisor_post_api_advisor_nope_400_and_no_kill() {
    let c = setup().await;
    c.add_lead().await;
    let r = post(&c.base, "/api/advisor", &[AUTH], json!({ "agent": "nope" })).await;
    assert_eq!(r.status, 400);
    assert!(err_of(&r).contains("unknown agent"));
    assert_eq!(c.tmux.of("kill").len(), 0);
}

#[tokio::test]
async fn post_api_advisor_post_api_advisor_5_400_agent_must_be_a_string() {
    let c = setup().await;
    c.add_lead().await;
    let r = post(&c.base, "/api/advisor", &[AUTH], json!({ "agent": 5 })).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json(), json!({ "error": "agent must be a string" }));
}

#[tokio::test]
async fn post_api_advisor_post_api_advisor_with_no_advisor_404() {
    let c = setup().await;
    assert_eq!(
        post(
            &c.base,
            "/api/advisor",
            &[AUTH],
            json!({ "agent": "codex" })
        )
        .await
        .status,
        404
    );
}

// ---------- reviewer routes ----------

async fn rpost(c: &Ctx, path: &str, body: Value) -> Res {
    post(
        &c.base,
        path,
        &[AUTH, ("content-type", "application/json")],
        body,
    )
    .await
}

#[tokio::test]
async fn reviewer_routes_post_api_reviewer_no_advisor_404_bad_agent_400_ok_200_second_400() {
    let c = setup().await;
    assert_eq!(
        rpost(&c, "/api/reviewer", json!({ "agent": "codex" }))
            .await
            .status,
        404
    );
    c.add_lead().await;
    assert_eq!(
        rpost(&c, "/api/reviewer", json!({ "agent": 5 }))
            .await
            .status,
        400
    );
    assert_eq!(
        rpost(&c, "/api/reviewer", json!({ "agent": "nope" }))
            .await
            .status,
        400
    );
    let ok = rpost(&c, "/api/reviewer", json!({ "agent": "codex" })).await;
    assert_eq!(ok.status, 200);
    let j = ok.json();
    assert_eq!(
        (&j["id"], &j["role"], &j["agent"]),
        (&json!("reviewer"), &json!("reviewer"), &json!("codex"))
    );
    assert_eq!(
        rpost(&c, "/api/reviewer", json!({ "agent": "claude" }))
            .await
            .status,
        400
    );
}

#[tokio::test]
async fn reviewer_routes_post_api_reviewer_remove_none_404_ok_200() {
    let c = setup().await;
    c.add_lead().await;
    assert_eq!(
        rpost(&c, "/api/reviewer/remove", json!({})).await.status,
        404
    );
    rpost(&c, "/api/reviewer", json!({ "agent": "codex" })).await;
    assert_eq!(
        rpost(&c, "/api/reviewer/remove", json!({})).await.status,
        200
    );
    assert!(c.reg.get("reviewer").is_none());
}

#[tokio::test]
async fn reviewer_routes_post_api_reviewer_swap_roles_none_404_ok_200_advisor_reviewer_busy_400() {
    let c = setup().await;
    c.add_lead().await;
    assert_eq!(
        rpost(&c, "/api/reviewer/swap-roles", json!({}))
            .await
            .status,
        404
    );
    rpost(&c, "/api/reviewer", json!({ "agent": "codex" })).await;
    let r = rpost(&c, "/api/reviewer/swap-roles", json!({})).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["advisor"]["agent"], "codex");
    assert_eq!(r.json()["reviewer"]["agent"], "claude");
    c.tmux.block_new();
    let base = c.base.clone();
    let first = tokio::spawn(async move {
        post(
            &base,
            "/api/reviewer/swap-roles",
            &[AUTH, ("content-type", "application/json")],
            json!({}),
        )
        .await
    });
    ms(50).await;
    let second = rpost(&c, "/api/reviewer/swap-roles", json!({})).await;
    assert_eq!(second.status, 400);
    assert_eq!(
        second.json(),
        json!({ "error": "a swap is already running" })
    );
    c.tmux.release();
    ms(20).await;
    c.tmux.release();
    assert_eq!(first.await.unwrap().status, 200);
    c.tmux.unblock();
}

#[tokio::test]
async fn reviewer_routes_post_api_links_reviewer_worker_409_reviewer_advisor_still_200() {
    let c = setup().await;
    c.add_lead().await;
    rpost(&c, "/api/reviewer", json!({ "agent": "codex" })).await;
    let r = rpost(&c, "/api/links", json!({ "a": "reviewer", "b": "nova" })).await;
    assert_eq!(r.status, 409);
    assert_eq!(
        r.json(),
        json!({ "error": "the reviewer links only to the advisor" })
    );
    assert!(!c.reg.linked("reviewer", "nova"));
    assert_eq!(
        rpost(&c, "/api/links", json!({ "a": "reviewer", "b": "advisor" }))
            .await
            .status,
        200
    );
    assert_eq!(
        rpost(&c, "/api/links", json!({ "a": "nova", "b": "advisor" }))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn reviewer_routes_post_api_workers_ignores_body_role_workers_only() {
    let c = setup().await;
    let r = rpost(
        &c,
        "/api/workers",
        json!({ "name": "Sneaky", "repo": c.repo(), "role": "reviewer" }),
    )
    .await;
    assert_eq!(r.status, 200);
    let j = r.json();
    assert_eq!((&j["role"], &j["id"]), (&json!("worker"), &json!("sneaky")));
    assert!(c.reg.reviewer().is_none());
}

#[tokio::test]
async fn reviewer_routes_post_api_tool_the_reviewer_cannot_call_send_to_worker() {
    let c = setup().await;
    c.add_lead().await;
    rpost(&c, "/api/reviewer", json!({ "agent": "codex" })).await;
    let r = rpost(
        &c,
        "/api/tool",
        json!({ "caller": "reviewer", "tool": "send_to_worker",
        "args": { "id": "nova", "text": "x" } }),
    )
    .await;
    assert_eq!(
        r.json(),
        json!({ "ok": false, "error": "send_to_worker is not allowed for the reviewer" })
    );
}

#[tokio::test]
async fn reviewer_routes_restart_and_stop_of_a_seat_during_a_swap_409() {
    let c = setup().await;
    c.add_lead().await;
    rpost(&c, "/api/reviewer", json!({ "agent": "codex" })).await;
    c.tmux.block_new();
    let reg = c.reg.clone();
    let swap = tokio::spawn(async move { reg.swap_seat(Seat::Reviewer, "claude").await });
    ms(20).await;
    for act in ["restart", "stop"] {
        let r = rpost(&c, &format!("/api/workers/reviewer/{act}"), json!({})).await;
        assert_eq!(r.status, 409);
        assert_eq!(r.json(), json!({ "error": "a swap is already running" }));
    }
    c.tmux.unblock();
    swap.await.unwrap().unwrap();
}

#[tokio::test]
async fn reviewer_routes_post_api_workers_reviewer_remove_during_a_reviewer_swap_409_the_worker_stays()
 {
    let c = setup().await;
    c.add_lead().await;
    rpost(&c, "/api/reviewer", json!({ "agent": "codex" })).await;
    c.tmux.block_new();
    let reg = c.reg.clone();
    let swap = tokio::spawn(async move { reg.swap_seat(Seat::Reviewer, "claude").await });
    ms(20).await;
    let r = rpost(&c, "/api/workers/reviewer/remove", json!({})).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.json(), json!({ "error": "a swap is already running" }));
    c.tmux.unblock();
    swap.await.unwrap().unwrap();
    assert!(c.reg.get("reviewer").is_some());
    let n = c
        .tmux
        .inner
        .sessions
        .lock()
        .unwrap()
        .iter()
        .filter(|s| *s == "ac-reviewer")
        .count();
    assert_eq!(n, 1);
}

// ---------- host_ok with tunnel ports ----------

async fn tunnel_server(c: &Ctx) -> (ServerHandle, String) {
    let sock = c._dirs[0].path().join("hp").to_string_lossy().into_owned();
    let hosts = HostPool::new(
        vec![mk_host("mac", "Mac", "mac", &[], Some(17878))],
        PoolOpts::new(1, sock),
    );
    c.server2(c.reg.clone(), c.cfg.clone(), Some(hosts)).await
}

#[tokio::test]
async fn host_ok_with_tunnel_ports_accepts_127_0_0_1_17878_when_a_host_has_that_tunnel_port_with_the_token()
 {
    let c = setup().await;
    let (_s, b) = tunnel_server(&c).await;
    assert_eq!(
        get(&b, "/api/state", &[AUTH, ("host", "127.0.0.1:17878")])
            .await
            .status,
        200
    );
    assert_eq!(
        get(
            &b,
            "/api/state",
            &[
                AUTH,
                ("host", "127.0.0.1:17878"),
                ("origin", "http://127.0.0.1:17878")
            ]
        )
        .await
        .status,
        200
    );
}

#[tokio::test]
async fn host_ok_with_tunnel_ports_refuses_127_0_0_1_17878_without_the_token() {
    let c = setup().await;
    let (_s, b) = tunnel_server(&c).await;
    assert_eq!(
        get(&b, "/api/state", &[("host", "127.0.0.1:17878")])
            .await
            .status,
        403
    );
}

#[tokio::test]
async fn host_ok_with_tunnel_ports_refuses_127_0_0_1_9999_no_host_has_it() {
    let c = setup().await;
    let (_s, b) = tunnel_server(&c).await;
    assert_eq!(
        get(&b, "/api/state", &[AUTH, ("host", "127.0.0.1:9999")])
            .await
            .status,
        403
    );
}

// ---------- remote host routes ----------

fn mk_spawner(seen: Arc<Mutex<Vec<String>>>) -> Spawner {
    Arc::new(move |cmd: Vec<String>, _stdin, _t| {
        let seen = seen.clone();
        Box::pin(async move {
            let last = cmd.last().cloned().unwrap_or_default();
            let ok = |out: &str| ExecResult {
                out: out.into(),
                err: String::new(),
                code: 0,
            };
            if cmd.first().map(String::as_str) != Some("ssh") {
                return ok("");
            }
            if last.contains("HOME") {
                return ok("/Users/me");
            }
            if last.contains("connected") {
                return ok("ok\n");
            }
            seen.lock().unwrap().push(last.clone());
            if last.contains("'find'") {
                return ok("/Users/me/code/app/.git\n");
            }
            if last.contains("--show-current") {
                return ok("main\n");
            }
            if last.contains("refs/heads") {
                return ok("main\n");
            }
            if last.contains("refs/remotes") {
                return ok("origin/main\n");
            }
            if last.contains("'ls'") {
                return ok("./\n../\nsub/\n");
            }
            ok("ok\n")
        })
    })
}

struct Remote {
    base: String,
    seen: Arc<Mutex<Vec<String>>>,
    _s: ServerHandle,
}

async fn remote_start(c: &Ctx) -> Remote {
    let seen = Arc::new(Mutex::new(vec![]));
    let sock = c._dirs[0].path().join("rt").to_string_lossy().into_owned();
    let mut po = PoolOpts::new(1, sock);
    po.spawn = Some(mk_spawner(seen.clone()));
    let hosts = HostPool::new(
        vec![
            mk_host("mac", "Mac", "mac", &["~/code"], None),
            mk_host("off", "Off", "off", &[], None),
        ],
        po,
    );
    hosts.link("mac").unwrap().connect().await;
    let mut cfg = c.cfg.clone();
    cfg.roots = vec![];
    let (s, base) = c.server2(c.reg.clone(), cfg, Some(hosts)).await;
    Remote { base, seen, _s: s }
}

#[tokio::test]
async fn remote_host_routes_get_api_repos_host_mac_lists_repos_from_the_mac_roots() {
    let c = setup().await;
    let r = remote_start(&c).await;
    let j = get(&r.base, "/api/repos?host=mac", &[AUTH]).await.json();
    assert_eq!(
        j["repos"],
        json!([{ "name": "app", "path": "/Users/me/code/app" }])
    );
    assert!(j["templates"].is_array());
}

#[tokio::test]
async fn remote_host_routes_get_api_branches_host_mac_path_r_runs_git_c_r_through_ssh() {
    let c = setup().await;
    let r = remote_start(&c).await;
    let j = get(&r.base, "/api/branches?host=mac&path=%2Fr", &[AUTH])
        .await
        .json();
    assert_eq!(
        j,
        json!({ "current": "main", "local": ["main"], "remote": ["origin/main"] })
    );
    assert!(
        r.seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("'git' '-C' '/r'"))
    );
}

#[tokio::test]
async fn remote_host_routes_get_api_dirs_host_mac_lists_remote_folders() {
    let c = setup().await;
    let r = remote_start(&c).await;
    let j = get(&r.base, "/api/dirs?host=mac&path=%2FUsers%2Fme", &[AUTH])
        .await
        .json();
    let names: Vec<&str> = j["dirs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["sub"]);
}

#[tokio::test]
async fn remote_host_routes_a_repo_path_with_a_space_and_dollar_x_reaches_the_host_as_one_literal_argument()
 {
    let c = setup().await;
    let r = remote_start(&c).await;
    get(
        &r.base,
        "/api/branches?host=mac&path=%2Fr%2Fmy%20repo%20%24%28x%29",
        &[AUTH],
    )
    .await;
    assert!(
        r.seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("'-C' '/r/my repo $(x)'"))
    );
}

#[tokio::test]
async fn remote_host_routes_host_nope_404_unknown_host_for_all_three_routes() {
    let c = setup().await;
    let r = remote_start(&c).await;
    for route in ["repos", "dirs", "branches"] {
        let res = get(&r.base, &format!("/api/{route}?host=nope&path=/r"), &[AUTH]).await;
        assert_eq!(res.status, 404);
        assert_eq!(res.json(), json!({ "error": "unknown host" }));
    }
}

#[tokio::test]
async fn remote_host_routes_host_off_known_not_up_409_off_is_not_connected() {
    let c = setup().await;
    let r = remote_start(&c).await;
    let res = get(&r.base, "/api/repos?host=off", &[AUTH]).await;
    assert_eq!(res.status, 409);
    assert_eq!(res.json(), json!({ "error": "Off is not connected" }));
}

#[tokio::test]
async fn remote_host_routes_host_local_behaves_as_today() {
    let c = setup().await;
    let r = remote_start(&c).await;
    assert_eq!(
        get(&r.base, "/api/repos?host=local", &[AUTH]).await.status,
        200
    );
}

// ---------- host api ----------

struct Api {
    base: String,
    hosts: HostPool,
    _s: ServerHandle,
}

fn api_spawner() -> Spawner {
    Arc::new(|cmd: Vec<String>, _stdin, _t| {
        Box::pin(async move {
            let ok = |out: &str| ExecResult {
                out: out.into(),
                err: String::new(),
                code: 0,
            };
            if cmd.first().map(String::as_str) != Some("ssh") {
                return ok("");
            }
            let last = cmd.last().cloned().unwrap_or_default();
            if last.contains("HOME") {
                return ok("/Users/me");
            }
            ok("ok\n")
        })
    })
}

fn api_pool(c: &Ctx) -> HostPool {
    let sock = c._dirs[0].path().join("api").to_string_lossy().into_owned();
    let mut po = PoolOpts::new(1, sock);
    po.spawn = Some(api_spawner());
    HostPool::new(vec![mk_host("mac", "Mac", "mac", &[], None)], po)
}

async fn api_start(c: &Ctx) -> Api {
    let hosts = api_pool(c);
    let mut cfg = c.cfg.clone();
    cfg.roots = vec![];
    let (s, base) = c.server2(c.reg.clone(), cfg, Some(hosts.clone())).await;
    Api { base, hosts, _s: s }
}

/// A server whose registry knows the host pool.
async fn api_start_reg(c: &Ctx) -> (Api, Registry, tempfile::TempDir) {
    let hosts = api_pool(c);
    let (reg2, d) = c.reg_with_hosts(hosts.clone());
    let mut cfg = c.cfg.clone();
    cfg.roots = vec![];
    let (s, base) = c.server2(reg2.clone(), cfg, Some(hosts.clone())).await;
    (Api { base, hosts, _s: s }, reg2, d)
}

async fn apost(a: &Api, path: &str, body: Value) -> Res {
    post(&a.base, path, &[AUTH], body).await
}

#[tokio::test]
async fn host_api_get_api_hosts_returns_state_and_worker_count() {
    let c = setup().await;
    let a = api_start(&c).await;
    c.reg.update("nova", |w| w.host = Some("mac".into()));
    let j = get(&a.base, "/api/hosts", &[AUTH]).await.json();
    let hs = j["hosts"].as_array().unwrap();
    assert_eq!(hs.len(), 1);
    assert_eq!(
        (
            &hs[0]["id"],
            &hs[0]["name"],
            &hs[0]["state"],
            &hs[0]["workers"]
        ),
        (&json!("mac"), &json!("Mac"), &json!("down"), &json!(1))
    );
}

#[tokio::test]
async fn host_api_post_api_hosts_id_shell_unknown_host_is_404_a_down_host_is_409() {
    let c = setup().await;
    let (a, _reg2, _d) = api_start_reg(&c).await;
    assert_eq!(
        apost(&a, "/api/hosts/nope/shell", json!({})).await.status,
        404
    );
    let r = apost(&a, "/api/hosts/mac/shell", json!({})).await;
    assert_eq!(r.status, 409);
    assert!(err_of(&r).contains("is not connected"));
}

#[tokio::test]
async fn host_api_send_routes_unknown_host_is_404_a_down_host_fails_the_check_step() {
    let c = setup().await;
    let a = api_start(&c).await;
    assert_eq!(
        get(&a.base, "/api/workers/nova/send-preview?to=nope", &[AUTH])
            .await
            .status,
        404
    );
    assert_eq!(
        apost(&a, "/api/workers/nova/send", json!({ "to": "nope" }))
            .await
            .status,
        404
    );
    assert_eq!(
        apost(&a, "/api/workers/nova/send", json!({})).await.status,
        400
    );
    let j = apost(&a, "/api/workers/nova/send", json!({ "to": "mac" }))
        .await
        .json();
    assert_eq!(j["steps"][0]["name"], "check");
    assert_eq!(j["steps"][0]["ok"], false);
}

#[tokio::test]
async fn host_api_post_api_workers_with_a_host_no_local_path_check_unknown_host_404_down_host_409_up_host_starts()
 {
    let c = setup().await;
    let (a, _reg2, _d) = api_start_reg(&c).await;
    let body =
        |h: &str| json!({ "name": "Rem", "repo": "/Users/me/no-such-local-dir/app", "host": h });
    let r = apost(&a, "/api/workers", body("nope")).await;
    assert_eq!(r.status, 404);
    assert_eq!(r.json(), json!({ "error": "unknown host" }));
    let r = apost(&a, "/api/workers", body("mac")).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.json(), json!({ "error": "Mac is not connected" }));
    a.hosts.link("mac").unwrap().connect().await;
    let r = apost(&a, "/api/workers", body("mac")).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["host"], "mac");
    let r = apost(
        &a,
        "/api/workers",
        json!({ "name": "Loc", "repo": "/no/such/local/dir" }),
    )
    .await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn host_api_stop_and_remove_of_a_worker_on_a_down_host_409() {
    let c = setup().await;
    let (a, reg2, _d) = api_start_reg(&c).await;
    a.hosts.link("mac").unwrap().connect().await;
    let mut i = SpawnInput::new("Rem", "/Users/me/app");
    i.host = Some("mac".into());
    reg2.spawn(i).await.unwrap();
    a.hosts.link("mac").unwrap().disconnect().await;
    for act in ["stop", "remove"] {
        let r = apost(&a, &format!("/api/workers/rem/{act}"), json!({})).await;
        assert_eq!(r.status, 409);
        assert_eq!(err_of(&r), "Mac is not connected. Connect the host first.");
    }
    assert!(reg2.get("rem").is_some());
}

#[tokio::test]
async fn host_api_post_api_workers_a_prompt_that_is_not_a_string_is_400() {
    let c = setup().await;
    let a = api_start(&c).await;
    let r = apost(
        &a,
        "/api/workers",
        json!({ "name": "X", "repo": temp_dir_string(), "prompt": { "a": 1 } }),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(err_of(&r).contains("prompt"));
}

#[tokio::test]
async fn host_api_post_api_hosts_with_a_password_field_400_naming_password() {
    let c = setup().await;
    let a = api_start(&c).await;
    let r = apost(
        &a,
        "/api/hosts",
        json!({ "hosts": [{ "id": "m", "name": "M", "ssh": "a", "roots": [], "password": "x" }] }),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(err_of(&r).contains("password"));
}

#[tokio::test]
async fn host_api_post_api_hosts_with_a_css_injecting_colour_400_naming_color() {
    let c = setup().await;
    let a = api_start(&c).await;
    let r = apost(&a, "/api/hosts", json!({ "hosts": [{ "id": "m", "name": "M", "ssh": "a", "roots": [], "color": "red;background:url(x)" }] })).await;
    assert_eq!(r.status, 400);
    assert!(err_of(&r).contains("color"));
}

#[tokio::test]
async fn host_api_post_api_hosts_refuses_a_duplicate_id() {
    let c = setup().await;
    let a = api_start(&c).await;
    let h = json!({ "id": "m", "name": "M", "ssh": "a", "roots": [] });
    let r = apost(&a, "/api/hosts", json!({ "hosts": [h, h] })).await;
    assert_eq!(r.status, 400);
    assert!(err_of(&r).contains("duplicate"));
}

#[tokio::test]
async fn host_api_post_api_hosts_saves_to_config_json_and_updates_the_pool() {
    let c = setup().await;
    let a = api_start(&c).await;
    let r = apost(
        &a,
        "/api/hosts",
        json!({ "hosts": [{ "id": "new", "name": "New", "ssh": "new", "roots": [] }] }),
    )
    .await;
    assert_eq!(r.status, 200);
    let ids: Vec<String> = a.hosts.all().iter().map(|l| l.host().id).collect();
    assert_eq!(ids, ["new"]);
    let saved: Vec<String> = c
        .store
        .load_config()
        .hosts
        .unwrap()
        .iter()
        .map(|h| h.id.clone())
        .collect();
    assert_eq!(saved, ["new"]);
}

#[tokio::test]
async fn host_api_post_api_hosts_mac_connect_calls_host_link_connect() {
    let c = setup().await;
    let a = api_start(&c).await;
    let r = apost(&a, "/api/hosts/mac/connect", json!({})).await;
    assert_eq!(r.status, 200);
    assert_eq!(a.hosts.link("mac").unwrap().state(), LinkState::Up);
    apost(&a, "/api/hosts/mac/disconnect", json!({})).await;
    assert_eq!(a.hosts.link("mac").unwrap().state(), LinkState::Down);
}

#[tokio::test]
async fn host_api_connect_on_an_unknown_host_404() {
    let c = setup().await;
    let a = api_start(&c).await;
    assert_eq!(
        apost(&a, "/api/hosts/nope/connect", json!({})).await.status,
        404
    );
}

#[tokio::test]
async fn host_api_get_api_hosts_mac_check_returns_a_list_of_checks() {
    let c = setup().await;
    let a = api_start(&c).await;
    a.hosts.link("mac").unwrap().connect().await;
    let j = get(&a.base, "/api/hosts/mac/check", &[AUTH]).await.json();
    assert!(j.is_array());
    assert_eq!(j[0]["id"], "ssh");
}

static HOME_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn host_api_get_api_hosts_import_reads_ssh_config_a_missing_file_gives_an_empty_list() {
    let c = setup().await;
    let a = api_start(&c).await;
    let _g = HOME_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let old = std::env::var("HOME").ok();
    // SAFETY: only this test changes HOME, and it holds `HOME_LOCK`. The other tests do not read HOME.
    unsafe { std::env::set_var("HOME", home.path()) };
    let first = get(&a.base, "/api/hosts/import", &[AUTH]).await.json();
    std::fs::create_dir(home.path().join(".ssh")).unwrap();
    std::fs::write(
        home.path().join(".ssh").join("config"),
        "Host box\n  Port 2200\n",
    )
    .unwrap();
    let second = get(&a.base, "/api/hosts/import", &[AUTH]).await.json();
    // SAFETY: see above.
    unsafe {
        match old {
            Some(o) => std::env::set_var("HOME", o),
            None => std::env::remove_var("HOME"),
        }
    }
    assert_eq!(first, json!([]));
    assert_eq!(
        second,
        json!([{ "id": "box", "name": "box", "ssh": "box", "port": 2200, "roots": [] }])
    );
}

#[tokio::test]
async fn host_api_a_host_state_change_reaches_the_state_socket_as_a_host_event() {
    let c = setup().await;
    let a = api_start(&c).await;
    let port: u16 = a.base.rsplit(':').next().unwrap().parse().unwrap();
    let mut ws = ws_connect(port, &format!("/ws/state?token={TOKEN}")).await;
    ms(50).await;
    apost(&a, "/api/hosts/mac/connect", json!({})).await;
    let msgs = read_json(&mut ws, 300).await;
    let _ = ws.close(None).await;
    let ev: Vec<&Value> = msgs.iter().filter(|m| m["t"] == "host").collect();
    assert!(!ev.is_empty());
    let last = ev.last().unwrap();
    assert_eq!((&last["id"], &last["state"]), (&json!("mac"), &json!("up")));
}

#[tokio::test]
async fn host_api_get_api_branches_host_with_no_path_404_no_such_folder() {
    let c = setup().await;
    let a = api_start(&c).await;
    apost(&a, "/api/hosts/mac/connect", json!({})).await;
    let r = get(&a.base, "/api/branches?host=mac", &[AUTH]).await;
    assert_eq!(r.status, 404);
    assert_eq!(r.json(), json!({ "error": "no such folder" }));
}

// ---------- file viewer routes ----------

async fn docs(c: &Ctx) -> (Value, String, String) {
    let nova = c.reg.get("nova").unwrap();
    std::fs::write(
        Path::new(&nova.cwd).join("plan.md"),
        "# Plan\n\n<script>alert(1)</script>",
    )
    .unwrap();
    std::fs::write(Path::new(&nova.cwd).join("page.html"), "<p>hi</p>").unwrap();
    std::fs::write(Path::new(&nova.cwd).join(".env"), "SECRET=1").unwrap();
    let r = get(&c.base, &format!("/api/workers/{}/docs", nova.id), &[AUTH]).await;
    assert_eq!(r.status, 200);
    let j = r.json();
    let view = j["view"].as_str().unwrap().to_string();
    (j, view, nova.id)
}

fn view_token(view: &str) -> String {
    view.split('/').nth(2).unwrap().to_string()
}

#[tokio::test]
async fn file_viewer_routes_get_api_workers_id_docs_lists_the_files_and_gives_the_view_base() {
    let c = setup().await;
    let (d, view, id) = docs(&c).await;
    assert_eq!(d["root"], c.reg.get("nova").unwrap().cwd);
    let mut files: Vec<&str> = d["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["page.html", "plan.md"]);
    let tok = view_token(&view);
    assert_eq!(view, format!("/view/{tok}/{id}/"));
    assert!(tok.len() == 48 && tok.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    assert!(!view.contains(TOKEN));
}

/// Review #18: the docs reply has the `0.7.0` field order and no `truncated` when false. The dirs
/// reply writes `places` before `dirs`.
#[tokio::test]
async fn docs_and_dirs_replies_keep_the_field_order_review_18() {
    let c = setup().await;
    let (d, _, _) = docs(&c).await;
    let keys: Vec<&String> = d.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["root", "files", "view"]);
    let path = c.root.to_string_lossy().replace('/', "%2F");
    let j = get(&c.base, &format!("/api/dirs?path={path}"), &[AUTH])
        .await
        .json();
    let keys: Vec<&String> = j.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["path", "parent", "places", "dirs"]);
}

#[tokio::test]
async fn file_viewer_routes_the_docs_list_needs_the_console_token() {
    let c = setup().await;
    assert_eq!(
        get(&c.base, "/api/workers/nova/docs", &[]).await.status,
        403
    );
}

#[tokio::test]
async fn file_viewer_routes_a_markdown_file_is_rendered_in_a_sandbox_origin_null_from_the_sandbox_is_allowed()
 {
    let c = setup().await;
    let (_, view, _) = docs(&c).await;
    let r = get(&c.base, &format!("{view}plan.md"), &[("origin", "null")]).await;
    assert_eq!(r.status, 200);
    assert!(
        r.h("content-security-policy")
            .unwrap()
            .starts_with("sandbox allow-scripts")
    );
    assert_eq!(r.h("cache-control").as_deref(), Some("no-store"));
    assert_eq!(r.h("access-control-allow-origin").as_deref(), Some("null"));
    assert!(r.text.contains("<h1 id=\"plan\">Plan</h1>"));
    let src = get(&c.base, &format!("{view}plan.md?source=1"), &[]).await;
    assert!(src.text.starts_with("# Plan"));
    let html = get(&c.base, &format!("{view}page.html"), &[]).await;
    assert!(html.h("content-type").unwrap().contains("text/html"));
    assert_eq!(html.text, "<p>hi</p>");
}

#[tokio::test]
async fn file_viewer_routes_a_wrong_view_token_the_console_token_a_post_or_a_wrong_host_header_is_refused()
 {
    let c = setup().await;
    let (_, view, id) = docs(&c).await;
    let bad = format!("/view/{}/{id}/", "b".repeat(48));
    assert_eq!(
        get(&c.base, &format!("{bad}plan.md"), &[]).await.status,
        403
    );
    let with_console = format!("/view/{TOKEN}/{id}/");
    assert_eq!(
        get(&c.base, &format!("{with_console}plan.md"), &[])
            .await
            .status,
        403
    );
    assert_eq!(
        req(&c.base, "POST", &format!("{view}plan.md"), &[], None)
            .await
            .status,
        403
    );
    assert_eq!(
        get(
            &c.base,
            &format!("{view}plan.md"),
            &[("host", "evil.example")]
        )
        .await
        .status,
        403
    );
}

#[tokio::test]
async fn file_viewer_routes_a_hidden_file_an_encoded_dot_dot_a_missing_file_or_an_unknown_worker_gives_404()
 {
    let c = setup().await;
    let (_, view, id) = docs(&c).await;
    assert_eq!(get(&c.base, &format!("{view}.env"), &[]).await.status, 404);
    assert_eq!(
        get(&c.base, &format!("{view}%2e%2e%2fsecret.md"), &[])
            .await
            .status,
        404
    );
    assert_eq!(
        get(&c.base, &format!("{view}..%2F..%2Fetc%2Fpasswd"), &[])
            .await
            .status,
        404
    );
    assert_eq!(
        get(&c.base, &format!("{view}nope.md"), &[]).await.status,
        404
    );
    assert_eq!(
        get(
            &c.base,
            &format!("{}plan.md", view.replace(&id, "ghost")),
            &[]
        )
        .await
        .status,
        404
    );
}

#[tokio::test]
async fn file_viewer_routes_the_view_token_does_not_open_the_console_api() {
    let c = setup().await;
    let (_, view, _) = docs(&c).await;
    let vt = view_token(&view);
    assert_eq!(
        get(&c.base, &format!("/api/state?token={vt}"), &[])
            .await
            .status,
        403
    );
}

#[tokio::test]
async fn state_snapshots_report_the_embedded_page_version() {
    let version = ac_server::web_assets::WEB_VERSION;
    let bundle = ac_server::web_assets::WEB_ASSETS
        .iter()
        .find(|(name, _, _)| name.ends_with(".js"))
        .unwrap()
        .2;
    assert!(
        std::str::from_utf8(bundle)
            .unwrap()
            .contains(&format!(r#""{version}""#))
    );

    let c = setup().await;
    let response = get(&c.base, "/api/state", &[AUTH]).await;
    assert_eq!(response.json()["version"], version, "HTTP snapshot");
    let mut ws = ws_connect(c.server.port(), &format!("/ws/state?token={TOKEN}")).await;
    let response = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_str(response.to_text().unwrap()).unwrap();
    assert_eq!(event["t"], "snapshot");
    assert_eq!(event["version"], version, "WebSocket snapshot");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_host_saves_leave_disk_and_pool_on_the_same_profile() {
    let c = setup().await;
    let api = api_start(&c).await;
    let saves = (0..20).map(|i| {
        let api = &api;
        async move {
            let name = format!("Host {i}");
            let ssh = format!("machine-{i}");
            let response = apost(
                api,
                "/api/hosts",
                json!({ "hosts": [{ "id": "mac", "name": name, "ssh": ssh, "roots": [] }] }),
            )
            .await;
            assert_eq!(response.status, 200);
        }
    });
    futures_util::future::join_all(saves).await;
    let saved = c.store.load_config().hosts.unwrap();
    let live: Vec<_> = api.hosts.all().iter().map(|link| link.host()).collect();
    assert_eq!(live, saved);
}

#[tokio::test]
async fn local_service_and_http_observe_the_same_worker_state() {
    let c = setup().await;
    let api = api_start(&c).await;
    let (snapshot, mut state, _) = api._s.local_events();
    let ac_core::types::StateEvent::Snapshot { state: initial, .. } = snapshot else {
        panic!("expected a typed snapshot");
    };
    assert!(initial.workers.iter().any(|w| w.id == "nova"));
    assert_eq!(
        api._s
            .local_request("/api/workers/nova/move", Some(json!({"x": 71, "y": 3})))
            .await,
        Ok(json!({"ok": true}))
    );
    let event = tokio::time::timeout(Duration::from_secs(1), state.recv())
        .await
        .unwrap()
        .unwrap();
    let ac_core::types::StateEvent::Worker { worker } = event else {
        panic!("expected a typed worker update");
    };
    assert_eq!(worker.x, 71.0);
    let wire = get(&api.base, "/api/state", &[AUTH]).await;
    assert_eq!(wire.status, 200);
    assert!(
        wire.json()["state"]["workers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == "nova" && w["x"] == 71.0)
    );
}

// ---------- parity C5, C6, C8, C9, C10, C11, C15 ----------

/// C5: `GET /api/workers` serves only the sub-routes of one worker. Anything else is 404.
#[tokio::test]
async fn get_api_workers_without_a_known_sub_route_is_404_not_found() {
    let c = setup().await;
    for path in [
        "/api/workers",
        "/api/workers/nova",
        "/api/workers/nova/bogus",
        "/api/workers/nobody/transcript",
    ] {
        let r = get(&c.base, path, &[AUTH]).await;
        assert_eq!(
            (r.status, r.json()),
            (404, json!({ "error": "not found" })),
            "{path}"
        );
    }
}

/// C6: disconnect answers with the new link state. An unknown host or action is 404.
#[tokio::test]
async fn post_api_hosts_disconnect_answers_with_the_link_state() {
    let c = setup().await;
    let a = api_start(&c).await;
    apost(&a, "/api/hosts/mac/connect", json!({})).await;
    let r = apost(&a, "/api/hosts/mac/disconnect", json!({})).await;
    assert_eq!(
        (r.status, r.json()),
        (200, json!({ "ok": true, "state": "down" }))
    );
    assert_eq!(a.hosts.link("mac").unwrap().state(), LinkState::Down);
    let r = apost(&a, "/api/hosts/nope/disconnect", json!({})).await;
    assert_eq!(
        (r.status, r.json()),
        (404, json!({ "error": "unknown host" }))
    );
    let r = apost(&a, "/api/hosts/mac/bogus", json!({})).await;
    assert_eq!(
        (r.status, r.json()),
        (404, json!({ "error": "unknown action" }))
    );
}

/// C8: the transcript route gives the last messages of the session. No session gives none.
#[tokio::test]
async fn get_api_workers_id_transcript_reads_the_session_transcript() {
    let c = setup().await;
    let r = get(&c.base, "/api/workers/nova/transcript", &[AUTH]).await;
    assert_eq!((r.status, r.json()), (200, json!({ "messages": [] })));
    let _g = HOME_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let cwd = c.reg.get("nova").unwrap().cwd;
    let file = ac_core::external::transcript_path_in(home.path(), &cwd, "sess-7");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        concat!(
            r#"{"type":"user","message":{"role":"user","content":"hello"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi there"}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    c.reg
        .update("nova", |w| w.session_id = Some("sess-7".into()));
    let home_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let old = std::env::var_os(home_key);
    // SAFETY: only the tests that hold `HOME_LOCK` change the home environment.
    unsafe { std::env::set_var(home_key, home.path()) };
    let r = get(&c.base, "/api/workers/nova/transcript", &[AUTH]).await;
    // SAFETY: see above.
    unsafe {
        match old {
            Some(o) => std::env::set_var(home_key, o),
            None => std::env::remove_var(home_key),
        }
    }
    assert_eq!(
        r.json(),
        json!({ "messages": [{ "role": "user", "text": "hello" }, { "role": "assistant", "text": "hi there" }] })
    );
}

/// C8: send-preview to an unknown host is 404.
#[tokio::test]
async fn get_api_workers_id_send_preview_to_an_unknown_host_is_404() {
    let c = setup().await;
    let a = api_start(&c).await;
    let r = get(&a.base, "/api/workers/nova/send-preview?to=nope", &[AUTH]).await;
    assert_eq!(
        (r.status, r.json()),
        (404, json!({ "error": "unknown host" }))
    );
}

/// C9: interrupt, stop, restart (resume and fresh), open-editor and remove through the routes.
#[tokio::test]
async fn worker_actions_interrupt_stop_restart_open_editor_and_remove() {
    let c = setup().await;
    let act = |a: &str| format!("/api/workers/nova/{a}");
    let ok = json!({ "ok": true });

    let r = post(&c.base, &act("interrupt"), &[AUTH], json!({})).await;
    assert_eq!((r.status, r.json()), (200, ok.clone()));
    let key = c.tmux.of("sendKey").last().unwrap().args.clone();
    assert_eq!(key, vec![json!("ac-nova"), json!("Escape")]);

    let r = post(&c.base, &act("stop"), &[AUTH], json!({})).await;
    assert_eq!((r.status, r.json()), (200, ok.clone()));
    assert_eq!(c.reg.get("nova").unwrap().status, Status::Stopped);

    c.reg.update("nova", |w| w.session_id = Some("s-9".into()));
    let starts = c.tmux.of("newSession").len();
    let r = post(&c.base, &act("restart"), &[AUTH], json!({})).await;
    assert_eq!((r.status, r.json()), (200, ok.clone()));
    let cmd = c.tmux.of("newSession").last().unwrap().args[3].clone();
    assert!(
        cmd.as_array().unwrap().contains(&json!("--resume")),
        "{cmd}"
    );
    let r = post(
        &c.base,
        &act("restart"),
        &[AUTH],
        json!({ "resume": false }),
    )
    .await;
    assert_eq!(r.status, 200);
    let cmd = c.tmux.of("newSession").last().unwrap().args[3].clone();
    assert!(
        !cmd.as_array().unwrap().contains(&json!("--resume")),
        "{cmd}"
    );
    assert_eq!(c.tmux.of("newSession").len(), starts + 2);
    assert_eq!(c.reg.get("nova").unwrap().task, "Restarted");

    let cwd = c.reg.get("nova").unwrap().cwd;
    let r = post(&c.base, &act("open-editor"), &[AUTH], json!({})).await;
    assert_eq!((r.status, r.json()), (200, ok.clone()));
    let mut seen = false;
    for _ in 0..50 {
        if std::fs::read_to_string(code_log()).is_ok_and(|t| t.lines().any(|l| l == cwd)) {
            seen = true;
            break;
        }
        ms(50).await;
    }
    assert!(seen, "the editor did not start in {cwd}");

    let r = post(&c.base, &act("remove"), &[AUTH], json!({})).await;
    assert_eq!((r.status, r.json()), (200, ok.clone()));
    assert!(c.reg.get("nova").is_none());
    let r = post(&c.base, &act("stop"), &[AUTH], json!({})).await;
    assert_eq!(
        (r.status, r.json()),
        (404, json!({ "error": "unknown worker" }))
    );
}

/// C10: each state event type reaches the state socket with its fields.
#[tokio::test]
async fn ws_state_carries_every_event_type() {
    let c = setup().await;
    c.reg
        .spawn(SpawnInput::new("Vega", c.repo()))
        .await
        .unwrap();
    let mut ws = ws_connect(c.server.port(), &format!("/ws/state?token={TOKEN}")).await;
    ms(50).await;
    c.reg.set_status("nova", Status::Done, None);
    c.reg.connect("nova", "vega", ac_core::types::By::You);
    c.reg.add_need(NewNeed {
        id: "nova".into(),
        kind: NeedKind::Waiting,
        text: "w".into(),
    });
    c.reg.pulse("nova", "vega");
    c.reg.activity("an activity line");
    c.reg.tool_start("vega");
    post(
        &c.base,
        "/api/send",
        &[AUTH],
        json!({ "targets": ["vega"], "text": "later" }),
    )
    .await;
    c.reg.steps("nova", |t| {
        ac_core::steps::apply_prompt(t, &json!("do it"), 1.0)
    });
    c.reg.remove("vega", None).await.unwrap();
    let got = read_json(&mut ws, 400).await;
    let _ = ws.close(None).await;
    let first = |t: &str| {
        got.iter()
            .find(|e| e["t"] == t)
            .unwrap_or_else(|| panic!("no {t} event in {got:?}"))
            .clone()
    };
    assert_eq!(got[0]["t"], "snapshot");
    assert_eq!(first("worker")["worker"]["status"], "done");
    assert!(
        first("links")["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["a"] == "nova" && l["b"] == "vega")
    );
    assert!(first("links")["cut"].is_array());
    assert_eq!(first("needs")["needs"][0]["kind"], "waiting");
    assert_eq!(
        first("pulse"),
        json!({ "t": "pulse", "from": "nova", "to": "vega" })
    );
    assert!(
        got.iter()
            .any(|e| e["t"] == "activity" && e["item"]["text"] == "an activity line"),
        "{got:?}"
    );
    assert_eq!(
        first("queued"),
        json!({ "t": "queued", "id": "vega", "count": 1 })
    );
    assert_eq!(first("steps")["id"], "nova");
    assert_eq!(first("steps")["track"]["steps"][0]["text"], "do it");
    assert_eq!(first("removed"), json!({ "t": "removed", "id": "vega" }));
}

/// C11: the terminal socket sends raw output, takes input bytes, and does not type the resize or
/// typing frames. A late viewer gets the screen first.
#[tokio::test]
async fn ws_term_sends_output_takes_input_and_keeps_control_frames_out_of_the_terminal() {
    let c = setup().await;
    let path = format!("/ws/term/nova?token={TOKEN}");
    let mut ws = ws_connect(c.server.port(), &path).await;
    ms(200).await;
    ws.send(WsMsg::Text("{\"resize\":[100,30]}".into()))
        .await
        .unwrap();
    ws.send(WsMsg::Text("{\"typing\":1}".into())).await.unwrap();
    let input = if cfg!(windows) {
        // ConPTY requests a cursor position when its console starts.
        b"\x1b[1;1Recho marker-42\r".as_slice()
    } else {
        b"marker-42".as_slice()
    };
    ws.send(WsMsg::Binary(input.to_vec())).await.unwrap();
    let mut out = Vec::new();
    let end = tokio::time::Instant::now() + Duration::from_secs(3);
    while !String::from_utf8_lossy(&out).contains("marker-42") {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, ws.next()).await {
            Ok(Some(Ok(WsMsg::Binary(b)))) => out.extend_from_slice(&b),
            Ok(Some(Ok(_))) => {}
            _ => break,
        }
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    assert!(
        text.contains("marker-42"),
        "the input did not come back: {text:?}"
    );
    assert!(
        !text.contains("resize") && !text.contains("typing"),
        "{text:?}"
    );

    let mut late = ws_connect(c.server.port(), &path).await;
    let first = tokio::time::timeout(Duration::from_secs(3), late.next()).await;
    match first {
        Ok(Some(Ok(WsMsg::Text(t)))) => assert!(t.starts_with("\x1b[2J\x1b[H"), "{t:?}"),
        other => panic!("the late viewer got {other:?}"),
    }
    let _ = late.close(None).await;
    let _ = ws.close(None).await;
}

/// C15: the error status and JSON of the routes that the shared e2e test does not cover.
#[tokio::test]
async fn remaining_error_responses_match_0_7_0() {
    let c = setup().await;
    let repo = c.repo();
    let cases: Vec<(&str, &str, Option<Value>, u16, Value)> = vec![
        (
            "GET",
            "/api/nothing",
            None,
            404,
            json!({ "error": "not found" }),
        ),
        (
            "POST",
            "/api/links",
            Some(json!({ "a": "nova", "b": "nobody" })),
            404,
            json!({ "error": "unknown worker" }),
        ),
        (
            "POST",
            "/api/needs/nope",
            Some(json!({ "decision": "allow" })),
            404,
            json!({ "ok": false }),
        ),
        (
            "POST",
            "/api/workers/nova/bogus",
            Some(json!({})),
            404,
            json!({ "error": "unknown action" }),
        ),
        (
            "POST",
            "/api/workers",
            Some(json!({ "name": "X", "repo": repo, "worktree": { "branch": 5 } })),
            400,
            json!({ "error": "worktree needs a branch name" }),
        ),
        (
            "POST",
            "/api/workers/nova/send",
            Some(json!({ "to": "mac", "brief": 5 })),
            400,
            json!({ "error": "brief must be a string" }),
        ),
        (
            "POST",
            "/api/workers/nova/send",
            Some(json!({ "to": "mac", "folder": 5 })),
            400,
            json!({ "error": "folder must be a string" }),
        ),
        (
            "POST",
            "/api/hosts/nope/connect",
            Some(json!({})),
            404,
            json!({ "error": "unknown host" }),
        ),
        (
            "POST",
            "/api/reviewer/bogus",
            Some(json!({})),
            404,
            json!({ "error": "not found" }),
        ),
        (
            "POST",
            "/api/external/1",
            Some(json!({})),
            404,
            json!({ "error": "no such running session" }),
        ),
    ];
    for (method, path, body, status, want) in cases {
        let r = req(&c.base, method, path, &[AUTH], body.map(|b| b.to_string())).await;
        assert_eq!((r.status, r.json()), (status, want), "{method} {path}");
    }
}
