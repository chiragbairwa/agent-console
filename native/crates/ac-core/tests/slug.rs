use ac_core::slug::{resolve_name, slugify, unique_id};
use ac_core::types::{Role, Status, Worker};

fn w(id: &str, name: &str) -> Worker {
    Worker {
        id: id.into(),
        name: name.into(),
        role: Role::Worker,
        cwd: "/".into(),
        repo: "/".into(),
        branch: None,
        worktree: None,
        agent: None,
        session_id: None,
        last_sessions: None,
        options: None,
        status: Status::Idle,
        task: String::new(),
        x: 0.0,
        y: 0.0,
        last_user_input_at: None,
        w: None,
        h: None,
        kind: None,
        pid: None,
        host: None,
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn slugify_lowercases_and_joins_words_with_dashes() {
    assert_eq!(slugify("Web App"), "web-app");
    assert_eq!(slugify("  Nova!! 2 "), "nova-2");
}

#[test]
fn slugify_of_a_name_with_no_letters_falls_back_to_worker() {
    assert_eq!(slugify("!!!"), "worker");
}

#[test]
fn unique_id_adds_a_numeric_suffix_when_taken() {
    assert_eq!(unique_id("Nova", &s(&["nova"])), "nova-2");
    assert_eq!(unique_id("Nova", &s(&["nova", "nova-2"])), "nova-3");
    assert_eq!(unique_id("Atlas", &s(&["nova"])), "atlas");
}

#[test]
fn resolve_name_finds_a_worker_by_id_name_compact_name_or_unique_prefix() {
    let ws = vec![
        w("web-app", "Web App"),
        w("nova", "Nova"),
        w("advisor", "Advisor"),
    ];
    for q in ["web-app", "Web App", "webapp", "WEB"] {
        assert_eq!(resolve_name(q, &ws).map(|x| x.id.as_str()), Some("web-app"));
    }
    assert_eq!(
        resolve_name("@nova", &ws).map(|x| x.id.as_str()),
        Some("nova")
    );
}

#[test]
fn resolve_name_returns_none_for_an_ambiguous_prefix_or_no_match() {
    let ws = vec![w("nova", "Nova"), w("nova-2", "Nova 2")];
    assert!(resolve_name("sim", &ws).is_none());
    assert!(resolve_name("zzz", &ws).is_none());
}
