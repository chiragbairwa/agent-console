//! Port of `tests/sendtohost.test.ts` (24 tests).
//!
//! Rulings:
//! - `AC_CONFIG_DIR` is set one time for the process. Each test has its own `Store` folder.
//! - The local runner is a closure. `real_run` is the real `default_run` (real git in a temp repo).
//! - A test that changes a worker uses `Registry::edit_worker`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use ac_core::fakes::FakeTmux;
use ac_core::hostpool::{HostPool, PoolOpts, TmuxPool};
use ac_core::paths::home_dir;
use ac_core::sendtohost::{
    Deps, LocalResult, LocalRun, RunOpts, SendOpts, SendStep, StepName, default_run, send_preview,
    send_to_host,
};
use ac_core::ssh::{BoxFut, ExecResult, Spawner};
use ac_core::store::Store;
use ac_core::types::{Host, Status};
use ac_core::workers::{Registry, RegistryOpts, SpawnInput};

type Rec = Arc<Mutex<Vec<(String, Option<String>)>>>;
type Answer = Box<dyn Fn(&str) -> Option<ExecResult> + Send + Sync>;

struct Ctx {
    reg: Registry,
    hosts: HostPool,
    id: String,
    src: PathBuf,
    remote: Rec,
    answers: Arc<Mutex<Vec<Answer>>>,
    _dirs: Vec<tempfile::TempDir>,
}

impl Ctx {
    fn remote(&self) -> Vec<(String, Option<String>)> {
        self.remote.lock().unwrap().clone()
    }
    fn answer(&self, f: impl Fn(&str) -> Option<ExecResult> + Send + Sync + 'static) {
        self.answers.lock().unwrap().push(Box::new(f));
    }
    fn find(&self, w: &str) -> Option<(String, Option<String>)> {
        self.remote().into_iter().find(|x| x.0.contains(w))
    }
    fn has(&self, w: &str) -> bool {
        self.find(w).is_some()
    }
    fn index(&self, w: &str) -> Option<usize> {
        self.remote().iter().position(|x| x.0.contains(w))
    }
    fn edit(&self, f: impl FnOnce(&mut ac_core::types::Worker)) {
        self.reg.edit_worker(&self.id, f).unwrap();
    }
    fn status(&self) -> Status {
        self.reg.get(&self.id).unwrap().status
    }
    fn opts(&self) -> SendOpts {
        base(&self.id)
    }
}

fn init_env() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        // SAFETY: this runs one time, before a test reads the variable.
        unsafe { std::env::set_var("AC_CONFIG_DIR", d.path()) };
        d
    });
}

fn git(cwd: &Path, a: &[&str]) -> String {
    let p = Command::new("git")
        .args(["-c", "user.email=a@b.c", "-c", "user.name=T"])
        .args(a)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(p.status.success(), "{}", String::from_utf8_lossy(&p.stderr));
    String::from_utf8_lossy(&p.stdout).into_owned()
}

fn mk_source(root: &Path) -> PathBuf {
    let root = std::fs::canonicalize(root).unwrap();
    let repo = root.join("app");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    git(&repo, &["checkout", "-qb", "feat/x"]);
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "second"]);
    repo
}

fn mac() -> Host {
    Host {
        id: "mac".into(),
        name: "Mac".into(),
        group: None,
        labels: None,
        color: None,
        ssh: "macmini".into(),
        port: None,
        identity_file: None,
        jump: None,
        roots: vec!["/Users/me/code".into()],
        tunnel_port: Some(17878),
        auto_connect: None,
        reconnect: None,
        warn_sleep: None,
        notes: None,
    }
}

