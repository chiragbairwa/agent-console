//! Port of `src/appwindow.ts`: open the console as an app window.
//!
//! A Chromium browser with `--app=<url>` shows the page in its own window, with no tabs and no
//! address bar. When that browser runs already, the window shares its processes. When no Chromium
//! browser exists, the console opens a plain tab.
//!
//! Ruling: this module lives in `ac-server`, not in `ac-cli`. The server needs `MANIFEST` and
//! `ICON_SVG`, and `serve` needs `ui_command`. `ac-cli` re-exports the module.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ac_core::paths::{Platform, home_dir};
use serde_json::{Value, json};

const LINUX_BROWSERS: [&str; 7] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
    "brave-browser",
];
const MAC_BROWSERS: [&str; 4] = [
    "Google Chrome",
    "Microsoft Edge",
    "Chromium",
    "Brave Browser",
];

/// A search for a program. Tests inject one.
pub type WhichFn<'a> = &'a dyn Fn(&str) -> Option<String>;
/// A test for a path. Tests inject one.
pub type ExistsFn<'a> = &'a dyn Fn(&str) -> bool;

/// The parts of the system that `app_command` reads. A `None` field takes the real value.
#[derive(Default, Clone, Copy)]
pub struct OpenEnv<'a> {
    pub platform: Option<Platform>,
    pub which: Option<WhichFn<'a>>,
    pub exists: Option<ExistsFn<'a>>,
    pub is_wsl: Option<bool>,
}

/// The command that opens a URL, and whether it opens an app window (false: a plain tab).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppCommand {
    pub cmd: Vec<String>,
    pub app: bool,
}

/// The parts of the system that `desktop_launcher` reads. A `None` field takes the real value.
#[derive(Default, Clone, Copy)]
pub struct LauncherEnv<'a> {
    pub home: Option<&'a str>,
    pub exists: Option<ExistsFn<'a>>,
    pub env: Option<&'a HashMap<String, String>>,
}

/// The options of `ui_command`. They are the fields of `OpenEnv` and `LauncherEnv`, and `browser`.
#[derive(Default, Clone, Copy)]
pub struct UiOpts<'a> {
    pub browser: bool,
    pub platform: Option<Platform>,
    pub which: Option<WhichFn<'a>>,
    pub exists: Option<ExistsFn<'a>>,
    pub is_wsl: Option<bool>,
    pub home: Option<&'a str>,
    pub env: Option<&'a HashMap<String, String>>,
}

/// What `ui_command` opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiKind {
    Desktop,
    App,
    Tab,
}

/// The command that shows the console, and what it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiCommand {
    pub cmd: Vec<String>,
    pub kind: UiKind,
}

/// True when the program runs in WSL (Windows Subsystem for Linux).
pub fn in_wsl() -> bool {
    std::fs::read_to_string("/proc/version")
        .map(|t| t.to_ascii_lowercase().contains("microsoft"))
        .unwrap_or(false)
}

