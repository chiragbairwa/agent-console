//! Port of `src/hosts.ts`.

use std::collections::HashSet;

use anyhow::{Result, bail};
use regex::Regex;
use serde_json::{Map, Value};

use crate::types::Host;

const RESERVED: [&str; 2] = ["local", "import"];

fn id_re() -> Regex {
    Regex::new(r"^[a-z0-9][a-z0-9-]{0,39}$").unwrap()
}

/// True for the local machine: no host, or the host "local".
pub fn is_local(host: Option<&str>) -> bool {
    matches!(host, None | Some("") | Some("local"))
}

fn fail<T>(field: &str, why: &str) -> Result<T> {
    bail!("host {field}: {why}")
}

fn opt_str(o: &Map<String, Value>, k: &str, no_dash: bool) -> Result<Option<String>> {
    match o.get(k) {
        None => Ok(None),
        Some(Value::String(s)) => {
            if no_dash && s.starts_with('-') {
                return fail(k, "must not start with -");
            }
            Ok(Some(s.clone()))
        }
        Some(_) => fail(k, "must be a string"),
    }
}

fn opt_bool(o: &Map<String, Value>, k: &str) -> Result<Option<bool>> {
    match o.get(k) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => fail(k, "must be true or false"),
    }
}

fn opt_port(o: &Map<String, Value>, k: &str) -> Result<Option<u16>> {
    match o.get(k) {
        None => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && (1.0..=65535.0).contains(&f) => Ok(Some(f as u16)),
            _ => fail(k, "must be a port number"),
        },
        Some(_) => fail(k, "must be a port number"),
    }
}

fn str_array(v: &Value) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|x| x.as_str().map(String::from))
        .collect()
}

/// Check one host profile. Return an error that names the bad field.
pub fn validate_host(h: &Value) -> Result<Host> {
    let Some(o) = h.as_object() else {
        return fail("host", "must be an object");
    };
    for k in ["password", "privateKey"] {
        if o.contains_key(k) {
            return fail(k, "is not allowed; use an identityFile path");
        }
    }
    // 'import' is taken by the route /api/hosts/import.
    let id = match o.get("id") {
        Some(Value::String(s)) if id_re().is_match(s) && !RESERVED.contains(&s.as_str()) => {
            s.clone()
        }
        _ => return fail("id", "must be a slug and not \"local\" or \"import\""),
    };
    let name = match o.get("name") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => return fail("name", "must be a non-empty string"),
    };
    let ssh = match o.get("ssh") {
        Some(Value::String(s)) if !s.trim().is_empty() && !s.starts_with('-') => s.clone(),
        _ => return fail("ssh", "must be non-empty and must not start with -"),
    };
    let roots = match o.get("roots") {
        None => vec![],
        Some(v) => match str_array(v) {
            Some(r) => r,
            None => return fail("roots", "must be an array of strings"),
        },
    };
    // A root goes to find on the host. A value such as "-delete" would be read as an option.
    if roots
        .iter()
        .any(|r| !r.starts_with('/') && !r.starts_with('~'))
    {
        return fail("roots", "each folder must start with / or ~");
    }
    let labels = match o.get("labels") {
        None => None,
        Some(v) => match str_array(v) {
            Some(l) => Some(l),
            None => return fail("labels", "must be an array of strings"),
        },
    };
    let group = opt_str(o, "group", false)?;
    let color = opt_str(o, "color", false)?;
    if let Some(c) = &color {
        let hex = Regex::new(r"^#[0-9a-fA-F]{3,8}$").unwrap();
        let named = Regex::new(r"^[a-zA-Z]{3,20}$").unwrap();
        if !hex.is_match(c) && !named.is_match(c) {
            return fail("color", "must be a hex colour or a colour name");
        }
    }
    Ok(Host {
        id,
        name,
        group,
        labels,
        color,
        ssh,
        port: opt_port(o, "port")?,
        identity_file: opt_str(o, "identityFile", true)?,
        jump: opt_str(o, "jump", true)?,
        roots,
        tunnel_port: opt_port(o, "tunnelPort")?,
        auto_connect: opt_bool(o, "autoConnect")?,
        reconnect: opt_bool(o, "reconnect")?,
        warn_sleep: opt_bool(o, "warnSleep")?,
        notes: opt_str(o, "notes", false)?,
    })
}

/// Replace each character that is not a-z or 0-9 with a dash. A JS string counts UTF-16 units.
fn slug(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c.to_string()
            } else {
                "-".repeat(c.len_utf16())
            }
        })
        .collect()
}

/// Read Host blocks from `~/.ssh/config` text. Skip pattern hosts (`*`, `?`, `!`).
/// HostName and User are not copied: ssh resolves the alias by itself.
pub fn parse_ssh_config(text: &str) -> Vec<Host> {
    let line_re = Regex::new(r"^(\S+?)(?:\s*=\s*|\s+)(.+)$").unwrap();
    let ids = id_re();
    let mut out: Vec<Host> = vec![];
    let mut cur: Vec<usize> = vec![];
    let mut seen: HashSet<String> = HashSet::new();
    for raw in text.split('\n') {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(m) = line_re.captures(line) else {
            continue;
        };
        let key = m[1].to_lowercase();
        let val = m[2].trim();
        let val = val
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(val);
        match key.as_str() {
            "host" => {
                cur.clear();
                for a in val.split_whitespace() {
                    if a.contains(['*', '?', '!']) {
                        continue;
                    }
                    let id = slug(a);
                    // Skip an alias that validate_host would refuse, and a repeated id (the first wins).
                    if !ids.is_match(&id) || RESERVED.contains(&id.as_str()) || seen.contains(&id) {
                        continue;
                    }
                    seen.insert(id.clone());
                    out.push(Host {
                        id,
                        name: a.to_string(),
                        group: None,
                        labels: None,
                        color: None,
                        ssh: a.to_string(),
                        port: None,
                        identity_file: None,
                        jump: None,
                        roots: vec![],
                        tunnel_port: None,
                        auto_connect: None,
                        reconnect: None,
                        warn_sleep: None,
                        notes: None,
                    });
                    cur.push(out.len() - 1);
                }
            }
            "match" => cur.clear(),
            "port" => {
                if let Ok(n) = val.parse::<f64>()
                    && n.fract() == 0.0
                    && (1.0..=65535.0).contains(&n)
                {
                    for &i in &cur {
                        out[i].port.get_or_insert(n as u16);
                    }
                }
            }
            "identityfile" => {
                for &i in &cur {
                    out[i].identity_file.get_or_insert_with(|| val.to_string());
                }
            }
            "proxyjump" => {
                for &i in &cur {
                    out[i].jump.get_or_insert_with(|| val.to_string());
                }
            }
            _ => {}
        }
    }
    out
}
