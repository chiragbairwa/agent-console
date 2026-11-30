use std::path::PathBuf;

use ac_client::{Endpoint, Snapshot, StateEvent, Worker};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(dir().join(name)).unwrap()
}

#[test]
fn every_fixture_parses() {
    let mut n = 0;
    for f in std::fs::read_dir(dir()).unwrap() {
        let name = f.unwrap().file_name().into_string().unwrap();
        if !name.starts_with("event-") {
            continue;
        }
        let ev: StateEvent =
            serde_json::from_str(&read(&name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_ne!(ev, StateEvent::Unknown, "{name} parsed as Unknown");
        n += 1;
    }
    assert_eq!(n, 10);
}

#[test]
fn snapshot_has_workers() {
    let s: Snapshot = serde_json::from_str(&read("snapshot.json")).unwrap();
    assert!(!s.state.workers.is_empty());
    assert_eq!(s.queued.get("w1"), Some(&2));
}

#[test]
fn unknown_field_is_ignored() {
    let w: Worker = serde_json::from_str(
        r#"{"id":"a","name":"a","role":"worker","cwd":"/","repo":"/","status":"idle","task":"","x":0,"y":0,"future":1}"#,
    )
    .unwrap();
    assert_eq!(w.id, "a");
}

#[test]
fn unknown_event_is_unknown() {
    let ev: StateEvent = serde_json::from_str(r#"{"t":"later","x":1}"#).unwrap();
    assert_eq!(ev, StateEvent::Unknown);
}

#[test]
fn endpoint_env_wins() {
    let tmp = std::env::temp_dir().join(format!("ac-ep-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("token"), "t\n").unwrap();
    std::fs::write(tmp.join("config.json"), r#"{"port":1234}"#).unwrap();
    // SAFETY: this is the only test in this binary that changes the environment.
    unsafe {
        std::env::set_var("AC_CONFIG_DIR", &tmp);
        std::env::set_var("AC_PORT", "9999");
    }
    let ep = Endpoint::from_env_and_config();
    assert_eq!(ep.base, "http://127.0.0.1:9999");
    assert_eq!(ep.token, "t");
    unsafe { std::env::remove_var("AC_PORT") };
    assert_eq!(
        Endpoint::from_env_and_config().base,
        "http://127.0.0.1:1234"
    );
    std::fs::remove_dir_all(&tmp).ok();
}
