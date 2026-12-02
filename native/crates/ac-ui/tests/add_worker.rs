use ac_ui::add_worker::*;
use serde_json::json;

fn agents() -> Vec<Agent> {
    parse_agents(&json!([
        {"id":"claude","label":"Claude","icon":"C","color":"#d97757","options":[
            {"key":"model","label":"Model","kind":"select","choices":["opus","sonnet"]},
            {"key":"effort","label":"Effort","kind":"select","choices":["low","high"],"default":"high"},
            {"key":"profile","label":"Profile","kind":"text","default":"dev"}]},
        {"id":"codex","label":"Codex","icon":"X","color":"teal","options":[]}
    ]))
}

#[test]
fn agents_and_options() {
    let a = agents();
    assert_eq!(a.len(), 2);
    let o = &a[0].options;
    assert!(o[0].select && !o[2].select);
    // No default: the first row is "Config default".
    assert_eq!(
        select_items(&o[0])[0],
        (String::new(), "Config default".to_string())
    );
    assert_eq!(initial_choice(&o[0]), 0);
    // A default: no extra row, and the default is chosen.
    assert_eq!(select_items(&o[1]).len(), 2);
    assert_eq!(initial_choice(&o[1]), 1);
    assert_eq!(initial_text(&o[2]), "dev");
    assert_eq!(opt_placeholder(&o[2]), "Profile (optional)");
    assert_eq!(start_label(Some(&a[0])), "Start Claude Worker");
    assert_eq!(start_label(None), "Start Worker");
}

#[test]
fn options_skip_empty_values() {
    let a = agents();
    let v = collect_options(&a[0].options, &["".into(), " high ".into(), "  ".into()]);
    assert_eq!(v, json!({"effort": "high"}));
}

#[test]
fn names_and_paths() {
    assert_eq!(base_name("/home/me/proj/"), "proj");
    assert_eq!(base_name("C:\\work\\app"), "app");
    assert_eq!(name_placeholder(""), "Name (optional)");
    assert_eq!(name_placeholder("/a/b"), "Name (default: b)");
    assert!(!show_base("  "));
    assert!(show_base("feat/x"));
    assert_eq!(repos_path("local"), "/api/repos?");
    assert_eq!(repos_path("h 1"), "/api/repos?host=h%201");
    assert_eq!(
        branches_path("/a b", "local"),
        "/api/branches?path=%2Fa%20b"
    );
    assert_eq!(branches_path("/a", "h1"), "/api/branches?path=%2Fa&host=h1");
    assert_eq!(dirs_path(None, false, "local"), "/api/dirs?");
    assert_eq!(
        dirs_path(Some("/x"), true, "h1"),
        "/api/dirs?path=%2Fx&hidden=1&host=h1"
    );
}

fn form() -> FormData {
    FormData {
        host: "local".into(),
        options: json!({}),
        ..Default::default()
    }
}

#[test]
fn body_needs_a_repo() {
    assert_eq!(build_body(&form()).unwrap_err(), PICK_REPO_ERROR);
}

#[test]
fn body_from_repo_select() {
    let f = FormData {
        repo_path: "/r/app".into(),
        repo_label: "app".into(),
        agent: "claude".into(),
        ..form()
    };
    assert_eq!(
        build_body(&f).unwrap(),
        json!({"name":"app","repo":"/r/app","agent":"claude","options":{}})
    );
}

#[test]
fn picked_folder_wins_and_names_the_worker() {
    let f = FormData {
        picked: "/h/me/site".into(),
        repo_path: "/r/app".into(),
        repo_label: "app".into(),
        branch: " feat ".into(),
        base: "main".into(),
        template: "t1".into(),
        host: "box".into(),
        options: json!({"model":"opus"}),
        ..form()
    };
    assert_eq!(
        build_body(&f).unwrap(),
        json!({"name":"site","repo":"/h/me/site","worktree":{"branch":"feat","base":"main"},
               "template":"t1","host":"box","options":{"model":"opus"}})
    );
    let g = FormData {
        name: " mine ".into(),
        base: "".into(),
        ..f
    };
    let b = build_body(&g).unwrap();
    assert_eq!(b["name"], "mine");
    assert_eq!(b["worktree"], json!({"branch":"feat"}));
}

#[test]
fn branches() {
    let b =
        parse_branches(&json!({"current":"main","local":["main","dev"],"remote":["origin/main"]}));
    assert_eq!(base_placeholder(Some(&b)), "From branch (default: main)");
    assert_eq!(base_placeholder(None), "From branch (default: current)");
    let e = parse_branches(&json!({"current":null,"local":[],"remote":[],"error":"x"}));
    assert_eq!(
        base_placeholder(Some(&e)),
        "Not a Git repository: no worktree"
    );
    let c = base_choices(&b);
    assert_eq!(
        c,
        vec![
            ("main".into(), "current"),
            ("dev".into(), "local"),
            ("origin/main".into(), "remote")
        ]
    );
    assert_eq!(
        filter_choices(&c, "DE", 8),
        vec![("dev".to_string(), "local")]
    );
    assert!(filter_choices(&c, "dev", 8).is_empty());
    assert_eq!(filter_choices(&c, "", 2).len(), 2);
}

#[test]
fn repos_hosts_colors() {
    let (r, t) = parse_repos(&json!({"repos":[{"name":"a","path":"/a"}],"templates":["x","y"]}));
    assert_eq!(
        r,
        vec![Repo {
            name: "a".into(),
            path: "/a".into()
        }]
    );
    assert_eq!(t, ["x", "y"]);
    let h = parse_hosts(
        &json!({"hosts":[{"id":"h1","name":"Box","state":"down","color":"#fff"},{"id":"h2","name":"B2","state":"up"}]}),
    );
    assert_eq!(h[0].color, Some(0xffffff));
    assert_eq!(host_title(&h[0]), "Box is down");
    assert_eq!(host_title(&h[1]), "B2");
    assert_eq!(host_color(&h[1]), 0x8a6ee0);
    assert_eq!(parse_color("#d97757"), Some(0xd97757));
    assert_eq!(parse_color("teal"), None);
}

#[test]
fn folder_list() {
    let d = parse_dirs(&json!({"path":"/h","parent":"/","dirs":[
        {"name":"b","path":"/h/b","git":false},{"name":"A","path":"/h/A","git":true}],
        "places":[{"name":"Desktop","path":"/h/Desktop"}]}));
    let mut rows = d.dirs.clone();
    sort_dirs(&mut rows);
    assert_eq!(rows[0].name, "A");
    assert_eq!(dir_label(&rows[0]), "📁 A ⎇ git");
    assert_eq!(dir_label(&rows[1]), "📁 b");
    assert_eq!(list_note(&d), None);
    assert_eq!(d.places[0].0, "Desktop");
    let e = parse_dirs(&json!({"path":"/x","parent":null,"dirs":[],"places":[],"error":"EACCES"}));
    assert_eq!(list_note(&e).unwrap(), "Cannot open this folder (EACCES).");
    let n = parse_dirs(&json!({"path":"/x","parent":"/","dirs":[],"places":[]}));
    assert_eq!(list_note(&n).unwrap(), "No sub-folders.");
    assert_eq!(crumb_text("", "local", None), "This computer");
    assert_eq!(crumb_text("", "h1", Some("Box")), "Box");
    assert_eq!(crumb_text("/p", "local", None), "/p");
}
