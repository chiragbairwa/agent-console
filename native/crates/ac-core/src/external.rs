//! Port of `src/external.ts`: Claude Code sessions that run outside the console (for example in a Ghostty tab).
//!
//! The procfs readers take the proc root as an argument (`*_in`), so tests use a temp folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::paths::home_dir;

/// A Claude Code session that runs outside the console.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalSession {
    pub pid: u32,
    pub session_id: String,
    pub cwd: String,
    pub name: String,
    pub status: String,
    pub started_at: u64,
    /// True when this session is an ancestor of the console process: moving it would stop the console.
    pub ancestor: bool,
}

fn home_path() -> PathBuf {
    PathBuf::from(home_dir())
}

/// `~/.claude/sessions`.
pub fn sessions_dir() -> PathBuf {
    home_path().join(".claude").join("sessions")
}

pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // Signal 0 only checks that the process exists. A failure (also no permission) is false, as in Node.
        pid > 0 && unsafe { libc::kill(pid as libc::pid_t, 0) } == 0
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

pub fn env_of(pid: u32) -> HashMap<String, String> {
    env_of_in(Path::new("/proc"), pid)
}

/// The environment of a process, from `<proc>/<pid>/environ`. Empty when it cannot be read.
pub fn env_of_in(proc: &Path, pid: u32) -> HashMap<String, String> {
    let Ok(bytes) = std::fs::read(proc.join(pid.to_string()).join("environ")) else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&bytes)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(|kv| match kv.find('=') {
            Some(i) => (kv[..i].to_string(), kv[i + 1..].to_string()),
            // JavaScript: indexOf = -1 gives key `kv.slice(0, -1)` and value `kv`.
            None => (kv[..kv.len().saturating_sub(1)].to_string(), kv.to_string()),
        })
        .collect()
}

/// The pids of this process and all its parents (from /proc).
pub fn ancestor_pids() -> Vec<u32> {
    ancestor_pids_in(Path::new("/proc"), std::process::id())
}

pub fn ancestor_pids_in(proc: &Path, pid: u32) -> Vec<u32> {
    let mut out = vec![];
    let mut p = pid;
    for _ in 0..64 {
        if p <= 1 {
            break;
        }
        out.push(p);
        let Some(fields) = stat_fields_in(proc, p) else {
            break;
        };
        // Field 4 of the stat file is the parent pid (index 1 after the command).
        match fields.get(1).and_then(|f| f.parse::<u32>().ok()) {
            Some(pp) => p = pp,
            None => break,
        }
    }
    out
}

/// The fields of `<proc>/<pid>/stat` after the command name `(...)`.
fn stat_fields_in(proc: &Path, pid: u32) -> Option<Vec<String>> {
    let stat = std::fs::read_to_string(proc.join(pid.to_string()).join("stat")).ok()?;
    let i = stat.rfind(')')?;
    Some(stat.get(i + 2..)?.split(' ').map(String::from).collect())
}

/// One session file `<dir>/<pid>.json`. `None` when it is missing or is not JSON.
pub fn read_session_file(dir: &Path, pid: u32) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{pid}.json"))).ok()?).ok()
}

pub fn proc_start_of(pid: u32) -> Option<String> {
    proc_start_of_in(Path::new("/proc"), pid)
}

/// Field 22 of /proc/<pid>/stat (start time in clock ticks). Claude writes the same value as `procStart`.
pub fn proc_start_of_in(proc: &Path, pid: u32) -> Option<String> {
    stat_fields_in(proc, pid)?.get(19).cloned()
}

pub fn cmdline_of(pid: u32) -> String {
    cmdline_of_in(Path::new("/proc"), pid)
}

pub fn cmdline_of_in(proc: &Path, pid: u32) -> String {
    std::fs::read(proc.join(pid.to_string()).join("cmdline"))
        .map(|b| {
            String::from_utf8_lossy(&b)
                .split('\0')
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

fn looks_like_claude(cmd: &str) -> bool {
    let first = cmd.split(' ').next().unwrap_or("");
    Regex::new(r"(^|/)claude(\s|$)").unwrap().is_match(first) || cmd.contains("/claude/versions/")
}

/// Inputs of `list_external`. The readers are injected, so tests need no real process.
pub struct ListOpts {
    pub dir: PathBuf,
    pub alive: Box<dyn Fn(u32) -> bool>,
    pub env_of: Box<dyn Fn(u32) -> HashMap<String, String>>,
    pub ancestors: Vec<u32>,
    pub proc_start_of: Option<Box<dyn Fn(u32) -> Option<String>>>,
    pub cmdline_of: Option<Box<dyn Fn(u32) -> String>>,
}

/// JavaScript `Number(v)`. NaN for a value that is not a number.
fn js_number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => *b as u8 as f64,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(f64::NAN)
            }
        }
        _ => f64::NAN,
    }
}

