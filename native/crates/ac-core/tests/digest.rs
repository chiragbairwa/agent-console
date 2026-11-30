//! Port of `tests/digest.test.ts`.
//!
//! Ruling: the TS test builds a real `Registry` with a fake tmux. The registry
//! (`workers.rs`) is not ported yet, so the test uses a small fake that
//! implements `DigestRegistry`. The fake adds the "[from console] " prefix in
//! `deliver`, as the real registry does.

use std::sync::Mutex;

use ac_core::digest::{DIGEST_TAIL, Digest, DigestRegistry};
use ac_core::steps::{StepTrack, apply_todo_write, empty_track};
use ac_core::store::Store;
use ac_core::types::{Need, NeedKind, Role, Status, Worker};
use serde_json::json;

#[derive(Default)]
struct Inner {
    workers: Vec<Worker>,
    needs: Vec<Need>,
    tracks: std::collections::HashMap<String, StepTrack>,
    queued: usize,
    sent: Vec<String>,
    activity: Vec<String>,
}

struct FakeReg(Mutex<Inner>);

fn worker(id: &str, name: &str, repo: &str, role: Role) -> Worker {
    Worker {
        id: id.into(),
        name: name.into(),
        role,
        cwd: format!("/r/{repo}"),
        repo: repo.into(),
        branch: None,
        worktree: None,
        agent: None,
        session_id: None,
        last_sessions: None,
        options: None,
        status: Status::Idle,
        task: String::new(),
        x: 0.0,
        y: 0.0,
        last_user_input_at: None,
        w: None,
        h: None,
        kind: None,
        pid: None,
        host: None,
    }
}

impl FakeReg {
    fn new() -> Self {
        let r = FakeReg(Mutex::new(Inner::default()));
        r.0.lock().unwrap().workers = vec![
            worker("advisor", "Advisor", "a", Role::Advisor),
            worker("atlas", "Atlas", "Acme.Atlas", Role::Worker),
        ];
        r
    }
    fn set_status(&self, id: &str, st: Status) {
        for w in &mut self.0.lock().unwrap().workers {
            if w.id == id {
                w.status = st;
            }
        }
    }
    fn steps(&self, id: &str, f: impl FnOnce(&StepTrack) -> StepTrack) {
        let mut g = self.0.lock().unwrap();
        let old = g.tracks.get(id).cloned().unwrap_or_else(empty_track);
        g.tracks.insert(id.to_string(), f(&old));
    }
    fn add_need(&self, id: &str, kind: NeedKind, text: &str) {
        self.0.lock().unwrap().needs.push(Need {
            nid: "n1".into(),
            id: id.into(),
            kind,
            text: text.into(),
            created_at: 0.0,
        });
    }
    fn remove(&self, id: &str) {
        self.0.lock().unwrap().workers.retain(|w| w.id != id);
    }
    /// A message to a busy advisor waits in its queue; to an idle one it is sent.
    fn deliver_now(&self, from: &str, to: &str, msg: &str) {
        let mut g = self.0.lock().unwrap();
        let busy = g
            .workers
            .iter()
            .any(|w| w.id == to && w.status != Status::Idle);
        if busy {
            g.queued += 1;
        } else {
            g.sent.push(format!("[from {from}] {msg}"));
        }
    }
    fn sent(&self) -> Vec<String> {
        self.0.lock().unwrap().sent.clone()
    }
}

impl DigestRegistry for FakeReg {
    fn workers(&self) -> Vec<Worker> {
        self.0.lock().unwrap().workers.clone()
    }
    fn get(&self, id: &str) -> Option<Worker> {
        self.workers().into_iter().find(|w| w.id == id)
    }
    fn needs(&self) -> Vec<Need> {
        self.0.lock().unwrap().needs.clone()
    }
    fn steps_of(&self, id: &str) -> StepTrack {
        self.0
            .lock()
            .unwrap()
            .tracks
            .get(id)
            .cloned()
            .unwrap_or_else(empty_track)
    }
    fn queued_for(&self, _id: &str) -> usize {
        self.0.lock().unwrap().queued
    }
    async fn deliver(&self, from: &str, to: &str, msg: &str) {
        self.deliver_now(from, to, msg);
    }
    fn activity(&self, text: &str) {
        self.0.lock().unwrap().activity.push(text.to_string());
    }
}

const NOW0: f64 = 1_795_172_400_000.0; // 2026-11-20T11:00:00Z

// advisor status check

#[tokio::test]
async fn one_line_per_worker_with_its_step_sent_to_the_advisor() {
    let reg = FakeReg::new();
    let now = NOW0;
    reg.set_status("atlas", Status::Running);
    reg.steps("atlas", |t| {
        apply_todo_write(
            t,
            &json!([{ "content": "Read", "status": "completed" }, { "content": "Fix the bug", "status": "in_progress" }]),
            now - 12.0 * 60000.0,
        )
    });
    let mut d = Digest::new(&reg, Box::new(move || now));
    assert!(d.tick().await);
    let msg = reg.sent().pop().unwrap();
    assert!(msg.starts_with("[from console] Status at "));
    assert!(msg.contains("- Atlas (Acme.Atlas): running; step 2/2 \"Fix the bug\" for 12 min"));
    assert!(msg.ends_with(DIGEST_TAIL));
}

#[tokio::test]
async fn nothing_changed_nothing_sent_a_step_that_only_gets_older_is_no_change() {
    let reg = FakeReg::new();
    let now = std::sync::Arc::new(Mutex::new(NOW0));
    let n2 = now.clone();
    let mut d = Digest::new(&reg, Box::new(move || *n2.lock().unwrap()));
    assert!(d.tick().await);
    *now.lock().unwrap() += 5.0 * 60000.0;
    assert!(!d.tick().await);
    reg.set_status("atlas", Status::Done);
    assert!(d.tick().await);
}

#[tokio::test]
async fn a_need_from_the_user_is_in_the_line() {
    let reg = FakeReg::new();
    reg.add_need("atlas", NeedKind::Guard, "Allow: git push origin main");
    let mut d = Digest::new(&reg, Box::new(|| NOW0));
    assert!(
        d.build()
            .unwrap()
            .contains("WAITS ON YOU: Allow: git push origin main")
    );
}

#[tokio::test]
async fn no_check_while_one_waits_in_the_advisor_queue_or_with_no_workers_or_a_stopped_advisor() {
    let reg = FakeReg::new();
    reg.set_status("advisor", Status::NeedsYou);
    reg.deliver("you", "advisor", "hello").await; // queued: the advisor is busy
    assert!(Digest::new(&reg, Box::new(|| NOW0)).build().is_none());
    reg.set_status("advisor", Status::Stopped);
    assert!(Digest::new(&reg, Box::new(|| NOW0)).build().is_none());
    reg.remove("atlas");
    reg.set_status("advisor", Status::Idle);
    assert!(Digest::new(&reg, Box::new(|| NOW0)).build().is_none());
}

#[test]
fn the_interval_comes_from_config_default_5_minutes() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Store::new(dir.path()).load_config().advisor_digest_min, 5.0);
}
