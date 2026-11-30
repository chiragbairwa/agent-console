//! Port of `src/ssh.ts`: one SSH control master for each host, plus the reverse tunnel.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use anyhow::{Result, bail};

use crate::paths::config_dir;
use crate::shq::sh_join;
use crate::types::{Host, LinkState};

/// The result of one command. A non-zero code is a result, not an error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecResult {
    pub out: String,
    pub err: String,
    pub code: i32,
}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Runs a command (`cmd[0]` is the program) with optional stdin and timeout in ms.
/// The TS `Spawner` type.
pub type Spawner = Arc<
    dyn Fn(Vec<String>, Option<String>, Option<u64>) -> BoxFut<'static, ExecResult> + Send + Sync,
>;

/// The folder of the control sockets.
pub fn default_sock_dir() -> String {
    Path::new(&config_dir())
        .join("ssh")
        .to_string_lossy()
        .into_owned()
}

/// How often an up link asks its master if it still runs.
pub const WATCH_MS: u64 = 15000;

/// The function that stops a timer.
pub type Stop = Box<dyn FnOnce() + Send>;
/// Run fn every ms. Returns a function that stops it.
pub type Every = Arc<dyn Fn(Arc<dyn Fn() + Send + Sync>, u64) -> Stop + Send + Sync>;

/// The real timer. It needs a Tokio runtime.
pub fn real_every() -> Every {
    Arc::new(|f, ms| {
        let task = tokio::spawn(async move {
            let d = Duration::from_millis(ms);
            let mut t = tokio::time::interval_at(tokio::time::Instant::now() + d, d);
            loop {
                t.tick().await;
                f();
            }
        });
        Box::new(move || task.abort())
    })
}

/// The options of a link. Use `LinkOpts::new` and then set the optional fields.
#[derive(Clone)]
pub struct LinkOpts {
    pub console_port: u16,
    pub sock_dir: String,
    pub spawn: Option<Spawner>,
    pub now: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    pub timeout_ms: Option<u64>,
    /// The timer of the master watch. Tests inject one.
    pub every: Option<Every>,
    pub watch_ms: Option<u64>,
}

impl LinkOpts {
    pub fn new(console_port: u16, sock_dir: impl Into<String>) -> Self {
        LinkOpts {
            console_port,
            sock_dir: sock_dir.into(),
            spawn: None,
            now: None,
            timeout_ms: None,
            every: None,
            watch_ms: None,
        }
    }
}

/// The real spawner. It never runs in tests: they inject a fake.
pub fn real_spawner(default_ms: u64) -> Spawner {
    Arc::new(move |cmd, stdin, ms| {
        Box::pin(async move {
            let timeout = Duration::from_millis(ms.unwrap_or(default_ms));
            match tokio::time::timeout(timeout, run_process(cmd, stdin)).await {
                Ok(r) => r,
                Err(_) => ExecResult {
                    out: String::new(),
                    err: "timed out".into(),
                    code: 124,
                },
            }
        })
    })
}

