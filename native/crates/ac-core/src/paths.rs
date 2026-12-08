//! Port of `src/paths.ts`.
//! `loadConfig` is not here. It lives in `src/store.ts`, so it belongs to the `store` module.

use std::collections::HashMap;
use std::future::Future;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

/// The operating systems that the path rules know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Darwin,
    Win32,
    Other,
}

impl Platform {
    /// The platform of this build.
    pub fn current() -> Platform {
        if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(target_os = "macos") {
            Platform::Darwin
        } else if cfg!(windows) {
            Platform::Win32
        } else {
            Platform::Other
        }
    }
}

/// The home folder from the password database (Unix), as Node does when `HOME` is not set.
#[cfg(unix)]
pub fn os_home_dir() -> Option<String> {
    use std::ffi::CStr;
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: the buffers live for the call; `out` points into `pw` on success.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pw,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out,
        )
    };
    if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    // SAFETY: pw_dir is a C string inside `buf`.
    let dir = unsafe { CStr::from_ptr(pw.pw_dir) }
        .to_string_lossy()
        .into_owned();
    (!dir.is_empty()).then_some(dir)
}

#[cfg(not(unix))]
pub fn os_home_dir() -> Option<String> {
    None
}

/// The home folder with the rules of `os.homedir()` in Node: on Windows
/// `USERPROFILE`, else `HOMEDRIVE` + `HOMEPATH`; else `HOME`, else `os_home`.
pub fn home_dir_in(
    platform: Platform,
    env: &HashMap<String, String>,
    os_home: impl Fn() -> Option<String>,
) -> String {
    let get = |k: &str| env.get(k).filter(|v| !v.is_empty()).cloned();
    let found = if platform == Platform::Win32 {
        get("USERPROFILE").or_else(|| Some(format!("{}{}", get("HOMEDRIVE")?, get("HOMEPATH")?)))
    } else {
        get("HOME")
    };
    found.or_else(os_home).unwrap_or_default()
}

/// The home folder of the user. An empty string when the system gives none.
pub fn home_dir() -> String {
    let env: HashMap<String, String> = std::env::vars().collect();
    home_dir_in(Platform::current(), &env, os_home_dir)
}

/// Join path parts with one separator. A `win` join uses a backslash.
fn join_with(win: bool, parts: &[&str]) -> String {
    let sep = if win { '\\' } else { '/' };
    let is_sep = |c: char| c == sep || (win && c == '/');
    let mut out = String::new();
    for p in parts.iter().filter(|p| !p.is_empty()) {
        if out.is_empty() {
            out.push_str(p);
        } else {
            while out.ends_with(is_sep) {
                out.pop();
            }
            out.push(sep);
            out.push_str(p.trim_start_matches(is_sep));
        }
    }
    out
}

fn join(parts: &[&str]) -> String {
    join_with(cfg!(windows), parts)
}

/// The name of the config folder in `~/.config`.
pub const CONFIG_NAME: &str = "ayojak";
/// The name of the config folder before the rename to Ayojak (v1.0.0).
pub const OLD_CONFIG_NAME: &str = "agent-console";

/// The config folder from the value of `AC_CONFIG_DIR` and the home folder.
pub fn config_dir_in(env: Option<&str>, home: &str) -> String {
    config_dir_with(env, home, &|p| Path::new(p).exists())
}

/// `$AC_CONFIG_DIR`. Else `~/.config/ayojak`, but `~/.config/agent-console` when only the old
/// folder exists (an install that `serve` did not move yet).
pub fn config_dir_with(env: Option<&str>, home: &str, exists: &dyn Fn(&str) -> bool) -> String {
    if let Some(e) = env.filter(|e| !e.is_empty()) {
        return e.to_string();
    }
    let new = join(&[home, ".config", CONFIG_NAME]);
    let old = join(&[home, ".config", OLD_CONFIG_NAME]);
    if !exists(&new) && exists(&old) {
        old
    } else {
        new
    }
}

/// The config folder: `$AC_CONFIG_DIR`, else `~/.config/ayojak` (or the old folder, see `config_dir_with`).
pub fn config_dir() -> String {
    config_dir_in(std::env::var("AC_CONFIG_DIR").ok().as_deref(), &home_dir())
}

