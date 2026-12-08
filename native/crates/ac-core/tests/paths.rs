use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac_core::paths::*;

// ---- desktopDir (tests/dirs.test.ts) ----

fn has(ps: &[&str]) -> Box<dyn Fn(&str) -> bool + Send + Sync> {
    let v: Vec<String> = ps.iter().map(|s| s.to_string()).collect();
    Box::new(move |p| v.iter().any(|x| x == p))
}

fn env_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn desktop_dir_windows_the_onedrive_desktop_wins_when_it_exists() {
    let o = DesktopEnv {
        platform: Some(Platform::Win32),
        home: Some("C:\\Users\\ana".into()),
        env: Some(env_of(&[("OneDrive", "C:\\Users\\ana\\OneDrive")])),
        exists: Some(has(&[
            "C:\\Users\\ana\\OneDrive\\Desktop",
            "C:\\Users\\ana\\Desktop",
        ])),
        read: None,
    };
    assert_eq!(desktop_dir(&o), "C:\\Users\\ana\\OneDrive\\Desktop");
}

#[test]
fn desktop_dir_windows_no_onedrive_the_home_desktop() {
    let o = DesktopEnv {
        platform: Some(Platform::Win32),
        home: Some("C:\\Users\\ana".into()),
        env: Some(HashMap::new()),
        exists: Some(has(&["C:\\Users\\ana\\Desktop"])),
        read: None,
    };
    assert_eq!(desktop_dir(&o), "C:\\Users\\ana\\Desktop");
}

#[test]
fn desktop_dir_macos_home_desktop() {
    let o = DesktopEnv {
        platform: Some(Platform::Darwin),
        home: Some("/Users/ana".into()),
        env: Some(HashMap::new()),
        exists: Some(has(&["/Users/ana/Desktop"])),
        read: None,
    };
    assert_eq!(desktop_dir(&o), "/Users/ana/Desktop");
}

#[test]
fn desktop_dir_linux_a_renamed_desktop_from_user_dirs_dirs() {
    let o = DesktopEnv {
        platform: Some(Platform::Linux),
        home: Some("/home/ana".into()),
        env: Some(HashMap::new()),
        exists: Some(has(&["/home/ana/Escritorio"])),
        read: Some(Box::new(|p| {
            if p == "/home/ana/.config/user-dirs.dirs" {
                Ok("XDG_DESKTOP_DIR=\"$HOME/Escritorio\"\n".to_string())
            } else {
                Err(std::io::Error::other("no"))
            }
        })),
    };
    assert_eq!(desktop_dir(&o), "/home/ana/Escritorio");
}

#[test]
fn desktop_dir_no_desktop_at_all_the_home_folder() {
    let o = DesktopEnv {
        platform: Some(Platform::Linux),
        home: Some("/home/ana".into()),
        env: Some(HashMap::new()),
        exists: Some(Box::new(|_| false)),
        read: Some(Box::new(|_| Ok(String::new()))),
    };
    assert_eq!(desktop_dir(&o), "/home/ana");
}

// ---- config folder (no TS test; added for the Rust port) ----

#[test]
fn config_dir_uses_ac_config_dir_or_the_default() {
    let default = std::path::Path::new("/home/u")
        .join(".config")
        .join("ayojak");
    assert_eq!(config_dir_in(Some("/x/cfg"), "/home/u"), "/x/cfg");
    assert_eq!(
        config_dir_in(Some(""), "/home/u"),
        default.to_str().unwrap()
    );
    assert_eq!(config_dir_in(None, "/home/u"), default.to_str().unwrap());
}

#[test]
fn config_dir_uses_the_old_folder_only_when_the_new_one_is_missing() {
    let cfg = std::path::Path::new("/home/u").join(".config");
    let new = cfg.join("ayojak").to_string_lossy().into_owned();
    let old = cfg.join("agent-console").to_string_lossy().into_owned();
    let only_old = |p: &str| p.ends_with("agent-console");
    let both = |_: &str| true;
    let none = |_: &str| false;
    assert_eq!(config_dir_with(None, "/home/u", &only_old), old);
    assert_eq!(config_dir_with(None, "/home/u", &both), new);
    assert_eq!(config_dir_with(None, "/home/u", &none), new);
    assert_eq!(config_dir_with(Some("/x"), "/home/u", &only_old), "/x");
}

