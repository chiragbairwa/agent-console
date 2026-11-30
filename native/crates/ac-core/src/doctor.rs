//! Port of `src/doctor.ts`: the checks of `agent-console doctor` and `doctor --host`.

use std::io;
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::agents::ADAPTERS;
use crate::hostcheck::{Check as HostCheck, check_host, check_mark};
use crate::paths::{Platform, config_dir, folder_problem};
use crate::ssh::{BoxFut, HostLink, LinkOpts};
use crate::types::{Host, LinkState};

/// One doctor check. `warn` means: the check failed, but the console still works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub warn: bool,
    pub detail: String,
}

fn check(name: &str, ok: bool, warn: bool, detail: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        ok,
        warn,
        detail: detail.into(),
    }
}

/// An HTTP answer: the status code and the body text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResp {
    pub status: u16,
    pub body: String,
}

impl HttpResp {
    /// True for a 2xx status, like `Response.ok`.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// A GET call: the URL, an optional `x-ac-token` value and an optional timeout in ms.
/// An `Err` means that no answer came (the TS call threw).
pub type Fetch = Arc<
    dyn Fn(String, Option<String>, Option<u64>) -> BoxFut<'static, Result<HttpResp, String>>
        + Send
        + Sync,
>;

/// Make the link of a host in a socket folder.
pub type MakeLink = Arc<dyn Fn(&Host, &str) -> HostLink + Send + Sync>;

/// Read one folder. An error means that the folder is not readable.
pub type ReadDir = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// Print one line.
pub type Print = Arc<dyn Fn(&str) + Send + Sync>;

/// The real GET call: plain HTTP/1.0 over TCP. It handles only `http://` URLs.
pub fn real_fetch() -> Fetch {
    Arc::new(|url, token, ms| Box::pin(async move { http_get(&url, token.as_deref(), ms).await }))
}

async fn http_get(url: &str, token: Option<&str>, ms: Option<u64>) -> Result<HttpResp, String> {
    let work = async {
        let rest = url.strip_prefix("http://").ok_or("only http URLs")?;
        let (hostport, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let mut s = tokio::net::TcpStream::connect(hostport)
            .await
            .map_err(|e| e.to_string())?;
        let mut req = format!("GET {path} HTTP/1.0\r\nHost: {hostport}\r\n");
        if let Some(t) = token {
            req.push_str(&format!("x-ac-token: {t}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        s.write_all(req.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&raw);
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .ok_or("bad status line")?;
        Ok::<_, String>(HttpResp {
            status,
            body: body.to_string(),
        })
    };
    match ms {
        Some(ms) => tokio::time::timeout(Duration::from_millis(ms), work)
            .await
            .map_err(|_| "timed out".to_string())?,
        None => work.await,
    }
}

/// Find a program on a PATH string. Windows also tries the PATHEXT endings.
fn which(bin: &str, path: &str) -> Option<std::path::PathBuf> {
    let exts: Vec<String> = if cfg!(windows) {
        let pe = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
        std::iter::once(String::new())
            .chain(pe.split(';').filter(|e| !e.is_empty()).map(str::to_string))
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for e in &exts {
            let p = dir.join(format!("{bin}{e}"));
            if is_exec(&p) {
                return Some(p);
            }
        }
    }
    None
}

fn is_exec(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else {
        return false;
    };
    if !m.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// The first line of the output of `bin args`. An empty string when it cannot run.
async fn version(bin: &Path, args: &[&str]) -> String {
    let out = tokio::process::Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .trim()
            .lines()
            .next()
            .unwrap_or("")
            .to_string(),
        Err(_) => String::new(),
    }
}

/// True when nobody listens on the port.
fn port_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// True when the program on the port is Agent Console.
/// Without a token the console answers 403 "Forbidden".
async fn is_console(port: u16, get: &Fetch) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/health");
    let Ok(r) = get(url, None, Some(1000)).await else {
        return false;
    };
    let body = r.body.trim();
    match r.status {
        403 => body == "Forbidden",
        200 => serde_json::from_str::<Value>(body)
            .ok()
            .is_some_and(|v| v.get("ok") == Some(&Value::Bool(true))),
        _ => false,
    }
}

/// The options of `run_doctor`. All fields are optional.
#[derive(Clone, Default)]
pub struct DoctorOpts {
    /// The HTTP call for the port probe. The default is `real_fetch`.
    pub fetch: Option<Fetch>,
    /// The config roots and advisorCwd. macOS only: the doctor checks that it can read them.
    pub folders: Vec<String>,
    pub read_dir: Option<ReadDir>,
    pub platform: Option<Platform>,
    /// The config folder to test. The default is `paths::config_dir()`.
    pub config_dir: Option<String>,
}

/// Run the doctor. `path` is the PATH to search (default: the PATH of the process).
///
/// Ruling: the TS first check is `bun` (the bun version). Rust has no bun.
/// The check keeps the id `bun` and its place and reports the agent-console version.
pub async fn run_doctor(path: Option<&str>, port: u16, o: DoctorOpts) -> Vec<Check> {
    let mut checks = Vec::new();
    let path = path
        .map(str::to_string)
        .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
    checks.push(check(
        "bun",
        true,
        false,
        format!("agent-console {}", env!("CARGO_PKG_VERSION")),
    ));

    match which("tmux", &path) {
        Some(t) => checks.push(check("tmux", true, false, version(&t, &["-V"]).await)),
        None => checks.push(check(
            "tmux",
            false,
            false,
            "tmux not found. Install it: sudo apt install tmux",
        )),
    }

    // One check for each agent. A missing required agent is an error. Any other is a warning.
    for a in ADAPTERS.iter() {
        match which(a.bin(), &path) {
            Some(f) => checks.push(check(
                a.id(),
                true,
                false,
                version(&f, &["--version"]).await,
            )),
            None if a.required() => {
                let hint = a
                    .install_hint()
                    .map(|h| format!(" {h}"))
                    .unwrap_or_default();
                checks.push(check(
                    a.id(),
                    false,
                    false,
                    format!("{} not found on PATH.{hint}", a.bin()),
                ));
            }
            None => checks.push(check(
                a.id(),
                true,
                true,
                format!(
                    "{} not found on PATH ({} workers will not start)",
                    a.bin(),
                    a.label()
                ),
            )),
        }
    }

    let dir = o.config_dir.clone().unwrap_or_else(config_dir);
    match write_probe(&dir) {
        Ok(()) => checks.push(check("config-dir", true, false, dir)),
        Err(e) => checks.push(check("config-dir", false, false, format!("{dir}: {e}"))),
    }

    // macOS privacy blocks Desktop, Documents and Downloads for an app until the user allows it.
    let platform = o.platform.unwrap_or_else(Platform::current);
    if platform == Platform::Darwin && !o.folders.is_empty() {
        let mut seen: Vec<&String> = Vec::new();
        for f in &o.folders {
            if !seen.contains(&f) {
                seen.push(f);
            }
        }
        let default_rd = |p: &str| std::fs::read_dir(p).map(|_| ());
        let problems: Vec<String> = seen
            .iter()
            .filter_map(|d| match &o.read_dir {
                Some(rd) => folder_problem(d, |p| rd(p), Platform::Darwin),
                None => folder_problem(d, default_rd, Platform::Darwin),
            })
            .collect();
        checks.push(if problems.is_empty() {
            check(
                "folders",
                true,
                false,
                "the roots and advisorCwd are readable",
            )
        } else {
            check("folders", true, true, problems.join(" "))
        });
    }

    if port_free(port) {
        checks.push(check("port", true, false, format!("{port} is free")));
    } else {
        let get = o.fetch.clone().unwrap_or_else(real_fetch);
        if is_console(port, &get).await {
            checks.push(check(
                "port",
                true,
                false,
                format!("{port} used by the running Agent Console"),
            ));
        } else {
            checks.push(check(
                "port",
                false,
                false,
                format!("{port} is in use (is agent-console already running?)"),
            ));
        }
    }
    checks
}

/// Make the folder when it is missing. Then test that it is writable (like `access(W_OK)`).
/// Ruling: the error text is the text of the OS error, not the Node `EACCES: ...` message.
fn write_probe(dir: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(dir)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid path"))?;
        // SAFETY: `c` is a valid C string for the whole call.
        if unsafe { libc::access(c.as_ptr(), libc::W_OK) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(unix))]
    if std::fs::metadata(dir)?.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "permission denied",
        ));
    }
    Ok(())
}

