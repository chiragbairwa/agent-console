//! Port of `tests/hostpool.test.ts` (14 tests).
//!
//! Ruling: the TS tests wait with `setTimeout(0)`. Here every test runs with a paused Tokio clock.
//! A wait of 1 ms then ends only when all other tasks have no more work, which is the same.
//! Ruling: `HostLink::set` is private in Rust. A test that needs the state `error` of an up link
//! swaps the spawner for one that fails the master check, and runs `watch_once`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ac_core::fakes::{FakeRunner, Reply};
use ac_core::hostpool::{BACKOFF_MS, HostPool, PoolEvent, PoolOpts, TmuxPool};
use ac_core::ssh::{BoxFut, Every, ExecResult, HostLink, Spawner};
use ac_core::tmux::{Tmux, TmuxApi};
use ac_core::types::{Host, LinkState};

fn h(id: &str) -> Host {
    Host {
        id: id.into(),
        name: id.into(),
        group: None,
        labels: None,
        color: None,
        ssh: id.into(),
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

fn hr(id: &str) -> Host {
    Host {
        reconnect: Some(true),
        ..h(id)
    }
}

async fn tick() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

/// A sleep that records waits and lets the test release each one.
#[derive(Clone, Default)]
struct Gate {
    waits: Arc<Mutex<Vec<u64>>>,
    rel: Arc<Mutex<Vec<tokio::sync::oneshot::Sender<()>>>>,
}

impl Gate {
    fn sleep(&self) -> ac_core::hostpool::SleepFn {
        let g = self.clone();
        Arc::new(move |ms| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            g.waits.lock().unwrap().push(ms);
            g.rel.lock().unwrap().push(tx);
            Box::pin(async move {
                let _ = rx.await;
            })
        })
    }
    fn waits(&self) -> Vec<u64> {
        self.waits.lock().unwrap().clone()
    }
    async fn release(&self) {
        let tx = {
            let mut r = self.rel.lock().unwrap();
            if r.is_empty() {
                None
            } else {
                Some(r.remove(0))
            }
        };
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
        tick().await;
    }
}

type Fire = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

fn failing() -> FakeRunner {
    FakeRunner::new().on(
        &["ssh", "-M"],
        Reply {
            code: 255,
            err: "boom".into(),
            ..Default::default()
        },
    )
}

fn up_runner() -> FakeRunner {
    FakeRunner::new().on(
        &["ssh", "-S", "--"],
        Reply {
            out: "ok\n".into(),
            ..Default::default()
        },
    )
}

fn opts(spawn: Option<Spawner>) -> PoolOpts {
    let mut o = PoolOpts::new(1, "/tmp/ac-hp");
    o.spawn = spawn;
    o
}

fn noop_every() -> Every {
    Arc::new(|_, _| Box::new(|| {}))
}

fn count_m(f: &FakeRunner) -> usize {
    f.cmds()
        .iter()
        .filter(|c| c.iter().any(|x| x == "-M"))
        .count()
}

/// A spawner whose master check fails with code 255. The rest answers like `up_runner`.
fn lost_spawner() -> Spawner {
    Arc::new(|cmd: Vec<String>, _stdin, _ms| {
        let r = if cmd.iter().any(|c| c == "check") {
            ExecResult {
                out: String::new(),
                err: String::new(),
                code: 255,
            }
        } else {
            ExecResult {
                out: if cmd.iter().any(|c| c == "--") {
                    "ok\n".into()
                } else {
                    String::new()
                },
                err: String::new(),
                code: 0,
            }
        };
        let f: BoxFut<'static, ExecResult> = Box::pin(async move { r });
        f
    })
}

/// Put an up link into the state `error` (the TS test calls `link.set('error')`).
async fn force_error(l: &HostLink, restore: Spawner) {
    l.set_spawner(lost_spawner());
    l.watch_once().await;
    l.set_spawner(restore);
}

#[tokio::test(start_paused = true)]
async fn link_throws_for_an_unknown_id() {
    let p = HostPool::new(vec![], PoolOpts::new(1, "/tmp/x"));
    let e = p.link("nope").err().expect("must fail");
    assert!(e.to_string().contains("unknown host nope"));
}

#[tokio::test(start_paused = true)]
async fn re_emits_state_with_the_host_id() {
    let f = failing();
    let p = HostPool::new(vec![h("a")], opts(Some(f.spawn())));
    let ids = Arc::new(Mutex::new(Vec::<String>::new()));
    let i2 = ids.clone();
    p.on_state(Arc::new(move |e: &PoolEvent| {
        i2.lock().unwrap().push(e.id.clone())
    }));
    p.link("a").unwrap().connect().await;
    assert_eq!(*ids.lock().unwrap(), vec!["a", "a"]);
}

#[tokio::test(start_paused = true)]
async fn reconnect_retries_after_2000_then_5000_ms() {
    let g = Gate::default();
    let mut o = opts(Some(failing().spawn()));
    o.sleep = Some(g.sleep());
    let p = HostPool::new(vec![hr("a")], o);
    p.link("a").unwrap().connect().await;
    tick().await;
    assert_eq!(g.waits(), vec![2000]);
    g.release().await;
    assert_eq!(g.waits(), vec![2000, 5000]);
    assert_eq!(&BACKOFF_MS[..2], &[2000, 5000]);
}

#[tokio::test(start_paused = true)]
async fn reconnect_resets_the_backoff_after_a_successful_up() {
    let g = Gate::default();
    let f = failing();
    let mut o = opts(Some(f.spawn()));
    o.sleep = Some(g.sleep());
    o.every = Some(noop_every());
    let p = HostPool::new(vec![hr("a")], o);
    let l = p.link("a").unwrap();
    l.connect().await;
    tick().await;
    g.release().await; // 5000 queued
    let ok = FakeRunner::new().on(
        &["ssh", "-S", "--"],
        Reply {
            out: "ok\n".into(),
            ..Default::default()
        },
    );
    l.set_spawner(ok.spawn());
    g.release().await;
    assert_eq!(l.state(), LinkState::Up);
    force_error(&l, f.spawn()).await;
    tick().await;
    assert_eq!(*g.waits().last().unwrap(), 2000);
}

#[tokio::test(start_paused = true)]
async fn no_reconnect_loop_when_reconnect_is_not_true() {
    let g = Gate::default();
    let mut o = opts(Some(failing().spawn()));
    o.sleep = Some(g.sleep());
    let p = HostPool::new(vec![h("a")], o);
    p.link("a").unwrap().connect().await;
    tick().await;
    assert_eq!(g.waits(), Vec::<u64>::new());
}

#[tokio::test(start_paused = true)]
async fn reconnect_stops_after_disconnect() {
    let g = Gate::default();
    let f = failing();
    let mut o = opts(Some(f.spawn()));
    o.sleep = Some(g.sleep());
    let p = HostPool::new(vec![hr("a")], o);
    let l = p.link("a").unwrap();
    l.connect().await;
    tick().await;
    l.disconnect().await;
    g.release().await;
    tick().await;
    assert_eq!(g.waits(), vec![2000]);
    assert_eq!(count_m(&f), 1);
}

#[tokio::test(start_paused = true)]
async fn set_disconnects_a_removed_host_and_adds_a_new_one() {
    let f = FakeRunner::new();
    let p = HostPool::new(vec![h("a"), h("b")], opts(Some(f.spawn())));
    let a = p.link("a").unwrap();
    p.set(vec![h("b"), h("c")]).await;
    tick().await;
    assert!(a.want_down());
    assert_eq!(a.state(), LinkState::Down);
    assert!(f.cmds().iter().any(|c| c.iter().any(|x| x == "exit")));
    let ids: Vec<String> = p.all().iter().map(|l| l.host().id).collect();
    assert_eq!(ids, vec!["b", "c"]);
}

#[tokio::test(start_paused = true)]
async fn connect_auto_connects_only_auto_connect_hosts() {
    let f = up_runner();
    let a = Host {
        auto_connect: Some(true),
        ..h("a")
    };
    let p = HostPool::new(vec![a, h("b")], opts(Some(f.spawn())));
    p.connect_auto().await;
    assert_eq!(p.link("a").unwrap().state(), LinkState::Up);
    assert_eq!(p.link("b").unwrap().state(), LinkState::Down);
}

#[tokio::test(start_paused = true)]
async fn set_with_a_changed_profile_hands_the_reconnect_loop_to_the_new_link() {
    let g = Gate::default();
    let f = failing();
    let mut o = opts(Some(f.spawn()));
    o.sleep = Some(g.sleep());
    let p = HostPool::new(vec![hr("a")], o);
    p.link("a").unwrap().connect().await;
    tick().await;
    assert_eq!(g.waits(), vec![2000]);
    p.set(vec![Host {
        ssh: "a2".into(),
        ..hr("a")
    }])
    .await;
    tick().await;
    let before = count_m(&f);
    p.link("a").unwrap().connect().await;
    tick().await;
    assert_eq!(count_m(&f), before + 1);
    assert_eq!(g.waits(), vec![2000, 2000]);
    g.release().await;
    g.release().await;
    tick().await;
    assert!(count_m(&f) > before + 1);
}

#[tokio::test(start_paused = true)]
async fn tmux_pool_of_and_of_local_return_the_local_tmux_of_mac_the_remote_one() {
    let local: Arc<dyn TmuxApi> = Arc::new(Tmux::new("s"));
    let tp = TmuxPool::new(
        local.clone(),
        HostPool::new(vec![h("mac")], PoolOpts::new(1, "/tmp/ac-hp")),
    );
    assert!(Arc::ptr_eq(&tp.of(None).unwrap(), &local));
    assert!(Arc::ptr_eq(&tp.of(Some("local")).unwrap(), &local));
    let r = tp.of(Some("mac")).unwrap();
    assert!(!Arc::ptr_eq(&r, &local));
    assert!(Arc::ptr_eq(&tp.of(Some("mac")).unwrap(), &r));
    assert_eq!(r.attach_args("x")[0], "ssh");
    let e = tp.of(Some("nope")).err().expect("must fail");
    assert!(e.to_string().contains("unknown host nope"));
}

#[tokio::test(start_paused = true)]
async fn a_lost_master_failed_watch_check_starts_the_reconnect_loop() {
    let g = Gate::default();
    let fire: Fire = Arc::new(Mutex::new(None));
    let check_code = Arc::new(Mutex::new(0i32));
    let cc = check_code.clone();
    let spawn: Spawner = Arc::new(move |cmd: Vec<String>, _s, _m| {
        let r = if cmd.iter().any(|c| c == "-O") && cmd.iter().any(|c| c == "check") {
            ExecResult {
                out: String::new(),
                err: String::new(),
                code: *cc.lock().unwrap(),
            }
        } else {
            ExecResult {
                out: if cmd.iter().any(|c| c == "--") {
                    "ok\n".into()
                } else {
                    String::new()
                },
                err: String::new(),
                code: 0,
            }
        };
        let f: BoxFut<'static, ExecResult> = Box::pin(async move { r });
        f
    });
    let fire2 = fire.clone();
    let every: Every = Arc::new(move |f, _ms| {
        *fire2.lock().unwrap() = Some(f);
        let fire3 = fire2.clone();
        Box::new(move || {
            *fire3.lock().unwrap() = None;
        })
    });
    let mut o = opts(Some(spawn));
    o.sleep = Some(g.sleep());
    o.every = Some(every);
    let p = HostPool::new(vec![hr("a")], o);
    p.link("a").unwrap().connect().await;
    assert_eq!(p.link("a").unwrap().state(), LinkState::Up);
    *check_code.lock().unwrap() = 255;
    let f = fire.lock().unwrap().clone().expect("watch started");
    f();
    tick().await;
    assert_eq!(p.link("a").unwrap().state(), LinkState::Error);
    assert_eq!(g.waits(), vec![2000]);
}

#[tokio::test(start_paused = true)]
async fn set_a_colour_or_notes_change_keeps_the_up_link_and_updates_the_profile_in_place() {
    let f = up_runner();
    let mut o = opts(Some(f.spawn()));
    o.every = Some(noop_every());
    let p = HostPool::new(vec![h("a")], o);
    p.link("a").unwrap().connect().await;
    let l = p.link("a").unwrap();
    let serial = p.serial("a").unwrap();
    let n = f.cmds().len();
    let ids = Arc::new(Mutex::new(Vec::<PoolEvent>::new()));
    let i2 = ids.clone();
    p.on_state(Arc::new(move |e: &PoolEvent| {
        i2.lock().unwrap().push(e.clone())
    }));
    p.set(vec![Host {
        color: Some("#ff0000".into()),
        notes: Some("n".into()),
        name: "Renamed".into(),
        ..h("a")
    }])
    .await;
    assert_eq!(p.serial("a").unwrap(), serial);
    assert_eq!(l.state(), LinkState::Up);
    let host = l.host();
    assert_eq!(host.color.as_deref(), Some("#ff0000"));
    assert_eq!(host.notes.as_deref(), Some("n"));
    assert_eq!(host.name, "Renamed");
    assert_eq!(f.cmds().len(), n);
    assert_eq!(
        *ids.lock().unwrap(),
        vec![PoolEvent {
            id: "a".into(),
            profile: true
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn set_an_ssh_change_replaces_an_up_link_and_connects_the_new_one() {
    let f = up_runner();
    let mut o = opts(Some(f.spawn()));
    o.every = Some(noop_every());
    let p = HostPool::new(vec![h("a")], o);
    p.link("a").unwrap().connect().await;
    let old = p.link("a").unwrap();
    let old_serial = p.serial("a").unwrap();
    p.set(vec![Host {
        ssh: "a2".into(),
        ..h("a")
    }])
    .await;
    assert_ne!(p.serial("a").unwrap(), old_serial);
    assert_eq!(old.state(), LinkState::Down);
    assert_eq!(p.link("a").unwrap().state(), LinkState::Up);
    let last_m = f
        .cmds()
        .into_iter()
        .rfind(|c| c.iter().any(|x| x == "-M"))
        .unwrap();
    assert_eq!(last_m.last().unwrap(), "a2");
}

#[tokio::test(start_paused = true)]
async fn set_a_port_change_of_a_down_link_without_auto_connect_does_not_connect() {
    let f = up_runner();
    let p = HostPool::new(vec![h("a")], opts(Some(f.spawn())));
    p.set(vec![Host {
        port: Some(2222),
        ..h("a")
    }])
    .await;
    assert_eq!(p.link("a").unwrap().state(), LinkState::Down);
    assert!(!f.cmds().iter().any(|c| c.iter().any(|x| x == "-M")));
}
