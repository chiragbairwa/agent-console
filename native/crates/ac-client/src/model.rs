//! `Console`: the console state that the UI reads. It applies `StateEvent`s in
//! the same way as `web/app.ts` (`onState`).

use std::collections::{HashMap, VecDeque};

use indexmap::IndexMap;

use crate::types::{Activity, Link, Need, NeedKind, StateEvent, Worker};

/// The number of activity lines that the console keeps (same as the web feed).
pub const ACTIVITY_MAX: usize = 200;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostState {
    /// "down", "connecting", "up" or "error".
    pub state: String,
    pub latency_ms: Option<u32>,
    pub last_error: Option<String>,
}

/// What an event changed. The UI repaints only that part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Changed {
    /// A snapshot: everything. The UI also subscribes its terminals again,
    /// because a snapshot follows a server restart.
    All,
    Worker(String),
    Removed(String),
    Links,
    Needs,
    /// A pulse on the link between two boxes.
    Pulse(String, String),
    Steps(String),
    Activity,
    Other,
    /// The event changed nothing: the UI does not render again (idle CPU rule 3).
    None,
}

#[derive(Clone, Debug, Default)]
pub struct Console {
    /// The workers in server order.
    pub workers: IndexMap<String, Worker>,
    pub links: Vec<Link>,
    pub cut: Vec<String>,
    pub needs: Vec<Need>,
    pub queued: HashMap<String, u32>,
    pub hosts: HashMap<String, HostState>,
    pub activity: VecDeque<Activity>,
    /// The step track of each worker (raw JSON in phase 1).
    pub steps: HashMap<String, crate::steps::Track>,
    /// The server version from the last snapshot.
    pub version: Option<String>,
}

fn need_rank(k: NeedKind) -> u8 {
    match k {
        NeedKind::Guard => 0,
        NeedKind::Question => 1,
        NeedKind::Permission => 2,
        NeedKind::Waiting => 3,
        NeedKind::Unknown => 4,
    }
}

impl Console {
    pub fn apply(&mut self, ev: StateEvent) -> Changed {
        match ev {
            StateEvent::Snapshot(s) => {
                self.workers = s
                    .state
                    .workers
                    .into_iter()
                    .map(|w| (w.id.clone(), w))
                    .collect();
                self.links = s.state.links;
                self.cut = s.state.cut;
                self.needs = s.needs;
                self.queued = s.queued;
                self.steps = s.state.steps.unwrap_or_default();
                self.activity.clear();
                for a in s.state.activity {
                    self.push_activity(a);
                }
                self.version = s.version;
                Changed::All
            }
            StateEvent::Worker { worker } => {
                let id = worker.id.clone();
                if self.workers.get(&id) == Some(&worker) {
                    return Changed::None;
                }
                self.workers.insert(id.clone(), worker);
                Changed::Worker(id)
            }
            StateEvent::Removed { id } => {
                self.workers.shift_remove(&id);
                self.queued.remove(&id);
                self.steps.remove(&id);
                self.needs.retain(|n| n.id != id);
                Changed::Removed(id)
            }
            StateEvent::Links { links, cut } => {
                if self.links == links && self.cut == cut {
                    return Changed::None;
                }
                self.links = links;
                self.cut = cut;
                Changed::Links
            }
            StateEvent::Needs { needs } => {
                if self.needs == needs {
                    return Changed::None;
                }
                self.needs = needs;
                Changed::Needs
            }
            StateEvent::Pulse { from, to } => Changed::Pulse(from, to),
            StateEvent::Activity { item } => {
                self.push_activity(item);
                Changed::Activity
            }
            StateEvent::Queued { id, count } => {
                if self.queued.get(&id) == Some(&count) {
                    return Changed::None;
                }
                self.queued.insert(id.clone(), count);
                Changed::Worker(id)
            }
            StateEvent::Steps { id, track } => {
                if self.steps.get(&id) == Some(&track) {
                    return Changed::None;
                }
                self.steps.insert(id.clone(), track);
                Changed::Steps(id)
            }
            StateEvent::Host {
                id,
                state,
                latency_ms,
                last_error,
            } => {
                let h = HostState {
                    state,
                    latency_ms,
                    last_error,
                };
                if self.hosts.get(&id) == Some(&h) {
                    return Changed::None;
                }
                self.hosts.insert(id, h);
                Changed::Other
            }
            StateEvent::Unknown => Changed::Other,
        }
    }

    /// Add one line to the feed. The UI also adds its own lines (for example a failed request).
    pub fn push_activity(&mut self, a: Activity) {
        self.activity.push_back(a);
        while self.activity.len() > ACTIVITY_MAX {
            self.activity.pop_front();
        }
    }

    /// The needs in the order of the web panel: guard, question, permission, waiting.
    /// The sort is stable, so needs of one kind keep the server order.
    pub fn needs_sorted(&self) -> Vec<&Need> {
        let mut v: Vec<&Need> = self.needs.iter().collect();
        v.sort_by_key(|n| need_rank(n.kind));
        v
    }

    /// The needs of one worker.
    pub fn needs_of(&self, id: &str) -> usize {
        self.needs.iter().filter(|n| n.id == id).count()
    }
}
