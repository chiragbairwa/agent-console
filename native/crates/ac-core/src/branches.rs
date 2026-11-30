//! Port of `src/branches.ts`: the branches of a Git repository, for the "From Branch" combobox.
//! The current branch comes first.

use anyhow::{Result, bail};
use serde::Serialize;
use tokio::process::Command;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Branches {
    pub current: Option<String>,
    pub local: Vec<String>,
    pub remote: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

async fn run(repo: &str, args: &[&str]) -> Result<Vec<String>> {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|_| anyhow::anyhow!("not a git repository"))?;
    if !out.status.success() {
        bail!("not a git repository");
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\n')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect())
}

async fn collect(repo: &str) -> Result<Branches> {
    let cur = run(repo, &["branch", "--show-current"])
        .await
        .unwrap_or_default()
        .into_iter()
        .next();
    let local = run(
        repo,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/heads",
        ],
    )
    .await?;
    let remote = run(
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
    .filter(|r| !r.ends_with("/HEAD") && r.contains('/'))
    .collect();
    let local = match &cur {
        Some(c) => std::iter::once(c.clone())
            .chain(local.into_iter().filter(|b| b != c))
            .collect(),
        None => local,
    };
    Ok(Branches {
        current: cur,
        local,
        remote,
        error: None,
    })
}

/// List the branches of a repository. An error gives an empty list and the error text.
pub async fn list_branches(repo: &str) -> Branches {
    match collect(repo).await {
        Ok(b) => b,
        Err(e) => Branches {
            error: Some(e.to_string()),
            ..Default::default()
        },
    }
}
