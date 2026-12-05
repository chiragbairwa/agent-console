//! The native Agent Console app (GPUI). The binary is in `main.rs`.

pub mod add_worker;
pub mod camera;
pub mod canvas;
pub mod dialogs;
pub mod files_view;
pub mod flow;
pub mod frame;
pub mod hosts_ui;
pub mod input;
pub mod keys;
pub mod kpis;
pub mod lanes;
pub mod links;
pub mod menus;
pub mod needs;
pub mod restore;
pub mod sendbox;
pub mod shell;
pub mod term_view;
pub mod theme;
pub mod tiles;
pub mod toolbar;
#[cfg(not(target_family = "wasm"))]
pub mod tray;

/// Count renders when `AC_DEBUG_RENDER` is set: prints the counts each second.
pub fn debug_render(what: &'static str) {
    use std::sync::Mutex;
    use std::time::Instant;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("AC_DEBUG_RENDER").is_some()) {
        return;
    }
    type Counts = Vec<(&'static str, u32)>;
    static STATE: Mutex<Option<(Instant, Counts)>> = Mutex::new(None);
    let mut g = STATE.lock().unwrap();
    let (t, counts) = g.get_or_insert_with(|| (Instant::now(), Vec::new()));
    match counts.iter_mut().find(|(k, _)| *k == what) {
        Some((_, n)) => *n += 1,
        None => counts.push((what, 1)),
    }
    if t.elapsed().as_secs_f32() >= 1. {
        eprintln!("renders/s: {counts:?}");
        *t = Instant::now();
        counts.clear();
    }
}
