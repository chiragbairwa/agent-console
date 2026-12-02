#[cfg(target_os = "linux")]
#[tokio::test]
async fn spawn_detached_reaps_exited_children() {
    use std::path::Path;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    ac_server::serve::spawn_detached(&[
        "sh".to_string(),
        "-c".into(),
        r#"printf '%s' "$$" > "$1""#.into(),
        "sh".into(),
        pid_file.to_string_lossy().into_owned(),
    ]);

    tokio::time::timeout(Duration::from_secs(3), async {
        let pid = loop {
            if let Ok(contents) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = contents.parse::<u32>()
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let process = format!("/proc/{pid}");
        while Path::new(&process).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the detached child should exit and be reaped");
}