/// Move `~/.config/agent-console` to `~/.config/ayojak` one time, and put a symlink at the old path.
/// Running sessions, the ssh control sockets and an older binary use the old path; the symlink
/// keeps them working. Call it only when no console runs. Returns the new folder when it moved.
/// It does nothing on Windows, when the old path is not a real folder, or when the new path exists.
pub fn migrate_config_dir(home: &str) -> io::Result<Option<String>> {
    if cfg!(windows) {
        return Ok(None);
    }
    let new = join(&[home, ".config", CONFIG_NAME]);
    let old = join(&[home, ".config", OLD_CONFIG_NAME]);
    let is_real_dir = std::fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir());
    if !is_real_dir || std::fs::symlink_metadata(&new).is_ok() {
        return Ok(None);
    }
    std::fs::rename(&old, &new)?;
    #[cfg(unix)]
    if let Err(e) = std::os::unix::fs::symlink(CONFIG_NAME, &old) {
        // Put the folder back, so that nothing changed.
        let _ = std::fs::rename(&new, &old);
        return Err(e);
    }
    Ok(Some(new))
}

pub fn session_dir_in(config: &str, id: &str) -> String {
    join(&[config, "sessions", id])
}
pub fn config_path_in(config: &str) -> String {
    join(&[config, "config.json"])
}
pub fn state_path_in(config: &str) -> String {
    join(&[config, "state.json"])
}
pub fn token_path_in(config: &str) -> String {
    join(&[config, "token"])
}

/// The folder of one session.
pub fn session_dir(id: &str) -> String {
    session_dir_in(&config_dir(), id)
}
pub fn config_path() -> String {
    config_path_in(&config_dir())
}
pub fn state_path() -> String {
    state_path_in(&config_dir())
}
pub fn token_path() -> String {
    token_path_in(&config_dir())
}

/// A function that tells if a path exists.
pub type ExistsFn = Box<dyn Fn(&str) -> bool + Send + Sync>;
/// A function that reads a text file.
pub type ReadFn = Box<dyn Fn(&str) -> io::Result<String> + Send + Sync>;

/// The inputs of `desktop_dir`. A `None` field takes the real value.
#[derive(Default)]
pub struct DesktopEnv {
    pub platform: Option<Platform>,
    pub home: Option<String>,
    pub env: Option<HashMap<String, String>>,
    pub exists: Option<ExistsFn>,
    pub read: Option<ReadFn>,
}

/// The user's Desktop folder on Windows, macOS and Linux. Falls back to the home folder.
/// - Windows: OneDrive often moves the Desktop to `%OneDrive%\Desktop`.
/// - Linux: `XDG_DESKTOP_DIR` in `~/.config/user-dirs.dirs` can rename it (for example "Escritorio").
pub fn desktop_dir(o: &DesktopEnv) -> String {
    let platform = o.platform.unwrap_or_else(Platform::current);
    let home = o.home.clone().unwrap_or_else(home_dir);
    let real_env: HashMap<String, String> = if o.env.is_none() {
        std::env::vars().collect()
    } else {
        HashMap::new()
    };
    let env = o.env.as_ref().unwrap_or(&real_env);
    let exists = |p: &str| match &o.exists {
        Some(f) => f(p),
        None => Path::new(p).exists(),
    };
    let read = |p: &str| match &o.read {
        Some(f) => f(p),
        None => std::fs::read_to_string(p),
    };
    let win = platform == Platform::Win32;
    let get = |k: &str| env.get(k).filter(|v| !v.is_empty()).cloned();
    let mut candidates: Vec<String> = vec![];
    if win {
        for k in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
            if let Some(od) = get(k) {
                candidates.push(join_with(true, &[&od, "Desktop"]));
            }
        }
        candidates.push(join_with(true, &[&home, "OneDrive", "Desktop"]));
    } else if platform == Platform::Linux {
        let base = get("XDG_CONFIG_HOME").unwrap_or_else(|| join_with(false, &[&home, ".config"]));
        if let Ok(text) = read(&join_with(false, &[&base, "user-dirs.dirs"])) {
            let re = regex::Regex::new(r#"(?m)^XDG_DESKTOP_DIR="([^"]+)""#).unwrap();
            if let Some(m) = re.captures(&text) {
                let v = &m[1];
                candidates.push(match v.strip_prefix("$HOME") {
                    Some(rest) => format!("{home}{rest}"),
                    None => v.to_string(),
                });
            }
        }
    }
    candidates.push(join_with(win, &[&home, "Desktop"]));
    candidates.into_iter().find(|c| exists(c)).unwrap_or(home)
}

