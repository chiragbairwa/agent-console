//! Port of `tests/store.test.ts`. Each test uses its own temp dir.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use ac_core::steps::{Source, Step, StepStatus, StepTrack};
use ac_core::store::{Store, desktop_dir};
use ac_core::types::{Activity, By, Host, Link, State};
use serde_json::json;
use tempfile::TempDir;

fn setup() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    (dir, store)
}

fn write(dir: &TempDir, name: &str, v: &serde_json::Value) {
    std::fs::write(dir.path().join(name), v.to_string()).unwrap();
}

fn empty_state() -> State {
    State {
        workers: vec![],
        links: vec![],
        cut: vec![],
        activity: vec![],
        steps: None,
    }
}

// store

#[test]
fn load_config_returns_the_defaults_when_no_file_exists() {
    let (_d, store) = setup();
    let c = store.load_config();
    assert_eq!(c.port, 7878);
    assert_eq!(c.hook_timeout_sec, 590.0);
    assert_eq!(c.roots[0], desktop_dir()); // the Desktop: the same on every teammate's machine
    assert_eq!(c.advisor_cwd, c.roots[0]);
    assert!(c.guard_patterns.is_empty());
}

#[test]
fn load_config_reads_agents_and_default_worker_agent() {
    let (d, store) = setup();
    write(
        &d,
        "config.json",
        &json!({ "agents": { "codex": { "model": "m", "n": 3 } }, "defaultWorkerAgent": "codex" }),
    );
    let c = store.load_config();
    let mut codex = BTreeMap::new();
    codex.insert("model".to_string(), "m".to_string());
    let mut want = BTreeMap::new();
    want.insert("codex".to_string(), codex);
    assert_eq!(c.agents, Some(want));
    assert_eq!(c.default_worker_agent.as_deref(), Some("codex"));
    write(&d, "config.json", &json!({}));
    assert!(store.load_config().agents.is_none());
    assert!(store.load_config().default_worker_agent.is_none());
}

#[test]
fn load_config_merges_a_partial_file_over_the_defaults() {
    let (d, store) = setup();
    write(&d, "config.json", &json!({ "port": 9000, "roots": ["/r"] }));
    let c = store.load_config();
    assert_eq!(c.port, 9000);
    assert_eq!(c.advisor_cwd, "/r");
    assert_eq!(c.hook_timeout_sec, 590.0);
}

#[test]
fn load_config_keeps_a_fractional_hook_timeout_sec_review_16() {
    let (d, store) = setup();
    write(&d, "config.json", &json!({ "hookTimeoutSec": 2.5 }));
    assert_eq!(store.load_config().hook_timeout_sec, 2.5);
    write(&d, "config.json", &json!({ "hookTimeoutSec": 900 }));
    assert_eq!(store.load_config().hook_timeout_sec, 900.0);
    write(&d, "config.json", &json!({ "hookTimeoutSec": null }));
    assert_eq!(store.load_config().hook_timeout_sec, 590.0);
}

#[test]
fn get_token_is_stable_and_the_file_is_mode_0600() {
    let (_d, store) = setup();
    let a = store.get_token();
    assert!(a.len() == 64 && a.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    assert_eq!(store.get_token(), a);
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(_d.path().join("token"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn rotate_token_gives_a_new_token() {
    let (_d, store) = setup();
    let a = store.get_token();
    assert_ne!(store.rotate_token().unwrap(), a);
}

// Review #3: a failed write is an error, not a silent success.
#[test]
fn rotate_token_fails_when_the_token_cannot_be_written() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("not-a-folder");
    std::fs::write(&file, "x").unwrap();
    let store = Store::new(&file);
    assert!(store.rotate_token().is_err());
}

// Review #3: a rotated token file is 0600 also when the old file was 0644,
// and no temp file stays in the folder.
#[test]
fn rotate_token_writes_mode_0600_and_leaves_no_temp_file() {
    let (d, store) = setup();
    store.get_token();
    #[cfg(unix)]
    let p = d.path().join("token");
    #[cfg(unix)]
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    store.rotate_token().unwrap();
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let names: Vec<String> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, vec!["token".to_string()]);
}

// Review #3: processes that start together use the same token.
#[test]
fn get_token_from_many_threads_at_once_gives_one_token() {
    let (_d, store) = setup();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let (s, b) = (store.clone(), barrier.clone());
            std::thread::spawn(move || {
                b.wait();
                s.get_token()
            })
        })
        .collect();
    let toks: std::collections::HashSet<String> =
        hs.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(toks.len(), 1);
    assert_eq!(
        std::fs::read_to_string(store.token_path()).unwrap(),
        *toks.iter().next().unwrap()
    );
}

#[test]
fn save_state_then_load_state_round_trips() {
    let (_d, store) = setup();
    let s = State {
        links: vec![Link {
            a: "advisor".into(),
            b: "nova".into(),
            by: By::Advisor,
        }],
        cut: vec!["x~y".into()],
        activity: vec![Activity {
            at: 1.0,
            text: "hi".into(),
        }],
        ..empty_state()
    };
    store.save_state(&s);
    assert_eq!(store.load_state(), s);
}