async fn mk_reg(up: bool) -> Ctx {
    init_env();
    let cfg_dir = tempfile::tempdir().unwrap();
    let src_dir = tempfile::tempdir().unwrap();
    let remote: Rec = Default::default();
    let answers: Arc<Mutex<Vec<Answer>>> = Default::default();
    let (rc, ac) = (remote.clone(), answers.clone());
    let spawn: Spawner = Arc::new(move |cmd: Vec<String>, stdin: Option<String>, _t| {
        let last = cmd.last().cloned().unwrap_or_default();
        let r = (|| {
            if cmd[0] != "ssh" {
                return ExecResult::default();
            }
            if last.contains("HOME") {
                return ExecResult {
                    out: "/Users/me".into(),
                    ..Default::default()
                };
            }
            if last.contains("'echo'") {
                return ExecResult {
                    out: "ok\n".into(),
                    ..Default::default()
                };
            }
            rc.lock().unwrap().push((last.clone(), stdin));
            for a in ac.lock().unwrap().iter() {
                if let Some(r) = a(&last) {
                    return r;
                }
            }
            if last.contains("'find'") {
                return ExecResult {
                    out: "/Users/me/code/app/.git\n".into(),
                    ..Default::default()
                };
            }
            ExecResult::default()
        })();
        let f: BoxFut<'static, ExecResult> = Box::pin(async move { r });
        f
    });
    let mut po = PoolOpts::new(7878, "/tmp/ac-send-ssh");
    po.spawn = Some(spawn);
    po.every = Some(Arc::new(|_, _| Box::new(|| {})));
    let hosts = HostPool::new(vec![mac()], po);
    if up {
        hosts.link("mac").unwrap().connect().await;
    }
    let tmux = Arc::new(FakeTmux::new());
    let mut o = RegistryOpts::new(vec!["/bin/ac".into()], "http://x", "t").start_ok();
    o.inherited_otel_attrs = Some(String::new());
    o.exec = Some(Arc::new(|_, _| Box::pin(async { Ok(()) })));
    o.hosts = Some(hosts.clone());
    o.store = Some(Store::new(cfg_dir.path()));
    let cfg = o.store.as_ref().unwrap().load_config();
    let reg = Registry::new(TmuxPool::new(tmux.as_api(), hosts.clone()), cfg, o);
    let src = mk_source(src_dir.path());
    let w = reg
        .spawn(SpawnInput::new("Src", src.to_string_lossy()))
        .await
        .unwrap();
    reg.edit_worker(&w.id, |w| w.branch = Some("feat/x".into()));
    Ctx {
        reg,
        hosts,
        id: w.id,
        src,
        remote,
        answers,
        _dirs: vec![cfg_dir, src_dir],
    }
}

fn base(id: &str) -> SendOpts {
    SendOpts {
        id: id.into(),
        to: "mac".into(),
        branch: true,
        patch: false,
        brief: None,
        folder: None,
        stop_source: false,
    }
}

fn real_run() -> Deps {
    Deps {
        run: Some(default_run()),
    }
}

/// A runner that records the commands and runs them for real.
fn spy_run(log: Arc<Mutex<Vec<Vec<String>>>>) -> Deps {
    let real = default_run();
    let run: LocalRun = Arc::new(move |cmd, cwd, o| {
        log.lock().unwrap().push(cmd.clone());
        real(cmd, cwd, o)
    });
    Deps { run: Some(run) }
}

/// A runner that stubs rsync and runs the rest for real.
fn stub_rsync(log: Arc<Mutex<Vec<Vec<String>>>>) -> Deps {
    let real = default_run();
    let run: LocalRun = Arc::new(move |cmd: Vec<String>, cwd: String, o: RunOpts| {
        if cmd[0] == "rsync" {
            log.lock().unwrap().push(cmd);
            let f: BoxFut<'static, LocalResult> = Box::pin(async { LocalResult::default() });
            return f;
        }
        real(cmd, cwd, o)
    });
    Deps { run: Some(run) }
}

fn names(steps: &[SendStep]) -> Vec<(&'static str, bool)> {
    steps.iter().map(|s| (s.name.as_str(), s.ok)).collect()
}
fn step(steps: &[SendStep], n: StepName) -> Option<SendStep> {
    steps.iter().find(|s| s.name == n).cloned()
}
fn code(c: i32, err: &str) -> ExecResult {
    ExecResult {
        code: c,
        err: err.into(),
        ..Default::default()
    }
}
fn out(o: &str) -> ExecResult {
    ExecResult {
        out: o.into(),
        ..Default::default()
    }
}

fn b64_decode(s: &str) -> Vec<u8> {
    let t = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut acc, mut bits, mut o) = (0u32, 0u32, vec![]);
    for c in s.bytes().filter(|c| *c != b'=') {
        acc = (acc << 6) | t.iter().position(|x| *x == c).unwrap() as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            o.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    o
}

