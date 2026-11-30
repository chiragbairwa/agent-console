//! Glue between HostLink and the tmux and viewer modules (`remoteTmux` in src/tmux.ts).

use ac_core::ssh::{HostLink, LinkOpts, link_spawner};
use ac_core::tmux::{TmuxApi, remote_tmux};
use ac_core::types::Host;

fn host() -> Host {
    serde_json::from_value(serde_json::json!({"id":"mac","name":"Mac","ssh":"mac","roots":[]}))
        .unwrap()
}

fn link() -> HostLink {
    let dir = tempfile::tempdir().unwrap();
    HostLink::new(
        host(),
        LinkOpts::new(7878, dir.path().to_string_lossy().to_string()),
    )
}

#[tokio::test]
async fn a_down_link_gives_code_1_not_an_error() {
    let spawn = link_spawner(&link());
    let r = spawn(vec!["true".into()], None, None).await;
    assert_eq!(r.code, 1);
    assert!(!r.err.is_empty());
}

#[tokio::test]
async fn remote_tmux_attaches_through_ssh_with_a_tty() {
    let l = link();
    let t = remote_tmux(&l, "agent-console");
    let a = t.attach_args("ac-w1");
    assert_eq!(
        a,
        l.ssh_args(
            &["tmux", "-L", "agent-console", "attach", "-t", "ac-w1"],
            true
        )
    );
    // A down link: tmux calls give a result with code 1, so has() is false.
    assert!(!t.has("ac-w1").await.unwrap_or(false));
}
