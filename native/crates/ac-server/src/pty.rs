//! Port of `src/pty.ts`: one `tmux attach` for each worker, shared by all viewers.
//!
//! The hub runs the attach command in a pseudo-terminal. It sends the output to every sink.
//! A new viewer first gets the current screen. When the last viewer leaves, the hub stops the
//! attach. The tmux session keeps running.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ac_core::tmux::CaptureOpts;
use ac_core::workers::{Registry, session_name};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::error::TrySendError;

/// Clear the screen and move the cursor home.
const CLEAR: &str = "\x1b[2J\x1b[H";
/// The text a viewer gets when the attach ends.
const DETACHED: &str = "\r\n\x1b[2m[session detached]\x1b[0m\r\n";
/// The queue of one viewer, in messages (each output chunk is at most 8 KiB). A viewer with a
/// full queue is dropped: its stream ends, so it connects again and gets a fresh screen (review #7).
pub const VIEWER_QUEUE: usize = 512;

/// One message for a viewer. The server sends `Bytes` as a binary frame and `Text` as a text frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkMsg {
    /// Output of the terminal.
    Bytes(Vec<u8>),
    /// The screen snapshot and the detach notice.
    Text(String),
    /// Close the viewer.
    Close,
}

/// The identity of one subscribed sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SinkId(pub u64);

type Sinks = Vec<(SinkId, Sender<SinkMsg>)>;

struct Entry {
    sinks: Arc<Mutex<Sinks>>,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

impl Entry {
    /// Stop the attach and close the terminal.
    fn stop(&self) {
        let _ = self.killer.lock().unwrap().kill();
        self.master.lock().unwrap().take();
    }
}

struct Inner {
    reg: Registry,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    next: AtomicU64,
}

/// One tmux attach for each session, sent to every watching sink.
#[derive(Clone)]
pub struct PtyHub {
    i: Arc<Inner>,
}

impl PtyHub {
    pub fn new(reg: Registry) -> Self {
        PtyHub {
            i: Arc::new(Inner {
                reg,
                entries: Mutex::new(HashMap::new()),
                next: AtomicU64::new(1),
            }),
        }
    }

    /// True when an attach runs for the worker.
    pub fn active(&self, id: &str) -> bool {
        self.i.entries.lock().unwrap().contains_key(id)
    }

