//! Port of `src/hostcheck.ts`: the checks of a host over its SSH link.

use anyhow::Result;
use regex::Regex;
use serde::Serialize;

use crate::remotefs::expand;
use crate::ssh::{ExecResult, HostLink};
use crate::types::LinkState;

/// One check. `warn` is false (not set) for a plain ok or a failure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub warn: bool,
    pub text: String,
}

/// The result of one check, without the id.
struct Res {
    ok: bool,
    warn: bool,
    text: String,
}

fn pass(text: impl Into<String>) -> Res {
    Res {
        ok: true,
        warn: false,
        text: text.into(),
    }
}
fn warn(text: impl Into<String>) -> Res {
    Res {
        ok: true,
        warn: true,
        text: text.into(),
    }
}
fn fail(text: impl Into<String>) -> Res {
    Res {
        ok: false,
        warn: false,
        text: text.into(),
    }
}

/// ssh runs a command without the login profile, so a PATH set in ~/.zshrc does not apply.
fn not_found(bin: &str) -> String {
    format!(
        "{bin} not found on the PATH of a non-interactive SSH login. Add its folder to ~/.zshenv on the host: \"export PATH=$HOME/.local/bin:$PATH\" for the native Claude installer, \"export PATH=/opt/homebrew/bin:$PATH\" for Homebrew on macOS."
    )
}

/// The HTTP codes that prove the console answered: /api/health needs the token, so a call without it gets 401 or 403.
const CONSOLE_ANSWERED: [&str; 3] = ["200", "401", "403"];

fn state_name(s: LinkState) -> &'static str {
    match s {
        LinkState::Down => "down",
        LinkState::Connecting => "connecting",
        LinkState::Up => "up",
        LinkState::Error => "error",
    }
}

/// Run the host checks over the link. A failing check never stops the others.
pub async fn check_host(link: &HostLink, _console_port: u16) -> Vec<Check> {
    let mut out: Vec<Check> = vec![];
    let push = |out: &mut Vec<Check>, id: &str, r: Result<Option<Res>>| match r {
        Ok(Some(r)) => out.push(Check {
            id: id.into(),
            ok: r.ok,
            warn: r.warn,
            text: r.text,
        }),
        Ok(None) => {}
        Err(e) => out.push(Check {
            id: id.into(),
            ok: false,
            warn: false,
            text: e.to_string(),
        }),
    };
    let sh = |cmd: Vec<&'static str>| async move { link.exec(&cmd, None, Some(10000)).await };
    let mut os = String::new();

    let r: Result<Option<Res>> = async {
        let up = link.state() == LinkState::Up;
        Ok(Some(Res {
            ok: up,
            warn: false,
            text: if up {
                match link.latency_ms() {
                    Some(ms) => format!("connected, {ms} ms"),
                    None => "connected".into(),
                }
            } else {
                link.last_error()
                    .unwrap_or_else(|| format!("link is {}", state_name(link.state())))
            },
        }))
    }
    .await;
    push(&mut out, "ssh", r);

    let r: Result<Option<Res>> = async {
        let r = sh(vec!["uname", "-s"]).await?;
        os = r.out.trim().to_string();
        Ok(Some(if r.code == 0 {
            pass(os.clone())
        } else {
            fail(if r.err.trim().is_empty() {
                "uname failed".to_string()
            } else {
                r.err.trim().to_string()
            })
        }))
    }
    .await;
    push(&mut out, "os", r);

    let r: Result<Option<Res>> = async {
        let r = sh(vec!["tmux", "-V"]).await?;
        Ok(Some(if r.code == 0 {
            pass(r.out.trim())
        } else {
            fail(not_found("tmux"))
        }))
    }
    .await;
    push(&mut out, "tmux", r);

    let mut claude_found = false;
    let r: Result<Option<Res>> = async {
        let r = sh(vec!["claude", "--version"]).await?;
        claude_found = r.code == 0;
        Ok(Some(if claude_found {
            pass(r.out.trim())
        } else {
            fail(not_found("claude"))
        }))
    }
    .await;
    push(&mut out, "claude", r);

    let r: Result<Option<Res>> = async {
        // Without the claude binary, "auth status" fails too. Do not report that as a missing login.
        if !claude_found {
            return Ok(Some(warn("The login cannot be checked until the claude check passes.")));
        }
        let r = sh(vec!["claude", "auth", "status"]).await?;
        if r.code == 0 {
            return Ok(Some(pass("Claude is logged in")));
        }
        // On macOS, "claude login" keeps the login in the Keychain. An SSH login cannot read a locked Keychain,
        // so Claude can work in a Terminal on the Mac and still be logged out for a worker.
        Ok(Some(warn(if os == "Darwin" {
            "Claude is not logged in for an SSH login. On macOS the login is in the Keychain, which SSH cannot read. Run \"claude setup-token\" on the Mac and add \"export CLAUDE_CODE_OAUTH_TOKEN=<token>\" to ~/.zshenv there."
        } else {
            "Claude is not logged in. Run \"claude login\" on the host, or set CLAUDE_CODE_OAUTH_TOKEN there."
        })))
    }
    .await;
    push(&mut out, "login", r);

    let r: Result<Option<Res>> = async {
        let port = link.tunnel_port();
        let url = format!("http://127.0.0.1:{port}/api/health");
        let r = link
            .exec(
                &["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", &url],
                None,
                Some(10000),
            )
            .await?;
        Ok(Some(
            if r.code == 0 && CONSOLE_ANSWERED.contains(&r.out.trim()) {
                pass(format!("tunnel port {port} reaches the console"))
            } else {
                fail(format!(
                    "The host cannot reach the console through tunnel port {port}"
                ))
            },
        ))
    }
    .await;
    push(&mut out, "tunnel", r);

    if os == "Darwin" {
        let r: Result<Option<Res>> = async {
            let r = sh(vec!["pmset", "-g"]).await?;
            let re = Regex::new(r"(?m)^\s*sleep\s+(\d+)").expect("valid regex");
            let Some(m) = re.captures(&r.out) else {
                return Ok(Some(warn("Could not read the sleep setting")));
            };
            Ok(Some(if &m[1] == "0" {
                pass("The Mac does not sleep")
            } else {
                warn(format!(
                    "The Mac sleeps after {} min. Run: sudo pmset -a sleep 0",
                    &m[1]
                ))
            }))
        }
        .await;
        push(&mut out, "sleep", r);
    }

    let r: Result<Option<Res>> = async {
        let roots = link.host().roots;
        if roots.is_empty() {
            return Ok(Some(pass("no repo folders set")));
        }
        let mut bad: Vec<&str> = vec![];
        // A root such as "~/code" is passed quoted, so the remote shell does not expand "~". Expand it here.
        for r in &roots {
            let p = expand(link, r).await?;
            let t: ExecResult = link.exec(&["test", "-d", &p], None, Some(10000)).await?;
            if t.code != 0 {
                bad.push(r);
            }
        }
        Ok(Some(if bad.is_empty() {
            pass(roots.join(", "))
        } else {
            fail(format!("Folder not found: {}", bad.join(", ")))
        }))
    }
    .await;
    push(&mut out, "roots", r);
    out
}

pub fn check_mark(c: &Check) -> &'static str {
    if c.warn {
        "!"
    } else if c.ok {
        "\u{2713}"
    } else {
        "\u{2717}"
    }
}

/// The CSS class of a check row. A warning is ok=true, so test warn first.
pub fn check_class(c: &Check) -> &'static str {
    if c.warn {
        "wn"
    } else if c.ok {
        "ok"
    } else {
        "bad"
    }
}
