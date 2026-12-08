use std::path::{Path, PathBuf};

use ac_ui::shell::{Frame, console_bin, load_frame, save_frame, tray_title};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ac-shell-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

#[test]
fn frame_default_when_missing() {
    assert_eq!(
        load_frame(&tmp("none.json")),
        Frame {
            x: 80.,
            y: 60.,
            width: 1400.,
            height: 900.
        }
    );
}

#[test]
fn frame_too_small_is_refused() {
    let p = tmp("small.json");
    std::fs::write(&p, r#"{"x":0,"y":0,"width":300,"height":200}"#).unwrap();
    assert_eq!(load_frame(&p), Frame::default());
}

#[test]
fn frame_round_trip() {
    let p = tmp("rt.json");
    let f = Frame {
        x: 10.,
        y: 20.,
        width: 800.,
        height: 600.,
    };
    assert!(save_frame(&p, &f), "first save writes");
    assert!(!save_frame(&p, &f), "same frame: no write");
    assert_eq!(load_frame(&p), f);
}

#[test]
fn console_bin_order() {
    let home = Path::new("/h");
    let path = Some(
        std::env::join_paths(["/usr/bin", "/opt/x"])
            .unwrap()
            .into_string()
            .unwrap(),
    );
    let (exe, old) = if cfg!(windows) {
        ("ayojak.exe", "agent-console.exe")
    } else {
        ("ayojak", "agent-console")
    };
    let path_exe = Path::new("/opt/x").join(exe);
    let home_exe = home.join(".local").join("bin").join(exe);
    let old_path_exe = Path::new("/opt/x").join(old);
    let all = |_: &Path| true;
    // An install from before v1.0.0 has only agent-console.
    let only_old = |p: &Path| p == old_path_exe;
    assert_eq!(
        console_bin(None, path.clone(), home, only_old),
        Some(old_path_exe.clone())
    );
    // ayojak in ~/.local/bin wins over agent-console on PATH.
    let both = |p: &Path| p == old_path_exe || p == home_exe;
    assert_eq!(
        console_bin(None, path.clone(), home, both),
        Some(home_exe.clone())
    );
    // AYOJAK_BIN wins.
    assert_eq!(
        console_bin(Some("/e/ac"), path.clone(), home, all),
        Some(PathBuf::from("/e/ac"))
    );
    // Then PATH.
    let on_path = |p: &Path| p == path_exe || p == home_exe;
    assert_eq!(
        console_bin(None, path.clone(), home, on_path),
        Some(path_exe.clone())
    );
    // Then ~/.local/bin.
    let local = |p: &Path| p == home_exe;
    assert_eq!(console_bin(None, path.clone(), home, local), Some(home_exe));
    assert_eq!(console_bin(None, path, home, |_| false), None);
}

#[test]
fn tray_badge_counts_needs() {
    assert_eq!(tray_title(0), "Ayojak");
    assert_eq!(tray_title(3), "Ayojak (3)");
}
