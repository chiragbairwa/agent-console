//! Port of `src/sendtohost.ts`: Send to Host.
//! A worker on this computer moves to a host. The steps are: check, bundle, folder, patch, start, stop.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde::Serialize;

use crate::hostcheck::{Check, check_host};
use crate::hostpool::HostPool;
use crate::hosts::is_local;
use crate::paths::home_dir;
use crate::remotefs::{list_remote_repos, posix_basename, posix_join};
use crate::shq::shq;
use crate::ssh::{BoxFut, HostLink};
use crate::types::Worker;
use crate::workers::{BeforeStartFn, Registry, SpawnInput, WorktreeInput};

/// The input of a send.
#[derive(Clone, Debug, Default)]
pub struct SendOpts {
    pub id: String,
    pub to: String,
    pub branch: bool,
    pub patch: bool,
    pub brief: Option<String>,
    pub folder: Option<String>,
    pub stop_source: bool,
}

/// The name of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepName {
    Check,
    Bundle,
    Patch,
    Folder,
    Start,
    Stop,
}

impl StepName {
    pub fn as_str(self) -> &'static str {
        match self {
            StepName::Check => "check",
            StepName::Bundle => "bundle",
            StepName::Patch => "patch",
            StepName::Folder => "folder",
            StepName::Start => "start",
            StepName::Stop => "stop",
        }
    }
}

/// The result of one step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SendStep {
    pub name: StepName,
    pub ok: bool,
    pub text: String,
}

/// The result of a local command. `out` is the text of stdout. `bytes` is the raw stdout.
#[derive(Clone, Debug, Default)]
pub struct LocalResult {
    pub out: String,
    pub bytes: Vec<u8>,
    pub err: String,
    pub code: i32,
}

/// The options of a local command. `binary` leaves `out` empty.
#[derive(Clone, Copy, Debug, Default)]
pub struct RunOpts {
    pub binary: bool,
    pub timeout_ms: Option<u64>,
}

/// Run one command on this machine: the command, the working folder and the options.
pub type LocalRun =
    Arc<dyn Fn(Vec<String>, String, RunOpts) -> BoxFut<'static, LocalResult> + Send + Sync>;

const SLOW_MS: u64 = 120000;