/// The inputs of `with_user_bins`. A `None` field takes the real value.
#[derive(Default)]
pub struct UserBinsOpts {
    pub home: Option<String>,
    pub exists: Option<ExistsFn>,
    pub platform: Option<Platform>,
}

/// The PATH with the user's own bin folders in front.
/// The desktop app starts the server from the session manager at login, not from a shell.
/// Then the PATH has no `~/.local/bin`, tmux cannot find `claude`, and the cards show "no sessions".
pub fn with_user_bins(path: &str, o: &UserBinsOpts) -> String {
    let home = o.home.clone().unwrap_or_else(home_dir);
    let exists = |p: &str| match &o.exists {
        Some(f) => f(p),
        None => Path::new(p).exists(),
    };
    let parts: Vec<&str> = path.split(':').filter(|p| !p.is_empty()).collect();
    let add: Vec<String> = [".local/bin", ".bun/bin", ".claude/local"]
        .iter()
        .map(|d| join(&[&home, d]))
        .filter(|d| !parts.contains(&d.as_str()) && exists(d))
        .collect();
    // macOS: a Dock or Finder launch gets PATH=/usr/bin:/bin:/usr/sbin:/sbin, so Homebrew tmux is not found.
    // Add the package folders at the end, so the order of the user's own PATH stays first.
    let sys: Vec<&str> = if o.platform.unwrap_or_else(Platform::current) == Platform::Darwin {
        ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"]
            .into_iter()
            .filter(|d| !parts.contains(d) && exists(d))
            .collect()
    } else {
        vec![]
    };
    add.iter()
        .map(String::as_str)
        .chain(parts.iter().copied())
        .chain(sys)
        .collect::<Vec<_>>()
        .join(":")
}

/// Join two PATH values. Keep the order of `a`. Then add the entries of `b` that are not in `a`.
pub fn merge_path(a: Option<&str>, b: Option<&str>) -> String {
    let mut out: Vec<&str> = vec![];
    for d in a.unwrap_or("").split(':').chain(b.unwrap_or("").split(':')) {
        if !d.is_empty() && !out.contains(&d) {
            out.push(d);
        }
    }
    out.join(":")
}

const PATH_START: &str = "__AC_PATH_START__";
const PATH_END: &str = "__AC_PATH_END__";

/// The output and the exit code of a shell run.
#[derive(Clone, Debug)]
pub struct ShellOut {
    pub out: String,
    pub code: i32,
}

pub type RunFuture = Pin<Box<dyn Future<Output = anyhow::Result<ShellOut>> + Send>>;
/// A function that runs a command line. Tests use it in place of a real shell.
pub type RunFn = Box<dyn Fn(Vec<String>) -> RunFuture + Send + Sync>;

/// The inputs of `login_shell_path`. A `None` field takes the real value.
#[derive(Default)]
pub struct LoginShellOpts {
    pub shell: Option<String>,
    pub run: Option<RunFn>,
    pub timeout_ms: Option<u64>,
    /// stdin is a terminal. Default: the real stdin.
    pub tty: Option<bool>,
}