/// A new folder in the real home folder. `hidden` makes a hidden one.
fn home_tmp(hidden: bool) -> tempfile::TempDir {
    let home = std::fs::canonicalize(home_dir()).unwrap();
    tempfile::Builder::new()
        .prefix(if hidden {
            ".ac-send-hidden-"
        } else {
            "ac-send-"
        })
        .tempdir_in(home)
        .unwrap()
}

#[tokio::test]
async fn check_fails_when_the_target_is_not_up_only_the_check_step_runs() {
    let c = mk_reg(false).await;
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), Deps::default()).await;
    assert_eq!(names(&r.steps), vec![("check", false)]);
    assert_eq!(c.remote().len(), 0);
}

#[tokio::test]
async fn check_fails_when_the_repo_folder_is_not_under_a_target_root() {
    let c = mk_reg(true).await;
    c.answer(|c| c.contains("'find'").then(|| out("")));
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), Deps::default()).await;
    assert_eq!(
        r.steps,
        vec![SendStep {
            name: StepName::Check,
            ok: false,
            text: "app is not on Mac".into()
        }]
    );
}

#[tokio::test]
async fn check_fails_for_a_remote_source_worker() {
    let c = mk_reg(true).await;
    c.edit(|w| w.host = Some("mac".into()));
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), Deps::default()).await;
    assert_eq!(
        r.steps[0],
        SendStep {
            name: StepName::Check,
            ok: false,
            text: "Send to Host works from a worker on this computer for now".into()
        }
    );
}

#[tokio::test]
async fn bundle_git_bundle_create_runs_locally_then_git_fetch_on_the_host_then_rm() {
    let c = mk_reg(true).await;
    let log = Arc::new(Mutex::new(vec![]));
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), spy_run(log.clone())).await;
    assert!(step(&r.steps, StepName::Bundle).unwrap().ok);
    assert!(
        log.lock()
            .unwrap()
            .iter()
            .any(|x| x[..3].join(" ") == "git bundle create")
    );
    let write = c.find("openssl").unwrap();
    let re = regex::Regex::new(r"/tmp/ac-src-[a-z0-9]+\.bundle").unwrap();
    assert!(re.is_match(&write.0));
    let bytes = b64_decode(write.1.as_deref().unwrap());
    assert!(String::from_utf8_lossy(&bytes).starts_with("# v2 git bundle"));
    let fetch_i = c.index("'fetch'").unwrap();
    let remote = c.remote();
    assert!(remote[fetch_i].0.contains("'-C' '/Users/me/code/app'"));
    // No target ref: a fetch into a branch that the host has checked out would be refused.
    let re = regex::Regex::new(r"'/tmp/ac-src-[a-z0-9]+\.bundle' 'feat/x'$").unwrap();
    assert!(re.is_match(&remote[fetch_i].0));
    assert!(!remote[fetch_i].0.contains(":feat/x"));
    assert!(remote[fetch_i + 1].0.contains("'rm' '-f'"));
}

#[tokio::test]
async fn a_failed_fetch_stops_the_move_the_source_is_not_stopped_activity_names_bundle() {
    let c = mk_reg(true).await;
    c.answer(|c| c.contains("'fetch'").then(|| code(1, "no room")));
    let mut o = c.opts();
    o.stop_source = true;
    let r = send_to_host(&c.reg, &c.hosts, o, real_run()).await;
    let last = r.steps.last().unwrap();
    assert_eq!((last.name, last.ok), (StepName::Bundle, false));
    assert_eq!(
        names(&r.steps).iter().map(|x| x.0).collect::<Vec<_>>(),
        vec!["check", "bundle"]
    );
    assert_ne!(c.status(), Status::Stopped);
    assert!(
        c.reg
            .state()
            .activity
            .iter()
            .any(|a| a.text.starts_with("Send to Mac: bundle failed: "))
    );
    assert!(c.has("'rm' '-f'"));
}

