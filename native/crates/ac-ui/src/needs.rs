//! The Needs You panel: the requests of the web panel (`renderNeeds` in web/app.ts).

use ac_client::NeedKind;
use serde_json::{Value, json};

pub enum NeedAction {
    Allow,
    Deny,
    Answer(String),
}

/// The POST path and body for an action on a need.
pub fn need_action(nid: &str, a: NeedAction) -> (String, Value) {
    let body = match a {
        NeedAction::Allow => json!({ "decision": "allow" }),
        NeedAction::Deny => json!({ "decision": "deny" }),
        NeedAction::Answer(t) => json!({ "decision": "answer", "text": t.trim() }),
    };
    (format!("/api/needs/{nid}"), body)
}

/// An empty answer sends nothing.
pub fn answer_ok(text: &str) -> bool {
    !text.trim().is_empty()
}

/// The text after the worker name.
pub fn label(k: NeedKind) -> &'static str {
    match k {
        NeedKind::Guard => "asks to run",
        NeedKind::Question => "asks you",
        NeedKind::Permission => "needs permission",
        NeedKind::Waiting | NeedKind::Unknown => "is waiting",
    }
}
