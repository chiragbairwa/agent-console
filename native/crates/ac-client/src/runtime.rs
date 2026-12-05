//! One background thread with a tokio runtime. It keeps the `/ws/state` socket
//! open, opens one `/ws/term/<id>` socket for each subscribed terminal, and
//! sends `ClientEvent`s to the UI through a channel.

use std::collections::HashMap;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::config::Endpoint;
use crate::rest::Rest;
use crate::types::StateEvent;

/// The wait between two connect tries while the server is down.
pub const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnState {
    Up,
    Reconnecting,
}

/// A snapshot is large, but it arrives once for each connect, so it is not boxed.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum ClientEvent {
    State(StateEvent),
    Term {
        id: String,
        bytes: Vec<u8>,
    },
    TermClosed {
        id: String,
    },
    Connection(ConnState),
    /// A POST failed. The text is for the activity line.
    PostFailed {
        path: String,
        error: String,
    },
}

#[derive(Clone, Debug)]
pub enum Command {
    /// Open the terminal socket of a worker. `cols` 0 sends no resize.
    SubscribeTerm {
        id: String,
        cols: u16,
        rows: u16,
    },
    UnsubscribeTerm {
        id: String,
    },
    Input {
        id: String,
        bytes: Vec<u8>,
    },
    Resize {
        id: String,
        cols: u16,
        rows: u16,
    },
    Typing {
        id: String,
    },
    Post {
        path: String,
        body: serde_json::Value,
    },
    /// A request whose answer the UI needs (dialogs). `body` None = GET, else POST.
    /// The reply is the JSON answer, or the error text (it has the server's JSON
    /// error message when there is one).
    Request {
        path: String,
        body: Option<serde_json::Value>,
        reply: Sender<Result<serde_json::Value, String>>,
    },
}

/// Start the client thread.
pub fn start(ep: Endpoint) -> (Sender<Command>, Receiver<ClientEvent>) {
    let (cmd_tx, cmd_rx) = async_channel::unbounded::<Command>();
    let (ev_tx, ev_rx) = async_channel::unbounded::<ClientEvent>();
    std::thread::Builder::new()
        .name("ac-client".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("build the tokio runtime");
            rt.block_on(run(ep, cmd_rx, ev_tx));
        })
        .expect("start the client thread");
    (cmd_tx, ev_rx)
}

fn request(
    ep: &Endpoint,
    path: &str,
) -> tokio_tungstenite::tungstenite::handshake::client::Request {
    let mut req = ep
        .ws_url(path)
        .into_client_request()
        .expect("a valid WebSocket URL");
    req.headers_mut().insert(
        "x-ac-token",
        ep.token.parse().expect("a valid token header"),
    );
    req
}

