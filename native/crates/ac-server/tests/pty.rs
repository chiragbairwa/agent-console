//! Port of `tests/pty.test.ts` (5 tests).
//!
//! Rulings:
//! - A TS `Sink` is an unbounded channel. `Collect` reads the channel and keeps the text and the
//!   closed flag. `Bytes` and `Text` messages both add to the text.
//! - The hub takes a `Registry`. The tests that use a real tmux skip when `tmux` is not installed
//!   (as `describe.skipIf` in the TS test). They use a private socket, never the real one.
//! - `unsubscribe` takes the sink id. Tests hold the late viewer capture open to control the attach race.
//! - The TS attach-function test gives the hub a closure. Here the `FakeTmux` attach is
//!   `sleep 30`, and the test checks that an unknown worker id gets an attach and stays active.

use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ac_core::fakes::FakeTmux;
use ac_core::ssh::ExecResult;
use ac_core::store::Store;
use ac_core::tmux::{Tmux, TmuxApi, TmuxRunner};
use ac_core::types::Config;
use ac_core::workers::{Registry, RegistryOpts};
use ac_server::pty::{PtyHub, SinkMsg};
use tokio::sync::mpsc::{Receiver, Sender, channel};

fn init_env() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        // SAFETY: this runs one time, before a test reads the variable.
        unsafe { std::env::set_var("AC_CONFIG_DIR", d.path()) };
        d
    });
}

fn registry(tmux: Arc<dyn TmuxApi>) -> Registry {
    init_env();
    let dir = tempfile::tempdir().unwrap();
    let cfg: Config = Store::new(dir.path()).load_config();
    let mut o = RegistryOpts::new(vec!["/b".into()], "u", "t").start_ok();
    o.store = Some(Store::new(dir.path()));
    std::mem::forget(dir);
    Registry::local(tmux, cfg, o)
}

/// The receiver of a sink: collects the text and notes a close.
struct Collect {
    rx: Receiver<SinkMsg>,
    buf: String,
    closed: bool,
}

impl Collect {
    fn new() -> (Self, Sender<SinkMsg>) {
        let (tx, rx) = channel(ac_server::pty::VIEWER_QUEUE);
        (
            Collect {
                rx,
                buf: String::new(),
                closed: false,
            },
            tx,
        )
    }
    fn pump(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                SinkMsg::Bytes(b) => self.buf.push_str(&String::from_utf8_lossy(&b)),
                SinkMsg::Text(t) => self.buf.push_str(&t),
                SinkMsg::Close => self.closed = true,
            }
        }
    }
}

async fn wait_for(mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    false
}

async fn wait_collect(c: &mut Collect, mut f: impl FnMut(&Collect) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        c.pump();
        if f(c) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    false
}

fn has_tmux() -> bool {
    Command::new("tmux").arg("-V").output().is_ok()
}

struct RealTmux {
    socket: String,
    tmux: Arc<Tmux>,
}

impl RealTmux {
    fn new() -> Self {
        let n: u32 = std::process::id() ^ rand_tag();
        let socket = format!("ac-test-{n:x}");
        RealTmux {
            tmux: Arc::new(Tmux::new(&socket)),
            socket,
        }
    }
    async fn session(&self, name: &str) {
        let dir = tempfile::tempdir().unwrap();
        let cmd: Vec<String> = ["bash", "--norc", "--noprofile"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        self.tmux
            .new_session(name, dir.path().to_str().unwrap(), &[], &cmd)
            .await
            .unwrap();
        std::mem::forget(dir);
    }
}

impl Drop for RealTmux {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .args(["-L", &self.socket, "kill-server"])
            .output();
    }
}

fn rand_tag() -> u32 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos()
}

