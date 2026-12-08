//! Port of `src/serve.ts`: start the console. It starts the store, the host pool, the registry,
//! the server, the advisor and the timers. It runs until SIGINT or SIGTERM.

use std::sync::Arc;
use std::time::Duration;

use ac_core::advisor::{ADVISOR_PROMPT, REVIEWER_PROMPT, ensure_advisor};
use ac_core::digest::Digest;
use ac_core::hostpool::{HostPool, PoolOpts, TmuxPool};
use ac_core::paths::{LoginShellOpts, Platform, login_shell_path, server_path};
use ac_core::ssh::default_sock_dir;
use ac_core::store::Store;
use ac_core::tmux::{Tmux, TmuxApi};
use ac_core::workers::{Registry, RegistryOpts};
use anyhow::Result;

use crate::appwindow::{UiKind, UiOpts, ui_command};
use crate::routes::{ServerHandle, ServerOpts, start_server};

/// How hooks and MCP call back into this program: the binary itself.
pub fn self_command() -> Vec<String> {
    // The mounted or extracted executable disappears when the AppImage exits.
    #[cfg(target_os = "linux")]
    if let Some(bundle) = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from)
        && bundle.is_absolute()
        && bundle.is_file()
    {
        return vec![bundle.to_string_lossy().into_owned()];
    }

    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "ayojak".into());
    vec![exe]
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

/// Resolve true as soon as `count()` is more than 0, or false after `ms`.
pub async fn wait_for_page(count: impl Fn() -> usize, ms: u64) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_millis(ms);
    while tokio::time::Instant::now() < end {
        if count() > 0 {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    count() > 0
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Import the shell path before the process starts its application threads.
pub fn prepare_process_path() -> Result<()> {
    if Platform::current() != Platform::Win32 {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let path = rt.block_on(server_path(
            std::env::var("PATH").ok().as_deref(),
            login_shell_path(LoginShellOpts::default()),
        ));
        drop(rt);
        // SAFETY: the executable calls this before starting a multithreaded runtime or GPUI.
        unsafe { std::env::set_var("PATH", path) };
    }
    Ok(())
}

/// A console owned by the current process. Its workers remain alive when it stops.
pub struct RunningConsole {
    pub server: Arc<ServerHandle>,
    pub base: String,
    pub token: String,
    pub socket: String,
    hosts: HostPool,
    registry: Registry,
    poll: tokio::task::JoinHandle<()>,
    digest: Option<tokio::task::JoinHandle<()>>,
    auto_connect: tokio::task::JoinHandle<()>,
}

/// Move the old config folder to `~/.config/ayojak` before anything opens a file in it.
/// Only when `AC_CONFIG_DIR` is not set and the port is free: then no other console uses the folder.
fn migrate_config_folder() {
    if std::env::var_os("AC_CONFIG_DIR").is_some_and(|d| !d.is_empty()) {
        return;
    }
    let port = ac_core::store::port_from_env(Store::from_env().load_config().port);
    if std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
        return;
    }
    match ac_core::paths::migrate_config_dir(&ac_core::paths::home_dir()) {
        Ok(Some(new)) => {
            println!("Moved the config folder to {new}. The old path is a link to it.")
        }
        Ok(None) => {}
        Err(e) => eprintln!("The config folder was not moved: {e}. The old folder stays in use."),
    }
}

pub async fn start_console() -> Result<RunningConsole> {
    migrate_config_folder();
    let store = Store::from_env();
    let cfg = store.load_config();
    let port = ac_core::store::port_from_env(cfg.port);
    let token = store.try_get_token()?;
    let tmux = Arc::new(Tmux::new(
        &std::env::var("AC_TMUX_SOCKET").unwrap_or_else(|_| "agent-console".into()),
    ));
    let url = format!("http://127.0.0.1:{port}");
    let hosts = HostPool::new(
        cfg.hosts.clone().unwrap_or_default(),
        PoolOpts::new(port, default_sock_dir()),
    );
    let pool = TmuxPool::new(tmux.clone(), hosts.clone());
    let mut o = RegistryOpts::new(self_command(), url.clone(), token.clone());
    o.hosts = Some(hosts.clone());
    o.advisor_prompt = Some(ADVISOR_PROMPT.clone());
    o.reviewer_prompt = Some(REVIEWER_PROMPT.to_string());
    let reg = Registry::new(pool, cfg.clone(), o);
    reg.discover().await?;
    // Sessions from before a restart get the current options too.
    tmux.configure().await?;
    let server = start_server(ServerOpts {
        reg: reg.clone(),
        cfg: cfg.clone(),
        token: token.clone(),
        port,
        hosts: Some(hosts.clone()),
        hostname: None,
    })
    .await?;
    let auto_connect = {
        let hosts = hosts.clone();
        tokio::spawn(async move { hosts.connect_auto().await })
    };
    if let Err(e) = ensure_advisor(&reg, &cfg).await {
        eprintln!("advisor did not start: {e}");
    }
    let poll = {
        let reg = reg.clone();
        tokio::spawn(async move {
            let mut iv = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(3),
                Duration::from_secs(3),
            );
            loop {
                iv.tick().await;
                reg.poll_linked(None);
            }
        })
    };
    let digest = if cfg.advisor_digest_min > 0.0 {
        let reg = reg.clone();
        let period = Duration::from_millis((cfg.advisor_digest_min * 60_000.0) as u64);
        Some(tokio::spawn(async move {
            let mut d = Digest::new(&reg, Box::new(now_ms));
            let mut iv = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            loop {
                iv.tick().await;
                d.tick().await;
            }
        }))
    } else {
        None
    };

    Ok(RunningConsole {
        server: Arc::new(server),
        base: url,
        token,
        socket: tmux.socket(),
        hosts,
        registry: reg,
        poll,
        digest,
        auto_connect,
    })
}

impl RunningConsole {
    pub async fn shutdown(self) {
        self.poll.abort();
        self.auto_connect.abort();
        if let Some(digest) = self.digest {
            digest.abort();
        }
        let hosts = self.hosts.all();
        let links = futures_util::future::join_all(hosts.iter().map(|link| link.disconnect()));
        let _ = tokio::time::timeout(Duration::from_secs(3), links).await;
        self.registry.flush();
        self.server.stop();
    }
}

/// Run the console. It returns 0 after a signal.
pub async fn serve(args: &[String]) -> Result<i32> {
    let console = start_console().await?;
    let open = format!("{}/?token={}", console.base, console.token);
    println!("Ayojak: {open}");
    println!("Sessions: tmux -L {} ls", console.socket);
    // Give a previously-open browser tab a chance to reconnect.
    let browser = (!args.iter().any(|a| a == "--no-open")).then(|| {
        let server = console.server.clone();
        tokio::spawn(async move {
            if wait_for_page(|| server.state_subscribers(), 4000).await {
                println!("An open page reconnected; no new tab.");
            } else {
                let ui = ui_command(&open, &UiOpts::default());
                spawn_detached(&ui.cmd);
                let what = if ui.kind == UiKind::Desktop {
                    "desktop app"
                } else {
                    "browser"
                };
                println!("Opened the {what}.");
            }
        })
    });
    wait_for_signal().await;
    if let Some(browser) = browser {
        browser.abort();
    }
    console.shutdown().await;
    Ok(0)
}

/// Start a command with no input or output. Reap it in the background.
pub fn spawn_detached(cmd: &[impl AsRef<std::ffi::OsStr>]) {
    use std::process::Stdio;
    use tokio::process::Command;
    let Some((prog, rest)) = cmd.split_first() else {
        return;
    };
    if let Ok(mut child) = Command::new(prog)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
    }
}
