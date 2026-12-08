//! Port of `src/workers.ts`: the registry of the console. It holds the workers, the links,
//! the needs and the message queues. It starts and stops the tmux sessions.
//!
//! Design:
//! - `Registry` is a handle (an `Arc` inside). A clone is another handle to the same registry.
//! - The state sits in one `std::sync::Mutex`. No method holds the lock across an `.await`.
//! - Each change sends a `StateEvent` on a broadcast channel (`subscribe`), in the same order as the TS.
//! - A TS timer is a Tokio task. Tests use a paused Tokio clock or an injected `now`.
//! - A TS `throw` is an `anyhow::Error`. A `StartError` keeps its type, so a caller can use `downcast_ref`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use regex::Regex;
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;

use crate::agents::types::{AgentAdapter, LaunchInput};
use crate::agents::{adapter_by_id, agent_ids, validate_agent};
use crate::digest::DigestRegistry;
use crate::external::{
    ExternalSession, ListOpts, ancestor_pids, env_of, pid_alive, read_session_file, sessions_dir,
};
use crate::hostpool::{HostPool, PoolEvent, PoolOpts, SleepFn, TmuxPool};
use crate::hosts::is_local;
use crate::paths::{Platform, folder_problem, session_dir};
use crate::remotefs::{add_remote_worktree, write_remote_file};
use crate::slug::{slugify, unique_id};
use crate::ssh::{BoxFut, HostLink};
use crate::steps::{StepTrack, empty_track};
use crate::store::Store;
use crate::tmux::{CaptureOpts, TmuxApi, has_trust_prompt};
use crate::types::{
    Activity, By, Config, Kind, Link, LinkState, Need, NeedKind, Role, State, StateEvent, Status,
    Template, Worker,
};
use crate::version::VERSION;

/// The key of a link: the two ids, sorted, joined with `~`.
pub fn link_key(a: &str, b: &str) -> String {
    let mut v = [a, b];
    v.sort();
    v.join("~")
}

/// The name of the tmux session of a worker.
pub fn session_name(id: &str) -> String {
    format!("ac-{id}")
}

/// How long the user must not type before a message goes to the terminal.
const TYPING_QUIET_MS: f64 = 10_000.0;
const SWAP_SETTLE_MS: u64 = 5000;

/// The ids that only a seat can take. A worker never gets one.
const SEAT_IDS: [&str; 2] = ["advisor", "reviewer"];

pub type NowFn = Arc<dyn Fn() -> f64 + Send + Sync>;
/// Runs a command in a folder. An error means that the command failed.
pub type ExecFn = Arc<dyn Fn(Vec<String>, String) -> BoxFut<'static, Result<()>> + Send + Sync>;
pub type AliveFn = Arc<dyn Fn(u32) -> bool + Send + Sync>;
pub type KillFn = Arc<dyn Fn(u32) + Send + Sync>;
pub type ProcStartFn = Arc<dyn Fn(u32) -> Option<String> + Send + Sync>;
pub type CmdlineFn = Arc<dyn Fn(u32) -> String + Send + Sync>;
/// Finds an agent binary on PATH.
pub type WhichFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
/// Reads a working folder. An error is the reason why the folder cannot be used.
pub type ReadDirFn = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;
/// Finds an adapter by its id. Tests use it to add a stub adapter or to change a capability.
pub type AdapterLookup = Arc<dyn Fn(&str) -> Option<&'static dyn AgentAdapter> + Send + Sync>;
/// Runs before the agent starts, after the worktree exists. An error stops the start; the worktree stays.
pub type BeforeStartFn = Arc<dyn Fn(String) -> BoxFut<'static, Result<()>> + Send + Sync>;

/// The options of the registry. Use `RegistryOpts::new` and then set the optional fields.
#[derive(Clone)]
pub struct RegistryOpts {
    pub bin: Vec<String>,
    pub url: String,
    pub token: String,
    pub inherited_otel_attrs: Option<String>,
    pub advisor_prompt: Option<String>,
    pub reviewer_prompt: Option<String>,
    /// The remote hosts. Without it only the local machine works.
    pub hosts: Option<HostPool>,
    pub now: Option<NowFn>,
    /// How long a seat stays busy after a swap, while the new TUI loads. Default 5000.
    pub swap_settle_ms: Option<u64>,
    pub exec: Option<ExecFn>,
    /// For linked sessions (spec section 12). The defaults use /proc and ~/.claude/sessions.
    pub alive: Option<AliveFn>,
    pub kill: Option<KillFn>,
    pub sessions_dir: Option<PathBuf>,
    pub ancestors: Option<Vec<u32>>,
    pub proc_start_of: Option<ProcStartFn>,
    pub cmdline_of: Option<CmdlineFn>,
    /// Finds an agent binary on PATH. Default: a search in the PATH of the process.
    pub which: Option<WhichFn>,
    /// How long a local start waits before it checks that the session still runs. Default 1500 ms.
    pub start_check_ms: Option<u64>,
    /// How often the console looks again at a folder trust dialog. Default 2000 ms.
    pub trust_poll_ms: Option<u64>,
    /// True when a session has a local transcript, for resume. Default: a search in the Claude projects folder.
    pub transcript_exists: Option<crate::agents::types::HasTranscript>,
    /// Reads a working folder before a local start. Default: `std::fs::read_dir`.
    pub read_dir: Option<ReadDirFn>,
    /// The OS for the folder message. Default: the OS of this build.
    pub platform: Option<Platform>,
    /// The wait of the start check. Default: `tokio::time::sleep`.
    pub sleep: Option<SleepFn>,
    /// The folder of `config.json`, `state.json` and the token. Default: `Store::from_env()`.
    pub store: Option<Store>,
    /// The table of the adapters. Default: `agents::adapter_by_id`.
    pub adapters: Option<AdapterLookup>,
}

impl RegistryOpts {
    pub fn new(bin: Vec<String>, url: impl Into<String>, token: impl Into<String>) -> Self {
        RegistryOpts {
            bin,
            url: url.into(),
            token: token.into(),
            inherited_otel_attrs: None,
            advisor_prompt: None,
            reviewer_prompt: None,
            hosts: None,
            now: None,
            swap_settle_ms: None,
            exec: None,
            alive: None,
            kill: None,
            sessions_dir: None,
            ancestors: None,
            proc_start_of: None,
            cmdline_of: None,
            which: None,
            start_check_ms: None,
            trust_poll_ms: None,
            transcript_exists: None,
            read_dir: None,
            platform: None,
            sleep: None,
            store: None,
            adapters: None,
        }
    }

    /// The options of `START_OK` in `fakes.rs`: no wait after a start, every agent binary is found,
    /// every transcript exists, and every folder is readable.
    pub fn start_ok(mut self) -> Self {
        let ok = &crate::fakes::START_OK;
        self.start_check_ms = Some(ok.start_check_ms);
        let which = ok.which;
        self.which = Some(Arc::new(which));
        let te = ok.transcript_exists;
        self.transcript_exists = Some(Arc::new(te));
        let rd = ok.read_dir;
        self.read_dir = Some(Arc::new(move |p| {
            let _ = rd(p);
            Ok(())
        }));
        self
    }
}

/// A local session did not start: the agent binary is missing, or the session ended at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartError(pub String);

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StartError {}

/// True when the error is a `StartError`.
pub fn is_start_error(e: &anyhow::Error) -> bool {
    e.downcast_ref::<StartError>().is_some()
}

/// The worktree of a new worker.
#[derive(Clone, Debug, Default)]
pub struct WorktreeInput {
    pub branch: String,
    pub base: Option<String>,
    pub existing: bool,
}

/// The input of `spawn`. Use `SpawnInput::new` and then set the optional fields.
#[derive(Clone, Default)]
pub struct SpawnInput {
    pub name: String,
    pub repo: String,
    pub role: Option<Role>,
    pub worktree: Option<WorktreeInput>,
    pub template: Option<String>,
    /// A first prompt for the agent. A template with the same name wins.
    pub prompt: Option<String>,
    pub resume: Option<bool>,
    pub before_start: Option<BeforeStartFn>,
    /// The id of a remote host. A missing value or 'local' is this machine.
    pub host: Option<String>,
    /// The agent id. A missing value uses `default_worker_agent` for a worker, else claude.
    pub agent: Option<String>,
    pub options: Option<BTreeMap<String, String>>,
}

impl SpawnInput {
    pub fn new(name: impl Into<String>, repo: impl Into<String>) -> Self {
        SpawnInput {
            name: name.into(),
            repo: repo.into(),
            ..Default::default()
        }
    }
}

/// The two seats that an agent can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    Advisor,
    Reviewer,
}

impl Seat {
    pub fn as_str(self) -> &'static str {
        match self {
            Seat::Advisor => "advisor",
            Seat::Reviewer => "reviewer",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Seat::Advisor => "Advisor",
            Seat::Reviewer => "Reviewer",
        }
    }
}

/// The answer of `deliver`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    Queued,
}

impl Delivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Delivery::Sent => "sent",
            Delivery::Queued => "queued",
        }
    }
}

/// The decision on a need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedDecision {
    Allow,
    Deny,
    Answer,
    Timeout,
}

impl NeedDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            NeedDecision::Allow => "allow",
            NeedDecision::Deny => "deny",
            NeedDecision::Answer => "answer",
            NeedDecision::Timeout => "timeout",
        }
    }
}

/// What `wait_need` gives back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedResult {
    pub decision: NeedDecision,
    pub text: Option<String>,
}

/// The result of `stop_all`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct StopAll {
    pub stopped: Vec<String>,
    pub failed: Vec<StopFailure>,
}

/// A session that `stop_all` could not stop.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct StopFailure {
    pub id: String,
    pub error: String,
}

/// A need to add. The registry sets `nid` and `created_at`.
#[derive(Clone, Debug)]
pub struct NewNeed {
    pub id: String,
    pub kind: NeedKind,
    pub text: String,
}

/// An outside session, and if a card for its conversation exists already.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalInfo {
    pub session: ExternalSession,
    pub known: bool,
}

/// The two seats after `swap_roles`.
#[derive(Clone, Debug)]
pub struct SwapRolesResult {
    pub advisor: Worker,
    pub reviewer: Worker,
}

