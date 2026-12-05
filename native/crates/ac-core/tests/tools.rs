//! Port of `tests/tools.test.ts` (36 tests), and tests for the tool specs.
//!
//! Rulings:
//! - Every test runs with a paused Tokio clock. `AC_CONFIG_DIR` points at one temp folder for the
//!   process. Each test has its own `Store` folder and its own repo roots.
//! - `call` builds a `ToolBody`; the result is compared with `ToolResult::Ok(json)` or `ToolResult::Err(text)`.
//! - `reg.cut`, `reg.connect` and the others are called as in the TS test.
//! - TS `Bun.sleep(5)` in the `ask_user` test is `yield_all`, in a future that runs beside the call.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ac_core::advisor::{ADVISOR_PROMPT, ensure_advisor};
use ac_core::external::ExternalSession;
use ac_core::fakes::FakeTmux;
use ac_core::store::Store;
use ac_core::tools::{ToolBody, ToolResult, handle_tool, tool_specs, tools_by_role};
use ac_core::types::{By, Config, NeedKind, Role, StateEvent, Status};
use ac_core::workers::{NeedDecision, Registry, RegistryOpts, SpawnInput, link_key};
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

struct T {
    reg: Registry,
    tmux: Arc<FakeTmux>,
    cfg: Config,
    rx: Mutex<tokio::sync::broadcast::Receiver<StateEvent>>,
    buf: Mutex<Vec<StateEvent>>,
    root: PathBuf,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

impl T {
    /// The `beforeEach` of the TS test: an advisor, Nova and Web App.
    async fn new() -> T {
        init_env();
        let store_dir = tempfile::tempdir().unwrap();
        let root_dir = tempfile::tempdir().unwrap();
        let root = root_dir.path().to_path_buf();
        fs::create_dir_all(root.join("Acme.Atlas").join(".git")).unwrap();
        let cfg = Config {
            roots: vec![root.to_string_lossy().into_owned()],
            advisor_cwd: root.to_string_lossy().into_owned(),
            ..Store::new(store_dir.path()).load_config()
        };
        let tmux = Arc::new(FakeTmux::new());
        let mut o = RegistryOpts::new(vec!["/b".into()], "u", "t").start_ok();
        o.inherited_otel_attrs = Some(String::new());
        o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
        o.store = Some(Store::new(store_dir.path()));
        let reg = Registry::local(tmux.as_api(), cfg.clone(), o);
        let rx = Mutex::new(reg.subscribe());
        let mut adv = SpawnInput::new("Advisor", root.to_string_lossy());
        adv.role = Some(Role::Advisor);
        reg.spawn(adv).await.unwrap();
        reg.spawn(SpawnInput::new("Nova", "/r/s")).await.unwrap();
        reg.spawn(SpawnInput::new("Web App", "/r/f")).await.unwrap();
        T {
            reg,
            tmux,
            cfg,
            rx,
            buf: Mutex::new(vec![]),
            root,
            _dirs: (store_dir, root_dir),
        }
    }
    async fn call(&self, caller: &str, tool: &str, args: Value) -> ToolResult {
        handle_tool(
            &self.reg,
            self.tmux.as_ref(),
            ToolBody {
                caller: caller.into(),
                tool: tool.into(),
                args: Some(args),
            },
        )
        .await
    }
    async fn call0(&self, caller: &str, tool: &str) -> ToolResult {
        handle_tool(
            &self.reg,
            self.tmux.as_ref(),
            ToolBody {
                caller: caller.into(),
                tool: tool.into(),
                args: None,
            },
        )
        .await
    }
    fn events(&self) -> Vec<StateEvent> {
        let mut buf = self.buf.lock().unwrap();
        while let Ok(e) = self.rx.lock().unwrap().try_recv() {
            buf.push(e);
        }
        buf.clone()
    }
    fn pulse(&self, from: &str, to: &str) -> bool {
        self.events()
            .iter()
            .any(|e| matches!(e, StateEvent::Pulse { from: f, to: t } if f == from && t == to))
    }
    /// The events as one JSON string, for a substring check.
    fn events_json(&self) -> String {
        serde_json::to_string(&self.events()).unwrap()
    }
    fn sends(&self) -> Vec<(String, String)> {
        self.tmux
            .of("sendText")
            .iter()
            .map(|c| {
                (
                    c.args[0].as_str().unwrap().to_string(),
                    c.args[1].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }
    fn sends_json(&self) -> String {
        serde_json::to_string(
            &self
                .tmux
                .of("sendText")
                .iter()
                .map(|c| &c.args)
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }
}

fn ok(v: Value) -> ToolResult {
    ToolResult::Ok(v)
}

fn err(s: &str) -> ToolResult {
    ToolResult::Err(s.to_string())
}

fn result_of(r: ToolResult) -> Value {
    match r {
        ToolResult::Ok(v) => v,
        ToolResult::Err(e) => panic!("expected ok, got error {e:?}"),
    }
}

fn error_of(r: ToolResult) -> String {
    match r {
        ToolResult::Err(e) => e,
        ToolResult::Ok(v) => panic!("expected an error, got {v}"),
    }
}

fn is_ok(r: &ToolResult) -> bool {
    matches!(r, ToolResult::Ok(_))
}

async fn yield_all() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

// ---------- handleTool permissions ----------

#[tokio::test(start_paused = true)]
async fn a_worker_cannot_use_advisor_tools() {
    let t = T::new().await;
    assert!(!is_ok(&t.call0("nova", "list_workers").await));
}

#[tokio::test(start_paused = true)]
async fn an_unknown_caller_is_refused() {
    let t = T::new().await;
    assert!(!is_ok(&t.call0("ghost", "list_connections").await));
}

// ---------- advisor tools ----------

#[tokio::test(start_paused = true)]
async fn list_workers_returns_workers_with_status_and_connections() {
    let t = T::new().await;
    let list = result_of(t.call0("advisor", "list_workers").await);
    let list = list.as_array().unwrap();
    let ids: Vec<&str> = list.iter().map(|w| w["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["nova", "web-app"]);
    assert_eq!(list[0]["name"], "Nova");
    assert_eq!(list[0]["status"], "idle");
    assert_eq!(list[0]["connections"], json!(["Advisor"]));
}

#[tokio::test(start_paused = true)]
async fn send_to_worker_resolves_the_name_links_and_delivers_with_a_pulse() {
    let t = T::new().await;
    t.reg.cut("advisor", "web-app");
    t.reg.connect("advisor", "web-app", By::You);
    let r = t
        .call(
            "advisor",
            "send_to_worker",
            json!({"id": "Web App", "text": "retest batch 108"}),
        )
        .await;
    assert_eq!(r, ok(json!("sent")));
    assert_eq!(
        t.sends().last().unwrap(),
        &(
            "ac-web-app".to_string(),
            "[from Advisor] retest batch 108".to_string()
        )
    );
    assert!(t.pulse("advisor", "web-app"));
}

/// G3, review #10: the pulse comes before the activity line of the same message, as in `0.7.0`.
#[tokio::test(start_paused = true)]
async fn send_to_worker_publishes_the_pulse_before_the_activity() {
    let t = T::new().await;
    let before = t.events().len();
    t.call(
        "advisor",
        "send_to_worker",
        json!({"id": "nova", "text": "hi"}),
    )
    .await;
    let evs = t.events()[before..].to_vec();
    let pulse = evs
        .iter()
        .position(
            |e| matches!(e, StateEvent::Pulse { from, to } if from == "advisor" && to == "nova"),
        )
        .expect("a pulse");
    let act = evs
        .iter()
        .position(|e| matches!(e, StateEvent::Activity { item } if item.text.starts_with("Advisor → Nova:")))
        .expect("an activity");
    assert!(pulse < act, "{evs:?}");
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e, StateEvent::Pulse { .. }))
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn send_to_worker_is_refused_when_the_user_cut_the_advisor_link() {
    let t = T::new().await;
    t.reg.cut("advisor", "nova");
    let r = t
        .call(
            "advisor",
            "send_to_worker",
            json!({"id": "nova", "text": "x"}),
        )
        .await;
    assert!(error_of(r).contains("cut by the user"));
}

#[tokio::test(start_paused = true)]
async fn read_worker_returns_the_last_lines_of_the_screen() {
    let t = T::new().await;
    assert_eq!(
        t.call("advisor", "read_worker", json!({"id": "nova", "lines": 2}))
            .await,
        ok(json!("line2\nline3\n"))
    );
}

#[tokio::test(start_paused = true)]
async fn connect_refuses_a_link_the_user_cut() {
    let t = T::new().await;
    t.reg.connect("nova", "web-app", By::Advisor);
    t.reg.cut("nova", "web-app");
    let r = t
        .call("advisor", "connect", json!({"a": "nova", "b": "web-app"}))
        .await;
    assert!(error_of(r).contains("cut by the user"));
    assert!(is_ok(
        &t.call(
            "advisor",
            "disconnect",
            json!({"a": "advisor", "b": "nova"})
        )
        .await
    ));
    assert!(!t.reg.linked("advisor", "nova"));
}

#[tokio::test(start_paused = true)]
async fn ask_user_creates_a_question_need_and_returns_the_answer() {
    // Ruling: `Registry::spawn` is not `Send` (remotefs `slug: &dyn Fn` has no `Sync`), so the call
    // cannot be a spawned task. It runs beside a driver future in one task (`join!`).
    let t = T::new().await;
    let call = t.call("advisor", "ask_user", json!({"question": "Which branch?"}));
    let driver = async {
        yield_all().await;
        let n = t.reg.needs()[0].clone();
        assert_eq!(
            (n.kind, n.text.as_str(), n.id.as_str()),
            (NeedKind::Question, "Which branch?", "advisor")
        );
        t.reg
            .resolve_need(&n.nid, NeedDecision::Answer, Some("main"));
    };
    let (r, ()) = tokio::join!(call, driver);
    assert_eq!(r, ok(json!("main")));
}

#[tokio::test(start_paused = true)]
async fn spawn_worker_accepts_a_repo_name_from_the_roots() {
    let t = T::new().await;
    let r = t
        .call(
            "advisor",
            "spawn_worker",
            json!({"name": "Atlas", "repo": "Acme.Atlas"}),
        )
        .await;
    assert!(is_ok(&r));
    assert_eq!(
        t.reg.get("atlas").unwrap().cwd,
        t.root.join("Acme.Atlas").to_string_lossy()
    );
}

#[tokio::test(start_paused = true)]
async fn stop_worker_and_interrupt_worker_act_on_the_session() {
    let t = T::new().await;
    t.call("advisor", "interrupt_worker", json!({"id": "nova"}))
        .await;
    assert_eq!(
        t.tmux.of("sendKey").last().unwrap().args,
        vec![json!("ac-nova"), json!("Escape")]
    );
    t.call("advisor", "stop_worker", json!({"id": "nova"}))
        .await;
    assert_eq!(t.reg.get("nova").unwrap().status, Status::Stopped);
}

// ---------- linked sessions ----------

fn linked_session(name: &str) -> ExternalSession {
    ExternalSession {
        pid: std::process::id(),
        session_id: "s".into(),
        cwd: "/r/x".into(),
        name: name.into(),
        status: "idle".into(),
        started_at: 1,
        ancestor: false,
    }
}

#[tokio::test(start_paused = true)]
async fn send_to_worker_on_a_linked_card_tells_the_advisor_to_use_send_message_with_the_session_name()
 {
    let t = T::new().await;
    let w = t.reg.link(&linked_session("acme-atlas-3f"));
    let r = t
        .call(
            "advisor",
            "send_to_worker",
            json!({"id": w.id, "text": "hi"}),
        )
        .await;
    let e = error_of(r);
    assert!(e.contains("SendMessage"));
    assert!(e.contains("acme-atlas-3f"));
}

#[tokio::test(start_paused = true)]
async fn list_workers_marks_linked_cards() {
    let t = T::new().await;
    t.reg.link(&linked_session("ext-one"));
    let list = result_of(t.call0("advisor", "list_workers").await);
    let w = list
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "ext-one")
        .unwrap();
    assert_eq!(w["kind"], "linked");
}

// ---------- worker tools ----------

#[tokio::test(start_paused = true)]
async fn send_message_without_a_link_is_refused() {
    let t = T::new().await;
    let r = t
        .call(
            "nova",
            "send_message",
            json!({"to": "Web App", "text": "hi"}),
        )
        .await;
    assert!(error_of(r).contains("ask the advisor"));
}

#[tokio::test(start_paused = true)]
async fn send_message_with_a_link_delivers_with_a_pulse() {
    let t = T::new().await;
    t.reg.connect("nova", "web-app", By::Advisor);
    assert_eq!(
        t.call(
            "nova",
            "send_message",
            json!({"to": "web-app", "text": "fix ready"})
        )
        .await,
        ok(json!("sent"))
    );
    assert_eq!(
        t.sends().last().unwrap(),
        &(
            "ac-web-app".to_string(),
            "[from Nova] fix ready".to_string()
        )
    );
    assert!(t.pulse("nova", "web-app"));
}

#[tokio::test(start_paused = true)]
async fn list_connections_names_the_linked_sessions() {
    let t = T::new().await;
    t.reg.connect("nova", "web-app", By::Advisor);
    assert_eq!(
        t.call0("nova", "list_connections").await,
        ok(json!([{"name": "Advisor", "host": "local"}, {"name": "Web App", "host": "local"}]))
    );
}

#[tokio::test(start_paused = true)]
async fn list_connections_shows_host_for_each_worker() {
    let t = T::new().await;
    t.reg.connect("nova", "web-app", By::Advisor);
    t.reg
        .edit_worker("web-app", |w| w.host = Some("mac".into()));
    assert_eq!(
        t.call0("nova", "list_connections").await,
        ok(json!([{"name": "Advisor", "host": "local"}, {"name": "Web App", "host": "mac"}]))
    );
}

// ---------- ensureAdvisor ----------

#[tokio::test(start_paused = true)]
async fn ensure_advisor_connects_the_advisor_to_every_worker_except_cut_links() {
    let t = T::new().await;
    t.reg.disconnect("advisor", "nova");
    t.reg.cut("advisor", "web-app");
    ensure_advisor(&t.reg, &t.cfg).await.unwrap();
    assert!(t.reg.linked("advisor", "nova"));
    assert!(
        !t.reg
            .links()
            .iter()
            .any(|l| link_key(&l.a, &l.b) == link_key("advisor", "web-app"))
    );
}

#[tokio::test(start_paused = true)]
async fn ensure_advisor_restarts_a_stopped_advisor_instead_of_making_a_second_one() {
    let t = T::new().await;
    t.reg.stop("advisor").await.unwrap();
    ensure_advisor(&t.reg, &t.cfg).await.unwrap();
    assert_eq!(
        t.reg
            .workers()
            .iter()
            .filter(|w| w.role == Role::Advisor)
            .count(),
        1
    );
    assert_ne!(t.reg.get("advisor").unwrap().status, Status::Stopped);
}

#[test]
fn the_role_text_forbids_approving_guarded_actions() {
    assert!(ADVISOR_PROMPT.contains("never approve"));
}

// ---------- agents in tools ----------

#[tokio::test(start_paused = true)]
async fn spawn_worker_with_agent_codex() {
    let t = T::new().await;
    let r = t
        .call(
            "advisor",
            "spawn_worker",
            json!({"name": "Cx", "repo": "Acme.Atlas", "agent": "codex", "options": {"reasoning": "high"}}),
        )
        .await;
    assert!(is_ok(&r));
    let w = t.reg.get("cx").unwrap();
    assert_eq!(w.agent.as_deref(), Some("codex"));
    assert_eq!(
        w.options.unwrap().get("reasoning").map(String::as_str),
        Some("high")
    );
    let cmd = t.tmux.of("newSession").last().unwrap().args[3].clone();
    assert_eq!(cmd[0], "codex");
}

#[tokio::test(start_paused = true)]
async fn spawn_worker_unknown_agent_error_lists_known_ids() {
    let t = T::new().await;
    let r = t
        .call(
            "advisor",
            "spawn_worker",
            json!({"name": "X", "repo": "Acme.Atlas", "agent": "nope"}),
        )
        .await;
    assert_eq!(r, err("unknown agent: nope (known: claude, codex)"));
}

#[tokio::test(start_paused = true)]
async fn spawn_worker_bad_option_error() {
    let t = T::new().await;
    let r = t
        .call(
            "advisor",
            "spawn_worker",
            json!({"name": "X", "repo": "Acme.Atlas", "agent": "codex", "options": {"reasoning": "max"}}),
        )
        .await;
    assert!(!is_ok(&r));
}

#[tokio::test(start_paused = true)]
async fn list_workers_shows_agent() {
    let t = T::new().await;
    t.call(
        "advisor",
        "spawn_worker",
        json!({"name": "Cx", "repo": "Acme.Atlas", "agent": "codex"}),
    )
    .await;
    let r = result_of(t.call0("advisor", "list_workers").await);
    let items = r.as_array().unwrap();
    let agent_of = |id: &str| items.iter().find(|w| w["id"] == id).unwrap()["agent"].clone();
    assert_eq!(agent_of("nova"), "claude");
    assert_eq!(agent_of("cx"), "codex");
}

// ---------- reviewer role ----------

#[tokio::test(start_paused = true)]
async fn the_reviewer_is_refused_every_worker_changing_tool() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    // Every tool of every role that the reviewer does not have.
    let reviewer_tools = tools_by_role(Role::Reviewer);
    let mut seen = HashSet::new();
    let forbidden: Vec<&str> = [Role::Advisor, Role::Reviewer, Role::Worker]
        .into_iter()
        .flat_map(tools_by_role)
        .copied()
        .filter(|t| !reviewer_tools.contains(t) && seen.insert(*t))
        .collect();
    assert!(!forbidden.is_empty());
    for tool in forbidden {
        let r = t
            .call(
                "reviewer",
                tool,
                json!({"id": "nova", "a": "nova", "b": "web-app", "text": "x", "question": "q", "name": "n", "repo": t.root.to_string_lossy()}),
            )
            .await;
        assert_eq!(r, err(&format!("{tool} is not allowed for the reviewer")));
    }
    assert!(!t.reg.linked("reviewer", "nova"));
}

#[tokio::test(start_paused = true)]
async fn the_reviewer_can_list_and_read_workers_and_the_lists_hide_the_lead_and_the_reviewer() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    let r = result_of(t.call0("reviewer", "list_workers").await);
    let ids: Vec<&str> = r
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["nova", "web-app"]);
    assert!(is_ok(
        &t.call("reviewer", "read_worker", json!({"id": "nova"}))
            .await
    ));
}

#[tokio::test(start_paused = true)]
async fn the_lead_connect_tool_refuses_a_reviewer_worker_pair_with_the_right_reason() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    assert_eq!(
        t.call("advisor", "connect", json!({"a": "reviewer", "b": "nova"}))
            .await,
        err("the reviewer links only to the advisor")
    );
    assert_eq!(
        t.call("advisor", "connect", json!({"a": "nova", "b": "reviewer"}))
            .await,
        err("the reviewer links only to the advisor")
    );
    assert!(!t.reg.linked("reviewer", "nova"));
}

#[tokio::test(start_paused = true)]
async fn send_to_worker_refuses_the_reviewer_and_the_lead_as_targets() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    assert!(!is_ok(
        &t.call(
            "advisor",
            "send_to_worker",
            json!({"id": "reviewer", "text": "x"})
        )
        .await
    ));
    assert!(!is_ok(
        &t.call(
            "advisor",
            "send_to_worker",
            json!({"id": "advisor", "text": "x"})
        )
        .await
    ));
    assert!(!t.sends().iter().any(|(_, text)| text.contains('x')));
}

