//! The last canvas: pan and zoom, the selection and the open focus terminal.
//! The same rules as `web/restore.ts`. The web page uses localStorage. The app uses a JSON
//! file in the config directory. The file holds a map of keys to strings, like localStorage.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The key of the saved canvas.
pub const KEY: &str = "ac.canvas";
/// The key of the theme choice.
pub const THEME_KEY: &str = "ac.theme";
/// The file name in the config directory.
pub const FILE: &str = "ui-state.json";

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedCanvas {
    pub view: View,
    pub sel: Vec<String>,
    pub focus: Option<String>,
}

/// A store of strings. An error means that the store is blocked.
pub trait Store {
    fn get_item(&self, k: &str) -> Result<Option<String>, String>;
    fn set_item(&mut self, k: &str, v: &str) -> Result<(), String>;
}

/// A store in a JSON file: `{ "ac.canvas": "<json text>", "ac.theme": "dark" }`.
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: impl Into<PathBuf>) -> FileStore {
        FileStore { path: path.into() }
    }

    /// The store in the config directory of the app.
    pub fn in_config_dir() -> FileStore {
        FileStore::new(ac_client::config::config_dir().join(FILE))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> BTreeMap<String, String> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return BTreeMap::new();
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => m
                .into_iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
                .collect(),
            _ => BTreeMap::new(),
        }
    }
}

impl Store for FileStore {
    fn get_item(&self, k: &str) -> Result<Option<String>, String> {
        Ok(self.read().remove(k))
    }

    fn set_item(&mut self, k: &str, v: &str) -> Result<(), String> {
        let mut m = self.read();
        m.insert(k.into(), v.into());
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
        std::fs::write(&self.path, text).map_err(|e| e.to_string())
    }
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|n| n.is_finite())
}

/// The saved canvas. `None` for nothing saved, broken JSON or a bad view.
pub fn load_canvas(s: &dyn Store) -> Option<SavedCanvas> {
    let text = s.get_item(KEY).ok()??;
    let raw: Value = serde_json::from_str(&text).ok()?;
    let v = raw.get("view")?;
    let (x, y, z) = (num(v.get("x"))?, num(v.get("y"))?, num(v.get("z"))?);
    if z <= 0. {
        return None;
    }
    let sel = raw
        .get("sel")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let focus = raw.get("focus").and_then(Value::as_str).map(String::from);
    Some(SavedCanvas {
        view: View { x, y, z },
        sel,
        focus,
    })
}

/// A blocked store does not fail: the canvas works without it.
pub fn save_canvas(s: &mut dyn Store, c: &SavedCanvas) {
    let v = json!({
        "view": { "x": c.view.x, "y": c.view.y, "z": c.view.z },
        "sel": c.sel,
        "focus": c.focus,
    });
    let _ = s.set_item(KEY, &v.to_string());
}

/// The saved theme choice, as a value for `ThemeMode::parse`.
pub fn load_theme(s: &dyn Store) -> crate::theme::ThemeMode {
    crate::theme::ThemeMode::parse(s.get_item(THEME_KEY).ok().flatten().as_deref())
}

pub fn save_theme(s: &mut dyn Store, m: crate::theme::ThemeMode) {
    let _ = s.set_item(THEME_KEY, m.as_str());
}
