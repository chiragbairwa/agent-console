//! Port of `tests/workers.test.ts` (123 tests).
//!
//! Rulings that apply to the whole file:
//! - `AC_CONFIG_DIR` is set one time for the process. The session files of the Claude adapter go there.
//!   Each test has its own `Store` folder for `config.json` and `state.json`.
//! - Every test runs with a paused Tokio clock. A wait ends when all other tasks have no more work.
//! - A TS async call that starts at once (`const p = r.swapAdvisor()`) is a spawned task here.
//! - The tests that call `handleTool` are in `workers_tools.rs` (5 tests). `handleHook` is not ported
//!   yet: a test that needs a hook checks the digest part only (see the `Ruling` in that test).

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ac_core::agents::adapter_by_id;
use ac_core::agents::types::{
    AgentAdapter, AgentCaps, ChatRead, GuardDecision, HookEvent, Launch, LaunchInput, OptionField,
};
use ac_core::digest::digest_lines;
use ac_core::external::ExternalSession;
use ac_core::fakes::{FakeCall, FakeRunner, FakeTmux, Reply};
use ac_core::hostpool::{HostPool, PoolOpts, TmuxPool};
use ac_core::paths::Platform;
use ac_core::ssh::{BoxFut, Every, ExecResult, HostLink, Spawner};
use ac_core::store::Store;
use ac_core::tmux::{CaptureOpts, TmuxApi};
use ac_core::types::{
    By, Config, Host, Kind, LinkState, NeedKind, Role, State, StateEvent, Status, Worker,
};
use ac_core::workers::{
    AdapterLookup, Delivery, NeedDecision, NewNeed, ReadDirFn, Registry, RegistryOpts, Seat,
    SpawnInput, WorktreeInput, link_key,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

// ---------- support ----------

/// Point `AC_CONFIG_DIR` at one temp folder for the whole test process.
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

enum NewMode {
    Normal,
    /// Every new session fails.
    Fail(String),
    /// The first new session fails.
    FailOnce(String),
    /// The n-th new session from now fails (1 = the next one).
    FailNth(usize, String),
    /// The next new session waits for the sender.
    Block(Option<oneshot::Receiver<()>>),
    /// The session exits at once.
    Die,
}

/// A `FakeTmux` that tests can change: a failing or blocked new session, a blocked kill.
struct HookTmux {
    inner: FakeTmux,
    new_mode: Mutex<NewMode>,
    new_count: Mutex<usize>,
    kill_block: Mutex<Option<oneshot::Receiver<()>>>,
}

impl HookTmux {
    fn new() -> Arc<Self> {
        Arc::new(HookTmux {
            inner: FakeTmux::new(),
            new_mode: Mutex::new(NewMode::Normal),
            new_count: Mutex::new(0),
            kill_block: Mutex::new(None),
        })
    }
    fn of(&self, f: &str) -> Vec<FakeCall> {
        self.inner.of(f)
    }
    fn calls_len(&self) -> usize {
        self.inner.calls.lock().unwrap().len()
    }
    fn sessions(&self) -> Vec<String> {
        self.inner.sessions.lock().unwrap().clone()
    }
    fn add_session(&self, n: &str) {
        self.inner.sessions.lock().unwrap().push(n.to_string());
    }
    fn set_mode(&self, m: NewMode) {
        *self.new_count.lock().unwrap() = 0;
        *self.new_mode.lock().unwrap() = m;
    }
    fn block_new(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        self.set_mode(NewMode::Block(Some(rx)));
        tx
    }
    fn block_kill(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.kill_block.lock().unwrap() = Some(rx);
        tx
    }
}

#[async_trait::async_trait]
impl TmuxApi for HookTmux {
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
        enum Act {
            Go,
            Fail(String),
            Wait(oneshot::Receiver<()>),
            Die,
        }
        let act = {
            let mut m = self.new_mode.lock().unwrap();
            let mut c = self.new_count.lock().unwrap();
            *c += 1;
            match &mut *m {
                NewMode::Normal => Act::Go,
                NewMode::Fail(s) => Act::Fail(s.clone()),
                NewMode::FailOnce(s) => {
                    let s = s.clone();
                    *m = NewMode::Normal;
                    Act::Fail(s)
                }
                NewMode::FailNth(n, s) => {
                    if *c == *n {
                        Act::Fail(s.clone())
                    } else {
                        Act::Go
                    }
                }
                NewMode::Block(rx) => match rx.take() {
                    Some(r) => Act::Wait(r),
                    None => Act::Go,
                },
                NewMode::Die => Act::Die,
            }
        };
        match act {
            Act::Fail(s) => Err(anyhow::anyhow!(s)),
            Act::Wait(rx) => {
                let _ = rx.await;
                self.inner.new_session(name, cwd, env, cmd).await
            }
            Act::Die => {
                self.inner.new_session(name, cwd, env, cmd).await?;
                self.inner.sessions.lock().unwrap().retain(|s| s != name);
                Ok(())
            }
            Act::Go => self.inner.new_session(name, cwd, env, cmd).await,
        }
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
        let rx = self.kill_block.lock().unwrap().take();
        if let Some(rx) = rx {
            let _ = rx.await;
        }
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
        self.inner.attach_args(n)
    }
}

/// The events of the registries of one test.
#[derive(Default)]
struct Events {
    rx: Mutex<Vec<tokio::sync::broadcast::Receiver<StateEvent>>>,
    buf: Mutex<Vec<StateEvent>>,
}

impl Events {
    fn attach(&self, r: &Registry) {
        self.rx.lock().unwrap().push(r.subscribe());
    }
    fn all(&self) -> Vec<StateEvent> {
        let mut buf = self.buf.lock().unwrap();
        for rx in self.rx.lock().unwrap().iter_mut() {
            while let Ok(e) = rx.try_recv() {
                buf.push(e);
            }
        }
        buf.clone()
    }
    fn clear(&self) {
        self.all();
        self.buf.lock().unwrap().clear();
    }
}

type Execs = Arc<Mutex<Vec<(Vec<String>, String)>>>;

/// The globals of a TS test (`tmux`, `now`, `execs`, `events`) and a folder for the store.
struct Ctx {
    tmux: Arc<HookTmux>,
    now: Arc<Mutex<f64>>,
    execs: Execs,
    events: Arc<Events>,
    dir: tempfile::TempDir,
}

impl Ctx {
    fn new() -> Ctx {
        init_env();
        Ctx {
            tmux: HookTmux::new(),
            now: Arc::new(Mutex::new(1_000_000.0)),
            execs: Default::default(),
            events: Default::default(),
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn store(&self) -> Store {
        Store::new(self.dir.path())
    }
    fn cfg(&self) -> Config {
        self.store().load_config()
    }
    fn advance(&self, ms: f64) {
        *self.now.lock().unwrap() += ms;
    }
    fn exec_list(&self) -> Vec<(Vec<String>, String)> {
        self.execs.lock().unwrap().clone()
    }
    /// The options of `mkReg`, with `START_OK`.
    fn opts(&self) -> RegistryOpts {
        let mut o = RegistryOpts::new(vec!["/bin/ac".into()], "http://x", "t").start_ok();
        o.inherited_otel_attrs = Some(String::new());
        let now = self.now.clone();
        o.now = Some(Arc::new(move || *now.lock().unwrap()));
        let ex = self.execs.clone();
        o.exec = Some(Arc::new(move |cmd, cwd| {
            ex.lock().unwrap().push((cmd, cwd));
            Box::pin(async { Ok(()) })
        }));
        o.store = Some(self.store());
        o
    }
    fn build(&self, tmux: Arc<dyn TmuxApi>, cfg: Config, opts: RegistryOpts) -> Registry {
        let r = Registry::local(tmux, cfg, opts);
        self.events.attach(&r);
        r
    }
    /// `mkReg()`.
    fn reg(&self) -> Registry {
        self.build(self.tmux.clone(), self.cfg(), self.opts())
    }
    /// A registry with a changed config and the default options.
    fn reg_cfg(&self, cfg: Config) -> Registry {
        self.build(self.tmux.clone(), cfg, self.opts())
    }
    fn evs(&self) -> Vec<StateEvent> {
        self.events.all()
    }
}

fn ev_worker(evs: &[StateEvent], id: &str) -> bool {
    evs.iter()
        .any(|e| matches!(e, StateEvent::Worker { worker } if worker.id == id))
}

fn ev_queued(evs: &[StateEvent], id: &str, count: u32) -> bool {
    evs.iter()
        .any(|e| matches!(e, StateEvent::Queued { id: i, count: c } if i == id && *c == count))
}

fn ev_removed_at(evs: &[StateEvent], id: &str) -> Option<usize> {
    evs.iter()
        .position(|e| matches!(e, StateEvent::Removed { id: i } if i == id))
}

fn arg_str(c: &FakeCall, i: usize) -> String {
    c.args[i].as_str().unwrap_or_default().to_string()
}

fn arg_cmd(c: &FakeCall) -> Vec<String> {
    c.args[3]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

fn first_cmd(ctx: &Ctx) -> Vec<String> {
    arg_cmd(&ctx.tmux.of("newSession")[0])
}

fn last_cmd(ctx: &Ctx) -> Vec<String> {
    arg_cmd(ctx.tmux.of("newSession").last().unwrap())
}

fn index_of(v: &[String], s: &str) -> usize {
    v.iter()
        .position(|x| x == s)
        .unwrap_or_else(|| panic!("{s} not in {v:?}"))
}

fn sends(ctx: &Ctx) -> Vec<FakeCall> {
    ctx.tmux.of("sendText")
}

fn send_texts(ctx: &Ctx) -> Vec<String> {
    sends(ctx).iter().map(|c| arg_str(c, 1)).collect()
}

fn acts(r: &Registry) -> Vec<String> {
    r.state().activity.into_iter().map(|a| a.text).collect()
}

fn err_of<T>(r: anyhow::Result<T>) -> String {
    match r {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.to_string(),
    }
}

fn assert_err<T>(r: anyhow::Result<T>, needle: &str) {
    let m = err_of(r);
    assert!(
        m.contains(needle),
        "error {m:?} does not contain {needle:?}"
    );
}

async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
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

fn seat_in(name: &str, repo: &str, role: Role) -> SpawnInput {
    let mut i = SpawnInput::new(name, repo);
    i.role = Some(role);
    i
}

fn with_agent(mut i: SpawnInput, agent: &str) -> SpawnInput {
    i.agent = Some(agent.to_string());
    i
}

fn wk(id: &str, name: &str, repo: &str, status: Status, x: f64, y: f64) -> Worker {
    Worker {
        id: id.into(),
        name: name.into(),
        role: Role::Worker,
        cwd: format!("/r/{repo}"),
        repo: repo.into(),
        branch: None,
        worktree: None,
        agent: None,
        session_id: None,
        last_sessions: None,
        options: None,
        status,
        task: "t".into(),
        x,
        y,
        last_user_input_at: None,
        w: None,
        h: None,
        kind: None,
        pid: None,
        host: None,
    }
}

/// An adapter that copies another one with a new id, label and `advisor` capability.
struct Wrap {
    inner: &'static dyn AgentAdapter,
    id: &'static str,
    label: &'static str,
    advisor: bool,
}

impl AgentAdapter for Wrap {
    fn id(&self) -> &'static str {
        self.id
    }
    fn label(&self) -> &'static str {
        self.label
    }
    fn icon(&self) -> &'static str {
        self.inner.icon()
    }
    fn color(&self) -> &'static str {
        self.inner.color()
    }
    fn bin(&self) -> &'static str {
        self.inner.bin()
    }
    fn caps(&self) -> AgentCaps {
        AgentCaps {
            advisor: self.advisor,
            ..self.inner.caps()
        }
    }
    fn options(&self) -> Vec<OptionField> {
        self.inner.options()
    }
    fn launch(&self, i: &LaunchInput) -> anyhow::Result<Launch> {
        self.inner.launch(i)
    }
    fn hook(&self, e: &str, p: &Value) -> Option<HookEvent> {
        self.inner.hook(e, p)
    }
    fn guard_reply(&self, d: GuardDecision, r: Option<&str>) -> Value {
        self.inner.guard_reply(d, r)
    }
    fn chat(&self, t: &str, f: u64) -> Option<ChatRead> {
        self.inner.chat(t, f)
    }
}

fn leak(w: Wrap) -> &'static dyn AgentAdapter {
    Box::leak(Box::new(w))
}

fn codex() -> &'static dyn AgentAdapter {
    adapter_by_id("codex").unwrap()
}

/// A table with a stub adapter that cannot advise, and a switch that makes codex unable to advise.
fn stub_lookup(codex_off: Arc<AtomicBool>) -> AdapterLookup {
    let stub = leak(Wrap {
        inner: codex(),
        id: "stub",
        label: "Stub",
        advisor: false,
    });
    let codex_off_adapter = leak(Wrap {
        inner: codex(),
        id: "codex",
        label: "Codex",
        advisor: false,
    });
    Arc::new(move |id| match id {
        "stub" => Some(stub),
        "codex" if codex_off.load(Ordering::SeqCst) => Some(codex_off_adapter),
        _ => adapter_by_id(id),
    })
}

/// `ensureAdvisor` of `src/advisor.ts`.
async fn ensure_advisor(reg: &Registry, cfg: &Config) -> anyhow::Result<()> {
    ac_core::advisor::ensure_advisor(reg, cfg).await
}

