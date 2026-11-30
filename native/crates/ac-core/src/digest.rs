//! Port of `src/digest.ts`. Every few minutes the console sends the advisor one
//! status line for each worker. It sends nothing when nothing changed, so a
//! quiet fleet costs no tokens.
//!
//! The TypeScript code takes the `Registry` class. The registry is not ported
//! yet, so this module takes the small trait `DigestRegistry`. The registry
//! implements it later.

use crate::steps::{StepStatus, StepTrack};
use crate::types::{Kind, Need, NeedKind, Role, Status, Worker};

/// What the digest needs from the worker registry.
#[allow(async_fn_in_trait)]
pub trait DigestRegistry {
    fn workers(&self) -> Vec<Worker>;
    fn get(&self, id: &str) -> Option<Worker>;
    fn needs(&self) -> Vec<Need>;
    fn steps_of(&self, id: &str) -> StepTrack;
    fn queued_for(&self, id: &str) -> usize;
    async fn deliver(&self, from: &str, to: &str, msg: &str);
    fn activity(&self, text: &str);
}

fn fmt_min(ms: f64) -> String {
    let m = (ms / 60000.0).round() as i64;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn status_str(s: Status) -> &'static str {
    match s {
        Status::Running => "running",
        Status::NeedsYou => "needs-you",
        Status::Waiting => "waiting",
        Status::Done => "done",
        Status::Idle => "idle",
        Status::Stopped => "stopped",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DigestLine {
    pub id: String,
    pub sig: String,
    pub text: String,
}

pub fn digest_lines<R: DigestRegistry + ?Sized>(reg: &R, now: f64) -> Vec<DigestLine> {
    let needs = reg.needs();
    reg.workers()
        .into_iter()
        .filter(|w| w.role == Role::Worker && w.kind != Some(Kind::Shell))
        .map(|w| {
            let t = reg.steps_of(&w.id);
            let done = t
                .steps
                .iter()
                .filter(|s| s.status == StepStatus::Completed)
                .count();
            let cur = t
                .steps
                .iter()
                .position(|s| s.status == StepStatus::InProgress);
            let ask: Vec<String> = needs
                .iter()
                .filter(|n| n.id == w.id && n.kind != NeedKind::Waiting)
                .map(|n| cut(&n.text, 80))
                .collect();
            let step = match cur {
                Some(i) => {
                    let c = &t.steps[i];
                    let since = match c.started_at {
                        Some(at) if at != 0.0 => format!(" for {}", fmt_min(now - at)),
                        _ => String::new(),
                    };
                    format!(
                        "step {}/{} \"{}\"{since}",
                        i + 1,
                        t.steps.len(),
                        cut(&c.text, 70)
                    )
                }
                None if !t.steps.is_empty() => format!("{done}/{} steps done", t.steps.len()),
                None => format!("task: {}", cut(&w.task, 70)),
            };
            let waits = if ask.is_empty() {
                String::new()
            } else {
                format!("; WAITS ON YOU: {}", ask.join(" | "))
            };
            let text = format!(
                "- {} ({}): {}; {step}{waits}",
                w.name,
                w.repo,
                status_str(w.status)
            );
            // The time in a step is left out of the signature: a step that only gets older is no change.
            let cur_key = cur.map(|i| t.steps[i].key.clone()).unwrap_or_default();
            let sig = [
                status_str(w.status).to_string(),
                cur_key,
                done.to_string(),
                t.steps.len().to_string(),
                ask.join("|"),
            ]
            .join("·");
            DigestLine {
                id: w.id,
                sig,
                text,
            }
        })
        .collect()
}

pub const DIGEST_TAIL: &str = "(Status check from the console. Act only when a worker is stuck on one step for a long time, waits on the user, or has finished: tell the user in one short line. Otherwise reply only \"ok\".)";

/// Holds the last signature, so an unchanged fleet sends nothing.
pub struct Digest<'a, R: DigestRegistry + ?Sized> {
    last: String,
    reg: &'a R,
    now: Box<dyn Fn() -> f64 + Send + Sync + 'a>,
}

impl<'a, R: DigestRegistry + ?Sized> Digest<'a, R> {
    pub fn new(reg: &'a R, now: Box<dyn Fn() -> f64 + Send + Sync + 'a>) -> Self {
        Digest {
            last: String::new(),
            reg,
            now,
        }
    }

    /// The message to send, or None when there is nothing new or the advisor cannot take it now.
    pub fn build(&mut self) -> Option<String> {
        let adv = self.reg.get("advisor")?;
        if adv.status == Status::Stopped || self.reg.queued_for("advisor") > 0 {
            return None;
        }
        let now = (self.now)();
        let lines = digest_lines(self.reg, now);
        if lines.is_empty() {
            return None;
        }
        let sig = lines
            .iter()
            .map(|l| format!("{}:{}", l.id, l.sig))
            .collect::<Vec<_>>()
            .join("\n");
        if sig == self.last {
            return None;
        }
        self.last = sig;
        let t = chrono::DateTime::from_timestamp_millis(now as i64)
            .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let body = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Some(format!("Status at {t}: {body} {DIGEST_TAIL}"))
    }

    pub async fn tick(&mut self) -> bool {
        let Some(msg) = self.build() else {
            return false;
        };
        self.reg.deliver("console", "advisor", &msg).await;
        let n = digest_lines(self.reg, (self.now)()).len();
        self.reg
            .activity(&format!("Sent the advisor a status check ({n} workers)."));
        true
    }
}
