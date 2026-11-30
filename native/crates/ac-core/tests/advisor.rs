//! Port of `tests/advisor.test.ts` (12 tests).
//!
//! Rulings:
//! - Every test runs with a paused Tokio clock. `AC_CONFIG_DIR` points at one temp folder for the
//!   process. Each test has its own `Store` folder.
//! - The TS test adds and removes `ADAPTERS.stub`. Here the registry gets an adapter table
//!   (`RegistryOpts.adapters`) with a stub adapter, or with a switch that removes codex.
//! - The TS test removes links with `(r as any).state.links = ...`. Here `Registry::disconnect` does
//!   the same (it only adds one activity line).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use ac_core::advisor::{ADVISOR_PROMPT, REVIEWER_PROMPT, advisor_prompt, ensure_advisor};
use ac_core::agents::types::{
    AgentAdapter, AgentCaps, ChatRead, GuardDecision, HookEvent, Launch, LaunchInput, OptionField,
};
use ac_core::agents::{adapter_by_id, agent_ids};
use ac_core::fakes::{FakeCall, FakeTmux};
use ac_core::store::Store;
use ac_core::types::{Config, Role, Status};
use ac_core::workers::{AdapterLookup, Registry, RegistryOpts, SpawnInput};
use serde_json::Value;

fn init_env() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        // SAFETY: this runs one time, before a test reads the variable.
        unsafe { std::env::set_var("AC_CONFIG_DIR", d.path()) };
        d
    });
}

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
    fn cfg(&self) -> Config {
        Store::new(self.dir.path()).load_config()
    }
    fn opts(&self, reviewer: bool) -> RegistryOpts {
        let mut o = RegistryOpts::new(vec!["/b".into()], "u", "t").start_ok();
        o.inherited_otel_attrs = Some(String::new());
        o.advisor_prompt = Some(ADVISOR_PROMPT.clone());
        if reviewer {
            o.reviewer_prompt = Some(REVIEWER_PROMPT.to_string());
        }
        o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
        o.store = Some(Store::new(self.dir.path()));
        o
    }
    fn mk(&self, cfg: Config) -> Registry {
        Registry::local(self.tmux.as_api(), cfg, self.opts(false))
    }
    fn rmk(&self, cfg: Config) -> Registry {
        Registry::local(self.tmux.as_api(), cfg, self.opts(true))
    }
    fn new_sessions(&self) -> Vec<FakeCall> {
        self.tmux.of("newSession")
    }
}

fn cmd_of(c: &FakeCall) -> Vec<String> {
    c.args[3]
        .as_array()
        .unwrap()
        .iter()
        .map(|v: &Value| v.as_str().unwrap().to_string())
        .collect()
}

fn acts(r: &Registry) -> Vec<String> {
    r.state().activity.into_iter().map(|a| a.text).collect()
}

/// An adapter that copies another one with a new id and label.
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

/// A table with a stub adapter. `on` turns the stub in the table on or off.
fn stub_table(advisor: bool, on: Arc<AtomicBool>) -> AdapterLookup {
    let stub: &'static dyn AgentAdapter = Box::leak(Box::new(Wrap {
        inner: adapter_by_id("codex").unwrap(),
        id: "stub",
        label: "Stub",
        advisor,
    }));
    Arc::new(move |id| {
        if id == "stub" {
            on.load(Ordering::SeqCst).then_some(stub)
        } else {
            adapter_by_id(id)
        }
    })
}

fn seat(name: &str, repo: &str, role: Role, agent: Option<&str>) -> SpawnInput {
    let mut i = SpawnInput::new(name, repo);
    i.role = Some(role);
    i.agent = agent.map(str::to_string);
    i
}

// ---------- advisor rules text ----------

#[test]
fn advisor_prompt_mentions_other_machines() {
    assert!(ADVISOR_PROMPT.contains(
        "Workers can run on other machines. The host of each worker is in list_connections."
    ));
}