fn ext(pid: u32, session: &str, name: &str) -> ExternalSession {
    ExternalSession {
        pid,
        session_id: session.into(),
        cwd: "/r/Acme.Atlas".into(),
        name: name.into(),
        status: "idle".into(),
        started_at: 1,
        ancestor: false,
    }
}

fn ext1() -> ExternalSession {
    ext(4242, "sess-1", "acme-atlas-3f")
}

// ---------- Registry.spawn ----------

#[tokio::test(start_paused = true)]
async fn registry_spawn_makes_a_slug_id_and_a_tmux_session_in_the_repo_folder() {
    let c = Ctx::new();
    let r = c.reg();
    let w = r
        .spawn(spawn_in("Web App", "/r/Acme.Web.App"))
        .await
        .unwrap();
    assert_eq!(w.id, "web-app");
    assert_eq!(w.repo, "Acme.Web.App");
    let call = &c.tmux.of("newSession")[0];
    assert_eq!(arg_str(call, 0), "ac-web-app");
    assert_eq!(arg_str(call, 1), "/r/Acme.Web.App");
    assert_eq!(arg_cmd(call)[0], "claude");
    assert!(ev_worker(&c.evs(), "web-app"));
}

#[tokio::test(start_paused = true)]
async fn registry_spawn_a_second_worker_with_the_same_name_gets_a_suffix() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/a")).await.unwrap();
    assert_eq!(
        r.spawn(spawn_in("Nova", "/r/b")).await.unwrap().id,
        "nova-2"
    );
}

#[tokio::test(start_paused = true)]
async fn registry_spawn_worktree_option_creates_a_git_worktree_and_uses_it_as_cwd() {
    let c = Ctx::new();
    let r = c.reg();
    let mut i = spawn_in("Atlas", "/r/Acme.Atlas");
    i.worktree = Some(WorktreeInput {
        branch: "fix/x".into(),
        ..Default::default()
    });
    let w = r.spawn(i).await.unwrap();
    let ex = c.exec_list();
    let worktree = std::path::Path::new("/r")
        .join("worktrees")
        .join("Acme.Atlas-fix-x");
    let worktree = worktree.to_str().unwrap();
    let want: Vec<String> = ["git", "worktree", "add", worktree, "-b", "fix/x"]
        .map(String::from)
        .to_vec();
    assert_eq!(ex[0], (want, "/r/Acme.Atlas".to_string()));
    assert_eq!(w.cwd, worktree);
    assert_eq!(w.branch.as_deref(), Some("fix/x"));
}

