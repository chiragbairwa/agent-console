//! Port of `src/tmux.ts`: a thin wrapper over one tmux server (`tmux -L <socket>`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow};
use regex::Regex;
use tokio::io::AsyncWriteExt;

use crate::ssh::{BoxFut, ExecResult};

const ENTER_RETRIES: usize = 2;
const RETRY_MS: u64 = 350;

/// Longer text needs longer before Enter: 80 ms plus 1 ms for each 10 characters, at most 580 ms.
pub fn settle_ms(text: &str) -> u64 {
    // JavaScript counts UTF-16 units. `Math.round` rounds a half up, so add 5 before the division.
    let len = text.encode_utf16().count() as u64;
    80 + ((len + 5) / 10).min(500)
}

/// True when the input box of Claude Code still holds the message. The box is the text between the
/// last two horizontal rules (────) on the screen. A long message can show as "[Pasted text #1 ...]".
/// With no such box on the screen (a plain shell), this is false, so nothing is retried.
pub fn still_in_input(screen: &str, text: &str) -> bool {
    let rule = Regex::new(r"^\s*─{20,}").unwrap();
    let rows: Vec<&str> = screen.trim_end_matches('\n').split('\n').collect();
    let rules: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| rule.is_match(r))
        .map(|(i, _)| i)
        .collect();
    if rules.len() < 2 {
        return false;
    }
    let (a, b) = (rules[rules.len() - 2], rules[rules.len() - 1]);
    let joined = rows[a + 1..b].join(" ");
    let squeezed = Regex::new(r"[│\s]+")
        .unwrap()
        .replace_all(&joined, " ")
        .into_owned();
    let box_text = Regex::new(r"^ ?[❯>] ?")
        .unwrap()
        .replace(&squeezed, "")
        .trim()
        .to_string();
    if box_text.is_empty() {
        return false;
    }
    if Regex::new(r"\[Pasted text #\d+")
        .unwrap()
        .is_match(&box_text)
    {
        return true;
    }
    let flat = Regex::new(r"\s+")
        .unwrap()
        .replace_all(text, " ")
        .into_owned();
    // Ruling: JavaScript cuts 24 UTF-16 units. Here 24 characters, which is the same for text with no emoji.
    let head: String = flat.trim().chars().take(24).collect();
    !head.is_empty() && box_text.starts_with(&head)
}

/// Claude Code asks "Is this a project you trust?" at the first start in a folder. The default
/// choice is "No, exit": a message typed with Enter ends the session. Only the user answers it.
pub fn has_trust_prompt(screen: &str) -> bool {
    screen.contains("Yes, I trust this folder")
        || screen
            .to_lowercase()
            .contains("do you trust the files in this folder")
}

/// Claude Code draws its input box between two horizontal rules.
fn has_input_box(screen: &str) -> bool {
    Regex::new(r"(?m)^\s*─{20,}")
        .unwrap()
        .find_iter(screen)
        .count()
        >= 2
}

/// Runs tmux. `args` start with `-L <socket>`. A non-zero code is a result, not an error.
pub type TmuxRunner =
    Arc<dyn Fn(Vec<String>, Option<String>) -> BoxFut<'static, ExecResult> + Send + Sync>;
/// Builds the command that attaches to a session.
pub type AttachFn = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;
/// Runs a command on a remote host. `Err` means the link is not up.
pub type RemoteExec = Arc<
    dyn Fn(Vec<String>, Option<String>) -> BoxFut<'static, std::result::Result<ExecResult, String>>
        + Send
        + Sync,
>;

/// The local runner: `tmux` on this machine, with the environment of the process at the time of the call.
pub fn local_runner() -> TmuxRunner {
    Arc::new(|args, stdin| {
        Box::pin(async move {
            let mut cmd = tokio::process::Command::new("tmux");
            cmd.args(&args)
                .stdin(if stdin.is_some() {
                    std::process::Stdio::piped()
                } else {
                    std::process::Stdio::null()
                })
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            // Ruling: Bun.spawn throws when `tmux` is missing. Here that case is a result with code 127.
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    return ExecResult {
                        out: String::new(),
                        err: e.to_string(),
                        code: 127,
                    };
                }
            };
            if let (Some(text), Some(mut si)) = (stdin, child.stdin.take()) {
                let _ = si.write_all(text.as_bytes()).await;
                drop(si);
            }
            match child.wait_with_output().await {
                Ok(o) => ExecResult {
                    out: String::from_utf8_lossy(&o.stdout).into_owned(),
                    err: String::from_utf8_lossy(&o.stderr).into_owned(),
                    code: o.status.code().unwrap_or(1),
                },
                Err(e) => ExecResult {
                    out: String::new(),
                    err: e.to_string(),
                    code: 127,
                },
            }
        })
    })
}