#[test]
fn advisor_prompt_lists_every_adapter_id_and_says_other_agent_sessions() {
    let ids = agent_ids();
    let p = advisor_prompt(&ids);
    assert!(p.contains("Other agent sessions"));
    assert!(!p.contains("Claude Code sessions"));
    for id in &ids {
        assert!(p.contains(id));
    }
    assert!(p.contains(&format!(
        "- spawn_worker takes an optional agent ({}); list_workers shows the agent of each worker.",
        ids.join(", ")
    )));
    assert_eq!(*ADVISOR_PROMPT, p);
}

// ---------- ensureAdvisor ----------

#[tokio::test(start_paused = true)]
async fn ensure_advisor_uses_config_advisor_agent_for_a_new_advisor() {
    let c = Ctx::new();
    let cfg = Config {
        advisor_agent: Some("codex".into()),
        ..c.cfg()
    };
    let r = c.mk(cfg.clone());
    ensure_advisor(&r, &cfg).await.unwrap();
    assert_eq!(r.get("advisor").unwrap().agent.as_deref(), Some("codex"));
    assert_eq!(cmd_of(&c.new_sessions()[0])[0], "codex");
}

#[tokio::test(start_paused = true)]
async fn ensure_advisor_falls_back_when_advisor_agent_is_unknown() {
    let c = Ctx::new();
    let cfg = Config {
        advisor_agent: Some("nope".into()),
        ..c.cfg()
    };
    let r = c.mk(cfg.clone());
    ensure_advisor(&r, &cfg).await.unwrap();
    assert_eq!(cmd_of(&c.new_sessions()[0])[0], "claude");
    assert!(acts(&r).contains(&"advisorAgent \"nope\" cannot be the advisor; using Claude".into()));
}

#[tokio::test(start_paused = true)]
async fn ensure_advisor_falls_back_when_the_adapter_has_no_caps_advisor() {
    let c = Ctx::new();
    let cfg = Config {
        advisor_agent: Some("stub".into()),
        ..c.cfg()
    };
    let mut o = c.opts(false);
    o.adapters = Some(stub_table(false, Arc::new(AtomicBool::new(true))));
    let r = Registry::local(c.tmux.as_api(), cfg.clone(), o);
    ensure_advisor(&r, &cfg).await.unwrap();
    assert_ne!(r.get("advisor").unwrap().agent.as_deref(), Some("stub"));
    assert_eq!(cmd_of(&c.new_sessions()[0])[0], "claude");
    assert!(acts(&r).contains(&"advisorAgent \"stub\" cannot be the advisor; using Claude".into()));
}

#[tokio::test(start_paused = true)]
async fn ensure_advisor_without_advisor_agent_starts_claude() {
    let c = Ctx::new();
    let r = c.mk(c.cfg());
    ensure_advisor(&r, &c.cfg()).await.unwrap();
    assert_eq!(cmd_of(&c.new_sessions()[0])[0], "claude");
}

#[tokio::test(start_paused = true)]
async fn ensure_advisor_restarts_a_stopped_codex_advisor_as_codex_with_resume() {
    let c = Ctx::new();
    let cfg = Config {
        advisor_agent: Some("claude".into()),
        ..c.cfg()
    };
    let r = c.mk(cfg.clone());
    r.spawn(seat("Advisor", "/r/a", Role::Advisor, Some("codex")))
        .await
        .unwrap();
    r.update("advisor", |w| w.session_id = Some("cx-9".into()));
    r.stop("advisor").await.unwrap();
    ensure_advisor(&r, &cfg).await.unwrap();
    let cmd = cmd_of(c.new_sessions().last().unwrap());
    assert_eq!(cmd[0], "codex");
    let at = cmd.iter().position(|x| x == "resume").unwrap();
    assert!(cmd[at..].contains(&"cx-9".to_string()));
}

// ---------- ensureAdvisor and the reviewer ----------