#[test]
fn steps_survive_a_save_and_a_load() {
    let (_d, store) = setup();
    let mut steps = BTreeMap::new();
    steps.insert(
        "nova".to_string(),
        StepTrack {
            source: Source::Todo,
            loose: vec![],
            steps: vec![Step {
                key: "1".into(),
                text: "Fix".into(),
                active: None,
                note: None,
                status: StepStatus::InProgress,
                started_at: Some(5.0),
                ended_at: None,
                tools: vec![],
            }],
        },
    );
    let s = State {
        steps: Some(steps),
        ..empty_state()
    };
    store.save_state(&s);
    assert_eq!(store.load_state(), s);
}

#[test]
fn save_state_keeps_only_the_last_500_activity_items() {
    let (_d, store) = setup();
    let activity: Vec<Activity> = (0..600)
        .map(|i| Activity {
            at: i as f64,
            text: i.to_string(),
        })
        .collect();
    store.save_state(&State {
        activity,
        ..empty_state()
    });
    let got = store.load_state().activity;
    assert_eq!(got.len(), 500);
    assert_eq!(got[0].at, 100.0);
}

#[test]
fn a_corrupt_state_file_gives_an_empty_state_and_is_kept_aside() {
    let (d, store) = setup();
    std::fs::write(d.path().join("state.json"), "{not json").unwrap();
    assert_eq!(store.load_state(), empty_state());
    assert!(!d.path().join("state.json").exists());
    let names: Vec<String> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().any(|f| f.starts_with("state.json.bad-")));
}

#[test]
fn load_state_moves_claude_session_id_to_session_id() {
    let (d, store) = setup();
    write(
        &d,
        "state.json",
        &json!({ "workers": [{ "id": "a", "name": "A", "role": "worker", "cwd": "/r", "repo": "r",
            "status": "idle", "task": "", "x": 0, "y": 0, "claudeSessionId": "sess-9" }],
            "links": [], "cut": [], "activity": [] }),
    );
    let w = store.load_state().workers.remove(0);
    assert_eq!(w.session_id.as_deref(), Some("sess-9"));
    // The old key is gone: a save writes no `claudeSessionId`.
    store.save_state(&State {
        workers: vec![w.clone()],
        ..empty_state()
    });
    let text = std::fs::read_to_string(d.path().join("state.json")).unwrap();
    assert!(!text.contains("claudeSessionId"));
    assert!(w.agent.is_none());
}

#[test]
fn load_config_reads_advisor_agent() {
    let (d, store) = setup();
    write(&d, "config.json", &json!({ "advisorAgent": "codex" }));
    assert_eq!(store.load_config().advisor_agent.as_deref(), Some("codex"));
    write(&d, "config.json", &json!({ "advisorAgent": 5 }));
    assert!(store.load_config().advisor_agent.is_none());
}

// store hosts

#[test]
fn load_config_drops_an_invalid_host_and_keeps_a_valid_one() {
    let (d, store) = setup();
    write(
        &d,
        "config.json",
        &json!({ "hosts": [
            { "id": "mac", "name": "Mac", "ssh": "mac", "roots": [] },
            { "id": "local", "name": "Bad", "ssh": "x", "roots": [] },
        ] }),
    );
    let ids: Vec<String> = store
        .load_config()
        .hosts
        .unwrap()
        .into_iter()
        .map(|h| h.id)
        .collect();
    assert_eq!(ids, vec!["mac"]);
}

#[test]
fn save_hosts_keeps_port_and_roots_and_the_other_keys() {
    let (d, store) = setup();
    write(&d, "config.json", &json!({ "port": 9999 }));
    let h = Host {
        id: "mac".into(),
        name: "Mac".into(),
        group: None,
        labels: None,
        color: None,
        ssh: "mac".into(),
        port: Some(2222),
        identity_file: None,
        jump: None,
        roots: vec!["/a".into()],
        tunnel_port: None,
        auto_connect: None,
        reconnect: None,
        warn_sleep: None,
        notes: None,
    };
    store.save_hosts(std::slice::from_ref(&h)).unwrap();
    let c = store.load_config();
    assert_eq!(c.hosts, Some(vec![h]));
    assert_eq!(c.port, 9999);
}

// Review #5: Bun writes a non-finite position as null (JSON.stringify of
// Infinity). One such worker must not put the whole state file aside.
#[test]
fn load_state_reads_a_null_position_as_0_and_keeps_the_rest() {
    let (d, store) = setup();
    write(
        &d,
        "state.json",
        &json!({ "workers": [
            { "id": "a", "name": "A", "role": "worker", "cwd": "/r", "repo": "r",
              "status": "idle", "task": "", "x": null, "y": 40 },
            { "id": "b", "name": "B", "role": "worker", "cwd": "/r", "repo": "r",
              "status": "idle", "task": "", "x": 10, "y": null }],
            "links": [{ "a": "a", "b": "b", "by": "you" }], "cut": [], "activity": [] }),
    );
    let s = store.load_state();
    assert_eq!(s.workers.len(), 2);
    assert_eq!((s.workers[0].x, s.workers[0].y), (0.0, 40.0));
    assert_eq!((s.workers[1].x, s.workers[1].y), (10.0, 0.0));
    assert_eq!(s.links.len(), 1);
    assert!(d.path().join("state.json").exists());
}