/// Options of `capture`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureOpts {
    pub escapes: bool,
    pub lines: Option<usize>,
}

/// The public methods of the TS `Tmux` class.
#[async_trait::async_trait]
pub trait TmuxApi: Send + Sync {
    /// The tmux socket name.
    fn socket(&self) -> String;
    async fn new_session(
        &self,
        name: &str,
        cwd: &str,
        env: &[(String, String)],
        cmd: &[String],
    ) -> Result<()>;
    /// Server-wide options. Needs a running tmux server.
    async fn configure(&self) -> Result<()>;
    async fn list(&self) -> Result<Vec<String>>;
    async fn has(&self, name: &str) -> Result<bool>;
    async fn kill(&self, name: &str) -> Result<()>;
    /// Type a message and submit it.
    async fn send_text(&self, name: &str, text: &str) -> Result<()>;
    async fn send_key(&self, name: &str, key: &str) -> Result<()>;
    async fn capture(&self, name: &str, opts: CaptureOpts) -> Result<String>;
    fn attach_args(&self, name: &str) -> Vec<String>;
}

/// Thin wrapper over one tmux server, on this machine or on a remote host.
pub struct Tmux {
    socket: String,
    configured: AtomicBool,
    runner: TmuxRunner,
    attach: AttachFn,
    /// One lock for each session, so two senders cannot interleave text and Enter (review I3).
    queues: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl Tmux {
    /// A local tmux on the socket. The default socket of the console is `agent-console`.
    pub fn new(socket: &str) -> Self {
        Self::with_runner(socket, None, None)
    }

    pub fn with_runner(socket: &str, runner: Option<TmuxRunner>, attach: Option<AttachFn>) -> Self {
        let sock = socket.to_string();
        let attach = attach.unwrap_or_else(|| {
            let s = sock.clone();
            Arc::new(move |name: &str| {
                ["tmux", "-L", &s, "attach", "-t", name]
                    .iter()
                    .map(|x| x.to_string())
                    .collect()
            })
        });
        Self {
            socket: sock,
            configured: AtomicBool::new(false),
            runner: runner.unwrap_or_else(local_runner),
            attach,
            queues: Default::default(),
        }
    }

    async fn run(&self, args: &[&str], allow_fail: bool, stdin: Option<&str>) -> Result<String> {
        let mut full = vec!["-L".to_string(), self.socket.clone()];
        full.extend(args.iter().map(|a| a.to_string()));
        let r = (self.runner)(full, stdin.map(str::to_string)).await;
        if r.code != 0 && !allow_fail {
            return Err(anyhow!("tmux {} failed: {}", args[0], r.err.trim()));
        }
        Ok(if r.code == 0 { r.out } else { String::new() })
    }

    fn queue(&self, name: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.queues
            .lock()
            .unwrap()
            .entry(name.to_string())
            .or_default()
            .clone()
    }
}

#[async_trait::async_trait]
impl TmuxApi for Tmux {
    fn socket(&self) -> String {
        self.socket.clone()
    }

