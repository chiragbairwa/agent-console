//! Port of `src/chatlist.ts`: checklists that the agent writes as Markdown in its chat replies.
//!   - [ ] 1. Read the code        - [x] 1. Read the code → 21 files        - [~] 2. Fix (blocked)
//!
//! A later reply often repeats only the lines that changed, so lines merge into the list.

use crate::steps::{Source, Step, StepStatus, StepTrack, ToolCall};
use regex::Regex;
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub struct ChatItem {
    pub num: Option<String>,
    pub text: String,
    pub note: Option<String>,
    pub status: StepStatus,
}

fn re(cell: &'static OnceLock<Regex>, src: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(src).unwrap())
}

fn line_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^\s*[-*+]\s+\[([ xX~])\]\s+(.+?)\s*$")
}

/// "1. [x] text": the number comes before the box.
fn num_first_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^\s*(\d+)[.)]\s+\[([ xX~])\]\s+(.+?)\s*$")
}

fn num_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^(\d+)[.)]\s+")
}

fn fence_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^\s*(```|~~~)")
}

fn arrow_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\s+(?:→|->|—)\s+")
}

fn plain(s: &str) -> String {
    let t = s.replace("**", "").replace("__", "").replace('`', "");
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn words(s: &str) -> Vec<String> {
    let t: String = plain(s)
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == ' ' {
                c
            } else {
                ' '
            }
        })
        .collect();
    t.split(' ')
        .filter(|w| w.chars().count() > 1)
        .map(String::from)
        .collect()
}

/// The first `n` characters (the TypeScript code counts UTF-16 units).
fn cut(s: String, n: usize) -> String {
    if s.chars().count() <= n {
        s
    } else {
        s.chars().take(n).collect()
    }
}

