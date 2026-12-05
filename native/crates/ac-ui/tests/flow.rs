//! Tests of the pure Flow functions. Expected values come from reading `web/flow.ts`.

use ac_client::model::Console;
use ac_client::{Need, Worker};
use ac_ui::flow::*;
use ac_ui::kpis::*;
use serde_json::{Value, json};

fn worker(id: &str, role: &str, status: &str, task: &str) -> Worker {
    serde_json::from_value(json!({
        "id": id, "name": format!("name-{id}"), "role": role, "cwd": "/x", "repo": "r",
        "status": status, "task": task, "x": 0.0, "y": 0.0
    }))
    .unwrap()
}

fn need(id: &str, kind: &str, text: &str) -> Need {
    serde_json::from_value(json!({"nid": format!("n-{id}-{kind}"), "id": id, "kind": kind, "text": text, "createdAt": 1.0})).unwrap()
}

fn step(status: &str, text: &str) -> Value {
    json!({"key": text, "text": text, "status": status, "tools": []})
}

// ---------- time text ----------

#[test]
fn dur_seconds() {
    assert_eq!(dur(0.), "0 s");
    assert_eq!(dur(12_000.), "12 s");
    assert_eq!(dur(59_499.), "59 s");
    assert_eq!(dur(-5000.), "0 s");
}

#[test]
fn dur_minutes_round_half_up() {
    assert_eq!(dur(59_500.), "1 min"); // 60 s
    assert_eq!(dur(90_000.), "2 min"); // 1.5 rounds up
    assert_eq!(dur(600_000.), "10 min");
}

#[test]
fn dur_hours() {
    assert_eq!(dur(3_600_000.), "1 h 0 min");
    assert_eq!(dur(3_900_000.), "1 h 5 min");
    assert_eq!(dur(7_380_000.), "2 h 3 min");
}

#[test]
fn hhmm_with_offset() {
    assert_eq!(hhmm_off(0., 0), "00:00");
    assert_eq!(hhmm_off((13. * 3600. + 5. * 60.) * 1000., 0), "13:05");
    assert_eq!(hhmm_off(0., 19_800), "05:30");
    assert_eq!(hhmm_off(0., -3600), "23:00");
}

fn mk_step(started: Option<f64>, ended: Option<f64>) -> Step {
    parse_track(&json!({"steps": [{"text": "a", "status": "in_progress", "startedAt": started, "endedAt": ended}]}))
        .unwrap()
        .steps
        .remove(0)
}

#[test]
fn step_dur_rules() {
    assert_eq!(step_dur(&mk_step(None, None), 99_000.), "");
    // Start equals end: unknown start.
    assert_eq!(step_dur(&mk_step(Some(5000.), Some(5000.)), 99_000.), "");
    // Running: counts to now.
    assert_eq!(step_dur(&mk_step(Some(1000.), None), 61_000.), "1 min");
    // Finished: counts to the end.
    assert_eq!(
        step_dur(&mk_step(Some(1000.), Some(13_000.)), 99_000.),
        "12 s"
    );
}

// ---------- parse ----------

#[test]
fn parse_is_tolerant() {
    assert!(parse_track(&Value::Null).is_none());
    assert!(parse_track(&json!("x")).is_none());
    let t = parse_track(&json!({})).unwrap();
    assert_eq!(t.source, Source::Prompt);
    assert!(t.steps.is_empty() && t.loose.is_empty());
    let t = parse_track(&json!({"source": "chat", "steps": [{"text": "a"}, {"status": "bogus"}]}))
        .unwrap();
    assert_eq!(t.source, Source::Chat);
    assert_eq!(t.steps[0].status, StepStatus::Pending);
    assert_eq!(t.steps[1].status, StepStatus::Pending);
    assert!(t.steps[0].tools.is_empty());
}

