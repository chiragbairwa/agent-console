//! Port of `tests/fakes.ts`: test doubles (fake tmux, fake runner). Test utility only.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use serde_json::{Value, json};

use crate::ssh::{ExecResult, Spawner};
use crate::tmux::{AttachFn, CaptureOpts, TmuxApi, TmuxRunner};

/// One recorded call of `FakeTmux`.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeCall {
    pub func: String,
    pub args: Vec<Value>,
}

/// Records tmux calls; holds a set of "live" sessions.
pub struct FakeTmux {
    pub socket: String,
    pub sessions: Mutex<Vec<String>>,
    pub calls: Mutex<Vec<FakeCall>>,
    pub screen: Mutex<String>,
}

impl Default for FakeTmux {
    fn default() -> Self {
        Self {
            socket: "fake".into(),
            sessions: Mutex::new(vec![]),
            calls: Mutex::new(vec![]),
            screen: Mutex::new("line1\nline2\nline3\n".into()),
        }
    }
}

impl FakeTmux {
    pub fn new() -> Self {
        Self::default()
    }

    fn rec(&self, func: &str, args: Vec<Value>) {
        self.calls.lock().unwrap().push(FakeCall {
            func: func.into(),
            args,
        });
    }

    /// The calls of one method, in order.
    pub fn of(&self, func: &str) -> Vec<FakeCall> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.func == func)
            .cloned()
            .collect()
    }

    pub fn set_screen(&self, screen: &str) {
        *self.screen.lock().unwrap() = screen.to_string();
    }

    /// The same object as a `TmuxApi` (the TS `asTmux`).
    pub fn as_api(self: &Arc<Self>) -> Arc<dyn TmuxApi> {
        self.clone()
    }
}

#[async_trait::async_trait]
impl TmuxApi for FakeTmux {
    fn socket(&self) -> String {
        self.socket.clone()
    }

    async fn new_session(
        &self,
        name: &str,
        cwd: &str,
        env: &[(String, String)],
        cmd: &[String],
    ) -> Result<()> {
        let env_json: serde_json::Map<String, Value> =
            env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        self.rec(
            "newSession",
            vec![json!(name), json!(cwd), Value::Object(env_json), json!(cmd)],
        );
        let mut s = self.sessions.lock().unwrap();
        if !s.iter().any(|x| x == name) {
            s.push(name.to_string());
        }
        Ok(())
    }

    /// Not recorded (the TS fake has no `configure`).
    async fn configure(&self) -> Result<()> {
        Ok(())
    }

    async fn list(&self) -> Result<Vec<String>> {
        Ok(self.sessions.lock().unwrap().clone())
    }

    async fn has(&self, n: &str) -> Result<bool> {
        Ok(self.sessions.lock().unwrap().iter().any(|s| s == n))
    }

    async fn kill(&self, n: &str) -> Result<()> {
        self.rec("kill", vec![json!(n)]);
        self.sessions.lock().unwrap().retain(|s| s != n);
        Ok(())
    }

    async fn send_text(&self, n: &str, t: &str) -> Result<()> {
        self.rec("sendText", vec![json!(n), json!(t)]);
        Ok(())
    }

    async fn send_key(&self, n: &str, k: &str) -> Result<()> {
        self.rec("sendKey", vec![json!(n), json!(k)]);
        Ok(())
    }

    async fn capture(&self, n: &str, o: CaptureOpts) -> Result<String> {
        let mut opts = serde_json::Map::new();
        if o.escapes {
            opts.insert("escapes".into(), json!(true));
        }
        if let Some(l) = o.lines {
            opts.insert("lines".into(), json!(l));
        }
        self.rec("capture", vec![json!(n), Value::Object(opts)]);
        let screen = self.screen.lock().unwrap().clone();
        Ok(match o.lines {
            Some(l) if l > 0 => {
                let rows: Vec<&str> = screen.trim_end().split('\n').collect();
                format!("{}\n", rows[rows.len().saturating_sub(l)..].join("\n"))
            }
            _ => screen,
        })
    }

    /// A long-lived stand-in for `tmux attach`, so PtyHub keeps the viewer open.
    fn attach_args(&self, _n: &str) -> Vec<String> {
        vec!["sleep".into(), "30".into()]
    }
}

/// A reply of a `FakeRunner` rule. Missing parts are empty, with code 0.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub out: String,
    pub err: String,
    pub code: i32,
}

#[derive(Default)]
struct RunnerState {
    cmds: Vec<Vec<String>>,
    stdins: Vec<Option<String>>,
    rules: Vec<(Vec<String>, ExecResult)>,
}

/// Stands in for a spawner. Records each cmd. A rule matches when its words
/// appear in the cmd in the same order. The first matching rule wins.
/// With no match it returns code 0 and empty output. A clone shares the same record.
#[derive(Clone, Default)]
pub struct FakeRunner {
    state: Arc<Mutex<RunnerState>>,
}

impl FakeRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on(self, words: &[&str], res: Reply) -> Self {
        self.state.lock().unwrap().rules.push((
            words.iter().map(|w| w.to_string()).collect(),
            ExecResult {
                out: res.out,
                err: res.err,
                code: res.code,
            },
        ));
        self
    }

    pub fn cmds(&self) -> Vec<Vec<String>> {
        self.state.lock().unwrap().cmds.clone()
    }

    pub fn stdins(&self) -> Vec<Option<String>> {
        self.state.lock().unwrap().stdins.clone()
    }

    fn run(&self, cmd: Vec<String>, stdin: Option<String>) -> ExecResult {
        let mut st = self.state.lock().unwrap();
        st.cmds.push(cmd.clone());
        st.stdins.push(stdin);
        for (words, res) in &st.rules {
            let mut i = 0;
            for c in &cmd {
                if i < words.len() && *c == words[i] {
                    i += 1;
                }
            }
            if i == words.len() {
                return res.clone();
            }
        }
        ExecResult::default()
    }

    /// The runner as a `Spawner` (the TS `spawn`).
    pub fn spawn(&self) -> Spawner {
        let me = self.clone();
        Arc::new(move |cmd, stdin, _timeout| {
            let r = me.run(cmd, stdin);
            Box::pin(async move { r })
        })
    }

    /// The runner as a `TmuxRunner` (a spawner with no timeout).
    pub fn tmux_runner(&self) -> TmuxRunner {
        let me = self.clone();
        Arc::new(move |cmd, stdin| {
            let r = me.run(cmd, stdin);
            Box::pin(async move { r })
        })
    }
}

/// Attach function for tests: `sleep 30`.
pub fn sleep_attach() -> AttachFn {
    Arc::new(|_| vec!["sleep".into(), "30".into()])
}

/// Registry options for tests: no wait after a start, every agent binary is found, every
/// transcript exists, and every folder is readable.
/// Ruling: the registry options type is not ported yet. This holds the same four values.
pub struct StartOk {
    pub start_check_ms: u64,
    pub which: fn(&str) -> Option<String>,
    pub transcript_exists: fn(&str) -> bool,
    pub read_dir: fn(&str) -> Vec<String>,
}

pub const START_OK: StartOk = StartOk {
    start_check_ms: 0,
    which: |b| Some(format!("/usr/bin/{b}")),
    transcript_exists: |_| true,
    read_dir: |_| vec![],
};
