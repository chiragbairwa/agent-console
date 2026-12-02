use std::collections::HashMap;

use ac_ui::restore::*;
use ac_ui::theme::ThemeMode;

#[derive(Default)]
struct Mem(HashMap<String, String>);
impl Store for Mem {
    fn get_item(&self, k: &str) -> Result<Option<String>, String> {
        Ok(self.0.get(k).cloned())
    }
    fn set_item(&mut self, k: &str, v: &str) -> Result<(), String> {
        self.0.insert(k.into(), v.into());
        Ok(())
    }
}
struct Blocked;
impl Store for Blocked {
    fn get_item(&self, _: &str) -> Result<Option<String>, String> {
        Err("blocked".into())
    }
    fn set_item(&mut self, _: &str, _: &str) -> Result<(), String> {
        Err("blocked".into())
    }
}

fn canvas(x: f64, y: f64, z: f64, sel: &[&str], focus: Option<&str>) -> SavedCanvas {
    SavedCanvas {
        view: View { x, y, z },
        sel: sel.iter().map(|s| s.to_string()).collect(),
        focus: focus.map(String::from),
    }
}

#[test]
fn saves_and_loads_view_selection_and_focus() {
    let mut s = Mem::default();
    let c = canvas(10., -20., 0.8, &["a", "b"], Some("a"));
    save_canvas(&mut s, &c);
    assert_eq!(load_canvas(&s), Some(c));
}

#[test]
fn null_for_nothing_broken_json_or_bad_view() {
    let mut s = Mem::default();
    assert_eq!(load_canvas(&s), None);
    s.set_item(KEY, "{nope").unwrap();
    assert_eq!(load_canvas(&s), None);
    s.set_item(KEY, r#"{"view":{"x":1,"y":2,"z":0}}"#).unwrap();
    assert_eq!(load_canvas(&s), None);
    s.set_item(KEY, r#"{"view":{"x":"a","y":2,"z":1}}"#)
        .unwrap();
    assert_eq!(load_canvas(&s), None);
}

#[test]
fn drops_odd_selection_and_focus_but_keeps_the_view() {
    let mut s = Mem::default();
    s.set_item(
        KEY,
        r#"{"view":{"x":1,"y":2,"z":1},"sel":[1,"ok"],"focus":5}"#,
    )
    .unwrap();
    assert_eq!(load_canvas(&s), Some(canvas(1., 2., 1., &["ok"], None)));
}

#[test]
fn blocked_store_does_not_fail() {
    assert_eq!(load_canvas(&Blocked), None);
    save_canvas(&mut Blocked, &canvas(0., 0., 1., &[], None));
}

#[test]
fn json_shape_is_the_web_shape() {
    let mut s = Mem::default();
    save_canvas(&mut s, &canvas(1., 2., 1., &["a"], None));
    let v: serde_json::Value = serde_json::from_str(&s.0[KEY]).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"view":{"x":1.0,"y":2.0,"z":1.0},"sel":["a"],"focus":null})
    );
}

#[test]
fn file_store_round_trip_and_theme() {
    let dir = std::env::temp_dir().join(format!("ac-restore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = FileStore::new(dir.join("sub").join(FILE));
    assert_eq!(load_canvas(&s), None);
    assert_eq!(load_theme(&s), ThemeMode::Auto);
    let c = canvas(3., 4., 0.5, &["x"], Some("x"));
    save_canvas(&mut s, &c);
    save_theme(&mut s, ThemeMode::Dark);
    let s2 = FileStore::new(dir.join("sub").join(FILE));
    assert_eq!(load_canvas(&s2), Some(c));
    assert_eq!(load_theme(&s2), ThemeMode::Dark);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn broken_file_reads_as_empty() {
    let dir = std::env::temp_dir().join(format!("ac-restore-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(FILE), "not json").unwrap();
    assert_eq!(load_canvas(&FileStore::new(dir.join(FILE))), None);
    let _ = std::fs::remove_dir_all(&dir);
}
