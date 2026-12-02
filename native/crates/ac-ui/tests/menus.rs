use ac_client::{Role, Status};
use ac_ui::menus::*;
use serde_json::json;

fn labels(v: &[Item]) -> Vec<&'static str> {
    v.iter().map(|i| i.label).collect()
}

#[test]
fn running_worker() {
    let m = node_menu(false, Role::Worker, Status::Running, false);
    assert_eq!(
        labels(&m),
        [
            "Focus Terminal",
            "Add to Selection",
            "Interrupt",
            "Stop",
            "Restart (Resume)",
            "Open in VS Code",
            "Remove Worker"
        ]
    );
    let last = m.last().unwrap();
    assert!(last.danger);
    assert_eq!(last.sure, Some("Click Again to Remove"));
}

#[test]
fn stopped_worker() {
    let m = node_menu(false, Role::Worker, Status::Stopped, false);
    assert_eq!(labels(&m)[3..5], ["Resume Last Session", "Start Fresh"]);
    assert!(!labels(&m).contains(&"Stop"));
}

#[test]
fn advisor_without_reviewer() {
    let m = node_menu(false, Role::Advisor, Status::Idle, false);
    assert_eq!(*labels(&m).last().unwrap(), "Add Reviewer…");
    assert!(!labels(&m).contains(&"Remove Worker"));
}

#[test]
fn advisor_with_reviewer() {
    let m = node_menu(false, Role::Advisor, Status::Idle, true);
    let l = labels(&m);
    assert_eq!(l[l.len() - 2..], ["Swap Roles", "Remove Reviewer"]);
    let swap = &m[m.len() - 2];
    assert!(!swap.danger);
    assert_eq!(swap.sure, Some("Click Again to Swap Roles"));
    assert!(m.last().unwrap().danger);
}

#[test]
fn reviewer() {
    let m = node_menu(false, Role::Reviewer, Status::Idle, true);
    let last = m.last().unwrap();
    assert_eq!(last.label, "Remove Reviewer");
    assert_eq!(last.sure, Some("Click Again to Remove Reviewer"));
}

#[test]
fn linked() {
    let m = node_menu(true, Role::Worker, Status::Running, false);
    assert_eq!(
        labels(&m),
        [
            "Move into Console",
            "Add to Selection",
            "Open in VS Code",
            "Unlink (Keeps It Running)"
        ]
    );
    assert_eq!(m[0].sure, Some("Click Again: Stops It in Its Tab"));
    assert!(m[3].danger);
    assert_eq!(caption(true, Some(42)), Some("Linked · pid 42".into()));
    assert_eq!(caption(false, Some(42)), None);
}

#[test]
fn labels_follow_state() {
    let m = node_menu(true, Role::Worker, Status::Running, false);
    assert_eq!(item_label(&m[0], false, false), "Move into Console");
    assert_eq!(
        item_label(&m[0], true, false),
        "Click Again: Stops It in Its Tab"
    );
    assert_eq!(item_label(&m[0], true, true), "Moving…");
}

#[test]
fn requests() {
    assert_eq!(
        request(Action::Interrupt, "w1", None),
        Some(("/api/workers/w1/interrupt".into(), json!({})))
    );
    assert_eq!(
        request(Action::Stop, "w1", None),
        Some(("/api/workers/w1/stop".into(), json!({})))
    );
    assert_eq!(
        request(Action::Resume, "w1", None),
        Some(("/api/workers/w1/restart".into(), json!({"resume": true})))
    );
    assert_eq!(
        request(Action::Fresh, "w1", None),
        Some(("/api/workers/w1/restart".into(), json!({"resume": false})))
    );
    assert_eq!(
        request(Action::Editor, "w1", None),
        Some(("/api/workers/w1/open-editor".into(), json!({})))
    );
    assert_eq!(
        request(Action::RemoveWorker, "w1", None),
        Some(("/api/workers/w1/remove".into(), json!({})))
    );
    assert_eq!(
        request(Action::Unlink, "w1", None),
        Some(("/api/workers/w1/remove".into(), json!({})))
    );
    assert_eq!(
        request(Action::RemoveReviewer, "r", None),
        Some(("/api/reviewer/remove".into(), json!({})))
    );
    assert_eq!(
        request(Action::Swap, "a", None),
        Some(("/api/reviewer/swap-roles".into(), json!({})))
    );
    assert_eq!(
        request(Action::Adopt, "w1", Some(77)),
        Some(("/api/external/77".into(), json!({"mode": "adopt"})))
    );
    assert_eq!(request(Action::Adopt, "w1", None), None);
    assert_eq!(request(Action::Focus, "w1", None), None);
    assert_eq!(request(Action::Select, "w1", None), None);
    assert_eq!(request(Action::AddReviewer, "a", None), None);
}

#[test]
fn reviewer_picker() {
    let ids: Vec<_> = REVIEWER_AGENTS.iter().map(|a| a.id).collect();
    assert_eq!(ids, ["claude", "codex"]);
    assert_eq!(
        add_reviewer_request("codex"),
        ("/api/reviewer".to_string(), json!({"agent": "codex"}))
    );
}
