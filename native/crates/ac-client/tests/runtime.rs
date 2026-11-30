//! Runtime tests against a small fake WebSocket server (no Bun, no tmux).
// The handshake callback type comes from tungstenite; its error type is large.
#![allow(clippy::result_large_err)]

use std::net::TcpListener as StdListener;
use std::time::{Duration, Instant};

use ac_client::{ClientEvent, Command, ConnState, Endpoint, start};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

/// Start a fake server. `/ws/term/bye` closes at once; other term paths send "hi" and stay open.
/// `/ws/state` sends an empty snapshot and stays open.
fn fake_server() -> u16 {
    let std = StdListener::bind("127.0.0.1:0").unwrap();
    let port = std.local_addr().unwrap().port();
    std.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let l = tokio::net::TcpListener::from_std(std).unwrap();
            loop {
                let (s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut path = String::new();
                    let cb = |req: &Request, resp: Response| {
                        path = req.uri().path().to_string();
                        Ok(resp)
                    };
                    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(s, cb).await else {
                        return;
                    };
                    if path == "/ws/state" {
                        let _ = ws
                            .send(Message::Text(
                                r#"{"t":"snapshot","state":{},"needs":[],"queued":{}}"#.into(),
                            ))
                            .await;
                    } else if path == "/ws/term/bye" {
                        let _ = ws.close(None).await;
                        return;
                    } else {
                        let _ = ws.send(Message::Binary(b"hi".to_vec())).await;
                    }
                    while let Some(Ok(m)) = ws.next().await {
                        if m.is_close() {
                            break;
                        }
                    }
                });
            }
        });
    });
    port
}

fn ep(port: u16) -> Endpoint {
    Endpoint {
        base: format!("http://127.0.0.1:{port}"),
        token: "t".into(),
    }
}

/// All events within `d`.
fn collect(rx: &async_channel::Receiver<ClientEvent>, d: Duration) -> Vec<ClientEvent> {
    let end = Instant::now() + d;
    let mut out = Vec::new();
    while Instant::now() < end {
        match rx.try_recv() {
            Ok(e) => out.push(e),
            Err(async_channel::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(_) => break,
        }
    }
    out
}

#[test]
fn resubscribe_gets_no_stale_term_closed() {
    let (tx, rx) = start(ep(fake_server()));
    let sub = || Command::SubscribeTerm {
        id: "w1".into(),
        cols: 80,
        rows: 24,
    };
    tx.send_blocking(sub()).unwrap();
    tx.send_blocking(Command::UnsubscribeTerm { id: "w1".into() })
        .unwrap();
    tx.send_blocking(sub()).unwrap();
    let evs = collect(&rx, Duration::from_millis(1500));
    assert!(
        !evs.iter()
            .any(|e| matches!(e, ClientEvent::TermClosed { id } if id == "w1")),
        "stale TermClosed after resubscribe: {evs:?}"
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, ClientEvent::Term { id, .. } if id == "w1"))
    );
}

#[test]
fn server_close_gives_term_closed() {
    let (tx, rx) = start(ep(fake_server()));
    tx.send_blocking(Command::SubscribeTerm {
        id: "bye".into(),
        cols: 80,
        rows: 24,
    })
    .unwrap();
    let evs = collect(&rx, Duration::from_millis(1500));
    assert!(
        evs.iter()
            .any(|e| matches!(e, ClientEvent::TermClosed { id } if id == "bye"))
    );
}

#[test]
fn reconnecting_is_sent_once_while_down() {
    // A port with no server: the client tries every 2 s.
    let port = StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (_tx, rx) = start(ep(port));
    let evs = collect(&rx, Duration::from_millis(4500));
    let n = evs
        .iter()
        .filter(|e| matches!(e, ClientEvent::Connection(ConnState::Reconnecting)))
        .count();
    assert_eq!(n, 1, "{evs:?}");
}
