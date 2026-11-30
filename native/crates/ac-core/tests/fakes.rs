//! Checks of the test doubles. `tests/fakes.ts` has no tests; these keep the rules of the doubles.

use ac_core::fakes::{FakeRunner, FakeTmux, Reply, START_OK};
use ac_core::tmux::CaptureOpts;
use std::sync::Arc;

#[tokio::test]
async fn fake_runner_matches_words_in_order_and_first_rule_wins() {
    let r = FakeRunner::new()
        .on(
            &["a", "c"],
            Reply {
                out: "one".into(),
                ..Default::default()
            },
        )
        .on(
            &["a"],
            Reply {
                out: "two".into(),
                ..Default::default()
            },
        );
    let sp = r.spawn();
    let cmd = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        sp(cmd(&["a", "b", "c"]), Some("in".into()), None).await.out,
        "one"
    );
    assert_eq!(sp(cmd(&["c", "a"]), None, None).await.out, "two");
    assert_eq!(sp(cmd(&["x"]), None, None).await.out, "");
    assert_eq!(r.cmds().len(), 3);
    assert_eq!(r.stdins()[0].as_deref(), Some("in"));
}

#[tokio::test]
async fn fake_tmux_records_calls_and_keeps_sessions() {
    let f = Arc::new(FakeTmux::new());
    let t = f.as_api();
    t.new_session("s1", "/c", &[("A".into(), "b".into())], &["x".into()])
        .await
        .unwrap();
    t.send_text("s1", "hi").await.unwrap();
    assert!(t.has("s1").await.unwrap());
    assert_eq!(f.of("sendText").len(), 1);
    assert_eq!(
        t.capture(
            "s1",
            CaptureOpts {
                escapes: false,
                lines: Some(2)
            }
        )
        .await
        .unwrap(),
        "line2\nline3\n"
    );
    t.kill("s1").await.unwrap();
    assert!(t.list().await.unwrap().is_empty());
    assert_eq!(t.attach_args("s1"), ["sleep", "30"]);
    assert_eq!((START_OK.which)("claude").unwrap(), "/usr/bin/claude");
}
