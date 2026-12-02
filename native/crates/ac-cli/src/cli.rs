//! Port of `src/cli.ts`: the commands of `agent-console`.

use std::collections::HashMap;

use ac_core::doctor::{DoctorOpts, HostDoctorOpts, host_doctor, run_doctor};
use ac_core::hook::{HookRequest, HookResponse, run_hook};
use ac_core::paths::{LoginShellOpts, Platform, login_shell_path, server_path};
use ac_core::ssh::default_sock_dir;
use ac_core::store::Store;
use ac_core::types::Role;
use tokio::io::AsyncReadExt;

pub const USAGE: &str = "agent-console \u{2014} canvas for Claude Code terminals

Usage:
  agent-console [serve] [--no-open]   start the server and open the page
  agent-console open [--browser]      open the desktop app, or a browser window with --browser
                                      (starts the console when it is not running)
  agent-console install-launcher      Linux: add Agent Console to the app menu
  agent-console doctor                check tmux, agents, config dir, port
  agent-console doctor --host <id>    check one remote host over SSH
  agent-console rotate-token          make a new access token
  agent-console hook <Event>          (used by Claude Code hooks)
  agent-console mcp                   (used by Claude Code as an MCP server)
";

/// The port: `AC_PORT`, else the port of the config.
fn port_of(store: &Store) -> u16 {
    std::env::var("AC_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| store.load_config().port)
}

/// Run one command. Returns the exit code.
pub async fn run(argv: &[String]) -> i32 {
    let cmd = argv.first().map(String::as_str).unwrap_or("serve");
    let rest: &[String] = argv.get(1..).unwrap_or(&[]);
    match cmd {
        "serve" => match ac_server::serve::serve(rest).await {
            Ok(code) => code,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        "open" => crate::open::open_app(rest).await,
        "install-launcher" => install_launcher(),
        "doctor" => doctor(rest).await,
        "rotate-token" => match Store::from_env().rotate_token() {
            Ok(_) => {
                println!("New token written. Restart agent-console and the running sessions.");
                0
            }
            Err(e) => {
                eprintln!("Cannot write the token: {e}");
                1
            }
        },
        "hook" => {
            let mut stdin = String::new();
            let _ = tokio::io::stdin().read_to_string(&mut stdin).await;
            let env: HashMap<String, String> = std::env::vars().collect();
            let event = rest.first().map(String::as_str).unwrap_or("");
            let out = run_hook(event, &stdin, &env, post_hook).await;
            if !out.is_empty() {
                use std::io::Write;
                let mut so = std::io::stdout();
                let _ = so.write_all(out.as_bytes());
                let _ = so.flush();
            }
            0
        }
        "mcp" => {
            let env = |k: &str| std::env::var(k).unwrap_or_default();
            let role = match env("AC_ROLE").as_str() {
                "advisor" => Role::Advisor,
                "reviewer" => Role::Reviewer,
                _ => Role::Worker,
            };
            ac_server::mcp::run_stdio(&env("AC_URL"), &env("AC_TOKEN"), &env("AC_ID"), role).await;
            0
        }
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            0
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

/// The POST of a hook to the console.
async fn post_hook(req: HookRequest) -> Result<HookResponse, String> {
    let r = reqwest::Client::new()
        .post(&req.url)
        .header("content-type", "application/json")
        .header("x-ac-token", &req.token)
        .body(req.body.to_string())
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let text = r.text().await.unwrap_or_default();
    Ok(HookResponse {
        status,
        body: serde_json::from_str(&text).ok(),
    })
}

fn install_launcher() -> i32 {
    if !cfg!(target_os = "linux") {
        eprintln!(
            "install-launcher is for Linux. On macOS and Windows, use Install in the browser menu."
        );
        return 2;
    }
    let bin = ac_server::serve::self_command();
    match ac_server::appwindow::install_launcher(&bin[0], None) {
        Ok(p) => {
            println!("Added {p}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

async fn doctor(rest: &[String]) -> i32 {
    let store = Store::from_env();
    if let Some(hi) = rest.iter().position(|a| a == "--host") {
        let Some(id) = rest.get(hi + 1) else {
            eprintln!("doctor --host needs a host id");
            return 2;
        };
        let cfg = store.load_config();
        // The same port and token as `agent-console open` uses.
        return host_doctor(
            id,
            HostDoctorOpts {
                hosts: cfg.hosts.clone().unwrap_or_default(),
                port: port_of(&store),
                token: store.get_token(),
                sock_dir: default_sock_dir(),
                fetch: None,
                make_link: None,
                print: None,
            },
        )
        .await;
    }
    // The same PATH as the server uses, so doctor reports what the server sees.
    let mut path = std::env::var("PATH").ok();
    if Platform::current() != Platform::Win32 {
        path =
            Some(server_path(path.as_deref(), login_shell_path(LoginShellOpts::default())).await);
    }
    let cfg = store.load_config();
    let mut folders = cfg.roots.clone();
    folders.push(cfg.advisor_cwd.clone());
    let checks = run_doctor(
        path.as_deref(),
        port_of(&store),
        DoctorOpts {
            folders,
            ..Default::default()
        },
    )
    .await;
    for c in &checks {
        let mark = if c.warn {
            "!"
        } else if c.ok {
            "\u{2713}"
        } else {
            "\u{2717}"
        };
        println!("{mark} {:<11} {}", c.name, c.detail);
    }
    if checks.iter().all(|c| c.ok) { 0 } else { 1 }
}
