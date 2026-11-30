//! Port of `src/remotefs.ts`: file and folder work on a host, through the `HostLink` runner.
//! Every argument goes through shell quoting (`HostLink::exec`).

use std::cmp::Ordering;

use anyhow::{Result, bail};

use crate::branches::Branches;
use crate::dirs::{DirEntry, DirListing, Place};
use crate::repos::Repo;
use crate::ssh::HostLink;

const MAX_DIRS: usize = 500;

/// POSIX `path.normalize`.
pub fn posix_normalize(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let abs = p.starts_with('/');
    let trailing = p.ends_with('/');
    let mut parts: Vec<&str> = vec![];
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if !abs {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let mut out = parts.join("/");
    if abs {
        out.insert(0, '/');
    } else if out.is_empty() && !trailing {
        out = ".".into();
    }
    if trailing && !out.is_empty() && !out.ends_with('/') {
        out.push('/');
    }
    out
}

/// POSIX `path.join`.
pub fn posix_join(parts: &[&str]) -> String {
    let j = parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    if j.is_empty() {
        ".".into()
    } else {
        posix_normalize(&j)
    }
}

/// POSIX `path.dirname`.
pub fn posix_dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.starts_with('/') {
            "/".into()
        } else {
            ".".into()
        };
    }
    match t.rfind('/') {
        None => ".".into(),
        Some(i) => {
            let d = t[..i].trim_end_matches('/');
            if d.is_empty() {
                "/".into()
            } else {
                d.to_string()
            }
        }
    }
}

/// POSIX `path.basename`.
pub fn posix_basename(p: &str) -> String {
    let t = p.trim_end_matches('/');
    t.rsplit('/').next().unwrap_or("").to_string()
}

/// Write a file on the host. The folder gets mode 0700 and the file mode 0600 (umask 077).
pub async fn write_remote_file(link: &HostLink, path: &str, body: &str) -> Result<()> {
    let r = link
        .exec(
            &[
                "sh",
                "-c",
                "umask 077; mkdir -p \"$(dirname \"$1\")\" && cat > \"$1\" && chmod 600 \"$1\"",
                "_",
                path,
            ],
            Some(body),
            None,
        )
        .await?;
    if r.code != 0 {
        let e = r.err.trim();
        let why = if e.is_empty() {
            format!("code {}", r.code)
        } else {
            e.to_string()
        };
        bail!("write {path} on {} failed: {why}", link.host().name);
    }
    Ok(())
}

/// Expand a leading "~/" with the home folder of the host.
pub async fn expand(link: &HostLink, p: &str) -> Result<String> {
    if p == "~" {
        return link.home().await;
    }
    match p.strip_prefix("~/") {
        Some(rest) => Ok(posix_join(&[&link.home().await?, rest])),
        None => Ok(p.to_string()),
    }
}

/// Like `localeCompare`: letters first by case-free order. On a tie the lower case comes first.
// Ruling: the ICU collation of JavaScript is not in the Rust standard library. This is the nearest check.
fn locale_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

/// Git repositories one level under each root, on the host. Same shape as `list_repos`.
pub async fn list_remote_repos(link: &HostLink, roots: &[String]) -> Result<Vec<Repo>> {
    let mut out = vec![];
    for raw in roots {
        let root = expand(link, raw).await?;
        let Ok(r) = link
            .exec(
                &[
                    "find",
                    &root,
                    "-mindepth",
                    "2",
                    "-maxdepth",
                    "2",
                    "-name",
                    ".git",
                ],
                None,
                None,
            )
            .await
        else {
            continue;
        };
        if r.out.trim().is_empty() {
            continue; // a root that is missing or has no repos
        }
        let mut found: Vec<Repo> = r
            .out
            .split('\n')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(posix_dirname)
            .map(|p| Repo {
                name: posix_basename(&p),
                path: p,
            })
            .collect();
        found.sort_by(|a, b| locale_cmp(&a.name, &b.name));
        out.extend(found);
    }
    Ok(out)
}

