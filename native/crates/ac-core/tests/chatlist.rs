//! Port of `tests/chatlist.test.ts`.

use ac_core::chatlist::*;
use ac_core::steps::*;
use serde_json::json;
use std::io::Write;

// The shape seen in a real session on 2026-11-20: a full list first, then only the changed lines.
const FIRST: &str = "**Checklist**\n- [ ] 1. Count `.ts` files in `agent-console/src`\n- [ ] 2. Read `agent-console/package.json`\n- [ ] 3. List `tests` folder\n\nItem 1 start.";
const SECOND: &str =
    "- [x] 1. Count `.ts` files → **21**\n- [ ] 2. Read `agent-console/package.json`";

fn item(num: Option<&str>, text: &str, note: Option<&str>, status: StepStatus) -> ChatItem {
    ChatItem {
        num: num.map(Into::into),
        text: text.into(),
        note: note.map(Into::into),
        status,
    }
}

fn keys(t: &StepTrack) -> Vec<(String, StepStatus)> {
    t.steps.iter().map(|s| (s.key.clone(), s.status)).collect()
}

// ---- chat checklist: parse ----

#[test]
fn markers_numbers_notes_markdown_removed() {
    assert_eq!(
        parse_checklist(SECOND),
        vec![
            item(
                Some("1"),
                "Count .ts files",
                Some("21"),
                StepStatus::Completed
            ),
            item(
                Some("2"),
                "Read agent-console/package.json",
                None,
                StepStatus::Pending
            ),
        ]
    );
    let one = &parse_checklist("- [~] Fix the table")[0];
    assert_eq!(one.status, StepStatus::InProgress);
    assert_eq!(one.num, None);
}

#[test]
fn number_first_seen_in_a_real_session_parses_the_same() {
    assert_eq!(
        parse_checklist(
            "**Checklist**\n1. [ ] Count lines of `web/flow.ts`\n2. [x] List `web/` → 8 files"
        ),
        vec![
            item(
                Some("1"),
                "Count lines of web/flow.ts",
                None,
                StepStatus::Pending
            ),
            item(
                Some("2"),
                "List web/",
                Some("8 files"),
                StepStatus::Completed
            ),
        ]
    );
}

#[test]
fn lines_inside_a_code_block_are_not_a_checklist() {
    assert_eq!(
        parse_checklist("```md\n- [ ] example\n```\n- [x] real").len(),
        1
    );
}

// ---- chat checklist: merge ----

#[test]
fn a_full_list_then_changed_lines_by_number() {
    let mut t = apply_chat(&empty_track(), FIRST, 100.0);
    assert_eq!(t.source, Source::Chat);
    assert_eq!(
        keys(&t),
        vec![
            ("n1".into(), StepStatus::Pending),
            ("n2".into(), StepStatus::Pending),
            ("n3".into(), StepStatus::Pending)
        ]
    );
    t = mark_current(&t, 110.0);
    assert_eq!(t.steps[0].status, StepStatus::InProgress);
    assert_eq!(t.steps[0].started_at, Some(110.0));
    t = apply_chat(&t, SECOND, 150.0);
    assert_eq!(t.steps[0].text, "Count .ts files in agent-console/src");
    assert_eq!(t.steps[0].status, StepStatus::Completed);
    assert_eq!(t.steps[0].ended_at, Some(150.0));
    assert_eq!(t.steps[0].note.as_deref(), Some("21"));
    t = mark_current(&t, 151.0);
    assert_eq!(t.steps[1].status, StepStatus::InProgress);
    assert_eq!(t.steps[1].started_at, Some(151.0));
}

#[test]
fn items_with_no_number_match_by_their_words() {
    let mut t = apply_chat(
        &empty_track(),
        "- [ ] Fix the mobile navigation layout\n- [ ] Run the production build",
        1.0,
    );
    t = apply_chat(&t, "- [x] Fix the mobile navigation → done at 375px", 2.0);
    let st: Vec<StepStatus> = t.steps.iter().map(|s| s.status).collect();
    assert_eq!(st, vec![StepStatus::Completed, StepStatus::Pending]);
    assert_eq!(t.steps.len(), 2);
}

#[test]
fn a_new_list_for_a_new_task_replaces_the_old_one() {
    let mut t = apply_chat(&empty_track(), FIRST, 1.0);
    t = apply_chat(&t, "- [ ] Write the plan\n- [ ] Ask the user", 2.0);
    let texts: Vec<&str> = t.steps.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, vec!["Write the plan", "Ask the user"]);
}