/// The real local runner. Tests use a real temp repository or a stub.
// Ruling: a command that cannot start gives code -1 and the error text. The TS code throws.
pub fn default_run() -> LocalRun {
    Arc::new(|cmd: Vec<String>, cwd: String, o: RunOpts| {
        Box::pin(async move {
            let fail = |e: String| LocalResult {
                err: e,
                code: -1,
                ..Default::default()
            };
            let Some((prog, args)) = cmd.split_first() else {
                return fail("empty command".into());
            };
            let mut c = tokio::process::Command::new(prog);
            c.args(args)
                .current_dir(&cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let child = match c.spawn() {
                Ok(c) => c,
                Err(e) => return fail(e.to_string()),
            };
            let ms = o.timeout_ms.unwrap_or(SLOW_MS);
            match tokio::time::timeout(Duration::from_millis(ms), child.wait_with_output()).await {
                Err(_) => fail("timed out".into()),
                Ok(Err(e)) => fail(e.to_string()),
                Ok(Ok(p)) => LocalResult {
                    out: if o.binary {
                        String::new()
                    } else {
                        String::from_utf8_lossy(&p.stdout).into_owned()
                    },
                    bytes: p.stdout,
                    err: String::from_utf8_lossy(&p.stderr).into_owned(),
                    code: p.status.code().unwrap_or(-1),
                },
            }
        })
    })
}

/// The injected parts. A missing runner means `default_run`.
#[derive(Clone, Default)]
pub struct Deps {
    pub run: Option<LocalRun>,
}

impl Deps {
    fn runner(&self) -> LocalRun {
        self.run.clone().unwrap_or_else(default_run)
    }
}

/// Run a command with the default options.
async fn go(run: &LocalRun, cmd: &[&str], cwd: &str) -> LocalResult {
    run(
        cmd.iter().map(|s| s.to_string()).collect(),
        cwd.to_string(),
        RunOpts::default(),
    )
    .await
}

/// The branch to send: the branch of the worker, else the current branch of its folder.
async fn branch_of(w: &Worker, run: &LocalRun) -> Option<String> {
    if let Some(b) = w.branch.as_ref().filter(|b| !b.is_empty()) {
        return Some(b.clone());
    }
    let r = go(run, &["git", "branch", "--show-current"], &w.cwd).await;
    if r.code == 0 {
        Some(r.out.trim().to_string()).filter(|s| !s.is_empty())
    } else {
        None
    }
}

/// The local ref that the remote repo should already hold: origin/HEAD, origin/main or origin/master.
async fn base_of(w: &Worker, run: &LocalRun) -> Option<String> {
    let head = go(
        run,
        &["git", "symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        &w.cwd,
    )
    .await;
    let mut cand = vec![];
    if head.code == 0 && !head.out.trim().is_empty() {
        cand.push(head.out.trim().to_string());
    }
    cand.push("origin/main".into());
    cand.push("origin/master".into());
    for c in cand {
        let spec = format!("{c}^{{commit}}");
        if go(
            run,
            &["git", "rev-parse", "--verify", "--quiet", &spec],
            &w.cwd,
        )
        .await
        .code
            == 0
        {
            return Some(c);
        }
    }
    None
}

/// A branch name that the host does not have: the name itself, else <name>-<host>, else <name>-<host>-2, -3, ...
pub fn free_branch(want: &str, host_id: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(want) {
        return want.to_string();
    }
    let mut c = format!("{want}-{host_id}");
    let mut i = 2;
    while taken.contains(&c) {
        c = format!("{want}-{host_id}-{i}");
        i += 1;
    }
    c
}

/// Find the repo with the same folder name under a root of the host.
async fn find_repo(link: &HostLink, name: &str) -> Option<String> {
    let roots = link.host().roots;
    list_remote_repos(link, &roots)
        .await
        .ok()?
        .into_iter()
        .find(|r| r.name == name)
        .map(|r| r.path)
}

/// Standard base64 with padding. The bundle goes over as one line of text.
fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for ch in b.chunks(3) {
        let n = (ch[0] as u32) << 16
            | (*ch.get(1).unwrap_or(&0) as u32) << 8
            | *ch.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= ch.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// True when `p` is inside `r` and not equal to it.
fn inside(p: &Path, r: &Path) -> bool {
    p.starts_with(r) && (p != r || r.parent().is_none())
}

/// Check a local folder. It must be in the cwd of the worker or in the home folder, but not the home folder itself.
/// A hidden top-level folder of the home folder is refused unless it is inside the cwd.
/// Return its dest on the host, relative to the remote home.
fn folder_dest(folder: &str, cwd: &str, id: &str) -> Result<(String, String)> {
    let nf = || anyhow!("{folder} was not found");
    let src = std::fs::canonicalize(Path::new(cwd).join(folder)).map_err(|_| nf())?;
    let root = std::fs::canonicalize(cwd).map_err(|_| nf())?;
    let home = std::fs::canonicalize(home_dir()).map_err(|_| nf())?;
    // A worker in the home folder gets no exemption.
    let in_cwd = root != home && (src == root || inside(&src, &root));
    if src == home {
        return Err(anyhow!("the home folder cannot be sent"));
    }
    let in_home = inside(&src, &home);
    if !in_cwd && in_home {
        let first = src
            .strip_prefix(&home)
            .ok()
            .and_then(|r| r.components().next())
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default();
        if first.starts_with('.') {
            return Err(anyhow!("{folder} is a hidden folder in your home folder"));
        }
    }
    if !in_cwd && !in_home {
        return Err(anyhow!(
            "{folder} is outside the folder of the worker and your home folder"
        ));
    }
    let s = src.to_string_lossy().into_owned();
    let dest = if in_home {
        let rel: PathBuf = src.strip_prefix(&home).unwrap_or(&src).to_path_buf();
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    } else {
        let base = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| posix_basename(&s));
        posix_join(&["ac-send", id, &base])
    };
    Ok((s, dest))
}

/// The steps so far. The hook of the patch step shares it.
#[derive(Clone)]
struct Notes {
    reg: Registry,
    host_name: Arc<Mutex<String>>,
    steps: Arc<Mutex<Vec<SendStep>>>,
}

impl Notes {
    /// Record a step and log it. Return its ok flag.
    fn note(&self, name: StepName, ok: bool, text: impl Into<String>) -> bool {
        let text = text.into();
        self.steps.lock().unwrap().push(SendStep {
            name,
            ok,
            text: text.clone(),
        });
        let host = self.host_name.lock().unwrap().clone();
        let n = name.as_str();
        let state = if ok { "ok" } else { "failed" };
        self.reg
            .activity(&format!("Send to {host}: {n} {state}: {text}"));
        ok
    }
    fn all(&self) -> Vec<SendStep> {
        self.steps.lock().unwrap().clone()
    }
}

/// The result of a send.
#[derive(Clone, Debug)]
pub struct SendResult {
    pub steps: Vec<SendStep>,
    pub worker: Option<Worker>,
}

fn err_text(e: &str, fallback: &str) -> String {
    let t = e.trim();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t.to_string()
    }
}

/// Move a worker to a host. A step that fails ends the send.
pub async fn send_to_host(reg: &Registry, hosts: &HostPool, o: SendOpts, deps: Deps) -> SendResult {
    let run = deps.runner();
    let n = Notes {
        reg: reg.clone(),
        host_name: Arc::new(Mutex::new(o.to.clone())),
        steps: Default::default(),
    };
    let done = |n: &Notes| SendResult {
        steps: n.all(),
        worker: None,
    };
    let w = reg.get(&o.id);

    // --- check
    let link = match hosts.link(&o.to) {
        Ok(l) => l,
        Err(e) => {
            n.note(StepName::Check, false, e.to_string());
            return done(&n);
        }
    };
    let host = link.host();
    *n.host_name.lock().unwrap() = host.name.clone();
    let Some(w) = w else {
        n.note(StepName::Check, false, "unknown worker");
        return done(&n);
    };
    if !is_local(w.host.as_deref()) {
        n.note(
            StepName::Check,
            false,
            "Send to Host works from a worker on this computer for now",
        );
        return done(&n);
    }
    if link.state() != crate::types::LinkState::Up {
        n.note(
            StepName::Check,
            false,
            format!("{} is not connected", host.name),
        );
        return done(&n);
    }
    let Some(repo) = find_repo(&link, &w.repo).await else {
        n.note(
            StepName::Check,
            false,
            format!("{} is not on {}", w.repo, host.name),
        );
        return done(&n);
    };
    let real_branch = branch_of(&w, &run).await;
    if o.branch && real_branch.is_none() {
        n.note(
            StepName::Check,
            false,
            format!("{} has no branch to send", w.name),
        );
        return done(&n);
    }
    let branch = real_branch.unwrap_or_else(|| format!("send-{}", w.id));
    if branch.starts_with('-') {
        n.note(StepName::Check, false, "bad branch name");
        return done(&n);
    }
    n.note(StepName::Check, true, format!("{repo} on {}", host.name));

    // --- bundle: the commits of the branch go over as one Git bundle.
    // The new worker always gets a new branch on the host, made from the sent commit. A branch on the host is never
    // moved or reused: a second send still works, and the fetch never writes into a branch that the host has checked out.
    let mut start_at: Option<String> = None; // the commit of the new worktree. None: the HEAD of the host repo.
    if o.branch {
        let spec = format!("{branch}^{{commit}}");
        let sha = go(&run, &["git", "rev-parse", "--verify", &spec], &w.cwd).await;
        if sha.code != 0 {
            n.note(
                StepName::Bundle,
                false,
                err_text(&sha.err, "git rev-parse failed"),
            );
            return done(&n);
        }
        start_at = Some(sha.out.trim().to_string());
        let base = base_of(&w, &run).await;
        let count = match &base {
            Some(b) => {
                let range = format!("{b}..{branch}");
                Some(go(&run, &["git", "rev-list", "--count", &range], &w.cwd).await)
            }
            None => None,
        };
        // With no commits ahead of the base, git refuses an empty bundle. The host repo must hold the commit already.
        if count
            .as_ref()
            .is_some_and(|c| c.code == 0 && c.out.trim() == "0")
        {
            n.note(StepName::Bundle, true, "no commits to send");
        } else {
            let tmp = format!("/tmp/ac-{}-{}.bundle", w.id, rand_hex());
            let res: Result<String> = async {
                let range = base
                    .as_ref()
                    .map(|b| format!("{b}..{branch}"))
                    .unwrap_or_else(|| branch.clone());
                let cmd = ["git", "bundle", "create", "-", range.as_str()]
                    .map(String::from)
                    .to_vec();
                let b = run(
                    cmd,
                    w.cwd.clone(),
                    RunOpts {
                        binary: true,
                        timeout_ms: None,
                    },
                )
                .await;
                if b.code != 0 {
                    return Err(anyhow!(err_text(&b.err, "git bundle failed")));
                }
                // exec takes text only. The bundle goes over as one line of base64. openssl exists on Linux and macOS.
                let wr = link
                    .exec(
                        &[
                            "sh",
                            "-c",
                            "umask 077; openssl base64 -d -A > \"$1\"",
                            "_",
                            &tmp,
                        ],
                        Some(&base64(&b.bytes)),
                        Some(SLOW_MS),
                    )
                    .await?;
                if wr.code != 0 {
                    return Err(anyhow!(err_text(&wr.err, "could not write the bundle")));
                }
                // No target ref: only the objects (and FETCH_HEAD) arrive. The worktree starts from start_at.
                let f = link
                    .exec(
                        &["git", "-C", &repo, "fetch", "--", &tmp, &branch],
                        None,
                        Some(SLOW_MS),
                    )
                    .await?;
                if f.code != 0 {
                    return Err(anyhow!(err_text(&f.err, "git fetch failed")));
                }
                let since = base
                    .as_ref()
                    .map(|b| format!(", since {b}"))
                    .unwrap_or_default();
                Ok(format!("{branch} ({} bytes{since})", b.bytes.len()))
            }
            .await;
            let _ = link.exec(&["rm", "-f", &tmp], None, None).await;
            match res {
                Ok(t) => {
                    n.note(StepName::Bundle, true, t);
                }
                Err(e) => {
                    n.note(StepName::Bundle, false, e.to_string());
                    return done(&n);
                }
            }
        }
    }

    // --- folder
    if let Some(folder) = o.folder.as_ref().filter(|f| !f.is_empty()) {
        let res: Result<String> = async {
            let (src, dest) = folder_dest(folder, &w.cwd, &w.id)?;
            let home = link.home().await?;
            let full = posix_join(&[&home, &dest]);
            let mk = link.exec(&["mkdir", "-p", &full], None, None).await?;
            if mk.code != 0 {
                return Err(anyhow!(err_text(&mk.err, "mkdir failed")));
            }
            // The -e string has fixed parts and the quoted socket path only.
            // -s (protect-args) keeps rsync >= 3.2.4 from reading the dest twice, so the dest goes unquoted.
            let cmd = vec![
                "rsync".to_string(),
                "-az".into(),
                "-s".into(),
                "-e".into(),
                format!("ssh -S {} -o BatchMode=yes", shq(&link.sock())),
                "--".into(),
                format!("{src}/"),
                format!("{}:{full}/", host.ssh),
            ];
            let r = run(
                cmd,
                w.cwd.clone(),
                RunOpts {
                    binary: false,
                    timeout_ms: Some(SLOW_MS),
                },
            )
            .await;
            if r.code != 0 {
                return Err(anyhow!(err_text(&r.err, "rsync failed")));
            }
            Ok(format!("{src} -> {full}"))
        }
        .await;
        match res {
            Ok(t) => {
                n.note(StepName::Folder, true, t);
            }
            Err(e) => {
                n.note(StepName::Folder, false, e.to_string());
                return done(&n);
            }
        }
    }

    // --- patch, then start: the changes go into the new worktree before the agent starts
    let mut hook: Option<BeforeStartFn> = None;
    let patch_failed = Arc::new(AtomicBool::new(false));
    if o.patch {
        let d = go(&run, &["git", "diff", "--binary", "HEAD"], &w.cwd).await;
        if d.code != 0 {
            n.note(
                StepName::Patch,
                false,
                format!("patch failed: {}", err_text(&d.err, "git diff failed")),
            );
            return done(&n);
        }
        // Ruling: the patch goes over as text. A diff that is not UTF-8 is refused, not changed.
        if !d.bytes.is_empty() && std::str::from_utf8(&d.bytes).is_err() {
            n.note(
                StepName::Patch,
                false,
                "patch failed: the changes are not UTF-8 text",
            );
            return done(&n);
        }
        if d.out.trim().is_empty() {
            n.note(StepName::Patch, true, "no changes");
        } else {
            let (link, n, pf, text) =
                (link.clone(), n.clone(), patch_failed.clone(), d.out.clone());
            hook = Some(Arc::new(move |wt: String| {
                let (link, n, pf, text) = (link.clone(), n.clone(), pf.clone(), text.clone());
                Box::pin(async move {
                    let a = link
                        .exec(&["git", "-C", &wt, "apply"], Some(&text), Some(SLOW_MS))
                        .await?;
                    if a.code != 0 {
                        pf.store(true, Ordering::SeqCst);
                        n.note(
                            StepName::Patch,
                            false,
                            format!(
                                "patch failed: {} (worktree at {wt})",
                                err_text(&a.err, "git apply failed")
                            ),
                        );
                        return Err(anyhow!("patch failed"));
                    }
                    n.note(
                        StepName::Patch,
                        true,
                        format!("{} lines applied", text.split('\n').count()),
                    );
                    Ok(())
                })
            }));
        }
    }
    let refs = match link
        .exec(
            &[
                "git",
                "-C",
                &repo,
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/",
            ],
            None,
            None,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => {
            n.note(StepName::Start, false, e.to_string());
            return done(&n);
        }
    };
    if refs.code != 0 {
        n.note(
            StepName::Start,
            false,
            err_text(&refs.err, "could not list the branches on the host"),
        );
        return done(&n);
    }
    let taken: HashSet<String> = refs
        .out
        .split('\n')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect();
    let name = free_branch(&branch, &host.id, &taken);
    let mut input = SpawnInput::new(format!("{}-{}", w.name, host.id), repo.clone());
    input.host = Some(host.id.clone());
    input.worktree = Some(WorktreeInput {
        branch: name,
        base: start_at,
        existing: false,
    });
    input.prompt = o.brief.clone().filter(|b| !b.is_empty());
    input.before_start = hook;
    let nw = match reg.spawn(input).await {
        Ok(nw) => {
            n.note(StepName::Start, true, format!("{} in {}", nw.name, nw.cwd));
            nw
        }
        Err(e) => {
            if !patch_failed.load(Ordering::SeqCst) {
                n.note(StepName::Start, false, e.to_string());
            }
            return done(&n);
        }
    };

    // --- stop: only when every earlier step is ok
    if o.stop_source && n.all().iter().all(|s| s.ok) {
        match reg.stop(&w.id).await {
            Ok(()) => {
                n.note(StepName::Stop, true, format!("{} stopped", w.name));
            }
            Err(e) => {
                n.note(StepName::Stop, false, e.to_string());
            }
        }
    }
    SendResult {
        steps: n.all(),
        worker: Some(nw),
    }
}

/// Four random bytes as 8 hex letters.
fn rand_hex() -> String {
    format!("{:08x}", rand::random::<u32>())
}

/// What a send would move. Nothing changes.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendPreview {
    pub ahead: usize,
    pub dirty_files: usize,
    pub dirty_lines: usize,
    pub repo_found: bool,
    pub checks: Vec<Check>,
    pub repo: String,
    pub host: String,
    pub roots: Vec<String>,
    pub agent: String,
}

