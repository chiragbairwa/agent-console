//! Port of `src/repos.ts`.

use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub name: String,
    pub path: String,
}

/// Git repositories one level under each root.
pub fn list_repos(roots: &[String]) -> Vec<Repo> {
    let mut out = vec![];
    for root in roots {
        let Ok(rd) = fs::read_dir(root) else { continue };
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let p = Path::new(root).join(&name);
            if p.is_dir() && p.join(".git").exists() {
                out.push(Repo {
                    name,
                    path: p.to_string_lossy().into_owned(),
                });
            }
        }
    }
    out
}