async fn run_process(cmd: Vec<String>, stdin: Option<String>) -> ExecResult {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let Some((prog, args)) = cmd.split_first() else {
        return ExecResult {
            out: String::new(),
            err: "empty command".into(),
            code: 127,
        };
    };
    let mut c = tokio::process::Command::new(prog);
    c.args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // The child ends when the timeout drops this future.
        .kill_on_drop(true);
    let mut child = match c.spawn() {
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
        // A child that closes stdin early is not an error.
        let _ = si.write_all(text.as_bytes()).await;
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
}

/// A listener of state events. It gets the new state.
pub type StateListener = Arc<dyn Fn(LinkState) + Send + Sync>;

struct St {
    state: LinkState,
    host: Host,
    latency_ms: Option<u64>,
    last_error: Option<String>,
    want_down: bool,
    spawn: Spawner,
    home_cache: Option<String>,
    stop_watch: Option<Stop>,
    checking: bool,
    listeners: Vec<StateListener>,
}

struct Inner {
    console_port: u16,
    sock_dir: String,
    timeout_ms: u64,
    every: Every,
    watch_ms: u64,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    st: Mutex<St>,
}

/// One SSH control master for one host, plus the reverse tunnel.
/// A clone is another handle to the same link. State changes go to the listeners.
#[derive(Clone)]
pub struct HostLink {
    i: Arc<Inner>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl HostLink {
    pub fn new(host: Host, o: LinkOpts) -> Self {
        let timeout_ms = o.timeout_ms.unwrap_or(20000);
        let spawn = o.spawn.unwrap_or_else(|| real_spawner(timeout_ms));
        HostLink {
            i: Arc::new(Inner {
                console_port: o.console_port,
                sock_dir: o.sock_dir,
                timeout_ms,
                every: o.every.unwrap_or_else(real_every),
                watch_ms: o.watch_ms.unwrap_or(WATCH_MS),
                now: o.now.unwrap_or_else(|| Arc::new(now_ms)),
                st: Mutex::new(St {
                    state: LinkState::Down,
                    host,
                    latency_ms: None,
                    last_error: None,
                    want_down: false,
                    spawn,
                    home_cache: None,
                    stop_watch: None,
                    checking: false,
                    listeners: vec![],
                }),
            }),
        }
    }

    fn st(&self) -> MutexGuard<'_, St> {
        self.i.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> LinkState {
        self.st().state
    }
    /// The profile. The pool changes it in place when only the cosmetic fields change.
    pub fn host(&self) -> Host {
        self.st().host.clone()
    }
    pub fn set_host(&self, h: Host) {
        self.st().host = h;
    }
    pub fn latency_ms(&self) -> Option<u64> {
        self.st().latency_ms
    }
    pub fn last_error(&self) -> Option<String> {
        self.st().last_error.clone()
    }
    /// True after `disconnect` and before the next `connect`. The pool does not reconnect then.
    pub fn want_down(&self) -> bool {
        self.st().want_down
    }
    /// Add a listener of the 'state' event.
    pub fn on_state(&self, f: StateListener) {
        self.st().listeners.push(f);
    }
    /// Replace the spawner. Tests use it to change the answers after a connect.
    pub fn set_spawner(&self, s: Spawner) {
        self.st().spawn = s;
    }

    pub fn sock(&self) -> String {
        format!("{}/{}.sock", self.i.sock_dir, self.st().host.id)
    }
    pub fn tunnel_port(&self) -> u16 {
        self.st().host.tunnel_port.unwrap_or(self.i.console_port)
    }

    pub fn master_args(&self) -> Vec<String> {
        let h = self.host();
        let mut a: Vec<String> = [
            "ssh",
            "-M",
            "-N",
            "-f",
            "-o",
            "ControlPersist=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "BatchMode=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ConnectTimeout=10",
            "-S",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        a.push(self.sock());
        a.push("-R".into());
        a.push(format!(
            "127.0.0.1:{}:127.0.0.1:{}",
            self.tunnel_port(),
            self.i.console_port
        ));
        if let Some(p) = h.port.filter(|p| *p != 0) {
            a.extend(["-p".into(), p.to_string()]);
        }
        if let Some(f) = h.identity_file.as_ref().filter(|f| !f.is_empty()) {
            a.extend(["-i".into(), f.clone()]);
        }
        if let Some(j) = h.jump.as_ref().filter(|j| !j.is_empty()) {
            a.extend(["-J".into(), j.clone()]);
        }
        a.push(h.ssh);
        a
    }

    /// The home folder on the host. Read once, then cached.
    pub async fn home(&self) -> Result<String> {
        if let Some(h) = self.st().home_cache.clone() {
            return Ok(h);
        }
        let r = self
            .exec(&["sh", "-c", "printf %s \"$HOME\""], None, None)
            .await?;
        let h = r.out.trim().to_string();
        if r.code != 0 || !h.starts_with('/') {
            bail!("could not read the home folder on {}", self.host().name);
        }
        self.st().home_cache = Some(h.clone());
        Ok(h)
    }

    pub fn ssh_args<S: AsRef<str>>(&self, remote: &[S], tty: bool) -> Vec<String> {
        let mut a: Vec<String> = ["ssh", "-S"].iter().map(|s| s.to_string()).collect();
        a.push(self.sock());
        a.extend(["-o".into(), "BatchMode=yes".into()]);
        if tty {
            a.push("-t".into());
        }
        a.extend([self.host().ssh, "--".into(), sh_join(remote)]);
        a
    }

    /// Run one command. A spawner that never answers ends as code 124 after the timeout.
    async fn run(
        &self,
        cmd: Vec<String>,
        stdin: Option<String>,
        timeout_ms: Option<u64>,
    ) -> ExecResult {
        let ms = timeout_ms.unwrap_or(self.i.timeout_ms);
        let spawn = self.st().spawn.clone();
        match tokio::time::timeout(Duration::from_millis(ms + 500), spawn(cmd, stdin, Some(ms)))
            .await
        {
            Ok(r) => r,
            Err(_) => ExecResult {
                out: String::new(),
                err: "timed out".into(),
                code: 124,
            },
        }
    }

    fn set(&self, s: LinkState) {
        let mut stop = None;
        let mut start = false;
        let listeners = {
            let mut g = self.st();
            g.state = s;
            // Only an up link has a master to watch.
            if s == LinkState::Up {
                start = g.stop_watch.is_none();
            } else {
                stop = g.stop_watch.take();
            }
            g.listeners.clone()
        };
        if let Some(f) = stop {
            f();
        }
        if start {
            let weak: Weak<Inner> = Arc::downgrade(&self.i);
            let cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                if let Some(i) = weak.upgrade() {
                    let l = HostLink { i };
                    tokio::spawn(async move { l.watch_once().await });
                }
            });
            let stopper = (self.i.every)(cb, self.i.watch_ms);
            let mut g = self.st();
            if g.stop_watch.is_none() && g.state == LinkState::Up {
                g.stop_watch = Some(stopper);
            } else {
                drop(g);
                stopper();
            }
        }
        for l in listeners {
            l(s);
        }
    }

    fn check_args(&self) -> Vec<String> {
        vec![
            "ssh".into(),
            "-S".into(),
            self.sock(),
            "-O".into(),
            "check".into(),
            self.host().ssh,
        ]
    }

    /// Ask the master if it still runs. A master that does not answer makes the link go to 'error'.
    pub async fn watch_once(&self) {
        {
            let mut g = self.st();
            if g.state != LinkState::Up || g.checking {
                return;
            }
            g.checking = true;
        }
        let r = self.run(self.check_args(), None, None).await;
        self.st().checking = false;
        if r.code != 0 {
            self.lost();
        }
    }

    /// The master is gone. The pool then reconnects, and the registry marks the workers offline.
    fn lost(&self) {
        let (up, down) = {
            let g = self.st();
            (g.state == LinkState::Up, g.want_down)
        };
        if !up || down {
            return;
        }
        self.fail(format!("{} lost the connection", self.host().name));
    }

    fn fail(&self, msg: String) {
        {
            let mut g = self.st();
            g.last_error = Some(msg);
            g.latency_ms = None;
        }
        self.set(LinkState::Error);
    }

    fn explain(&self, err: &str, code: i32) -> String {
        let name = self.host().name;
        if code == 124 {
            return format!("{name} did not answer in time");
        }
        let low = err.to_lowercase();
        if low.contains("remote port forwarding failed") {
            return format!(
                "Tunnel port {} is in use on {name}. Change \"Tunnel port\" in the host profile.",
                self.tunnel_port()
            );
        }
        if low.contains("permission denied") {
            return format!(
                "{name} refused the login. Use ssh-agent or a key file. The console does not use passwords."
            );
        }
        let last = err.trim().rsplit('\n').next().unwrap_or("");
        if last.is_empty() {
            format!("{name} connect failed")
        } else {
            last.to_string()
        }
    }

    pub async fn connect(&self) {
        {
            let mut g = self.st();
            if matches!(g.state, LinkState::Connecting | LinkState::Up) {
                return;
            }
            g.last_error = None;
            g.want_down = false;
        }
        self.set(LinkState::Connecting);
        if let Err(msg) = self.connect_steps().await {
            self.fail(msg);
        }
    }

    /// The steps of `connect`. An Err is a thrown error in the TS. A step that fails by itself calls `fail`.
    async fn connect_steps(&self) -> std::result::Result<(), String> {
        let dir = self.i.sock_dir.clone();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // The mode applies to a folder that this call made. Same as the TS (mode on mkdir).
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        // A master from an earlier run (a crash or kill -9) holds the tunnel port. Stop it first.
        let old = self.run(self.check_args(), None, None).await;
        if self.want_down() {
            self.abort().await;
            return Ok(());
        }
        if old.code == 0 {
            self.kill_master().await;
        } else if Path::new(&self.sock()).exists() {
            let _ = std::fs::remove_file(self.sock());
        }
        if self.want_down() {
            self.abort().await;
            return Ok(());
        }
        let m = self.run(self.master_args(), None, None).await;
        if self.want_down() {
            self.abort().await;
            return Ok(());
        }
        if m.code != 0 {
            self.fail(self.explain(&m.err, m.code));
            return Ok(());
        }
        let chk = self.run(self.check_args(), None, None).await;
        if self.want_down() {
            self.abort().await;
            return Ok(());
        }
        if chk.code != 0 {
            self.kill_master().await;
            self.fail(self.explain(&chk.err, chk.code));
            return Ok(());
        }
        let t0 = (self.i.now)();
        let p = self
            .run(self.ssh_args(&["echo", "ok"], false), None, None)
            .await;
        if self.want_down() {
            self.abort().await;
            return Ok(());
        }
        if p.code != 0 || p.out.trim() != "ok" {
            self.kill_master().await;
            let msg = if p.code == 124 {
                self.explain("", 124)
            } else {
                let e = self.explain(&p.err, 1);
                if e.is_empty() {
                    format!("{} did not answer the probe", self.host().name)
                } else {
                    e
                }
            };
            self.fail(msg);
            return Ok(());
        }
        self.st().latency_ms = Some((self.i.now)().saturating_sub(t0));
        self.set(LinkState::Up);
        Ok(())
    }

    /// `disconnect` came during `connect`. Stop the master and end in 'down'.
    async fn abort(&self) {
        self.kill_master().await;
        let was = {
            let mut g = self.st();
            g.latency_ms = None;
            g.state
        };
        if was != LinkState::Down {
            self.set(LinkState::Down);
        }
    }

    /// Best effort: stop a master that started but is not usable.
    async fn kill_master(&self) {
        let host = self.host().ssh;
        self.run(
            vec![
                "ssh".into(),
                "-S".into(),
                self.sock(),
                "-O".into(),
                "exit".into(),
                host,
            ],
            None,
            None,
        )
        .await;
    }

    pub async fn disconnect(&self) {
        self.st().want_down = true;
        self.kill_master().await;
        self.st().latency_ms = None;
        self.set(LinkState::Down);
    }

    /// Run a command on the host. Fails when the link is not up.
    pub async fn exec<S: AsRef<str>>(
        &self,
        remote: &[S],
        stdin: Option<&str>,
        timeout_ms: Option<u64>,
    ) -> Result<ExecResult> {
        if self.state() != LinkState::Up {
            bail!("{} is not connected", self.host().name);
        }
        let r = self
            .run(
                self.ssh_args(remote, false),
                stdin.map(str::to_string),
                timeout_ms,
            )
            .await;
        // ssh itself exits with 255 when it cannot reach the host.
        if r.code == 255 {
            self.lost();
        }
        Ok(r)
    }
}

/// A `Spawner` that runs each command on the host through `link`. When the
/// link is not up, the result has code 1 and the error text (no `Err`), as
/// the TS runners do with `catch`.
pub fn link_spawner(link: &HostLink) -> Spawner {
    let link = link.clone();
    Arc::new(
        move |cmd: Vec<String>, stdin: Option<String>, timeout: Option<u64>| {
            let link = link.clone();
            Box::pin(async move {
                match link.exec(&cmd, stdin.as_deref(), timeout).await {
                    Ok(r) => r,
                    Err(e) => ExecResult {
                        out: String::new(),
                        err: e.to_string(),
                        code: 1,
                    },
                }
            })
        },
    )
}