fn default_print() -> Print {
    Arc::new(|l: &str| println!("{l}"))
}

fn print_check(print: &(dyn Fn(&str) + Send + Sync), c: &HostCheck) {
    print(&format!("{} {:<11} {}", check_mark(c), c.id, c.text));
}

/// Connect one host, print its checks, disconnect. Returns the exit code.
pub async fn run_host_doctor(
    link: Option<&HostLink>,
    id: &str,
    console_port: u16,
    print: &(dyn Fn(&str) + Send + Sync),
) -> i32 {
    let Some(link) = link else {
        print(&format!("✗ unknown host {id}"));
        return 1;
    };
    link.connect().await;
    let checks = if link.state() == LinkState::Up {
        check_host(link, console_port).await
    } else {
        vec![HostCheck {
            id: "ssh".into(),
            ok: false,
            warn: false,
            text: link.last_error().unwrap_or_else(|| "connect failed".into()),
        }]
    };
    link.disconnect().await;
    for c in &checks {
        print_check(print, c);
    }
    if checks.iter().all(|c| c.ok) { 0 } else { 1 }
}

/// The options of `host_doctor`.
#[derive(Clone)]
pub struct HostDoctorOpts {
    pub hosts: Vec<Host>,
    pub port: u16,
    pub token: String,
    /// The socket folder of the console. The CLI uses a private folder inside it.
    pub sock_dir: String,
    pub fetch: Option<Fetch>,
    pub make_link: Option<MakeLink>,
    pub print: Option<Print>,
}

