//! Process tests of the `agent-console` commands (parity A2, A4, A11).
//!
//! Rulings:
//! - Each test runs the real binary with a private config folder, a private tmux socket and a free
//!   port. A fake `claude` stays quiet. The display variables are removed.
//! - No window opens: `AGENT_CONSOLE_DESKTOP` names a fake launcher, and fake browsers come first
//!   on `PATH`. Each fake writes its arguments to a file.
//! - A test stops every process that has its private tmux socket in its environment.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_agent-console");
const BROWSERS: [&str; 7] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
    "brave-browser",
];

struct Env {
    dir: tempfile::TempDir,
    port: u16,
    socket: String,
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::Builder::new()
            .prefix("ac-cli-")
            .tempdir()
            .unwrap();
        let root = dir.path();
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        script(&bin.join("claude"), "exec sleep 3600");
        for b in BROWSERS {
            script(
                &bin.join(b),
                &format!("echo \"$@\" > '{}'", root.join("browser.args").display()),
            );
        }
        script(
            &root.join("launcher"),
            &format!("echo \"$@\" > '{}'", root.join("launcher.args").display()),
        );
        let r = root.display();
        std::fs::write(
            root.join("config.json"),
            format!(r#"{{"roots":["{r}"],"advisorCwd":"{r}","advisorDigestMin":0}}"#),
        )
        .unwrap();
        Env {
            port: free_port(),
            socket: format!("ac-test-cli-{}-{}", std::process::id(), free_port()),
            dir,
        }
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        let path = format!(
            "{}:{}",
            self.root().join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        c.args(args)
            .current_dir(self.root())
            .env("HOME", self.root())
            .env("SHELL", "/bin/sh")
            .env("PATH", path)
            .env("AC_CONFIG_DIR", self.root())
            .env("AC_PORT", self.port.to_string())
            .env("AC_TMUX_SOCKET", &self.socket)
            .env("AGENT_CONSOLE_DESKTOP", self.root().join("launcher"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("AC_ID");
        c
    }
    fn token(&self) -> String {
        std::fs::read_to_string(self.root().join("token"))
            .unwrap_or_default()
            .trim()
            .to_string()
    }
    async fn healthy(&self) -> bool {
        let url = format!("http://127.0.0.1:{}/api/health", self.port);
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            let r = reqwest::Client::new()
                .get(&url)
                .header("x-ac-token", self.token())
                .send()
                .await;
            if r.is_ok_and(|r| r.status().is_success()) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        false
    }
    /// The arguments that a fake wrote, after it ran.
    fn wait_file(&self, name: &str) -> Option<String> {
        let p: PathBuf = self.root().join(name);
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Ok(t) = std::fs::read_to_string(&p)
                && !t.is_empty()
            {
                return Some(t);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // Stop the consoles of this test: the detached `serve` of `open` has no handle here.
        let mark = format!("AC_TMUX_SOCKET={}", self.socket);
        if let Ok(list) = std::fs::read_dir("/proc") {
            for e in list.flatten() {
                let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
                    continue;
                };
                let env = std::fs::read(e.path().join("environ")).unwrap_or_default();
                if env.split(|b| *b == 0).any(|v| v == mark.as_bytes()) {
                    let _ = Command::new("kill").arg(pid.to_string()).status();
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        let _ = Command::new("tmux")
            .args(["-L", &self.socket, "kill-server"])
            .output();
    }
}

fn has_tmux() -> bool {
    Command::new("tmux").arg("-V").output().is_ok()
}

// ---------- A11: help ----------

#[test]
fn help_h_and_dash_dash_help_print_the_usage_and_a_bad_command_exits_2() {
    let e = Env::new();
    for flag in ["help", "-h", "--help"] {
        let o = e.cmd(&[flag]).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{flag}");
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            out.starts_with("agent-console \u{2014} canvas for Claude Code terminals"),
            "{out}"
        );
        assert!(out.contains("\nUsage:\n"));
        assert!(out.contains("agent-console open [--browser]"));
        assert!(out.contains("agent-console mcp"));
    }
    let o = e.cmd(&["bogus"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(o.stdout.is_empty());
    assert!(String::from_utf8_lossy(&o.stderr).contains("Usage:"));
}

// ---------- A2: serve ----------

/// A raw WebSocket upgrade to `/ws/state`, as a reconnected page. Keep the stream open.
fn state_page(port: u16, token: &str) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "GET /ws/state?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
    .unwrap();
    let mut head = [0u8; 12];
    s.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"HTTP/1.1 101");
    s
}

fn read_until(child: &mut Child, want: &str) -> Vec<String> {
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut lines = vec![];
    let end = Instant::now() + Duration::from_secs(15);
    while let Ok(l) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        let done = l.contains(want);
        lines.push(l);
        if done {
            break;
        }
    }
    lines
}

#[tokio::test]
async fn serve_runs_the_server_and_opens_no_window_when_a_page_reconnects() {
    if !has_tmux() {
        return;
    }
    let e = Env::new();
    let mut child = e.cmd(&["serve"]).stdout(Stdio::piped()).spawn().unwrap();
    assert!(e.healthy().await, "the server did not answer");
    let _page = state_page(e.port, &e.token());
    let lines = read_until(&mut child, "no new tab");
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        lines[0].starts_with(&format!(
            "Agent Console: http://127.0.0.1:{}/?token=",
            e.port
        )),
        "{lines:?}"
    );
    assert_eq!(lines[1], format!("Sessions: tmux -L {} ls", e.socket));
    assert!(
        lines
            .iter()
            .any(|l| l == "An open page reconnected; no new tab."),
        "{lines:?}"
    );
    assert!(
        !e.root().join("launcher.args").exists(),
        "a window was opened"
    );
}

// ---------- A4: open ----------

#[tokio::test]
async fn open_starts_the_console_first_then_opens_the_desktop_app() {
    if !has_tmux() {
        return;
    }
    let e = Env::new();
    let o = e.cmd(&["open"]).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{out} {}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        out.contains("Opened the Agent Console desktop app."),
        "{out}"
    );
    assert!(e.healthy().await, "open did not start the console");
    assert!(
        e.wait_file("launcher.args").is_some(),
        "the desktop app did not open"
    );
    assert!(!e.root().join("browser.args").exists());

    // The console runs now: open --browser opens a browser app window for it.
    let o = e.cmd(&["open", "--browser"]).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0));
    assert!(
        out.contains("Opened the Agent Console browser window."),
        "{out}"
    );
    let args = e.wait_file("browser.args").expect("no browser ran");
    assert!(
        args.trim().starts_with(&format!(
            "--app=http://127.0.0.1:{}/?token={}",
            e.port,
            e.token()
        )),
        "{args}"
    );
}