#[derive(Default)]
struct Inner {
    state: State,
    needs: Vec<Need>,
    waiters: HashMap<String, oneshot::Sender<NeedResult>>,
    queue: HashMap<String, Vec<String>>,
    save_timer: Option<JoinHandle<()>>,
    swapping: bool,
    /// One settle timer for each seat, so a swap of one seat does not cancel the other.
    settle_timers: HashMap<String, JoinHandle<()>>,
    /// A tool is between PreToolUse and PostToolUse: a permission menu may be on screen.
    pending_tools: HashSet<String>,
    reserved_ids: HashSet<String>,
    swap_settle_ms: Option<u64>,
    /// Sessions that show the folder trust dialog. Their messages wait until the user answers.
    trust_watch: HashSet<String>,
}

/// The text of the need while Claude Code asks if the user trusts the folder.
pub const TRUST_NEED: &str = "Claude asks if you trust this folder. Open the box and answer in the terminal. Messages wait until then.";
const TRUST_POLL_MS: u64 = 2000;

struct Shared {
    cfg: Config,
    opts: RegistryOpts,
    pool: TmuxPool,
    hosts: Option<HostPool>,
    store: Store,
    now: NowFn,
    tx: broadcast::Sender<StateEvent>,
    inner: Mutex<Inner>,
}

/// The registry. A clone is another handle to the same registry.
#[derive(Clone)]
pub struct Registry {
    i: Arc<Shared>,
}

/// Clears the swap lock when a swap ends or its future is dropped.
struct SwapGuard<'a>(&'a Registry);

impl Drop for SwapGuard<'_> {
    fn drop(&mut self) {
        self.0.g().swapping = false;
    }
}

/// Reserve an id through async preparation and rollback.
struct ReservedId<'a> {
    registry: &'a Registry,
    id: String,
}

impl Drop for ReservedId<'_> {
    fn drop(&mut self) {
        self.registry.g().reserved_ids.remove(&self.id);
    }
}

/// Run a task in the background. Without a Tokio runtime the task is not run.
fn spawn_bg<F>(f: F) -> Option<JoinHandle<()>>
where
    F: Future<Output = ()> + Send + 'static,
{
    tokio::runtime::Handle::try_current()
        .ok()
        .map(|h| h.spawn(f))
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

fn role_str(r: Role) -> &'static str {
    match r {
        Role::Advisor => "advisor",
        Role::Reviewer => "reviewer",
        Role::Worker => "worker",
    }
}

fn base_name(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The default `which`: a search in the PATH of the process.
fn default_which(bin: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    let names: Vec<String> = if cfg!(windows) {
        ["", ".exe", ".cmd", ".bat"]
            .iter()
            .map(|e| format!("{bin}{e}"))
            .collect()
    } else {
        vec![bin.to_string()]
    };
    for d in std::env::split_paths(&path) {
        for n in &names {
            let c = d.join(n);
            if !c.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if c.metadata()
                    .map(|m| m.permissions().mode() & 0o111 == 0)
                    .unwrap_or(true)
                {
                    continue;
                }
            }
            return Some(c.to_string_lossy().into_owned());
        }
    }
    None
}

