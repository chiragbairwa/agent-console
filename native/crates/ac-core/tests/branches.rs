use ac_core::branches::list_branches;
use std::process::Command;

#[tokio::test]
async fn current_branch_first_not_a_repo_gives_an_error() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let st = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(
            st.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&st.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "a"]);
    git(&["branch", "dev"]);
    git(&["switch", "-q", "dev"]);
    let b = list_branches(repo.path().to_str().unwrap()).await;
    assert_eq!(b.current.as_deref(), Some("dev"));
    assert_eq!(b.local[0], "dev");
    assert!(b.local.contains(&"main".to_string()));
    let plain = tempfile::tempdir().unwrap();
    assert!(
        list_branches(plain.path().to_str().unwrap())
            .await
            .error
            .is_some()
    );
}