#[tokio::test(start_paused = true)]
async fn registry_spawn_worktree_from_a_chosen_branch_passes_the_base_to_git() {
    let c = Ctx::new();
    let r = c.reg();
    let mut i = spawn_in("Atlas", "/r/B");
    i.worktree = Some(WorktreeInput {
        branch: "feat/y".into(),
        base: Some("origin/main".into()),
        existing: false,
    });
    r.spawn(i).await.unwrap();
    let worktree = std::path::Path::new("/r")
        .join("worktrees")
        .join("B-feat-y");
    let want: Vec<String> = [
        "git",
        "worktree",
        "add",
        worktree.to_str().unwrap(),
        "-b",
        "feat/y",
        "origin/main",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(c.exec_list()[0].0, want);
}

#[tokio::test(start_paused = true)]
async fn registry_spawn_a_branch_or_base_that_starts_with_dash_is_refused() {
    let c = Ctx::new();
    let r = c.reg();
    let mut i = spawn_in("B", "/r/B");
    i.worktree = Some(WorktreeInput {
        branch: "x".into(),
        base: Some("--force".into()),
        existing: false,
    });
    assert_err(r.spawn(i).await, "bad branch name");
    let mut i = spawn_in("B", "/r/B");
    i.worktree = Some(WorktreeInput {
        branch: "-x".into(),
        ..Default::default()
    });
    assert_err(r.spawn(i).await, "bad branch name");
    assert_eq!(c.exec_list().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn registry_spawn_advisor_role_always_gets_id_advisor() {
    let c = Ctx::new();
    let r = c.reg();
    let w = r
        .spawn(seat_in("Advisor", "/r", Role::Advisor))
        .await
        .unwrap();
    assert_eq!(w.id, "advisor");
}

// ---------- Registry.deliver (queue) ----------

#[tokio::test(start_paused = true)]
async fn registry_deliver_sends_directly_to_an_idle_worker_with_a_from_prefix_and_a_pulse() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.spawn(spawn_in("Atlas", "/r/b")).await.unwrap();
    assert_eq!(
        r.deliver("atlas", "nova", "hello").await.unwrap(),
        Delivery::Sent
    );
    let last = sends(&c).last().unwrap().clone();
    assert_eq!(
        last.args,
        vec![json!("ac-nova"), json!("[from Atlas] hello")]
    );
    assert!(
        c.evs().iter().any(
            |e| matches!(e, StateEvent::Pulse { from, to } if from == "atlas" && to == "nova")
        )
    );
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_holds_messages_while_claude_asks_to_trust_the_folder() {
    // A fresh install: the trust dialog defaults to "No, exit", so a typed Enter ended the advisor.
    let c = Ctx::new();
    let mut o = c.opts();
    o.trust_poll_ms = Some(5);
    let r = c.build(c.tmux.clone(), c.cfg(), o);
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    c.tmux.inner.set_screen(
        " Accessing workspace:\n /r/s\n ❯ No, exit\n   Yes, I trust this folder\n Enter to confirm · Esc to cancel\n",
    );
    assert_eq!(
        r.deliver("you", "nova", "first").await.unwrap(),
        Delivery::Queued
    );
    assert_eq!(
        r.deliver("advisor", "nova", "second").await.unwrap(),
        Delivery::Queued
    );
    assert!(sends(&c).is_empty());
    let held = |r: &Registry| {
        r.needs()
            .iter()
            .filter(|n| n.id == "nova" && n.text == ac_core::workers::TRUST_NEED)
            .count()
    };
    assert_eq!(held(&r), 1);

    // The user trusted the folder: the input box is back.
    c.tmux
        .inner
        .set_screen("────────────────────────\n> \n────────────────────────\n");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let texts: Vec<_> = sends(&c).iter().map(|s| s.args[1].clone()).collect();
    assert_eq!(texts, vec![json!("first"), json!("[from advisor] second")]);
    assert_eq!(held(&r), 0);
}

#[tokio::test(start_paused = true)]
async fn registry_stop_all_stops_every_running_session_and_skips_stopped_ones() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.spawn(spawn_in("Atlas", "/r/b")).await.unwrap();
    r.spawn(spawn_in("Vega", "/r/v")).await.unwrap();
    r.stop("vega").await.unwrap();
    let before = c.tmux.of("kill").len();
    let res = r.stop_all().await.unwrap();
    assert_eq!(res.stopped, vec!["nova".to_string(), "atlas".to_string()]);
    assert!(res.failed.is_empty());
    let kills: Vec<_> = c.tmux.of("kill")[before..]
        .iter()
        .map(|k| k.args[0].clone())
        .collect();
    assert_eq!(kills, vec![json!("ac-nova"), json!("ac-atlas")]);
    assert!(r.workers().iter().all(|w| w.status == Status::Stopped));
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_text_from_the_user_is_sent_without_a_prefix() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.deliver("you", "nova", "run tests").await.unwrap();
    let last = sends(&c).last().unwrap().clone();
    assert_eq!(last.args, vec![json!("ac-nova"), json!("run tests")]);
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_queues_when_the_target_needs_you_then_flushes_in_order_on_done() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.set_status("nova", Status::NeedsYou, None);
    assert_eq!(
        r.deliver("advisor", "nova", "one").await.unwrap(),
        Delivery::Queued
    );
    assert_eq!(
        r.deliver("advisor", "nova", "two").await.unwrap(),
        Delivery::Queued
    );
    assert_eq!(sends(&c).len(), 0);
    assert!(ev_queued(&c.evs(), "nova", 2));
    r.set_status("nova", Status::Done, None);
    sleep_ms(10).await;
    assert_eq!(
        send_texts(&c),
        vec!["[from advisor] one", "[from advisor] two"]
    );
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_a_message_queued_because_the_user_was_typing_is_sent_when_the_quiet_window_ends()
 {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.note_user_input("nova");
    c.advance(9_950.0); // 50 ms of quiet window left
    assert_eq!(
        r.deliver("advisor", "nova", "later").await.unwrap(),
        Delivery::Queued
    );
    c.advance(100.0);
    sleep_ms(250).await;
    assert_eq!(send_texts(&c), vec!["[from advisor] later"]);
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_i1_control_characters_and_line_breaks_are_removed_from_delivered_text() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.deliver("advisor", "nova", "a\rb\x1b[Zc\x03\nd\x7f!git push")
        .await
        .unwrap();
    let sent = arg_str(sends(&c).last().unwrap(), 1);
    assert!(
        !sent
            .chars()
            .any(|ch| (ch as u32) <= 0x1f || ch as u32 == 0x7f)
    );
    assert_eq!(sent, "[from advisor] a b[Zc d!git push");
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_i2_a_worker_with_a_tool_in_flight_is_busy_the_queue_flushes_when_the_tool_ends()
 {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.tool_start("nova");
    assert_eq!(
        r.deliver("advisor", "nova", "x").await.unwrap(),
        Delivery::Queued
    );
    r.tool_end("nova");
    sleep_ms(10).await;
    assert_eq!(send_texts(&c), vec!["[from advisor] x"]);
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_i2_the_waiting_status_does_not_flush_the_queue() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.set_status("nova", Status::NeedsYou, None);
    r.deliver("advisor", "nova", "x").await.unwrap();
    r.set_status("nova", Status::Waiting, None);
    sleep_ms(10).await;
    assert_eq!(sends(&c).len(), 0);
}

#[tokio::test(start_paused = true)]
async fn registry_deliver_queues_when_the_user_typed_into_the_terminal_less_than_10_s_ago() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.note_user_input("nova");
    c.advance(5_000.0);
    assert_eq!(
        r.deliver("advisor", "nova", "x").await.unwrap(),
        Delivery::Queued
    );
    c.advance(6_000.0);
    assert_eq!(
        r.deliver("advisor", "nova", "y").await.unwrap(),
        Delivery::Sent
    );
}

// ---------- Registry links ----------

#[tokio::test(start_paused = true)]
async fn registry_links_advisor_cannot_reconnect_a_link_the_user_cut_the_user_can() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.spawn(spawn_in("Fo", "/r/f")).await.unwrap();
    assert!(r.connect("nova", "fo", By::Advisor));
    r.cut("nova", "fo");
    assert!(!r.linked("nova", "fo"));
    assert!(!r.connect("nova", "fo", By::Advisor));
    assert!(r.connect("fo", "nova", By::You));
    let StateEvent::Snapshot { state, .. } = r.snapshot() else {
        panic!("not a snapshot")
    };
    assert!(!state.cut.contains(&link_key("nova", "fo")));
}

// ---------- Registry needs ----------

#[tokio::test(start_paused = true)]
async fn registry_needs_wait_need_resolves_with_the_decision_from_resolve_need() {
    let c = Ctx::new();
    let r = c.reg();
    let n = r.add_need(NewNeed {
        id: "nova".into(),
        kind: NeedKind::Guard,
        text: "Allow: git push".into(),
    });
    let p = r.wait_need(&n.nid, 5_000);
    r.resolve_need(&n.nid, NeedDecision::Allow, None);
    let d = p.await;
    assert_eq!(d.decision, NeedDecision::Allow);
    assert_eq!(d.text, None);
    assert!(r.needs().is_empty());
}

#[tokio::test(start_paused = true)]
async fn registry_needs_wait_need_times_out_and_removes_the_need() {
    let c = Ctx::new();
    let r = c.reg();
    let n = r.add_need(NewNeed {
        id: "nova".into(),
        kind: NeedKind::Guard,
        text: "x".into(),
    });
    assert_eq!(
        r.wait_need(&n.nid, 20).await.decision,
        NeedDecision::Timeout
    );
    assert!(r.needs().is_empty());
}

// ---------- Registry linked sessions ----------

struct Linked {
    alive: Arc<Mutex<HashSet<u32>>>,
    killed: Arc<Mutex<Vec<u32>>>,
    _dir: tempfile::TempDir,
}

/// `mkReg2`: a registry with a session file for pid 4242, an alive set and a kill record.
fn mk_reg2(c: &Ctx, alive_pids: &[u32], which_none: bool) -> (Registry, Linked) {
    let dir = tempfile::tempdir().unwrap();
    let file = json!({
        "pid": 4242, "sessionId": "sess-1", "cwd": "/r/Acme.Atlas", "name": "acme-atlas-3f",
        "status": "idle", "startedAt": 1, "ancestor": false, "kind": "interactive", "procStart": "1"
    });
    std::fs::write(dir.path().join("4242.json"), file.to_string()).unwrap();
    let alive: Arc<Mutex<HashSet<u32>>> =
        Arc::new(Mutex::new(alive_pids.iter().copied().collect()));
    let killed: Arc<Mutex<Vec<u32>>> = Default::default();
    let mut o = c.opts();
    o.bin = vec!["/b".into()];
    o.url = "u".into();
    let a = alive.clone();
    o.alive = Some(Arc::new(move |p| a.lock().unwrap().contains(&p)));
    let (a2, k2) = (alive.clone(), killed.clone());
    o.kill = Some(Arc::new(move |p| {
        k2.lock().unwrap().push(p);
        a2.lock().unwrap().remove(&p);
    }));
    o.sessions_dir = Some(dir.path().to_path_buf());
    o.ancestors = Some(vec![]);
    o.proc_start_of = Some(Arc::new(|_| Some("1".into())));
    o.cmdline_of = Some(Arc::new(|_| "claude".into()));
    if which_none {
        o.which = Some(Arc::new(|_| None));
    }
    let r = c.build(c.tmux.clone(), c.cfg(), o);
    (
        r,
        Linked {
            alive,
            killed,
            _dir: dir,
        },
    )
}

#[tokio::test(start_paused = true)]
async fn registry_linked_sessions_link_adds_a_linked_card_connected_to_the_advisor_no_tmux_session_is_made()
 {
    let c = Ctx::new();
    let (r, _l) = mk_reg2(&c, &[4242], false);
    r.spawn(seat_in("Advisor", "/r", Role::Advisor))
        .await
        .unwrap();
    let before = c.tmux.of("newSession").len();
    let w = r.link(&ext1());
    assert_eq!(w.kind, Some(Kind::Linked));
    assert_eq!(w.pid, Some(4242));
    assert_eq!(w.session_id.as_deref(), Some("sess-1"));
    assert_eq!(w.repo, "Acme.Atlas");
    assert_eq!(w.cwd, "/r/Acme.Atlas");
    assert!(r.linked("advisor", &w.id));
    assert_eq!(c.tmux.of("newSession").len(), before);
}

#[tokio::test(start_paused = true)]
async fn registry_linked_sessions_adopt_stops_the_old_process_then_resumes_the_conversation_in_tmux_keeping_the_card()
 {
    let c = Ctx::new();
    let (r, l) = mk_reg2(&c, &[4242], false);
    let linked = r.link(&ext1());
    r.move_to(&linked.id, 77.0, 88.0);
    let w = r.adopt(&ext1()).await.unwrap();
    assert_eq!(*l.killed.lock().unwrap(), vec![4242]);
    assert_eq!(w.id, linked.id);
    assert_eq!(w.kind, Some(Kind::Tmux));
    assert_eq!((w.x, w.y), (77.0, 88.0));
    let cmd = last_cmd(&c);
    assert_eq!(
        cmd[cmd.len() - 2..],
        ["--resume".to_string(), "sess-1".to_string()]
    );
    assert_eq!(
        r.workers()
            .iter()
            .filter(|x| x.session_id.as_deref() == Some("sess-1"))
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn registry_linked_sessions_adopt_with_a_start_error_the_card_is_stopped_with_the_error_not_idle_moved_into_the_console()
 {
    let c = Ctx::new();
    let (r, _l) = mk_reg2(&c, &[4242], true);
    let linked = r.link(&ext1());
    assert_err(r.adopt(&ext1()).await, "claude not found on PATH");
    let w = r.get(&linked.id).unwrap();
    assert_eq!(w.status, Status::Stopped);
    assert!(w.task.contains("claude not found on PATH"));
}

#[tokio::test(start_paused = true)]
async fn registry_linked_sessions_adopt_refuses_a_session_that_runs_the_console() {
    let c = Ctx::new();
    let (r, _l) = mk_reg2(&c, &[4242], false);
    let mut e = ext1();
    e.ancestor = true;
    assert_err(r.adopt(&e).await, "runs the console");
}

#[tokio::test(start_paused = true)]
async fn registry_linked_sessions_poll_linked_maps_busy_to_running_and_a_dead_pid_to_stopped() {
    let c = Ctx::new();
    let (r, l) = mk_reg2(&c, &[4242], false);
    let w = r.link(&ext1());
    r.poll_linked(Some(&|_| Some("busy".to_string())));
    assert_eq!(r.get(&w.id).unwrap().status, Status::Running);
    l.alive.lock().unwrap().clear();
    r.poll_linked(Some(&|_| None));
    assert_eq!(r.get(&w.id).unwrap().status, Status::Stopped);
}

#[tokio::test(start_paused = true)]
async fn registry_linked_sessions_discover_does_not_mark_a_live_linked_card_as_stopped() {
    let c = Ctx::new();
    let (r, _l) = mk_reg2(&c, &[4242], false);
    let w = r.link(&ext1());
    r.discover().await.unwrap();
    assert_ne!(r.get(&w.id).unwrap().status, Status::Stopped);
}

#[tokio::test(start_paused = true)]
async fn registry_linked_sessions_a_message_from_the_user_to_a_linked_card_is_refused() {
    let c = Ctx::new();
    let (r, _l) = mk_reg2(&c, &[4242], false);
    let w = r.link(&ext1());
    assert_err(r.deliver("you", &w.id, "hi").await, "linked");
}

// ---------- Registry.discover ----------

#[tokio::test(start_paused = true)]
async fn registry_discover_restores_known_sessions_adds_unknown_ones_marks_missing_ones_stopped() {
    let c = Ctx::new();
    c.store().save_state(&State {
        workers: vec![
            wk("nova", "Nova", "s", Status::Running, 11.0, 22.0),
            wk("atlas", "Atlas", "b", Status::Running, 0.0, 0.0),
        ],
        links: vec![],
        cut: vec![],
        activity: vec![],
        steps: None,
    });
    for s in ["ac-nova", "ac-x", "other"] {
        c.tmux.add_session(s);
    }
    let r = c.reg();
    r.discover().await.unwrap();
    let ws = r.workers();
    let nova = ws.iter().find(|w| w.id == "nova").unwrap();
    assert_eq!((nova.x, nova.y), (11.0, 22.0));
    let x = ws.iter().find(|w| w.id == "x").expect("x is added");
    assert!(x.y > 22.0 + 500.0); // placed below known boxes, not on top
    assert_eq!(
        ws.iter().find(|w| w.id == "atlas").unwrap().status,
        Status::Stopped
    );
    assert!(ws.iter().all(|w| w.id != "other"));
}

// ---------- start() and the config ----------

#[tokio::test(start_paused = true)]
async fn start_with_an_unknown_agent_throws_and_starts_nothing() {
    let c = Ctx::new();
    let r = c.reg();
    let w = r.spawn(spawn_in("Nova", "/r/a")).await.unwrap();
    r.update(&w.id, |w| w.agent = Some("nope".into()));
    assert_err(r.restart(&w.id, true).await, "unknown agent: nope");
    assert_eq!(c.tmux.of("newSession").len(), 1); // only the first spawn
    assert_eq!(c.tmux.of("kill").len(), 0); // the old session stays alive
}

#[tokio::test(start_paused = true)]
async fn start_merges_config_agents_codex_under_worker_options() {
    let c = Ctx::new();
    // Ruling: `Config.agents` holds strings only. The TS value `bad: 5` cannot exist here, so it is left out.
    let mut cfg = c.cfg();
    let codex_cfg: BTreeMap<String, String> = [("model", "cfg-model"), ("reasoning", "low")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    cfg.agents = Some([("codex".to_string(), codex_cfg)].into_iter().collect());
    let r = c.reg_cfg(cfg);
    let mut i = with_agent(spawn_in("Cx", "/r/a"), "codex");
    i.options = Some(
        [("reasoning".to_string(), "high".to_string())]
            .into_iter()
            .collect(),
    );
    r.spawn(i).await.unwrap();
    let cmd = first_cmd(&c);
    assert!(cmd.contains(&"model=\"cfg-model\"".to_string()));
    assert!(cmd.contains(&"model_reasoning_effort=\"high\"".to_string()));
    assert!(!cmd.contains(&"model_reasoning_effort=\"low\"".to_string()));
    let w = r.get("cx").unwrap();
    assert_eq!(w.agent.as_deref(), Some("codex"));
    assert_eq!(
        w.options,
        Some(
            [("reasoning".to_string(), "high".to_string())]
                .into_iter()
                .collect()
        )
    );
}

#[tokio::test(start_paused = true)]
async fn spawn_uses_config_default_worker_agent_when_the_input_has_no_agent() {
    let c = Ctx::new();
    let mut cfg = c.cfg();
    cfg.default_worker_agent = Some("codex".into());
    let r = c.reg_cfg(cfg);
    let w = r.spawn(spawn_in("Cx", "/r/a")).await.unwrap();
    assert_eq!(w.agent.as_deref(), Some("codex"));
    assert_eq!(first_cmd(&c)[0], "codex");
}

#[tokio::test(start_paused = true)]
async fn default_worker_agent_does_not_apply_to_the_advisor_seat() {
    let c = Ctx::new();
    let mut cfg = c.cfg();
    cfg.default_worker_agent = Some("codex".into());
    let r = c.reg_cfg(cfg);
    let a = r
        .spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    assert_eq!(a.agent, None);
    assert_eq!(first_cmd(&c)[0], "claude");
    let w = r.spawn(spawn_in("Cx", "/r/b")).await.unwrap();
    assert_eq!(w.agent.as_deref(), Some("codex"));
}

#[tokio::test(start_paused = true)]
async fn start_passes_hook_timeout_sec_to_the_adapter() {
    let c = Ctx::new();
    let mut cfg = c.cfg();
    cfg.hook_timeout_sec = 900.0;
    let r = c.reg_cfg(cfg);
    r.spawn(with_agent(spawn_in("Cx", "/r/a"), "codex"))
        .await
        .unwrap();
    assert!(first_cmd(&c).iter().any(|a| a.contains("--max-time 930")));
}

#[tokio::test(start_paused = true)]
async fn default_worker_agent_codex_options_are_validated_against_codex_and_the_worker_stores_it() {
    let c = Ctx::new();
    let mut cfg = c.cfg();
    cfg.default_worker_agent = Some("codex".into());
    let r = c.reg_cfg(cfg);
    let mut i = spawn_in("Cx", "/r/a");
    i.options = Some(
        [("reasoning".to_string(), "high".to_string())]
            .into_iter()
            .collect(),
    );
    let w = r.spawn(i).await.unwrap();
    assert_eq!(w.agent.as_deref(), Some("codex"));
    assert_eq!(first_cmd(&c)[0], "codex");
}

#[tokio::test(start_paused = true)]
async fn unknown_default_worker_agent_spawn_throws_before_the_worktree_and_the_session() {
    let c = Ctx::new();
    let mut cfg = c.cfg();
    cfg.default_worker_agent = Some("nope".into());
    let r = c.reg_cfg(cfg);
    let mut i = spawn_in("X", "/r/a");
    i.worktree = Some(WorktreeInput {
        branch: "fix/x".into(),
        ..Default::default()
    });
    assert_err(r.spawn(i).await, "unknown agent: nope");
    assert_eq!(c.exec_list().len(), 0);
    assert_eq!(c.tmux.of("newSession").len(), 0);
}

// ---------- Registry.resize ----------

#[tokio::test(start_paused = true)]
async fn registry_resize_clamps_rounds_emits_and_keeps_w_h_after_a_state_reload() {
    let c = Ctx::new();
    let r = c.reg();
    let w = r.spawn(spawn_in("Nova", "/r/a")).await.unwrap();
    c.events.clear();
    r.resize(&w.id, Some(700.4), Some(5000.0));
    let got = r.get(&w.id).unwrap();
    assert_eq!((got.w, got.h), (Some(700.0), Some(1600.0)));
    assert!(c.evs().iter().any(
        |e| matches!(e, StateEvent::Worker { worker } if worker.id == w.id && worker.w == Some(700.0))
    ));
    r.flush();
    let r2 = c.reg();
    let got2 = r2.get(&w.id).unwrap();
    assert_eq!((got2.w, got2.h), (Some(700.0), Some(1600.0)));
}

#[tokio::test(start_paused = true)]
async fn registry_resize_without_a_size_it_removes_w_h() {
    let c = Ctx::new();
    let r = c.reg();
    let w = r.spawn(spawn_in("Nova", "/r/a")).await.unwrap();
    r.resize(&w.id, Some(800.0), Some(500.0));
    r.resize(&w.id, None, None);
    let got = r.get(&w.id).unwrap();
    assert_eq!(got.w, None);
    assert_eq!(got.h, None);
}

// ---------- Registry.swapAdvisor ----------

const PROMPT: &str = "RULE one\n- use SendMessage for linked\nRULE two";

async fn mk_adv(c: &Ctx) -> Registry {
    let mut o = c.opts();
    o.advisor_prompt = Some(PROMPT.into());
    o.swap_settle_ms = Some(0);
    o.adapters = Some(stub_lookup(Arc::new(AtomicBool::new(false))));
    let r = c.build(c.tmux.clone(), c.cfg(), o);
    r.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    r
}

#[tokio::test(start_paused = true)]
async fn swap_advisor_to_codex_saves_the_claude_session_id_kills_starts_codex_fresh() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.update("advisor", |w| w.session_id = Some("cl-1".into()));
    let w = r.swap_advisor("codex").await.unwrap();
    assert_eq!(arg_str(c.tmux.of("kill").last().unwrap(), 0), "ac-advisor");
    assert_eq!(w.agent.as_deref(), Some("codex"));
    assert_eq!(
        w.last_sessions,
        Some(
            [("claude".to_string(), "cl-1".to_string())]
                .into_iter()
                .collect()
        )
    );
    assert_eq!(w.session_id, None);
    assert_eq!(last_cmd(&c)[0], "codex");
    assert!(!last_cmd(&c).contains(&"resume".to_string()));
    assert_eq!(w.status, Status::Idle);
    assert_eq!(w.task, "Switched to Codex");
}

#[tokio::test(start_paused = true)]
async fn swap_back_to_claude_resumes_the_saved_claude_session_id_resume_id() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.update("advisor", |w| w.session_id = Some("cl-1".into()));
    r.swap_advisor("codex").await.unwrap();
    r.update("advisor", |w| w.session_id = Some("cx-1".into()));
    let w = r.swap_advisor("claude").await.unwrap();
    assert_eq!(w.session_id.as_deref(), Some("cl-1"));
    assert_eq!(
        w.last_sessions,
        Some(
            [("claude", "cl-1"), ("codex", "cx-1")]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        )
    );
    let cmd = last_cmd(&c);
    assert_eq!(cmd[index_of(&cmd, "--resume") + 1], "cl-1");
}

#[tokio::test(start_paused = true)]
async fn swap_to_the_same_agent_does_nothing() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    let before = c.tmux.calls_len();
    let w = r.swap_advisor("claude").await.unwrap();
    assert_eq!(w.id, "advisor");
    assert_eq!(c.tmux.calls_len(), before);
}

#[tokio::test(start_paused = true)]
async fn swap_to_unknown_agent_throws_and_does_not_kill() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    assert_err(r.swap_advisor("nope").await, "unknown agent: nope");
    assert_err(r.swap_advisor("toString").await, "unknown agent");
    assert_eq!(c.tmux.of("kill").len(), 0);
    assert_eq!(r.get("advisor").unwrap().agent, None);
}

#[tokio::test(start_paused = true)]
async fn swap_with_no_advisor_throws() {
    let c = Ctx::new();
    let r = c.reg();
    assert_err(r.swap_advisor("codex").await, "no advisor");
}

#[tokio::test(start_paused = true)]
async fn swap_with_no_session_id_saves_nothing() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    let w = r.swap_advisor("codex").await.unwrap();
    assert_eq!(w.last_sessions, None);
    assert_eq!(w.session_id, None);
}

