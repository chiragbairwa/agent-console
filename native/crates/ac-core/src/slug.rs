//! Port of `src/slug.ts`.

use crate::types::Worker;

fn dashed(s: &str) -> String {
    let re = regex::Regex::new(r"[^a-z0-9]+").unwrap();
    re.replace_all(&s.to_lowercase(), "-")
        .trim_matches('-')
        .to_string()
}

/// Make a short id from a name. A name with no letters gives "worker".
pub fn slugify(name: &str) -> String {
    let s = dashed(name);
    if s.is_empty() {
        "worker".to_string()
    } else {
        s
    }
}

/// Make an id from a name that is not in `taken`. Add `-2`, `-3` and so on when needed.
pub fn unique_id(name: &str, taken: &[String]) -> String {
    let base = slugify(name);
    if !taken.contains(&base) {
        return base;
    }
    let mut n = 2;
    while taken.contains(&format!("{base}-{n}")) {
        n += 1;
    }
    format!("{base}-{n}")
}

fn compact(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

/// Resolve "@Web App", "web-app", "webapp" or a unique prefix to one worker.
pub fn resolve_name<'a>(q: &str, workers: &'a [Worker]) -> Option<&'a Worker> {
    let raw = q.strip_prefix('@').unwrap_or(q).trim();
    let c = compact(raw);
    if c.is_empty() {
        return None;
    }
    let lower = raw.to_lowercase();
    if let Some(w) = workers
        .iter()
        .find(|w| w.id == lower || compact(&w.name) == c || compact(&w.id) == c)
    {
        return Some(w);
    }
    let prefix: Vec<&Worker> = workers
        .iter()
        .filter(|w| compact(&w.name).starts_with(&c) || compact(&w.id).starts_with(&c))
        .collect();
    if prefix.len() == 1 {
        Some(prefix[0])
    } else {
        None
    }
}
