//! Port of `tests/remotefs.test.ts`.

mod hl_common;

use ac_core::dirs::{DirEntry, Place};
use ac_core::remotefs::{
    add_remote_worktree, list_remote_branches, list_remote_dirs, list_remote_repos,
    write_remote_file,
};
use ac_core::repos::Repo;
use ac_core::ssh::{BoxFut, ExecResult, HostLink, LinkOpts};
use hl_common::*;
use std::sync::{Arc, Mutex};

fn link_with(f: &Fake, roots: &[&str]) -> HostLink {
    let mut o = LinkOpts::new(7878, "/tmp/ac-rfs");
    o.spawn = Some(f.spawner());
    HostLink::new(host(roots), o)
}

#[tokio::test]
async fn write_remote_file_sends_the_body_on_stdin_with_umask_077_and_a_quoted_path() {
    let f = Fake::new().on(&["ssh", "-S", "--"], res("ok\n", "", 0));
    let l = link_with(&f, &[]);
    l.connect().await;
    write_remote_file(&l, "/h/a b/it's/x.json", "{\"a\":1}")
        .await
        .unwrap();
    let cmd = f.cmds().last().unwrap().last().unwrap().clone();
    assert!(
        cmd.contains(
            "umask 077; mkdir -p \"$(dirname \"$1\")\" && cat > \"$1\" && chmod 600 \"$1\""
        )
    );
    assert!(cmd.contains(r"'/h/a b/it'\''s/x.json'"));
    assert_eq!(f.stdins().last().unwrap().as_deref(), Some("{\"a\":1}"));
}

#[tokio::test]
async fn write_remote_file_throws_when_the_remote_command_fails() {
    let f = Fake::new().on(&["ssh", "-S", "--"], res("ok\n", "", 0));
    let l = link_with(&f, &[]);
    l.connect().await;
    l.set_spawner(Arc::new(|_c, _s, _t| -> BoxFut<'static, ExecResult> {
        Box::pin(async { res("", "disk full", 1) })
    }));
    let e = write_remote_file(&l, "/x", "b").await.unwrap_err();
    assert!(e.to_string().contains("disk full"));
}

/// A link whose remote commands are answered by `answer`. The answer gets the quoted remote command.
async fn mk_link(
    answer: impl Fn(&str) -> ExecResult + Send + Sync + 'static,
    roots: &[&str],
) -> (HostLink, Arc<Mutex<Vec<String>>>) {
    let cmds: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let ready = Arc::new(Mutex::new(false));
    let (c2, r2) = (cmds.clone(), ready.clone());
    let spawn: ac_core::ssh::Spawner = Arc::new(
        move |cmd: Vec<String>, _s, _t| -> BoxFut<'static, ExecResult> {
            let last = cmd.last().cloned().unwrap_or_default();
            let out = if cmd[0] != "ssh" {
                res("", "", 0)
            } else if last.contains("HOME") {
                res("/Users/me", "", 0)
            } else if !*r2.lock().unwrap() {
                res("ok\n", "", 0)
            } else {
                c2.lock().unwrap().push(last.clone());
                answer(&last)
            };
            Box::pin(async move { out })
        },
    );
    let mut o = LinkOpts::new(7878, "/tmp/ac-rfs2");
    o.spawn = Some(spawn);
    let l = HostLink::new(host(roots), o);
    l.connect().await;
    *ready.lock().unwrap() = true;
    (l, cmds)
}

fn out(o: &str) -> ExecResult {
    res(o, "", 0)
}
fn names(v: &[&str]) -> Vec<String> {
    s(v)
}

#[tokio::test]
async fn list_remote_repos_finds_child_folders_with_git_in_each_root_expands_sorts_by_name() {
    let (l, cmds) = mk_link(
        |c| {
            if c.contains("'/Users/me/code'") {
                out("/Users/me/code/zed/.git\n/Users/me/code/app/.git\n")
            } else {
                res("", "No such file", 1)
            }
        },
        &[],
    )
    .await;
    let repos = list_remote_repos(&l, &names(&["~/code", "/missing"]))
        .await
        .unwrap();
    assert_eq!(
        repos,
        vec![
            Repo {
                name: "app".into(),
                path: "/Users/me/code/app".into()
            },
            Repo {
                name: "zed".into(),
                path: "/Users/me/code/zed".into()
            }
        ]
    );
    assert_eq!(
        cmds.lock().unwrap()[0],
        "'find' '/Users/me/code' '-mindepth' '2' '-maxdepth' '2' '-name' '.git'"
    );
}

