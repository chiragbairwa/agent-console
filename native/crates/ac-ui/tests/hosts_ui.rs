//! The pure rules of the Hosts screens (`web/hosts.ts`).

use ac_ui::hosts_ui::*;
use serde_json::{Value, json};

fn host(id: &str, name: &str, ssh: &str, group: &str, labels: &[&str], state: &str) -> HostInfo {
    let v = json!({
        "id": id, "name": name, "ssh": ssh, "group": group, "labels": labels,
        "roots": [], "state": state, "latencyMs": 12, "workers": 2
    });
    parse_hosts(&json!({ "hosts": [v] })).remove(0)
}

#[test]
fn colour_uses_a_safe_host_colour() {
    assert_eq!(host_color("a", Some("#9b51e0")), 0x9b51e0);
    assert_eq!(host_color("a", Some("#fff")), 0xffffff);
    assert_eq!(host_color("a", Some("red")), 0xff0000);
}

#[test]
fn colour_falls_back_to_the_palette_by_id() {
    // "a" = 97, 97 % 6 = 1.
    assert_eq!(host_color("a", None), 0x2b9fe0);
    assert_eq!(host_color("a", Some("")), 0x2b9fe0);
    // An unsafe colour is ignored.
    assert_eq!(host_color("a", Some("red; x")), 0x2b9fe0);
    // "ab" = 97 + 98 = 195, 195 % 6 = 3.
    assert_eq!(host_color("ab", None), 0xd6457a);
}

#[test]
fn safe_colour_rule() {
    assert!(is_safe_color("#abc"));
    assert!(is_safe_color("#aabbccdd"));
    assert!(!is_safe_color("#ab"));
    assert!(!is_safe_color("#ggg"));
    assert!(is_safe_color("rebeccapurple"));
    assert!(!is_safe_color("ab"));
    assert!(!is_safe_color("rgb(1,2,3)"));
}

#[test]
fn no_checks_text_by_state() {
    assert_eq!(
        no_checks_text("up"),
        "Connected. Use Run Doctor to check the host."
    );
    assert_eq!(no_checks_text("connecting"), "Connecting…");
    assert_eq!(
        no_checks_text("down"),
        "Not connected. Use Connect or Run Doctor."
    );
    assert_eq!(
        no_checks_text("error"),
        "Not connected. Use Connect or Run Doctor."
    );
}

#[test]
fn state_kinds_and_link() {
    assert_eq!(state_kind("up"), StateKind::Up);
    assert_eq!(state_kind("connecting"), StateKind::Connecting);
    assert_eq!(state_kind("error"), StateKind::Error);
    assert_eq!(state_kind("x"), StateKind::Down);
    assert!(link_is_on("up") && link_is_on("connecting"));
    assert!(!link_is_on("down") && !link_is_on("error"));
}

#[test]
fn check_marks_test_warn_first() {
    let c = |ok, warn| Check {
        id: "x".into(),
        ok,
        warn,
        text: "t".into(),
    };
    assert_eq!(check_mark(&c(true, true)), "!");
    assert_eq!(check_kind(&c(true, true)), CheckKind::Warn);
    assert_eq!(check_mark(&c(true, false)), "✓");
    assert_eq!(check_kind(&c(true, false)), CheckKind::Ok);
    assert_eq!(check_mark(&c(false, false)), "✗");
    assert_eq!(check_kind(&c(false, false)), CheckKind::Bad);
}

#[test]
fn parse_checks_reads_the_answer() {
    let v = json!([{ "id": "ssh", "ok": true, "text": "connected" }, { "id": "login", "ok": true, "warn": true, "text": "w" }]);
    let l = parse_checks(&v).unwrap();
    assert_eq!(l.len(), 2);
    assert!(l[1].warn && !l[0].warn);
    assert!(parse_checks(&json!({ "error": "x" })).is_none());
    assert_eq!(check_failed()[0].text, "The check failed to run.");
}

#[test]
fn rows_are_filtered_and_sorted() {
    let hs = vec![
        host("b", "Bravo", "b@x", "", &[], "down"),
        host("a", "Alpha", "a@x", "Lab", &["mac"], "up"),
        host("c", "Charlie", "c@x", "Lab", &["linux"], "down"),
        host("d", "Delta", "d@x", "Art", &[], "error"),
    ];
    let names: Vec<_> = host_rows(&hs, "").into_iter().map(|r| r.name).collect();
    // By group (empty last), then by name.
    assert_eq!(names, ["Delta", "Alpha", "Charlie", "Bravo"]);
    let r = host_rows(&hs, "  MAC ");
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].id, "a");
    assert_eq!(host_rows(&hs, "c@x")[0].name, "Charlie");
    assert!(host_rows(&hs, "zzz").is_empty());
    assert_eq!(host_rows(&hs, "")[1].workers, 2);
}

#[test]
fn empty_texts() {
    assert_eq!(empty_text(3), "No host matches the search.");
    assert_eq!(
        empty_text(0),
        "No hosts yet. Add one, or import your ~/.ssh/config."
    );
}

#[test]
fn slug_rules() {
    assert_eq!(slugify("Mac mini"), "mac-mini");
    assert_eq!(slugify("  --Mac__mini!! "), "mac-mini");
    assert_eq!(slugify("***"), "worker");
    assert_eq!(slugify(""), "worker");
}

