//! Port of `src/open.ts`: `agent-console open`. Start the console when it is not running, then
//! open the app window.

use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use ac_core::paths::config_dir;
use ac_core::store::Store;
use ac_server::appwindow::{UiKind, UiOpts, real_which, ui_command};
use ac_server::serve::{self_command, spawn_detached};

/// True when the console answers on `base`.
async fn up(base: &str, token: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_millis(1000))
        .build()
    else {
        return false;
    };
    match client
        .get(format!("{base}/api/health"))
        .header("x-ac-token", token)
        .send()
        .await
    {
        Ok(r) => r.status().is_success(),
        Err(_) => false,
    }
}

/// `agent-console open`. Returns the exit code.
pub async fn open_app(args: &[String]) -> i32 {
    let store = Store::from_env();
    let port: u16 = std::env::var("AC_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| store.load_config().port);
    let token = store.get_token();
    let base = format!("http://127.0.0.1:{port}");
    if !up(&base, &token).await {
        // Detached, so the console keeps running when this command or its terminal ends.
        let log_path = Path::new(&config_dir()).join("serve.log");
        let log = OpenOptions::new().create(true).append(true).open(&log_path);
        let Ok(log) = log else {
            eprintln!("Agent Console did not start. See {}.", log_path.display());
            return 1;
        };
        let mut cmd: Vec<String> = vec![];
        if let Some(d) = real_which("setsid").or_else(|| real_which("nohup")) {
            cmd.push(d);
        }
        cmd.extend(self_command());
        cmd.extend(["serve".to_string(), "--no-open".to_string()]);
        let err = log.try_clone();
        let started = match err {
            Ok(err) => Command::new(&cmd[0])
                .args(&cmd[1..])
                .stdin(Stdio::null())
                .stdout(log)
                .stderr(err)
                .spawn()
                .is_ok(),
            Err(_) => false,
        };
        let mut ok = false;
        if started {
            for _ in 0..60 {
                if ok {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                ok = up(&base, &token).await;
            }
        }
        if !ok {
            eprintln!("Agent Console did not start. See {}.", log_path.display());
            return 1;
        }
    }
    let ui = ui_command(
        &format!("{base}/?token={token}"),
        &UiOpts {
            browser: args.iter().any(|a| a == "--browser"),
            ..Default::default()
        },
    );
    spawn_detached(&ui.cmd);
    println!(
        "{}",
        match ui.kind {
            UiKind::Desktop => "Opened the Agent Console desktop app.",
            UiKind::App => "Opened the Agent Console browser window.",
            UiKind::Tab => "No Chrome, Chromium, Edge or Brave found: opened a browser tab.",
        }
    );
    0
}