/// The checklist lines of one reply, outside code blocks.
pub fn parse_checklist(text: &str) -> Vec<ChatItem> {
    let mut out = Vec::new();
    let mut fence = false;
    for line in text.split('\n') {
        if fence_re().is_match(line) {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let (num, mark, body): (Option<String>, String, String);
        if let Some(nf) = num_first_re().captures(line) {
            num = Some(nf[1].to_string());
            mark = nf[2].to_string();
            body = nf[3].to_string();
        } else if let Some(m) = line_re().captures(line) {
            mark = m[1].to_string();
            let b = m[2].to_string();
            if let Some(n) = num_re().captures(&b) {
                num = Some(n[1].to_string());
                body = b[n.get(0).unwrap().end()..].to_string();
            } else {
                num = None;
                body = b;
            }
        } else {
            continue;
        }
        let mut parts = arrow_re().split(&body);
        let head = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        let status = match mark.as_str() {
            " " => StepStatus::Pending,
            "~" => StepStatus::InProgress,
            _ => StepStatus::Completed,
        };
        out.push(ChatItem {
            num,
            text: cut(plain(head), 200),
            note: if rest.is_empty() {
                None
            } else {
                Some(cut(plain(&rest.join(" → ")), 160))
            },
            status,
        });
    }
    out
}

/// Same first word and most of the words.
fn similar(text_a: &str, text_b: &str) -> bool {
    let a = words(text_a);
    let b = words(text_b);
    if a.is_empty() || b.is_empty() || a[0] != b[0] {
        return false;
    }
    let shared = b.iter().filter(|w| a.contains(w)).count();
    shared as f64 / a.len().min(b.len()) as f64 >= 0.5
}

/// Same item: same number, or (with no numbers) similar words.
fn same_item(s: &Step, it: &ChatItem) -> bool {
    if let Some(n) = &it.num {
        if s.key == format!("n{n}") {
            return true;
        }
        if s.key.starts_with('n') {
            return false;
        }
    }
    similar(&s.text, &it.text)
}

fn move_step(s: &Step, next: StepStatus, at: f64) -> Step {
    if s.status == next {
        return s.clone();
    }
    let mut o = s.clone();
    o.status = next;
    match next {
        StepStatus::InProgress => {
            o.started_at.get_or_insert(at);
            o.ended_at = None;
        }
        StepStatus::Completed => {
            o.started_at.get_or_insert(at);
            o.ended_at = Some(at);
        }
        StepStatus::Pending => {
            o.started_at = None;
            o.ended_at = None;
        }
    }
    o
}

fn last_n<T: Clone>(v: Vec<T>, n: usize) -> Vec<T> {
    let skip = v.len().saturating_sub(n);
    v.into_iter().skip(skip).collect()
}

/// Merge one reply into the track. A tool checklist (TodoWrite / Task*) wins over chat lines.
pub fn apply_chat(t: &StepTrack, text: &str, at: f64) -> StepTrack {
    if t.source == Source::Todo {
        return t.clone();
    }
    let items = parse_checklist(text);
    if items.is_empty() {
        return t.clone();
    }
    let mut steps: Vec<Step> = if t.source == Source::Chat {
        t.steps.clone()
    } else {
        Vec::new()
    };
    let mut loose = t.loose.clone();
    if t.source != Source::Chat {
        // Prompt steps give way.
        loose.extend(t.steps.iter().flat_map(|s| s.tools.iter().cloned()));
        loose = last_n(loose, 25);
    }

    // A new task replaces the old list: two or more lines that are mostly unknown, or a fresh
    // all-open list whose words differ (numbers restart at 1 for each task, so they prove nothing).
    let n = items.len();
    let known = items
        .iter()
        .filter(|it| steps.iter().any(|s| same_item(s, it)))
        .count();
    let same_words = items
        .iter()
        .filter(|it| steps.iter().any(|s| similar(&s.text, &it.text)))
        .count();
    let fresh = items.iter().all(|it| it.status == StepStatus::Pending)
        && (same_words as f64) < n as f64 / 2.0;
    if n >= 2 && ((known as f64) < n as f64 / 2.0 || fresh) {
        steps.clear();
    }

    for it in &items {
        match steps.iter().position(|s| same_item(s, it)) {
            None => {
                let key = match &it.num {
                    Some(num) => format!("n{num}"),
                    None => format!("c{}", steps.len() + 1),
                };
                let base = Step {
                    key,
                    text: it.text.clone(),
                    active: None,
                    note: it.note.clone(),
                    status: StepStatus::Pending,
                    started_at: None,
                    ended_at: None,
                    tools: Vec::new(),
                };
                steps.push(move_step(&base, it.status, at));
            }
            Some(i) => {
                let mut s = move_step(&steps[i], it.status, at);
                if it.note.is_some() {
                    s.note = it.note.clone();
                }
                steps[i] = s;
            }
        }
    }
    StepTrack {
        source: Source::Chat,
        steps: last_n(steps, 40),
        loose,
    }
}

/// While the agent works, the first open item is the running one.
pub fn mark_current(t: &StepTrack, at: f64) -> StepTrack {
    if t.source != Source::Chat || t.steps.iter().any(|s| s.status == StepStatus::InProgress) {
        return t.clone();
    }
    let Some(i) = t.steps.iter().position(|s| s.status == StepStatus::Pending) else {
        return t.clone();
    };
    let mut steps = t.steps.clone();
    steps[i] = move_step(&steps[i], StepStatus::InProgress, at);
    StepTrack { steps, ..t.clone() }
}

/// A reply reaches the transcript after the next tool call has started, so that call lands on
/// the step that just finished. Move calls that started after a step ended to the running step.
pub fn rehome(t: &StepTrack) -> StepTrack {
    if t.source != Source::Chat {
        return t.clone();
    }
    let Some(cur) = t
        .steps
        .iter()
        .position(|s| s.status == StepStatus::InProgress)
    else {
        return t.clone();
    };
    let mut moved: Vec<ToolCall> = Vec::new();
    for (i, s) in t.steps.iter().enumerate() {
        if i != cur
            && s.status == StepStatus::Completed
            && let Some(end) = s.ended_at
        {
            moved.extend(s.tools.iter().filter(|c| c.at > end).cloned());
        }
    }
    if moved.is_empty() {
        return t.clone();
    }
    let steps = t
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            if i == cur {
                let mut tools: Vec<ToolCall> = moved
                    .iter()
                    .cloned()
                    .chain(s.tools.iter().cloned())
                    .collect();
                tools.sort_by(|a, b| a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal));
                let tools = last_n(tools, 25);
                let first = tools.first().map(|c| c.at).unwrap_or(f64::INFINITY);
                let started = s.started_at.unwrap_or(f64::INFINITY).min(first);
                Step {
                    tools,
                    started_at: Some(started),
                    ..s.clone()
                }
            } else if s.status == StepStatus::Completed && s.ended_at.is_some() {
                let end = s.ended_at.unwrap();
                Step {
                    tools: s.tools.iter().filter(|c| c.at <= end).cloned().collect(),
                    ..s.clone()
                }
            } else {
                s.clone()
            }
        })
        .collect();
    StepTrack { steps, ..t.clone() }
}