#[tokio::test]
async fn streams_the_screen_takes_input_and_keeps_the_session_after_the_last_viewer_leaves() {
    if !has_tmux() {
        return;
    }
    let rt = RealTmux::new();
    rt.session("ac-p1").await;
    rt.tmux.send_text("ac-p1", "echo READY-MARK").await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let hub = PtyHub::new(registry(rt.tmux.clone()));
    let (mut a, atx) = Collect::new();
    let aid = hub.subscribe("p1", atx).await;
    assert!(wait_collect(&mut a, |c| c.buf.contains("READY-MARK")).await);

    let (mut b, btx) = Collect::new();
    let bid = hub.subscribe("p1", btx).await;
    b.pump();
    assert!(b.buf.contains("READY-MARK")); // late viewer gets the snapshot first

    hub.input("p1", b"echo hi-from-$((40+2))\r");
    let end = Instant::now() + Duration::from_secs(3);
    let mut both = false;
    while Instant::now() < end {
        a.pump();
        b.pump();
        if a.buf.contains("hi-from-42") && b.buf.contains("hi-from-42") {
            both = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(both);

    hub.unsubscribe("p1", aid);
    hub.unsubscribe("p1", bid);
    assert!(!hub.active("p1"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(rt.tmux.has("ac-p1").await.unwrap());
    hub.close_all();
}

#[tokio::test]
async fn resize_reaches_the_tmux_client_sigwinch_so_focus_mode_fills_the_box() {
    if !has_tmux() {
        return;
    }
    let rt = RealTmux::new();
    rt.session("ac-p4").await;
    let hub = PtyHub::new(registry(rt.tmux.clone()));
    let (mut a, atx) = Collect::new();
    let aid = hub.subscribe("p4", atx).await;
    let size = || {
        let o = Command::new("tmux")
            .args([
                "-L",
                &rt.socket,
                "display",
                "-p",
                "-t",
                "ac-p4",
                "#{window_width}x#{window_height}",
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    assert!(wait_collect(&mut a, |c| !c.buf.is_empty()).await);
    hub.resize("p4", 150, 45);
    let mut s = String::new();
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        s = size();
        if s == "150x45" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(s, "150x45");
    hub.unsubscribe("p4", aid);
    hub.close_all();
}

#[tokio::test]
async fn i6_when_the_session_ends_viewers_are_closed_so_they_reconnect_and_the_entry_goes_away() {
    if !has_tmux() {
        return;
    }
    let rt = RealTmux::new();
    rt.session("ac-p2").await;
    let hub = PtyHub::new(registry(rt.tmux.clone()));
    let (mut a, atx) = Collect::new();
    hub.subscribe("p2", atx).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    rt.tmux.kill("ac-p2").await.unwrap();
    assert!(wait_collect(&mut a, |c| c.closed).await);
    assert!(a.buf.contains("[session detached]"));
    assert!(wait_for(|| !hub.active("p2")).await);
}

fn capture_fixture() -> (PtyHub, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
    let started = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(tokio::sync::Notify::new());
    let runner: TmuxRunner = Arc::new({
        let started = started.clone();
        let resume = resume.clone();
        move |args, _| {
            let started = started.clone();
            let resume = resume.clone();
            Box::pin(async move {
                assert_eq!(args[2], "capture-pane");
                started.notify_one();
                resume.notified().await;
                ExecResult {
                    code: 0,
                    out: "captured".into(),
                    err: String::new(),
                }
            })
        }
    });
    let tmux = Tmux::with_runner(
        "fake",
        Some(runner),
        Some(Arc::new(|_| vec!["sleep".into(), "30".into()])),
    );
    (PtyHub::new(registry(Arc::new(tmux))), started, resume)
}

#[tokio::test]
async fn i6_a_viewer_that_leaves_while_its_snapshot_loads_does_not_keep_the_attach_alive() {
    let (hub, started, resume) = capture_fixture();
    let (_first, ftx) = Collect::new();
    let first_id = hub.subscribe("p3", ftx).await;
    let (late, ltx) = Collect::new();
    let pending = tokio::spawn({
        let hub = hub.clone();
        async move { hub.subscribe("p3", ltx).await }
    });
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    drop(late);
    resume.notify_one();
    pending.await.unwrap();
    hub.unsubscribe("p3", first_id);
    assert!(!hub.active("p3"));
}

#[tokio::test]
async fn a_viewer_capturing_an_attach_that_ends_gets_a_close_message() {
    let (hub, started, resume) = capture_fixture();
    let (_first, ftx) = Collect::new();
    let first_id = hub.subscribe("p3", ftx).await;
    let (mut late, ltx) = Collect::new();
    let pending = tokio::spawn({
        let hub = hub.clone();
        async move { hub.subscribe("p3", ltx).await }
    });
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    hub.unsubscribe("p3", first_id);
    resume.notify_one();
    pending.await.unwrap();
    late.pump();
    assert!(late.closed);
    assert!(!hub.active("p3"));
}

#[tokio::test]
async fn uses_the_attach_function_of_the_worker_host() {
    let tmux = Arc::new(FakeTmux::new());
    let hub = PtyHub::new(registry(tmux.as_api()));
    let (_a, atx) = Collect::new();
    hub.subscribe("w9", atx).await;
    assert!(hub.active("w9"));
    hub.close_all();
}

/// Review #7: a viewer that does not read is dropped when its queue is full. Its stream ends, so it
/// connects again. The other viewer keeps its output and the attach keeps running.
#[tokio::test]
async fn a_viewer_with_a_full_queue_is_dropped_and_the_other_viewer_keeps_its_output() {
    if !has_tmux() {
        return;
    }
    let rt = RealTmux::new();
    rt.session("ac-p5").await;
    let hub = PtyHub::new(registry(rt.tmux.clone()));
    let (mut a, atx) = Collect::new();
    hub.subscribe("p5", atx).await;
    let (stx, mut slow) = channel::<SinkMsg>(2);
    hub.subscribe("p5", stx).await;
    hub.input("p5", b"seq 1 20000; echo DONE-$((40+2))\r");
    assert!(wait_collect(&mut a, |c| c.buf.contains("DONE-42")).await);
    assert!(hub.active("p5"));
    // The slow viewer got at most its queue, then the end of its stream.
    let mut got = 0;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_secs(2), slow.recv()).await {
        got += 1;
    }
    assert!(got <= 2, "the slow viewer got {got} messages");
    assert!(
        slow.recv().await.is_none(),
        "the slow viewer stream is still open"
    );
    hub.close_all();
}

/// Review #7: when the only viewer is dropped for a full queue, the attach stops. The session runs on.
#[tokio::test]
async fn the_attach_stops_when_its_only_viewer_is_dropped_for_a_full_queue() {
    if !has_tmux() {
        return;
    }
    let rt = RealTmux::new();
    rt.session("ac-p6").await;
    let hub = PtyHub::new(registry(rt.tmux.clone()));
    let (stx, _slow) = channel::<SinkMsg>(1);
    hub.subscribe("p6", stx).await;
    hub.input("p6", b"seq 1 20000\r");
    assert!(wait_for(|| !hub.active("p6")).await);
    assert!(rt.tmux.has("ac-p6").await.unwrap());
}
