//! Local test doubles for the ssh, remotefs and hostcheck tests.
//! A small fake spawner (rules by word order) and a timer that the test fires by hand.
#![allow(dead_code, clippy::type_complexity)]

use ac_core::ssh::{BoxFut, Every, ExecResult, Spawner};
use std::sync::{Arc, Mutex};

pub fn res(out: &str, err: &str, code: i32) -> ExecResult {
    ExecResult {
        out: out.into(),
        err: err.into(),
        code,
    }
}

pub fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Records every command. A rule matches when its words appear in the command in order.
#[derive(Clone, Default)]
pub struct Fake {
    rules: Arc<Mutex<Vec<(Vec<String>, ExecResult)>>>,
    pub cmds: Arc<Mutex<Vec<Vec<String>>>>,
    pub stdins: Arc<Mutex<Vec<Option<String>>>>,
}

impl Fake {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn on(self, words: &[&str], r: ExecResult) -> Self {
        self.rules.lock().unwrap().push((s(words), r));
        self
    }
    pub fn cmds(&self) -> Vec<Vec<String>> {
        self.cmds.lock().unwrap().clone()
    }
    pub fn stdins(&self) -> Vec<Option<String>> {
        self.stdins.lock().unwrap().clone()
    }
    pub fn spawner(&self) -> Spawner {
        let f = self.clone();
        Arc::new(
            move |cmd: Vec<String>,
                  stdin: Option<String>,
                  _t: Option<u64>|
                  -> BoxFut<'static, ExecResult> {
                f.cmds.lock().unwrap().push(cmd.clone());
                f.stdins.lock().unwrap().push(stdin);
                let rules = f.rules.lock().unwrap().clone();
                let mut found = res("", "", 0);
                'rules: for (words, r) in rules {
                    let mut i = 0;
                    for c in &cmd {
                        if i < words.len() && *c == words[i] {
                            i += 1;
                        }
                    }
                    if i == words.len() {
                        found = r;
                        break 'rules;
                    }
                }
                Box::pin(async move { found })
            },
        )
    }
}

#[derive(Default)]
pub struct TimerState {
    pub f: Option<Arc<dyn Fn() + Send + Sync>>,
    pub ms: u64,
    pub stops: u32,
}

/// A timer for the master watch that the test fires by hand.
#[derive(Clone, Default)]
pub struct FakeEvery(pub Arc<Mutex<TimerState>>);

impl FakeEvery {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn every(&self) -> Every {
        let t = self.0.clone();
        Arc::new(move |f, ms| {
            {
                let mut g = t.lock().unwrap();
                g.f = Some(f);
                g.ms = ms;
            }
            let t2 = t.clone();
            Box::new(move || {
                let mut g = t2.lock().unwrap();
                g.stops += 1;
                g.f = None;
            })
        })
    }
    pub fn fire(&self) {
        let f = self.0.lock().unwrap().f.clone();
        (f.expect("no timer"))();
    }
    pub fn ms(&self) -> u64 {
        self.0.lock().unwrap().ms
    }
    pub fn stops(&self) -> u32 {
        self.0.lock().unwrap().stops
    }
    pub fn has_fn(&self) -> bool {
        self.0.lock().unwrap().f.is_some()
    }
}

/// Let the tasks that the timer started run.
pub async fn flush() {
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
}

pub fn host(roots: &[&str]) -> ac_core::types::Host {
    ac_core::types::Host {
        id: "mac".into(),
        name: "Mac".into(),
        group: None,
        labels: None,
        color: None,
        ssh: "macmini".into(),
        port: None,
        identity_file: None,
        jump: None,
        roots: roots.iter().map(|r| r.to_string()).collect(),
        tunnel_port: None,
        auto_connect: None,
        reconnect: None,
        warn_sleep: None,
        notes: None,
    }
}