#[test]
fn parse_full_step() {
    let t = parse_track(&json!({
        "source": "todo", "loose": [{"at": 1.0, "tool": "Bash", "detail": "ls"}],
        "steps": [{"key": "k", "text": "T", "active": "Running", "note": "ok", "status": "completed",
                   "startedAt": 10.0, "endedAt": 20.0,
                   "tools": [{"at": 11.0, "tool": "Read", "detail": "a/b", "end": 12.0}]}]
    }))
    .unwrap();
    let s = &t.steps[0];
    assert_eq!((s.key.as_str(), s.text.as_str()), ("k", "T"));
    assert_eq!(s.active.as_deref(), Some("Running"));
    assert_eq!(s.note.as_deref(), Some("ok"));
    assert_eq!((s.started_at, s.ended_at), (Some(10.), Some(20.)));
    assert_eq!(s.tools[0].end, Some(12.));
    assert_eq!(t.loose[0].end, None);
}

// ---------- state, marker, flow switch ----------

#[test]
fn state_and_marker() {
    let t = parse_track(
        &json!({"steps": [step("completed", "a"), step("in_progress", "b"), step("pending", "c")]}),
    )
    .unwrap();
    assert_eq!(step_state(&t.steps[0]), StepState::Done);
    assert_eq!(step_state(&t.steps[1]), StepState::Running);
    assert_eq!(step_state(&t.steps[2]), StepState::Next);
    assert_eq!(marker(&t.steps[0], 0, false), Marker::Done);
    assert_eq!(marker(&t.steps[1], 1, false), Marker::Cur(2));
    assert_eq!(marker(&t.steps[1], 1, true), Marker::Block);
    assert_eq!(marker(&t.steps[2], 2, true), Marker::Num(3));
    assert_eq!(Marker::Done.label(), "✓");
    assert_eq!(Marker::Block.label(), "!");
    assert_eq!(Marker::Num(3).label(), "3");
}

#[test]
fn is_flow_rules() {
    assert!(is_flow(None, true, false));
    assert!(!is_flow(None, false, false));
    assert!(is_flow(None, false, true)); // flipped box in terminal mode
    assert!(!is_flow(None, true, true)); // flipped box in flow mode
    assert!(is_flow(Some("tmux"), true, false));
    assert!(!is_flow(Some("linked"), true, false));
    assert!(!is_flow(Some("shell"), true, false));
    assert!(!is_flow(Some("shell"), false, true));
}

#[test]
fn blocked_rules() {
    let w = worker("a", "worker", "running", "");
    assert!(!is_blocked(&w, &[need("a", "waiting", "")]));
    assert!(is_blocked(&w, &[need("a", "permission", "")]));
    assert!(!is_blocked(&w, &[need("b", "question", "")]));
    assert!(is_blocked(&worker("a", "worker", "needs-you", ""), &[]));
}

// ---------- box model ----------

#[test]
fn model_reviewer_and_empty() {
    let r = worker("r", "reviewer", "idle", "");
    assert_eq!(
        worker_model(&r, None, &[], 0., 0),
        BoxModel::Reviewer {
            title: "Reviewer".into()
        }
    );
    let w = worker("a", "worker", "idle", "");
    assert_eq!(
        worker_model(&w, None, &[], 0., 0),
        BoxModel::Empty {
            title: "No steps yet".into()
        }
    );
    let w = worker("a", "worker", "idle", "Fix bug");
    let empty = json!({"source": "prompt", "steps": [], "loose": []});
    assert_eq!(
        worker_model(&w, parse_track(&empty).as_ref(), &[], 0., 0),
        BoxModel::Empty {
            title: "Fix bug".into()
        }
    );
}

