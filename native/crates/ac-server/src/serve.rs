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
use crate::routes::{ServerOpts, start_server};

/// How hooks and MCP call back into this program: the binary itself.
pub fn self_command() -> Vec<String> {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "agent-console".into());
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

/// Run the console. It returns 0 after a signal.
pub async fn serve(args: &[String]) -> Result<i32> {
    // tmux, claude and the hooks inherit this PATH (see with_user_bins and login_shell_path).
    // Do this before anything starts: a launcher start has no PATH from the shell profile.
    if Platform::current() != Platform::Win32 {
        let path = server_path(
            std::env::var("PATH").ok().as_deref(),
            login_shell_path(LoginShellOpts::default()),
        )
        .await;
        // SAFETY: this runs at the start, before the console starts a task or a process.
        unsafe { std::env::set_var("PATH", path) };
    }
    let store = Store::from_env();
    let cfg = store.load_config();
    let port: u16 = std::env::var("AC_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(cfg.port);
    let token = store.get_token();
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
    {
        let hosts = hosts.clone();
        tokio::spawn(async move { hosts.connect_auto().await });
    }
    if let Err(e) = ensure_advisor(&reg, &cfg).await {
        eprintln!("advisor did not start: {e}");
    }

    let open = format!("{url}/?token={token}");
    println!("Agent Console: {open}");
    println!("Sessions: tmux -L {} ls", tmux.socket());
    // After a restart the old tab reconnects by itself (it retries every 2 s) and keeps its canvas.
    // Open a new tab only when no page came back.
    let server = Arc::new(server);
    if !args.iter().any(|a| a == "--no-open") {
        let s = server.clone();
        tokio::spawn(async move {
            if wait_for_page(|| s.state_subscribers(), 4000).await {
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
        });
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

    wait_for_signal().await;
    poll.abort();
    if let Some(d) = digest {
        d.abort();
    }
    // Close the ssh links first, but wait at most 3 s.
    let links = futures_util::future::join_all(hosts.all().into_iter().map(|l| async move {
        l.disconnect().await;
    }));
    let _ = tokio::time::timeout(Duration::from_secs(3), links).await;
    reg.flush();
    server.stop();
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