/// Count what a send would move. Fails for an unknown host or worker.
pub async fn send_preview(
    reg: &Registry,
    hosts: &HostPool,
    id: &str,
    to: &str,
    deps: Deps,
) -> Result<SendPreview> {
    let run = deps.runner();
    let w = reg.get(id);
    let link = hosts.link(to)?;
    let w = w.ok_or_else(|| anyhow!("unknown worker"))?;
    let branch = branch_of(&w, &run).await;
    let base = base_of(&w, &run).await;
    let mut ahead = 0;
    if let (Some(base), Some(branch)) = (base, branch) {
        let range = format!("{base}..{branch}");
        let r = go(&run, &["git", "rev-list", "--count", &range], &w.cwd).await;
        if r.code == 0 {
            ahead = r.out.trim().parse().unwrap_or(0);
        }
    }
    let (mut dirty_files, mut dirty_lines) = (0, 0);
    let nm = go(&run, &["git", "diff", "--numstat", "HEAD"], &w.cwd).await;
    if nm.code == 0 {
        for line in nm.out.split('\n').filter(|l| !l.is_empty()) {
            let mut p = line.split('\t');
            let num = |s: Option<&str>| s.and_then(|x| x.parse::<usize>().ok()).unwrap_or(0);
            let (a, d) = (num(p.next()), num(p.next()));
            dirty_files += 1;
            dirty_lines += a + d;
        }
    }
    let repo_found = find_repo(&link, &w.repo).await.is_some();
    let checks = check_host(&link, link.tunnel_port()).await;
    let host = link.host();
    Ok(SendPreview {
        ahead,
        dirty_files,
        dirty_lines,
        repo_found,
        checks,
        repo: w.repo.clone(),
        host: host.name,
        roots: host.roots,
        agent: w.agent.clone().unwrap_or_else(|| "claude".into()),
    })
}