#[tokio::test(start_paused = true)]
async fn swap_clears_the_advisor_needs_and_queue() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.spawn(spawn_in("Nova", "/r/b")).await.unwrap();
    let need = |id: &str, kind, text: &str| NewNeed {
        id: id.into(),
        kind,
        text: text.into(),
    };
    r.add_need(need("advisor", NeedKind::Permission, "p"));
    r.add_need(need("advisor", NeedKind::Waiting, "w"));
    r.add_need(need("nova", NeedKind::Permission, "other"));
    r.tool_start("advisor");
    r.deliver("nova", "advisor", "hello").await.unwrap();
    assert_eq!(r.queued_for("advisor"), 1);
    r.swap_advisor("codex").await.unwrap();
    assert_eq!(
        r.needs().iter().map(|n| n.id.clone()).collect::<Vec<_>>(),
        vec!["nova"]
    );
    assert_eq!(r.queued_for("advisor"), 0);
    assert!(ev_queued(&c.evs(), "advisor", 0));
    // The pending-tool mark is gone: a new message is sent at once.
    assert_eq!(
        r.deliver("nova", "advisor", "again").await.unwrap(),
        Delivery::Sent
    );
}

#[tokio::test(start_paused = true)]
async fn a_deliver_during_the_swap_is_queued_not_sent_it_is_sent_once_after_the_settle_time() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.set_swap_settle_ms(Some(30));
    let release = c.tmux.block_kill();
    let r2 = r.clone();
    let p = tokio::spawn(async move { r2.swap_advisor("codex").await });
    sleep_ms(5).await;
    assert_eq!(
        r.deliver("you", "advisor", "during").await.unwrap(),
        Delivery::Queued
    );
    assert_eq!(sends(&c).len(), 0);
    release.send(()).unwrap();
    p.await.unwrap().unwrap();
    // Settle time still runs: the new TUI may be loading.
    assert_eq!(
        r.deliver("you", "advisor", "settling").await.unwrap(),
        Delivery::Queued
    );
    assert_eq!(sends(&c).len(), 0);
    sleep_ms(80).await;
    assert_eq!(sends(&c).len(), 2);
    let names: Vec<String> = sends(&c).iter().map(|x| arg_str(x, 0)).collect();
    assert_eq!(names, vec!["ac-advisor", "ac-advisor"]);
}

#[tokio::test(start_paused = true)]
async fn a_start_failure_releases_the_busy_mark_at_once() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.set_swap_settle_ms(Some(60_000));
    c.tmux.set_mode(NewMode::Fail("boom".into()));
    assert_err(r.swap_advisor("codex").await, "boom");
    assert!(!r.has_pending_tool("advisor"));
    c.tmux.set_mode(NewMode::Normal);
}

#[tokio::test(start_paused = true)]
async fn the_swap_logs_the_queued_messages_it_drops() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.spawn(spawn_in("Nova", "/r/b")).await.unwrap();
    r.tool_start("advisor");
    r.deliver("nova", "advisor", "one").await.unwrap();
    r.deliver("nova", "advisor", "two").await.unwrap();
    r.swap_advisor("codex").await.unwrap();
    assert!(acts(&r).contains(&"Dropped 2 queued message(s) for the advisor (swap).".to_string()));
}

#[tokio::test(start_paused = true)]
async fn no_drop_line_when_nothing_was_queued() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.swap_advisor("codex").await.unwrap();
    assert!(!acts(&r).iter().any(|a| a.starts_with("Dropped")));
}

#[tokio::test(start_paused = true)]
async fn start_passes_codex_rules_without_the_send_message_line_claude_rules_unchanged() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    let claude_cmd = last_cmd(&c);
    assert_eq!(
        claude_cmd[index_of(&claude_cmd, "--append-system-prompt") + 1],
        PROMPT
    );
    r.swap_advisor("codex").await.unwrap();
    let di = last_cmd(&c)
        .into_iter()
        .find(|a| a.starts_with("developer_instructions="))
        .unwrap();
    let v: String = serde_json::from_str(&di["developer_instructions=".len()..]).unwrap();
    assert_eq!(v, "RULE one\nRULE two");
}

#[tokio::test(start_paused = true)]
async fn swap_denies_a_guard_need_with_a_waiter_the_final_status_is_idle() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    let need = r.add_need(NewNeed {
        id: "advisor".into(),
        kind: NeedKind::Guard,
        text: "Allow: git push".into(),
    });
    // The same code path as the hook server after a waiter ends.
    let fut = r.wait_need(&need.nid, 60_000);
    let r2 = r.clone();
    let after = tokio::spawn(async move {
        let d = fut.await;
        r2.set_status("advisor", Status::Running, Some("Bash: git push"));
        d
    });
    r.set_status("advisor", Status::NeedsYou, Some("Waiting for you"));
    r.swap_advisor("codex").await.unwrap();
    let d = after.await.unwrap();
    assert_eq!(d.decision, NeedDecision::Deny);
    assert_eq!(d.text, None);
    assert!(!r.needs().iter().any(|n| n.id == "advisor"));
    let a = r.get("advisor").unwrap();
    assert_eq!(a.status, Status::Idle);
    assert_eq!(a.task, "Switched to Codex");
}

#[tokio::test(start_paused = true)]
async fn a_swap_that_is_restarted_by_a_new_registry_resumes_the_saved_sessions() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    r.update("advisor", |w| w.session_id = Some("cl-1".into()));
    r.swap_advisor("codex").await.unwrap();
    r.update("advisor", |w| w.session_id = Some("cx-1".into()));
    r.flush();
    let t2 = HookTmux::new();
    let mut o = c.opts();
    o.advisor_prompt = Some(PROMPT.into());
    let r2 = c.build(t2.clone(), c.cfg(), o);
    r2.discover().await.unwrap();
    assert_eq!(r2.get("advisor").unwrap().status, Status::Stopped);
    let mut cfg = c.cfg();
    cfg.advisor_agent = Some("claude".into());
    ensure_advisor(&r2, &cfg).await.unwrap();
    let cmd = arg_cmd(t2.of("newSession").last().unwrap());
    assert_eq!(cmd[0], "codex");
    assert!(cmd[index_of(&cmd, "resume")..].contains(&"cx-1".to_string()));
    assert_eq!(
        r2.get("advisor").unwrap().last_sessions,
        Some(
            [("claude".to_string(), "cl-1".to_string())]
                .into_iter()
                .collect()
        )
    );
}

#[tokio::test(start_paused = true)]
async fn start_fails_after_the_kill_advisor_stopped_with_the_reason_error_rethrown() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    c.tmux.set_mode(NewMode::FailOnce("boom".into()));
    assert_err(r.swap_advisor("codex").await, "boom");
    let a = r.get("advisor").unwrap();
    assert_eq!(a.status, Status::Stopped);
    assert_eq!(a.task, "Swap failed: boom");
    // The guard is released: a new swap can run.
    r.swap_advisor("claude").await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_second_swap_while_one_runs_throws() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    let r2 = r.clone();
    let first = tokio::spawn(async move { r2.swap_advisor("codex").await });
    yield_all().await;
    assert_err(r.swap_advisor("codex").await, "a swap is already running");
    first.await.unwrap().unwrap();
    assert_eq!(r.get("advisor").unwrap().agent.as_deref(), Some("codex"));
}

#[tokio::test(start_paused = true)]
async fn an_agent_without_caps_advisor_cannot_take_the_seat() {
    let c = Ctx::new();
    let r = mk_adv(&c).await;
    assert_err(r.swap_advisor("stub").await, "Stub cannot be the advisor");
    assert_eq!(c.tmux.of("kill").len(), 0);
}

// ---------- Registry reviewer seat ----------

const ADV: &str = "ADVISOR RULES";
const REV: &str = "REVIEWER RULES";

async fn mk_seats(c: &Ctx, lead: &str, rev: &str) -> (Registry, Arc<AtomicBool>) {
    let off = Arc::new(AtomicBool::new(false));
    let mut o = c.opts();
    o.advisor_prompt = Some(ADV.into());
    o.reviewer_prompt = Some(REV.into());
    o.swap_settle_ms = Some(0);
    o.adapters = Some(stub_lookup(off.clone()));
    let r = c.build(c.tmux.clone(), c.cfg(), o);
    r.spawn(with_agent(seat_in("Advisor", "/r/a", Role::Advisor), lead))
        .await
        .unwrap();
    r.add_reviewer(rev).await.unwrap();
    (r, off)
}

/// A registry with no `START_OK` wait and no `swap_settle_ms`, as the TS tests build for some cases.
fn mk_plain(c: &Ctx) -> Registry {
    let mut o = c.opts();
    o.adapters = Some(stub_lookup(Arc::new(AtomicBool::new(false))));
    c.build(c.tmux.clone(), c.cfg(), o)
}

