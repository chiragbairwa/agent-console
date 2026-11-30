//! Port of `src/hostpool.ts`: all host links, the reconnect loop, and the tmux of each host.
//!
//! The TS `HostPool` is an `EventTarget`. Here a listener list does the same job:
//! each 'state' event goes to the listeners at once, in the same call.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Result, bail};

use crate::hosts::is_local;
use crate::ssh::{BoxFut, Every, HostLink, LinkOpts, Spawner};
use crate::tmux::{TmuxApi, remote_tmux};
use crate::types::{Host, LinkState};

/// Wait times before each reconnect try. The last value repeats.
pub const BACKOFF_MS: [u64; 4] = [2000, 5000, 15000, 30000];

/// A wait of the reconnect loop. Tests inject one.
pub type SleepFn = Arc<dyn Fn(u64) -> BoxFut<'static, ()> + Send + Sync>;

/// The options of a pool.
#[derive(Clone)]
pub struct PoolOpts {
    pub console_port: u16,
    pub sock_dir: String,
    pub spawn: Option<Spawner>,
    pub sleep: Option<SleepFn>,
    pub every: Option<Every>,
    pub watch_ms: Option<u64>,
}

impl PoolOpts {
    pub fn new(console_port: u16, sock_dir: impl Into<String>) -> Self {
        PoolOpts {
            console_port,
            sock_dir: sock_dir.into(),
            spawn: None,
            sleep: None,
            every: None,
            watch_ms: None,
        }
    }
}

/// The 'state' event of the pool. `profile` is true when only the profile of the host changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolEvent {
    pub id: String,
    pub profile: bool,
}

pub type PoolListener = Arc<dyn Fn(&PoolEvent) + Send + Sync>;

struct Entry {
    link: HostLink,
    /// A new number for each link. Two links of the same host id have different numbers.
    serial: u64,
}

#[derive(Default)]
struct St {
    links: Vec<Entry>,
    looping: HashSet<u64>,
    next_serial: u64,
    listeners: Vec<PoolListener>,
}

struct Inner {
    o: PoolOpts,
    sleep: SleepFn,
    st: Mutex<St>,
}

/// All host links. A clone is another handle to the same pool.
#[derive(Clone)]
pub struct HostPool {
    i: Arc<Inner>,
}

/// True when the profile fields that the ssh master uses are the same.
fn same_link_keys(a: &Host, b: &Host) -> bool {
    a.ssh == b.ssh
        && a.port == b.port
        && a.identity_file == b.identity_file
        && a.jump == b.jump
        && a.tunnel_port == b.tunnel_port
}

impl HostPool {
    pub fn new(hosts: Vec<Host>, o: PoolOpts) -> Self {
        let sleep = o.sleep.clone().unwrap_or_else(|| {
            Arc::new(|ms| Box::pin(tokio::time::sleep(Duration::from_millis(ms))))
        });
        let pool = HostPool {
            i: Arc::new(Inner {
                o,
                sleep,
                st: Mutex::new(St::default()),
            }),
        };
        for h in hosts {
            pool.add(h);
        }
        pool
    }

    fn st(&self) -> MutexGuard<'_, St> {
        self.i.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Add a listener of the 'state' event.
    pub fn on_state(&self, f: PoolListener) {
        self.st().listeners.push(f);
    }

    fn dispatch(&self, ev: PoolEvent) {
        let ls = self.st().listeners.clone();
        for l in ls {
            l(&ev);
        }
    }

    fn add(&self, h: Host) {
        let id = h.id.clone();
        let link = HostLink::new(
            h,
            LinkOpts {
                console_port: self.i.o.console_port,
                sock_dir: self.i.o.sock_dir.clone(),
                spawn: self.i.o.spawn.clone(),
                now: None,
                timeout_ms: None,
                every: self.i.o.every.clone(),
                watch_ms: self.i.o.watch_ms,
            },
        );
        let serial = {
            let mut g = self.st();
            let s = g.next_serial;
            g.next_serial += 1;
            g.links.push(Entry {
                link: link.clone(),
                serial: s,
            });
            s
        };
        // The listener holds a weak handle: the link must not keep the pool alive.
        let weak = Arc::downgrade(&self.i);
        link.on_state(Arc::new(move |_| {
            if let Some(i) = weak.upgrade() {
                let pool = HostPool { i };
                pool.dispatch(PoolEvent {
                    id: id.clone(),
                    profile: false,
                });
                pool.maybe_reconnect(serial);
            }
        }));
    }

    /// True when the link is still in the pool, wants a reconnect, and is down or in error.
    fn wanted(&self, serial: u64, link: &HostLink) -> bool {
        let here = self.st().links.iter().any(|e| e.serial == serial);
        here && link.host().reconnect == Some(true)
            && !link.want_down()
            && matches!(link.state(), LinkState::Error | LinkState::Down)
    }