#[tokio::test]
async fn list_remote_dirs_lists_only_folders_hides_dotfolders_marks_git_folders_gives_parent_and_places()
 {
    let (l, cmds) = mk_link(
        |c| {
            if c.contains("'ls'") {
                out("./\n../\n.hid/\nb/\nA/\nfile.txt\nlink@\n")
            } else {
                out("/Users/me/code/b/.git\n")
            }
        },
        &["/srv/w"],
    )
    .await;
    let d = list_remote_dirs(&l, Some("/Users/me/code"), false, None)
        .await
        .unwrap();
    assert_eq!(d.path, "/Users/me/code");
    assert_eq!(d.parent.as_deref(), Some("/Users/me"));
    assert_eq!(
        d.dirs,
        vec![
            DirEntry {
                name: "A".into(),
                path: "/Users/me/code/A".into(),
                git: false
            },
            DirEntry {
                name: "b".into(),
                path: "/Users/me/code/b".into(),
                git: true
            }
        ]
    );
    assert_eq!(
        d.places,
        vec![
            Place {
                name: "Home".into(),
                path: "/Users/me".into()
            },
            Place {
                name: "w".into(),
                path: "/srv/w".into()
            }
        ]
    );
    assert_eq!(cmds.lock().unwrap()[0], "'ls' '-1pa' '--' '/Users/me/code'");
    let h = list_remote_dirs(&l, Some("/Users/me/code"), true, None)
        .await
        .unwrap();
    assert!(h.dirs.iter().any(|x| x.name == ".hid"));
}

#[tokio::test]
async fn list_remote_dirs_reports_an_error_and_no_dirs_when_ls_fails_the_root_has_no_parent() {
    let (l, _) = mk_link(|_| res("", "ls: cannot access", 2), &[]).await;
    let d = list_remote_dirs(&l, Some("/"), false, None).await.unwrap();
    assert_eq!(d.parent, None);
    assert!(d.dirs.is_empty());
    assert!(d.error.is_some_and(|e| !e.is_empty()));
}

#[tokio::test]
async fn list_remote_branches_mirrors_the_local_shape_and_a_path_with_a_space_and_x_stays_one_argument()
 {
    let (l, cmds) = mk_link(
        |c| {
            if c.contains("--show-current") {
                out("dev\n")
            } else if c.contains("refs/heads") {
                out("main\ndev\n")
            } else {
                out("origin/HEAD\norigin/main\n")
            }
        },
        &[],
    )
    .await;
    let b = list_remote_branches(&l, "/r/my repo $(x)").await;
    assert_eq!(b.current.as_deref(), Some("dev"));
    assert_eq!(b.local, names(&["dev", "main"]));
    assert_eq!(b.remote, names(&["origin/main"]));
    assert_eq!(b.error, None);
    assert!(cmds.lock().unwrap()[0].contains("'git' '-C' '/r/my repo $(x)'"));
}

#[tokio::test]
async fn list_remote_branches_reports_an_error_when_git_fails() {
    let (l, _) = mk_link(|_| res("", "fatal", 128), &[]).await;
    let b = list_remote_branches(&l, "/nope").await;
    assert_eq!(b.error.as_deref(), Some("not a git repository"));
}

#[tokio::test]
async fn add_remote_worktree_puts_dash_dash_before_the_path_and_refuses_a_relative_repo() {
    let (l, cmds) = mk_link(|_| out(""), &[]).await;
    let slug = |x: &str| x.replace('/', "-");
    let wt = add_remote_worktree(&l, "/r/app", "fix/x", Some("origin/main"), &slug, false)
        .await
        .unwrap();
    assert_eq!(wt, "/r/worktrees/app-fix-x");
    assert_eq!(
        cmds.lock().unwrap()[0],
        "'git' '-C' '/r/app' 'worktree' 'add' '-b' 'fix/x' '--' '/r/worktrees/app-fix-x' 'origin/main'"
    );
    let e = add_remote_worktree(&l, "rel/app", "x", None, &|x| x.to_string(), false)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("absolute"));
}

#[tokio::test]
async fn add_remote_worktree_with_existing_true_checks_out_the_branch_without_b() {
    let (l, cmds) = mk_link(|_| out(""), &[]).await;
    let slug = |x: &str| x.replace('/', "-");
    let wt = add_remote_worktree(&l, "/r/app", "fix/x", None, &slug, true)
        .await
        .unwrap();
    assert_eq!(wt, "/r/worktrees/app-fix-x");
    assert_eq!(
        cmds.lock().unwrap()[0],
        "'git' '-C' '/r/app' 'worktree' 'add' '--' '/r/worktrees/app-fix-x' 'fix/x'"
    );
    let e = add_remote_worktree(&l, "/r/app", "-x", None, &|x| x.to_string(), true)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("bad branch name"));
}
