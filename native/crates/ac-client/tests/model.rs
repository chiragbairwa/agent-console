use ac_client::model::{Changed, Console};
use ac_client::{Activity, Need, NeedKind, Snapshot, StateEvent};

fn read(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn snapshot() -> StateEvent {
    serde_json::from_str(&read("event-snapshot.json")).unwrap()
}

fn need(nid: &str, kind: NeedKind) -> Need {
    Need {
        nid: nid.into(),
        id: "w1".into(),
        kind,
        text: String::new(),
        created_at: 0.,
    }
}

/// The worker event of the fixture with a new name, so it differs from the snapshot.
fn renamed_worker() -> StateEvent {
    let mut ev: StateEvent = serde_json::from_str(&read("event-worker.json")).unwrap();
    if let StateEvent::Worker { worker } = &mut ev {
        worker.name = "renamed".into();
    }
    ev
}

#[test]
fn snapshot_replaces_all() {
    let mut c = Console::default();
    assert_eq!(c.apply(snapshot()), Changed::All);
    assert_eq!(c.workers.len(), 4);
    let mut s: Snapshot = serde_json::from_str(&read("snapshot.json")).unwrap();
    s.state.workers.truncate(1);
    assert_eq!(c.apply(StateEvent::Snapshot(s)), Changed::All);
    assert_eq!(c.workers.len(), 1);
}

#[test]
fn removed_deletes_worker_and_queue() {
    let mut c = Console::default();
    c.apply(snapshot());
    assert!(c.queued.contains_key("w1"));
    assert_eq!(
        c.apply(StateEvent::Removed { id: "w1".into() }),
        Changed::Removed("w1".into())
    );
    assert!(!c.workers.contains_key("w1"));
    assert!(!c.queued.contains_key("w1"));
}

#[test]
fn needs_order_guard_question_permission_waiting() {
    let mut c = Console::default();
    let needs = vec![
        need("a", NeedKind::Waiting),
        need("b", NeedKind::Guard),
        need("c", NeedKind::Permission),
        need("d", NeedKind::Question),
    ];
    assert_eq!(c.apply(StateEvent::Needs { needs }), Changed::Needs);
    let order: Vec<&str> = c.needs_sorted().iter().map(|n| n.nid.as_str()).collect();
    assert_eq!(order, vec!["b", "d", "c", "a"]);
}

#[test]
fn activity_keeps_last_200() {
    let mut c = Console::default();
    for i in 0..250 {
        c.apply(StateEvent::Activity {
            item: Activity {
                at: i as f64,
                text: format!("{i}"),
            },
        });
    }
    assert_eq!(c.activity.len(), 200);
    assert_eq!(c.activity.back().unwrap().text, "249");
}

#[test]
fn host_and_queued_and_worker_events() {
    let mut c = Console::default();
    c.apply(snapshot());
    let ev: StateEvent = serde_json::from_str(&read("event-host.json")).unwrap();
    assert_eq!(c.apply(ev), Changed::Other);
    assert_eq!(c.hosts["mac-mini"].latency_ms, Some(12));
    assert_eq!(
        c.apply(StateEvent::Queued {
            id: "w1".into(),
            count: 5
        }),
        Changed::Worker("w1".into())
    );
    assert_eq!(c.queued["w1"], 5);
    assert_eq!(c.apply(renamed_worker()), Changed::Worker("w1".into()));
    assert_eq!(c.workers["w1"].name, "renamed");
}

// Idle CPU rule 3: an event that changes nothing gives `Changed::None`, so the UI
// does not render again (same as the web fix "skip DOM writes that do not change").
#[test]
fn same_worker_twice_gives_none() {
    let mut c = Console::default();
    c.apply(snapshot());
    let ev = renamed_worker();
    assert_eq!(c.apply(ev.clone()), Changed::Worker("w1".into()));
    assert_eq!(c.apply(ev), Changed::None);
}

#[test]
fn same_links_needs_steps_queued_host_twice_give_none() {
    let mut c = Console::default();
    c.apply(snapshot());
    let links = StateEvent::Links {
        links: c.links.clone(),
        cut: c.cut.clone(),
    };
    assert_eq!(c.apply(links), Changed::None);
    let needs = StateEvent::Needs {
        needs: vec![need("n1", NeedKind::Question)],
    };
    assert_eq!(c.apply(needs.clone()), Changed::Needs);
    assert_eq!(c.apply(needs), Changed::None);
    let steps = StateEvent::Steps {
        id: "w1".into(),
        track: ac_client::steps::parse_track(&serde_json::json!({"steps": [1, 2]})).unwrap(),
    };
    assert_eq!(c.apply(steps.clone()), Changed::Steps("w1".into()));
    assert_eq!(c.apply(steps), Changed::None);
    let q = StateEvent::Queued {
        id: "w1".into(),
        count: 7,
    };
    assert_eq!(c.apply(q.clone()), Changed::Worker("w1".into()));
    assert_eq!(c.apply(q), Changed::None);
    let host: StateEvent = serde_json::from_str(&read("event-host.json")).unwrap();
    assert_eq!(c.apply(host.clone()), Changed::Other);
    assert_eq!(c.apply(host), Changed::None);
}