/// JavaScript `String(v)` for the values in a session file.
fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i128),
            _ => n.to_string(),
        },
        Some(other) => other.to_string(),
    }
}

/// `v ?? default` as a string: null and missing use the default.
fn str_or(v: Option<&Value>, default: String) -> String {
    match v {
        None | Some(Value::Null) => default,
        v => js_string(v),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(true),
        _ => true,
    }
}

pub fn list_external(o: &ListOpts) -> Vec<ExternalSession> {
    let start_of = |pid: u32| match &o.proc_start_of {
        Some(f) => f(pid),
        None => proc_start_of(pid),
    };
    let cmd_of = |pid: u32| match &o.cmdline_of {
        Some(f) => f(pid),
        None => cmdline_of(pid),
    };
    let Ok(rd) = std::fs::read_dir(&o.dir) else {
        return vec![];
    };
    let name_re = Regex::new(r"^\d+\.json$").unwrap();
    let mut files: Vec<String> = rd
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|f| name_re.is_match(f))
        .collect();
    files.sort();
    let mut out = vec![];
    for f in files {
        let Ok(text) = std::fs::read_to_string(o.dir.join(&f)) else {
            continue;
        };
        let Ok(j) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let pidf = js_number(j.get("pid"));
        if !(pidf.is_finite() && pidf > 0.0 && pidf.fract() == 0.0 && pidf <= u32::MAX as f64) {
            continue;
        }
        let pid = pidf as u32;
        if j.get("kind").and_then(Value::as_str) != Some("interactive")
            || !(o.alive)(pid)
            || (o.env_of)(pid).get("AC_ID").is_some_and(|v| !v.is_empty())
        {
            continue;
        }
        // A stale or crafted file must not point at another process (review I4).
        let ps = j.get("procStart");
        if !truthy(ps) || Some(js_string(ps)) != start_of(pid) || !looks_like_claude(&cmd_of(pid)) {
            continue;
        }
        let started = js_number(Some(
            &j.get("startedAt")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(Value::from(0)),
        ));
        out.push(ExternalSession {
            pid,
            session_id: js_string(j.get("sessionId")),
            cwd: js_string(j.get("cwd")),
            name: str_or(j.get("name"), format!("session-{pid}")),
            status: str_or(j.get("status"), "idle".into()),
            started_at: if started.is_finite() && started > 0.0 {
                started as u64
            } else {
                0
            },
            ancestor: o.ancestors.contains(&pid),
        });
    }
    out.sort_by_key(|s| s.pid);
    out
}

/// The project folder name of Claude Code for a working folder.
pub fn project_dir_for(cwd: &str) -> String {
    Regex::new(r"[^a-zA-Z0-9]")
        .unwrap()
        .replace_all(cwd, "-")
        .into_owned()
}

pub fn transcript_path(cwd: &str, session_id: &str) -> PathBuf {
    transcript_path_in(&home_path(), cwd, session_id)
}

pub fn transcript_path_in(home: &Path, cwd: &str, session_id: &str) -> PathBuf {
    home.join(".claude")
        .join("projects")
        .join(project_dir_for(cwd))
        .join(format!("{session_id}.jsonl"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

/// The last n user prompts and assistant replies (text only). Reads at most the last 2 MB.
pub fn last_messages(file: &Path, n: usize) -> Vec<Message> {
    let Ok(buf) = std::fs::read(file) else {
        return vec![];
    };
    let raw = String::from_utf8_lossy(&buf[buf.len().saturating_sub(2_000_000)..]).into_owned();
    let injected =
        Regex::new(r"^<(task-notification|command-|local-command-|system-reminder|bash-)").unwrap();
    let mut out = vec![];
    for line in raw.split('\n') {
        let Ok(j) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let role = match j.get("type").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => continue,
        };
        if truthy(j.get("isMeta")) || truthy(j.get("isSidechain")) {
            continue;
        }
        let text = match j.pointer("/message/content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(a)) => a
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .map(|b| {
                    b.get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        let t = text.trim();
        // Lines the harness injects as "user" (notifications, slash-command echoes, reminders) are not prompts.
        if role == Role::User && injected.is_match(t) {
            continue;
        }
        if !t.is_empty() {
            out.push(Message {
                role,
                text: t.to_string(),
            });
        }
    }
    let start = out.len().saturating_sub(n);
    out.split_off(start)
}