fn reviewer_links(r: &Registry) -> Vec<Vec<String>> {
    r.links()
        .into_iter()
        .filter(|l| l.a == "reviewer" || l.b == "reviewer")
        .map(|l| {
            let mut v = vec![l.a, l.b];
            v.sort();
            v
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn add_reviewer_id_reviewer_role_reviewer_own_agent_lead_cwd_position_right_of_the_lead_one_link()
 {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    let lead = r.get("advisor").unwrap();
    let rev = r.get("reviewer").unwrap();
    assert_eq!(rev.role, Role::Reviewer);
    assert_eq!(rev.agent.as_deref(), Some("codex"));
    assert_eq!(rev.cwd, lead.cwd);
    assert_eq!(rev.x, lead.x + lead.w.unwrap_or(760.0) + 60.0);
    assert_eq!(rev.y, lead.y);
    assert_eq!(
        reviewer_links(&r),
        vec![vec!["advisor".to_string(), "reviewer".to_string()]]
    );
    assert!(acts(&r).contains(&"Added a reviewer (Codex).".to_string()));
}

#[tokio::test(start_paused = true)]
async fn add_reviewer_uses_the_width_of_the_lead_when_it_was_resized() {
    let c = Ctx::new();
    let r = mk_plain(&c);
    r.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    r.resize("advisor", Some(900.0), Some(500.0));
    r.add_reviewer("claude").await.unwrap();
    assert_eq!(
        r.get("reviewer").unwrap().x,
        r.get("advisor").unwrap().x + 900.0 + 60.0
    );
}

#[tokio::test(start_paused = true)]
async fn add_reviewer_errors_a_reviewer_exists_no_advisor_unknown_agent_agent_without_caps_advisor()
{
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    assert_err(r.add_reviewer("claude").await, "a reviewer exists");
    let c2 = Ctx::new();
    let r2 = mk_plain(&c2);
    assert_err(r2.add_reviewer("claude").await, "no advisor");
    assert_err(r.add_reviewer("nope").await, "unknown agent");
    assert_err(r.add_reviewer("toString").await, "unknown agent");
    r2.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    assert_err(r2.add_reviewer("stub").await, "Stub cannot be the reviewer");
    assert!(r2.get("reviewer").is_none());
}

#[tokio::test(start_paused = true)]
async fn the_reviewer_gets_the_reviewer_rules_the_lead_keeps_the_advisor_rules_both_adapters() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    let di = last_cmd(&c)
        .into_iter()
        .find(|a| a.starts_with("developer_instructions="))
        .unwrap();
    let v: String = serde_json::from_str(&di["developer_instructions=".len()..]).unwrap();
    assert_eq!(v, REV);
    r.remove_reviewer().await.unwrap();
    r.add_reviewer("claude").await.unwrap();
    let cmd = last_cmd(&c);
    assert_eq!(cmd[index_of(&cmd, "--append-system-prompt") + 1], REV);
    let first = first_cmd(&c);
    assert_eq!(first[index_of(&first, "--append-system-prompt") + 1], ADV);
}

#[tokio::test(start_paused = true)]
async fn connect_refuses_a_reviewer_worker_pair_for_both_by_values_and_either_order() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    let w = r.spawn(spawn_in("Nova", "/r/b")).await.unwrap();
    assert!(!r.connect("reviewer", &w.id, By::Advisor));
    assert!(!r.connect(&w.id, "reviewer", By::You));
    assert!(!r.connect("reviewer", &w.id, By::You));
    assert!(!r.linked("reviewer", &w.id));
    // The reviewer keeps its one link, and a new worker is not linked to it.
    assert_eq!(reviewer_links(&r).len(), 1);
    assert!(r.linked("advisor", &w.id));
}

#[tokio::test(start_paused = true)]
async fn remove_reviewer_needs_denied_queue_cleared_link_removed_lead_keeps_running_review_focus_5()
{
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    let w = r.spawn(spawn_in("Nova", "/r/b")).await.unwrap();
    r.add_need(NewNeed {
        id: "reviewer".into(),
        kind: NeedKind::Permission,
        text: "p".into(),
    });
    r.add_need(NewNeed {
        id: "advisor".into(),
        kind: NeedKind::Permission,
        text: "lead need".into(),
    });
    r.tool_start("reviewer");
    r.deliver("advisor", "reviewer", "q1").await.unwrap();
    assert_eq!(r.queued_for("reviewer"), 1);
    let kills_before = c.tmux.of("kill").len();
    r.remove_reviewer().await.unwrap();
    assert!(r.get("reviewer").is_none());
    assert_eq!(
        r.needs().iter().map(|n| n.id.clone()).collect::<Vec<_>>(),
        vec!["advisor"]
    );
    assert_eq!(r.queued_for("reviewer"), 0);
    assert!(ev_queued(&c.evs(), "reviewer", 0));
    assert!(reviewer_links(&r).is_empty());
    let kills: Vec<String> = c.tmux.of("kill")[kills_before..]
        .iter()
        .map(|k| arg_str(k, 0))
        .collect();
    assert_eq!(kills, vec!["ac-reviewer"]);
    assert_ne!(r.get("advisor").unwrap().status, Status::Stopped);
    assert!(r.linked("advisor", &w.id));
    assert!(acts(&r).contains(&"Removed the reviewer.".to_string()));
    assert_err(r.remove_reviewer().await, "no reviewer");
}

#[tokio::test(start_paused = true)]
async fn swap_seat_reviewer_saves_its_session_resumes_from_its_own_last_sessions_own_settle_mark() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    r.update("reviewer", |w| w.session_id = Some("cx-1".into()));
    r.update("advisor", |w| w.session_id = Some("cl-lead".into()));
    r.swap_seat(Seat::Reviewer, "claude").await.unwrap();
    let rev = r.get("reviewer").unwrap();
    assert_eq!(rev.agent.as_deref(), Some("claude"));
    assert_eq!(
        rev.last_sessions,
        Some(
            [("codex".to_string(), "cx-1".to_string())]
                .into_iter()
                .collect()
        )
    );
    let lead = r.get("advisor").unwrap();
    assert_eq!(lead.agent.as_deref(), Some("claude"));
    assert_eq!(lead.last_sessions, None);
    assert_eq!(arg_str(c.tmux.of("kill").last().unwrap(), 0), "ac-reviewer");
    assert!(acts(&r).contains(&"Reviewer switched from Codex to Claude.".to_string()));
    r.update("reviewer", |w| w.session_id = Some("cl-1".into()));
    r.swap_seat(Seat::Reviewer, "codex").await.unwrap();
    let cmd = last_cmd(&c);
    assert_eq!(cmd[0], "codex");
    assert!(cmd[index_of(&cmd, "resume")..].contains(&"cx-1".to_string()));
}

#[tokio::test(start_paused = true)]
async fn swap_seat_reviewer_need_denial_dropped_queue_line_start_failure_stops_it_phase_4_rules() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    r.add_need(NewNeed {
        id: "reviewer".into(),
        kind: NeedKind::Permission,
        text: "p".into(),
    });
    r.tool_start("reviewer");
    r.deliver("advisor", "reviewer", "hello").await.unwrap();
    r.swap_seat(Seat::Reviewer, "claude").await.unwrap();
    assert_eq!(r.needs().len(), 0);
    assert_eq!(r.queued_for("reviewer"), 0);
    assert!(acts(&r).contains(&"Dropped 1 queued message(s) for the reviewer (swap).".to_string()));
    c.tmux.set_mode(NewMode::FailOnce("boom".into()));
    assert_err(r.swap_seat(Seat::Reviewer, "codex").await, "boom");
    let rev = r.get("reviewer").unwrap();
    assert_eq!(rev.status, Status::Stopped);
    assert_eq!(rev.task, "Swap failed: boom");
    assert_ne!(r.get("advisor").unwrap().status, Status::Stopped);
    r.swap_seat(Seat::Reviewer, "codex").await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn swap_seat_reviewer_settle_timer_is_per_seat_a_swap_of_the_lead_does_not_cancel_it() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    r.set_swap_settle_ms(Some(30));
    r.swap_seat(Seat::Reviewer, "claude").await.unwrap();
    r.swap_seat(Seat::Advisor, "codex").await.unwrap();
    assert_eq!(
        r.deliver("you", "reviewer", "x").await.unwrap(),
        Delivery::Queued
    );
    assert_eq!(
        r.deliver("you", "advisor", "y").await.unwrap(),
        Delivery::Queued
    );
    sleep_ms(80).await;
    let mut names: Vec<String> = sends(&c).iter().map(|x| arg_str(x, 0)).collect();
    names.sort();
    assert_eq!(names, vec!["ac-advisor", "ac-reviewer"]);
}

#[tokio::test(start_paused = true)]
async fn swap_seat_one_lock_for_both_seats_the_unknown_seat_and_a_missing_reviewer_are_errors() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    let r2 = r.clone();
    let first = tokio::spawn(async move { r2.swap_seat(Seat::Reviewer, "claude").await });
    yield_all().await;
    assert_err(
        r.swap_seat(Seat::Advisor, "codex").await,
        "a swap is already running",
    );
    first.await.unwrap().unwrap();
    assert_err(r.swap_seat(Seat::Reviewer, "nope").await, "unknown agent");
    r.remove_reviewer().await.unwrap();
    assert_err(r.swap_seat(Seat::Reviewer, "codex").await, "no reviewer");
    r.swap_advisor("codex").await.unwrap();
    assert_eq!(r.get("advisor").unwrap().agent.as_deref(), Some("codex"));
}

#[tokio::test(start_paused = true)]
async fn swap_roles_advisor_first_then_reviewer_each_resumes_from_its_own_last_sessions() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    r.update("advisor", |w| w.session_id = Some("cl-1".into()));
    r.update("reviewer", |w| w.session_id = Some("cx-1".into()));
    let res = r.swap_roles().await.unwrap();
    assert_eq!(res.advisor.agent.as_deref(), Some("codex"));
    assert_eq!(res.reviewer.agent.as_deref(), Some("claude"));
    let one = |k: &str, v: &str| Some([(k.to_string(), v.to_string())].into_iter().collect());
    assert_eq!(
        r.get("advisor").unwrap().last_sessions,
        one("claude", "cl-1")
    );
    assert_eq!(
        r.get("reviewer").unwrap().last_sessions,
        one("codex", "cx-1")
    );
    let kills = c.tmux.of("kill");
    let last2: Vec<String> = kills[kills.len() - 2..]
        .iter()
        .map(|k| arg_str(k, 0))
        .collect();
    assert_eq!(last2, vec!["ac-advisor", "ac-reviewer"]);
    // Swap back: each seat resumes the agent it held before.
    r.update("advisor", |w| w.session_id = Some("cx-2".into()));
    r.update("reviewer", |w| w.session_id = Some("cl-2".into()));
    r.swap_roles().await.unwrap();
    assert_eq!(
        r.get("advisor").unwrap().session_id.as_deref(),
        Some("cl-1")
    );
    assert_eq!(
        r.get("reviewer").unwrap().session_id.as_deref(),
        Some("cx-1")
    );
    // Both timers ran: both seats take messages.
    assert_eq!(
        r.deliver("you", "advisor", "a").await.unwrap(),
        Delivery::Sent
    );
    assert_eq!(
        r.deliver("you", "reviewer", "b").await.unwrap(),
        Delivery::Sent
    );
}

#[tokio::test(start_paused = true)]
async fn swap_roles_with_the_same_agent_changes_nothing() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "claude").await;
    let kills = c.tmux.of("kill").len();
    let res = r.swap_roles().await.unwrap();
    assert_eq!(res.advisor.agent.as_deref(), Some("claude"));
    assert_eq!(res.reviewer.agent.as_deref(), Some("claude"));
    assert_eq!(c.tmux.of("kill").len(), kills);
}