/// `doctor --host <id>`. A running console owns the master and the tunnel, so ask it first.
/// Only when no console runs, start a private master. Its -O exit cannot stop the master of a console.
pub async fn host_doctor(id: &str, o: HostDoctorOpts) -> i32 {
    let print = o.print.clone().unwrap_or_else(default_print);
    let get = o.fetch.clone().unwrap_or_else(real_fetch);
    let base = format!("http://127.0.0.1:{}", o.port);
    let token = Some(o.token.clone());
    let running = matches!(
        get(format!("{base}/api/health"), token.clone(), Some(1000)).await,
        Ok(r) if r.ok()
    );
    if running {
        let enc = encode_component(id);
        let r = match get(format!("{base}/api/hosts/{enc}/check"), token, None).await {
            Ok(r) => r,
            Err(e) => {
                print(&format!("✗ the console did not answer: {e}"));
                return 1;
            }
        };
        if r.status == 404 {
            print(&format!("✗ unknown host {id}"));
            return 1;
        }
        if !r.ok() {
            print(&format!(
                "✗ the console refused the check (HTTP {})",
                r.status
            ));
            return 1;
        }
        let checks = parse_checks(&r.body);
        for c in &checks {
            print_check(&*print, c);
        }
        if checks.first().is_some_and(|c| c.id == "ssh" && !c.ok) {
            print("  Connect the host in the console, then run the doctor again.");
        }
        return if checks.iter().all(|c| c.ok) { 0 } else { 1 };
    }
    let Some(host) = o.hosts.iter().find(|h| h.id == id) else {
        return run_host_doctor(None, id, o.port, &*print).await;
    };
    let dir = format!("{}/doctor-{}", o.sock_dir, std::process::id());
    let link = match &o.make_link {
        Some(m) => m(host, &dir),
        None => HostLink::new(host.clone(), LinkOpts::new(o.port, dir.clone())),
    };
    let code = run_host_doctor(Some(&link), id, o.port, &*print).await;
    let _ = std::fs::remove_dir_all(&dir);
    code
}

/// Read the check list of the console answer. A bad body gives an empty list.
fn parse_checks(body: &str) -> Vec<HostCheck> {
    let Ok(Value::Array(a)) = serde_json::from_str::<Value>(body) else {
        return vec![];
    };
    a.iter()
        .map(|v| HostCheck {
            id: v["id"].as_str().unwrap_or("").to_string(),
            ok: v["ok"].as_bool().unwrap_or(false),
            warn: v["warn"].as_bool().unwrap_or(false),
            text: v["text"].as_str().unwrap_or("").to_string(),
        })
        .collect()
}

/// Like `encodeURIComponent`.
fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
