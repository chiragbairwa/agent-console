//! The in-process equivalent of the remote console client.

use std::collections::HashMap;
use std::sync::Arc;

use ac_client::{ClientEvent, Command, ConnState, Snapshot, StateEvent};
use ac_client::{steps as ui_steps, types as ui};
use ac_core::{steps as core_steps, types as core};
use ac_server::pty::{SinkId, SinkMsg};
use ac_server::routes::ServerHandle;
use async_channel::{Receiver, Sender};
use tokio::sync::{broadcast, mpsc};

pub type Transport = (Sender<Command>, Receiver<ClientEvent>);

/// Keep one set of channels for every view while Retry replaces the transport.
pub fn bridge(
    mut transport: Transport,
    runtime: &tokio::runtime::Handle,
) -> (Sender<Command>, Receiver<ClientEvent>, Sender<Transport>) {
    let (commands, inbound) = async_channel::unbounded();
    let (outbound, events) = async_channel::unbounded();
    let (switch, replacement) = async_channel::unbounded();
    runtime.spawn(async move {
        loop {
            tokio::select! {
                next = replacement.recv() => match next {
                    Ok(next) => transport = next,
                    Err(_) => break,
                },
                command = inbound.recv() => match command {
                    Ok(command) => {
                        let _ = transport.0.send(command).await;
                    }
                    Err(_) => break,
                },
                event = transport.1.recv(), if !transport.1.is_closed() || !transport.1.is_empty() => {
                    if let Ok(event) = event && outbound.send(event).await.is_err() {
                        break;
                    }
                },
            }
        }
    });
    (commands, events, switch)
}

pub fn start(
    server: Arc<ServerHandle>,
    runtime: &tokio::runtime::Handle,
) -> (Sender<Command>, Receiver<ClientEvent>) {
    let (commands, recv_commands) = async_channel::unbounded();
    let (send_events, events) = async_channel::unbounded();
    runtime.spawn(run(server, recv_commands, send_events));
    (commands, events)
}

