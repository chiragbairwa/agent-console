use ac_core::repos::list_repos;
use std::fs;

// No TS test exists for repos.ts. This test covers its rules.
#[test]
fn lists_git_repos_one_level_under_each_root_sorted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("b").join(".git")).unwrap();
    fs::create_dir_all(root.join("a").join(".git")).unwrap();
    fs::create_dir_all(root.join("plain")).unwrap();
    fs::write(root.join("file"), "x").unwrap();
    let r = list_repos(&[root.to_string_lossy().into(), "/no/such/root".into()]);
    let names: Vec<&str> = r.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(r[0].path, root.join("a").to_string_lossy());
}