async fn run_shell(cmd: Vec<String>) -> anyhow::Result<ShellOut> {
    let mut c = tokio::process::Command::new(&cmd[0]);
    c.args(&cmd[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        // The timeout drops this future. Then the shell is killed.
        .kill_on_drop(true);
    // Its own process group, so an interactive shell cannot take the terminal of the console.
    #[cfg(unix)]
    c.process_group(0);
    let o = c.spawn()?.wait_with_output().await?;
    Ok(ShellOut {
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        code: o.status.code().unwrap_or(-1),
    })
}

/// The PATH of the user's login shell, or `None`.
/// A process that starts from a desktop launcher or the Dock does not read the shell profile.
/// Then its PATH has no nvm, fnm, volta, asdf or npm-prefix folder, and `claude` is not found.
/// The markers remove the text that rc files can print.
pub async fn login_shell_path(o: LoginShellOpts) -> Option<String> {
    // From a terminal the PATH is already the one of the shell. An interactive login shell in the same
    // terminal can also take the foreground process group, and a kill at the timeout leaves it broken.
    if o.tty.unwrap_or_else(|| io::stdin().is_terminal()) {
        return None;
    }
    let timeout = Duration::from_millis(o.timeout_ms.unwrap_or(3000));
    let shell = o
        .shell
        .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "/bin/sh".to_string());
    let base = shell.rsplit(['/', '\\']).next().unwrap_or("");
    // fish keeps PATH as a list. "$PATH" would join it with spaces, so join it with ':'.
    let print = if base == "fish" {
        format!("printf '%s' {PATH_START}(string join : $PATH){PATH_END}")
    } else {
        // The braces are needed: without them the shell reads "$PATH__AC_PATH_END__" as one variable name.
        format!("printf '%s' \"{PATH_START}${{PATH}}{PATH_END}\"")
    };
    let cmd = vec![shell, "-lic".to_string(), print];
    let fut: RunFuture = match &o.run {
        Some(f) => f(cmd),
        None => Box::pin(run_shell(cmd)),
    };
    // An rc file with an error can make the exit code non-zero. The markers show that the PATH came out.
    let r = tokio::time::timeout(timeout, fut).await.ok()?.ok()?;
    let i = r.out.find(PATH_START)?;
    let from = i + PATH_START.len();
    let j = from + r.out[from..].find(PATH_END)?;
    let p = &r.out[from..j];
    if p.is_empty() {
        None
    } else {
        Some(p.to_string())
    }
}

/// The PATH that the server uses: its own PATH, then the new entries of the login shell PATH,
/// with the user bins in front.
pub async fn server_path(
    path: Option<&str>,
    login: impl Future<Output = Option<String>>,
) -> String {
    with_user_bins(
        &merge_path(path, login.await.as_deref()),
        &UserBinsOpts::default(),
    )
}

/// The System Settings path that gives an app access to a protected folder on macOS.
pub const MAC_ACCESS_HINT: &str = "Give Ayojak access in System Settings → Privacy & Security → Files and Folders (or Full Disk Access)";

/// The error code name of an I/O error, like the `code` of a Node error.
pub fn errno_code(e: &io::Error) -> Option<&'static str> {
    match e.raw_os_error() {
        Some(1) => return Some("EPERM"),
        Some(13) => return Some("EACCES"),
        Some(2) => return Some("ENOENT"),
        Some(20) => return Some("ENOTDIR"),
        _ => {}
    }
    match e.kind() {
        io::ErrorKind::PermissionDenied => Some("EACCES"),
        io::ErrorKind::NotFound => Some("ENOENT"),
        _ => None,
    }
}

/// Why a working folder cannot be used, or `None` when it can.
/// macOS privacy (TCC) protects Desktop, Documents and Downloads.
/// A process from an app or a launchd agent then gets EPERM, and Claude exits at once.
pub fn folder_problem(
    dir: &str,
    read_dir: impl Fn(&str) -> io::Result<()>,
    platform: Platform,
) -> Option<String> {
    let e = read_dir(dir).err()?;
    match errno_code(&e) {
        Some("EPERM") | Some("EACCES") => Some(if platform == Platform::Darwin {
            format!("macOS blocks access to {dir}. {MAC_ACCESS_HINT}, then restart the session.")
        } else {
            format!("No permission to read {dir}.")
        }),
        Some("ENOENT") => Some(format!("{dir} does not exist.")),
        // Another error: let the agent start and show its own message.
        _ => None,
    }
}
