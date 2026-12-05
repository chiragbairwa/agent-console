//! Port of `src/agents/codex.ts`: the Codex CLI adapter.

use anyhow::Result;
use serde_json::{Value, json};

use super::claude::{CURL_POST, js_str, nn, shell_of, tool_name, tool_name_end};
use super::types::{
    AgentAdapter, AgentCaps, GuardDecision, HookEvent, Launch, LaunchInput, OptionField, OptionKind,
};
use crate::types::Role;

/// The Codex events that the console hooks. PermissionRequest does not fire in bypass mode.
pub const CODEX_EVENTS: [&str; 5] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Stop",
];

const DENY_JSON: &str = r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Agent Console is not reachable. Wait, then try again."}}"#;

/// The time limit of the PreToolUse hook. It must be longer than the wait of the console.
/// Else Codex stops the hook before the deny prints, and the tool runs.
/// A fraction rounds up, as `Math.ceil` in `0.7.0`.
fn pre_tool_limit(hook_timeout_sec: Option<f64>) -> u64 {
    let want = (hook_timeout_sec.unwrap_or(0.0) + 30.0).ceil();
    600.max(if want > 0.0 { want as u64 } else { 0 })
}

/// The PreToolUse hook. It prints the answer of the console.
/// The guard fails closed: -f makes curl fail on an HTTP error, and when curl fails, the hook prints
/// a deny. Codex runs a tool when the output is empty.
pub fn codex_pre_tool_use(limit: u64) -> String {
    format!(
        "curl -sf --connect-timeout 2 --max-time {limit} -H \"x-ac-token: $AC_TOKEN\" -H \"x-ac-id: $AC_ID\" -H 'content-type: application/json' --data-binary @- \"$AC_URL/hook/PreToolUse\" || printf '%s\\n' '{DENY_JSON}'"
    )
}

/// A string as a TOML basic string. A JSON string is a valid TOML basic string.
fn toml_str(s: &str) -> String {
    serde_json::to_string(s).expect("a string is always valid JSON")
}

/// One hook as a TOML inline array.
fn hook_item(ev: &str, cmd: &str, timeout: u64) -> String {
    format!(
        "hooks.{ev}=[{{hooks=[{{type=\"command\",command={},timeout={timeout}}}]}}]",
        toml_str(cmd)
    )
}

/// The Codex CLI adapter.
pub struct Codex;