#[tokio::test(start_paused = true)]
async fn advise_delivers_to_the_lead_with_the_prefix_and_logs_activity() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    let r = t
        .call("reviewer", "advise", json!({"text": "check the tests"}))
        .await;
    assert_eq!(r, ok(json!("sent")));
    assert!(t.sends_json().contains("[from Reviewer] check the tests"));
    assert!(
        t.events_json()
            .contains("Reviewer → Advisor: check the tests")
    );
}

#[tokio::test(start_paused = true)]
async fn advise_is_for_the_reviewer_only() {
    let t = T::new().await;
    assert!(!is_ok(
        &t.call("nova", "advise", json!({"text": "x"})).await
    ));
    assert_eq!(
        error_of(t.call("advisor", "advise", json!({"text": "x"})).await),
        "advise is not allowed for the advisor"
    );
}

#[tokio::test(start_paused = true)]
async fn ask_second_opinion_delivers_to_the_reviewer() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    let r = t
        .call(
            "advisor",
            "ask_second_opinion",
            json!({"text": "is this safe?"}),
        )
        .await;
    assert_eq!(r, ok(json!("asked")));
    assert!(t.sends_json().contains("[from Advisor] is this safe?"));
    assert!(
        t.events_json()
            .contains("Advisor → Reviewer: is this safe?")
    );
}