/// Search a program in the PATH of the process.
pub fn real_which(cmd: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .map(str::to_string)
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        for e in &exts {
            let p = dir.join(format!("{cmd}{e}"));
            if is_executable(&p) {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The command that opens `url` as an app window, or as a plain tab when no Chromium is found.
pub fn app_command(url: &str, e: &OpenEnv) -> AppCommand {
    let platform = e.platform.unwrap_or_else(Platform::current);
    let flag = format!("--app={url}");
    if platform == Platform::Win32 {
        return AppCommand {
            cmd: strings(&["cmd", "/c", "start", "\"\"", "msedge", &flag]),
            app: true,
        };
    }
    if platform == Platform::Darwin {
        let exists = |p: &str| match e.exists {
            Some(f) => f(p),
            None => Path::new(p).exists(),
        };
        return match MAC_BROWSERS
            .iter()
            .find(|a| exists(&format!("/Applications/{a}.app")))
        {
            Some(app) => AppCommand {
                cmd: strings(&["open", "-na", *app, "--args", &flag]),
                app: true,
            },
            None => AppCommand {
                cmd: strings(&["open", url]),
                app: false,
            },
        };
    }
    // In WSL the browser is on the Windows side. Edge is part of Windows 10 and 11.
    if e.is_wsl.unwrap_or_else(in_wsl) {
        return AppCommand {
            cmd: strings(&["cmd.exe", "/c", "start", "\"\"", "msedge", &flag]),
            app: true,
        };
    }
    for b in LINUX_BROWSERS {
        let found = match e.which {
            Some(f) => f(b),
            None => real_which(b),
        };
        if let Some(p) = found {
            return AppCommand {
                cmd: vec![p, flag],
                app: true,
            };
        }
    }
    AppCommand {
        cmd: strings(&["xdg-open", url]),
        app: false,
    }
}

/// The installed desktop app (the Electrobun installer path on Linux), or `None`.
/// `AYOJAK_DESKTOP` (or the old `AGENT_CONSOLE_DESKTOP`) overrides the path.
pub fn desktop_launcher(e: &LauncherEnv) -> Option<String> {
    let home = e.home.map(str::to_string).unwrap_or_else(home_dir);
    let exists = |p: &str| match e.exists {
        Some(f) => f(p),
        None => Path::new(p).exists(),
    };
    let from_env = match e.env {
        Some(m) => ["AYOJAK_DESKTOP", "AGENT_CONSOLE_DESKTOP"]
            .iter()
            .find_map(|k| m.get(*k).cloned()),
        None => ["AYOJAK_DESKTOP", "AGENT_CONSOLE_DESKTOP"]
            .iter()
            .find_map(|k| std::env::var(k).ok()),
    };
    let default: PathBuf = [
        home.as_str(),
        ".local",
        "share",
        "dev.agentconsole.desktop",
        "stable",
        "app",
        "bin",
        "launcher",
    ]
    .iter()
    .collect();
    [from_env, Some(default.to_string_lossy().into_owned())]
        .into_iter()
        .flatten()
        .find(|p| !p.is_empty() && exists(p))
}

/// How to show the console: the desktop app when it is installed, else a browser app window or tab.
pub fn ui_command(url: &str, o: &UiOpts) -> UiCommand {
    let desk = if o.browser {
        None
    } else {
        desktop_launcher(&LauncherEnv {
            home: o.home,
            exists: o.exists,
            env: o.env,
        })
    };
    if let Some(d) = desk {
        return UiCommand {
            cmd: vec![d],
            kind: UiKind::Desktop,
        };
    }
    let a = app_command(
        url,
        &OpenEnv {
            platform: o.platform,
            which: o.which,
            exists: o.exists,
            is_wsl: o.is_wsl,
        },
    );
    UiCommand {
        cmd: a.cmd,
        kind: if a.app { UiKind::App } else { UiKind::Tab },
    }
}

pub const ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
<rect width="64" height="64" rx="14" fill="#3b6ef5"/>
<rect x="10" y="14" width="20" height="14" rx="3" fill="#fff"/>
<rect x="34" y="36" width="20" height="14" rx="3" fill="#fff"/>
<path d="M30 21h6a4 4 0 0 1 4 4v11" stroke="#fff" stroke-width="3" fill="none"/>
<circle cx="20" cy="43" r="6" fill="#ffd166"/>
</svg>"##;

/// The web app manifest (the name and the icon of the app window).
pub fn manifest() -> Value {
    json!({
        "name": "Ayojak",
        "short_name": "Ayojak",
        "start_url": "/app",
        "display": "standalone",
        "background_color": "#0b0e13",
        "theme_color": "#3b6ef5",
        "icons": [{ "src": "/icon.svg", "sizes": "any", "type": "image/svg+xml" }],
    })
}

/// The Linux app-menu entry. `exec` is the console binary. A click runs `ayojak open`.
/// Returns the path of the `.desktop` file.
pub fn install_launcher(exec: &str, home: Option<&str>) -> std::io::Result<String> {
    let home = home.map(str::to_string).unwrap_or_else(home_dir);
    let icons = Path::new(&home).join(".local").join("share").join("icons");
    let apps = Path::new(&home)
        .join(".local")
        .join("share")
        .join("applications");
    std::fs::create_dir_all(&icons)?;
    std::fs::create_dir_all(&apps)?;
    let icon = icons.join("ayojak.svg");
    std::fs::write(&icon, ICON_SVG)?;
    let file = apps.join("ayojak.desktop");
    let text = [
        "[Desktop Entry]",
        "Type=Application",
        "Name=Ayojak",
        "Comment=Canvas for Claude Code sessions",
        &format!("Exec=\"{exec}\" open"),
        &format!("Icon={}", icon.to_string_lossy()),
        "Terminal=false",
        "Categories=Development;",
        "StartupWMClass=ayojak",
        "",
    ]
    .join("\n");
    std::fs::write(&file, text)?;
    // The entry and the icon from before the rename to Ayojak (v1.0.0). Else the menu shows two entries.
    let _ = std::fs::remove_file(apps.join("agent-console.desktop"));
    let _ = std::fs::remove_file(icons.join("agent-console.svg"));
    Ok(file.to_string_lossy().into_owned())
}
