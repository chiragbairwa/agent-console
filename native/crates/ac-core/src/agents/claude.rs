//! Port of `src/agents/claude.ts`: the Claude Code adapter and the files of a Claude session.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

use super::types::{
    AgentAdapter, AgentCaps, ChatRead, GuardDecision, HasTranscript, HookEvent, Launch,
    LaunchInput, OptionField,
};
use crate::chatlist::{assistant_texts, read_new_lines};
use crate::hosts::is_local;
use crate::paths::{home_dir, session_dir};
use crate::steps::{self as st, StepTrack};
use crate::types::{Role, Template, Worker};

pub const HOOK_EVENTS: [&str; 8] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "SubagentStop",
    "SessionEnd",
];

#[derive(Clone, Default)]
pub struct SessionOpts {
    pub bin: Vec<String>,
    pub url: String,
    pub token: String,
    /// Folder on a remote host. The args name the files there. The files are still written here.
    pub file_dir: Option<String>,
    pub resume: bool,
    pub template: Option<Template>,
    pub advisor_prompt: Option<String>,
    pub inherited_otel_attrs: Option<String>,
    /// True when the session has a local transcript. Default: `find_transcript`.
    pub has_transcript: Option<HasTranscript>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFiles {
    pub settings_path: PathBuf,
    pub mcp_path: PathBuf,
    pub env: BTreeMap<String, String>,
    pub args: Vec<String>,
}

// ---------- small helpers for JSON payloads (the same rules as JavaScript) ----------

/// The value of a key, or `None` when the key is missing or null (JavaScript `??`).
pub(crate) fn nn<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| !x.is_null())
}

/// JavaScript `String(v)` for the values that a hook payload holds.
pub(crate) fn js_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(js_str_item).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn js_str_item(v: &Value) -> String {
    if v.is_null() {
        String::new()
    } else {
        js_str(v)
    }
}

/// JavaScript truthiness.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// The tool name of a PreToolUse payload: `String(p?.tool_name ?? 'tool')`.
pub(crate) fn tool_name(p: &Value) -> String {
    nn(p, "tool_name").map_or_else(|| "tool".to_string(), js_str)
}

/// The shell command of a Bash tool call, else `None`.
pub(crate) fn shell_of(tool: &str, p: &Value) -> Option<String> {
    if tool != "Bash" {
        return None;
    }
    Some(
        p.get("tool_input")
            .and_then(|i| nn(i, "command"))
            .map_or_else(String::new, js_str),
    )
}

/// The tool name of a PostToolUse payload: a falsy name gives an empty string.
pub(crate) fn tool_name_end(p: &Value) -> String {
    match p.get("tool_name") {
        Some(v) if truthy(v) => js_str(v),
        _ => String::new(),
    }
}

// ---------- paths ----------

/// The folder name that Claude Code uses for a project under `<config>/projects`.
pub fn project_slug(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The Claude Code config folder from the value of `CLAUDE_CONFIG_DIR` and the home folder.
pub fn claude_config_dir_in(env: Option<&str>, home: &str) -> String {
    match env {
        Some(e) if !e.is_empty() => e.to_string(),
        _ => Path::new(home)
            .join(".claude")
            .to_string_lossy()
            .into_owned(),
    }
}

/// The Claude Code config folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn claude_config_dir() -> String {
    claude_config_dir_in(
        std::env::var("CLAUDE_CONFIG_DIR").ok().as_deref(),
        &home_dir(),
    )
}