#[test]
fn reviewer_prompt_read_only_advises_the_lead_no_orders() {
    assert!(REVIEWER_PROMPT.contains("REVIEWER"));
    assert!(REVIEWER_PROMPT.contains("list_workers"));
    assert!(REVIEWER_PROMPT.contains("read_worker"));
    assert!(REVIEWER_PROMPT.contains("advise"));
    assert!(!REVIEWER_PROMPT.contains("send_to_worker"));
}

#[tokio::test(start_paused = true)]
async fn does_not_create_a_reviewer_when_none_exists() {
    let c = Ctx::new();
    let cfg = c.cfg();
    let r = c.rmk(cfg.clone());
    ensure_advisor(&r, &cfg).await.unwrap();
    assert!(r.get("reviewer").is_none());
}

#[tokio::test(start_paused = true)]
async fn restarts_a_stopped_reviewer_with_its_own_agent_and_resume_and_restores_its_link() {
    let c = Ctx::new();
    let cfg = Config {
        advisor_agent: Some("claude".into()),
        ..c.cfg()
    };
    let r = c.rmk(cfg.clone());
    ensure_advisor(&r, &cfg).await.unwrap();
    r.add_reviewer("codex").await.unwrap();
    r.update("reviewer", |w| w.session_id = Some("cx-7".into()));
    r.stop("reviewer").await.unwrap();
    // The link is missing, and the user did not cut it.
    r.disconnect("advisor", "reviewer");
    assert!(!r.linked("advisor", "reviewer"));
    ensure_advisor(&r, &cfg).await.unwrap();
    let cmd = cmd_of(c.new_sessions().last().unwrap());
    assert_eq!(cmd[0], "codex");
    let at = cmd.iter().position(|x| x == "resume").unwrap();
    assert!(cmd[at..].contains(&"cx-7".to_string()));
    assert_ne!(r.get("reviewer").unwrap().status, Status::Stopped);
    assert!(r.linked("advisor", "reviewer"));
}

#[tokio::test(start_paused = true)]
async fn the_link_is_restored_when_it_is_missing_and_the_reviewer_never_links_to_a_worker() {
    let c = Ctx::new();
    let cfg = c.cfg();
    let r = c.rmk(cfg.clone());
    ensure_advisor(&r, &cfg).await.unwrap();
    r.add_reviewer("claude").await.unwrap();
    let w = r.spawn(SpawnInput::new("Nova", "/r/b")).await.unwrap();
    r.disconnect("advisor", "reviewer");
    assert!(!r.linked("advisor", "reviewer"));
    ensure_advisor(&r, &cfg).await.unwrap();
    assert!(r.linked("advisor", "reviewer"));
    assert!(!r.linked("reviewer", &w.id));
}

#[tokio::test(start_paused = true)]
async fn a_failing_reviewer_restart_does_not_block_the_advisor_worker_links() {
    // Ruling: `spawn` checks the agent id against the global table, so a stub agent cannot be spawned
    // here. The reviewer runs on codex, and the table of the registry drops codex before the restart.
    let c = Ctx::new();
    let cfg = c.cfg();
    let codex_gone = Arc::new(AtomicBool::new(false));
    let gone = codex_gone.clone();
    let mut o = c.opts(true);
    o.adapters = Some(Arc::new(move |id| {
        if id == "codex" && gone.load(Ordering::SeqCst) {
            None
        } else {
            adapter_by_id(id)
        }
    }));
    let r = Registry::local(c.tmux.as_api(), cfg.clone(), o);
    ensure_advisor(&r, &cfg).await.unwrap();
    r.add_reviewer("codex").await.unwrap();
    let w = r.spawn(SpawnInput::new("Nova", "/r/b")).await.unwrap();
    r.stop("reviewer").await.unwrap();
    r.disconnect("advisor", &w.id);
    codex_gone.store(true, Ordering::SeqCst);
    ensure_advisor(&r, &cfg).await.unwrap();
    assert!(r.linked("advisor", &w.id));
    assert!(
        acts(&r)
            .iter()
            .any(|a| a.starts_with("Reviewer did not restart: "))
    );
}