/// The sub-folders of one folder on the host. Same shape as `list_dirs`.
pub async fn list_remote_dirs(
    link: &HostLink,
    path: Option<&str>,
    hidden: bool,
    roots: Option<&[String]>,
) -> Result<DirListing> {
    let home = link.home().await?;
    let mut places = vec![Place {
        name: "Home".into(),
        path: home.clone(),
    }];
    let own = link.host().roots;
    for r in roots.unwrap_or(&own) {
        let p = expand(link, r).await?;
        let b = posix_basename(&p);
        places.push(Place {
            name: if b.is_empty() { p.clone() } else { b },
            path: p,
        });
    }
    let p = match path {
        Some(x) if x.starts_with('/') => {
            let n = posix_normalize(x);
            // Remove one trailing "/" when something comes before it.
            if n.chars().count() > 1 && n.ends_with('/') {
                n[..n.len() - 1].to_string()
            } else {
                n
            }
        }
        _ => home,
    };
    let up = posix_dirname(&p);
    let parent = if up != p { Some(up) } else { None };
    let r = link.exec(&["ls", "-1pa", "--", &p], None, None).await?;
    if r.code != 0 {
        let e = r.err.trim();
        return Ok(DirListing {
            path: p,
            parent,
            places,
            dirs: vec![],
            error: Some(if e.is_empty() {
                "cannot read this folder".into()
            } else {
                e.to_string()
            }),
        });
    }
    let mut names: Vec<String> = r
        .out
        .split('\n')
        .filter(|n| n.ends_with('/') && *n != "./" && *n != "../")
        .map(|n| n[..n.len() - 1].to_string())
        .filter(|n| hidden || !n.starts_with('.'))
        .collect();
    // Ruling: base sensitivity of `localeCompare` is a case-free compare here.
    names.sort_by_key(|n| n.to_lowercase());
    let git = link
        .exec(
            &[
                "find",
                &p,
                "-mindepth",
                "2",
                "-maxdepth",
                "2",
                "-name",
                ".git",
            ],
            None,
            None,
        )
        .await
        .ok();
    let git_dirs: std::collections::HashSet<String> = git
        .map(|g| g.out)
        .unwrap_or_default()
        .split('\n')
        .filter(|s| !s.is_empty())
        .map(|s| posix_basename(&posix_dirname(s.trim())))
        .collect();
    let dirs = names
        .into_iter()
        .take(MAX_DIRS)
        .map(|name| DirEntry {
            path: posix_join(&[&p, &name]),
            git: git_dirs.contains(&name),
            name,
        })
        .collect();
    Ok(DirListing {
        path: p,
        parent,
        places,
        dirs,
        error: None,
    })
}

/// Branches of a Git repository on the host. Same shape as `list_branches`.
pub async fn list_remote_branches(link: &HostLink, repo: &str) -> Branches {
    async fn run(
        link: &HostLink,
        repo: &str,
        args: &[&str],
    ) -> std::result::Result<Vec<String>, String> {
        let mut cmd = vec!["git", "-C", repo];
        cmd.extend_from_slice(args);
        let r = link
            .exec(&cmd, None, None)
            .await
            .map_err(|e| e.to_string())?;
        if r.code != 0 {
            return Err("not a git repository".into());
        }
        Ok(r.out
            .split('\n')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect())
    }
    let all = async {
        let cur = run(link, repo, &["branch", "--show-current"])
            .await
            .unwrap_or_default()
            .into_iter()
            .next();
        let local = run(
            link,
            repo,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:short)",
                "refs/heads",
            ],
        )
        .await?;
        let remote: Vec<String> = run(
            link,
            repo,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:short)",
                "refs/remotes",
            ],
        )
        .await?
        .into_iter()
        .filter(|b| !b.ends_with("/HEAD") && b.contains('/'))
        .collect();
        let local = match &cur {
            Some(c) => std::iter::once(c.clone())
                .chain(local.into_iter().filter(|b| b != c))
                .collect(),
            None => local,
        };
        Ok::<_, String>(Branches {
            current: cur,
            local,
            remote,
            error: None,
        })
    };
    match all.await {
        Ok(b) => b,
        Err(e) => Branches {
            current: None,
            local: vec![],
            remote: vec![],
            error: Some(e),
        },
    }
}

/// Make a Git worktree on the host. Return its path. With `existing` the branch exists already and is
/// checked out (no -b, no base). A branch or base with a leading "-" is refused before ssh runs.
pub async fn add_remote_worktree(
    link: &HostLink,
    repo: &str,
    branch: &str,
    base: Option<&str>,
    slug: &(dyn Fn(&str) -> String + Sync),
    existing: bool,
) -> Result<String> {
    if branch.is_empty() || branch.starts_with('-') || base.is_some_and(|b| b.starts_with('-')) {
        bail!("bad branch name");
    }
    if !repo.starts_with('/') {
        bail!("repo path must be absolute");
    }
    let wt = posix_join(&[
        &posix_dirname(repo),
        "worktrees",
        &format!("{}-{}", posix_basename(repo), slug(branch)),
    ]);
    let mut cmd: Vec<&str> = vec!["git", "-C", repo, "worktree", "add"];
    if !existing {
        cmd.extend(["-b", branch]);
    }
    cmd.extend(["--", &wt]);
    if existing {
        cmd.push(branch);
    } else if let Some(b) = base.filter(|b| !b.is_empty()) {
        cmd.push(b);
    }
    let r = link.exec(&cmd, None, Some(60000)).await?;
    if r.code != 0 {
        let e = r.err.trim();
        let why = if e.is_empty() {
            format!("code {}", r.code)
        } else {
            e.to_string()
        };
        bail!("git worktree add on {} failed: {why}", link.host().name);
    }
    Ok(wt)
}
