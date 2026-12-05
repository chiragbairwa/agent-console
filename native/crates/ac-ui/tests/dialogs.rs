use ac_ui::dialogs::*;
use ac_ui::menus::REVIEWER_AGENTS;
use serde_json::json;

fn preview(v: serde_json::Value) -> Preview {
    Preview::from_json(&v)
}

fn ok_preview() -> Preview {
    preview(json!({
        "ahead": 1, "dirtyFiles": 2, "dirtyLines": 1, "repoFound": true,
        "checks": [
            { "id": "ssh", "ok": true, "text": "ssh ok" },
            { "id": "login", "ok": false, "warn": true, "text": "not logged in" }
        ],
        "agent": "claude"
    }))
}

#[test]
fn lines_use_singular_and_plural() {
    let l = preview_lines(&ok_preview());
    assert_eq!(l[0], "1 commit ahead");
    assert_eq!(l[1], "2 files · 1 line changed");
    assert_eq!(l[2], "Repo found");
    let p = preview(json!({ "ahead": 3, "dirtyFiles": 0, "repoFound": false }));
    let l = preview_lines(&p);
    assert_eq!(l[0], "3 commits ahead");
    assert_eq!(l[1], "No uncommitted changes");
    assert_eq!(l[2], "Repo not found");
}

#[test]
fn blockers() {
    assert!(send_blockers(&ok_preview()).is_empty());
    let p = preview(json!({ "repoFound": false, "repo": "app", "host": "box", "roots": [] }));
    assert_eq!(
        send_blockers(&p),
        ["app is not on box: the host has no repo folders. Add one in the host profile (Edit)."]
    );
    let p =
        preview(json!({ "repoFound": false, "repo": "app", "host": "box", "roots": ["/a", "/b"] }));
    assert_eq!(send_blockers(&p), ["app is not on box under /a, /b."]);
    let p = preview(json!({ "repoFound": false }));
    assert_eq!(send_blockers(&p), ["The repo is not on the host."]);
    // ssh blocks, login warns only, own agent blocks, other ids do not
    let p = preview(json!({ "repoFound": true, "agent": "codex", "checks": [
        { "id": "ssh", "ok": false, "text": "no ssh" },
        { "id": "codex", "ok": false, "text": "no codex" },
        { "id": "claude", "ok": false, "text": "no claude" },
        { "id": "login", "ok": false, "text": "no login" },
        { "id": "tmux", "ok": false, "warn": true, "text": "tmux old" }
    ] }));
    assert_eq!(send_blockers(&p), ["no ssh", "no codex"]);
}

#[test]
fn body_trims_and_drops_empty() {
    let mut f = SendForm::new();
    f.to = "h1".into();
    assert_eq!(
        send_body(&f),
        json!({ "to": "h1", "branch": true, "patch": false, "stopSource": true })
    );
    f.brief_on = true;
    f.brief = "  hello \n".into();
    f.folder_on = true;
    f.folder = "  ".into();
    f.patch = true;
    f.stop_source = false;
    assert_eq!(
        send_body(&f),
        json!({ "to": "h1", "branch": true, "patch": true, "stopSource": false, "brief": "hello" })
    );
    f.brief_on = false;
    f.folder = " dist ".into();
    assert_eq!(send_body(&f)["folder"], "dist");
    assert!(send_body(&f).get("brief").is_none());
}

#[test]
fn send_button_rules() {
    let p = ok_preview();
    assert!(send_enabled("h1", Some(&p), false, false));
    assert!(!send_enabled("", Some(&p), false, false));
    assert!(!send_enabled("h1", None, false, false));
    assert!(!send_enabled("h1", Some(&p), true, false));
    assert!(!send_enabled("h1", Some(&p), false, true));
    assert_eq!(send_why("", None), "Pick a host.");
    assert_eq!(send_why("h1", None), "");
    assert_eq!(send_why("h1", Some(&p)), "");
    let bad = preview(json!({ "repoFound": false }));
    assert_eq!(
        send_why("h1", Some(&bad)),
        "Cannot send: The repo is not on the host."
    );
    assert_eq!(send_label(true, "box"), "Sending…");
    assert_eq!(send_label(false, "box"), "Send and Start on box");
    assert_eq!(send_label(false, ""), "Send and Start on Host");
    assert_eq!(send_title("w1"), "Send w1 to another host");
}

#[test]
fn texts() {
    let c = |ok, warn| Check {
        id: "x".into(),
        ok,
        warn,
        text: String::new(),
    };
    assert_eq!(check_mark(&c(true, false)), "✓");
    assert_eq!(check_mark(&c(false, false)), "✗");
    assert_eq!(check_mark(&c(true, true)), "!");
    assert_eq!(host_meta("up", Some(12)), "● online · 12 ms");
    assert_eq!(host_meta("up", None), "● online");
    assert_eq!(host_meta("down", None), "offline");
    assert_eq!(host_meta("connecting", None), "connecting");
    let a = after_options("box");
    assert_eq!(
        a[0],
        (true, "Start a new worker on box and stop this one".into())
    );
    assert_eq!(
        a[1],
        (false, "Start a new worker on box and keep this one".into())
    );
}