#[test]
fn model_steps_rows_and_live() {
    let w = worker("a", "worker", "running", "");
    let tr = json!({"source": "prompt", "loose": [], "steps": [
        {"text": "one", "status": "completed", "startedAt": 0.0, "endedAt": 30_000.0, "note": "fine", "tools": []},
        {"text": "two", "status": "in_progress", "startedAt": 60_000.0, "active": "Testing",
         "tools": [{"at": 61_000.0, "tool": "Bash", "detail": "ls", "end": 62_000.0},
                   {"at": 63_000.0, "tool": "Read", "detail": "a/b"}]},
        {"text": "three", "status": "pending", "tools": []}]});
    let BoxModel::Steps {
        done,
        total,
        bar,
        rows,
        prompt_note,
    } = worker_model(&w, parse_track(&tr).as_ref(), &[], 120_000., 0)
    else {
        panic!()
    };
    assert_eq!((done, total, prompt_note), (1, 3, true));
    assert_eq!(bar, vec![BarCell::Done, BarCell::Current, BarCell::Todo]);
    assert_eq!(rows[0].dur, "30 s");
    assert_eq!(rows[0].note.as_deref(), Some("fine"));
    assert_eq!(rows[1].dur, "1 min"); // 60 s up to now
    assert_eq!(
        rows[1].live,
        Some(Live::Call {
            tool: "Read".into(),
            detail: "a/b".into()
        })
    );
    assert_eq!(rows[2].live, None);
    assert_eq!(rows[2].marker, Marker::Num(3));
}

#[test]
fn model_row_duration_of_done_step() {
    let w = worker("a", "worker", "running", "");
    let tr = json!({"steps": [{"text": "one", "status": "completed", "startedAt": 1000.0, "endedAt": 31_000.0, "tools": []}]});
    let BoxModel::Steps {
        rows, prompt_note, ..
    } = worker_model(&w, parse_track(&tr).as_ref(), &[], 0., 0)
    else {
        panic!()
    };
    assert_eq!(rows[0].dur, "30 s");
    assert!(prompt_note); // source missing: the prompt fallback
}

#[test]
fn model_live_text_and_blocked() {
    let w = worker("a", "worker", "running", "");
    let tr =
        json!({"source": "todo", "steps": [{"text": "x", "status": "in_progress", "tools": []}]});
    let BoxModel::Steps {
        rows, prompt_note, ..
    } = worker_model(&w, parse_track(&tr).as_ref(), &[], 0., 0)
    else {
        panic!()
    };
    assert_eq!(rows[0].live, Some(Live::Text("Working…".into())));
    assert!(!prompt_note);
    let n = [need("a", "permission", "p")];
    let BoxModel::Steps { rows, bar, .. } = worker_model(&w, parse_track(&tr).as_ref(), &n, 0., 0)
    else {
        panic!()
    };
    assert_eq!(rows[0].live, Some(Live::Waiting));
    assert_eq!(rows[0].marker, Marker::Block);
    assert_eq!(bar, vec![BarCell::Blocked]);
}

// ---------- hover card ----------

#[test]
fn card_texts() {
    let w = worker("a", "worker", "running", "");
    let tr = parse_track(&json!({"steps": [
        {"text": "go", "status": "in_progress", "startedAt": 3_600_000.0, "active": "Going", "note": "done it",
         "tools": [{"at": 3_660_000.0, "tool": "Bash", "detail": "ls", "end": 3_661_000.0},
                   {"at": 3_700_000.0, "tool": "Read", "detail": "x"}]},
        {"text": "later", "status": "pending", "tools": []},
        {"text": "empty", "status": "completed", "startedAt": 0.0, "endedAt": 60_000.0, "tools": []}]}))
    .unwrap();
    let c = step_card(&w, &tr, 0, false, 3_780_000., 0);
    assert_eq!(c.title, "Step 1 of 3: go");
    assert_eq!(c.sub, "name-a · 01:00 → now · 3 min");
    assert_eq!(c.active.as_deref(), Some("Going"));
    assert_eq!(c.result.as_deref(), Some("→ done it"));
    assert_eq!(c.caption, "Actions in this step");
    assert_eq!(c.calls.len(), 2);
    assert!(c.calls[0].done && !c.calls[1].done);
    assert_eq!(c.calls[0].time, "01:01");
    assert_eq!(c.note, None);
    let c = step_card(&w, &tr, 1, false, 0., 0);
    assert_eq!(c.sub, "name-a · Not started");
    assert_eq!(c.note.as_deref(), Some("Not started yet."));
    assert_eq!(c.marker, Marker::Num(2));
    let c = step_card(&w, &tr, 2, false, 0., 0);
    assert_eq!(c.sub, "name-a · 00:00 → 00:01 · 1 min");
    assert_eq!(c.note.as_deref(), Some("No tool calls in this step."));
    assert_eq!(c.active, None);
    assert_eq!(c.marker, Marker::Done);
}

