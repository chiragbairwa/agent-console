use ac_core::version::{VERSION, version_label};

// Ruling: the TS test reads package.json and src/mcp.ts. The native app has its own version in
// the Cargo workspace, so the check compares VERSION with the Cargo package version instead.
#[test]
fn version_is_the_cargo_package_version() {
    assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    let parts: Vec<&str> = VERSION.split('.').collect();
    assert_eq!(parts.len(), 3);
    assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
}

#[test]
fn version_label_same_version_the_plain_version() {
    let l = version_label("0.6.0", Some("0.6.0"));
    assert_eq!(l.text, "v0.6.0");
    assert!(!l.stale);
    assert_eq!(l.title, "Agent Console v0.6.0");
}

#[test]
fn version_label_no_server_version_yet_the_page_version() {
    let l = version_label("0.6.0", None);
    assert_eq!(l.text, "v0.6.0");
    assert!(!l.stale);
}

#[test]
fn version_label_the_page_is_older_than_the_server_ask_for_a_reload() {
    let l = version_label("0.5.3", Some("0.6.0"));
    assert_eq!(l.text, "v0.5.3 · reload for v0.6.0");
    assert!(l.stale);
    assert_eq!(
        l.title,
        "This page is v0.5.3. The server is v0.6.0. Click to reload."
    );
}