#[tokio::test(start_paused = true)]
async fn swap_roles_with_no_reviewer_or_while_a_seat_swaps_error_nothing_stops_review_focus_4() {
    let c = Ctx::new();
    let solo = mk_plain(&c);
    solo.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    assert_err(solo.swap_roles().await, "no reviewer");
    assert_eq!(c.tmux.of("kill").len(), 0);
    let c2 = Ctx::new();
    let (r, _) = mk_seats(&c2, "claude", "codex").await;
    let kills = c2.tmux.of("kill").len();
    let r2 = r.clone();
    let first = tokio::spawn(async move { r2.swap_seat(Seat::Advisor, "codex").await });
    yield_all().await;
    assert_err(r.swap_roles().await, "a swap is already running");
    first.await.unwrap().unwrap();
    assert_eq!(c2.tmux.of("kill").len(), kills + 1);
    r.swap_seat(Seat::Reviewer, "claude").await.unwrap();
    let r3 = r.clone();
    let p = tokio::spawn(async move { r3.swap_roles().await });
    yield_all().await;
    assert_err(
        r.swap_seat(Seat::Reviewer, "codex").await,
        "a swap is already running",
    );
    p.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn swap_roles_an_agent_that_cannot_advise_error_before_any_kill() {
    let c = Ctx::new();
    let (r, off) = mk_seats(&c, "claude", "codex").await;
    let kills = c.tmux.of("kill").len();
    off.store(true, Ordering::SeqCst);
    assert_err(r.swap_roles().await, "cannot be the advisor");
    off.store(false, Ordering::SeqCst);
    assert_eq!(c.tmux.of("kill").len(), kills);
}

#[tokio::test(start_paused = true)]
async fn remove_reviewer_during_a_reviewer_swap_is_refused_one_session_and_the_worker_remain() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    let release = c.tmux.block_new();
    let r2 = r.clone();
    let p = tokio::spawn(async move { r2.swap_seat(Seat::Reviewer, "claude").await });
    sleep_ms(10).await;
    assert_err(r.remove_reviewer().await, "a swap is already running");
    release.send(()).unwrap();
    p.await.unwrap().unwrap();
    assert!(r.get("reviewer").is_some());
    assert_eq!(
        c.tmux
            .sessions()
            .iter()
            .filter(|n| *n == "ac-reviewer")
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn the_generic_remove_clears_the_settle_timer_and_the_busy_mark_of_the_reviewer() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    r.set_swap_settle_ms(Some(40));
    r.swap_seat(Seat::Reviewer, "claude").await.unwrap();
    r.remove("reviewer", None).await.unwrap();
    assert_eq!(r.settle_timer_count(), 0);
    r.add_reviewer("codex").await.unwrap();
    assert_eq!(
        r.deliver("you", "reviewer", "x").await.unwrap(),
        Delivery::Sent
    );
}

#[tokio::test(start_paused = true)]
async fn swap_roles_the_second_seat_fails_to_start_advisor_swapped_reviewer_stopped_lock_released()
{
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    c.tmux.set_mode(NewMode::FailNth(2, "boom".into()));
    assert_err(r.swap_roles().await, "boom");
    assert_eq!(r.get("advisor").unwrap().agent.as_deref(), Some("codex"));
    let rev = r.get("reviewer").unwrap();
    assert_eq!(rev.status, Status::Stopped);
    assert_eq!(rev.task, "Swap failed: boom");
    c.tmux.set_mode(NewMode::Normal);
    r.swap_roles().await.unwrap();
    r.remove_reviewer().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_generic_remove_of_a_seat_during_its_swap_is_refused_a_worker_can_still_be_removed() {
    let c = Ctx::new();
    let (r, _) = mk_seats(&c, "claude", "codex").await;
    let w = r.spawn(spawn_in("Nova", "/r/b")).await.unwrap();
    let release = c.tmux.block_new();
    let r2 = r.clone();
    let p = tokio::spawn(async move { r2.swap_seat(Seat::Advisor, "codex").await });
    sleep_ms(10).await;
    assert_err(r.remove("advisor", None).await, "a swap is already running");
    assert_err(
        r.remove("reviewer", None).await,
        "a swap is already running",
    );
    r.remove(&w.id, None).await.unwrap();
    assert!(r.get(&w.id).is_none());
    release.send(()).unwrap();
    p.await.unwrap().unwrap();
    assert!(r.get("advisor").is_some());
    assert_eq!(
        c.tmux
            .sessions()
            .iter()
            .filter(|n| *n == "ac-advisor")
            .count(),
        1
    );
}

// ---------- seat ids are reserved (final review I1) ----------

#[tokio::test(start_paused = true)]
async fn seat_ids_a_worker_named_reviewer_or_advisor_gets_another_id_add_reviewer_still_works() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    let w1 = r.spawn(spawn_in("Reviewer", "/r/b")).await.unwrap();
    let w2 = r.spawn(spawn_in("Advisor", "/r/c")).await.unwrap();
    assert_eq!(w1.id, "reviewer-2");
    assert_eq!(w1.role, Role::Worker);
    assert_eq!(w2.id, "advisor-2");
    assert!(r.reviewer().is_none());
    let rev = r.add_reviewer("claude").await.unwrap();
    assert_eq!(rev.id, "reviewer");
    assert_eq!(r.reviewer().map(|w| w.id), Some("reviewer".to_string()));
    assert_eq!(
        r.workers()
            .iter()
            .filter(|w| w.role == Role::Reviewer)
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn seat_ids_link_and_adopt_do_not_take_a_seat_id() {
    let c = Ctx::new();
    let r = c.reg();
    let w = r.link(&ext(1, "s1", "Reviewer"));
    assert_eq!(w.id, "reviewer-2");
}

#[tokio::test(start_paused = true)]
async fn seat_ids_old_state_a_worker_with_id_reviewer_stays_a_worker_add_reviewer_refuses() {
    let c = Ctx::new();
    let mut adv = wk("advisor", "Advisor", "a", Status::Idle, 0.0, 0.0);
    adv.role = Role::Advisor;
    adv.cwd = "/r/a".into();
    let mut rv = wk("reviewer", "Reviewer", "b", Status::Idle, 0.0, 0.0);
    rv.cwd = "/r/b".into();
    c.store().save_state(&State {
        workers: vec![adv, rv],
        links: vec![],
        cut: vec![],
        activity: vec![],
        steps: None,
    });
    c.tmux.add_session("ac-reviewer");
    let r = c.reg();
    r.discover().await.unwrap();
    assert_eq!(r.get("reviewer").unwrap().role, Role::Worker);
    assert_err(
        r.add_reviewer("claude").await,
        "id reviewer is taken by a worker; rename or remove it",
    );
    assert_eq!(r.get("reviewer").unwrap().role, Role::Worker);
    assert!(r.reviewer().is_none());
    assert_err(r.remove_reviewer().await, "no reviewer");
}

#[tokio::test(start_paused = true)]
async fn seat_ids_discover_an_unknown_ac_reviewer_session_becomes_the_seat_by_its_id() {
    let c = Ctx::new();
    c.tmux.add_session("ac-reviewer");
    let r = c.reg();
    r.discover().await.unwrap();
    assert_eq!(r.reviewer().map(|w| w.id), Some("reviewer".to_string()));
}

// ---------- a cut lead-reviewer link (final review I2) ----------

async fn seats_claude(c: &Ctx) -> Registry {
    let r = c.reg();
    r.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    r.add_reviewer("claude").await.unwrap();
    r
}

fn cut_keys(r: &Registry) -> Vec<String> {
    r.state().cut
}

#[tokio::test(start_paused = true)]
async fn cut_link_remove_reviewer_drops_the_cut_key_a_new_reviewer_gets_its_wire() {
    let c = Ctx::new();
    let r = seats_claude(&c).await;
    r.cut("advisor", "reviewer");
    assert!(cut_keys(&r).contains(&link_key("advisor", "reviewer")));
    r.remove_reviewer().await.unwrap();
    assert!(!cut_keys(&r).contains(&link_key("advisor", "reviewer")));
    r.add_reviewer("claude").await.unwrap();
    assert!(r.linked("advisor", "reviewer"));
}

#[tokio::test(start_paused = true)]
async fn cut_link_removing_the_advisor_keeps_the_user_cuts_of_advisor_worker_links() {
    let c = Ctx::new();
    let r = seats_claude(&c).await;
    let w = r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.cut("advisor", &w.id);
    r.remove("advisor", None).await.unwrap();
    assert!(cut_keys(&r).contains(&link_key("advisor", &w.id)));
    ensure_advisor(&r, &c.cfg()).await.unwrap();
    assert!(!r.linked("advisor", &w.id));
}

#[tokio::test(start_paused = true)]
async fn cut_link_add_reviewer_links_even_when_a_stale_cut_key_exists() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    r.cut("advisor", "reviewer");
    r.add_reviewer("claude").await.unwrap();
    assert!(r.linked("advisor", "reviewer"));
    assert!(!cut_keys(&r).contains(&link_key("advisor", "reviewer")));
}

// ---------- seat restart and stop during a swap (final review M1) ----------

#[tokio::test(start_paused = true)]
async fn seat_restart_and_stop_of_a_seat_throw_while_a_swap_runs_a_worker_is_fine() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(seat_in("Advisor", "/r/a", Role::Advisor))
        .await
        .unwrap();
    r.add_reviewer("codex").await.unwrap();
    let w = r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    let release = c.tmux.block_new();
    let r2 = r.clone();
    let swap = tokio::spawn(async move { r2.swap_seat(Seat::Reviewer, "claude").await });
    sleep_ms(20).await;
    assert_err(
        r.restart("reviewer", true).await,
        "a swap is already running",
    );
    assert_err(r.stop("advisor").await, "a swap is already running");
    c.tmux.set_mode(NewMode::Normal);
    r.stop(&w.id).await.unwrap();
    release.send(()).unwrap();
    swap.await.unwrap().unwrap();
}

// ---------- remote hosts ----------

type Rec = Arc<Mutex<Vec<(Vec<String>, Option<String>)>>>;

struct Remote {
    rec: Rec,
    hosts: HostPool,
    list_out: Arc<Mutex<String>>,
    list_code: Arc<Mutex<i32>>,
    list_err: Arc<Mutex<String>>,
    shell_out: Arc<Mutex<String>>,
    spawn: Spawner,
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
    fn count(&self) -> usize {
        self.rec.lock().unwrap().len()
    }
    /// Connect the mac host and let the discovery task of the 'up' event end.
    async fn up(&self) {
        self.link("mac").connect().await;
        yield_all().await;
    }
    fn set_list(&self, out: &str, code: i32, err: &str) {
        *self.list_out.lock().unwrap() = out.into();
        *self.list_code.lock().unwrap() = code;
        *self.list_err.lock().unwrap() = err.into();
    }
    fn link(&self, id: &str) -> HostLink {
        self.hosts.link(id).unwrap()
    }
    /// Put an up link into the state `error` (the TS test calls `link.set('error')`).
    async fn force_error(&self, id: &str) {
        let l = self.link(id);
        let lost: Spawner = Arc::new(|cmd: Vec<String>, _s, _m| {
            let code = if cmd.iter().any(|c| c == "check") {
                255
            } else {
                0
            };
            let f: BoxFut<'static, ExecResult> = Box::pin(async move {
                ExecResult {
                    out: String::new(),
                    err: String::new(),
                    code,
                }
            });
            f
        });
        l.set_spawner(lost);
        l.watch_once().await;
        l.set_spawner(self.spawn.clone());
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
    c.events.attach(&r);
    (
        r,
        Remote {
            rec,
            hosts,
            list_out,
            list_code,
            list_err,
            shell_out,
            spawn,
        },
    )
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_spawn_with_host_mac_starts_the_session_through_the_mac_tmux_not_the_local_one()
 {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let mut i = spawn_in("Rem", "/Users/me/code/app");
    i.host = Some("mac".into());
    let w = r.spawn(i).await.unwrap();
    assert_eq!(w.host.as_deref(), Some("mac"));
    assert_eq!(c.tmux.of("newSession").len(), 0);
    let cmd = rm
        .cmds()
        .into_iter()
        .find(|s| s.contains("new-session"))
        .unwrap();
    assert!(!cmd.contains("PATH="));
    assert!(cmd.contains("'ac-rem'"));
    assert!(cmd.contains("'/Users/me/code/app'"));
    assert!(cmd.contains("AC_URL=http://127.0.0.1:17878"));
}

fn spawn_remote(name: &str, repo: &str) -> SpawnInput {
    let mut i = spawn_in(name, repo);
    i.host = Some("mac".into());
    i
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_spawn_with_host_mac_writes_settings_json_and_mcp_json_on_the_host_with_umask_077()
 {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/Users/me/code/app"))
        .await
        .unwrap();
    let writes: Vec<(String, Option<String>)> = rm
        .rec
        .lock()
        .unwrap()
        .iter()
        .map(|(c, s)| (c.last().cloned().unwrap_or_default(), s.clone()))
        .filter(|(c, _)| c.contains("umask 077"))
        .collect();
    assert_eq!(writes.len(), 2);
    assert!(
        writes[0]
            .0
            .contains("/Users/me/.config/ayojak/sessions/rem/settings.json")
    );
    assert!(
        writes[1]
            .0
            .contains("/Users/me/.config/ayojak/sessions/rem/mcp.json")
    );
    let mcp: Value = serde_json::from_str(writes[1].1.as_ref().unwrap()).unwrap();
    assert_eq!(
        mcp["mcpServers"]["ayojak"]["url"],
        "http://127.0.0.1:17878/mcp"
    );
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_remote_settings_json_hooks_point_at_the_tunnel_port() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/Users/me/code/app"))
        .await
        .unwrap();
    let rec = rm.rec.lock().unwrap().clone();
    let i = rec
        .iter()
        .position(|(c, _)| c.last().is_some_and(|l| l.contains("settings.json")))
        .unwrap();
    let s: Value = serde_json::from_str(rec[i].1.as_ref().unwrap()).unwrap();
    assert_eq!(
        s["hooks"]["PreToolUse"][0]["hooks"][0]["url"],
        "http://127.0.0.1:17878/hook/PreToolUse"
    );
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_remote_claude_args_use_the_remote_file_paths() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/Users/me/code/app"))
        .await
        .unwrap();
    let cmd = rm
        .cmds()
        .into_iter()
        .find(|s| s.contains("new-session"))
        .unwrap();
    assert!(cmd.contains("'--settings' '/Users/me/.config/ayojak/sessions/rem/settings.json'"));
    assert!(cmd.contains("'--mcp-config' '/Users/me/.config/ayojak/sessions/rem/mcp.json'"));
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_spawn_with_an_unknown_host_throws_unknown_host_and_starts_nothing() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    let mut i = spawn_in("Rem", "/r");
    i.host = Some("nope".into());
    assert_err(r.spawn(i).await, "unknown host");
    assert_eq!(r.workers().len(), 0);
    assert_eq!(rm.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_spawn_with_a_host_that_is_not_up_throws_off_is_not_connected() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, _rm) = mk_remote(&c);
    let mut i = spawn_in("Rem", "/r");
    i.host = Some("off".into());
    assert_err(r.spawn(i).await, "Off is not connected");
    assert_eq!(r.workers().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_a_non_claude_agent_on_a_remote_host_is_refused() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let mut i = with_agent(spawn_in("A", "/r"), "codex");
    i.host = Some("mac".into());
    assert_err(
        r.spawn(i).await,
        "codex workers cannot run on a remote host yet",
    );
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_remote_worktree_add_runs_git_c_repo_through_ssh_and_the_worker_starts_in_the_worktree()
 {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let mut i = spawn_remote("Wt", "/Users/me/code/app");
    i.worktree = Some(WorktreeInput {
        branch: "fix/x".into(),
        base: Some("origin/main".into()),
        existing: false,
    });
    let w = r.spawn(i).await.unwrap();
    let cmd = rm
        .cmds()
        .into_iter()
        .find(|s| s.contains("worktree"))
        .unwrap();
    assert_eq!(
        cmd,
        "'git' '-C' '/Users/me/code/app' 'worktree' 'add' '-b' 'fix/x' '--' '/Users/me/code/worktrees/app-fix-x' 'origin/main'"
    );
    assert_eq!(w.cwd, "/Users/me/code/worktrees/app-fix-x");
    assert_eq!(
        w.worktree.as_deref(),
        Some("/Users/me/code/worktrees/app-fix-x")
    );
    assert_eq!(c.exec_list().len(), 0); // nothing ran on this machine
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_remote_worktree_a_branch_x_or_base_y_is_refused_before_ssh_runs() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let before = rm.count();
    let mut i = spawn_remote("B", "/r");
    i.worktree = Some(WorktreeInput {
        branch: "-x".into(),
        ..Default::default()
    });
    assert_err(r.spawn(i).await, "bad branch name");
    let mut i = spawn_remote("C", "/r");
    i.worktree = Some(WorktreeInput {
        branch: "ok".into(),
        base: Some("-y".into()),
        existing: false,
    });
    assert_err(r.spawn(i).await, "bad branch name");
    assert_eq!(rm.count(), before);
    assert_eq!(r.workers().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_host_error_its_workers_show_host_offline_records_stay_no_kill() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    r.spawn(spawn_in("Loc", "/l")).await.unwrap();
    rm.force_error("mac").await;
    let rem = r.get("rem").unwrap();
    assert_eq!(
        (rem.status, rem.task.as_str()),
        (Status::Stopped, "Host offline")
    );
    assert_eq!(r.get("loc").unwrap().status, Status::Idle);
    assert_eq!(c.tmux.of("kill").len(), 0);
    assert!(!rm.cmds().iter().any(|s| s.contains("kill-session")));
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_host_up_again_discover_host_marks_live_sessions_idle() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.link("mac").connect().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    rm.force_error("mac").await;
    rm.set_list("ac-rem\nac-stranger\n", 0, "");
    rm.link("mac").connect().await;
    sleep_ms(20).await;
    assert_eq!(r.get("rem").unwrap().status, Status::Idle);
    assert!(r.get("stranger").is_none());
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_discover_does_not_stop_a_remote_worker_for_a_missing_local_session() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    rm.set_list("", 0, "");
    r.discover().await.unwrap();
    assert_eq!(r.get("rem").unwrap().status, Status::Stopped); // the host is up and lists no session
    rm.set_list("ac-rem\n", 0, "");
    r.discover().await.unwrap();
    assert_eq!(r.get("rem").unwrap().status, Status::Idle);
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_a_failed_ssh_list_keeps_a_live_worker_as_it_is_ssh_code_255_marks_the_host_offline()
 {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.link("mac").connect().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    rm.set_list("", 2, "tmux: bad socket");
    assert_err(r.discover_host("mac").await, "could not list");
    assert_eq!(r.get("rem").unwrap().status, Status::Idle);
    rm.set_list("", 255, "ssh: connection reset");
    assert_err(r.discover_host("mac").await, "could not list");
    assert_eq!(rm.link("mac").state(), LinkState::Error);
    let rem = r.get("rem").unwrap();
    assert_eq!(
        (rem.status, rem.task.as_str()),
        (Status::Stopped, "Host offline")
    );
    rm.link("mac").connect().await;
    rm.set_list("", 1, "no server running on /tmp/tmux-1/agent-console");
    r.discover_host("mac").await.unwrap();
    let rem = r.get("rem").unwrap();
    assert_eq!(
        (rem.status, rem.task.as_str()),
        (Status::Stopped, "Session not running")
    );
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_discover_marks_workers_of_a_host_that_is_not_up_as_host_offline_and_of_an_unknown_host_as_host_removed()
 {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    r.spawn(spawn_remote("Ghost", "/g")).await.unwrap();
    r.edit_worker("ghost", |w| w.host = Some("gone".into()));
    rm.link("mac").disconnect().await;
    r.edit_worker("rem", |w| w.status = Status::Idle);
    r.discover().await.unwrap();
    let rem = r.get("rem").unwrap();
    assert_eq!(
        (rem.status, rem.task.as_str()),
        (Status::Stopped, "Host offline")
    );
    let g = r.get("ghost").unwrap();
    assert_eq!(
        (g.status, g.task.as_str()),
        (Status::Stopped, "Host removed")
    );
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_a_stopped_worker_keeps_its_task_text_when_the_host_goes_offline() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    r.set_status("rem", Status::Stopped, Some("Stopped"));
    rm.force_error("mac").await;
    assert_eq!(r.get("rem").unwrap().task, "Stopped");
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_a_worker_of_an_unknown_host_can_be_removed_and_stopped() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    r.edit_worker("rem", |w| w.host = Some("gone".into()));
    r.stop("rem").await.unwrap();
    r.remove("rem", None).await.unwrap();
    assert!(r.get("rem").is_none());
    let warn: Vec<String> = acts(&r)
        .into_iter()
        .filter(|a| a.contains("may still run"))
        .collect();
    assert_eq!(warn.len(), 2);
    assert!(warn[0].contains("gone"));
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_stop_and_remove_on_a_known_host_that_is_not_up_are_refused_the_worker_and_its_session_stay()
 {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    rm.force_error("mac").await;
    let n = rm.count();
    assert_err(
        r.stop("rem").await,
        "Mac is not connected. Connect the host first.",
    );
    assert_err(
        r.remove("rem", None).await,
        "Mac is not connected. Connect the host first.",
    );
    assert!(r.get("rem").is_some());
    assert_eq!(rm.count(), n);
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_a_host_removed_from_the_pool_does_not_throw_and_marks_its_workers_host_removed()
 {
    // Ruling: the TS test listens for `uncaughtException`. Rust has no such event. A panic in a
    // spawned task would show in the output, and the final check of the task text covers the flow.
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    rm.hosts.set(vec![off_host()]).await;
    sleep_ms(10).await;
    let rem = r.get("rem").unwrap();
    assert_eq!(
        (rem.status, rem.task.as_str()),
        (Status::Stopped, "Host removed")
    );
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_a_colour_change_of_an_up_host_leaves_its_workers_as_they_are() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.spawn(spawn_remote("Rem", "/r")).await.unwrap();
    let n = rm.count();
    let m = Host {
        color: Some("#00ff00".into()),
        ..mac()
    };
    rm.hosts.set(vec![m, off_host()]).await;
    sleep_ms(10).await;
    assert_eq!(r.get("rem").unwrap().status, Status::Idle);
    assert_eq!(rm.count(), n);
}

#[tokio::test(start_paused = true)]
async fn remote_hosts_a_local_spawn_still_has_the_same_new_session_args_and_writes_no_remote_file()
{
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    r.spawn(spawn_in("Loc", "/l")).await.unwrap();
    let call = &c.tmux.of("newSession")[0];
    assert_eq!(arg_str(call, 0), "ac-loc");
    assert_eq!(arg_str(call, 1), "/l");
    assert_eq!(call.args[2]["AC_URL"], "http://x");
    let cmd = arg_cmd(call);
    assert_eq!(cmd[1], "--settings");
    assert!(
        cmd[2]
            .replace('\\', "/")
            .contains("/sessions/loc/settings.json")
    );
    assert_eq!(rm.count(), 0);
}

// ---------- shell box ----------

#[tokio::test(start_paused = true)]
async fn shell_box_open_shell_starts_the_login_shell_through_the_host_tmux_with_no_settings() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let w = r.open_shell("mac").await.unwrap();
    assert_eq!(w.id, "shell-mac");
    assert_eq!(w.kind, Some(Kind::Shell));
    assert_eq!(w.role, Role::Worker);
    assert_eq!(w.host.as_deref(), Some("mac"));
    assert_eq!(w.cwd, "/Users/me");
    assert_eq!(w.name, "Shell · Mac");
    assert_eq!(w.status, Status::Idle);
    assert_eq!(w.task, "Shell");
    assert_eq!(c.tmux.of("newSession").len(), 0);
    let cmd = rm
        .cmds()
        .into_iter()
        .find(|s| s.contains("new-session"))
        .unwrap();
    assert!(cmd.contains("'ac-shell-mac'"));
    assert!(cmd.contains("'/bin/zsh' '-l'"));
    assert!(!cmd.contains("--settings"));
    assert!(!cmd.contains("AC_TOKEN"));
    assert!(!cmd.contains("AC_URL"));
    assert!(!rm.cmds().iter().any(|s| s.contains("umask 077")));
    assert_eq!(r.open_shell("mac").await.unwrap().id, "shell-mac-2");
}

#[tokio::test(start_paused = true)]
async fn shell_box_open_shell_falls_back_to_bin_sh_when_shell_is_not_an_absolute_path() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    *rm.shell_out.lock().unwrap() = "zsh; rm -rf /".into();
    r.open_shell("mac").await.unwrap();
    let cmd = rm
        .cmds()
        .into_iter()
        .find(|s| s.contains("new-session"))
        .unwrap();
    assert!(cmd.contains("'/bin/sh' '-l'"));
}

#[tokio::test(start_paused = true)]
async fn shell_box_open_shell_refuses_an_unknown_host_and_a_host_that_is_not_up() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, _rm) = mk_remote(&c);
    assert_err(r.open_shell("nope").await, "unknown host");
    assert_err(r.open_shell("off").await, "Off is not connected");
    assert_eq!(r.workers().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn shell_box_open_shell_does_not_link_the_shell_to_the_advisor() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    let mut cfg = c.cfg();
    cfg.advisor_cwd = "/r".into();
    ensure_advisor(&r, &cfg).await.unwrap();
    r.open_shell("mac").await.unwrap();
    ensure_advisor(&r, &cfg).await.unwrap(); // links every worker except a shell
    assert!(
        !r.links()
            .iter()
            .any(|l| l.a == "shell-mac" || l.b == "shell-mac")
    );
}

#[tokio::test(start_paused = true)]
async fn shell_box_the_digest_skips_shells_and_hooks_for_a_shell_are_ignored() {
    // Ruling: `handleHook` (the hook server) is not ported yet. Only the digest part runs here,
    // and the shell card keeps its status and task.
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.open_shell("mac").await.unwrap();
    assert_eq!(digest_lines(&r, 0.0).len(), 0);
    let w = r.get("shell-mac").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Idle, "Shell"));
}

#[tokio::test(start_paused = true)]
async fn shell_box_remove_kills_the_tmux_session_of_the_shell_box_on_the_host() {
    let _g = REMOTE_LOCK.lock().await;
    let c = Ctx::new();
    let (r, rm) = mk_remote(&c);
    rm.up().await;
    r.open_shell("mac").await.unwrap();
    r.remove("shell-mac", None).await.unwrap();
    assert!(
        rm.cmds()
            .iter()
            .any(|s| s.contains("kill-session") && s.contains("ac-shell-mac"))
    );
    assert!(r.get("shell-mac").is_none());
}

// ---------- Registry start check (missing agent or a session that dies at once) ----------

const NOT_FOUND: &str = "claude not found on PATH. Install it, or start the console from a login shell. See ayojak doctor.";

fn mk_checked(c: &Ctx, found: &Arc<AtomicBool>) -> Registry {
    let mut o = RegistryOpts::new(vec!["/bin/ac".into()], "http://x", "t");
    o.inherited_otel_attrs = Some(String::new());
    let now = c.now.clone();
    o.now = Some(Arc::new(move || *now.lock().unwrap()));
    o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
    o.advisor_prompt = Some("P".into());
    o.start_check_ms = Some(0);
    let f = found.clone();
    o.which = Some(Arc::new(move |b| {
        f.load(Ordering::SeqCst).then(|| format!("/usr/bin/{b}"))
    }));
    o.read_dir = Some(Arc::new(|_| Ok(())));
    // The TS test leaves `transcriptExists` unset. Here it is set, so a test never reads ~/.claude.
    o.transcript_exists = Some(Arc::new(|_| true));
    o.store = Some(c.store());
    c.build(c.tmux.clone(), c.cfg(), o)
}

#[tokio::test(start_paused = true)]
async fn start_check_spawn_with_a_missing_binary_no_session_the_card_is_stopped_with_the_error_as_task()
 {
    let c = Ctx::new();
    let found = Arc::new(AtomicBool::new(false));
    let r = mk_checked(&c, &found);
    assert_err(r.spawn(spawn_in("Nova", "/r/n")).await, NOT_FOUND);
    assert_eq!(c.tmux.of("newSession").len(), 0);
    let w = r.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Stopped, NOT_FOUND));
    assert_eq!(acts(&r).iter().filter(|a| a.contains(NOT_FOUND)).count(), 1);
}

#[tokio::test(start_paused = true)]
async fn start_check_restart_with_a_missing_binary_stopped_with_the_error_as_task_never_a_green_restarted()
 {
    let c = Ctx::new();
    let found = Arc::new(AtomicBool::new(true));
    let r = mk_checked(&c, &found);
    r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    found.store(false, Ordering::SeqCst);
    let before = c.tmux.of("newSession").len();
    assert_err(r.restart("nova", true).await, NOT_FOUND);
    assert_eq!(c.tmux.of("newSession").len(), before);
    let w = r.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Stopped, NOT_FOUND));
    let a = acts(&r);
    assert!(!a.iter().any(|x| x.starts_with("Restarted")));
    assert_eq!(a.iter().filter(|x| x.contains(NOT_FOUND)).count(), 1);
}

