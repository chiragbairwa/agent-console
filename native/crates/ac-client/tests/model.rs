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
    let ev: StateEvent = serde_json::from_str(&read("event-worker.json")).unwrap();
    assert_eq!(c.apply(ev), Changed::Worker("w1".into()));
}
