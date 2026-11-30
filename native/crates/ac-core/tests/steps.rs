//! Port of `tests/steps.test.ts`.

use ac_core::steps::*;
use serde_json::{Value, json};

fn todos(items: &[(&str, &str)]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|(c, s)| json!({ "content": c, "status": s, "activeForm": format!("Doing {c}") }))
            .collect(),
    )
}

fn pairs(t: &StepTrack) -> Vec<(String, StepStatus)> {
    t.steps.iter().map(|s| (s.text.clone(), s.status)).collect()
}

fn p(text: &str, st: StepStatus) -> (String, StepStatus) {
    (text.to_string(), st)
}

// steps: TodoWrite

#[test]
fn the_first_list_replaces_prompt_steps_and_keeps_the_order() {
    let mut t = apply_prompt(&empty_track(), &json!("fix the bug"), 1.0);
    t = apply_todo_write(
        &t,
        &todos(&[
            ("Read", "completed"),
            ("Fix", "in_progress"),
            ("Test", "pending"),
        ]),
        10.0,
    );
    assert_eq!(t.source, Source::Todo);
    assert_eq!(
        pairs(&t),
        vec![
            p("Read", StepStatus::Completed),
            p("Fix", StepStatus::InProgress),
            p("Test", StepStatus::Pending)
        ]
    );
    assert_eq!(t.steps[1].started_at, Some(10.0));
    assert_eq!(t.steps[1].active.as_deref(), Some("Doing Fix"));
}

#[test]
fn a_later_list_keeps_the_start_time_of_a_matching_item_and_sets_the_end_time() {
    let mut t = apply_todo_write(
        &empty_track(),
        &todos(&[("Fix", "in_progress"), ("Test", "pending")]),
        10.0,
    );
    t = apply_todo_write(
        &t,
        &todos(&[("Fix", "completed"), ("Test", "in_progress")]),
        50.0,
    );
    assert_eq!(t.steps[0].status, StepStatus::Completed);
    assert_eq!(t.steps[0].started_at, Some(10.0));
    assert_eq!(t.steps[0].ended_at, Some(50.0));
    assert_eq!(t.steps[1].status, StepStatus::InProgress);
    assert_eq!(t.steps[1].started_at, Some(50.0));
    assert_eq!(t.steps[1].ended_at, None);
}

#[test]
fn a_bad_payload_changes_nothing() {
    let t = empty_track();
    assert_eq!(apply_todo_write(&t, &json!("nope"), 1.0), t);
}

// steps: TaskCreate / TaskUpdate

#[test]
fn the_id_comes_from_the_response_text() {
    assert_eq!(
        task_id_from(&json!("Task #7 created successfully: Fix")),
        Some("7".to_string())
    );
    assert_eq!(
        task_id_from(&json!({ "task": { "id": "12" } })),
        Some("12".to_string())
    );
    assert_eq!(task_id_from(&json!("")), None);
}

#[test]
fn create_start_finish_delete() {
    let mut t = apply_task_create(
        &empty_track(),
        &json!({ "subject": "Fix", "activeForm": "Fixing" }),
        &json!("Task #1 created successfully: Fix"),
    );
    t = apply_task_create(
        &t,
        &json!({ "subject": "Test" }),
        &json!("Task #2 created successfully: Test"),
    );
    t = apply_task_update(&t, &json!({ "taskId": "1", "status": "in_progress" }), 5.0);
    t = apply_task_update(&t, &json!({ "taskId": "1", "status": "completed" }), 9.0);
    assert_eq!(t.steps[0].key, "1");
    assert_eq!(t.steps[0].text, "Fix");
    assert_eq!(t.steps[0].status, StepStatus::Completed);
    assert_eq!(t.steps[0].started_at, Some(5.0));
    assert_eq!(t.steps[0].ended_at, Some(9.0));
    t = apply_task_update(&t, &json!({ "taskId": "2", "status": "deleted" }), 10.0);
    assert_eq!(
        t.steps.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
        vec!["1"]
    );
}

