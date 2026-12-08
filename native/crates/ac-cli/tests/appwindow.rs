//! Port of `tests/appwindow.test.ts` (11 tests). The names are the TS names in snake_case.
//!
//! Ruling: the TS `toEqual` on `{ cmd, app }` is `assert_eq!` on `AppCommand`.

use std::collections::HashMap;
use std::path::Path;

use ac_cli::appwindow::{
    AppCommand, LauncherEnv, OpenEnv, UiCommand, UiKind, UiOpts, app_command, desktop_launcher,
    install_launcher, manifest, ui_command,
};
use ac_core::paths::Platform;

const U: &str = "http://127.0.0.1:7878/?token=t";

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn flag() -> String {
    format!("--app={U}")
}

// ---------- appCommand: an app window per OS ----------

#[test]
fn app_command_linux_the_first_chromium_browser_found_with_app() {
    let which = |c: &str| (c == "chromium").then(|| "/usr/bin/chromium".to_string());
    let r = app_command(
        U,
        &OpenEnv {
            platform: Some(Platform::Linux),
            which: Some(&which),
            is_wsl: Some(false),
            ..Default::default()
        },
    );
    assert_eq!(
        r,
        AppCommand {
            cmd: vec!["/usr/bin/chromium".into(), flag()],
            app: true
        }
    );
}

#[test]
fn app_command_linux_chrome_wins_over_chromium() {
    let which =
        |c: &str| (c == "google-chrome" || c == "chromium").then(|| format!("/usr/bin/{c}"));
    let r = app_command(
        U,
        &OpenEnv {
            platform: Some(Platform::Linux),
            which: Some(&which),
            is_wsl: Some(false),
            ..Default::default()
        },
    );
    assert_eq!(r.cmd[0], "/usr/bin/google-chrome");
}

#[test]
fn app_command_linux_with_no_chromium_a_plain_tab() {
    let which = |_: &str| -> Option<String> { None };
    let r = app_command(
        U,
        &OpenEnv {
            platform: Some(Platform::Linux),
            which: Some(&which),
            is_wsl: Some(false),
            ..Default::default()
        },
    );
    assert_eq!(
        r,
        AppCommand {
            cmd: strs(&["xdg-open", U]),
            app: false
        }
    );
}

#[test]
fn app_command_wsl_edge_on_the_windows_side() {
    let r = app_command(
        U,
        &OpenEnv {
            platform: Some(Platform::Linux),
            is_wsl: Some(true),
            ..Default::default()
        },
    );
    assert_eq!(
        r.cmd,
        strs(&["cmd.exe", "/c", "start", "\"\"", "msedge", &flag()])
    );
}

#[test]
fn app_command_macos_open_na_with_the_installed_browser() {
    let exists = |p: &str| p == "/Applications/Microsoft Edge.app";
    let r = app_command(
        U,
        &OpenEnv {
            platform: Some(Platform::Darwin),
            exists: Some(&exists),
            ..Default::default()
        },
    );
    assert_eq!(
        r.cmd,
        strs(&["open", "-na", "Microsoft Edge", "--args", &flag()])
    );
    let none = |_: &str| false;
    let r = app_command(
        U,
        &OpenEnv {
            platform: Some(Platform::Darwin),
            exists: Some(&none),
            ..Default::default()
        },
    );
    assert_eq!(
        r,
        AppCommand {
            cmd: strs(&["open", U]),
            app: false
        }
    );
}

#[test]
fn app_command_windows_edge() {
    let r = app_command(
        U,
        &OpenEnv {
            platform: Some(Platform::Win32),
            ..Default::default()
        },
    );
    assert_eq!(
        r.cmd,
        strs(&["cmd", "/c", "start", "\"\"", "msedge", &flag()])
    );
}

// ---------- launcher and manifest ----------

#[test]
fn launcher_and_manifest_the_linux_launcher_runs_open_on_the_binary_and_has_an_icon() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path().to_string_lossy().into_owned();
    let file = install_launcher("/home/x/.local/bin/ayojak", Some(&h)).unwrap();
    let text = std::fs::read_to_string(file).unwrap();
    assert!(text.contains("Exec=\"/home/x/.local/bin/ayojak\" open"));
    let icon = home
        .path()
        .join(".local")
        .join("share")
        .join("icons")
        .join("ayojak.svg");
    assert!(text.contains(&format!("Icon={}", icon.to_string_lossy())));
    assert!(std::fs::read_to_string(icon).unwrap().starts_with("<svg"));
}