#[test]
fn card_blocked_marker_and_cap_note() {
    let w = worker("a", "worker", "running", "");
    let tools: Vec<Value> = (0..25)
        .map(|i| json!({"at": i as f64, "tool": "T", "detail": "d", "end": 1.0}))
        .collect();
    let tr =
        parse_track(&json!({"steps": [{"text": "s", "status": "in_progress", "tools": tools}]}))
            .unwrap();
    let c = step_card(&w, &tr, 0, true, 0., 0);
    assert_eq!(c.marker, Marker::Block);
    assert_eq!(
        c.note.as_deref(),
        Some("Only the last 25 actions are kept.")
    );
    assert_eq!(c.calls.len(), 25);
}

// ---------- advisor box ----------

#[test]
fn advisor_events_newest_first_max_six() {
    let mut c = Console::default();
    for i in 0..8 {
        c.activity.push_back(
            serde_json::from_value(json!({"at": (i as f64) * 60_000.0, "text": format!("e{i}")}))
                .unwrap(),
        );
    }
    let BoxModel::Advisor { tiles, events } = advisor_model(&c, 0., 0) else {
        panic!()
    };
    assert_eq!(tiles.len(), 3);
    assert_eq!(events.len(), 6);
    assert_eq!(events[0], ("00:07".to_string(), "e7".to_string()));
    assert_eq!(events[5], ("00:02".to_string(), "e2".to_string()));
}

// ---------- KPIs ----------

fn sample() -> Console {
    let mut c = Console::default();
    for (id, role, st) in [
        ("a", "worker", "running"),
        ("b", "worker", "idle"),
        ("c", "worker", "running"),
        ("adv", "advisor", "running"),
    ] {
        c.workers.insert(id.into(), worker(id, role, st, ""));
    }
    c.steps.insert(
        "a".into(),
        parse_track(&json!({"source": "todo", "steps": [
        {"text": "s1", "status": "completed", "tools": []},
        {"text": "s2", "status": "in_progress", "startedAt": 400_000.0, "tools": []},
        {"text": "s3", "status": "pending", "tools": []}]}))
        .unwrap(),
    );
    c.steps.insert(
        "b".into(),
        parse_track(&json!({"source": "todo", "steps": [{"text": "only", "status": "completed", "tools": []}]})).unwrap(),
    );
    c.needs.push(need("a", "permission", "run rm"));
    c.needs.push(need("b", "waiting", "idle"));
    c
}

#[test]
fn kpi_values() {
    let k = kpi_data(&sample(), 1_000_000.);
    let keys: Vec<_> = k.iter().map(|x| x.key).collect();
    assert_eq!(keys, ["running", "steps", "needs", "longest", "done"]);
    let labels: Vec<_> = k.iter().map(|x| x.label).collect();
    assert_eq!(
        labels,
        [
            "Agents Running",
            "Steps Done",
            "Needs You",
            "Longest Step",
            "Finished"
        ]
    );
    assert_eq!(k[0].value, "2 / 3"); // the advisor is not counted
    assert_eq!(k[1].value, "2 / 4");
    assert_eq!(k[2].value, "1"); // "waiting" does not count
    assert!(k[2].warn && !k[0].warn);
    assert_eq!(k[3].value, "10 min");
    assert_eq!(k[3].sub, "name-a");
    assert_eq!(k[4].value, "1");
}