#[test]
fn path_encoding() {
    assert_eq!(encode_component("mac-mini"), "mac-mini");
    assert_eq!(encode_component("a b/c"), "a%20b%2Fc");
}

#[test]
fn form_to_profile() {
    let f = HostForm {
        name: " Mac mini ".into(),
        group: "Lab".into(),
        color: "#9b51e0".into(),
        labels: "mac, worker,, ".into(),
        ssh: "me@10.0.0.5".into(),
        port: "2222".into(),
        identity_file: "~/.ssh/id".into(),
        roots: "~/code\n ~/work , ~/x\n\n".into(),
        tunnel_port: "abc".into(),
        reconnect: true,
        ..HostForm::default()
    };
    let p = profile_from_form(&f);
    assert_eq!(p["id"], "mac-mini");
    assert_eq!(p["name"], "Mac mini");
    assert_eq!(p["labels"], json!(["mac", "worker"]));
    assert_eq!(p["roots"], json!(["~/code", "~/work", "~/x"]));
    assert_eq!(p["port"], json!(2222));
    // A bad number and an empty text are left out.
    assert!(p.get("tunnelPort").is_none());
    assert!(p.get("jump").is_none());
    assert!(p.get("notes").is_none());
    assert_eq!(p["autoConnect"], false);
    assert_eq!(p["reconnect"], true);
    assert_eq!(p["warnSleep"], false);
    assert_eq!(p["identityFile"], "~/.ssh/id");
}

#[test]
fn form_keeps_the_id_of_an_edit() {
    let f = HostForm {
        id: "old-id".into(),
        name: "New Name".into(),
        ..HostForm::default()
    };
    assert_eq!(profile_from_form(&f)["id"], "old-id");
}

#[test]
fn form_from_profile_defaults() {
    let b = HostForm::blank();
    assert_eq!(b.color, SWATCHES[0]);
    assert!(b.reconnect && !b.auto_connect && !b.warn_sleep);
    let h = host("m", "Mini", "mini", "Lab", &["a", "b"], "up");
    let f = HostForm::from_profile(&h.profile, true);
    assert_eq!(f.id, "m");
    assert_eq!(f.labels, "a, b");
    assert!(f.reconnect);
    // A seed has no id.
    assert_eq!(HostForm::from_profile(&h.profile, false).id, "");
}

#[test]
fn state_fields_stay_out_of_the_profile() {
    let h = host("m", "Mini", "mini", "", &[], "up");
    for k in ["state", "latencyMs", "lastError", "workers"] {
        assert!(!h.profile.contains_key(k), "{k}");
    }
    assert_eq!(h.workers, 2);
    assert_eq!(h.latency_ms, Some(12));
}

#[test]
fn payload_for_a_new_host_goes_last() {
    let all = vec![host("a", "A", "a", "", &[], "up")];
    let p = json!({ "id": "b", "name": "B", "ssh": "b" });
    let body = hosts_payload(None, &all, &p).unwrap();
    let l = body["hosts"].as_array().unwrap();
    assert_eq!(l.len(), 2);
    assert_eq!(l[1]["id"], "b");
    assert!(l[0].get("state").is_none());
}

#[test]
fn payload_rejects_a_duplicate_id() {
    let all = vec![host("a", "A", "a", "", &[], "up")];
    let e = hosts_payload(None, &all, &json!({ "id": "a" })).unwrap_err();
    assert_eq!(e, "A host with the id \"a\" exists already.");
}

#[test]
fn payload_for_an_edit_keeps_the_order() {
    let all = vec![
        host("a", "A", "a", "", &[], "up"),
        host("b", "B", "b", "", &[], "up"),
    ];
    let p = json!({ "id": "a", "name": "A2", "ssh": "a" });
    let body = hosts_payload(Some("a"), &all, &p).unwrap();
    let l = body["hosts"].as_array().unwrap();
    assert_eq!(l.len(), 2);
    assert_eq!(l[0]["name"], "A2");
    assert_eq!(l[1]["id"], "b");
}

#[test]
fn imports_skip_known_hosts() {
    let all = vec![host("mini", "Mini", "mini.local", "", &[], "up")];
    let found = json!([
        { "name": "mini", "ssh": "mini" },
        { "name": "other", "ssh": "mini.local" },
        { "name": "Lab Box", "ssh": "lab", "port": 2200 },
        { "ssh": "x@y" },
        { "name": "no ssh" }
    ]);
    let fresh = fresh_imports(&found, &all);
    let ssh: Vec<_> = fresh.iter().map(|f| f["ssh"].as_str().unwrap()).collect();
    assert_eq!(ssh, ["lab", "x@y"]);
    assert_eq!(
        import_lines(&fresh[0]),
        ("Lab Box".into(), "lab:2200".into())
    );
    assert_eq!(import_lines(&fresh[1]), ("x@y".into(), "x@y".into()));
    assert!(fresh_imports(&Value::Null, &all).is_empty());
}

#[test]
fn save_error_text() {
    assert_eq!(save_error(""), "The host could not be saved.");
    assert_eq!(save_error("duplicate host id a"), "duplicate host id a");
}
