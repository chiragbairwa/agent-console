//! The app shell: window frame memory, finding and starting the console
//! server, one running copy, and the tray title. The same rules as the
//! Electrobun app (`desktop/src/bun/index.ts`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use ac_client::Endpoint;
use ac_client::config::config_dir;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Default for Frame {
    fn default() -> Self {
        Frame {
            x: 80.,
            y: 60.,
            width: 1400.,
            height: 900.,
        }
    }
}

pub fn frame_file() -> PathBuf {
    config_dir().join("desktop-window.json")
}

/// The saved frame, or the default when the file is missing, bad or too small.
pub fn load_frame(path: &Path) -> Frame {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Frame>(&t).ok())
        .filter(|f| {
            [f.x, f.y, f.width, f.height].iter().all(|v| v.is_finite())
                && f.width >= 400.
                && f.height >= 300.
        })
        .unwrap_or_default()
}

/// Write the frame when it changed. True when it wrote.
pub fn save_frame(path: &Path, f: &Frame) -> bool {
    let j = serde_json::to_string(f).expect("a frame is JSON");
    if std::fs::read_to_string(path).ok().as_deref() == Some(j.as_str()) {
        return false;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, j).is_ok()
}

/// The `ayojak` command: `AYOJAK_BIN` (or the old `AGENT_CONSOLE_BIN`), then `PATH`, then
/// `~/.local/bin`. An install from before v1.0.0 has only `agent-console`: look for it after `ayojak`.
pub fn console_bin(
    env_bin: Option<&str>,
    path: Option<String>,
    home: &Path,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let names: [&str; 2] = if cfg!(windows) {
        ["ayojak.exe", "agent-console.exe"]
    } else {
        ["ayojak", "agent-console"]
    };
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(b) = env_bin.filter(|b| !b.is_empty()) {
        c.push(PathBuf::from(b));
    }
    for exe in names {
        if let Some(p) = &path {
            c.extend(std::env::split_paths(p).map(|d| d.join(exe)));
        }
        c.push(home.join(".local").join("bin").join(exe));
    }
    c.into_iter().find(|p| exists(p))
}

/// The value of `AYOJAK_BIN`, else of the old `AGENT_CONSOLE_BIN`.
pub fn env_console_bin() -> Option<String> {
    ["AYOJAK_BIN", "AGENT_CONSOLE_BIN"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
}

pub fn tray_title(needs: usize) -> String {
    if needs == 0 {
        "Ayojak".into()
    } else {
        format!("Ayojak ({needs})")
    }
}

/// Make sure the console server runs. When `/api/health` fails, start
/// `ayojak serve --no-open` in its own session, log to `serve.log`,
/// and wait up to 15 s. Returns the error text for the window, or `None`.
/// Blocking: call it from a background thread.
pub fn ensure_console() -> Option<String> {
    if health(&Endpoint::from_env_and_config()) {
        return None;
    }
    let home = ac_client::config::home();
    let Some(bin) = console_bin(
        env_console_bin().as_deref(),
        std::env::var("PATH").ok(),
        &home,
        |p| p.is_file(),
    ) else {
        return Some(
            "The ayojak command was not found. Install it with: bun run install-bin".into(),
        );
    };
    let dir = config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let log_path = dir.join("serve.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok();
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(["serve", "--no-open"])
        .stdin(std::process::Stdio::null());
    if let Some(l) = log {
        if let Ok(l2) = l.try_clone() {
            cmd.stdout(l2);
        }
        cmd.stderr(l);
    }
    detach(&mut cmd);
    if cmd.spawn().is_err() {
        return Some(format!(
            "The console did not start. See {}.",
            log_path.display()
        ));
    }
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(250));
        // The token file appears at the first start: read the endpoint again.
        if health(&Endpoint::from_env_and_config()) {
            return None;
        }
    }
    Some(format!(
        "The console did not start. See {}.",
        log_path.display()
    ))
}

#[cfg(unix)]
fn detach(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // A new session (setsid): the server keeps running when the app quits.
    unsafe {
        cmd.pre_exec(|| {
            libc_setsid();
            Ok(())
        });
    }
}

#[cfg(unix)]
fn libc_setsid() {
    unsafe extern "C" {
        fn setsid() -> i32;
    }
    unsafe {
        setsid();
    }
}

#[cfg(windows)]
fn detach(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

/// A plain HTTP GET of /api/health with a 1 s timeout (no async runtime needed).
pub fn health(ep: &Endpoint) -> bool {
    use std::io::{Read, Write};
    let Some(addr) = ep.base.strip_prefix("http://") else {
        return false;
    };
    let Ok(sock) = addr.parse::<std::net::SocketAddr>() else {
        return false;
    };
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&sock, Duration::from_secs(1)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let req = format!(
        "GET /api/health HTTP/1.1\r\nHost: {addr}\r\nx-ac-token: {}\r\nConnection: close\r\n\r\n",
        ep.token
    );
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 16];
    matches!(s.read(&mut buf), Ok(n) if n >= 12 && &buf[9..12] == b"200")
}

/// One running copy. The first copy listens on `desktop.sock` (Unix) and
/// calls `on_open` for each "open" line. A second copy sends "open" and
/// gets `false`: it must exit.
#[cfg(unix)]
pub fn single_instance(on_open: impl Fn() + Send + 'static) -> bool {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    let sock = config_dir().join("desktop.sock");
    if let Ok(mut s) = UnixStream::connect(&sock) {
        let _ = s.write_all(b"open\n");
        return false;
    }
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::create_dir_all(config_dir());
    let Ok(l) = UnixListener::bind(&sock) else {
        return true;
    };
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut line = String::new();
            let _ = BufReader::new(s).read_line(&mut line);
            if line.contains("open") {
                on_open();
            }
        }
    });
    true
}

#[cfg(windows)]
pub fn single_instance(_on_open: impl Fn() + Send + 'static) -> bool {
    // Windows: a named pipe comes with the Windows build check (phase 4).
    true
}