/// The transcript of a local Claude session, or `None`. Claude writes it only after the first message.
/// The search looks in every project folder: a symlink (macOS /tmp -> /private/tmp) or a long path
/// that Claude shortens gives a folder name that is not `project_slug(cwd)`. Session ids are UUIDs.
pub fn find_transcript(session_id: &str, base: Option<&str>) -> Option<PathBuf> {
    let ok = !session_id.is_empty()
        && !session_id.starts_with('.')
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !ok {
        return None;
    }
    let base = base.map_or_else(claude_config_dir, str::to_string);
    let projects = Path::new(&base).join("projects");
    for d in fs::read_dir(&projects).ok()? {
        let p = d.ok()?.path().join(format!("{session_id}.jsonl"));
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// The resume args. `claude --resume <id>` exits with "No conversation found" when the session has
/// no transcript. Then start fresh: `--continue` could pick an unrelated conversation in that folder.
/// A remote worker keeps `--resume`, because its transcript is on the host and this check cannot see it.
fn resume_args(w: &Worker, has: &dyn Fn(&str) -> bool) -> Vec<String> {
    let Some(id) = w.session_id.as_deref().filter(|s| !s.is_empty()) else {
        return vec!["--continue".into()];
    };
    if is_local(w.host.as_deref()) && !has(id) {
        return Vec::new();
    }
    vec!["--resume".into(), id.to_string()]
}

/// Post the hook input (stdin) to the console. Always exit 0: a missing console must not stop Claude.
#[allow(non_snake_case)]
pub fn CURL_POST(event: &str) -> String {
    format!(
        "curl -s -o /dev/null --max-time 5 -H \"x-ac-token: $AC_TOKEN\" -H \"x-ac-id: $AC_ID\" -H 'content-type: application/json' --data-binary @- \"$AC_URL/hook/{event}\" || true"
    )
}

/// curl, not the console binary: a few MB for a few ms. Exit 0 with no output when the console answers.
/// A console that is down refuses the connection at once. A busy machine can make a running console
/// slow for some seconds: that is not "down", so the total limit is 8 s (connect: 2 s).
pub const BASH_FAILSAFE: &str = r#"curl -s -o /dev/null --connect-timeout 2 --max-time 8 -H "x-ac-token: $AC_TOKEN" "$AC_URL/api/health" || printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"Agent Console is not running, so a guarded command cannot be checked"}}'"#;

/// The OTel attrs of the user from `<home>/.claude/settings.json` env (read only), else the process env.
pub fn read_inherited_otel_attrs_in(home: &str) -> String {
    let from_file = fs::read_to_string(Path::new(home).join(".claude").join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|s| {
            s.get("env")?
                .get("OTEL_RESOURCE_ATTRIBUTES")?
                .as_str()
                .map(str::to_string)
        });
    from_file.unwrap_or_else(|| std::env::var("OTEL_RESOURCE_ATTRIBUTES").unwrap_or_default())
}

/// The OTel attrs of the user. See `read_inherited_otel_attrs_in`.
pub fn read_inherited_otel_attrs() -> String {
    read_inherited_otel_attrs_in(&home_dir())
}

fn role_str(r: Role) -> &'static str {
    match r {
        Role::Advisor => "advisor",
        Role::Reviewer => "reviewer",
        Role::Worker => "worker",
    }
}

/// Write a file that only the owner can read (mode 0600 on Unix, as for a new file in TypeScript).
fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut oo = fs::OpenOptions::new();
    oo.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        oo.mode(0o600);
    }
    let mut f = oo
        .open(path)
        .with_context(|| format!("write {}", path.display()))?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