    async fn new_session(
        &self,
        name: &str,
        cwd: &str,
        env: &[(String, String)],
        cmd: &[String],
    ) -> Result<()> {
        let mut args: Vec<String> = [
            "new-session",
            "-d",
            "-s",
            name,
            "-c",
            cwd,
            "-x",
            "200",
            "-y",
            "50",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for (k, v) in env {
            args.push("-e".into());
            args.push(format!("{k}={v}"));
        }
        args.extend(cmd.iter().cloned());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run(&refs, false, None).await?;
        if !self.configured.load(Ordering::SeqCst) {
            self.configure().await?;
        }
        Ok(())
    }

    /// `mouse on` makes tmux ask the browser terminal for mouse events and pass clicks and
    /// the wheel on to Claude Code, which tracks the mouse itself.
    async fn configure(&self) -> Result<()> {
        for (k, v) in [
            ("window-size", "latest"),
            ("status", "off"),
            ("mouse", "on"),
        ] {
            self.run(&["set-option", "-g", k, v], true, None).await?;
        }
        // With no server running the options fail silently; try again on the next new_session.
        let any = !self.list().await?.is_empty();
        self.configured.store(any, Ordering::SeqCst);
        Ok(())
    }

    async fn list(&self) -> Result<Vec<String>> {
        let out = self
            .run(&["list-sessions", "-F", "#{session_name}"], true, None)
            .await?;
        Ok(out
            .split('\n')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect())
    }

    async fn has(&self, name: &str) -> Result<bool> {
        Ok(self.list().await?.iter().any(|s| s == name))
    }

    async fn kill(&self, name: &str) -> Result<()> {
        self.run(&["kill-session", "-t", name], true, None).await?;
        Ok(())
    }

    /// A bracketed paste, a short wait, Enter, then a look at the input box. Enter again while the text is still there.
    async fn send_text(&self, name: &str, text: &str) -> Result<()> {
        let q = self.queue(name);
        let _guard = q.lock().await;
        let claude_box = has_input_box(&self.capture(name, CaptureOpts::default()).await?); // a plain shell needs no check
        let buf = format!("ac-send-{}", random_id());
        self.run(&["load-buffer", "-b", &buf, "-"], false, Some(text))
            .await?;
        self.run(
            &["paste-buffer", "-p", "-d", "-b", &buf, "-t", name],
            false,
            None,
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(settle_ms(text))).await;
        self.run(&["send-keys", "-t", name, "Enter"], false, None)
            .await?;
        let mut i = 0;
        while claude_box && i < ENTER_RETRIES {
            tokio::time::sleep(Duration::from_millis(RETRY_MS)).await;
            if !still_in_input(&self.capture(name, CaptureOpts::default()).await?, text) {
                return Ok(());
            }
            self.run(&["send-keys", "-t", name, "Enter"], false, None)
                .await?;
            i += 1;
        }
        Ok(())
    }

    async fn send_key(&self, name: &str, key: &str) -> Result<()> {
        self.run(&["send-keys", "-t", name, key], false, None)
            .await?;
        Ok(())
    }

    async fn capture(&self, name: &str, opts: CaptureOpts) -> Result<String> {
        let mut args = vec!["capture-pane", "-p", "-t", name];
        if opts.escapes {
            args.push("-e");
        }
        let out = self.run(&args, true, None).await?;
        let n = match opts.lines {
            Some(n) if n > 0 => n,
            _ => return Ok(out),
        };
        let rows: Vec<&str> = out.trim_end_matches('\n').split('\n').collect();
        let start = rows.len().saturating_sub(n);
        Ok(format!("{}\n", rows[start..].join("\n")))
    }

    fn attach_args(&self, name: &str) -> Vec<String> {
        (self.attach)(name)
    }
}

/// Eight random characters, like `Math.random().toString(36).slice(2, 10)`.
fn random_id() -> String {
    use rand::Rng;
    const A: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut r = rand::thread_rng();
    (0..8).map(|_| A[r.gen_range(0..A.len())] as char).collect()
}

/// A Tmux that runs on a remote host. The caller gives the exec function of the SSH link and the
/// attach command. A link that is not up counts as a tmux failure (code 1).
/// The `HostLink` version (`remoteTmux(link, socket)`) wraps this when `ssh.rs` has `HostLink`.
pub fn remote_tmux_with(socket: &str, exec: RemoteExec, attach: AttachFn) -> Tmux {
    let runner: TmuxRunner = Arc::new(move |args, stdin| {
        let exec = exec.clone();
        Box::pin(async move {
            let mut cmd = vec!["tmux".to_string()];
            cmd.extend(args);
            match exec(cmd, stdin).await {
                Ok(r) => r,
                Err(e) => ExecResult {
                    out: String::new(),
                    err: e,
                    code: 1,
                },
            }
        })
    });
    Tmux::with_runner(socket, Some(runner), Some(attach))
}

/// tmux on a remote host, through its SSH link (`remoteTmux` in src/tmux.ts).
/// Attach runs `ssh -t … tmux -L <socket> attach -t <name>`.
pub fn remote_tmux(link: &crate::ssh::HostLink, socket: &str) -> Tmux {
    let l = link.clone();
    let exec: RemoteExec = Arc::new(move |cmd: Vec<String>, stdin: Option<String>| {
        let l = l.clone();
        Box::pin(async move {
            l.exec(&cmd, stdin.as_deref(), None)
                .await
                .map_err(|e| e.to_string())
        })
    });
    let l2 = link.clone();
    let s = socket.to_string();
    let attach: AttachFn = Arc::new(move |name: &str| {
        l2.ssh_args(&["tmux", "-L", s.as_str(), "attach", "-t", name], true)
    });
    remote_tmux_with(socket, exec, attach)
}