#[test]
fn steps() {
    let ok = Ok(json!({ "steps": [
        { "name": "bundle", "ok": true, "text": "done" },
        { "name": "start", "ok": false, "text": "failed" }
    ] }));
    assert_eq!(
        send_steps(&ok),
        [
            (true, "bundle: done".to_string()),
            (false, "start: failed".to_string())
        ]
    );
    assert_eq!(
        send_steps(&Err("boom".into())),
        [(false, "check: boom".to_string())]
    );
    assert_eq!(
        send_steps(&Ok(json!({ "error": "bad" }))),
        [(false, "check: bad".to_string())]
    );
    assert_eq!(
        send_steps(&Ok(json!({}))),
        [(false, "check: The send failed.".to_string())]
    );
}

fn ext(pid: u32, ancestor: bool, known: bool) -> ExtSession {
    ExtSession {
        pid,
        name: "n".into(),
        cwd: "/home/me/code/app".into(),
        status: "busy".into(),
        started_at: 0.,
        ancestor,
        known,
    }
}

#[test]
fn import_rules() {
    let v = json!({ "sessions": [
        { "pid": 5, "sessionId": "s", "cwd": "/home/u/x", "name": "a", "status": "idle", "startedAt": 1000.0, "ancestor": true, "known": false },
        { "pid": 6, "cwd": "/srv", "name": "b", "status": "shell", "startedAt": 0, "ancestor": false, "known": true }
    ] });
    let s = parse_external(&v);
    assert_eq!(s.len(), 2);
    assert!(s[0].ancestor && s[1].known);
    assert_eq!(home_path("/home/me/code/app"), "~/code/app");
    assert_eq!(home_path("/home/me"), "~");
    assert_eq!(home_path("/srv/x"), "/srv/x");
    assert_eq!(ago(0., 5. * 60000.), "5 min");
    assert_eq!(ago(0., 120. * 60000.), "2 h");
    assert_eq!(
        session_meta(&ext(7, true, false), 3. * 60000.),
        "~/code/app · pid 7 · started 3 min ago · runs this console"
    );
    assert!(session_running("busy") && session_running("shell") && !session_running("idle"));
    assert!(adopt_disabled_reason(&ext(1, true, false)).is_some());
    assert!(adopt_disabled_reason(&ext(1, false, false)).is_none());
    assert_eq!(known_note(3, 3), None);
    assert_eq!(
        known_note(3, 1).unwrap(),
        "2 session(s) are on the canvas already."
    );
}

#[test]
fn import_buttons_and_calls() {
    use ImportMode::*;
    assert_eq!(import_label(&[Link, Skip], false), "Import");
    assert_eq!(
        import_label(&[Link, Adopt, Adopt], false),
        "Import (2 will be stopped in their tabs)"
    );
    assert_eq!(import_label(&[Adopt], true), "Importing…");
    let calls = import_calls(&[(5, Link), (6, Skip), (7, Adopt)]);
    assert_eq!(
        calls,
        [
            ("/api/external/5".to_string(), json!({ "mode": "link" })),
            ("/api/external/7".to_string(), json!({ "mode": "adopt" })),
        ]
    );
}

#[test]
fn seat_pickers() {
    let claude = REVIEWER_AGENTS[0];
    let codex = REVIEWER_AGENTS[1];
    assert_eq!(advisor_button_label("✻", "Claude"), "Advisor: ✻ Claude ▾");
    assert_eq!(seat_row_label(&claude, Some("claude")), "✻ Claude ✓");
    assert_eq!(seat_row_label(&codex, Some("claude")), "◎ Codex");
    assert_eq!(seat_armed_label(&codex), "Click Again to Switch to Codex");
    let adv = SeatKind::Advisor {
        current: Some("claude".into()),
    };
    assert_eq!(seat_click(&adv, "claude", None), SeatStep::Close);
    assert_eq!(seat_click(&adv, "codex", None), SeatStep::Arm);
    assert_eq!(seat_click(&adv, "codex", Some("claude")), SeatStep::Arm);
    assert_eq!(
        seat_click(&adv, "codex", Some("codex")),
        SeatStep::Call("/api/advisor".into(), json!({ "agent": "codex" }))
    );
    assert_eq!(
        seat_click(&SeatKind::Reviewer, "codex", None),
        SeatStep::Call("/api/reviewer".into(), json!({ "agent": "codex" }))
    );
}

/// Finding 4 of the phase 4 checks: the Advisor agent menu opens under its button.
#[test]
fn seat_anchor_puts_the_menu_under_the_click() {
    assert_eq!(seat_anchor(425., 88.), (413., 88.));
    assert_eq!(seat_anchor(5., 88.), (0., 88.));
}
