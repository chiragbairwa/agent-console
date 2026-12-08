//! Where the server is, and its token. Same rules as `src/paths.ts` and `src/serve.ts`.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// For example `http://127.0.0.1:7878`.
    pub base: String,
    pub token: String,
}

/// `$AC_CONFIG_DIR`, else `~/.config/ayojak` (all systems, as `src/paths.ts`). When only the
/// old folder `~/.config/agent-console` exists (not moved yet by `serve`), use the old folder.
pub fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("AC_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let cfg = home().join(".config");
    let (new, old) = (cfg.join("ayojak"), cfg.join("agent-console"));
    if !new.exists() && old.exists() {
        old
    } else {
        new
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Endpoint {
    /// Port: `$AC_PORT`, else `port` in `config.json`, else 7878. Token: `<config dir>/token`.
    pub fn from_env_and_config() -> Endpoint {
        let dir = config_dir();
        let port = std::env::var("AC_PORT")
            .ok()
            .and_then(|p| p.trim().parse::<u16>().ok())
            .or_else(|| {
                let text = std::fs::read_to_string(dir.join("config.json")).ok()?;
                let v: serde_json::Value = serde_json::from_str(&text).ok()?;
                v.get("port")?.as_u64().and_then(|p| u16::try_from(p).ok())
            })
            .unwrap_or(7878);
        let token = std::fs::read_to_string(dir.join("token"))
            .map(|t| t.trim().to_string())
            .unwrap_or_default();
        Endpoint {
            base: format!("http://127.0.0.1:{port}"),
            token,
        }
    }

    /// The WebSocket URL of a path, for example `/ws/state`.
    pub fn ws_url(&self, path: &str) -> String {
        format!("{}{}", self.base.replacen("http", "ws", 1), path)
    }
}