#[test]
fn kpi_empty_console() {
    let k = kpi_data(&Console::default(), 0.);
    assert_eq!(k[0].value, "0 / 0");
    assert_eq!(k[1].value, "0 / 0");
    assert_eq!(k[2].value, "0");
    assert!(!k[2].warn);
    assert_eq!(k[3].value, "—");
    assert_eq!(k[3].sub, "");
    assert_eq!(k[4].value, "0");
}

#[test]
fn kpi_longest_keeps_first_on_tie_and_picks_larger() {
    let mut c = sample();
    c.steps.insert("c".into(), parse_track(&json!({"steps": [{"text": "x", "status": "in_progress", "startedAt": 400_000.0, "tools": []}]})).unwrap());
    assert_eq!(kpi_data(&c, 1_000_000.)[3].sub, "name-a"); // a tie: the first stays
    c.steps.insert("c".into(), parse_track(&json!({"steps": [{"text": "x", "status": "in_progress", "startedAt": 100_000.0, "tools": []}]})).unwrap());
    let k = kpi_data(&c, 1_000_000.);
    assert_eq!(
        (k[3].value.as_str(), k[3].sub.as_str()),
        ("15 min", "name-c")
    );
}

#[test]
fn kpi_card_agents() {
    let KpiCard::Agents { rows } = kpi_card("running", &sample(), 1_000_000.) else {
        panic!()
    };
    assert_eq!(rows.len(), 3);
    assert_eq!(
        (rows[0].name.as_str(), rows[0].done, rows[0].total),
        ("name-a", 1, 3)
    );
    assert_eq!(
        rows[0].what,
        What::Step {
            text: "s2".into(),
            dur: "10 min".into()
        }
    );
    assert_eq!(rows[1].what, What::Status("idle".into()));
    assert_eq!((rows[2].done, rows[2].total), (0, 0));
    assert_eq!(rows[2].what, What::Status("running".into()));
    assert_eq!(AGENTS_SUB, "Current step of each agent");
    assert_eq!(status_text(ac_client::Status::NeedsYou), "needs-you");
}

#[test]
fn kpi_card_needs() {
    let KpiCard::Needs { rows } = kpi_card("needs", &sample(), 0.) else {
        panic!()
    };
    assert_eq!(rows, vec![("name-a".to_string(), "run rm".to_string())]);
    let mut c = Console::default();
    c.needs.push(need("zz", "question", "why"));
    let KpiCard::Needs { rows } = kpi_card("needs", &c, 0.) else {
        panic!()
    };
    assert_eq!(rows, vec![("zz".to_string(), "why".to_string())]); // unknown id: the id shows
    assert_eq!(NEEDS_EMPTY, "Nothing waits on you.");
    // Any other key gives the agent list, also when empty.
    assert_eq!(
        kpi_card("steps", &Console::default(), 0.),
        KpiCard::Agents { rows: vec![] }
    );
}

/// Finding 5 of the phase 4 checks: the hover card computes its time when it renders, so it
/// matches the row and not the render that built it.
#[test]
fn card_sub_at_uses_the_time_it_is_given() {
    let w = worker("a", "worker", "running", "");
    let tr = parse_track(&json!({"steps": [
        {"text": "go", "status": "in_progress", "startedAt": 3_600_000.0, "tools": []},
        {"text": "later", "status": "pending", "tools": []}]}))
    .unwrap();
    let c = step_card(&w, &tr, 0, false, 3_612_000., 0);
    assert_eq!(c.sub, "name-a · 01:00 → now · 12 s");
    assert_eq!(c.sub_at(3_623_000.), "name-a · 01:00 → now · 23 s");
    assert_eq!(
        step_card(&w, &tr, 1, false, 0., 0).sub_at(9e9),
        "name-a · Not started"
    );
}