/// Write the session files into `dir` and return the args for `claude`.
pub fn session_files_in(dir: &Path, w: &Worker, o: &SessionOpts) -> Result<SessionFiles> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
        .with_context(|| format!("create {}", dir.display()))?;
    let role = role_str(w.role);
    let env: BTreeMap<String, String> = [
        ("AC_URL", o.url.clone()),
        ("AC_TOKEN", o.token.clone()),
        ("AC_ID", w.id.clone()),
        ("AC_ROLE", role.to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();

    let inherited = o
        .inherited_otel_attrs
        .clone()
        .unwrap_or_else(read_inherited_otel_attrs);
    let ours = format!(
        "agent.role={role},agent.name={},agent.repo={}",
        w.id, w.repo
    );
    // HTTP hooks: Claude Code posts each event to the console. No process starts for a hook.
    let mut hooks = Map::new();
    for ev in HOOK_EVENTS {
        hooks.insert(
            ev.to_string(),
            json!([{ "hooks": [{
                "type": "http",
                "url": format!("{}/hook/{ev}", o.url),
                "headers": { "x-ac-token": o.token, "x-ac-id": w.id },
                "timeout": if ev == "PreToolUse" { 600 } else { 10 },
            }] }]),
        );
    }
    // Fail-safe for the guard: when the console is down, the HTTP hook fails and Claude goes on.
    // So Bash also gets this small check: no answer from the console -> "ask" in the terminal.
    if let Some(Value::Array(pre)) = hooks.get_mut("PreToolUse") {
        pre.push(json!({ "matcher": "Bash", "hooks": [
            { "type": "command", "command": BASH_FAILSAFE, "timeout": 10 }] }));
    }
    // Claude Code skips HTTP hooks on SessionStart, so this one event posts its input with curl.
    hooks.insert(
        "SessionStart".to_string(),
        json!([{ "hooks": [{ "type": "command", "command": CURL_POST("SessionStart"), "timeout": 10 }] }]),
    );
    let otel = if inherited.is_empty() {
        ours
    } else {
        format!("{inherited},{ours}")
    };
    let settings = json!({ "env": { "OTEL_RESOURCE_ATTRIBUTES": otel }, "hooks": hooks });
    let settings_path = dir.join("settings.json");
    write_private(&settings_path, &serde_json::to_string_pretty(&settings)?)?;

    // MCP over HTTP from the console server: no helper process for each session.
    let mcp = json!({ "mcpServers": { "agent-console": {
        "type": "http", "url": format!("{}/mcp", o.url),
        "headers": { "x-ac-token": o.token, "x-ac-id": w.id } } } });
    let mcp_path = dir.join("mcp.json");
    write_private(&mcp_path, &serde_json::to_string_pretty(&mcp)?)?;

    let file_dir = o.file_dir.as_deref().filter(|d| !d.is_empty());
    let mut args: Vec<String> = vec![
        "--settings".into(),
        file_dir.map_or_else(
            || settings_path.to_string_lossy().into_owned(),
            |d| format!("{d}/settings.json"),
        ),
        "--mcp-config".into(),
        file_dir.map_or_else(
            || mcp_path.to_string_lossy().into_owned(),
            |d| format!("{d}/mcp.json"),
        ),
    ];
    if matches!(w.role, Role::Advisor | Role::Reviewer)
        && let Some(p) = o.advisor_prompt.as_deref().filter(|p| !p.is_empty())
    {
        args.push("--append-system-prompt".into());
        args.push(p.to_string());
    }
    if o.resume {
        match &o.has_transcript {
            Some(h) => args.extend(resume_args(w, &**h)),
            None => args.extend(resume_args(w, &|id| find_transcript(id, None).is_some())),
        }
    }
    if let Some(t) = &o.template {
        if let Some(m) = t.permission_mode.as_deref().filter(|m| !m.is_empty()) {
            args.push("--permission-mode".into());
            args.push(m.to_string());
        }
        // '--' ends the options, so a prompt that starts with '-' stays text.
        if !t.prompt.is_empty() {
            args.push("--".into());
            args.push(t.prompt.clone());
        }
    }
    Ok(SessionFiles {
        settings_path,
        mcp_path,
        env,
        args,
    })
}

/// Write the session files in the session folder of the worker (`AC_CONFIG_DIR`).
pub fn session_files(w: &Worker, o: &SessionOpts) -> Result<SessionFiles> {
    session_files_in(Path::new(&session_dir(&w.id)), w, o)
}

/// The Claude Code adapter.
pub struct Claude;

impl AgentAdapter for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn label(&self) -> &'static str {
        "Claude"
    }
    fn icon(&self) -> &'static str {
        "✻"
    }
    fn color(&self) -> &'static str {
        "#d9773a"
    }
    fn bin(&self) -> &'static str {
        "claude"
    }
    fn required(&self) -> bool {
        true
    }
    fn install_hint(&self) -> Option<&'static str> {
        Some("Install Claude Code.")
    }
    fn caps(&self) -> AgentCaps {
        AgentCaps {
            hooks: true,
            guard: true,
            mcp: true,
            resume: true,
            steps: true,
            import: true,
            advisor: true,
        }
    }
    fn options(&self) -> Vec<OptionField> {
        Vec::new()
    }

    fn launch(&self, i: &LaunchInput) -> Result<Launch> {
        // session_files finds the session folder by itself, so `i.dir` is not used here.
        let sf = session_files(
            &i.w,
            &SessionOpts {
                bin: i.bin.clone(),
                url: i.url.clone(),
                token: i.token.clone(),
                resume: i.resume,
                template: i.template.clone(),
                advisor_prompt: i.rules.clone(),
                inherited_otel_attrs: i.inherited_otel_attrs.clone(),
                file_dir: i.file_dir.clone(),
                has_transcript: i.has_transcript.clone(),
            },
        )?;
        let mut cmd = vec!["claude".to_string()];
        cmd.extend(sf.args);
        Ok(Launch { cmd, env: sf.env })
    }

    fn hook(&self, event: &str, p: &Value) -> Option<HookEvent> {
        let transcript = nn(p, "transcript_path").map(js_str);
        match event {
            "SessionStart" => Some(HookEvent::Start {
                session_id: nn(p, "session_id").map(js_str),
                transcript,
            }),
            "UserPromptSubmit" => Some(HookEvent::Prompt {
                text: nn(p, "prompt").map(js_str).unwrap_or_default(),
                transcript,
            }),
            "PreToolUse" => {
                let tool = tool_name(p);
                Some(HookEvent::ToolStart {
                    input: p.get("tool_input").cloned().unwrap_or(Value::Null),
                    transcript,
                    shell: shell_of(&tool, p),
                    tool,
                })
            }
            "PostToolUse" => Some(HookEvent::ToolEnd {
                tool: tool_name_end(p),
                input: p.get("tool_input").cloned(),
                output: p.get("tool_response").cloned(),
                transcript,
            }),
            "Notification" => {
                let text = nn(p, "message").map(js_str).unwrap_or_default();
                let lower = text.to_lowercase();
                Some(HookEvent::Notice {
                    permission: lower.contains("permission"),
                    idle: lower.contains("waiting for your input"),
                    text,
                })
            }
            "Stop" => Some(HookEvent::Stop { transcript }),
            "SessionEnd" => Some(HookEvent::End),
            _ => None,
        }
    }

    // Claude has its own checklist tools: TodoWrite, TaskUpdate and TaskCreate.
    fn checklist(&self, ev: &HookEvent, track: &StepTrack, now: f64) -> Option<StepTrack> {
        let out = match ev {
            HookEvent::ToolStart { tool, input, .. } if tool == "TodoWrite" => {
                st::apply_todo_write(track, input.get("todos").unwrap_or(&Value::Null), now)
            }
            HookEvent::ToolStart { tool, input, .. } if tool == "TaskUpdate" => {
                st::apply_task_update(track, input, now)
            }
            HookEvent::ToolEnd {
                tool,
                input,
                output,
                ..
            } if tool == "TaskCreate" => st::apply_task_create(
                track,
                input.as_ref().unwrap_or(&Value::Null),
                output.as_ref().unwrap_or(&Value::Null),
            ),
            _ => track.clone(),
        };
        Some(out)
    }

    fn chat(&self, transcript: &str, from: u64) -> Option<ChatRead> {
        let (lines, offset) = read_new_lines(Path::new(transcript), from);
        Some(ChatRead {
            texts: assistant_texts(&lines),
            offset,
        })
    }

    // For ask, the user answers in the terminal, so the reason says so.
    fn guard_reply(&self, d: GuardDecision, reason: Option<&str>) -> Value {
        let mut o = Map::new();
        o.insert("hookEventName".into(), json!("PreToolUse"));
        o.insert("permissionDecision".into(), json!(d.as_str()));
        if let Some(r) = reason.filter(|r| !r.is_empty()) {
            let text = if d == GuardDecision::Ask {
                format!("{r}; asking in the terminal")
            } else {
                r.to_string()
            };
            o.insert("permissionDecisionReason".into(), json!(text));
        }
        json!({ "hookSpecificOutput": o })
    }
}