#[tokio::test]
async fn the_new_worker_gets_the_same_branch_name_made_from_the_sent_commit_when_the_host_does_not_have_it()
 {
    let c = mk_reg(true).await;
    let sha = git(&c.src, &["rev-parse", "feat/x"]).trim().to_string();
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), real_run()).await;
    let w = r.worker.unwrap();
    assert_eq!(w.host.as_deref(), Some("mac"));
    assert_eq!(w.name, "Src-mac");
    let add = c.find("'worktree' 'add'").unwrap();
    assert!(add.0.contains("'-b' 'feat/x' '--'"));
    assert!(add.0.ends_with(&format!("'{sha}'")));
}

#[tokio::test]
async fn a_second_send_never_reuses_a_host_branch_feat_x_and_feat_x_mac_exist_so_feat_x_mac_2() {
    let c = mk_reg(true).await;
    c.answer(|c| {
        c.contains("'for-each-ref'")
            .then(|| out("main\nfeat/x\nfeat/x-mac\n"))
    });
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), real_run()).await;
    assert!(step(&r.steps, StepName::Start).unwrap().ok);
    assert!(
        c.find("'worktree' 'add'")
            .unwrap()
            .0
            .contains("'-b' 'feat/x-mac-2' '--'")
    );
}

#[tokio::test]
async fn a_repo_with_no_remote_sends_all_of_main_and_main_checked_out_on_the_host_does_not_stop_it()
{
    let c = mk_reg(true).await;
    c.edit(|w| w.branch = Some("main".into()));
    c.answer(|c| c.contains("'for-each-ref'").then(|| out("main\n")));
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), real_run()).await;
    assert_eq!(
        names(&r.steps),
        vec![("check", true), ("bundle", true), ("start", true)]
    );
    assert!(c.find("'fetch'").unwrap().0.ends_with("'main'"));
    assert!(
        c.find("'worktree' 'add'")
            .unwrap()
            .0
            .contains("'-b' 'main-mac' '--'")
    );
}

#[tokio::test]
async fn branch_false_the_new_branch_name_is_free_and_starts_at_the_host_head() {
    let c = mk_reg(true).await;
    c.answer(|c| c.contains("'for-each-ref'").then(|| out("feat/x\n")));
    let mut o = c.opts();
    o.branch = false;
    let r = send_to_host(&c.reg, &c.hosts, o, Deps::default()).await;
    assert!(step(&r.steps, StepName::Start).unwrap().ok);
    let add = c.find("'worktree' 'add'").unwrap().0;
    assert!(add.contains("'-b' 'feat/x-mac' '--'"));
    // No start commit: the host HEAD.
    assert!(regex::Regex::new(r"'--' '[^']+'$").unwrap().is_match(&add));
}

#[tokio::test]
async fn patch_is_applied_with_git_apply_on_the_new_worktree() {
    let c = mk_reg(true).await;
    std::fs::write(c.src.join("a.txt"), "changed\n").unwrap();
    let mut o = c.opts();
    o.patch = true;
    let r = send_to_host(&c.reg, &c.hosts, o, Deps::default()).await;
    assert!(step(&r.steps, StepName::Patch).unwrap().ok);
    let ap = c.find("'apply'").unwrap();
    assert!(ap.0.contains("'-C' '/Users/me/code/worktrees/app-feat-x'"));
    assert!(ap.1.unwrap().contains("+changed"));
}

#[tokio::test]
async fn an_empty_patch_is_skipped_as_ok_with_no_changes() {
    let c = mk_reg(true).await;
    let mut o = c.opts();
    o.patch = true;
    let r = send_to_host(&c.reg, &c.hosts, o, Deps::default()).await;
    assert_eq!(
        step(&r.steps, StepName::Patch).unwrap(),
        SendStep {
            name: StepName::Patch,
            ok: true,
            text: "no changes".into()
        }
    );
    assert!(!c.has("'apply'"));
}

#[tokio::test]
async fn stop_source_false_keeps_the_source_running_true_stops_it_after_all_steps_are_ok() {
    let a = mk_reg(true).await;
    send_to_host(&a.reg, &a.hosts, a.opts(), Deps::default()).await;
    assert_ne!(a.status(), Status::Stopped);
    let b = mk_reg(true).await;
    let mut o = b.opts();
    o.stop_source = true;
    let r = send_to_host(&b.reg, &b.hosts, o, Deps::default()).await;
    let last = r.steps.last().unwrap();
    assert_eq!((last.name, last.ok), (StepName::Stop, true));
    assert_eq!(b.status(), Status::Stopped);
}

