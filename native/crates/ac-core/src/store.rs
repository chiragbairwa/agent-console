//! Port of `src/store.ts`: the config, the state and the token on disk.
//!
//! The store takes its folder as a parameter (`Store::new`). `Store::from_env`
//! reads `AC_CONFIG_DIR`, as `configDir()` does in `src/paths.ts`.
//! File modes (0700 folder, 0600 token and config) apply on Unix only.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::Result;
use rand::RngCore;
use serde_json::{Map as JsonMap, Value};

use crate::types::{Config, Host, State};

const ACTIVITY_MAX: usize = 500;

/// The user's Desktop folder (see `paths::desktop_dir`).
pub fn desktop_dir() -> String {
    crate::paths::desktop_dir(&crate::paths::DesktopEnv::default())
}

use crate::hosts::validate_host;

/// The files of one config folder: `config.json`, `state.json` and `token`.
#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

fn empty_state() -> State {
    State::default()
}

/// A temp file name next to `path` that no other write uses: the pid and a
/// counter. Two saves at the same time must not share one temp file (review #6).
fn tmp_path(path: &Path) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    PathBuf::from(format!("{}.tmp-{}-{n}", path.display(), std::process::id()))
}

/// Write `text` to a new temp file next to `path` (with `mode` from the start).
fn write_tmp(path: &Path, text: &str, mode: Option<u32>) -> Result<PathBuf> {
    let tmp = tmp_path(path);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if let Some(m) = mode {
        opts.mode(m);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let res = (|| -> Result<()> {
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(tmp)
}

fn write_atomic(path: &Path, text: &str, mode: Option<u32>) -> Result<()> {
    let tmp = write_tmp(path, text, mode)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn is_token(t: &str) -> bool {
    t.len() == 64 && t.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn new_token() -> String {
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Store { dir: dir.into() }
    }

    /// The folder from `AC_CONFIG_DIR`, else `~/.config/ayojak` (see `paths::config_dir`).
    pub fn from_env() -> Self {
        // The same folder as the session files and the log (review #1).
        Store::new(crate::paths::config_dir())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn config_path(&self) -> PathBuf {
        self.dir.join("config.json")
    }
    pub fn state_path(&self) -> PathBuf {
        self.dir.join("state.json")
    }
    pub fn token_path(&self) -> PathBuf {
        self.dir.join("token")
    }

    fn ensure_dir(&self) {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        b.mode(0o700);
        let _ = b.create(&self.dir);
    }

    pub fn load_config(&self) -> Config {
        let def_root = desktop_dir();
        let file: JsonMap<String, Value> = fs::read_to_string(self.config_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| {
                if let Value::Object(m) = v {
                    Some(m)
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let roots: Vec<String> = match file.get("roots").and_then(Value::as_array) {
            Some(a) if !a.is_empty() => a
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            _ => vec![def_root],
        };
        // Keep string option values only.
        let mut agents = std::collections::BTreeMap::new();
        if let Some(Value::Object(m)) = file.get("agents") {
            for (id, o) in m {
                if let Value::Object(opts) = o {
                    let kept = opts
                        .iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect();
                    agents.insert(id.clone(), kept);
                }
            }
        }
        let mut hosts: Vec<Host> = Vec::new();
        if let Some(Value::Array(a)) = file.get("hosts") {
            for h in a {
                if let Ok(v) = validate_host(h)
                    && !hosts.iter().any(|x| x.id == v.id)
                {
                    hosts.push(v);
                }
            }
        }
        let advisor_cwd = file
            .get("advisorCwd")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| roots[0].clone());
        let get = |k: &str| file.get(k).filter(|v| !v.is_null());
        Config {
            // A port out of range is the default, not a wrapped number (review #20).
            port: get("port")
                .and_then(Value::as_f64)
                .and_then(port_number)
                .unwrap_or(7878),
            guard_patterns: get("guardPatterns")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            templates: get("templates")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            advisor_cwd,
            hook_timeout_sec: get("hookTimeoutSec")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .unwrap_or(590.0),
            advisor_digest_min: get("advisorDigestMin")
                .and_then(Value::as_f64)
                .unwrap_or(5.0),
            agents: if agents.is_empty() {
                None
            } else {
                Some(agents)
            },
            advisor_agent: file
                .get("advisorAgent")
                .and_then(Value::as_str)
                .map(String::from),
            default_worker_agent: file
                .get("defaultWorkerAgent")
                .and_then(Value::as_str)
                .map(String::from),
            hosts: if hosts.is_empty() { None } else { Some(hosts) },
            roots,
        }
    }

    /// Write the hosts into config.json. Keep the other keys.
    pub fn save_hosts(&self, hosts: &[Host]) -> Result<()> {
        self.ensure_dir();
        let mut file: JsonMap<String, Value> = fs::read_to_string(self.config_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| {
                if let Value::Object(m) = v {
                    Some(m)
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let mut out = Vec::new();
        for h in hosts {
            out.push(serde_json::to_value(validate_host(
                &serde_json::to_value(h)?,
            )?)?);
        }
        file.insert("hosts".into(), Value::Array(out));
        write_atomic(
            &self.config_path(),
            &serde_json::to_string_pretty(&Value::Object(file))?,
            Some(0o600),
        )
    }

    pub fn load_state(&self) -> State {
        let p = self.state_path();
        if !p.exists() {
            return empty_state();
        }
        let parsed = fs::read_to_string(&p)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|mut v| {
                // Old state files use claudeSessionId. Move it to sessionId.
                if let Some(ws) = v.get_mut("workers").and_then(Value::as_array_mut) {
                    for w in ws {
                        // Bun writes a non-finite position as null (JSON.stringify of
                        // Infinity). The web UI reads it as 0, so the load does too (review #5).
                        if let Some(o) = w.as_object_mut() {
                            for k in ["x", "y"] {
                                if !o.get(k).is_some_and(Value::is_number) {
                                    o.insert(k.into(), Value::from(0));
                                }
                            }
                        }
                        if let Some(o) = w.as_object_mut()
                            && let Some(old) = o.remove("claudeSessionId")
                        {
                            let has = o.get("sessionId").is_some_and(|s| {
                                s.as_str().is_none_or(|x| !x.is_empty()) && !s.is_null()
                            });
                            if !has && !old.is_null() {
                                o.insert("sessionId".into(), old);
                            }
                        }
                    }
                }
                serde_json::from_value::<State>(v).ok()
            });
        match parsed {
            Some(s) => s,
            None => {
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                let _ = fs::rename(&p, format!("{}.bad-{ms}", p.display()));
                empty_state()
            }
        }
    }

    pub fn save_state(&self, s: &State) {
        self.ensure_dir();
        let mut out = s.clone();
        if out.activity.len() > ACTIVITY_MAX {
            out.activity.drain(..s.activity.len() - ACTIVITY_MAX);
        }
        if let Ok(text) = serde_json::to_string_pretty(&out) {
            let _ = write_atomic(&self.state_path(), &text, None);
        }
    }

    fn read_token(&self) -> Option<String> {
        let t = fs::read_to_string(self.token_path()).ok()?;
        let t = t.trim();
        is_token(t).then(|| t.to_string())
    }

    /// The token. The first call writes a new token: the file is 0600 from the
    /// start, and a hard link puts it in place only when no token file is there.
    /// So processes that start together read the same token (review #3).
    pub fn try_get_token(&self) -> Result<String> {
        if let Some(t) = self.read_token() {
            return Ok(t);
        }
        self.ensure_dir();
        let t = new_token();
        let tmp = write_tmp(&self.token_path(), &t, Some(0o600))?;
        let linked = fs::hard_link(&tmp, self.token_path());
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => Ok(t),
            // Another process was first: use its token.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match self.read_token() {
                Some(t) => Ok(t),
                // The file there is not a token (damaged): replace it.
                None => self.rotate_token(),
            },
            Err(e) => Err(e.into()),
        }
    }

    /// The token, as `getToken()` in `src/store.ts`. A token that cannot be
    /// written stops the program, as the TS code throws.
    pub fn get_token(&self) -> String {
        self.try_get_token().unwrap_or_else(|e| {
            panic!(
                "cannot write the token file {}: {e}",
                self.token_path().display()
            )
        })
    }

    /// A new token in place of the old one (atomic, mode 0600).
    pub fn rotate_token(&self) -> Result<String> {
        self.ensure_dir();
        let t = new_token();
        write_atomic(&self.token_path(), &t, Some(0o600))?;
        Ok(t)
    }
}

/// A whole number from 0 to 65535 as a port.
fn port_number(n: f64) -> Option<u16> {
    (n.fract() == 0.0 && (0.0..=65535.0).contains(&n)).then_some(n as u16)
}

/// Read `AC_PORT` as JavaScript `Number` does (review #20): spaces around the number, a decimal or
/// `0x` form and a whole-number float are accepted. An empty, bad or out-of-range value gives `None`.
pub fn parse_port(raw: &str) -> Option<u16> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let n = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16).ok()? as f64,
        None => {
            if !t
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
            {
                return None;
            }
            t.parse::<f64>().ok()?
        }
    };
    port_number(n)
}

/// The port of all commands: `AC_PORT` when it is a valid port, else the config port.
pub fn port_from_env(cfg_port: u16) -> u16 {
    std::env::var("AC_PORT")
        .ok()
        .and_then(|p| parse_port(&p))
        .unwrap_or(cfg_port)
}