#[tokio::test(start_paused = true)]
async fn ask_second_opinion_without_a_reviewer_is_an_error() {
    let t = T::new().await;
    let r = t
        .call("advisor", "ask_second_opinion", json!({"text": "x"}))
        .await;
    assert_eq!(
        r,
        err("No reviewer. The user can add one in the advisor menu.")
    );
}

#[tokio::test(start_paused = true)]
async fn send_to_worker_hint_depends_on_the_target_role() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    assert_eq!(
        t.call(
            "advisor",
            "send_to_worker",
            json!({"id": "advisor", "text": "x"})
        )
        .await,
        err("The advisor is not a worker.")
    );
    assert_eq!(
        t.call(
            "advisor",
            "send_to_worker",
            json!({"id": "reviewer", "text": "x"})
        )
        .await,
        err("The reviewer is not a worker. Use ask_second_opinion.")
    );
}

#[tokio::test(start_paused = true)]
async fn ask_second_opinion_returns_asked_queued_when_the_reviewer_is_busy() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    t.reg.tool_start("reviewer");
    assert_eq!(
        t.call("advisor", "ask_second_opinion", json!({"text": "later"}))
            .await,
        ok(json!("asked (queued)"))
    );
}

#[tokio::test(start_paused = true)]
async fn a_cut_lead_reviewer_link_stops_advise_and_ask_second_opinion() {
    let t = T::new().await;
    t.reg.add_reviewer("claude").await.unwrap();
    t.reg.cut("advisor", "reviewer");
    let msg = "The user cut the link between the advisor and the reviewer.";
    assert_eq!(
        t.call("reviewer", "advise", json!({"text": "x"})).await,
        err(msg)
    );
    assert_eq!(
        t.call("advisor", "ask_second_opinion", json!({"text": "x"}))
            .await,
        err(msg)
    );
    assert_eq!(t.tmux.of("sendText").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_worker_named_reviewer_does_not_block_the_seat_tools() {
    let t = T::new().await;
    t.reg
        .spawn(SpawnInput::new("Reviewer", "/r/x"))
        .await
        .unwrap();
    assert!(!is_ok(
        &t.call("advisor", "ask_second_opinion", json!({"text": "x"}))
            .await
    ));
    t.reg.add_reviewer("claude").await.unwrap();
    assert_eq!(
        t.call("advisor", "ask_second_opinion", json!({"text": "x"}))
            .await,
        ok(json!("asked"))
    );
    assert_eq!(t.sends().last().unwrap().0, "ac-reviewer");
}

#[tokio::test(start_paused = true)]
async fn a_worker_cannot_use_ask_second_opinion() {
    let t = T::new().await;
    assert_eq!(
        error_of(
            t.call("nova", "ask_second_opinion", json!({"text": "x"}))
                .await
        ),
        "ask_second_opinion is not allowed for the worker"
    );
}

// ---------- tool specs (extra tests: mcp.ts holds the specs in TS) ----------

#[test]
fn the_specs_of_each_role_match_the_tool_table() {
    for role in [Role::Advisor, Role::Reviewer, Role::Worker] {
        let names: Vec<String> = tool_specs(role)
            .iter()
            .map(|s| s.name.to_string())
            .collect();
        let table: Vec<String> = tools_by_role(role).iter().map(|s| s.to_string()).collect();
        assert_eq!(names, table);
    }
}

#[test]
fn spec_texts_and_schemas_are_the_ones_of_mcp_ts() {
    let adv = tool_specs(Role::Advisor);
    let spawn = adv.iter().find(|s| s.name == "spawn_worker").unwrap();
    assert_eq!(
        spawn.description,
        "Start a new worker (agent: claude by default, or codex) in a repo (name or path), optionally in a new git worktree branch cut from worktree_base (default: the current branch)."
    );
    assert_eq!(spawn.input["required"], json!(["name", "repo"]));
    assert_eq!(
        spawn.input["properties"]["options"],
        json!({"type": "object", "additionalProperties": {"type": "string"}})
    );
    let read = adv.iter().find(|s| s.name == "read_worker").unwrap();
    assert_eq!(
        read.input["properties"]["lines"],
        json!({"type": "integer"})
    );
    let list = adv.iter().find(|s| s.name == "list_workers").unwrap();
    assert_eq!(
        list.input,
        json!({"type": "object", "properties": {}, "additionalProperties": false})
    );
    let rv = tool_specs(Role::Reviewer);
    assert_eq!(
        rv[2].description,
        "Send advice to the lead advisor. You cannot give orders to workers."
    );
}