/// Review #20: `AC_PORT` reads as JavaScript `Number`, and a config port never wraps.
#[test]
fn parse_port_accepts_the_number_forms_of_javascript_and_checks_the_range() {
    use ac_core::store::parse_port;
    assert_eq!(parse_port("8080"), Some(8080));
    assert_eq!(parse_port(" 8080 "), Some(8080));
    assert_eq!(parse_port("8080.0"), Some(8080));
    assert_eq!(parse_port("0x1F90"), Some(8080));
    assert_eq!(parse_port("1e3"), Some(1000));
    assert_eq!(parse_port(""), None);
    assert_eq!(parse_port("80.5"), None);
    assert_eq!(parse_port("70000"), None);
    assert_eq!(parse_port("-1"), None);
    assert_eq!(parse_port("abc"), None);
    assert_eq!(parse_port("inf"), None);
}

#[test]
fn load_config_does_not_wrap_a_port_out_of_range_review_20() {
    let (d, store) = setup();
    write(&d, "config.json", &json!({ "port": 70000 }));
    assert_eq!(store.load_config().port, 7878);
    write(&d, "config.json", &json!({ "port": 8080.0 }));
    assert_eq!(store.load_config().port, 8080);
}

// ---------- B6: a raw 0.7.0 config.json and state.json upgrade with no data loss ----------

const V070_CONFIG: &str = include_str!("v070_fixtures/config.json");
const V070_STATE: &str = include_str!("v070_fixtures/state.json");

/// Each number as an `f64`, so `40` and `40.0` compare equal (JavaScript has one number type).
fn as_floats(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Number(n) => json!(n.as_f64().unwrap()),
        Value::Array(a) => Value::Array(a.iter().map(as_floats).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, x)| (k.clone(), as_floats(x))).collect())
        }
        other => other.clone(),
    }
}

#[test]
fn a_v070_config_loads_with_every_key() {
    let (d, store) = setup();
    std::fs::write(d.path().join("config.json"), V070_CONFIG).unwrap();
    let c = store.load_config();
    assert_eq!(c.roots, ["/home/u/code", "/home/u/work"]);
    assert_eq!(c.port, 7979);
    assert_eq!(c.advisor_cwd, "/home/u/code");
    assert_eq!(c.guard_patterns, ["\\bnpm publish\\b", "(bad regex"]);
    assert_eq!(c.templates.len(), 2);
    assert_eq!(
        c.templates[0].permission_mode.as_deref(),
        Some("acceptEdits")
    );
    assert_eq!(c.templates[1].permission_mode, None);
    assert_eq!(c.hook_timeout_sec, 600.5);
    assert_eq!(c.advisor_digest_min, 2.5);
    assert_eq!(c.agents.as_ref().unwrap()["codex"]["reasoning"], "high");
    assert_eq!(c.default_worker_agent.as_deref(), Some("codex"));
    assert_eq!(c.advisor_agent.as_deref(), Some("claude"));
    let h = &c.hosts.as_ref().unwrap()[0];
    let raw: serde_json::Value = serde_json::from_str(V070_CONFIG).unwrap();
    assert_eq!(
        as_floats(&serde_json::to_value(h).unwrap()),
        as_floats(&raw["hosts"][0])
    );
}

#[test]
fn saving_hosts_keeps_every_other_v070_config_key() {
    let (d, store) = setup();
    std::fs::write(d.path().join("config.json"), V070_CONFIG).unwrap();
    let hosts = store.load_config().hosts.unwrap();
    store.save_hosts(&hosts).unwrap();
    let before: serde_json::Value = serde_json::from_str(V070_CONFIG).unwrap();
    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(d.path().join("config.json")).unwrap())
            .unwrap();
    assert_eq!(as_floats(&after), as_floats(&before));
}

#[test]
fn a_v070_state_loads_with_no_loss_and_saves_in_the_same_format() {
    let (d, store) = setup();
    std::fs::write(d.path().join("state.json"), V070_STATE).unwrap();
    let s = store.load_state();
    let names: Vec<String> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !names.iter().any(|n| n.contains(".bad-")),
        "the state was quarantined: {names:?}"
    );
    assert_eq!(s.workers.len(), 5);
    assert_eq!((s.links.len(), s.cut.len(), s.activity.len()), (2, 1, 2));
    assert_eq!(s.steps.as_ref().unwrap()["api-fix"].steps.len(), 3);
    store.save_state(&s);
    let before: serde_json::Value = serde_json::from_str(V070_STATE).unwrap();
    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(d.path().join("state.json")).unwrap())
            .unwrap();
    assert_eq!(as_floats(&after), as_floats(&before));
}
