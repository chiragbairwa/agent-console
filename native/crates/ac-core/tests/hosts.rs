use ac_core::hosts::{is_local, parse_ssh_config, validate_host};
use ac_core::types::Host;
use serde_json::json;

fn host(id: &str, name: &str, ssh: &str) -> Host {
    Host {
        id: id.into(),
        name: name.into(),
        group: None,
        labels: None,
        color: None,
        ssh: ssh.into(),
        port: None,
        identity_file: None,
        jump: None,
        roots: vec![],
        tunnel_port: None,
        auto_connect: None,
        reconnect: None,
        warn_sleep: None,
        notes: None,
    }
}

/// The Rust form of `toThrow(text)`: the error must contain the text.
fn throws(v: serde_json::Value, text: &str) {
    let e = validate_host(&v).expect_err("must fail").to_string();
    assert!(e.contains(text), "{e} does not contain {text}");
}

#[test]
fn validate_host_refuses_id_local() {
    throws(json!({"id":"local","name":"x","ssh":"a","roots":[]}), "id");
}
#[test]
fn validate_host_refuses_a_password_field() {
    throws(
        json!({"id":"m","name":"M","ssh":"a","roots":[],"password":"x"}),
        "password",
    );
}
#[test]
fn validate_host_refuses_a_private_key_field() {
    throws(
        json!({"id":"m","name":"M","ssh":"a","roots":[],"privateKey":"x"}),
        "privateKey",
    );
}
#[test]
fn validate_host_refuses_ssh_starting_with_dash() {
    throws(
        json!({"id":"m","name":"M","ssh":"-oProxyCommand=x","roots":[]}),
        "ssh",
    );
}
#[test]
fn validate_host_refuses_jump_and_identity_file_starting_with_dash() {
    throws(
        json!({"id":"m","name":"M","ssh":"a","roots":[],"jump":"-oX=y"}),
        "jump",
    );
    throws(
        json!({"id":"m","name":"M","ssh":"a","roots":[],"identityFile":"-x"}),
        "identityFile",
    );
}
#[test]
fn validate_host_refuses_a_bad_id_and_a_bad_roots_value() {
    throws(json!({"id":"Bad Id","name":"M","ssh":"a","roots":[]}), "id");
    throws(json!({"id":"m","name":"M","ssh":"a","roots":[1]}), "roots");
    throws(json!({"id":"m","name":"M","ssh":"","roots":[]}), "ssh");
}
#[test]
fn validate_host_keeps_known_fields_defaults_roots_and_drops_unknown_keys() {
    let h = validate_host(&json!({"id":"mac-1","name":"Mac","ssh":"mac","port":2222,"extra":1}))
        .unwrap();
    let mut want = host("mac-1", "Mac", "mac");
    want.port = Some(2222);
    assert_eq!(h, want);
}
#[test]
fn parse_ssh_config_reads_alias_host_name_user_port_identity_file_proxy_jump() {
    let r = parse_ssh_config(
        "Host macmini\n  HostName 192.168.2.182\n  User scaffplan\n  Port 2222\n  IdentityFile ~/.ssh/id_mac\nHost *\n  ServerAliveInterval 30\n",
    );
    let mut want = host("macmini", "macmini", "macmini");
    want.port = Some(2222);
    want.identity_file = Some("~/.ssh/id_mac".into());
    assert_eq!(r, vec![want]);
}
#[test]
fn parse_ssh_config_reads_proxy_jump_splits_aliases_and_skips_patterns() {
    let r = parse_ssh_config("# c\nHost A.b web?\n  ProxyJump=bastion\nHost !x\nHost two three\n");
    let ids: Vec<&str> = r.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["a-b", "two", "three"]);
    let mut want = host("a-b", "A.b", "A.b");
    want.jump = Some("bastion".into());
    assert_eq!(r[0], want);
}
#[test]
fn parse_ssh_config_skips_aliases_that_validate_host_would_refuse_and_dedupes_by_id() {
    let text = format!(
        "Host .dot _us -dash local {} ok OK\nHost ok2\n",
        "a".repeat(41)
    );
    let r = parse_ssh_config(&text);
    let ids: Vec<&str> = r.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["ok", "ok2"]);
    assert_eq!(r[0].ssh, "ok");
    for h in &r {
        validate_host(&serde_json::to_value(h).unwrap()).unwrap();
    }
}
#[test]
fn validate_host_refuses_a_colour_that_could_inject_css() {
    throws(
        json!({"id":"m","name":"M","ssh":"a","color":"red;background:url(x)"}),
        "color",
    );
    assert_eq!(
        validate_host(&json!({"id":"m","name":"M","ssh":"a","color":"#e0802b"}))
            .unwrap()
            .color
            .as_deref(),
        Some("#e0802b")
    );
    assert_eq!(
        validate_host(&json!({"id":"m","name":"M","ssh":"a","color":"orange"}))
            .unwrap()
            .color
            .as_deref(),
        Some("orange")
    );
}
#[test]
fn validate_host_refuses_a_root_that_does_not_start_with_slash_or_tilde() {
    throws(
        json!({"id":"m","name":"M","ssh":"a","roots":["-delete"]}),
        "roots",
    );
    throws(
        json!({"id":"m","name":"M","ssh":"a","roots":["code"]}),
        "roots",
    );
    let h =
        validate_host(&json!({"id":"m","name":"M","ssh":"a","roots":["/srv/code","~/code","~"]}))
            .unwrap();
    assert_eq!(h.roots, ["/srv/code", "~/code", "~"]);
}
#[test]
fn validate_host_refuses_the_id_import() {
    throws(json!({"id":"import","name":"I","ssh":"a","roots":[]}), "id");
    let ids: Vec<String> = parse_ssh_config("Host import ok\n")
        .into_iter()
        .map(|x| x.id)
        .collect();
    assert_eq!(ids, ["ok"]);
}
#[test]
fn is_local_test() {
    assert!(is_local(None));
    assert!(is_local(Some("local")));
    assert!(!is_local(Some("mac")));
}