#[cfg(unix)]
#[test]
fn migrate_moves_the_old_folder_and_leaves_a_symlink() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path().to_str().unwrap();
    let old = home.path().join(".config").join("agent-console");
    std::fs::create_dir_all(old.join("sessions").join("w1")).unwrap();
    std::fs::write(old.join("token"), "t0k").unwrap();

    let moved = migrate_config_dir(h).unwrap();
    let new = home.path().join(".config").join("ayojak");
    assert_eq!(moved.as_deref(), new.to_str());
    assert_eq!(std::fs::read_to_string(new.join("token")).unwrap(), "t0k");
    assert!(
        std::fs::symlink_metadata(&old)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    // The old path still reaches the same files.
    assert_eq!(std::fs::read_to_string(old.join("token")).unwrap(), "t0k");
    assert!(old.join("sessions").join("w1").is_dir());
    assert_eq!(config_dir_in(None, h), new.to_str().unwrap());
    // A second run does nothing.
    assert_eq!(migrate_config_dir(h).unwrap(), None);
}

#[cfg(unix)]
#[test]
fn migrate_does_nothing_for_a_new_install_or_when_both_folders_exist() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path().to_str().unwrap();
    assert_eq!(migrate_config_dir(h).unwrap(), None);
    let cfg = home.path().join(".config");
    std::fs::create_dir_all(cfg.join("agent-console")).unwrap();
    std::fs::create_dir_all(cfg.join("ayojak")).unwrap();
    assert_eq!(migrate_config_dir(h).unwrap(), None);
    assert!(cfg.join("agent-console").is_dir());
    assert!(
        !std::fs::symlink_metadata(cfg.join("agent-console"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn path_helpers_join_below_the_config_folder() {
    let root = std::path::Path::new("/c");
    assert_eq!(
        session_dir_in("/c", "w1"),
        root.join("sessions").join("w1").to_str().unwrap()
    );
    assert_eq!(
        config_path_in("/c"),
        root.join("config.json").to_str().unwrap()
    );
    assert_eq!(
        state_path_in("/c"),
        root.join("state.json").to_str().unwrap()
    );
    assert_eq!(token_path_in("/c"), root.join("token").to_str().unwrap());
}

// ---- withUserBins (tests/userpath.test.ts) ----

fn opts(
    exists: Box<dyn Fn(&str) -> bool + Send + Sync>,
    platform: Option<Platform>,
) -> UserBinsOpts {
    UserBinsOpts {
        home: Some("/home/u".into()),
        exists: Some(exists),
        platform,
    }
}

fn parts(s: &str) -> Vec<&str> {
    s.split(':').collect()
}

fn user_bin(dir: &str) -> String {
    format!("/home/u{}{dir}", std::path::MAIN_SEPARATOR)
}

#[test]
fn with_user_bins_adds_the_user_bin_folders_a_login_shell_has_when_the_path_has_none() {
    let out = with_user_bins(
        "/usr/bin:/bin",
        &opts(Box::new(|_| true), Some(Platform::Linux)),
    );
    assert_eq!(
        parts(&out),
        [
            user_bin(".local/bin").as_str(),
            user_bin(".bun/bin").as_str(),
            user_bin(".claude/local").as_str(),
            "/usr/bin",
            "/bin"
        ]
    );
}

#[test]
fn with_user_bins_keeps_the_path_as_it_is_when_the_folders_are_already_in_it() {
    let p = [
        user_bin(".local/bin"),
        user_bin(".bun/bin"),
        user_bin(".claude/local"),
        "/usr/bin".into(),
    ]
    .join(":");
    assert_eq!(
        with_user_bins(&p, &opts(Box::new(|_| true), Some(Platform::Linux))),
        p
    );
}

#[test]
fn with_user_bins_skips_folders_that_do_not_exist() {
    let out = with_user_bins(
        "/usr/bin",
        &opts(Box::new(|d| d.ends_with(".local/bin")), None),
    );
    assert_eq!(out, format!("{}:/usr/bin", user_bin(".local/bin")));
}

#[test]
fn with_user_bins_macos_adds_the_homebrew_and_usr_local_bin_folders_at_the_end() {
    let out = with_user_bins(
        "/usr/bin:/bin",
        &opts(Box::new(|_| true), Some(Platform::Darwin)),
    );
    assert_eq!(
        parts(&out),
        [
            user_bin(".local/bin").as_str(),
            user_bin(".bun/bin").as_str(),
            user_bin(".claude/local").as_str(),
            "/usr/bin",
            "/bin",
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin"
        ]
    );
}

#[test]
fn with_user_bins_macos_does_not_add_a_system_folder_that_is_already_in_the_path_or_missing() {
    let out = with_user_bins(
        "/opt/homebrew/bin:/usr/bin",
        &opts(
            Box::new(|d| d != "/usr/local/bin" && !d.starts_with("/home/u")),
            Some(Platform::Darwin),
        ),
    );
    assert_eq!(out, "/opt/homebrew/bin:/usr/bin:/opt/homebrew/sbin");
}

#[test]
fn with_user_bins_linux_adds_no_homebrew_folders() {
    let out = with_user_bins(
        "/usr/bin",
        &opts(
            Box::new(|d| !d.starts_with("/home/u")),
            Some(Platform::Linux),
        ),
    );
    assert_eq!(out, "/usr/bin");
}

// ---- loginShellPath ----

fn fixed(out: &'static str, code: i32) -> RunFn {
    Box::new(move |_| {
        Box::pin(async move {
            Ok(ShellOut {
                out: out.to_string(),
                code,
            })
        })
    })
}

fn sh_opts(shell: &str, run: Option<RunFn>) -> LoginShellOpts {
    LoginShellOpts {
        shell: Some(shell.into()),
        run,
        timeout_ms: None,
        tty: Some(false),
    }
}

fn sv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn login_shell_runs_the_login_shell_and_takes_the_text_between_the_markers() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let run: RunFn = Box::new(move |c| {
        *s2.lock().unwrap() = c;
        Box::pin(async {
            Ok(ShellOut {
                out: "Welcome!\nnvm ok\n__AC_PATH_START__/n/bin:/usr/bin__AC_PATH_END__bye\n"
                    .into(),
                code: 0,
            })
        })
    });
    assert_eq!(
        login_shell_path(sh_opts("/bin/zsh", Some(run)))
            .await
            .as_deref(),
        Some("/n/bin:/usr/bin")
    );
    assert_eq!(
        *seen.lock().unwrap(),
        sv(&[
            "/bin/zsh",
            "-lic",
            "printf '%s' \"__AC_PATH_START__${PATH}__AC_PATH_END__\""
        ])
    );
}

#[tokio::test]
async fn login_shell_no_markers_or_a_failed_shell_gives_none() {
    assert_eq!(
        login_shell_path(sh_opts("/bin/sh", Some(fixed("nothing", 0)))).await,
        None
    );
    assert_eq!(
        login_shell_path(sh_opts("/bin/sh", Some(fixed("", 1)))).await,
        None
    );
    let boom: RunFn = Box::new(|_| Box::pin(async { Err(anyhow::anyhow!("no shell")) }));
    assert_eq!(login_shell_path(sh_opts("/bin/sh", Some(boom))).await, None);
}

#[tokio::test]
async fn login_shell_a_shell_that_does_not_answer_in_time_gives_none() {
    let run: RunFn = Box::new(|_| Box::pin(std::future::pending()));
    let mut o = sh_opts("/bin/sh", Some(run));
    o.timeout_ms = Some(50);
    let t0 = Instant::now();
    assert_eq!(login_shell_path(o).await, None);
    assert!(t0.elapsed() < Duration::from_secs(1));
}

#[cfg(unix)]
#[tokio::test]
async fn login_shell_a_real_shell_that_hangs_is_killed_at_the_timeout() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let sh = dir.path().join("slowsh");
    std::fs::write(&sh, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut o = sh_opts(sh.to_str().unwrap(), None);
    o.timeout_ms = Some(200);
    let t0 = Instant::now();
    assert_eq!(login_shell_path(o).await, None);
    assert!(t0.elapsed() < Duration::from_secs(2));
}

#[test]
fn merge_path_keeps_the_order_of_the_first_path_then_adds_the_new_entries_of_the_second() {
    assert_eq!(
        merge_path(Some("/usr/bin:/bin"), Some("/n/bin:/usr/bin:/v/bin:/n/bin")),
        "/usr/bin:/bin:/n/bin:/v/bin"
    );
    assert_eq!(merge_path(Some("/usr/bin"), None), "/usr/bin");
    assert_eq!(merge_path(None, Some("/a::/b")), "/a:/b");
}

#[tokio::test]
async fn server_path_adds_the_login_shell_entries_after_the_own_path() {
    // User bin folders may precede the merged entries and Homebrew folders may follow them.
    let out = server_path(Some("/usr/bin:/bin"), async {
        Some("/nvm/bin:/usr/bin".to_string())
    })
    .await;
    let p: Vec<&str> = out.split(':').collect();
    assert!(
        p.windows(3).any(|p| p == ["/usr/bin", "/bin", "/nvm/bin"]),
        "{out}"
    );
}

#[tokio::test]
async fn login_shell_the_probe_is_skipped_when_stdin_is_a_terminal() {
    let ran = Arc::new(Mutex::new(false));
    let r2 = ran.clone();
    let run: RunFn = Box::new(move |_| {
        *r2.lock().unwrap() = true;
        Box::pin(async {
            Ok(ShellOut {
                out: "__AC_PATH_START__/x__AC_PATH_END__".into(),
                code: 0,
            })
        })
    });
    let mut o = sh_opts("/bin/zsh", Some(run));
    o.tty = Some(true);
    assert_eq!(login_shell_path(o).await, None);
    assert!(!*ran.lock().unwrap());
    let run2: RunFn = fixed("__AC_PATH_START__/x__AC_PATH_END__", 0);
    assert_eq!(
        login_shell_path(sh_opts("/bin/zsh", Some(run2)))
            .await
            .as_deref(),
        Some("/x")
    );
}

#[tokio::test]
async fn login_shell_a_posix_shell_keeps_the_braces_and_fish_joins_its_path_list_with_a_colon() {
    let cmds: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(vec![]));
    let mk = |cmds: Arc<Mutex<Vec<Vec<String>>>>| -> RunFn {
        Box::new(move |c| {
            cmds.lock().unwrap().push(c);
            Box::pin(async {
                Ok(ShellOut {
                    out: "__AC_PATH_START__/x__AC_PATH_END__".into(),
                    code: 0,
                })
            })
        })
    };
    login_shell_path(sh_opts("/bin/bash", Some(mk(cmds.clone())))).await;
    login_shell_path(sh_opts("/usr/local/bin/fish", Some(mk(cmds.clone())))).await;
    let c = cmds.lock().unwrap();
    assert_eq!(
        c[0],
        sv(&[
            "/bin/bash",
            "-lic",
            "printf '%s' \"__AC_PATH_START__${PATH}__AC_PATH_END__\""
        ])
    );
    assert_eq!(
        c[1],
        sv(&[
            "/usr/local/bin/fish",
            "-lic",
            "printf '%s' __AC_PATH_START__(string join : $PATH)__AC_PATH_END__"
        ])
    );
}

// ---- folderProblem (no TS test; added for the Rust port) ----

#[test]
fn folder_problem_maps_the_error_codes() {
    use std::io::{Error, ErrorKind};
    let denied = |_: &str| Err(Error::from(ErrorKind::PermissionDenied));
    assert!(
        folder_problem("/d", denied, Platform::Darwin)
            .unwrap()
            .starts_with("macOS blocks access to /d. Give Ayojak")
    );
    assert_eq!(
        folder_problem("/d", denied, Platform::Linux).as_deref(),
        Some("No permission to read /d.")
    );
    assert_eq!(
        folder_problem(
            "/d",
            |_| Err(Error::from(ErrorKind::NotFound)),
            Platform::Linux
        )
        .as_deref(),
        Some("/d does not exist.")
    );
    assert_eq!(
        folder_problem("/d", |_| Err(Error::other("x")), Platform::Linux),
        None
    );
    assert_eq!(folder_problem("/d", |_| Ok(()), Platform::Linux), None);
}

// ---- homeDir (review #1): the same rules as `os.homedir()` of Node ----

#[test]
fn home_dir_unix_home_else_the_password_database() {
    let e = env_of(&[("HOME", "/home/a")]);
    let os = || Some("/home/pw".to_string());
    assert_eq!(home_dir_in(Platform::Linux, &e, os), "/home/a");
    assert_eq!(home_dir_in(Platform::Linux, &env_of(&[]), os), "/home/pw");
    assert_eq!(
        home_dir_in(Platform::Darwin, &env_of(&[("HOME", "")]), os),
        "/home/pw"
    );
}

#[test]
fn home_dir_windows_userprofile_else_homedrive_homepath() {
    let none = || None;
    let e = env_of(&[("USERPROFILE", r"C:\Users\a"), ("HOME", "/c/x")]);
    assert_eq!(home_dir_in(Platform::Win32, &e, none), r"C:\Users\a");
    let e = env_of(&[("HOMEDRIVE", "D:"), ("HOMEPATH", r"\Users\b")]);
    assert_eq!(home_dir_in(Platform::Win32, &e, none), r"D:\Users\b");
}

#[cfg(unix)]
#[test]
fn home_dir_of_the_os_is_not_empty() {
    assert!(!os_home_dir().unwrap_or_default().is_empty());
}
