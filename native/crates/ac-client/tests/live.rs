//! Live tests against either console server. Run the Bun baseline with:
//! `bun run build` in the repo root, then `AC_TEST_LIVE=1 cargo test -p ac-client -- --ignored`.
//! Set `AC_TEST_SERVER_BIN` to the absolute path of a built Rust CLI to use that binary.
//! Each test uses a free port, temporary config and a private tmux socket.

#![cfg(unix)]

use std::process::{Child, Command as Proc, Stdio};
use std::time::{Duration, Instant};

use ac_client::{ClientEvent, ConnState, Endpoint, StateEvent, start};

struct Server {
    child: Child,
    dir: std::path::PathBuf,
    port: u16,
}

fn repo_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn socket(dir: &std::path::Path) -> String {
    format!("ac-live-{}", dir.file_name().unwrap().to_string_lossy())
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

impl Server {
    fn start(dir: &std::path::Path, port: u16) -> Server {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("config.json"),
            format!(
                r#"{{"port":{port},"roots":["/tmp"],"advisorCwd":"/tmp","advisorDigestMin":0}}"#
            ),
        )
        .unwrap();
        // A stub `claude`: the advisor never starts the real one (no tokens, no
        // session files). HOME is the temp dir, so the server does not put the
        // real ~/.local/bin before the stub.
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let stub = bin.join("claude");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\ntouch '{}'\nexec sleep 3600\n",
                dir.join("stub-ran").display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let binary = std::env::var_os("AC_TEST_SERVER_BIN")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| repo_root().join("dist/agent-console"));
        let child = Proc::new(&binary)
            .args(["serve", "--no-open"])
            .current_dir(dir)
            .env("HOME", dir)
            // With an empty HOME, zsh would start its new-user wizard in the PATH probe.
            .env("SHELL", "/bin/sh")
            .env("PATH", path)
            .env("AC_CONFIG_DIR", dir)
            .env("AC_PORT", port.to_string())
            // A private tmux server: the test never touches the real sessions.
            .env("AC_TMUX_SOCKET", socket(dir))
            .stdout(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("could not start {}: {e}", binary.display()));
        let s = Server {
            child,
            dir: dir.to_path_buf(),
            port,
        };
        let t = Instant::now();
        while !s.dir.join("token").exists() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            s.dir.join("token").exists(),
            "server did not create its token: {}",
            binary.display()
        );
        s
    }
    fn endpoint(&self) -> Endpoint {
        let token = std::fs::read_to_string(self.dir.join("token"))
            .unwrap()
            .trim()
            .to_string();
        Endpoint {
            base: format!("http://127.0.0.1:{}", self.port),
            token,
        }
    }
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
        let _ = Proc::new("tmux")
            .args(["-L", &socket(&self.dir), "kill-server"])
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_dir_all(&self.dir);
        // tmux leaves the socket file of the stopped server.
        let _ = Proc::new("sh")
            .args([
                "-c",
                r#"rm -f "${TMUX_TMPDIR:-/tmp}/tmux-$(id -u)/$1""#,
                "sh",
                &socket(&self.dir),
            ])
            .status();
    }
}

fn next(
    rx: &async_channel::Receiver<ClientEvent>,
    within: Duration,
    f: impl Fn(&ClientEvent) -> bool,
) -> bool {
    // Never blocks past the deadline.
    let t = Instant::now();
    while t.elapsed() < within {
        match rx.try_recv() {
            Ok(e) if f(&e) => return true,
            Ok(_) => {}
            Err(async_channel::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(_) => return false,
        }
    }
    false
}

fn live() -> bool {
    std::env::var("AC_TEST_LIVE").is_ok()
}

#[test]
#[ignore]
fn live_snapshot_first() {
    if !live() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ac-live-a-{}", std::process::id()));
    let srv = Server::start(&dir, free_port());
    let (_tx, rx) = start(srv.endpoint());
    assert!(next(&rx, Duration::from_secs(10), |e| matches!(
        e,
        ClientEvent::Connection(ConnState::Up)
    )));
    assert!(next(&rx, Duration::from_secs(5), |e| matches!(
        e,
        ClientEvent::State(StateEvent::Snapshot(_))
    )));
    // The advisor ran the stub, not the real claude.
    let t = Instant::now();
    while !srv.dir.join("stub-ran").exists() && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        srv.dir.join("stub-ran").exists(),
        "the advisor did not run the stub claude"
    );
}

#[test]
#[ignore]
fn client_reconnects_after_server_restart() {
    if !live() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ac-live-b-{}", std::process::id()));
    let port = free_port();
    let mut srv = Server::start(&dir, port);
    let (_tx, rx) = start(srv.endpoint());
    assert!(next(&rx, Duration::from_secs(10), |e| matches!(
        e,
        ClientEvent::State(StateEvent::Snapshot(_))
    )));
    srv.kill();
    assert!(next(&rx, Duration::from_secs(5), |e| matches!(
        e,
        ClientEvent::Connection(ConnState::Reconnecting)
    )));
    let _srv2 = Server::start(&dir, port);
    assert!(next(&rx, Duration::from_secs(10), |e| matches!(
        e,
        ClientEvent::Connection(ConnState::Up)
    )));
    assert!(next(&rx, Duration::from_secs(5), |e| matches!(
        e,
        ClientEvent::State(StateEvent::Snapshot(_))
    )));
}
