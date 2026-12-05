use ac_core::dirs::{ListDirsOpts, list_dirs};
use ac_core::paths::{DesktopEnv, desktop_dir};
use std::fs;

struct Fixture {
    _tmp: tempfile::TempDir,
    root: String,
    parent: String,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(root.join("beta").join(".git")).unwrap();
    fs::create_dir(root.join("Alpha")).unwrap();
    fs::create_dir(root.join(".hidden")).unwrap();
    fs::write(root.join("file.txt"), "x").unwrap();
    Fixture {
        root: root.to_string_lossy().into(),
        parent: tmp.path().to_string_lossy().into(),
        _tmp: tmp,
    }
}

#[test]
fn folders_only_sorted_git_marked_hidden_left_out() {
    let f = fixture();
    let d = list_dirs(Some(&f.root), &ListDirsOpts::default());
    assert_eq!(d.path, f.root);
    let got: Vec<(&str, bool)> = d.dirs.iter().map(|x| (x.name.as_str(), x.git)).collect();
    assert_eq!(got, [("Alpha", false), ("beta", true)]);
    assert_eq!(d.parent.as_deref(), Some(f.parent.as_str()));
    assert_eq!(d.places[0].name, "Desktop");
}

#[test]
fn hidden_folders_on_request() {
    let f = fixture();
    let d = list_dirs(
        Some(&f.root),
        &ListDirsOpts {
            hidden: true,
            roots: vec![],
        },
    );
    assert!(d.dirs.iter().any(|x| x.name == ".hidden"));
}

#[test]
fn a_folder_that_cannot_be_read_gives_an_error_not_a_crash() {
    let f = fixture();
    let d = list_dirs(
        Some(&format!("{}/missing", f.root)),
        &ListDirsOpts::default(),
    );
    assert_eq!(d.error.as_deref(), Some("ENOENT"));
}

#[test]
fn no_path_or_a_relative_path_the_desktop() {
    let desk = desktop_dir(&DesktopEnv::default());
    assert_eq!(list_dirs(None, &ListDirsOpts::default()).path, desk);
    assert_eq!(
        list_dirs(Some("relative/x"), &ListDirsOpts::default()).path,
        desk
    );
}

#[test]
fn roots_are_added_to_the_places_and_the_root_folder_has_no_parent() {
    let f = fixture();
    let root = if cfg!(windows) { "" } else { "/" };
    let d = list_dirs(
        Some(root),
        &ListDirsOpts {
            hidden: false,
            roots: vec![f.root.clone()],
        },
    );
    assert_eq!(d.parent, None);
    assert_eq!(d.places.last().unwrap().name, "root");
}