    fn maybe_reconnect(&self, serial: u64) {
        let link = {
            let g = self.st();
            let Some(link) = g
                .links
                .iter()
                .find(|e| e.serial == serial)
                .map(|e| e.link.clone())
            else {
                return;
            };
            if g.looping.contains(&serial) {
                return;
            }
            drop(g);
            if !self.wanted(serial, &link) {
                return;
            }
            link
        };
        if !self.st().looping.insert(serial) {
            return;
        }
        let pool = self.clone();
        let run = async move {
            let mut i = 0usize;
            while pool.wanted(serial, &link) {
                (pool.i.sleep)(BACKOFF_MS[i.min(BACKOFF_MS.len() - 1)]).await;
                i += 1;
                if !pool.wanted(serial, &link) {
                    break;
                }
                link.connect().await;
                if link.state() == LinkState::Up {
                    i = 0;
                }
            }
            pool.st().looping.remove(&serial);
        };
        // Ruling: without a Tokio runtime there is no loop. The pool needs one to reconnect.
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                h.spawn(run);
            }
            Err(_) => {
                self.st().looping.remove(&serial);
            }
        }
    }

    /// The link of a host. Fails for an unknown id.
    pub fn link(&self, id: &str) -> Result<HostLink> {
        Ok(self.entry(id)?.1)
    }

    /// The link and its serial number. A replaced link has a new number.
    pub fn entry(&self, id: &str) -> Result<(u64, HostLink)> {
        match self
            .st()
            .links
            .iter()
            .find(|e| e.link.host().id == id)
            .map(|e| (e.serial, e.link.clone()))
        {
            Some(x) => Ok(x),
            None => bail!("unknown host {id}"),
        }
    }

    /// The serial number of the link of a host.
    pub fn serial(&self, id: &str) -> Result<u64> {
        Ok(self.entry(id)?.0)
    }

    pub fn all(&self) -> Vec<HostLink> {
        self.st().links.iter().map(|e| e.link.clone()).collect()
    }

    /// Add new hosts, disconnect removed ones, and apply changed ones.
    /// A change of a cosmetic field (name, colour, notes, roots …) keeps the link.
    /// A change of a connection field replaces the link. When the old link was up, the new one connects.
    /// The future ends when those connects end.
    pub async fn set(&self, hosts: Vec<Host>) {
        let ids: HashSet<&str> = hosts.iter().map(|h| h.id.as_str()).collect();
        let removed: Vec<HostLink> = {
            let mut g = self.st();
            let mut gone = vec![];
            g.links.retain(|e| {
                if ids.contains(e.link.host().id.as_str()) {
                    true
                } else {
                    gone.push(e.link.clone());
                    false
                }
            });
            gone
        };
        for l in removed {
            tokio::spawn(async move { l.disconnect().await });
        }
        let mut waits = vec![];
        for h in hosts {
            let Ok((_, old)) = self.entry(&h.id) else {
                self.add(h);
                continue;
            };
            let old_host = old.host();
            if old_host == h {
                continue;
            }
            if same_link_keys(&old_host, &h) {
                old.set_host(h.clone());
                self.dispatch(PoolEvent {
                    id: h.id,
                    profile: true,
                });
                continue;
            }
            let was_up = matches!(old.state(), LinkState::Up | LinkState::Connecting);
            self.st().links.retain(|e| e.link.host().id != h.id);
            let gone = tokio::spawn(async move { old.disconnect().await });
            let connect = was_up || h.auto_connect == Some(true);
            let id = h.id.clone();
            self.add(h);
            let (fresh_serial, fresh) = self.entry(&id).expect("just added");
            if connect {
                let pool = self.clone();
                waits.push(tokio::spawn(async move {
                    let _ = gone.await;
                    // A newer set() may have replaced the link again. Then this connect is not wanted.
                    if pool.serial(&id).ok() == Some(fresh_serial) {
                        fresh.connect().await;
                    }
                }));
            }
        }
        for w in waits {
            let _ = w.await;
        }
    }

    /// Connect every host with `autoConnect`, all at the same time.
    pub async fn connect_auto(&self) {
        let tasks: Vec<_> = self
            .all()
            .into_iter()
            .filter(|l| l.host().auto_connect == Some(true))
            .map(|l| tokio::spawn(async move { l.connect().await }))
            .collect();
        for t in tasks {
            let _ = t.await;
        }
    }
}

/// The tmux for a host. No host, or 'local', is the local tmux. A remote tmux is made once for each link.
#[derive(Clone)]
pub struct TmuxPool {
    pub local: Arc<dyn TmuxApi>,
    hosts: HostPool,
    remote: Arc<Mutex<HashMap<u64, Arc<dyn TmuxApi>>>>,
}

impl TmuxPool {
    pub fn new(local: Arc<dyn TmuxApi>, hosts: HostPool) -> Self {
        TmuxPool {
            local,
            hosts,
            remote: Default::default(),
        }
    }

    /// The tmux of a host. Fails for an unknown host id.
    pub fn of(&self, host: Option<&str>) -> Result<Arc<dyn TmuxApi>> {
        if is_local(host) {
            return Ok(self.local.clone());
        }
        let (serial, link) = self.hosts.entry(host.unwrap_or_default())?;
        let mut g = self.remote.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = g.get(&serial) {
            return Ok(t.clone());
        }
        let t: Arc<dyn TmuxApi> = Arc::new(remote_tmux(&link, &self.local.socket()));
        g.insert(serial, t.clone());
        Ok(t)
    }
}