#[test]
fn an_unknown_task_id_changes_nothing() {
    let t = apply_task_create(
        &empty_track(),
        &json!({ "subject": "A" }),
        &json!("Task #1 created successfully"),
    );
    assert_eq!(
        apply_task_update(&t, &json!({ "taskId": "9", "status": "completed" }), 1.0),
        t
    );
}

#[test]
fn no_id_in_the_response_a_running_number() {
    let t = apply_task_create(
        &apply_task_create(&empty_track(), &json!({ "subject": "A" }), &json!({})),
        &json!({ "subject": "B" }),
        &json!({}),
    );
    assert_eq!(
        t.steps.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
        vec!["1", "2"]
    );
}

// steps: prompt fallback

#[test]
fn each_prompt_is_one_step_stop_finishes_it() {
    let mut t = apply_prompt(&empty_track(), &json!("first line\nsecond line"), 1.0);
    t = apply_prompt(&t, &json!("next"), 5.0);
    assert_eq!(
        pairs(&t),
        vec![
            p("first line", StepStatus::Completed),
            p("next", StepStatus::InProgress)
        ]
    );
    t = apply_stop(&t, 9.0);
    assert_eq!(t.steps[1].status, StepStatus::Completed);
    assert_eq!(t.steps[1].ended_at, Some(9.0));
}

#[test]
fn a_prompt_does_not_touch_a_checklist() {
    let t = apply_todo_write(&empty_track(), &todos(&[("A", "pending")]), 1.0);
    assert_eq!(apply_prompt(&t, &json!("x"), 2.0), t);
}

// steps: tool calls

#[test]
fn calls_go_to_the_running_step_and_close_on_post_tool_use() {
    let mut t = apply_todo_write(
        &empty_track(),
        &todos(&[("A", "completed"), ("B", "in_progress")]),
        1.0,
    );
    t = tool_start(&t, "Bash", &json!({ "command": "bun test" }), 2.0);
    assert_eq!(
        t.steps[1].tools,
        vec![ToolCall {
            at: 2.0,
            tool: "Bash".into(),
            detail: "bun test".into(),
            end: None
        }]
    );
    t = tool_end(&t, Some("Bash"), 3.0);
    assert_eq!(t.steps[1].tools[0].end, Some(3.0));
}

#[test]
fn checklist_tools_are_not_listed_as_calls() {
    let t = apply_todo_write(&empty_track(), &todos(&[("A", "in_progress")]), 1.0);
    assert_eq!(tool_start(&t, "TodoWrite", &json!({}), 2.0), t);
}

#[test]
fn calls_before_any_step_go_to_loose_the_list_is_capped() {
    let mut t = empty_track();
    for i in 0..(MAX_TOOLS + 5) {
        t = tool_start(
            &t,
            "Read",
            &json!({ "file_path": format!("/a/b/f{i}.ts") }),
            i as f64,
        );
    }
    assert_eq!(t.loose.len(), MAX_TOOLS);
    assert_eq!(t.loose.last().unwrap().detail, "b/f29.ts");
}

#[test]
fn stop_closes_open_calls() {
    let mut t = apply_todo_write(&empty_track(), &todos(&[("A", "in_progress")]), 1.0);
    t = apply_stop(
        &tool_start(&t, "Grep", &json!({ "pattern": "x" }), 2.0),
        7.0,
    );
    assert_eq!(t.steps[0].tools[0].end, Some(7.0));
    assert_eq!(t.steps[0].status, StepStatus::InProgress); // a checklist keeps its own state
}

#[test]
fn tool_detail_is_short_and_readable() {
    assert_eq!(
        tool_detail("Edit", &json!({ "file_path": "/x/y/src/app.ts" })),
        "src/app.ts"
    );
    assert_eq!(
        tool_detail("Grep", &json!({ "pattern": "foo", "path": "/r/src" })),
        "foo in r/src"
    );
    assert_eq!(
        tool_detail(
            "Bash",
            &json!({ "command": "ls", "description": "List files" })
        ),
        "ls — List files"
    );
    assert_eq!(tool_detail("mcp__x__y", &json!({ "q": "hello" })), "hello");
}