// ---------- reading the transcript ----------

#[derive(Clone, Debug, PartialEq)]
pub struct TranscriptText {
    pub text: String,
    pub at: f64,
}

/// Days since 1970-01-01 for a civil date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// `Date.parse` for ISO 8601 strings, in milliseconds. `None` when the text is not valid.
/// A date-time with no zone counts as UTC.
fn parse_iso_ms(s: &str) -> Option<f64> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &R,
        r"^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:[.,](\d+))?)?\s*(Z|[+-]\d{2}:?\d{2})?)?$",
    );
    let c = r.captures(s.trim())?;
    let n = |i: usize| {
        c.get(i)
            .map(|m| m.as_str().parse::<i64>().unwrap_or(0))
            .unwrap_or(0)
    };
    let (mo, d, h, mi, sec) = (n(2), n(3), n(4), n(5), n(6));
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 24 || mi > 59 || sec > 59 {
        return None;
    }
    let ms = c
        .get(7)
        .map(|m| {
            let f: String = m.as_str().chars().chain("00".chars()).take(3).collect();
            f.parse::<i64>().unwrap_or(0)
        })
        .unwrap_or(0);
    let off = match c.get(8).map(|m| m.as_str()) {
        Some(z) if z != "Z" => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits: String = z.chars().filter(|c| c.is_ascii_digit()).collect();
            let (oh, om) = (
                digits[..2].parse::<i64>().ok()?,
                digits[2..].parse::<i64>().ok()?,
            );
            sign * (oh * 60 + om)
        }
        _ => 0,
    };
    let days = days_from_civil(n(1), mo, d);
    Some((((days * 24 + h) * 60 + mi - off) * 60 + sec) as f64 * 1000.0 + ms as f64)
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

/// Assistant text blocks from JSONL lines. Bad lines are skipped.
pub fn assistant_texts(lines: &[String]) -> Vec<TranscriptText> {
    let mut out = Vec::new();
    for l in lines {
        if l.trim().is_empty() {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        if o.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        // A truthy `isSidechain` marks a sub-agent line.
        let side = match o.get("isSidechain") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Number(n)) => n.as_f64() != Some(0.0),
            Some(_) => true,
        };
        if side {
            continue;
        }
        let at = o
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_iso_ms)
            .filter(|v| *v != 0.0)
            .unwrap_or_else(now_ms);
        let Some(content) = o.pointer("/message/content").and_then(Value::as_array) else {
            continue;
        };
        for c in content {
            if c.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = c.get("text").and_then(Value::as_str)
            {
                out.push(TranscriptText {
                    text: text.to_string(),
                    at,
                });
            }
        }
    }
    out
}

const MAX_READ: u64 = 4 * 1024 * 1024;

/// New complete lines after `offset`. A half-written last line waits for the next call.
pub fn read_new_lines(path: &std::path::Path, offset: u64) -> (Vec<String>, u64) {
    let mut offset = offset;
    let Ok(meta) = std::fs::metadata(path) else {
        return (Vec::new(), offset);
    };
    let size = meta.len();
    if size < offset {
        offset = 0; // the file was replaced
    }
    if size == offset {
        return (Vec::new(), offset);
    }
    let start = offset.max(size.saturating_sub(MAX_READ));
    let mut buf = vec![0u8; (size - start) as usize];
    let read = std::fs::File::open(path).and_then(|mut f| {
        f.seek(SeekFrom::Start(start))?;
        f.read(&mut buf)
    });
    let Ok(n) = read else {
        return (Vec::new(), offset);
    };
    buf.truncate(n);
    let Some(end) = buf.iter().rposition(|b| *b == b'\n') else {
        return (Vec::new(), offset);
    };
    let s = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines: Vec<String> = s.split('\n').map(String::from).collect();
    if start > offset {
        lines.remove(0); // the first line was cut by the size cap
    }
    (lines, start + end as u64 + 1)
}