#[tokio::test(start_paused = true)]
async fn start_check_a_session_that_is_gone_right_after_the_start_stopped_with_the_error_as_task() {
    let c = Ctx::new();
    c.tmux.set_mode(NewMode::Die);
    let found = Arc::new(AtomicBool::new(true));
    let r = mk_checked(&c, &found);
    assert_err(
        r.spawn(spawn_in("Nova", "/r/n")).await,
        "Nova exited right after start. Run the agent in a terminal to see why: claude",
    );
    let w = r.get("nova").unwrap();
    assert_eq!(w.status, Status::Stopped);
    assert!(w.task.starts_with("Nova exited right after start."));
}

#[tokio::test(start_paused = true)]
async fn start_check_restart_of_a_session_that_dies_at_once_stopped_and_the_error_goes_to_the_caller_409()
 {
    let c = Ctx::new();
    c.tmux.set_mode(NewMode::Die);
    let found = Arc::new(AtomicBool::new(true));
    let r = mk_checked(&c, &found);
    let _ = r.spawn(spawn_in("Nova", "/r/n")).await;
    assert_err(r.restart("nova", true).await, "exited right after start");
    let w = r.get("nova").unwrap();
    assert_eq!(w.status, Status::Stopped);
    assert!(w.task.contains("exited right after start"));
}

