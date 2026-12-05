//! Which tile terminals stream. Only tiles on screen have a terminal socket.
//! A tile that leaves the screen keeps its socket for `HIDE_AFTER`, so a short
//! pan does not reconnect it. Linked cards never stream (the caller leaves them out).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const HIDE_AFTER: Duration = Duration::from_secs(2);
/// The wait before a closed tile socket tries again (as `BoxTerm.attach` in web/term.ts).
pub const RETRY_AFTER: Duration = Duration::from_secs(2);

#[derive(Default, Debug)]
pub struct Visibility {
    /// Subscribed ids, with the last time each was on screen.
    last_seen: HashMap<String, Instant>,
    /// Ids whose socket closed, with the time of the next try.
    retry_at: HashMap<String, Instant>,
}

impl Visibility {
    /// Give the ids on screen now. Returns (subscribe, unsubscribe).
    pub fn update(
        &mut self,
        visible: &HashSet<String>,
        now: Instant,
    ) -> (Vec<String>, Vec<String>) {
        let mut sub = Vec::new();
        for id in visible {
            if self.retry_at.get(id).is_some_and(|t| now < *t) {
                continue;
            }
            self.retry_at.remove(id);
            if self.last_seen.insert(id.clone(), now).is_none() {
                sub.push(id.clone());
            }
        }
        let unsub: Vec<String> = self
            .last_seen
            .iter()
            .filter(|(id, t)| !visible.contains(*id) && now.duration_since(**t) >= HIDE_AFTER)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &unsub {
            self.last_seen.remove(id);
        }
        (sub, unsub)
    }

    /// The next time an offscreen or retrying tile needs attention.
    pub fn next_deadline(&self, visible: &HashSet<String>) -> Option<Instant> {
        self.last_seen
            .iter()
            .filter(|(id, _)| !visible.contains(*id))
            .map(|(_, last)| *last + HIDE_AFTER)
            .chain(
                self.retry_at
                    .iter()
                    .filter(|(id, _)| visible.contains(*id))
                    .map(|(_, retry)| *retry),
            )
            .min()
    }

    pub fn drain(&mut self) -> Vec<String> {
        self.retry_at.clear();
        self.last_seen.drain().map(|(id, _)| id).collect()
    }

    /// The server closed the socket of a tile. It tries again after `RETRY_AFTER`.
    pub fn closed(&mut self, id: &str, now: Instant) {
        self.last_seen.remove(id);
        self.retry_at.insert(id.to_string(), now + RETRY_AFTER);
    }

    /// A worker was removed. True when it had a subscription.
    pub fn remove(&mut self, id: &str) -> bool {
        self.retry_at.remove(id);
        self.last_seen.remove(id).is_some()
    }

    pub fn is_subscribed(&self, id: &str) -> bool {
        self.last_seen.contains_key(id)
    }

    /// The server restarted: all sockets are gone. The next update subscribes again.
    pub fn reset(&mut self) {
        self.last_seen.clear();
        self.retry_at.clear();
    }
}
