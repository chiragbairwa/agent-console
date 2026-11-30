//! Helpers for the agent tests: a worker, a config folder and a small HTTP server.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ac_core::types::{Role, Status, Worker};

pub fn worker(id: &str, role: Role) -> Worker {
    Worker {
        id: id.into(),
        name: id.into(),
        role,
        cwd: "/r/Acme.Nova".into(),
        repo: "Acme.Nova".into(),
        branch: None,
        worktree: None,
        agent: None,
        session_id: None,
        last_sessions: None,
        options: None,
        status: Status::Idle,
        task: String::new(),
        x: 0.0,
        y: 0.0,
        last_user_input_at: None,
        w: None,
        h: None,
        kind: None,
        pid: None,
        host: None,
    }
}

/// Point `AC_CONFIG_DIR` at one temp folder for the whole test process.
/// The tests in one file share the process, so the value is set one time.
pub fn config_dir() -> &'static std::path::Path {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        // SAFETY: this runs once, before a test reads the variable.
        unsafe { std::env::set_var("AC_CONFIG_DIR", d.path()) };
        d
    })
    .path()
}

pub fn opts(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// What the test server saw in one request.
#[derive(Clone, Debug)]
pub struct Seen {
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// A small HTTP server on a free local port. It answers each request with `status` and `body`.
pub struct Srv {
    pub port: u16,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    pub reply: Arc<Mutex<(u16, String)>>,
}

impl Srv {
    pub fn start(status: u16, body: &str, delay_ms: u64) -> Srv {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reply = Arc::new(Mutex::new((status, body.to_string())));
        let (s2, r2) = (seen.clone(), reply.clone());
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut c) = conn else { continue };
                let (s3, r3) = (s2.clone(), r2.clone());
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let end = loop {
                        let n = c.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).to_string();
                    let headers: BTreeMap<String, String> = head
                        .lines()
                        .skip(1)
                        .filter_map(|l| l.split_once(':'))
                        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
                        .collect();
                    let len: usize = headers
                        .get("content-length")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    while buf.len() < end + len {
                        let n = c.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = String::from_utf8_lossy(&buf[end..]).to_string();
                    s3.lock().unwrap().push(Seen { headers, body });
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    let (st, text) = r3.lock().unwrap().clone();
                    let _ = write!(
                        c,
                        "HTTP/1.1 {st} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                        text.len()
                    );
                });
            }
        });
        Srv { port, seen, reply }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn set_reply(&self, status: u16, body: &str) {
        *self.reply.lock().unwrap() = (status, body.to_string());
    }
}

/// Run `sh -c <script>` with env and stdin. Returns (stdout, exit code).
#[cfg(unix)]
pub fn sh(script: &str, env: &[(&str, &str)], stdin: &str) -> (String, i32) {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let mut si = child.stdin.take().unwrap();
    si.write_all(stdin.as_bytes()).unwrap();
    drop(si);
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        out.status.code().unwrap_or(-1),
    )
}