async fn run(server: Arc<ServerHandle>, commands: Receiver<Command>, events: Sender<ClientEvent>) {
    let hub = server.local_terminals();
    let (term_ended, mut ended) = mpsc::unbounded_channel::<(String, SinkId)>();
    let mut terms = HashMap::new();
    let (snapshot, mut state, mut hosts) = server.local_events();
    if events
        .send(ClientEvent::Connection(ConnState::Up))
        .await
        .is_err()
        || events
            .send(ClientEvent::State(state_event(snapshot)))
            .await
            .is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            command = commands.recv() => {
                let Ok(command) = command else { break };
                match command {
                    Command::SubscribeTerm { id, cols, rows } => {
                        if terms.contains_key(&id) { continue; }
                        let (send, receive) = mpsc::channel(ac_server::pty::VIEWER_QUEUE);
                        let sink = hub.subscribe(&id, send).await;
                        if cols > 0 && rows > 0 { hub.resize(&id, cols, rows); }
                        let forward = tokio::spawn(forward_term(id.clone(), sink, receive, events.clone(), term_ended.clone()));
                        terms.insert(id, (sink, forward));
                    }
                    Command::UnsubscribeTerm { id } => {
                        if let Some((sink, forward)) = terms.remove(&id) {
                            forward.abort();
                            hub.unsubscribe(&id, sink);
                        }
                    }
                    Command::Input { id, bytes } => hub.input(&id, &bytes),
                    Command::Resize { id, cols, rows } => hub.resize(&id, cols, rows),
                    Command::Typing { id } => server.note_local_input(&id),
                    Command::Request { path, body, reply } => {
                        let server = server.clone();
                        tokio::spawn(async move {
                            let result = server.local_request(&path, body).await;
                            let _ = reply.send(result).await;
                        });
                    }
                    Command::Post { path, body } => {
                        let server = server.clone();
                        let events = events.clone();
                        tokio::spawn(async move {
                            if let Err(error) = server.local_request(&path, Some(body)).await {
                                let _ = events.send(ClientEvent::PostFailed { path, error }).await;
                            }
                        });
                    }
                }
            }
            Some((id, sink)) = ended.recv() => {
                if terms.get(&id).is_some_and(|(current, _)| *current == sink) {
                    terms.remove(&id);
                    hub.unsubscribe(&id, sink);
                    if events.send(ClientEvent::TermClosed { id }).await.is_err() { break; }
                }
            }
            event = recv_event(&mut state, &mut hosts) => {
                match event {
                    Ok(event) => {
                        if events.send(ClientEvent::State(state_event(event))).await.is_err() { break; }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        for (id, (sink, forward)) in terms.drain() {
                            forward.abort();
                            hub.unsubscribe(&id, sink);
                        }
                        let (snapshot, next_state, next_hosts) = server.local_events();
                        state = next_state;
                        hosts = next_hosts;
                        if events.send(ClientEvent::State(state_event(snapshot))).await.is_err() { break; }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    for (id, (sink, forward)) in terms {
        forward.abort();
        hub.unsubscribe(&id, sink);
    }
}

async fn recv_event(
    state: &mut broadcast::Receiver<core::StateEvent>,
    hosts: &mut broadcast::Receiver<core::StateEvent>,
) -> Result<core::StateEvent, broadcast::error::RecvError> {
    tokio::select! {
        event = state.recv() => event,
        event = hosts.recv() => event,
    }
}

async fn forward_term(
    id: String,
    sink: SinkId,
    mut source: mpsc::Receiver<SinkMsg>,
    events: Sender<ClientEvent>,
    ended: mpsc::UnboundedSender<(String, SinkId)>,
) {
    while let Some(message) = source.recv().await {
        let bytes = match message {
            SinkMsg::Bytes(bytes) => bytes,
            SinkMsg::Text(text) => text.into_bytes(),
            SinkMsg::Close => break,
        };
        if events
            .send(ClientEvent::Term {
                id: id.clone(),
                bytes,
            })
            .await
            .is_err()
        {
            break;
        }
    }
    let _ = ended.send((id, sink));
}

fn worker(w: core::Worker) -> ui::Worker {
    ui::Worker {
        id: w.id,
        name: w.name,
        role: match w.role {
            core::Role::Advisor => ui::Role::Advisor,
            core::Role::Reviewer => ui::Role::Reviewer,
            core::Role::Worker => ui::Role::Worker,
        },
        cwd: w.cwd,
        repo: w.repo,
        branch: w.branch,
        worktree: w.worktree,
        agent: w.agent,
        session_id: w.session_id,
        last_sessions: w.last_sessions.map(|m| m.into_iter().collect()),
        options: w.options.map(|m| m.into_iter().collect()),
        status: match w.status {
            core::Status::Running => ui::Status::Running,
            core::Status::NeedsYou => ui::Status::NeedsYou,
            core::Status::Waiting => ui::Status::Waiting,
            core::Status::Done => ui::Status::Done,
            core::Status::Idle => ui::Status::Idle,
            core::Status::Stopped => ui::Status::Stopped,
        },
        task: w.task,
        x: w.x,
        y: w.y,
        last_user_input_at: w.last_user_input_at,
        w: w.w,
        h: w.h,
        kind: w.kind.map(|kind| {
            match kind {
                core::Kind::Tmux => "tmux",
                core::Kind::Linked => "linked",
                core::Kind::Shell => "shell",
            }
            .into()
        }),
        pid: w.pid,
        host: w.host,
    }
}

fn need(n: core::Need) -> ui::Need {
    ui::Need {
        nid: n.nid,
        id: n.id,
        kind: match n.kind {
            core::NeedKind::Guard => ui::NeedKind::Guard,
            core::NeedKind::Permission => ui::NeedKind::Permission,
            core::NeedKind::Waiting => ui::NeedKind::Waiting,
            core::NeedKind::Question => ui::NeedKind::Question,
        },
        text: n.text,
        created_at: n.created_at,
    }
}

fn link(l: core::Link) -> ui::Link {
    ui::Link {
        a: l.a,
        b: l.b,
        by: match l.by {
            core::By::Advisor => "advisor",
            core::By::You => "you",
        }
        .into(),
    }
}

fn activity(a: core::Activity) -> ui::Activity {
    ui::Activity {
        at: a.at,
        text: a.text,
    }
}

fn call(t: core_steps::ToolCall) -> ui_steps::ToolCall {
    ui_steps::ToolCall {
        at: t.at,
        tool: t.tool,
        detail: t.detail,
        end: t.end,
    }
}

fn track(t: core_steps::StepTrack) -> ui_steps::Track {
    ui_steps::Track {
        source: match t.source {
            core_steps::Source::Chat => ui_steps::Source::Chat,
            core_steps::Source::Todo => ui_steps::Source::Todo,
            core_steps::Source::Prompt => ui_steps::Source::Prompt,
        },
        steps: t
            .steps
            .into_iter()
            .map(|s| ui_steps::Step {
                key: s.key,
                text: s.text,
                active: s.active,
                note: s.note.filter(|n| !n.is_empty()),
                status: match s.status {
                    core_steps::StepStatus::Pending => ui_steps::StepStatus::Pending,
                    core_steps::StepStatus::InProgress => ui_steps::StepStatus::InProgress,
                    core_steps::StepStatus::Completed => ui_steps::StepStatus::Completed,
                },
                started_at: s.started_at,
                ended_at: s.ended_at,
                tools: s.tools.into_iter().map(call).collect(),
            })
            .collect(),
        loose: t.loose.into_iter().map(call).collect(),
    }
}

fn state_event(event: core::StateEvent) -> StateEvent {
    match event {
        core::StateEvent::Snapshot {
            state,
            needs,
            queued,
            version,
        } => StateEvent::Snapshot(Snapshot {
            state: ui::State {
                workers: state.workers.into_iter().map(worker).collect(),
                links: state.links.into_iter().map(link).collect(),
                cut: state.cut,
                activity: state.activity.into_iter().map(activity).collect(),
                steps: state
                    .steps
                    .map(|m| m.into_iter().map(|(id, s)| (id, track(s))).collect()),
            },
            needs: needs.into_iter().map(need).collect(),
            queued: queued.into_iter().collect(),
            version,
        }),
        core::StateEvent::Worker { worker: w } => StateEvent::Worker { worker: worker(w) },
        core::StateEvent::Removed { id } => StateEvent::Removed { id },
        core::StateEvent::Links { links, cut } => StateEvent::Links {
            links: links.into_iter().map(link).collect(),
            cut,
        },
        core::StateEvent::Needs { needs } => StateEvent::Needs {
            needs: needs.into_iter().map(need).collect(),
        },
        core::StateEvent::Pulse { from, to } => StateEvent::Pulse { from, to },
        core::StateEvent::Activity { item } => StateEvent::Activity {
            item: activity(item),
        },
        core::StateEvent::Queued { id, count } => StateEvent::Queued { id, count },
        core::StateEvent::Steps { id, track: s } => StateEvent::Steps {
            id,
            track: track(s),
        },
        core::StateEvent::Host {
            id,
            state,
            latency_ms,
            last_error,
        } => StateEvent::Host {
            id,
            state: match state {
                core::LinkState::Down => "down",
                core::LinkState::Connecting => "connecting",
                core::LinkState::Up => "up",
                core::LinkState::Error => "error",
            }
            .into(),
            latency_ms: latency_ms.and_then(|ms| u32::try_from(ms).ok()),
            last_error,
        },
    }
}