#[test]
fn launcher_and_manifest_the_launcher_removes_the_entry_from_before_the_rename() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path().to_string_lossy().into_owned();
    let apps = home
        .path()
        .join(".local")
        .join("share")
        .join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(apps.join("agent-console.desktop"), "[Desktop Entry]").unwrap();
    install_launcher("/home/x/.local/bin/ayojak", Some(&h)).unwrap();
    assert!(!apps.join("agent-console.desktop").exists());
    assert!(apps.join("ayojak.desktop").exists());
}

#[test]
fn launcher_and_manifest_the_manifest_opens_app_as_a_standalone_window() {
    let m = manifest();
    assert_eq!(m["name"], "Ayojak");
    assert_eq!(m["start_url"], "/app");
    assert_eq!(m["display"], "standalone");
}

// ---------- uiCommand: the desktop app first ----------

const L: &str = "/h/.local/share/dev.agentconsole.desktop/stable/app/bin/launcher";

fn linux_opts<'a>(
    which: &'a dyn Fn(&str) -> Option<String>,
    exists: &'a dyn Fn(&str) -> bool,
    env: &'a HashMap<String, String>,
) -> UiOpts<'a> {
    UiOpts {
        browser: false,
        platform: Some(Platform::Linux),
        which: Some(which),
        exists: Some(exists),
        is_wsl: Some(false),
        home: Some("/h"),
        env: Some(env),
    }
}

#[test]
fn ui_command_installed_desktop_app_it_opens_not_the_browser() {
    let which = |c: &str| (c == "google-chrome").then(|| "/usr/bin/google-chrome".to_string());
    let exists = |p: &str| Path::new(p) == Path::new(L);
    let env = HashMap::new();
    let r = ui_command(U, &linux_opts(&which, &exists, &env));
    assert_eq!(r.kind, UiKind::Desktop);
    assert_eq!(r.cmd.len(), 1);
    assert_eq!(Path::new(&r.cmd[0]), Path::new(L));
}

#[test]
fn ui_command_browser_or_no_desktop_app_the_browser_app_window() {
    let which = |c: &str| (c == "google-chrome").then(|| "/usr/bin/google-chrome".to_string());
    let exists = |p: &str| Path::new(p) == Path::new(L);
    let env = HashMap::new();
    let mut o = linux_opts(&which, &exists, &env);
    o.browser = true;
    assert_eq!(
        ui_command(U, &o),
        UiCommand {
            cmd: vec!["/usr/bin/google-chrome".into(), flag()],
            kind: UiKind::App
        }
    );
    let none = |_: &str| false;
    let o = linux_opts(&which, &none, &env);
    assert_eq!(ui_command(U, &o).kind, UiKind::App);
}

#[test]
fn ui_command_agent_console_desktop_points_at_another_install() {
    let exists = |p: &str| p == "/opt/ac/launcher";
    let env: HashMap<String, String> = HashMap::from([(
        "AGENT_CONSOLE_DESKTOP".to_string(),
        "/opt/ac/launcher".to_string(),
    )]);
    let r = desktop_launcher(&LauncherEnv {
        home: Some("/h"),
        exists: Some(&exists),
        env: Some(&env),
    });
    assert_eq!(r.as_deref(), Some("/opt/ac/launcher"));
}

#[test]
fn ui_command_ayojak_desktop_wins_over_the_old_variable() {
    let exists = |_: &str| true;
    let env: HashMap<String, String> = HashMap::from([
        (
            "AYOJAK_DESKTOP".to_string(),
            "/opt/new/launcher".to_string(),
        ),
        (
            "AGENT_CONSOLE_DESKTOP".to_string(),
            "/opt/ac/launcher".to_string(),
        ),
    ]);
    let r = desktop_launcher(&LauncherEnv {
        home: Some("/h"),
        exists: Some(&exists),
        env: Some(&env),
    });
    assert_eq!(r.as_deref(), Some("/opt/new/launcher"));
}
