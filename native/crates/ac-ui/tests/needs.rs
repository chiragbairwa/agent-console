use ac_client::NeedKind;
use ac_ui::needs::{NeedAction, answer_ok, label, need_action};
use serde_json::json;

#[test]
fn allow_body() {
    assert_eq!(
        need_action("n1", NeedAction::Allow),
        ("/api/needs/n1".to_string(), json!({"decision":"allow"}))
    );
}

#[test]
fn deny_body() {
    assert_eq!(
        need_action("n1", NeedAction::Deny).1,
        json!({"decision":"deny"})
    );
}

#[test]
fn answer_body_trims() {
    assert_eq!(
        need_action("n1", NeedAction::Answer("  yes ".into())).1,
        json!({"decision":"answer","text":"yes"})
    );
}

#[test]
fn empty_answer_sends_nothing() {
    assert!(!answer_ok("   "));
    assert!(answer_ok(" ok "));
}

#[test]
fn labels_match_the_web_panel() {
    assert_eq!(label(NeedKind::Guard), "asks to run");
    assert_eq!(label(NeedKind::Question), "asks you");
    assert_eq!(label(NeedKind::Permission), "needs permission");
    assert_eq!(label(NeedKind::Waiting), "is waiting");
}