impl AgentAdapter for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    fn label(&self) -> &'static str {
        "Codex"
    }
    fn icon(&self) -> &'static str {
        "◎"
    }
    fn color(&self) -> &'static str {
        "#10a37f"
    }
    fn bin(&self) -> &'static str {
        "codex"
    }
    fn caps(&self) -> AgentCaps {
        AgentCaps {
            hooks: true,
            guard: true,
            mcp: true,
            resume: true,
            steps: false,
            import: false,
            advisor: true,
        }
    }
    fn options(&self) -> Vec<OptionField> {
        vec![
            OptionField {
                key: "model".into(),
                label: "Model".into(),
                kind: OptionKind::Text,
                choices: None,
                default: None,
            },
            OptionField {
                key: "reasoning".into(),
                label: "Reasoning".into(),
                kind: OptionKind::Select,
                choices: Some(vec!["low".into(), "medium".into(), "high".into()]),
                default: None,
            },
        ]
    }

    fn launch(&self, i: &LaunchInput) -> Result<Launch> {
        let role = match i.w.role {
            Role::Advisor => "advisor",
            Role::Reviewer => "reviewer",
            Role::Worker => "worker",
        };
        let env = [
            ("AC_URL", i.url.clone()),
            ("AC_TOKEN", i.token.clone()),
            ("AC_ID", i.w.id.clone()),
            ("AC_ROLE", role.to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let mut cmd: Vec<String> = vec![
            "codex".into(),
            "--dangerously-bypass-approvals-and-sandbox".into(),
            "--dangerously-bypass-hook-trust".into(),
        ];
        // Each -c value is a TOML value. A JSON string is a safe TOML basic string.
        let mut c = |v: String| {
            cmd.push("-c".into());
            cmd.push(v);
        };
        c("check_for_update_on_startup=false".into());
        // Trust the folder of the box for this launch only. Without it, Codex asks "Trust this folder?" at the first start.
        // The inline table form works. The dotted key form `projects."<cwd>".trust_level` does not.
        c(format!(
            "projects={{ {} = {{ trust_level = \"trusted\" }} }}",
            toml_str(&i.w.cwd)
        ));
        c(format!(
            "mcp_servers.agent-console.url={}",
            toml_str(&format!("{}/mcp", i.url))
        ));
        // env_http_headers maps a header name to an env var NAME. The token stays out of the command line, which other local users can read.
        c(r#"mcp_servers.agent-console.env_http_headers={ "x-ac-token" = "AC_TOKEN", "x-ac-id" = "AC_ID" }"#.into());
        c("mcp_servers.agent-console.tool_timeout_sec=1800".into());
        let limit = pre_tool_limit(i.hook_timeout_sec);
        for ev in CODEX_EVENTS {
            c(if ev == "PreToolUse" {
                hook_item(ev, &codex_pre_tool_use(limit), limit)
            } else {
                hook_item(ev, &CURL_POST(ev), 10)
            });
        }
        if let Some(m) = i.options.get("model").filter(|m| !m.is_empty()) {
            c(format!("model={}", toml_str(m)));
        }
        if let Some(r) = i.options.get("reasoning").filter(|r| !r.is_empty()) {
            c(format!("model_reasoning_effort={}", toml_str(r)));
        }
        if matches!(i.w.role, Role::Advisor | Role::Reviewer)
            && let Some(rules) = i.rules.as_deref().filter(|r| !r.is_empty())
        {
            c(format!("developer_instructions={}", toml_str(rules)));
        }
        // Without a session id, start fresh. Never use "resume --last": it can pick another session.
        if i.resume
            && let Some(id) = i.w.session_id.as_deref().filter(|s| !s.is_empty())
        {
            cmd.push("resume".into());
            cmd.push(id.to_string());
        }
        // Codex has no permission mode, so template.permission_mode is ignored.
        if let Some(t) = &i.template
            && !t.prompt.is_empty()
        {
            cmd.push("--".into());
            cmd.push(t.prompt.clone());
        }
        Ok(Launch { cmd, env })
    }

    fn hook(&self, event: &str, p: &Value) -> Option<HookEvent> {
        match event {
            "SessionStart" => Some(HookEvent::Start {
                session_id: nn(p, "session_id").map(js_str),
                transcript: None,
            }),
            "UserPromptSubmit" => Some(HookEvent::Prompt {
                text: nn(p, "prompt").map(js_str).unwrap_or_default(),
                transcript: None,
            }),
            "PreToolUse" => {
                let tool = tool_name(p);
                Some(HookEvent::ToolStart {
                    input: p.get("tool_input").cloned().unwrap_or(Value::Null),
                    shell: shell_of(&tool, p),
                    transcript: None,
                    tool,
                })
            }
            "PostToolUse" => Some(HookEvent::ToolEnd {
                tool: tool_name_end(p),
                input: p.get("tool_input").cloned(),
                output: p.get("tool_response").cloned(),
                transcript: None,
            }),
            "PermissionRequest" => Some(HookEvent::Notice {
                text: String::new(),
                permission: true,
                idle: false,
            }),
            "Stop" => Some(HookEvent::Stop { transcript: None }),
            _ => None,
        }
    }

    // Codex does not verify "ask", so ask becomes deny.
    // Codex rejects permissionDecision allow with a warning. An empty object means allow.
    fn guard_reply(&self, d: GuardDecision, reason: Option<&str>) -> Value {
        if d == GuardDecision::Allow {
            return json!({});
        }
        let mut o = serde_json::Map::new();
        o.insert("hookEventName".into(), json!("PreToolUse"));
        o.insert("permissionDecision".into(), json!("deny"));
        if let Some(r) = reason.filter(|r| !r.is_empty()) {
            o.insert("permissionDecisionReason".into(), json!(r));
        }
        json!({ "hookSpecificOutput": o })
    }

    // Codex has no SendMessage tool, so drop the lines that name it.
    fn rules(&self, _role: Role, base: &str) -> String {
        base.split('\n')
            .filter(|l| !l.contains("SendMessage"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}