#[tokio::test(start_paused = true)]
async fn start_check_ensure_advisor_with_a_missing_claude_the_advisor_card_is_stopped_with_the_error_as_task()
 {
    let c = Ctx::new();
    let found = Arc::new(AtomicBool::new(false));
    let r = mk_checked(&c, &found);
    let _ = ensure_advisor(&r, &c.cfg()).await;
    let a = r.get("advisor").unwrap();
    assert_eq!((a.status, a.task.as_str()), (Status::Stopped, NOT_FOUND));
    // The next start (restart path) gives the same visible result.
    let _ = ensure_advisor(&r, &c.cfg()).await;
    let a = r.get("advisor").unwrap();
    assert_eq!((a.status, a.task.as_str()), (Status::Stopped, NOT_FOUND));
    assert!(!acts(&r).iter().any(|x| x.starts_with("Restarted")));
}

#[tokio::test(start_paused = true)]
async fn start_check_a_normal_start_still_ends_idle() {
    let c = Ctx::new();
    let found = Arc::new(AtomicBool::new(true));
    let r = mk_checked(&c, &found);
    let w = r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    assert_eq!(w.status, Status::Idle);
    r.restart("nova", true).await.unwrap();
    let w = r.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Idle, "Restarted"));
}

// ---------- D7: Resume Last Session and Start Fresh on a stopped card ----------

#[tokio::test(start_paused = true)]
async fn restart_resume_last_session_of_a_stopped_worker_resumes_its_session_id() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    r.update("nova", |w| w.session_id = Some("sess-9".into()));
    r.stop("nova").await.unwrap();
    assert_eq!(r.get("nova").unwrap().status, Status::Stopped);
    let starts = c.tmux.of("newSession").len();
    r.restart("nova", true).await.unwrap();
    assert_eq!(c.tmux.of("newSession").len(), starts + 1);
    let cmd = last_cmd(&c);
    assert_eq!(cmd[index_of(&cmd, "--resume") + 1], "sess-9");
    let w = r.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Idle, "Restarted"));
    assert_eq!(w.session_id.as_deref(), Some("sess-9"));
    assert!(acts(&r).contains(&"Restarted Nova.".to_string()));
}

#[tokio::test(start_paused = true)]
async fn restart_start_fresh_of_a_stopped_worker_starts_with_no_resume() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    r.update("nova", |w| w.session_id = Some("sess-9".into()));
    r.stop("nova").await.unwrap();
    let kills = c.tmux.of("kill").len();
    r.restart("nova", false).await.unwrap();
    assert_eq!(c.tmux.of("kill").len(), kills + 1);
    let cmd = last_cmd(&c);
    assert!(!cmd.contains(&"--resume".to_string()), "{cmd:?}");
    assert!(!cmd.contains(&"sess-9".to_string()), "{cmd:?}");
    let w = r.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Idle, "Restarted"));
}

// ---------- Registry start check: the working folder ----------

fn errno(code: i32) -> ReadDirFn {
    Arc::new(move |_| Err(io::Error::from_raw_os_error(code)))
}

fn mk_dir(c: &Ctx, read_dir: ReadDirFn, platform: Platform) -> Registry {
    let mut o = c.opts();
    o.read_dir = Some(read_dir);
    o.platform = Some(platform);
    c.build(c.tmux.clone(), c.cfg(), o)
}

// The error numbers of Linux and macOS: EPERM 1, ENOENT 2, EACCES 13.
const EPERM: i32 = 1;
const ENOENT: i32 = 2;
const EACCES: i32 = 13;

#[tokio::test(start_paused = true)]
async fn start_folder_macos_eperm_privacy_block_on_desktop_stopped_with_the_system_settings_hint_no_session()
 {
    let c = Ctx::new();
    let r = mk_dir(&c, errno(EPERM), Platform::Darwin);
    let msg = "macOS blocks access to /Users/me/Desktop/app. Give Ayojak access in System Settings → Privacy & Security → Files and Folders (or Full Disk Access), then restart the session.";
    assert_err(
        r.spawn(spawn_in("Nova", "/Users/me/Desktop/app")).await,
        msg,
    );
    assert_eq!(c.tmux.of("newSession").len(), 0);
    let w = r.get("nova").unwrap();
    assert_eq!((w.status, w.task.as_str()), (Status::Stopped, msg));
}

#[tokio::test(start_paused = true)]
async fn start_folder_eacces_on_linux_no_permission() {
    let c = Ctx::new();
    let r = mk_dir(&c, errno(EACCES), Platform::Linux);
    assert_err(
        r.spawn(spawn_in("Nova", "/r/n")).await,
        "No permission to read /r/n.",
    );
    let w = r.get("nova").unwrap();
    assert_eq!(
        (w.status, w.task.as_str()),
        (Status::Stopped, "No permission to read /r/n.")
    );
}

#[tokio::test(start_paused = true)]
async fn start_folder_enoent_the_folder_does_not_exist() {
    let c = Ctx::new();
    let r = mk_dir(&c, errno(ENOENT), Platform::Darwin);
    let _ = r.spawn(spawn_in("Nova", "/r/n")).await;
    let w = r.get("nova").unwrap();
    assert_eq!(
        (w.status, w.task.as_str()),
        (Status::Stopped, "/r/n does not exist.")
    );
}

#[tokio::test(start_paused = true)]
async fn start_folder_restart_in_a_blocked_folder_stopped_with_the_hint_the_error_goes_to_the_caller()
 {
    let c = Ctx::new();
    let block = Arc::new(AtomicBool::new(false));
    let b = block.clone();
    let read: ReadDirFn = Arc::new(move |_| {
        if b.load(Ordering::SeqCst) {
            Err(io::Error::from_raw_os_error(EPERM))
        } else {
            Ok(())
        }
    });
    let r = mk_dir(&c, read, Platform::Darwin);
    r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    block.store(true, Ordering::SeqCst);
    assert_err(
        r.restart("nova", true).await,
        "macOS blocks access to /r/n.",
    );
    assert_eq!(r.get("nova").unwrap().status, Status::Stopped);
}

// ---------- Registry spawn registers the worker before the start wait (C1) ----------

/// A registry whose start wait calls `f` with the registry. The registry is set after it is built.
fn mk_wait(
    c: &Ctx,
    f: impl Fn(Registry) -> BoxFut<'static, ()> + Send + Sync + 'static,
) -> Registry {
    let slot: Arc<Mutex<Option<Registry>>> = Default::default();
    let s2 = slot.clone();
    let mut o = c.opts();
    o.start_check_ms = Some(5);
    o.now = None;
    o.sleep = Some(Arc::new(move |_| {
        let r = s2.lock().unwrap().clone().expect("registry is set");
        f(r)
    }));
    let r = c.build(c.tmux.clone(), c.cfg(), o);
    *slot.lock().unwrap() = Some(r.clone());
    r
}

#[tokio::test(start_paused = true)]
async fn c1_during_the_start_wait_the_worker_is_known_mcp_and_hooks_find_it() {
    let c = Ctx::new();
    let seen: Arc<Mutex<Option<Worker>>> = Default::default();
    let s2 = seen.clone();
    let r = mk_wait(&c, move |r| {
        *s2.lock().unwrap() = r.get("nova");
        Box::pin(async {})
    });
    r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    assert_eq!(
        seen.lock().unwrap().as_ref().map(|w| w.id.clone()),
        Some("nova".to_string())
    );
}

#[tokio::test(start_paused = true)]
async fn c1_a_start_error_during_the_wait_leaves_a_stopped_card() {
    let c = Ctx::new();
    let t = c.tmux.clone();
    let r = mk_wait(&c, move |_| {
        t.inner.sessions.lock().unwrap().clear();
        Box::pin(async {})
    });
    assert_err(
        r.spawn(spawn_in("Nova", "/r/n")).await,
        "exited right after start",
    );
    assert_eq!(r.get("nova").unwrap().status, Status::Stopped);
    assert_eq!(r.workers().iter().filter(|w| w.id == "nova").count(), 1);
}

#[tokio::test(start_paused = true)]
async fn c1_a_worker_removed_during_the_start_wait_does_not_come_back_as_a_stopped_card() {
    let c = Ctx::new();
    let r = mk_wait(&c, |r| {
        Box::pin(async move {
            let _ = r.remove("nova", None).await;
        })
    });
    assert!(r.spawn(spawn_in("Nova", "/r/n")).await.is_err());
    assert!(r.get("nova").is_none());
    let seen = c.evs();
    let removed_at = ev_removed_at(&seen, "nova").expect("a removed event");
    assert!(
        !seen[removed_at..]
            .iter()
            .any(|e| matches!(e, StateEvent::Worker { worker } if worker.id == "nova"))
    );
}

#[tokio::test(start_paused = true)]
async fn c1_another_error_tmux_fails_removes_the_worker_again() {
    let c = Ctx::new();
    c.tmux.set_mode(NewMode::Fail("tmux failed".into()));
    let r = c.reg();
    assert_err(r.spawn(spawn_in("Nova", "/r/n")).await, "tmux failed");
    assert!(r.get("nova").is_none());
    assert!(ev_removed_at(&c.evs(), "nova").is_some());
}

// ---------- Registry local sessions get the server PATH (M5) ----------

#[tokio::test(start_paused = true)]
async fn m5_a_local_new_session_env_has_path_a_tmux_server_from_an_older_start_keeps_its_old_global_path()
 {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    let call = &c.tmux.of("newSession")[0];
    assert_eq!(
        call.args[2]["PATH"].as_str().unwrap(),
        std::env::var("PATH").unwrap()
    );
}

#[tokio::test(start_paused = true)]
async fn concurrent_spawns_reserve_distinct_ids_before_starting() {
    let context = Ctx::new();
    let registry = context.reg();
    let ready = Arc::new(tokio::sync::Barrier::new(2));
    let mut input = spawn_in("Same Name", "/r/s");
    input.before_start = Some(Arc::new(move |_| {
        let ready = ready.clone();
        Box::pin(async move {
            ready.wait().await;
            Ok(())
        })
    }));
    let (first, second) = tokio::join!(registry.spawn(input.clone()), registry.spawn(input));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_ne!(first.id, second.id);
    assert_eq!(registry.workers().len(), 2);
}

#[tokio::test]
async fn a_need_can_be_denied_before_the_wait_future_is_polled() {
    let fixture = Ctx::new();
    let reg = fixture.reg();
    let mut events = reg.subscribe();
    let pending = reg.request_need(
        NewNeed {
            id: "worker".into(),
            kind: NeedKind::Guard,
            text: "fixture".into(),
        },
        1_000,
    );
    let StateEvent::Needs { needs } = events.try_recv().unwrap() else {
        panic!("expected the new need");
    };
    assert!(reg.resolve_need(&needs[0].nid, NeedDecision::Deny, None));
    assert_eq!(pending.await.decision, NeedDecision::Deny);
}

#[tokio::test(start_paused = true)]
async fn snapshot_and_subscription_have_the_same_boundary() {
    let context = Ctx::new();
    let registry = context.reg();
    registry.activity("before subscription");
    let (snapshot, mut stream) = registry.snapshot_and_subscribe();
    let StateEvent::Snapshot { state, .. } = snapshot else {
        panic!("expected a snapshot");
    };
    assert_eq!(state.activity.last().unwrap().text, "before subscription");
    assert!(matches!(
        stream.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    registry.activity("after subscription");
    let StateEvent::Activity { item } = stream.try_recv().unwrap() else {
        panic!("expected the next activity");
    };
    assert_eq!(item.text, "after subscription");
}

/// G3, review #10: a pulse after the subscription boundary reaches the stream, in order with the
/// other events. A subscriber that falls behind gets `Lagged`, so the socket can resync.
#[tokio::test(start_paused = true)]
async fn a_pulse_keeps_its_order_after_the_snapshot_boundary_and_lag_is_reported() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/s")).await.unwrap();
    r.spawn(spawn_in("Atlas", "/r/b")).await.unwrap();
    r.pulse("atlas", "nova");
    let (_snapshot, mut stream) = r.snapshot_and_subscribe();
    r.activity("one");
    r.deliver("atlas", "nova", "hello").await.unwrap();
    r.activity("two");
    let mut got = vec![];
    while let Ok(e) = stream.try_recv() {
        match e {
            StateEvent::Activity { item } => got.push(item.text),
            StateEvent::Pulse { from, to } => got.push(format!("pulse {from}>{to}")),
            _ => {}
        }
    }
    assert_eq!(got, vec!["one", "pulse atlas>nova", "two"]);

    let mut slow = r.subscribe();
    for _ in 0..5000 {
        r.pulse("atlas", "nova");
    }
    assert!(matches!(
        slow.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
    ));
}

/// B4: a change writes `state.json` 200 ms later (debounce). `flush` writes at once, as on exit.
#[tokio::test(start_paused = true)]
async fn state_writes_are_debounced_200_ms_and_flush_writes_at_once() {
    let c = Ctx::new();
    let r = c.reg();
    r.spawn(spawn_in("Nova", "/r/n")).await.unwrap();
    r.flush();
    let path = c.dir.path().join("state.json");
    let x_on_disk = || -> f64 {
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v["workers"][0]["x"].as_f64().unwrap()
    };
    let start = x_on_disk();
    r.move_to("nova", 1234.0, 5.0);
    sleep_ms(150).await;
    assert_eq!(x_on_disk(), start, "written before the debounce ended");
    r.move_to("nova", 2345.0, 5.0);
    sleep_ms(150).await;
    assert_eq!(x_on_disk(), start, "a new change restarts the debounce");
    sleep_ms(60).await;
    assert_eq!(x_on_disk(), 2345.0);
    r.move_to("nova", 3456.0, 5.0);
    r.flush();
    assert_eq!(x_on_disk(), 3456.0);
}
