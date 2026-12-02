//! The items of the ⋯ More menu of a box. The same labels, order and API calls
//! as `nodeMenu` in `web/app.ts`.

use ac_client::{Role, Status};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Focus,
    Select,
    Interrupt,
    Stop,
    /// "Restart (Resume)" and "Resume Last Session": restart with `resume: true`.
    Resume,
    Fresh,
    Editor,
    Swap,
    RemoveReviewer,
    AddReviewer,
    RemoveWorker,
    /// Move into Console (a linked box).
    Adopt,
    Unlink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub action: Action,
    pub label: &'static str,
    pub danger: bool,
    /// The label after the first click, for an item that needs a second click.
    pub sure: Option<&'static str>,
}

const fn item(action: Action, label: &'static str) -> Item {
    Item {
        action,
        label,
        danger: false,
        sure: None,
    }
}

const fn danger(action: Action, label: &'static str, sure: &'static str) -> Item {
    Item {
        action,
        label,
        danger: true,
        sure: Some(sure),
    }
}

/// How long the Move into Console confirmation stays, in ms.
pub const SURE_MS: u128 = 5000;
/// The label of Move into Console after the second click.
pub const MOVING: &str = "Moving…";

/// The items of the menu of a box, in the order of the web menu.
pub fn node_menu(linked: bool, role: Role, status: Status, has_reviewer: bool) -> Vec<Item> {
    if linked {
        return vec![
            Item {
                sure: Some("Click Again: Stops It in Its Tab"),
                ..item(Action::Adopt, "Move into Console")
            },
            item(Action::Select, "Add to Selection"),
            item(Action::Editor, "Open in VS Code"),
            Item {
                danger: true,
                ..item(Action::Unlink, "Unlink (Keeps It Running)")
            },
        ];
    }
    let mut v = vec![
        item(Action::Focus, "Focus Terminal"),
        item(Action::Select, "Add to Selection"),
        item(Action::Interrupt, "Interrupt"),
    ];
    if status == Status::Stopped {
        v.push(item(Action::Resume, "Resume Last Session"));
        v.push(item(Action::Fresh, "Start Fresh"));
    } else {
        v.push(item(Action::Stop, "Stop"));
        v.push(item(Action::Resume, "Restart (Resume)"));
    }
    v.push(item(Action::Editor, "Open in VS Code"));
    let rm_rev = danger(
        Action::RemoveReviewer,
        "Remove Reviewer",
        "Click Again to Remove Reviewer",
    );
    match role {
        Role::Advisor if has_reviewer => {
            v.push(item(Action::Swap, "Swap Roles"));
            v.push(rm_rev);
            // Swap Roles needs a second click but is not red.
            let n = v.len();
            v[n - 2].sure = Some("Click Again to Swap Roles");
        }
        Role::Advisor => v.push(item(Action::AddReviewer, "Add Reviewer…")),
        Role::Reviewer => v.push(rm_rev),
        _ => v.push(danger(
            Action::RemoveWorker,
            "Remove Worker",
            "Click Again to Remove",
        )),
    }
    v
}

/// The caption line of the menu. Only a linked box has one.
pub fn caption(linked: bool, pid: Option<u32>) -> Option<String> {
    linked.then(|| match pid {
        Some(p) => format!("Linked · pid {p}"),
        None => "Linked · pid".to_string(),
    })
}

/// The label to show for an item.
pub fn item_label(it: &Item, armed: bool, moving: bool) -> &'static str {
    if moving && it.action == Action::Adopt {
        MOVING
    } else if armed {
        it.sure.unwrap_or(it.label)
    } else {
        it.label
    }
}

/// The server call of an action, or None when the app handles it itself
/// (Focus, Add to Selection, Add Reviewer…).
pub fn request(action: Action, id: &str, pid: Option<u32>) -> Option<(String, Value)> {
    let w = |a: &str| format!("/api/workers/{id}/{a}");
    Some(match action {
        Action::Focus | Action::Select | Action::AddReviewer => return None,
        Action::Interrupt => (w("interrupt"), json!({})),
        Action::Stop => (w("stop"), json!({})),
        Action::Resume => (w("restart"), json!({ "resume": true })),
        Action::Fresh => (w("restart"), json!({ "resume": false })),
        Action::Editor => (w("open-editor"), json!({})),
        Action::RemoveWorker | Action::Unlink => (w("remove"), json!({})),
        Action::RemoveReviewer => ("/api/reviewer/remove".into(), json!({})),
        Action::Swap => ("/api/reviewer/swap-roles".into(), json!({})),
        Action::Adopt => (
            format!("/api/external/{}", pid?),
            json!({ "mode": "adopt" }),
        ),
    })
}

/// An agent that can take the reviewer seat (`caps.advisor` in `src/agents`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentChoice {
    pub id: &'static str,
    pub icon: &'static str,
    pub label: &'static str,
}

/// The agents with `caps.advisor`, in API order.
pub const REVIEWER_AGENTS: [AgentChoice; 2] = [
    AgentChoice {
        id: "claude",
        icon: "✻",
        label: "Claude",
    },
    AgentChoice {
        id: "codex",
        icon: "◎",
        label: "Codex",
    },
];

/// The caption of the reviewer agent picker.
pub const REVIEWER_CAPTION: &str = "Reviewer Agent";

/// The call that adds a reviewer with the chosen agent.
pub fn add_reviewer_request(agent: &str) -> (String, Value) {
    ("/api/reviewer".into(), json!({ "agent": agent }))
}