async fn run(ep: Endpoint, cmds: Receiver<Command>, events: Sender<ClientEvent>) {
    let state_task = tokio::spawn(state_loop(ep.clone(), events.clone()));
    let rest = Rest::new(ep.clone());
    let mut terms: HashMap<String, mpsc::UnboundedSender<Message>> = HashMap::new();
    while let Ok(cmd) = cmds.recv().await {
        terms.retain(|_, tx| !tx.is_closed());
        match cmd {
            Command::SubscribeTerm { id, cols, rows } => {
                if terms.contains_key(&id) {
                    continue;
                }
                let (tx, rx) = mpsc::unbounded_channel();
                // cols 0 = keep the PTY size (a box without a saved size sends no resize).
                if cols > 0 && rows > 0 {
                    let _ = tx.send(resize_msg(cols, rows));
                }
                terms.insert(id.clone(), tx);
                tokio::spawn(term_loop(ep.clone(), id, rx, events.clone()));
            }
            Command::UnsubscribeTerm { id } => {
                if let Some(tx) = terms.remove(&id) {
                    let _ = tx.send(Message::Close(None));
                }
            }
            Command::Input { id, bytes } => send(&terms, &id, Message::Binary(bytes)),
            Command::Resize { id, cols, rows } => send(&terms, &id, resize_msg(cols, rows)),
            Command::Typing { id } => send(&terms, &id, Message::Text(r#"{"typing":1}"#.into())),
            Command::Request { path, body, reply } => {
                let rest = rest.clone();
                tokio::spawn(async move {
                    let r = match body {
                        None => rest.get(&path).await,
                        Some(b) => rest.post(&path, b).await,
                    };
                    let _ = reply.send(r.map_err(|e| e.to_string())).await;
                });
            }
            Command::Post { path, body } => {
                let rest = rest.clone();
                let events = events.clone();
                tokio::spawn(async move {
                    if let Err(e) = rest.post(&path, body).await {
                        let _ = events
                            .send(ClientEvent::PostFailed {
                                path,
                                error: e.to_string(),
                            })
                            .await;
                    }
                });
            }
        }
    }
    state_task.abort();
    // The UI dropped its sender: close every terminal socket.
    for tx in terms.values() {
        let _ = tx.send(Message::Close(None));
    }
}

fn send(terms: &HashMap<String, mpsc::UnboundedSender<Message>>, id: &str, m: Message) {
    if let Some(tx) = terms.get(id) {
        let _ = tx.send(m);
    }
}

pub fn resize_msg(cols: u16, rows: u16) -> Message {
    Message::Text(format!(r#"{{"resize":[{cols},{rows}]}}"#))
}

async fn state_loop(ep: Endpoint, events: Sender<ClientEvent>) {
    let mut down_sent = false;
    loop {
        if events.is_closed() {
            return;
        }
        if let Ok((ws, _)) = tokio_tungstenite::connect_async(request(&ep, "/ws/state")).await {
            down_sent = false;
            if events
                .send(ClientEvent::Connection(ConnState::Up))
                .await
                .is_err()
            {
                return;
            }
            let (_, mut read) = ws.split();
            while let Some(Ok(msg)) = read.next().await {
                let text = match msg {
                    Message::Text(t) => t.to_string(),
                    Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                if let Ok(ev) = serde_json::from_str::<StateEvent>(&text)
                    && events.send(ClientEvent::State(ev)).await.is_err()
                {
                    return;
                }
            }
        }
        // Report Reconnecting once after each Up (and once at the first failed start).
        if !down_sent {
            down_sent = true;
            if events
                .send(ClientEvent::Connection(ConnState::Reconnecting))
                .await
                .is_err()
            {
                return;
            }
        }
        tokio::time::sleep(RETRY).await;
    }
}

async fn term_loop(
    ep: Endpoint,
    id: String,
    mut out: mpsc::UnboundedReceiver<Message>,
    events: Sender<ClientEvent>,
) {
    let Ok((ws, _)) =
        tokio_tungstenite::connect_async(request(&ep, &format!("/ws/term/{id}"))).await
    else {
        closed(&id, &out, &events).await;
        return;
    };
    let (mut write, mut read) = ws.split();
    loop {
        tokio::select! {
            m = out.recv() => match m {
                Some(Message::Close(f)) => {
                    let _ = write.send(Message::Close(f)).await;
                    break;
                }
                Some(m) => {
                    if write.send(m).await.is_err() {
                        break;
                    }
                }
                None => {
                    let _ = write.send(Message::Close(None)).await;
                    break;
                }
            },
            m = read.next() => match m {
                Some(Ok(Message::Binary(b))) => { if events.send(ClientEvent::Term { id: id.clone(), bytes: b.to_vec() }).await.is_err() { break; } }
                Some(Ok(Message::Text(t))) => { if events.send(ClientEvent::Term { id: id.clone(), bytes: t.as_bytes().to_vec() }).await.is_err() { break; } }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    closed(&id, &out, &events).await;
}

/// Send `TermClosed` only when the server or the network ended the socket.
/// After an Unsubscribe the runtime drops the sender, so `out` is closed: then a
/// newer subscription of the same id may run, and a `TermClosed` would be stale.
async fn closed(id: &str, out: &mpsc::UnboundedReceiver<Message>, events: &Sender<ClientEvent>) {
    if !out.is_closed() {
        let _ = events
            .send(ClientEvent::TermClosed { id: id.to_string() })
            .await;
    }
}