#[tokio::test]
async fn the_brief_becomes_the_first_prompt_of_the_new_worker() {
    let c = mk_reg(true).await;
    let mut o = c.opts();
    o.brief = Some("Finish the login form".into());
    send_to_host(&c.reg, &c.hosts, o, Deps::default()).await;
    assert!(
        c.find("new-session")
            .unwrap()
            .0
            .contains("Finish the login form")
    );
}

#[tokio::test]
async fn folder_rsync_gets_s_a_fixed_e_string_with_a_quoted_sock_and_an_unquoted_dest() {
    let c = mk_reg(true).await;
    let folder = home_tmp(false);
    let log = Arc::new(Mutex::new(vec![]));
    let mut o = c.opts();
    o.folder = Some(folder.path().to_string_lossy().into_owned());
    let r = send_to_host(&c.reg, &c.hosts, o, stub_rsync(log.clone())).await;
    assert!(step(&r.steps, StepName::Folder).unwrap().ok);
    let name = folder
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let l = log.lock().unwrap();
    assert_eq!(
        l[0][..5].to_vec(),
        vec![
            "rsync",
            "-az",
            "-s",
            "-e",
            "ssh -S '/tmp/ac-send-ssh/mac.sock' -o BatchMode=yes"
        ]
    );
    assert_eq!(l[0].last().unwrap(), &format!("macmini:/Users/me/{name}/"));
}

#[tokio::test]
async fn folder_the_home_folder_a_hidden_home_folder_and_an_outside_folder_are_refused() {
    let home = home_dir();
    for f in [home.clone(), format!("{home}/.ssh"), "/etc".to_string()] {
        let c = mk_reg(true).await;
        let log = Arc::new(Mutex::new(vec![]));
        let mut o = c.opts();
        o.folder = Some(f);
        let r = send_to_host(&c.reg, &c.hosts, o, stub_rsync(log.clone())).await;
        assert!(!step(&r.steps, StepName::Folder).unwrap().ok);
        assert_eq!(log.lock().unwrap().len(), 0);
        assert!(r.worker.is_none());
    }
}

#[tokio::test]
async fn folder_a_relative_folder_resolves_against_the_cwd_of_the_worker() {
    let c = mk_reg(true).await;
    std::fs::create_dir(c.src.join("assets")).unwrap();
    let log = Arc::new(Mutex::new(vec![]));
    let mut o = c.opts();
    o.folder = Some("assets".into());
    let r = send_to_host(&c.reg, &c.hosts, o, stub_rsync(log.clone())).await;
    assert!(step(&r.steps, StepName::Folder).unwrap().ok);
    let l = log.lock().unwrap();
    assert_eq!(
        l[0][l[0].len() - 2],
        format!("{}/", c.src.join("assets").display())
    );
}

#[tokio::test]
async fn patch_apply_runs_before_new_session_a_failed_apply_starts_no_worker_and_keeps_the_source()
{
    let a = mk_reg(true).await;
    std::fs::write(a.src.join("a.txt"), "changed\n").unwrap();
    let mut o = a.opts();
    o.patch = true;
    send_to_host(&a.reg, &a.hosts, o, Deps::default()).await;
    let i_apply = a.index("'apply'").unwrap();
    let i_start = a.index("new-session").unwrap();
    assert!(i_apply < i_start);

    let b = mk_reg(true).await;
    std::fs::write(b.src.join("a.txt"), "changed\n").unwrap();
    b.answer(|c| c.contains("'apply'").then(|| code(1, "does not apply")));
    let mut o = b.opts();
    o.patch = true;
    o.stop_source = true;
    let r = send_to_host(&b.reg, &b.hosts, o, Deps::default()).await;
    let p = step(&r.steps, StepName::Patch).unwrap();
    assert!(!p.ok);
    assert!(p.text.contains(
        "patch failed: does not apply (worktree at /Users/me/code/worktrees/app-feat-x)"
    ));
    assert!(
        !r.steps
            .iter()
            .any(|s| s.name == StepName::Start || s.name == StepName::Stop)
    );
    assert!(r.worker.is_none());
    assert!(!b.has("new-session"));
    assert_ne!(b.status(), Status::Stopped);
}