/// The default `exec`: run the command and fail with its error text.
fn default_exec() -> ExecFn {
    Arc::new(|cmd, cwd| {
        Box::pin(async move {
            let Some((prog, args)) = cmd.split_first() else {
                bail!("empty command");
            };
            let out = tokio::process::Command::new(prog)
                .args(args)
                .current_dir(&cwd)
                .stdin(std::process::Stdio::null())
                .output()
                .await
                .map_err(|e| anyhow!("{} failed: {}", cmd.join(" "), e))?;
            if !out.status.success() {
                bail!(
                    "{} failed: {}",
                    cmd.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Ok(())
        })
    })
}

#[cfg(unix)]
fn default_kill(pid: u32) {
    // SAFETY: `kill` takes two integers and has no pointer argument.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

#[cfg(not(unix))]
fn default_kill(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .output();
}

/// The text of a message for the terminal. A line break or a tab becomes one space.
/// Other control characters are removed: they could submit early, change modes or interrupt.
fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for c in text.chars() {
        if matches!(c, '\r' | '\n' | '\t') {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
            continue;
        }
        in_ws = false;
        if (c as u32) <= 0x1f || c as u32 == 0x7f {
            continue;
        }
        out.push(c);
    }
    out
}

impl Registry {
    /// `tmux` is a TmuxPool. Use `Registry::local` for one tmux that serves the local machine only.
    pub fn new(pool: TmuxPool, cfg: Config, opts: RegistryOpts) -> Self {
        let store = opts.store.clone().unwrap_or_else(Store::from_env);
        let state = store.load_state();
        let (tx, _) = broadcast::channel(4096);
        let now = opts.now.clone().unwrap_or_else(|| Arc::new(now_ms));
        let hosts = opts.hosts.clone();
        let swap_settle_ms = opts.swap_settle_ms;
        let reg = Registry {
            i: Arc::new(Shared {
                cfg,
                opts,
                pool,
                hosts: hosts.clone(),
                store,
                now,
                tx,
                inner: Mutex::new(Inner {
                    state,
                    swap_settle_ms,
                    ..Default::default()
                }),
            }),
        };
        if let Some(h) = hosts {
            let weak = Arc::downgrade(&reg.i);
            h.on_state(Arc::new(move |e: &PoolEvent| {
                if let Some(i) = weak.upgrade() {
                    Registry { i }.on_host_event(e);
                }
            }));
        }
        reg
    }

    /// A registry with one tmux for the local machine. The pool has no remote host.
    pub fn local(tmux: Arc<dyn TmuxApi>, cfg: Config, opts: RegistryOpts) -> Self {
        let hosts = opts
            .hosts
            .clone()
            .unwrap_or_else(|| HostPool::new(vec![], PoolOpts::new(0, "")));
        Registry::new(TmuxPool::new(tmux, hosts), cfg, opts)
    }

    fn g(&self) -> MutexGuard<'_, Inner> {
        self.i.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> f64 {
        (self.i.now)()
    }

    /// Follow the events of the registry. A slow receiver can miss old events (`Lagged`).
    pub fn subscribe(&self) -> broadcast::Receiver<StateEvent> {
        self.i.tx.subscribe()
    }

    /// Read the initial state at the subscription boundary.
    pub fn snapshot_and_subscribe(&self) -> (StateEvent, broadcast::Receiver<StateEvent>) {
        let state = self.g();
        (Self::snapshot_locked(&state), self.i.tx.subscribe())
    }

    // ---------- host events ----------

    fn on_host_event(&self, e: &PoolEvent) {
        // A cosmetic profile change keeps the link. The workers stay as they are.
        if e.profile {
            return;
        }
        let id = e.id.clone();
        // A host that left the config still sends its last 'down'. Its workers cannot be reached.
        let st = match self.i.hosts.as_ref().map(|h| h.link(&id)) {
            Some(Ok(l)) => l.state(),
            _ => {
                self.host_removed(&id);
                return;
            }
        };
        match st {
            LinkState::Up => {
                let me = self.clone();
                spawn_bg(async move {
                    if let Err(err) = me.discover_host(&id).await {
                        eprintln!("host {id}: {err}");
                    }
                });
            }
            LinkState::Down | LinkState::Error => self.host_offline(&id),
            LinkState::Connecting => {}
        }
    }

    // ---------- events / persistence ----------

    fn emit(&self, ev: StateEvent) {
        let _ = self.i.tx.send(ev);
    }

    fn persist(&self) {
        let mut g = self.g();
        if let Some(t) = g.save_timer.take() {
            t.abort();
        }
        let me = self.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                g.save_timer = Some(h.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    me.flush();
                }));
            }
            Err(_) => {
                // Ruling: with no runtime there is no timer. Save at once.
                drop(g);
                self.flush();
            }
        }
    }

    /// Save the state now and stop the save timer.
    pub fn flush(&self) {
        let mut g = self.g();
        if let Some(t) = g.save_timer.take() {
            t.abort();
        }
        self.i.store.save_state(&g.state);
    }

    pub fn activity(&self, text: &str) {
        let item = Activity {
            at: self.now(),
            text: text.to_string(),
        };
        {
            let mut g = self.g();
            g.state.activity.push(item.clone());
            if g.state.activity.len() > 600 {
                g.state.activity.drain(..100);
            }
            self.emit(StateEvent::Activity { item });
        }
        self.persist();
    }

    fn touch_id(&self, id: &str) {
        {
            let state = self.g();
            let Some(worker) = state.state.workers.iter().find(|worker| worker.id == id) else {
                return;
            };
            self.emit(StateEvent::Worker {
                worker: worker.clone(),
            });
        }
        self.persist();
    }

    /// Change one worker with no event and no save. The caller sends the event.
    pub fn edit_worker<R>(&self, id: &str, f: impl FnOnce(&mut Worker) -> R) -> Option<R> {
        let mut g = self.g();
        g.state.workers.iter_mut().find(|w| w.id == id).map(f)
    }

    // ---------- queries ----------

    pub fn config(&self) -> Config {
        self.i.cfg.clone()
    }

    pub fn store(&self) -> Store {
        self.i.store.clone()
    }

    /// The host pool, when the registry has one.
    pub fn hosts(&self) -> Option<HostPool> {
        self.i.hosts.clone()
    }

    /// The local tmux.
    pub fn local_tmux(&self) -> Arc<dyn TmuxApi> {
        self.i.pool.local.clone()
    }

    pub fn workers(&self) -> Vec<Worker> {
        self.g().state.workers.clone()
    }

    pub fn get(&self, id: &str) -> Option<Worker> {
        self.g().state.workers.iter().find(|w| w.id == id).cloned()
    }

    /// The reviewer seat. A worker with the id reviewer (old state) is not the seat.
    pub fn reviewer(&self) -> Option<Worker> {
        self.g()
            .state
            .workers
            .iter()
            .find(|w| w.role == Role::Reviewer)
            .cloned()
    }

    fn reserve_worker_id(&self, name: &str) -> ReservedId<'_> {
        let mut g = self.g();
        let taken = g
            .state
            .workers
            .iter()
            .map(|w| w.id.clone())
            .chain(g.reserved_ids.iter().cloned())
            .chain(SEAT_IDS.map(str::to_string))
            .collect::<Vec<_>>();
        let id = unique_id(name, &taken);
        g.reserved_ids.insert(id.clone());
        ReservedId { registry: self, id }
    }

    pub fn needs(&self) -> Vec<Need> {
        self.g().needs.clone()
    }

    pub fn links(&self) -> Vec<Link> {
        self.g().state.links.clone()
    }

    pub fn name_of(&self, id: &str) -> String {
        self.get(id)
            .map(|w| w.name)
            .unwrap_or_else(|| id.to_string())
    }

    /// A copy of the state.
    pub fn state(&self) -> State {
        self.g().state.clone()
    }

    /// The snapshot event. It is always `StateEvent::Snapshot`.
    pub fn snapshot(&self) -> StateEvent {
        Self::snapshot_locked(&self.g())
    }

    fn snapshot_locked(g: &Inner) -> StateEvent {
        StateEvent::Snapshot {
            state: g.state.clone(),
            needs: g.needs.clone(),
            queued: g
                .queue
                .iter()
                .map(|(id, messages)| (id.clone(), messages.len() as u32))
                .collect(),
            version: Some(VERSION.to_string()),
        }
    }

    // ---------- steps (flow view) ----------

    pub fn steps_of(&self, id: &str) -> StepTrack {
        self.g()
            .state
            .steps
            .as_ref()
            .and_then(|m| m.get(id))
            .cloned()
            .unwrap_or_else(empty_track)
    }

    /// Apply one change to the steps of a worker. Send an event and save only when it changed.
    /// Ruling: the TS compares the object identity. Here the compare is by value.
    pub fn steps(&self, id: &str, f: impl FnOnce(&StepTrack) -> StepTrack) {
        {
            let mut g = self.g();
            if !g.state.workers.iter().any(|w| w.id == id) {
                return;
            }
            let old = g
                .state
                .steps
                .as_ref()
                .and_then(|steps| steps.get(id))
                .cloned()
                .unwrap_or_else(empty_track);
            let next = f(&old);
            if next == old {
                return;
            }
            g.state
                .steps
                .get_or_insert_with(Default::default)
                .insert(id.to_string(), next.clone());
            self.emit(StateEvent::Steps {
                id: id.to_string(),
                track: next,
            });
        }
        self.persist();
    }

    // ---------- adapters ----------

    fn lookup(&self, id: &str) -> Option<&'static dyn AgentAdapter> {
        match &self.i.opts.adapters {
            Some(f) => f(id),
            None => adapter_by_id(id),
        }
    }

    /// The adapter with this id, from the table of this registry. Default table: `agents::adapter_by_id`.
    pub fn adapter(&self, id: &str) -> Option<&'static dyn AgentAdapter> {
        self.lookup(id)
    }

    fn adapter_of(&self, w: &Worker) -> Result<&'static dyn AgentAdapter> {
        let id = w.agent.as_deref().unwrap_or("claude");
        self.lookup(id)
            .ok_or_else(|| anyhow!("unknown agent: {id}"))
    }

    fn seat_adapter(&self, seat: Seat, agent: &str) -> Result<&'static dyn AgentAdapter> {
        let Some(a) = self.lookup(agent) else {
            bail!("unknown agent: {agent} (known: {})", agent_ids().join(", "));
        };
        if !a.caps().advisor {
            bail!("{} cannot be the {}", a.label(), seat.as_str());
        }
        Ok(a)
    }

    // ---------- tmux ----------

    /// The tmux that holds the session of a worker.
    pub fn tmux_of(&self, id: &str) -> Result<Arc<dyn TmuxApi>> {
        let host = self.get(id).and_then(|w| w.host);
        self.i.pool.of(host.as_deref())
    }

    /// Kill the session of a worker. A known remote host that is not up gives an error: the session would keep running there.
    /// A host that left the config cannot be reached. Then nothing is killed, and Activity warns about it.
    async fn kill_session(&self, w: &Worker) -> Result<()> {
        if !is_local(w.host.as_deref()) && w.kind != Some(Kind::Linked) {
            let host = w.host.clone().unwrap_or_default();
            let link = self.i.hosts.as_ref().and_then(|h| h.link(&host).ok());
            let Some(link) = link else {
                self.activity(&format!(
                    "{}: the host {} is no longer in the config. Its session may still run on that machine.",
                    w.name, host
                ));
                return Ok(());
            };
            if link.state() != LinkState::Up {
                bail!(
                    "{} is not connected. Connect the host first.",
                    link.host().name
                );
            }
        }
        self.tmux_of(&w.id)?.kill(&session_name(&w.id)).await
    }

    // ---------- lifecycle ----------

    /// The link of a remote worker. Fails when the host is unknown, not connected, or cannot run the agent.
    fn remote_link(&self, host: &str, agent: &str) -> Result<HostLink> {
        let Some(hosts) = &self.i.hosts else {
            bail!("unknown host {host}");
        };
        let link = hosts.link(host)?;
        if agent != "claude" {
            bail!("{agent} workers cannot run on a remote host yet");
        }
        if link.state() != LinkState::Up {
            bail!("{} is not connected", link.host().name);
        }
        Ok(link)
    }

    /// Start the tmux session of a worker with its agent adapter.
    /// `before` runs after the checks and right before the session starts: `spawn` registers the worker there,
    /// so MCP calls and hooks of the new session find it during the start wait.
    async fn start(
        &self,
        w: &Worker,
        resume: Option<bool>,
        template: Option<Template>,
        adapter: Option<&'static dyn AgentAdapter>,
        before: Option<&(dyn Fn() + Sync)>,
    ) -> Result<()> {
        let adapter = match adapter {
            Some(a) => a,
            None => self.adapter_of(w)?,
        };
        let o = &self.i.opts;
        let mut url = o.url.clone();
        // A remote worker calls the console through the reverse tunnel, and its session files live on the host.
        let link = if is_local(w.host.as_deref()) {
            None
        } else {
            Some(self.remote_link(w.host.as_deref().unwrap_or_default(), adapter.id())?)
        };
        let mut file_dir: Option<String> = None;
        if let Some(l) = &link {
            url = format!("http://127.0.0.1:{}", l.tunnel_port());
            file_dir = Some(format!(
                "{}/.config/ayojak/sessions/{}",
                l.home().await?,
                w.id
            ));
        }
        // The rules text depends on the seat. A worker has none.
        let seat_prompt = match w.role {
            Role::Advisor => o.advisor_prompt.clone(),
            Role::Reviewer => o.reviewer_prompt.clone(),
            Role::Worker => None,
        };
        // Worker options win over the config of the agent. Only string values count.
        let mut options: BTreeMap<String, String> = self
            .i
            .cfg
            .agents
            .as_ref()
            .and_then(|m| m.get(adapter.id()))
            .cloned()
            .unwrap_or_default();
        if let Some(wo) = &w.options {
            options.extend(wo.clone());
        }
        let rules = match (w.role, seat_prompt) {
            (Role::Advisor | Role::Reviewer, Some(p)) => Some(adapter.rules(w.role, &p)),
            _ => None,
        };
        let l = adapter.launch(&LaunchInput {
            w: w.clone(),
            dir: session_dir(&w.id),
            file_dir: file_dir.clone(),
            url,
            token: o.token.clone(),
            rules,
            resume: resume.unwrap_or(false),
            template,
            options,
            bin: o.bin.clone(),
            inherited_otel_attrs: o.inherited_otel_attrs.clone(),
            hook_timeout_sec: Some(self.i.cfg.hook_timeout_sec),
            has_transcript: o.transcript_exists.clone(),
        })?;
        if let (Some(link), Some(fd)) = (&link, &file_dir) {
            for f in ["settings.json", "mcp.json"] {
                let body = std::fs::read_to_string(Path::new(&session_dir(&w.id)).join(f))?;
                write_remote_file(link, &format!("{fd}/{f}"), &body).await?;
            }
        }
        // A local agent that is not on PATH makes tmux exit at once. Say so, before the session starts.
        let agent_bin = l.cmd.first().cloned().unwrap_or_default();
        let local = is_local(w.host.as_deref()) && w.kind != Some(Kind::Shell);
        if local {
            let found = match &o.which {
                Some(f) => f(&agent_bin),
                None => default_which(&agent_bin),
            };
            if found.is_none() {
                return Err(anyhow::Error::new(StartError(format!(
                    "{agent_bin} not found on PATH. Install it, or start the console from a login shell. See ayojak doctor."
                ))));
            }
        }
        // A folder that the agent cannot read makes it exit at once (macOS privacy blocks Desktop for an app).
        if local {
            let read_dir = o.read_dir.clone();
            let problem = folder_problem(
                &w.cwd,
                |p| match &read_dir {
                    Some(f) => f(p),
                    None => std::fs::read_dir(p).map(|_| ()),
                },
                o.platform.unwrap_or_else(Platform::current),
            );
            if let Some(p) = problem {
                return Err(anyhow::Error::new(StartError(p)));
            }
        }
        if let Some(b) = before {
            b();
        }
        // A tmux server that survives from an older start (for example a launcher start) keeps its old
        // global PATH. So a local session gets the PATH of this server. A remote session keeps the host PATH.
        let mut env: Vec<(String, String)> =
            l.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if local && let Some(p) = std::env::var("PATH").ok().filter(|p| !p.is_empty()) {
            match env.iter_mut().find(|(k, _)| k == "PATH") {
                Some(e) => e.1 = p,
                None => env.push(("PATH".into(), p)),
            }
        }
        self.i
            .pool
            .of(w.host.as_deref())?
            .new_session(&session_name(&w.id), &w.cwd, &env, &l.cmd)
            .await?;
        if !local {
            return Ok(()); // A remote check would need one more ssh round trip. The host poll finds a dead session.
        }
        let wait = o.start_check_ms.unwrap_or(1500);
        if wait > 0 {
            match &o.sleep {
                Some(s) => s(wait).await,
                None => tokio::time::sleep(Duration::from_millis(wait)).await,
            }
        }
        if !self.tmux_of(&w.id)?.has(&session_name(&w.id)).await? {
            return Err(anyhow::Error::new(StartError(format!(
                "{} exited right after start. Run the agent in a terminal to see why: {} …",
                w.name, agent_bin
            ))));
        }
        Ok(())
    }

    /// Take a worker out of the state again after a failed spawn. Its session did not start.
    fn unregister(&self, id: &str) {
        {
            let mut g = self.g();
            g.state.workers.retain(|x| x.id != id);
            g.state.links.retain(|l| l.a != id && l.b != id);
            self.emit(StateEvent::Removed { id: id.to_string() });
            self.emit_links_locked(&g);
        }
        self.persist();
    }

    /// Show a failed start on the card: stopped, with the error as task, and one Activity line.
    fn start_failed(&self, id: &str, e: &anyhow::Error) {
        let msg = e.to_string();
        let name = self.edit_worker(id, |w| {
            w.status = Status::Stopped;
            w.task = msg.clone();
            w.name.clone()
        });
        if let Some(name) = name {
            self.activity(&format!("{name} did not start: {msg}"));
            self.touch_id(id);
        }
    }

    /// Start the login shell of a shell box. It gets no console token and no session files.
    async fn start_shell(&self, w: &Worker) -> Result<()> {
        let link = self.remote_link(w.host.as_deref().unwrap_or_default(), "claude")?;
        let r = link
            .exec(&["sh", "-c", "printf %s \"$SHELL\""], None, None)
            .await?;
        let out = if r.code == 0 {
            r.out.trim().to_string()
        } else {
            String::new()
        };
        let ok = Regex::new(r#"^/[^\s;&|<>$`'"\\]+$"#)
            .unwrap()
            .is_match(&out);
        let sh = if ok { out } else { "/bin/sh".to_string() };
        self.i
            .pool
            .of(w.host.as_deref())?
            .new_session(&session_name(&w.id), &w.cwd, &[], &[sh, "-l".to_string()])
            .await
    }

    fn next_slot(&self) -> (f64, f64) {
        let n = self
            .g()
            .state
            .workers
            .iter()
            .filter(|x| x.role == Role::Worker)
            .count();
        slot_of(n)
    }

    /// Open a plain login shell on a connected remote host. No agent runs in it.
    pub async fn open_shell(&self, host: &str) -> Result<Worker> {
        let link = self.remote_link(host, "claude")?;
        let reservation = self.reserve_worker_id(&format!("shell-{host}"));
        let id = reservation.id.clone();
        let cwd = link.home().await?;
        let (x, y) = self.next_slot();
        let w = Worker {
            id: id.clone(),
            name: format!("Shell · {}", link.host().name),
            role: Role::Worker,
            cwd,
            repo: link.host().name,
            branch: None,
            worktree: None,
            agent: None,
            session_id: None,
            last_sessions: None,
            options: None,
            status: Status::Idle,
            task: "Shell".into(),
            x,
            y,
            last_user_input_at: None,
            w: None,
            h: None,
            kind: Some(Kind::Shell),
            pid: None,
            host: Some(host.to_string()),
        };
        self.start_shell(&w).await?;
        self.g().state.workers.push(w.clone());
        self.activity(&format!("Opened a shell on {}.", link.host().name));
        self.touch_id(&w.id);
        Ok(w)
    }

    pub async fn spawn(&self, input: SpawnInput) -> Result<Worker> {
        // Check the agent and the options first, before any side effect (the worktree, the session).
        // The default worker agent is for workers only. The advisor agent comes from the caller.
        let role = input.role.unwrap_or(Role::Worker);
        let want = input.agent.clone().or_else(|| {
            if role == Role::Worker {
                self.i.cfg.default_worker_agent.clone()
            } else {
                None
            }
        });
        let options_json = input.options.as_ref().map(|m| {
            Value::Object(
                m.iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect(),
            )
        });
        let agent = validate_agent(want.as_deref(), options_json.as_ref())?.agent;
        let host = if is_local(input.host.as_deref()) {
            None
        } else {
            input.host.clone()
        };
        let rlink = match &host {
            Some(h) => Some(self.remote_link(h, agent.as_deref().unwrap_or("claude"))?),
            None => None,
        };
        let reservation = (role == Role::Worker).then(|| self.reserve_worker_id(&input.name));
        let id = reservation
            .as_ref()
            .map_or_else(|| role_str(role).to_string(), |r| r.id.clone());
        // A seat replaces an older seat with the same id. It never replaces a worker.
        if let Some(held) = self.get(&id)
            && role != Role::Worker
        {
            if held.role == Role::Worker {
                bail!("id {id} is taken by a worker; rename or remove it");
            }
            self.g().state.workers.retain(|w| w.id != id);
        }
        let mut cwd = input.repo.clone();
        let mut branch: Option<String> = None;
        let mut worktree: Option<String> = None;
        if let Some(wt) = &input.worktree {
            branch = Some(wt.branch.clone());
            let base = wt.base.clone();
            // A leading "-" would be read by git as an option.
            let path = if let Some(link) = &rlink {
                add_remote_worktree(
                    link,
                    &input.repo,
                    &wt.branch,
                    base.as_deref(),
                    &slugify,
                    wt.existing,
                )
                .await?
            } else {
                if wt.branch.is_empty()
                    || wt.branch.starts_with('-')
                    || base.as_deref().is_some_and(|b| b.starts_with('-'))
                {
                    bail!("bad branch name");
                }
                let parent = Path::new(&input.repo)
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                let p = parent
                    .join("worktrees")
                    .join(format!(
                        "{}-{}",
                        base_name(&input.repo),
                        slugify(&wt.branch)
                    ))
                    .to_string_lossy()
                    .into_owned();
                let mut cmd: Vec<String> = ["git", "worktree", "add"].map(String::from).to_vec();
                if wt.existing {
                    cmd.extend(["--".to_string(), p.clone(), wt.branch.clone()]);
                } else {
                    cmd.extend([p.clone(), "-b".to_string(), wt.branch.clone()]);
                    if let Some(b) = base.as_ref().filter(|b| !b.is_empty()) {
                        cmd.push(b.clone());
                    }
                }
                let exec = self.i.opts.exec.clone().unwrap_or_else(default_exec);
                exec(cmd, input.repo.clone()).await?;
                p
            };
            worktree = Some(path.clone());
            cwd = path;
        }
        let n = self
            .g()
            .state
            .workers
            .iter()
            .filter(|x| x.role == Role::Worker)
            .count();
        let lead = self.get("advisor");
        // The reviewer box sits right of the lead box.
        let seat_pos = match (&lead, role) {
            (Some(l), Role::Reviewer) => Some((l.x + l.w.unwrap_or(760.0) + 60.0, l.y)),
            _ => None,
        };
        let (sx, sy) = slot_of(n);
        let w = Worker {
            id: id.clone(),
            name: input.name.clone(),
            role,
            cwd: cwd.clone(),
            repo: base_name(&input.repo),
            branch: branch.clone(),
            worktree,
            agent: agent.clone(),
            session_id: None,
            last_sessions: None,
            options: input.options.clone().filter(|m| !m.is_empty()),
            status: Status::Idle,
            task: "Starting…".into(),
            x: seat_pos
                .map(|p| p.0)
                .unwrap_or(if role == Role::Advisor { 760.0 } else { sx }),
            y: seat_pos
                .map(|p| p.1)
                .unwrap_or(if role == Role::Advisor { 620.0 } else { sy }),
            last_user_input_at: None,
            w: None,
            h: None,
            kind: None,
            pid: None,
            host: host.clone(),
        };
        if let Some(b) = &input.before_start {
            b(cwd.clone()).await?;
        }
        let template = self
            .i
            .cfg
            .templates
            .iter()
            .find(|t| Some(&t.name) == input.template.as_ref())
            .cloned()
            .or_else(|| {
                input
                    .prompt
                    .as_ref()
                    .filter(|p| !p.is_empty())
                    .map(|p| Template {
                        name: "prompt".into(),
                        prompt: p.clone(),
                        permission_mode: None,
                    })
            });
        let registered = std::sync::atomic::AtomicBool::new(false);
        let register = || {
            if registered.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            self.g().state.workers.push(w.clone());
            if role == Role::Worker && self.get("advisor").is_some() {
                self.connect("advisor", &id, By::Advisor);
            }
            self.touch_id(&w.id);
        };
        let adapter = self.adapter_of(&w);
        let started = match adapter {
            Ok(a) => {
                self.start(&w, input.resume, template, Some(a), Some(&register))
                    .await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = started {
            let was_registered = registered.load(std::sync::atomic::Ordering::SeqCst);
            // The user removed the card during the start wait: do not bring it back.
            if was_registered && self.get(&id).is_none() {
                return Err(e);
            }
            if is_start_error(&e) {
                // Keep the card, so the user sees why it did not start and can restart it.
                register();
                self.start_failed(&id, &e);
            } else if was_registered {
                self.unregister(&id);
            }
            return Err(e);
        }
        let base_txt = input
            .worktree
            .as_ref()
            .and_then(|t| t.base.as_ref())
            .filter(|b| !b.is_empty())
            .map(|b| format!(" from {b}"))
            .unwrap_or_default();
        let wt_txt = match &branch {
            Some(b) if !b.is_empty() => format!(" (worktree {b}{base_txt})"),
            _ => String::new(),
        };
        self.activity(&format!("Started {} in {}{}.", w.name, w.repo, wt_txt));
        let live = self.get(&id).unwrap_or(w);
        self.touch_id(&live.id);
        Ok(live)
    }

    pub async fn stop(&self, id: &str) -> Result<()> {
        let Some(w) = self.get(id) else { return Ok(()) };
        if self.g().swapping && w.role != Role::Worker {
            bail!("a swap is already running");
        }
        self.kill_session(&w).await?;
        self.edit_worker(id, |w| {
            w.status = Status::Stopped;
            w.task = "Stopped".into();
        });
        self.activity(&format!("Stopped {}.", w.name));
        self.touch_id(id);
        Ok(())
    }

    /// Stop every session on the canvas: the workers, the advisor, the reviewer and the shell
    /// boxes, on this computer and on the hosts. A linked card runs in the user's own terminal
    /// tab, so it keeps running. One failed stop does not stop the others.
    pub async fn stop_all(&self) -> Result<StopAll> {
        if self.g().swapping {
            bail!("a swap is already running");
        }
        let mut out = StopAll::default();
        for w in self.workers() {
            if w.kind == Some(Kind::Linked) || w.status == Status::Stopped {
                continue;
            }
            match self.stop(&w.id).await {
                Ok(()) => out.stopped.push(w.id.clone()),
                Err(e) => out.failed.push(StopFailure {
                    id: w.id.clone(),
                    error: e.to_string(),
                }),
            }
        }
        let failed = if out.failed.is_empty() {
            String::new()
        } else {
            format!(", {} failed", out.failed.len())
        };
        self.activity(&format!(
            "Stop All: stopped {} session(s){failed}.",
            out.stopped.len()
        ));
        Ok(out)
    }

    pub async fn restart(&self, id: &str, resume: bool) -> Result<()> {
        let Some(w) = self.get(id) else { return Ok(()) };
        if self.g().swapping && w.role != Role::Worker {
            bail!("a swap is already running");
        }
        if w.kind == Some(Kind::Shell) {
            self.tmux_of(id)?.kill(&session_name(id)).await?;
            self.start_shell(&w).await?;
            self.edit_worker(id, |w| {
                w.status = Status::Idle;
                w.task = "Shell".into();
            });
            self.activity(&format!("Restarted {}.", w.name));
            self.touch_id(id);
            return Ok(());
        }
        // Find the adapter first: an unknown agent must fail while the old session still runs.
        let adapter = self.adapter_of(&w)?;
        self.tmux_of(id)?.kill(&session_name(id)).await?;
        // The old session is gone now, so any start error leaves the card stopped. The route still gets the error (409).
        if let Err(e) = self
            .start(&w, Some(resume), None, Some(adapter), None)
            .await
        {
            self.start_failed(id, &e);
            return Err(e);
        }
        self.edit_worker(id, |w| {
            w.status = Status::Idle;
            w.task = "Restarted".into();
        });
        self.activity(&format!("Restarted {}.", w.name));
        self.touch_id(id);
        Ok(())
    }

    // ---------- swap of a seat ----------

    fn clear_settle(&self, id: &str) {
        if let Some(t) = self.g().settle_timers.remove(id) {
            t.abort();
        }
    }

    /// The number of settle timers that run. Tests use it.
    pub fn settle_timer_count(&self) -> usize {
        self.g().settle_timers.len()
    }

    /// True when a tool of the worker is between PreToolUse and PostToolUse (or a swap holds the seat).
    pub fn has_pending_tool(&self, id: &str) -> bool {
        self.g().pending_tools.contains(id)
    }

    /// Change how long a seat stays busy after a swap.
    pub fn set_swap_settle_ms(&self, ms: Option<u64>) {
        self.g().swap_settle_ms = ms;
    }

    /// Change the agent of the advisor.
    pub async fn swap_advisor(&self, agent: &str) -> Result<Worker> {
        self.swap_seat(Seat::Advisor, agent).await
    }

    /// Change the agent of a seat (advisor or reviewer). One lock covers both seats.
    pub async fn swap_seat(&self, seat: Seat, agent: &str) -> Result<Worker> {
        // A swap of the same agent is no change, also while another swap runs.
        if let Some(cur) = self.get(seat.as_str())
            && let Some(a) = self.lookup(agent)
            && self.adapter_of(&cur)?.id() == agent
            && a.caps().advisor
        {
            return Ok(cur);
        }
        {
            let mut g = self.g();
            if g.swapping {
                bail!("a swap is already running");
            }
            g.swapping = true;
        }
        let _guard = SwapGuard(self);
        self.swap_seat_locked(seat, agent).await
    }

    /// Swap the agents of the two seats. Advisor first, then reviewer, under one lock.
    pub async fn swap_roles(&self) -> Result<SwapRolesResult> {
        if self.g().swapping {
            bail!("a swap is already running");
        }
        let Some(lead) = self.get("advisor") else {
            bail!("no advisor");
        };
        let Some(rev) = self.reviewer() else {
            bail!("no reviewer");
        };
        let lead_agent = self.adapter_of(&lead)?.id();
        let rev_agent = self.adapter_of(&rev)?.id();
        // Check both seats first. Nothing stops when a check fails.
        self.seat_adapter(Seat::Advisor, rev_agent)?;
        self.seat_adapter(Seat::Reviewer, lead_agent)?;
        if lead_agent == rev_agent {
            return Ok(SwapRolesResult {
                advisor: lead,
                reviewer: rev,
            });
        }
        self.g().swapping = true;
        let _guard = SwapGuard(self);
        let advisor = self.swap_seat_locked(Seat::Advisor, rev_agent).await?;
        let reviewer = self.swap_seat_locked(Seat::Reviewer, lead_agent).await?;
        Ok(SwapRolesResult { advisor, reviewer })
    }

    /// The work of a swap. The caller holds the lock. Check everything first, then stop the old session.
    async fn swap_seat_locked(&self, seat_id: Seat, agent: &str) -> Result<Worker> {
        let id = seat_id.as_str();
        let Some(seat) = self.get(id) else {
            bail!("no {id}");
        };
        let a = self.seat_adapter(seat_id, agent)?;
        let old_adapter = self.adapter_of(&seat)?;
        let old = old_adapter.id();
        if old == agent {
            return Ok(seat);
        }
        self.clear_settle(id);
        // Hold all messages for the whole swap: the old session is dead and the new one is not ready.
        let dropped = {
            let mut g = self.g();
            g.pending_tools.insert(id.to_string());
            // Messages queued for the old session are dropped. Tell the user.
            g.queue.remove(id).map(|q| q.len())
        };
        if dropped.is_some() {
            self.emit(StateEvent::Queued {
                id: id.to_string(),
                count: 0,
            });
        }
        if let Some(n) = dropped.filter(|n| *n > 0) {
            self.activity(&format!(
                "Dropped {n} queued message(s) for the {id} (swap)."
            ));
        }
        match self.swap_steps(seat_id, agent, a, old_adapter).await {
            Ok(()) => Ok(self.get(id).unwrap_or(seat)),
            Err(e) => {
                self.g().pending_tools.remove(id);
                Err(e)
            }
        }
    }

    async fn swap_steps(
        &self,
        seat_id: Seat,
        agent: &str,
        a: &'static dyn AgentAdapter,
        old_adapter: &'static dyn AgentAdapter,
    ) -> Result<()> {
        let id = seat_id.as_str();
        let old = old_adapter.id();
        self.edit_worker(id, |s| {
            if let Some(sid) = s.session_id.clone() {
                s.last_sessions
                    .get_or_insert_with(Default::default)
                    .insert(old.to_string(), sid);
            }
        });
        // Deny every open need of the old session, as remove() does. Their waiters belong to the process that stops now.
        for n in self.needs() {
            if n.id == id {
                self.resolve_need(&n.nid, NeedDecision::Deny, None);
            }
        }
        // Let the waiter code (hook server) finish before the swap sets the final status.
        tokio::time::sleep(Duration::from_millis(1)).await;
        self.tmux_of(id)?.kill(&session_name(id)).await?;
        let seat = self
            .edit_worker(id, |s| {
                s.agent = Some(agent.to_string());
                let saved = s.last_sessions.as_ref().and_then(|m| m.get(agent)).cloned();
                match saved {
                    Some(v) if !v.is_empty() => s.session_id = Some(v),
                    _ => s.session_id = None,
                }
                s.clone()
            })
            .ok_or_else(|| anyhow!("no {id}"))?;
        if let Err(e) = self
            .start(&seat, Some(seat.session_id.is_some()), None, Some(a), None)
            .await
        {
            self.g().pending_tools.remove(id);
            let msg = e.to_string();
            self.edit_worker(id, |s| {
                s.status = Status::Stopped;
                s.task = format!("Swap failed: {msg}");
            });
            self.touch_id(id);
            return Err(e);
        }
        self.edit_worker(id, |s| {
            s.status = Status::Idle;
            s.task = format!("Switched to {}", a.label());
        });
        self.activity(&format!(
            "{} switched from {} to {}{}.",
            seat_id.label(),
            old_adapter.label(),
            a.label(),
            if seat.session_id.is_some() {
                " (resumed)"
            } else {
                ""
            }
        ));
        self.touch_id(id);
        // Keep the busy mark while the new TUI loads. Then send the queued messages.
        let settle = self.g().swap_settle_ms.unwrap_or(SWAP_SETTLE_MS);
        if settle == 0 {
            self.tool_end(id);
        } else {
            let me = self.clone();
            let sid = id.to_string();
            let h = spawn_bg(async move {
                tokio::time::sleep(Duration::from_millis(settle)).await;
                me.g().settle_timers.remove(&sid);
                me.tool_end(&sid);
            });
            if let Some(h) = h {
                self.g().settle_timers.insert(id.to_string(), h);
            } else {
                self.tool_end(id);
            }
        }
        Ok(())
    }

    /// Add the reviewer next to the lead, linked to the lead only.
    pub async fn add_reviewer(&self, agent: &str) -> Result<Worker> {
        let a = self.seat_adapter(Seat::Reviewer, agent)?;
        if self.reviewer().is_some() {
            bail!("a reviewer exists");
        }
        if self.get("reviewer").is_some() {
            bail!("id reviewer is taken by a worker; rename or remove it");
        }
        let Some(lead) = self.get("advisor") else {
            bail!("no advisor");
        };
        let mut input = SpawnInput::new("Reviewer", lead.cwd);
        input.role = Some(Role::Reviewer);
        input.agent = Some(agent.to_string());
        let w = self.spawn(input).await?;
        // The user asked for this reviewer, so it always gets its wire.
        self.connect("advisor", &w.id, By::You);
        self.activity(&format!("Added a reviewer ({}).", a.label()));
        Ok(w)
    }

    /// Remove the reviewer. Its needs are denied, its queue is dropped and its link goes. The lead keeps running.
    pub async fn remove_reviewer(&self) -> Result<()> {
        if self.reviewer().is_none() {
            bail!("no reviewer");
        }
        let had = self.g().queue.contains_key("reviewer");
        self.remove("reviewer", Some("Removed the reviewer."))
            .await?;
        if had {
            self.emit(StateEvent::Queued {
                id: "reviewer".into(),
                count: 0,
            });
        }
        Ok(())
    }

    pub async fn remove(&self, id: &str, note: Option<&str>) -> Result<()> {
        let Some(w) = self.get(id) else { return Ok(()) };
        // A swap holds the seat while its session starts. Wait for it to end.
        if self.g().swapping && w.role != Role::Worker {
            bail!("a swap is already running");
        }
        self.clear_settle(id);
        self.g().pending_tools.remove(id);
        self.kill_session(&w).await?;
        {
            let mut g = self.g();
            g.state.workers.retain(|x| x.id != id);
            g.state.links.retain(|l| l.a != id && l.b != id);
            // A cut of the reviewer link does not outlive the reviewer. The user cuts of advisor-worker links stay.
            if w.role == Role::Reviewer {
                g.state.cut.retain(|k| !k.split('~').any(|p| p == id));
            }
            if let Some(s) = g.state.steps.as_mut() {
                s.remove(id);
            }
            g.queue.remove(id);
            self.emit(StateEvent::Removed { id: id.to_string() });
            self.emit_links_locked(&g);
        }
        for n in self.needs() {
            if n.id == id {
                self.resolve_need(&n.nid, NeedDecision::Deny, None);
            }
        }
        match note {
            Some(n) => self.activity(n),
            None => self.activity(&format!("Removed {}.", w.name)),
        }
        self.persist();
        Ok(())
    }

    pub async fn interrupt(&self, id: &str) -> Result<()> {
        self.tmux_of(id)?
            .send_key(&session_name(id), "Escape")
            .await?;
        self.activity(&format!("Interrupted {}.", self.name_of(id)));
        Ok(())
    }

    pub fn move_to(&self, id: &str, x: f64, y: f64) {
        if self
            .edit_worker(id, |w| {
                w.x = x;
                w.y = y;
            })
            .is_some()
        {
            self.touch_id(id);
        }
    }

    /// Set the box size (clamped, rounded). Without a size, remove it so the default size applies.
    pub fn resize(&self, id: &str, w_px: Option<f64>, h_px: Option<f64>) {
        let round = |v: f64| (v + 0.5).floor();
        let done = self.edit_worker(id, |w| match (w_px, h_px) {
            (Some(wp), Some(hp)) => {
                w.w = Some(round(wp.clamp(360.0, 2400.0)));
                w.h = Some(round(hp.clamp(220.0, 1600.0)));
            }
            _ => {
                w.w = None;
                w.h = None;
            }
        });
        if done.is_some() {
            self.touch_id(id);
        }
    }

    /// Change a worker and send its event. This replaces the TS `update(id, patch)`.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut Worker)) {
        if self.edit_worker(id, f).is_some() {
            self.touch_id(id);
        }
    }

    pub fn set_status(&self, id: &str, s: Status, task: Option<&str>) {
        let done = self.edit_worker(id, |w| {
            w.status = s;
            if let Some(t) = task {
                w.task = t.to_string();
            }
        });
        if done.is_none() {
            return;
        }
        self.touch_id(id);
        if matches!(s, Status::Done | Status::Idle) {
            self.flush_later(id);
        }
    }

    // ---------- discover ----------

    pub async fn discover(&self) -> Result<()> {
        let live: Vec<String> = self
            .i
            .pool
            .local
            .list()
            .await?
            .into_iter()
            .filter_map(|s| s.strip_prefix("ac-").map(str::to_string))
            .collect();
        let live_set: HashSet<&String> = live.iter().collect();
        {
            let mut g = self.g();
            let alive = |pid: u32| match &self.i.opts.alive {
                Some(f) => f(pid),
                None => pid_alive(pid),
            };
            for w in g.state.workers.iter_mut() {
                if w.kind == Some(Kind::Linked) {
                    if !alive(w.pid.unwrap_or(0)) {
                        w.status = Status::Stopped;
                        w.task = "Session ended".into();
                    }
                    continue;
                }
                // A remote worker is checked against its own host in discover_host.
                if !is_local(w.host.as_deref()) {
                    continue;
                }
                if live_set.contains(&w.id) {
                    if w.status == Status::Stopped {
                        w.status = Status::Idle;
                    }
                } else {
                    w.status = Status::Stopped;
                    w.task = "Session not running".into();
                }
            }
            let max_y = g.state.workers.iter().map(|w| w.y).fold(0.0, f64::max);
            let mut k = 0usize;
            for id in &live {
                if g.state.workers.iter().any(|w| &w.id == id) {
                    continue;
                }
                // Below everything known, so a found session never covers an existing box.
                g.state.workers.push(Worker {
                    id: id.clone(),
                    name: id.clone(),
                    role: match id.as_str() {
                        "advisor" => Role::Advisor,
                        "reviewer" => Role::Reviewer,
                        _ => Role::Worker,
                    },
                    cwd: String::new(),
                    repo: "?".into(),
                    branch: None,
                    worktree: None,
                    agent: None,
                    session_id: None,
                    last_sessions: None,
                    options: None,
                    status: Status::Idle,
                    task: "Found running".into(),
                    x: 40.0 + (k % 3) as f64 * 760.0,
                    y: max_y + 600.0 + (k / 3) as f64 * 600.0,
                    last_user_input_at: None,
                    w: None,
                    h: None,
                    kind: None,
                    pid: None,
                    host: None,
                });
                k += 1;
            }
        }
        self.persist();
        let links = self.i.hosts.as_ref().map(|h| h.all()).unwrap_or_default();
        for l in &links {
            let hid = l.host().id;
            if l.state() == LinkState::Up {
                if let Err(e) = self.discover_host(&hid).await {
                    eprintln!("host {hid}: {e}");
                }
            } else {
                self.host_offline(&hid);
            }
        }
        // A worker whose host left the config cannot be reached.
        let known: HashSet<String> = links.iter().map(|l| l.host().id).collect();
        let lost: Vec<String> = self
            .workers()
            .into_iter()
            .filter(|w| {
                !(is_local(w.host.as_deref())
                    || known.contains(w.host.as_deref().unwrap_or_default())
                    || w.kind == Some(Kind::Linked)
                    || w.status == Status::Stopped)
            })
            .map(|w| w.id)
            .collect();
        for id in lost {
            self.edit_worker(&id, |w| {
                w.status = Status::Stopped;
                w.task = "Host removed".into();
            });
            self.touch_id(&id);
        }
        Ok(())
    }

    /// Match the workers of one host with the tmux sessions on it. Unknown remote sessions are not added.
    pub async fn discover_host(&self, id: &str) -> Result<()> {
        let Some(hosts) = &self.i.hosts else {
            bail!("unknown host {id}");
        };
        let link = hosts.link(id)?;
        // Ask ssh directly: a failed ssh call must not look like "no sessions".
        let socket = self.i.pool.local.socket();
        let r = link
            .exec(
                &[
                    "tmux",
                    "-L",
                    &socket,
                    "list-sessions",
                    "-F",
                    "#{session_name}",
                ],
                None,
                None,
            )
            .await?;
        let mut out = r.out.clone();
        if r.code != 0 {
            let re = Regex::new(r"(?i)no server running|error connecting").unwrap();
            if r.code == 1 && re.is_match(&r.err) {
                out = String::new();
            } else {
                let why = if r.err.trim().is_empty() {
                    format!("code {}", r.code)
                } else {
                    r.err.trim().to_string()
                };
                bail!(
                    "could not list tmux sessions on {}: {why}",
                    link.host().name
                );
            }
        }
        let live: HashSet<String> = out
            .split('\n')
            .filter_map(|s| s.strip_prefix("ac-").map(str::to_string))
            .collect();
        let mine: Vec<String> = self
            .workers()
            .into_iter()
            .filter(|w| w.host.as_deref() == Some(id) && w.kind != Some(Kind::Linked))
            .map(|w| w.id)
            .collect();
        for wid in mine {
            let changed = self
                .edit_worker(&wid, |w| {
                    if live.contains(&w.id) {
                        if w.status == Status::Stopped {
                            w.status = Status::Idle;
                            if w.task == "Host offline" {
                                w.task = "Reconnected".into();
                            }
                            return true;
                        }
                    } else if w.status != Status::Stopped || w.task == "Host offline" {
                        w.status = Status::Stopped;
                        w.task = "Session not running".into();
                        return true;
                    }
                    false
                })
                .unwrap_or(false);
            if changed {
                self.touch_id(&wid);
            }
        }
        self.persist();
        Ok(())
    }

    /// The host went down. Its workers show as offline. The sessions may still run there, so nothing is killed.
    fn host_offline(&self, id: &str) {
        let ids: Vec<String> = self
            .workers()
            .into_iter()
            .filter(|w| {
                w.host.as_deref() == Some(id)
                    && w.kind != Some(Kind::Linked)
                    && w.status != Status::Stopped
            })
            .map(|w| w.id)
            .collect();
        for wid in ids {
            self.edit_worker(&wid, |w| {
                w.status = Status::Stopped;
                w.task = "Host offline".into();
            });
            self.touch_id(&wid);
        }
    }

    /// The host left the config. Its workers stay as records, marked as stopped.
    fn host_removed(&self, id: &str) {
        let ids: Vec<String> = self
            .workers()
            .into_iter()
            .filter(|w| {
                w.host.as_deref() == Some(id)
                    && w.kind != Some(Kind::Linked)
                    && !(w.status == Status::Stopped && w.task == "Host removed")
            })
            .map(|w| w.id)
            .collect();
        for wid in ids {
            self.edit_worker(&wid, |w| {
                w.status = Status::Stopped;
                w.task = "Host removed".into();
            });
            self.touch_id(&wid);
        }
    }

    // ---------- links ----------

    pub fn linked(&self, a: &str, b: &str) -> bool {
        let k = link_key(a, b);
        self.g()
            .state
            .links
            .iter()
            .any(|l| link_key(&l.a, &l.b) == k)
    }

    pub fn connect(&self, a: &str, b: &str, by: By) -> bool {
        if a == b {
            return false;
        }
        let (wa, wb) = (self.get(a), self.get(b));
        // The advisor never wires a shell box on its own. The user still can.
        if by == By::Advisor
            && (wa.as_ref().and_then(|w| w.kind) == Some(Kind::Shell)
                || wb.as_ref().and_then(|w| w.kind) == Some(Kind::Shell))
        {
            return false;
        }
        // The reviewer links to the advisor only.
        let ra = wa.as_ref().map(|w| w.role);
        let rb = wb.as_ref().map(|w| w.role);
        if (ra == Some(Role::Reviewer) && rb != Some(Role::Advisor))
            || (rb == Some(Role::Reviewer) && ra != Some(Role::Advisor))
        {
            return false;
        }
        let k = link_key(a, b);
        let added = {
            let mut g = self.g();
            if by == By::Advisor && g.state.cut.contains(&k) {
                return false;
            }
            if by == By::You {
                g.state.cut.retain(|c| c != &k);
            }
            match g.state.links.iter_mut().find(|x| link_key(&x.a, &x.b) == k) {
                Some(l) => {
                    if by == By::You {
                        l.by = By::You;
                    }
                    false
                }
                None => {
                    g.state.links.push(Link {
                        a: a.to_string(),
                        b: b.to_string(),
                        by,
                    });
                    true
                }
            }
        };
        if added {
            self.activity(&format!(
                "{} connected {} ↔ {}.",
                if by == By::You { "You" } else { "Advisor" },
                self.name_of(a),
                self.name_of(b)
            ));
        }
        self.emit_links();
        self.persist();
        true
    }

    fn emit_links(&self) {
        self.emit_links_locked(&self.g());
    }

    fn emit_links_locked(&self, g: &Inner) {
        self.emit(StateEvent::Links {
            links: g.state.links.clone(),
            cut: g.state.cut.clone(),
        });
    }

    pub fn cut(&self, a: &str, b: &str) {
        let k = link_key(a, b);
        {
            let mut g = self.g();
            g.state.links.retain(|l| link_key(&l.a, &l.b) != k);
            if !g.state.cut.contains(&k) {
                g.state.cut.push(k);
            }
        }
        self.activity(&format!(
            "You cut {} ↔ {}.",
            self.name_of(a),
            self.name_of(b)
        ));
        self.emit_links();
        self.persist();
    }

    pub fn disconnect(&self, a: &str, b: &str) {
        let k = link_key(a, b);
        self.g().state.links.retain(|l| link_key(&l.a, &l.b) != k);
        self.activity(&format!(
            "Advisor disconnected {} ↔ {}.",
            self.name_of(a),
            self.name_of(b)
        ));
        self.emit_links();
        self.persist();
    }

    /// Publish under the registry lock, as the other events, so a pulse keeps its place at the
    /// snapshot boundary (review #10).
    pub fn pulse(&self, from: &str, to: &str) {
        let _state = self.g();
        self.emit(StateEvent::Pulse {
            from: from.to_string(),
            to: to.to_string(),
        });
    }

    // ---------- needs ----------

    fn new_need(&self, n: NewNeed) -> Need {
        Need {
            nid: uuid::Uuid::new_v4().to_string()[..8].to_string(),
            id: n.id,
            kind: n.kind,
            text: n.text,
            created_at: self.now(),
        }
    }

    pub fn add_need(&self, n: NewNeed) -> Need {
        let need = self.new_need(n);
        let mut state = self.g();
        state.needs.push(need.clone());
        self.emit(StateEvent::Needs {
            needs: state.needs.clone(),
        });
        need
    }

    /// Publish a need with its waiter installed. A decision may arrive immediately.
    pub fn request_need(
        &self,
        n: NewNeed,
        timeout_ms: u64,
    ) -> impl Future<Output = NeedResult> + Send + 'static {
        let need = self.new_need(n);
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.g();
            state.waiters.insert(need.nid.clone(), tx);
            state.needs.push(need.clone());
            self.emit(StateEvent::Needs {
                needs: state.needs.clone(),
            });
        }
        self.need_result(need.nid, rx, timeout_ms)
    }

    pub fn resolve_need(&self, nid: &str, decision: NeedDecision, text: Option<&str>) -> bool {
        let waiter = {
            let mut g = self.g();
            let Some(pos) = g.needs.iter().position(|n| n.nid == nid) else {
                return false;
            };
            g.needs.remove(pos);
            self.emit(StateEvent::Needs {
                needs: g.needs.clone(),
            });
            g.waiters.remove(nid)
        };
        if let Some(tx) = waiter {
            let _ = tx.send(NeedResult {
                decision,
                text: text.map(str::to_string),
            });
        }
        true
    }

    pub fn clear_needs(&self, id: &str, kinds: &[NeedKind]) {
        let mut g = self.g();
        let waiting: HashSet<String> = g.waiters.keys().cloned().collect();
        let before = g.needs.len();
        g.needs
            .retain(|n| !(n.id == id && kinds.contains(&n.kind) && !waiting.contains(&n.nid)));
        if g.needs.len() != before {
            self.emit(StateEvent::Needs {
                needs: g.needs.clone(),
            });
        }
    }

    /// Wait for the decision on a need. The waiter is set when this function is called, and the timer
    /// starts then. The future gives `Timeout` and removes the need when the time ends.
    pub fn wait_need(
        &self,
        nid: &str,
        timeout_ms: u64,
    ) -> impl Future<Output = NeedResult> + Send + 'static {
        let (tx, rx) = oneshot::channel();
        self.g().waiters.insert(nid.to_string(), tx);
        self.need_result(nid.to_string(), rx, timeout_ms)
    }

    fn need_result(
        &self,
        nid: String,
        rx: oneshot::Receiver<NeedResult>,
        timeout_ms: u64,
    ) -> impl Future<Output = NeedResult> + Send + 'static {
        let sleep = tokio::time::sleep(Duration::from_millis(timeout_ms));
        let me = self.clone();
        async move {
            tokio::select! {
                r = rx => r.unwrap_or(NeedResult { decision: NeedDecision::Timeout, text: None }),
                _ = sleep => {
                    let mut g = me.g();
                    g.waiters.remove(&nid);
                    if let Some(p) = g.needs.iter().position(|n| n.nid == nid) {
                        g.needs.remove(p);
                        me.emit(StateEvent::Needs { needs: g.needs.clone() });
                    }
                    NeedResult { decision: NeedDecision::Timeout, text: None }
                }
            }
        }
    }

    // ---------- linked sessions (spec section 12) ----------

    fn alive(&self, pid: u32) -> bool {
        match &self.i.opts.alive {
            Some(f) => f(pid),
            None => pid_alive(pid),
        }
    }

    /// Outside sessions, with `known` set when a card for that conversation exists already.
    pub fn external_sessions(&self) -> Vec<ExternalInfo> {
        let known: HashSet<String> = self
            .workers()
            .into_iter()
            .filter_map(|w| w.session_id)
            .filter(|s| !s.is_empty())
            .collect();
        let o = &self.i.opts;
        let me = self.clone();
        let ps = o.proc_start_of.clone();
        let cl = o.cmdline_of.clone();
        let list = crate::external::list_external(&ListOpts {
            dir: o.sessions_dir.clone().unwrap_or_else(sessions_dir),
            alive: Box::new(move |p| me.alive(p)),
            env_of: Box::new(env_of),
            ancestors: o.ancestors.clone().unwrap_or_else(ancestor_pids),
            proc_start_of: ps
                .map(|f| Box::new(move |p| f(p)) as Box<dyn Fn(u32) -> Option<String>>),
            cmdline_of: cl.map(|f| Box::new(move |p| f(p)) as Box<dyn Fn(u32) -> String>),
        });
        list.into_iter()
            .map(|e| ExternalInfo {
                known: known.contains(&e.session_id),
                session: e,
            })
            .collect()
    }

    fn ext_status(s: &str) -> Status {
        if s == "busy" || s == "shell" {
            Status::Running
        } else {
            Status::Idle
        }
    }

    pub fn link(&self, ext: &ExternalSession) -> Worker {
        if let Some(w) = self
            .g()
            .state
            .workers
            .iter()
            .find(|w| w.session_id.as_deref() == Some(ext.session_id.as_str()))
        {
            return w.clone();
        }
        let reservation = self.reserve_worker_id(&ext.name);
        let (x, y) = self.next_slot();
        let w = Worker {
            id: reservation.id.clone(),
            name: ext.name.clone(),
            role: Role::Worker,
            cwd: ext.cwd.clone(),
            repo: base_name(&ext.cwd),
            branch: None,
            worktree: None,
            agent: None,
            session_id: Some(ext.session_id.clone()),
            last_sessions: None,
            options: None,
            status: Self::ext_status(&ext.status),
            task: "Linked: runs in its own terminal".into(),
            x,
            y,
            last_user_input_at: None,
            w: None,
            h: None,
            kind: Some(Kind::Linked),
            pid: Some(ext.pid),
            host: None,
        };
        self.g().state.workers.push(w.clone());
        if self.get("advisor").is_some() {
            self.connect("advisor", &w.id, By::Advisor);
        }
        self.activity(&format!("Linked {} ({}).", w.name, w.repo));
        self.touch_id(&w.id);
        w
    }

    /// Stop the outside process, then resume the same conversation in tmux.
    pub async fn adopt(&self, ext: &ExternalSession) -> Result<Worker> {
        // The same rule as restart(): find the adapter before the outside process is stopped.
        let known = self
            .g()
            .state
            .workers
            .iter()
            .find(|x| x.session_id.as_deref() == Some(ext.session_id.as_str()))
            .cloned();
        if let Some(k) = &known {
            self.adapter_of(k)?;
        }
        if ext.ancestor {
            bail!("{} runs the console itself; it cannot be moved", ext.name);
        }
        // Check the identity again right before the kill: pid, conversation and start time must still match.
        if !self
            .external_sessions()
            .iter()
            .any(|e| e.session.pid == ext.pid && e.session.session_id == ext.session_id)
        {
            bail!(
                "{} (pid {}) is no longer the same running session",
                ext.name,
                ext.pid
            );
        }
        match &self.i.opts.kill {
            Some(f) => f(ext.pid),
            None => default_kill(ext.pid),
        }
        let mut i = 0;
        while i < 50 && self.alive(ext.pid) {
            tokio::time::sleep(Duration::from_millis(100)).await;
            i += 1;
        }
        if self.alive(ext.pid) {
            bail!(
                "{} (pid {}) did not stop; close it in its tab and try again",
                ext.name,
                ext.pid
            );
        }
        let id = match known {
            Some(w) => w.id,
            None => {
                let reservation = self.reserve_worker_id(&ext.name);
                let (x, y) = self.next_slot();
                let w = Worker {
                    id: reservation.id.clone(),
                    name: ext.name.clone(),
                    role: Role::Worker,
                    cwd: ext.cwd.clone(),
                    repo: base_name(&ext.cwd),
                    branch: None,
                    worktree: None,
                    agent: None,
                    session_id: Some(ext.session_id.clone()),
                    last_sessions: None,
                    options: None,
                    status: Status::Idle,
                    task: String::new(),
                    x,
                    y,
                    last_user_input_at: None,
                    w: None,
                    h: None,
                    kind: None,
                    pid: None,
                    host: None,
                };
                let id = w.id.clone();
                self.g().state.workers.push(w);
                id
            }
        };
        let w = self
            .edit_worker(&id, |w| {
                w.kind = Some(Kind::Tmux);
                w.pid = None;
                w.status = Status::Idle;
                w.task = "Moved into the console (resumed)".into();
                w.clone()
            })
            .ok_or_else(|| anyhow!("no worker {id}"))?;
        // The outside process is gone now, so a start error must not leave an idle card with no session.
        if let Err(e) = self.start(&w, Some(true), None, None, None).await {
            self.start_failed(&id, &e);
            return Err(e);
        }
        if self.get("advisor").is_some() && !self.linked("advisor", &id) {
            self.connect("advisor", &id, By::Advisor);
        }
        self.activity(&format!("Moved {} into the console.", w.name));
        self.touch_id(&id);
        Ok(self.get(&id).unwrap_or(w))
    }

    /// Refresh linked cards from ~/.claude/sessions. `read` gives the status text of a pid.
    pub fn poll_linked(&self, read: Option<&dyn Fn(u32) -> Option<String>>) {
        let dir = self
            .i
            .opts
            .sessions_dir
            .clone()
            .unwrap_or_else(sessions_dir);
        let default_read = |pid: u32| {
            read_session_file(&dir, pid)
                .and_then(|v| v.get("status").and_then(Value::as_str).map(String::from))
        };
        let linked: Vec<(String, u32, Status)> = self
            .workers()
            .into_iter()
            .filter(|w| w.kind == Some(Kind::Linked) && w.pid.is_some_and(|p| p != 0))
            .map(|w| (w.id, w.pid.unwrap_or(0), w.status))
            .collect();
        for (id, pid, status) in linked {
            let next = if self.alive(pid) {
                let st = match read {
                    Some(f) => f(pid),
                    None => default_read(pid),
                };
                Self::ext_status(st.as_deref().unwrap_or(""))
            } else {
                Status::Stopped
            };
            if next != status {
                self.edit_worker(&id, |w| {
                    w.status = next;
                    if next == Status::Stopped {
                        w.task = "Session ended".into();
                    }
                });
                self.touch_id(&id);
            }
        }
    }

    /// Remove a linked card. The outside session keeps running.
    pub fn unlink(&self, id: &str) {
        let Some(w) = self.get(id) else { return };
        if w.kind != Some(Kind::Linked) {
            return;
        }
        {
            let mut g = self.g();
            g.state.workers.retain(|x| x.id != id);
            g.state.links.retain(|l| l.a != id && l.b != id);
            self.emit(StateEvent::Removed { id: id.to_string() });
            self.emit_links_locked(&g);
        }
        self.activity(&format!("Unlinked {}.", w.name));
        self.persist();
    }

    // ---------- messages ----------

    pub fn queued_for(&self, id: &str) -> usize {
        self.g().queue.get(id).map(Vec::len).unwrap_or(0)
    }

    pub fn note_user_input(&self, id: &str) {
        let now = self.now();
        self.edit_worker(id, |w| w.last_user_input_at = Some(now));
    }

    /// A tool is between PreToolUse and PostToolUse: a permission menu may be on screen.
    pub fn tool_start(&self, id: &str) {
        self.g().pending_tools.insert(id.to_string());
    }

    pub fn tool_end(&self, id: &str) {
        if self.g().pending_tools.remove(id) {
            self.flush_later(id);
        }
    }

    fn busy(&self, w: &Worker) -> bool {
        w.status == Status::NeedsYou
            || w.status == Status::Stopped
            || self.g().pending_tools.contains(&w.id)
            || w.last_user_input_at
                .is_some_and(|t| self.now() - t < TYPING_QUIET_MS)
    }

    /// Run `flush_queue` in the background. An error goes to stderr, as an unhandled rejection does in the TS.
    fn flush_later(&self, id: &str) {
        let me = self.clone();
        let id = id.to_string();
        spawn_bg(async move {
            if let Err(e) = me.flush_queue(&id).await {
                eprintln!("queue of {id}: {e}");
            }
        });
    }

    /// Typing is the only busy reason that ends by itself: retry when the quiet window is over.
    fn retry_when_quiet(&self, w: &Worker) {
        if w.status == Status::NeedsYou || w.status == Status::Stopped {
            return;
        }
        let Some(last) = w.last_user_input_at else {
            return;
        };
        let wait = (last + TYPING_QUIET_MS - self.now()).max(0.0) as u64 + 100;
        let me = self.clone();
        let id = w.id.clone();
        spawn_bg(async move {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            if let Err(e) = me.flush_queue(&id).await {
                eprintln!("queue of {id}: {e}");
            }
        });
    }

    pub async fn deliver(&self, from: &str, to: &str, text: &str) -> Result<Delivery> {
        let Some(w) = self.get(to) else {
            bail!("no worker {to}");
        };
        if w.kind == Some(Kind::Linked) {
            bail!(
                "{} is a linked session outside the console: type in its own tab, or Move into Console",
                w.name
            );
        }
        // Defense in depth: only the user types into a shell box.
        if w.kind == Some(Kind::Shell) && from != "you" {
            bail!("shell boxes take input only from you");
        }
        // Typed keys, not text: control characters would submit early, change modes or interrupt.
        let clean = clean_text(text);
        let msg = if from == "you" {
            clean
        } else {
            format!("[from {}] {}", self.name_of(from), clean)
        };
        if self.busy(&w) || self.trust_prompt(&w).await {
            {
                let mut g = self.g();
                let q = g.queue.entry(to.to_string()).or_default();
                q.push(msg);
                self.emit(StateEvent::Queued {
                    id: to.to_string(),
                    count: q.len() as u32,
                });
            }
            self.retry_when_quiet(&w);
            return Ok(Delivery::Queued);
        }
        self.tmux_of(to)?.send_text(&session_name(to), &msg).await?;
        if from != "you" {
            self.pulse(from, to);
        }
        Ok(Delivery::Sent)
    }

    pub async fn flush_queue(&self, id: &str) -> Result<()> {
        let Some(w) = self.get(id) else { return Ok(()) };
        if self.busy(&w) {
            if self.g().queue.contains_key(id) {
                self.retry_when_quiet(&w);
            }
            return Ok(());
        }
        if !self.g().queue.contains_key(id) || self.trust_prompt(&w).await {
            return Ok(());
        }
        let q = {
            let mut g = self.g();
            let Some(messages) = g.queue.remove(id) else {
                return Ok(());
            };
            self.emit(StateEvent::Queued {
                id: id.to_string(),
                count: 0,
            });
            messages
        };
        for msg in q {
            self.tmux_of(id)?.send_text(&session_name(id), &msg).await?;
        }
        Ok(())
    }

    /// True when the session shows the folder trust dialog of Claude Code. Its default is
    /// "No, exit", so a typed message would end the session (a fresh install: the advisor
    /// exited at once). Then ask the user, and send the held messages when the dialog is gone.
    async fn trust_prompt(&self, w: &Worker) -> bool {
        if matches!(w.kind, Some(Kind::Shell) | Some(Kind::Linked)) {
            return false;
        }
        let Ok(t) = self.tmux_of(&w.id) else {
            return false;
        };
        let Ok(screen) = t
            .capture(&session_name(&w.id), CaptureOpts::default())
            .await
        else {
            return false;
        };
        if !has_trust_prompt(&screen) {
            return false;
        }
        if !self
            .needs()
            .iter()
            .any(|n| n.id == w.id && n.text == TRUST_NEED)
        {
            self.add_need(NewNeed {
                id: w.id.clone(),
                kind: NeedKind::Waiting,
                text: TRUST_NEED.to_string(),
            });
            self.activity(&format!(
                "{} asks if you trust its folder. Messages to it are held until you answer.",
                w.name
            ));
        }
        self.watch_trust(&w.id);
        true
    }

    fn watch_trust(&self, id: &str) {
        if !self.g().trust_watch.insert(id.to_string()) {
            return;
        }
        let me = self.clone();
        let key = id.to_string();
        let id = id.to_string();
        let poll = self.i.opts.trust_poll_ms.unwrap_or(TRUST_POLL_MS);
        let started = spawn_bg(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(poll)).await;
                let Some(w) = me.get(&id) else { break };
                if w.status == Status::Stopped {
                    break;
                }
                let screen = match me.tmux_of(&id) {
                    Ok(t) => t.capture(&session_name(&id), CaptureOpts::default()).await,
                    Err(e) => Err(e),
                };
                match screen {
                    Ok(s) if has_trust_prompt(&s) => continue,
                    Ok(_) => {
                        me.end_trust_watch(&id);
                        if let Err(e) = me.flush_queue(&id).await {
                            eprintln!("queue of {id}: {e}");
                        }
                        return;
                    }
                    Err(_) => break,
                }
            }
            me.end_trust_watch(&id);
        });
        if started.is_none() {
            // No runtime: nothing watches, so a later delivery must try again.
            self.g().trust_watch.remove(&key);
        }
    }

    fn end_trust_watch(&self, id: &str) {
        self.g().trust_watch.remove(id);
        for n in self.needs() {
            if n.id == id && n.text == TRUST_NEED {
                self.resolve_need(&n.nid, NeedDecision::Answer, None);
            }
        }
    }

    /// Read the screen of a worker. A helper for the tools: it uses the tmux of the worker host.
    pub async fn capture(&self, id: &str, opts: CaptureOpts) -> Result<String> {
        self.tmux_of(id)?.capture(&session_name(id), opts).await
    }
}

/// The slot of the n-th worker on the canvas.
fn slot_of(n: usize) -> (f64, f64) {
    let x = 40.0 + (n % 3) as f64 * 760.0;
    let y = (if (n / 3) % 2 == 1 { 1200.0 } else { 40.0 }) + (n / 6) as f64 * 1160.0;
    (x, y)
}

impl DigestRegistry for Registry {
    fn workers(&self) -> Vec<Worker> {
        Registry::workers(self)
    }
    fn get(&self, id: &str) -> Option<Worker> {
        Registry::get(self, id)
    }
    fn needs(&self) -> Vec<Need> {
        Registry::needs(self)
    }
    fn steps_of(&self, id: &str) -> StepTrack {
        Registry::steps_of(self, id)
    }
    fn queued_for(&self, id: &str) -> usize {
        Registry::queued_for(self, id)
    }
    /// Ruling: the trait has no error value. An error of the delivery is written to stderr.
    async fn deliver(&self, from: &str, to: &str, msg: &str) {
        if let Err(e) = Registry::deliver(self, from, to, msg).await {
            eprintln!("digest to {to}: {e}");
        }
    }
    fn activity(&self, text: &str) {
        Registry::activity(self, text)
    }
}