#[test]
fn a_fresh_numbered_list_for_a_new_task_replaces_the_old_one_even_with_the_same_numbers() {
    let mut t = apply_chat(&empty_track(), FIRST, 1.0);
    t = apply_chat(&t, SECOND, 2.0);
    t = apply_chat(
        &t,
        "- [ ] 1. Grep exports in chatlist.ts\n- [ ] 2. Run sleep 90\n- [ ] 3. Say finished",
        3.0,
    );
    let got: Vec<(&str, StepStatus)> = t
        .steps
        .iter()
        .map(|s| (s.text.as_str(), s.status))
        .collect();
    assert_eq!(
        got,
        vec![
            ("Grep exports in chatlist.ts", StepStatus::Pending),
            ("Run sleep 90", StepStatus::Pending),
            ("Say finished", StepStatus::Pending)
        ]
    );
}

#[test]
fn repeating_the_same_open_list_does_not_reset_it() {
    let mut t = mark_current(&apply_chat(&empty_track(), FIRST, 1.0), 5.0);
    t = apply_chat(&t, FIRST, 9.0);
    assert_eq!(t.steps[0].status, StepStatus::Pending); // the list itself says open
    assert_eq!(t.steps.len(), 3);
}

#[test]
fn prompt_steps_give_way_their_tool_calls_are_kept_as_loose() {
    let mut t = tool_start(
        &apply_prompt(&empty_track(), &json!("go"), 1.0),
        "Read",
        &json!({"file_path": "/a/b"}),
        2.0,
    );
    t = apply_chat(&t, FIRST, 3.0);
    assert_eq!(t.steps.len(), 3);
    let tools: Vec<&str> = t.loose.iter().map(|c| c.tool.as_str()).collect();
    assert_eq!(tools, vec!["Read"]);
}

#[test]
fn a_tool_checklist_wins_over_chat_lines() {
    let t = apply_todo_write(
        &empty_track(),
        &json!([{"content": "A", "status": "pending"}]),
        1.0,
    );
    assert_eq!(apply_chat(&t, FIRST, 2.0), t);
}

#[test]
fn a_reply_with_no_checklist_changes_nothing() {
    let t = apply_chat(&empty_track(), FIRST, 1.0);
    assert_eq!(apply_chat(&t, "Just text.", 2.0), t);
}

// ---- chat checklist: late replies ----

#[test]
fn a_call_that_started_after_its_step_ended_moves_to_the_running_step() {
    let mut t = mark_current(&apply_chat(&empty_track(), FIRST, 100.0), 100.0);
    t = tool_start(&t, "Bash", &json!({"command": "rg --files"}), 110.0); // step 1
    t = tool_start(&t, "Read", &json!({"file_path": "/a/package.json"}), 130.0); // really step 2: the reply below came first
    t = apply_chat(&t, "- [x] 1. Count → 21", 120.0);
    t = rehome(&mark_current(&t, 140.0));
    let names = |i: usize| {
        t.steps[i]
            .tools
            .iter()
            .map(|c| c.tool.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(0), vec!["Bash"]);
    assert_eq!(t.steps[1].status, StepStatus::InProgress);
    assert_eq!(t.steps[1].started_at, Some(130.0));
    assert_eq!(names(1), vec!["Read"]);
}

#[test]
fn nothing_to_move_same_track() {
    let t = mark_current(&apply_chat(&empty_track(), FIRST, 1.0), 2.0);
    assert_eq!(rehome(&t), t);
}

// ---- chat checklist: transcript ----

fn line(o: serde_json::Value) -> String {
    format!("{o}\n")
}

fn asst(text: &str) -> String {
    line(
        json!({"type": "assistant", "timestamp": "2026-11-20T10:00:00Z",
        "message": {"content": [{"type": "text", "text": text}, {"type": "tool_use", "name": "Bash"}]}}),
    )
}

fn split(s: &str) -> Vec<String> {
    s.split('\n').map(String::from).collect()
}

#[test]
fn only_assistant_text_of_the_main_thread() {
    let lines = [
        asst("hi"),
        line(json!({"type": "user", "message": {"content": "x"}})),
        line(
            json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "sub"}]}}),
        ),
        "not json".to_string(),
    ];
    // 2026-11-20T10:00:00Z in milliseconds
    assert_eq!(
        assistant_texts(&split(&lines.concat())),
        vec![TranscriptText {
            text: "hi".into(),
            at: 1_795_168_800_000.0
        }]
    );
}

#[test]
fn reads_only_new_complete_lines() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("t.jsonl");
    std::fs::write(&f, asst("one")).unwrap();
    let (lines, off) = read_new_lines(&f, 0);
    assert_eq!(lines.len(), 1);
    let mut h = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
    write!(h, "{}{{\"half\":", asst("two")).unwrap();
    let (lines, off) = read_new_lines(&f, off);
    let texts: Vec<String> = assistant_texts(&lines)
        .into_iter()
        .map(|x| x.text)
        .collect();
    assert_eq!(texts, vec!["two"]);
    writeln!(h, "1}}").unwrap();
    assert_eq!(read_new_lines(&f, off).0, vec!["{\"half\":1}"]);
    assert_eq!(
        read_new_lines(&f.join("missing"), 5),
        (Vec::<String>::new(), 5)
    );
}