#[tokio::test]
async fn check_fails_when_branch_true_and_the_worker_has_no_branch() {
    let c = mk_reg(true).await;
    git(&c.src, &["checkout", "-q", "--detach"]);
    c.edit(|w| w.branch = None);
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), Deps::default()).await;
    assert_eq!(
        r.steps,
        vec![SendStep {
            name: StepName::Check,
            ok: false,
            text: "Src has no branch to send".into()
        }]
    );
}

#[tokio::test]
async fn a_failed_bundle_write_still_runs_rm_f() {
    let c = mk_reg(true).await;
    c.answer(|c| c.contains("openssl").then(|| code(1, "no openssl")));
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), real_run()).await;
    let last = r.steps.last().unwrap();
    assert_eq!((last.name, last.ok), (StepName::Bundle, false));
    assert!(c.has("'rm' '-f'"));
}

#[tokio::test]
async fn send_preview_counts_ahead_commits_and_dirty_lines() {
    let c = mk_reg(true).await;
    git(&c.src, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(
        &c.src,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    std::fs::write(c.src.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let p = send_preview(&c.reg, &c.hosts, &c.id, "mac", real_run())
        .await
        .unwrap();
    assert_eq!(p.ahead, 1);
    assert_eq!(p.dirty_files, 1);
    assert_eq!(p.dirty_lines, 2);
    assert!(p.repo_found);
    let _ = p.checks;
}

#[tokio::test]
async fn folder_a_folder_inside_the_worker_folder_is_allowed_even_when_the_worker_folder_is_under_a_hidden_home_folder()
 {
    let c = mk_reg(true).await;
    let hidden = home_tmp(true);
    std::fs::create_dir(hidden.path().join("assets")).unwrap();
    let cwd = hidden.path().to_string_lossy().into_owned();
    c.edit(|w| w.cwd = cwd);
    let log = Arc::new(Mutex::new(vec![]));
    let mut o = c.opts();
    o.branch = false;
    o.folder = Some("assets".into());
    let r = send_to_host(&c.reg, &c.hosts, o, stub_rsync(log.clone())).await;
    assert!(step(&r.steps, StepName::Folder).unwrap().ok);
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn folder_a_hidden_home_folder_outside_the_worker_folder_is_still_refused() {
    let c = mk_reg(true).await;
    let hidden = home_tmp(true);
    let log = Arc::new(Mutex::new(vec![]));
    let mut o = c.opts();
    o.branch = false;
    o.folder = Some(hidden.path().to_string_lossy().into_owned());
    let r = send_to_host(&c.reg, &c.hosts, o, stub_rsync(log.clone())).await;
    assert!(!step(&r.steps, StepName::Folder).unwrap().ok);
    assert_eq!(log.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn zero_commits_ahead_no_empty_bundle_the_new_worker_gets_a_new_branch_from_the_local_head_commit()
 {
    let c = mk_reg(true).await;
    git(
        &c.src,
        &["update-ref", "refs/remotes/origin/main", "feat/x"],
    );
    c.answer(|c| c.contains("'for-each-ref'").then(|| out("feat/x\n")));
    let head = git(&c.src, &["rev-parse", "HEAD"]).trim().to_string();
    let r = send_to_host(&c.reg, &c.hosts, c.opts(), real_run()).await;
    assert_eq!(
        step(&r.steps, StepName::Bundle).unwrap(),
        SendStep {
            name: StepName::Bundle,
            ok: true,
            text: "no commits to send".into()
        }
    );
    assert!(!c.has("openssl"));
    let add = c.find("'worktree' 'add'").unwrap().0;
    assert!(add.contains("'-b' 'feat/x-mac'"));
    assert!(add.contains(&format!("'{head}'")));
    assert!(r.worker.is_some());
}

#[tokio::test]
async fn send_preview_gives_the_repo_name_host_name_roots_and_agent_for_the_dialog() {
    let c = mk_reg(true).await;
    let p = send_preview(&c.reg, &c.hosts, &c.id, "mac", Deps::default())
        .await
        .unwrap();
    assert_eq!(p.repo, "app");
    assert_eq!(p.host, "Mac");
    assert_eq!(p.roots, vec!["/Users/me/code".to_string()]);
    assert_eq!(p.agent, "claude");
}