    /// Add a viewer. The first viewer starts the attach. A later viewer gets the current screen.
    /// Make `sink` with `tokio::sync::mpsc::channel(VIEWER_QUEUE)`. The bound limits the memory
    /// of a slow viewer.
    pub async fn subscribe(&self, id: &str, sink: Sender<SinkMsg>) -> SinkId {
        let sid = SinkId(self.i.next.fetch_add(1, Ordering::Relaxed));
        let entry = {
            // Keep lookup and insertion in one critical section. No await is needed
            // to create the attach and the exit thread waits for the same lock.
            let mut entries = self.i.entries.lock().unwrap();
            match entries.get(id) {
                Some(entry) => entry.clone(),
                None => {
                    if !sink.is_closed() {
                        self.start(&mut entries, id, sid, sink);
                    }
                    return sid;
                }
            }
        };
        // A late viewer: tmux does not redraw for it, so send the current screen.
        let snap = match self.i.reg.tmux_of(id) {
            Ok(t) => t
                .capture(
                    &session_name(id),
                    CaptureOpts {
                        escapes: true,
                        lines: None,
                    },
                )
                .await
                .unwrap_or_default(),
            Err(_) => String::new(),
        };
        // The viewer left, or the attach was replaced, while the snapshot loaded.
        let entries = self.i.entries.lock().unwrap();
        if !entries
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, &entry))
        {
            let _ = sink.try_send(SinkMsg::Close);
            return sid;
        }
        let mut sinks = entry.sinks.lock().unwrap();
        if sink
            .try_send(SinkMsg::Text(format!(
                "{CLEAR}{}",
                snap.replace('\n', "\r\n")
            )))
            .is_ok()
        {
            sinks.push((sid, sink));
        }
        sid
    }

    /// Start the attach for a worker with its first viewer.
    fn start(
        &self,
        entries: &mut HashMap<String, Arc<Entry>>,
        id: &str,
        sid: SinkId,
        sink: Sender<SinkMsg>,
    ) {
        let fail = |sink: &Sender<SinkMsg>| {
            let _ = sink.try_send(SinkMsg::Text(DETACHED.into()));
            let _ = sink.try_send(SinkMsg::Close);
        };
        // Resolve the command first: an unknown host fails here, before a terminal exists.
        let argv = match self.i.reg.tmux_of(id) {
            Ok(t) => t.attach_args(&session_name(id)),
            Err(_) => return fail(&sink),
        };
        let Some((prog, rest)) = argv.split_first() else {
            return fail(&sink);
        };
        let pair = match native_pty_system().openpty(PtySize {
            rows: 36,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(p) => p,
            Err(_) => return fail(&sink),
        };
        let mut cmd = CommandBuilder::new(prog);
        cmd.args(rest);
        cmd.env("TERM", "xterm-256color");
        cmd.env("TMUX", "");
        let mut child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(_) => return fail(&sink),
        };
        drop(pair.slave);
        let (Ok(mut reader), Ok(writer)) =
            (pair.master.try_clone_reader(), pair.master.take_writer())
        else {
            let _ = child.kill();
            return fail(&sink);
        };
        let sinks = Arc::new(Mutex::new(vec![(sid, sink)]));
        let entry = Arc::new(Entry {
            sinks: sinks.clone(),
            writer: Mutex::new(writer),
            master: Mutex::new(Some(pair.master)),
            killer: Mutex::new(child.clone_killer()),
        });
        entries.insert(id.to_string(), entry.clone());

        // Reader thread: read the terminal and send the bytes to every sink. A sink that is full
        // or closed leaves the list, so one slow viewer never blocks the others.
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let out = sinks.clone();
        let (reader_inner, reader_entry, reader_key) =
            (self.i.clone(), entry.clone(), id.to_string());
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let emptied = {
                    let mut list = out.lock().unwrap();
                    let before = list.len();
                    list.retain(
                        |(_, s)| match s.try_send(SinkMsg::Bytes(buf[..n].to_vec())) {
                            Ok(()) => true,
                            Err(TrySendError::Full(_) | TrySendError::Closed(_)) => false,
                        },
                    );
                    before > 0 && list.is_empty()
                };
                // The last viewer was dropped: stop the attach, as `unsubscribe` does.
                if emptied {
                    let mut map = reader_inner.entries.lock().unwrap();
                    if map
                        .get(&reader_key)
                        .is_some_and(|c| Arc::ptr_eq(c, &reader_entry))
                        && reader_entry.sinks.lock().unwrap().is_empty()
                    {
                        map.remove(&reader_key);
                        drop(map);
                        reader_entry.stop();
                    }
                }
            }
            let _ = done_tx.send(());
        });

        // Waiter thread: when the attach ends, tell and close the viewers.
        let inner = self.i.clone();
        let key = id.to_string();
        std::thread::spawn(move || {
            let _ = child.wait();
            // Let the reader send the last output. On Windows it ends only after the close below.
            if done_rx.recv_timeout(Duration::from_millis(300)).is_err() {
                entry.master.lock().unwrap().take();
            }
            {
                let mut map = inner.entries.lock().unwrap();
                if map.get(&key).is_some_and(|c| Arc::ptr_eq(c, &entry)) {
                    map.remove(&key);
                }
            }
            entry.master.lock().unwrap().take();
            // Close the viewers so the page reconnects (for example after a restart).
            let list: Sinks = std::mem::take(&mut *entry.sinks.lock().unwrap());
            for (_, s) in list {
                let _ = s.try_send(SinkMsg::Text(DETACHED.into()));
                let _ = s.try_send(SinkMsg::Close);
            }
        });
    }

    /// Remove a viewer. The last viewer to leave stops the attach. The session keeps running.
    pub fn unsubscribe(&self, id: &str, sink: SinkId) {
        let e = {
            let mut map = self.i.entries.lock().unwrap();
            let Some(e) = map.get(id).cloned() else {
                return;
            };
            let mut sinks = e.sinks.lock().unwrap();
            let before = sinks.len();
            sinks.retain(|(s, _)| *s != sink);
            if sinks.len() == before || !sinks.is_empty() {
                return;
            }
            drop(sinks);
            map.remove(id);
            e
        };
        e.stop();
    }

    /// Write input to the terminal of a worker.
    pub fn input(&self, id: &str, bytes: &[u8]) {
        let e = self.i.entries.lock().unwrap().get(id).cloned();
        if let Some(e) = e {
            let mut w = e.writer.lock().unwrap();
            let _ = w.write_all(bytes).and_then(|_| w.flush());
        }
    }

    /// Resize the terminal. The kernel sends SIGWINCH to the tmux client.
    pub fn resize(&self, id: &str, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 {
            return;
        }
        let e = self.i.entries.lock().unwrap().get(id).cloned();
        if let Some(e) = e
            && let Some(m) = e.master.lock().unwrap().as_ref()
        {
            let _ = m.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    /// Stop every attach.
    pub fn close_all(&self) {
        let all: Vec<Arc<Entry>> = {
            let mut map = self.i.entries.lock().unwrap();
            map.drain().map(|(_, e)| e).collect()
        };
        for e in all {
            e.stop();
        }
    }
}
