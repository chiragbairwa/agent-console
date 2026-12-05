//! Port of `src/dirs.ts`: the folder chooser.

use std::cmp::Ordering;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::paths::{DesktopEnv, desktop_dir, errno_code, home_dir};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub git: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Place {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    // The JSON field order of `0.7.0`: `places` comes before `dirs` (review #18).
    pub places: Vec<Place>,
    pub dirs: Vec<DirEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The options of `list_dirs`.
#[derive(Clone, Debug, Default)]
pub struct ListDirsOpts {
    pub hidden: bool,
    pub roots: Vec<String>,
}

const MAX: usize = 500;

/// Windows drive letters that exist, for the "computer" level above `C:\`.
fn drives() -> Vec<String> {
    "CDEFGHIJKLMNOPQRSTUVWXYZAB"
        .chars()
        .map(|d| format!("{d}:\\"))
        .filter(|d| Path::new(d).exists())
        .collect()
}

/// Make a path absolute and remove `.`, `..` and a trailing separator, like `path.resolve`.
fn resolve(p: &str) -> String {
    let mut out = PathBuf::new();
    for c in Path::new(p).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().into_owned()
}

/// Sort key like `localeCompare` with base sensitivity: case does not count.
fn cmp_names(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// The sub-folders of one folder, for the folder chooser. Hidden folders are left out unless asked.
pub fn list_dirs(path: Option<&str>, o: &ListDirsOpts) -> DirListing {
    let desk = desktop_dir(&DesktopEnv::default());
    let mut places = vec![
        Place {
            name: "Desktop".into(),
            path: desk.clone(),
        },
        Place {
            name: "Home".into(),
            path: home_dir(),
        },
    ];
    for r in o.roots.iter().filter(|r| **r != desk) {
        let name = r.rsplit(['\\', '/']).find(|s| !s.is_empty()).unwrap_or(r);
        places.push(Place {
            name: name.to_string(),
            path: r.clone(),
        });
    }
    if cfg!(windows) && path == Some("") {
        let dirs = drives()
            .into_iter()
            .map(|d| DirEntry {
                name: d.clone(),
                path: d,
                git: false,
            })
            .collect();
        return DirListing {
            path: String::new(),
            parent: None,
            places,
            dirs,
            error: None,
        };
    }
    let p = match path {
        Some(x) if Path::new(x).is_absolute() => resolve(x),
        _ => desk,
    };
    let parent = match Path::new(&p).parent() {
        Some(up) => Some(up.to_string_lossy().into_owned()),
        None if cfg!(windows) => Some(String::new()),
        None => None,
    };
    let read = match fs::read_dir(&p) {
        Ok(r) => r,
        Err(e) => {
            let code = errno_code(&e)
                .unwrap_or("cannot read this folder")
                .to_string();
            return DirListing {
                path: p,
                parent,
                places,
                dirs: vec![],
                error: Some(code),
            };
        }
    };
    let mut names: Vec<String> = read
        .filter_map(|e| e.ok())
        // A symbolic link counts when its target exists, so `is_dir` follows the link.
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| o.hidden || !n.starts_with('.'))
        .collect();
    names.sort_by(|a, b| cmp_names(a, b));
    let dirs = names
        .into_iter()
        .take(MAX)
        .map(|name| {
            let full = Path::new(&p).join(&name);
            DirEntry {
                git: full.join(".git").exists(),
                path: full.to_string_lossy().into_owned(),
                name,
            }
        })
        .collect();
    DirListing {
        path: p,
        parent,
        places,
        dirs,
        error: None,
    }
}
