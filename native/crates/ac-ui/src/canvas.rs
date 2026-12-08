//! `ConsoleApp`: the main window. A top bar, then the canvas with one box for
//! each worker. The same rules as `web/app.ts` and `web/canvas.ts`:
//! drag a title bar to move a box, drag the grip to resize it, drag the
//! background to pan, the wheel zooms at the pointer (Ctrl + wheel over a
//! terminal), double-click a title bar to open focus mode.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use ac_client::model::{Changed, Console};
use ac_client::{ClientEvent, Command, ConnState, Endpoint, NeedKind, Worker};
use ac_term::TermGrid;
use async_channel::Sender;
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, ScrollDelta,
    ScrollEvent, SharedString, Window, WindowAppearance, canvas, div, point, prelude::*, px,
};

use crate::add_worker::{AddWorker, AddWorkerEvent};
use crate::camera::{Box2, Camera, Pt};
use crate::dialogs::{
    self, DialogEvent, HostChoice, ImportDialog, SeatKind, SeatPicker, SendToHostDialog,
};
use crate::files_view::{self, FilesEvent, FilesView, ViewerWorker};
use crate::flow;
use crate::hosts_ui::{self, HostsDialog, HostsEvent};
use crate::input::{InputEvent, TextInput};
use crate::kpis;
use crate::lanes::{self, Lane, LaneView, LaneWorker};
use crate::links::{self, Curve, WireStyle};
use crate::menus::{self, Action};
use crate::needs::{self, NeedAction};
use crate::restore::{self, FileStore, SavedCanvas, Store};
use crate::sendbox;
use crate::term_view::{Fit, TermView, cell_width, line_height};
use crate::theme::{self, Theme, ThemeMode};
use crate::tiles::Visibility;
use crate::toolbar::{self, ToolbarState, ViewMode};

/// The terminal size of a box with no saved size (`BASE` in web/term.ts).
pub const BASE: (u16, u16) = (120, 36);
/// The font size of a tile terminal.
pub const TILE_FONT: f32 = 8.;
pub const TILE_SCROLLBACK: usize = 100;
/// The title bar height of a box, in world pixels.
pub const HEAD_H: f32 = 30.;
/// The margin around the tile terminal, in world pixels.
pub const TILE_MARGIN: f32 = 8.;
/// The top bar height, in screen pixels.
pub const TOP_H: f32 = 40.;
/// The command bar height, in screen pixels.
pub const CMD_H: f32 = 44.;
/// The side panel width, in screen pixels.
pub const ASIDE_W: f32 = 300.;
/// The height of the Activity list in the side panel. The list scrolls inside it.
const ACTIVITY_H: f32 = 260.;

/// The world size of a box with no saved size: the BASE terminal at the tile font.
pub fn default_box(cell_w: f32) -> (f32, f32) {
    let w = BASE.0 as f32 * cell_w + TILE_MARGIN * 2. + 8.;
    let h = HEAD_H + BASE.1 as f32 * line_height(TILE_FONT) + TILE_MARGIN + 8.;
    (w.round(), h.round())
}

/// The terminal size that fits a box of world size `w` x `h`.
pub fn tile_grid(w: f32, h: f32, cell_w: f32) -> (u16, u16) {
    let cols = ((w - TILE_MARGIN * 2. - 8.) / cell_w).floor().max(10.) as u16;
    let rows = ((h - HEAD_H - TILE_MARGIN - 8.) / line_height(TILE_FONT))
        .floor()
        .max(3.) as u16;
    (cols, rows)
}

enum Drag {
    Move {
        id: String,
        start: Pt,
        orig: Pt,
        moved: bool,
    },
    Resize {
        id: String,
        start: Pt,
        orig: (f32, f32),
        moved: bool,
    },
    Pan {
        start: Pt,
        orig: Camera,
    },
    /// A drag from the port of a box. `to` is the pointer, in canvas pixels.
    Connect {
        from: String,
        to: Pt,
    },
}

/// The Activity line of a failed request: "Error: <error field>", else the status, else the text.
pub fn error_line(error: &str) -> String {
    // A REST error is "POST <path>: <status> <body>". The body is JSON.
    if let Some((_, rest)) = error.split_once(": ")
        && let Some(status) = rest
            .split(' ')
            .next()
            .filter(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_digit()))
    {
        let body = rest.find('{').map(|i| &rest[i..]);
        let field = body
            .and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok())
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string));
        return format!("Error: {}", field.unwrap_or_else(|| status.to_string()));
    }
    format!("Error: {error}")
}

/// What a popup shows.
#[derive(Clone)]
enum PopKind {
    /// The popup of a wire (Cut Connection).
    Link { a: String, b: String },
    /// The ⋯ More menu of a box.
    Node { id: String },
}

/// A popup on the canvas (web `.pop`). `x` and `y` are in canvas pixels.
#[derive(Clone)]
struct Pop {
    x: f32,
    y: f32,
    kind: PopKind,
    /// The item that waits for a second click, and the time of the first click.
    armed: Option<(Action, Instant)>,
    /// Move into Console was confirmed.
    moving: bool,
}

/// What a click on a popup row does.
enum RowAct {
    Cut(String, String),
    Node(Action),
}

struct Row {
    label: String,
    danger: bool,
    act: RowAct,
}

/// One wire to paint, in canvas pixels.
struct WireDraw {
    c: Curve,
    color: Hsla,
    width: f32,
    dashed: bool,
}

/// Paint the wires, the pulse dots and the temporary wire (a `gpui::canvas` paint step).
fn paint_wires(
    bounds: Bounds<Pixels>,
    wires: &[WireDraw],
    dots: &[(Pt, f32, Hsla)],
    z: f32,
    window: &mut Window,
) {
    let o = bounds.origin;
    let at = |p: Pt| point(o.x + px(p.x), o.y + px(p.y));
    for w in wires {
        let mut b = PathBuilder::stroke(px(w.width));
        if w.dashed {
            b = b.dash_array(&[px(links::DASH.0 * z), px(links::DASH.1 * z)]);
        }
        b.move_to(at(w.c[0]));
        b.cubic_bezier_to(at(w.c[3]), at(w.c[1]), at(w.c[2]));
        if let Ok(path) = b.build() {
            window.paint_path(path, w.color);
        }
    }
    for (c, r, color) in dots {
        let mut b = PathBuilder::fill();
        for i in 0..24 {
            let a = i as f32 / 24. * std::f32::consts::TAU;
            let p = at(Pt {
                x: c.x + r * a.cos(),
                y: c.y + r * a.sin(),
            });
            if i == 0 {
                b.move_to(p);
            } else {
                b.line_to(p);
            }
        }
        b.close();
        if let Ok(path) = b.build() {
            window.paint_path(path, *color);
        }
    }
}

enum OpenDialog {
    Send(Entity<SendToHostDialog>),
    Import(Entity<ImportDialog>),
    Seat(Entity<SeatPicker>),
}

#[derive(serde::Deserialize, PartialEq, Eq)]
struct TranscriptMessage {
    role: String,
    text: String,
}

pub struct ConsoleApp {
    pub console: Console,
    cam: Camera,
    conn: ConnState,
    tx: Sender<Command>,
    tiles: HashMap<String, Entity<TermView>>,
    vis: Visibility,
    tile_refresh: Option<(Instant, gpui::Task<()>)>,
    focus_retry: Option<gpui::Task<()>>,
    streams_visible: bool,
    linked_transcripts: HashMap<String, Vec<TranscriptMessage>>,
    linked_poll: Option<gpui::Task<()>>,
    drag: Option<Drag>,
    /// Local box rects while a drag runs (the server confirms later).
    local: HashMap<String, Box2>,
    pub sel: HashSet<String>,
    /// The worker in focus mode.
    focus: Option<Entity<TermView>>,
    viewport: (f32, f32),
    /// The details panel in focus mode (web: `ac.focusInfo`).
    show_details: bool,
    cell_w: f32,
    fitted: bool,
    received_snapshot: bool,
    pending_restore: Option<SavedCanvas>,
    saved_canvas: Option<SavedCanvas>,
    save_task: Option<gpui::Task<()>>,
    theme: Theme,
    handle: FocusHandle,
    /// The start error of the console server (Electrobun error page). Retry clears it.
    pub start_error: Option<String>,
    retry_actions: Sender<crate::tray::TrayAction>,
    retrying: bool,
    /// The number of open needs, for the tray title.
    pub needs_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ep: Endpoint,
    /// The command bar input.
    cmd: Entity<TextInput>,
    /// The answer field of each question need, by need id.
    answers: HashMap<String, Entity<TextInput>>,
    add_worker: Option<Entity<AddWorker>>,
    files: Option<Entity<FilesView>>,
    hosts: Option<Entity<HostsDialog>>,
    pending_shell: Option<String>,
    dialog: Option<OpenDialog>,
    /// The Stop All confirmation is open.
    stop_all_confirm: bool,
    view: ViewMode,
    flipped: HashSet<String>,
    lanes: Option<Vec<Lane>>,
    /// The open popup: a wire menu, a box menu or the reviewer picker.
    pop: Option<Pop>,
    /// Boxes with new output that wait for the shared repaint, its timer and the last one (B6).
    tile_dirty: HashSet<String>,
    /// Where a press on the title bar started; the window moves after a small move (client frame).
    title_drag: Option<(f32, f32)>,
    tile_paint: Option<gpui::Task<()>>,
    last_tile_paint: Option<Instant>,
    /// The pulse dots that run now: sender, receiver, start time.
    pulses: Vec<(String, String, Instant)>,
    /// The wires in the talk style, by link key, with the time of the last pulse.
    talking: HashMap<String, Instant>,
    /// True while the animation loop runs.
    anim_on: bool,
    /// The Theme button choice, and the system setting the theme was made for.
    theme_mode: ThemeMode,
    theme_dark: Option<bool>,
    /// The saved UI choices (`ui-state.json`, like localStorage of the web UI).
    store: FileStore,
    /// The window position and size of the main area (canvas or focus view),
    /// measured at the last paint: x, y, w, h.
    area: Rc<Cell<(f32, f32, f32, f32)>>,
}

fn pt(p: Point<Pixels>) -> Pt {
    Pt {
        x: f32::from(p.x),
        y: f32::from(p.y),
    }
}

impl ConsoleApp {
    pub fn new(
        tx: Sender<Command>,
        ep: Endpoint,
        retry_actions: Sender<crate::tray::TrayAction>,
        cx: &mut Context<Self>,
    ) -> Self {
        let cmd = cx.new(|cx| {
            TextInput::new("Talk to the advisor. @name … sends to one worker. Shift+click title bars to send to several.  ( / to type )", cx)
        });
        cx.subscribe(&cmd, |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => {
                let text = input.read(cx).text();
                let sel: Vec<String> = this.sel.iter().cloned().collect();
                if let Some(body) = sendbox::send_body(&text, &sel) {
                    this.post("/api/send".into(), body);
                    input.update(cx, |i, cx| i.clear(cx));
                }
            }
        })
        .detach();
        cx.observe(&cmd, |_, _, cx| cx.notify()).detach();
        let store = FileStore::in_config_dir();
        let theme_mode = restore::load_theme(&store);
        let pending_restore = restore::load_canvas(&store);
        Self {
            console: Console::default(),
            cam: Camera::default(),
            conn: ConnState::Reconnecting,
            tx,
            tiles: HashMap::new(),
            vis: Visibility::default(),
            tile_refresh: None,
            focus_retry: None,
            streams_visible: true,
            linked_transcripts: HashMap::new(),
            linked_poll: None,
            drag: None,
            local: HashMap::new(),
            sel: HashSet::new(),
            focus: None,
            viewport: (1400., 900.),
            show_details: false,
            cell_w: TILE_FONT * 0.6,
            fitted: false,
            received_snapshot: false,
            pending_restore,
            saved_canvas: None,
            save_task: None,
            theme: theme::dark(),
            handle: cx.focus_handle(),
            start_error: None,
            retry_actions,
            retrying: false,
            needs_count: Default::default(),
            ep,
            cmd,
            answers: HashMap::new(),
            add_worker: None,
            files: None,
            hosts: None,
            pending_shell: None,
            dialog: None,
            stop_all_confirm: false,
            view: if store.get_item("ac.view").ok().flatten().as_deref() == Some("flow") {
                ViewMode::Flow
            } else {
                ViewMode::Terminals
            },
            flipped: store
                .get_item("ac.flipped")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default(),
            lanes: None,
            pop: None,
            tile_dirty: HashSet::new(),
            title_drag: None,
            tile_paint: None,
            last_tile_paint: None,
            pulses: Vec::new(),
            talking: HashMap::new(),
            anim_on: false,
            theme_mode,
            theme_dark: None,
            store,
            area: Rc::new(Cell::new((0., TOP_H, 0., 0.))),
        }
    }

    fn retry_start(&mut self, cx: &mut Context<Self>) {
        if !self.retrying
            && self
                .retry_actions
                .try_send(crate::tray::TrayAction::Retry)
                .is_ok()
        {
            self.retrying = true;
            cx.notify();
        }
    }

    pub fn retry_result(&mut self, result: Result<Endpoint, String>, cx: &mut Context<Self>) {
        self.retrying = false;
        match result {
            Ok(endpoint) => {
                self.ep = endpoint;
                self.start_error = None;
            }
            Err(error) => self.start_error = Some(error),
        }
        cx.notify();
    }

    /// One event from the client thread.
    pub fn on_event(&mut self, ev: ClientEvent, cx: &mut Context<Self>) {
        self.on_event_inner(ev, cx);
        self.needs_count.store(
            self.console.needs.len(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    fn on_event_inner(&mut self, ev: ClientEvent, cx: &mut Context<Self>) {
        if matches!(ev, ClientEvent::Connection(ConnState::Up)) {
            self.start_error = None;
        }
        match ev {
            ClientEvent::State(e) => {
                if let ac_client::StateEvent::Worker { worker } = &e
                    && !self.console.workers.contains_key(&worker.id)
                {
                    self.lanes = None;
                }
                let host_event = matches!(e, ac_client::StateEvent::Host { .. });
                match self.console.apply(e) {
                    Changed::All => {
                        self.received_snapshot = true;
                        if self.add_worker.is_none() {
                            let form = cx.new(|cx| AddWorker::new(self.tx.clone(), cx));
                            form.update(cx, |f, cx| f.set_theme(self.theme, cx));
                            cx.observe(&form, |_, _, cx| cx.notify()).detach();
                            cx.subscribe(&form, |this, _, ev: &AddWorkerEvent, cx| {
                                if let AddWorkerEvent::Error(text) = ev {
                                    this.console.apply(ac_client::StateEvent::Activity {
                                        item: ac_client::Activity {
                                            at: crate::flow::now_ms(),
                                            text: text.clone(),
                                        },
                                    });
                                    cx.notify();
                                }
                            })
                            .detach();
                            self.add_worker = Some(form);
                        } else if let Some(form) = &self.add_worker {
                            form.update(cx, |f, cx| f.load_hosts(cx));
                        }
                        if let Some(hosts) = &self.hosts {
                            hosts.update(cx, |h, cx| h.reload(cx));
                        }
                        self.lanes = None;
                        // A snapshot follows a (re)connect: every terminal socket is new.
                        self.vis.reset();
                        self.focus_retry = None;
                        for t in self.tiles.values() {
                            t.update(cx, |t, _| t.reset());
                        }
                        let ids: HashSet<String> = self.console.workers.keys().cloned().collect();
                        self.tiles.retain(|id, _| ids.contains(id));
                        self.linked_transcripts.retain(|id, _| {
                            self.console.workers.get(id).is_some_and(Worker::is_linked)
                        });
                        self.sel.retain(|id| ids.contains(id));
                        self.flipped.retain(|id| ids.contains(id));
                        if let Some(f) = &self.focus {
                            let id = f.read(cx).id.clone();
                            if ids.contains(&id) {
                                f.update(cx, |f, _| f.reset());
                                self.subscribe_focus(&id, cx);
                            } else {
                                self.focus = None;
                                self.files = None;
                            }
                        }
                        cx.notify();
                    }
                    Changed::Removed(id) => {
                        self.lanes = None;
                        self.flipped.remove(&id);
                        if self.vis.remove(&id) {
                            let _ = self
                                .tx
                                .try_send(Command::UnsubscribeTerm { id: id.clone() });
                        }
                        self.tiles.remove(&id);
                        self.linked_transcripts.remove(&id);
                        self.sel.remove(&id);
                        if self.focus.as_ref().is_some_and(|f| f.read(cx).id == id) {
                            self.focus = None;
                            self.files = None;
                        }
                        cx.notify();
                    }
                    Changed::Pulse(from, to) => {
                        let k = links::link_key(&from, &to);
                        self.talking.insert(k.clone(), Instant::now());
                        let wired = self
                            .console
                            .links
                            .iter()
                            .any(|l| links::link_key(&l.a, &l.b) == k);
                        if wired {
                            self.pulses.push((from, to, Instant::now()));
                        }
                        self.start_anim(cx);
                        cx.notify();
                    }
                    // Idle CPU rule 3: an event that changed nothing does not render again.
                    Changed::Other if host_event => {
                        if let Some(hosts) = &self.hosts {
                            hosts.update(cx, |h, cx| h.reload(cx));
                        }
                        if let Some(form) = &self.add_worker {
                            form.update(cx, |f, cx| f.sync_hosts(&self.console.hosts, cx));
                        }
                        cx.notify();
                    }
                    Changed::None => {}
                    _ => cx.notify(),
                }
            }
            ClientEvent::Term { id, bytes } => {
                crate::debug_render("term-bytes");
                if let Some(f) = &self.focus
                    && f.read(cx).id == id
                {
                    f.update(cx, |v, cx| v.feed(&bytes, cx));
                } else if let Some(t) = self.tiles.get(&id)
                    && t.update(cx, |v, _| v.feed_quiet(&bytes))
                {
                    self.tile_dirty.insert(id);
                    self.schedule_tile_paint(cx);
                }
            }
            ClientEvent::TermClosed { id } => {
                crate::debug_render("term-closed");
                let _ = self
                    .tx
                    .try_send(Command::UnsubscribeTerm { id: id.clone() });
                if self.focused_id(cx).as_ref() == Some(&id) && self.streams_visible {
                    self.focus_retry = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(crate::tiles::RETRY_AFTER)
                            .await;
                        let _ = this.update(cx, |a, cx| {
                            if a.streams_visible && a.focused_id(cx).as_ref() == Some(&id) {
                                a.subscribe_focus(&id, cx);
                            }
                        });
                    }));
                } else {
                    self.vis.closed(&id, Instant::now());
                    cx.notify();
                }
            }
            ClientEvent::Connection(s) => {
                self.conn = s;
                cx.notify();
            }
            // As the web page: the error goes into the Activity feed.
            ClientEvent::PostFailed { error, .. } => {
                self.console.push_activity(ac_client::Activity {
                    at: crate::flow::now_ms(),
                    text: error_line(&error),
                });
                cx.notify();
            }
        }
    }

    /// Repaint the boxes with new output together, at most once in `TILE_REPAINT` (B6).
    fn schedule_tile_paint(&mut self, cx: &mut Context<Self>) {
        if self.tile_paint.is_some() {
            return;
        }
        let now = Instant::now();
        let wait = crate::term_view::repaint_delay(
            self.last_tile_paint,
            now,
            crate::term_view::TILE_REPAINT,
        )
        .unwrap_or_default();
        self.tile_paint = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.tile_paint = None;
                this.last_tile_paint = Some(Instant::now());
                for id in std::mem::take(&mut this.tile_dirty) {
                    if let Some(t) = this.tiles.get(&id) {
                        t.update(cx, |_, cx| cx.notify());
                    }
                }
            });
        }));
    }

    /// Repaint each 16 ms while a pulse dot runs or a wire is in the talk style.
    fn start_anim(&mut self, cx: &mut Context<Self>) {
        if self.anim_on {
            return;
        }
        self.anim_on = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let go = this.update(cx, |this, cx| {
                    let now = Instant::now();
                    let ms = |t: &Instant| now.duration_since(*t).as_secs_f32() * 1000.;
                    this.pulses.retain(|(_, _, t)| ms(t) < links::PULSE_MS);
                    this.talking.retain(|_, t| links::is_talking(ms(t)));
                    this.anim_on = !this.pulses.is_empty() || !this.talking.is_empty();
                    cx.notify();
                    this.anim_on
                });
                if !matches!(go, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// A window point as a canvas point. The canvas starts below the top bar;
    /// its place is measured at each paint, because the top bar can wrap.
    fn canvas_pt(&self, p: Pt) -> Pt {
        let (x, y, _, _) = self.area.get();
        Pt {
            x: p.x - x,
            y: p.y - y,
        }
    }

    /// Each wire as a curve in canvas pixels.
    fn wire_curves(&self) -> Vec<(ac_client::Link, Curve)> {
        self.console
            .links
            .iter()
            .filter_map(|l| {
                let a = self.rect(self.console.workers.get(&l.a)?);
                let b = self.rect(self.console.workers.get(&l.b)?);
                let c = links::curve(&a, &b);
                Some((
                    l.clone(),
                    links::map_curve(&c, |p| self.cam.world_to_screen(p)),
                ))
            })
            .collect()
    }

    fn rect(&self, w: &Worker) -> Box2 {
        if let Some(b) = self.local.get(&w.id) {
            return *b;
        }
        let (dw, dh) = default_box(self.cell_w);
        Box2 {
            x: w.x as f32,
            y: w.y as f32,
            w: w.w.map(|v| v as f32).unwrap_or(dw),
            h: w.h.map(|v| v as f32).unwrap_or(dh),
        }
    }

    fn shows_flow(&self, worker: &Worker) -> bool {
        flow::is_flow(
            worker.kind.as_deref(),
            self.view == ViewMode::Flow,
            self.flipped.contains(&worker.id),
        )
    }

    fn save_view(&mut self) {
        let _ = self.store.set_item(
            "ac.view",
            if self.view == ViewMode::Flow {
                "flow"
            } else {
                "term"
            },
        );
        if let Ok(raw) = serde_json::to_string(&self.flipped) {
            let _ = self.store.set_item("ac.flipped", &raw);
        }
    }

    fn group_by_host(&mut self, cx: &mut Context<Self>) {
        if self.lanes.take().is_some() {
            return;
        }
        let workers = self
            .console
            .workers
            .values()
            .map(|w| {
                let rect = self.rect(w);
                let role = match w.role {
                    ac_client::Role::Advisor => "advisor",
                    ac_client::Role::Reviewer => "reviewer",
                    _ => "worker",
                };
                let mut worker = LaneWorker::new(&w.id, w.host.as_deref(), role);
                worker.w = Some(rect.w);
                worker.h = Some(rect.h);
                worker
            })
            .collect::<Vec<_>>();
        let hosts = self
            .hosts
            .as_ref()
            .map(|hosts| {
                hosts
                    .read(cx)
                    .hosts()
                    .iter()
                    .map(|h| (h.id.clone(), h.name.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let layout = lanes::lane_layout(&workers, &hosts);
        for m in layout.moves {
            let w = &mut self.console.workers[&m.id];
            (w.x, w.y) = (f64::from(m.x), f64::from(m.y));
            self.post(
                format!("/api/workers/{}/move", m.id),
                serde_json::json!({"x":m.x,"y":m.y}),
            );
        }
        self.lanes = Some(layout.lanes);
        self.fit_all(cx);
    }

    fn lane_frames(&self, cx: &App) -> Vec<gpui::Div> {
        let Some(lanes) = &self.lanes else {
            return Vec::new();
        };
        let views = lanes
            .iter()
            .map(|lane| {
                let host = self
                    .hosts
                    .as_ref()
                    .and_then(|h| h.read(cx).hosts().iter().find(|h| h.id == lane.host));
                LaneView {
                    lane: lane.clone(),
                    color: lanes::host_color(&lane.host, host.and_then(|h| h.color.as_deref())),
                    state: if lane.host == "local" {
                        "local"
                    } else {
                        host.map_or("unknown", |h| h.state.as_str())
                    }
                    .to_string(),
                }
            })
            .collect::<Vec<_>>();
        lanes::lane_frames(&self.theme, &views, self.cam.zoom, self.cam.x, self.cam.y)
    }

    fn boxes(&self) -> Vec<(String, Box2)> {
        self.console
            .workers
            .values()
            .map(|w| (w.id.clone(), self.rect(w)))
            .collect()
    }

    pub fn fit_all(&mut self, cx: &mut Context<Self>) {
        let b: Vec<Box2> = self.boxes().into_iter().map(|(_, b)| b).collect();
        self.cam = Camera::fit(&b, self.viewport.0, self.viewport.1);
        cx.notify();
    }

    fn post(&self, path: String, body: serde_json::Value) {
        let _ = self.tx.try_send(Command::Post { path, body });
    }

    // ---------- focus mode ----------

    pub fn open_focus(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(worker) = self.console.workers.get(id) else {
            return;
        };
        if worker.is_linked() {
            self.console.apply(ac_client::StateEvent::Activity {
                item: ac_client::Activity {
                    at: flow::now_ms(),
                    text: format!(
                        "{} is linked: use Move into Console to get a live terminal here.",
                        worker.name
                    ),
                },
            });
            cx.notify();
            return;
        }
        if let Some(saved) = &mut self.pending_restore {
            saved.focus = None;
        }
        // The tile socket closes; the focus view owns the PTY size now.
        if self.vis.remove(id) {
            let _ = self
                .tx
                .try_send(Command::UnsubscribeTerm { id: id.to_string() });
        }
        let tx = self.tx.clone();
        let view = cx.new(|cx| {
            TermView::new(id.to_string(), TermGrid::new(120, 40, 5000), 14., tx, cx)
                .with_fit(self.focus_fit())
        });
        self.files = None;
        cx.subscribe_in(
            &view,
            window,
            |this, _, doc: &crate::term_view::OpenDocument, window, cx| {
                this.open_files(Some(&doc.0), window, cx);
            },
        )
        .detach();
        let fh = view.read(cx).focus_handle_ref().clone();
        fh.focus(window, cx);
        self.focus = Some(view);
        self.subscribe_focus(id, cx);
        cx.notify();
    }

    fn subscribe_focus(&self, id: &str, _cx: &mut Context<Self>) {
        if !self.streams_visible {
            return;
        }
        let _ = self
            .tx
            .try_send(Command::UnsubscribeTerm { id: id.to_string() });
        let _ = self.tx.try_send(Command::SubscribeTerm {
            id: id.to_string(),
            cols: 0,
            rows: 0,
        });
    }

    pub fn close_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files = None;
        self.focus_retry = None;
        if let Some(f) = self.focus.take() {
            let id = f.read(cx).id.clone();
            // Give the PTY the box size back (web FocusTerm.close), then close the socket.
            if let Some(w) = self.console.workers.get(&id) {
                let (cols, rows) = if w.w.is_some() && w.h.is_some() {
                    let r = self.rect(w);
                    tile_grid(r.w, r.h, self.cell_w)
                } else {
                    BASE
                };
                let _ = self.tx.try_send(Command::Resize {
                    id: id.clone(),
                    cols,
                    rows,
                });
            }
            let _ = self
                .tx
                .try_send(Command::UnsubscribeTerm { id: id.clone() });
            // The tile subscribes again on the next frame.
            if let Some(t) = self.tiles.get(&id) {
                t.update(cx, |t, _| t.reset());
            }
        }
        self.handle.focus(window, cx);
        cx.notify();
    }

    fn watch_dialog<T: gpui::EventEmitter<DialogEvent> + 'static>(
        &self,
        dialog: &Entity<T>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            dialog,
            window,
            |this, _, event: &DialogEvent, window, cx| match event {
                DialogEvent::Close | DialogEvent::Done => this.close_dialog(window, cx),
                DialogEvent::Error(text) => {
                    this.console.apply(ac_client::StateEvent::Activity {
                        item: ac_client::Activity {
                            at: crate::flow::now_ms(),
                            text: text.clone(),
                        },
                    });
                    cx.notify();
                }
            },
        )
        .detach();
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        let focus = self
            .focus
            .as_ref()
            .map(|f| f.read(cx).focus_handle_ref().clone())
            .unwrap_or_else(|| self.handle.clone());
        focus.focus(window, cx);
        cx.notify();
    }

    fn open_seat(
        &mut self,
        kind: SeatKind,
        x: f32,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = window.viewport_size();
        let x = x.clamp(0., (f32::from(size.width) - 240.).max(0.));
        let y = y.clamp(0., (f32::from(size.height) - 210.).max(0.));
        let seat = cx.new(|_| SeatPicker::new(self.tx.clone(), kind, x, y));
        seat.update(cx, |s, cx| s.set_theme(self.theme, cx));
        self.watch_dialog(&seat, window, cx);
        self.dialog = Some(OpenDialog::Seat(seat));
        self.handle.focus(window, cx);
        cx.notify();
    }

    fn open_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self
            .focused_id(cx)
            .and_then(|id| self.console.workers.get(&id))
        else {
            return;
        };
        let Some(hosts) = &self.hosts else { return };
        let choices = hosts
            .read(cx)
            .hosts()
            .iter()
            .map(|h| HostChoice {
                id: h.id.clone(),
                name: h.name.clone(),
                state: h.state.clone(),
                latency_ms: h.latency_ms.and_then(|ms| u32::try_from(ms).ok()),
            })
            .collect();
        let dialog = cx.new(|cx| {
            SendToHostDialog::new(self.tx.clone(), w.id.clone(), w.name.clone(), choices, cx)
        });
        dialog.update(cx, |d, cx| d.set_theme(self.theme, cx));
        self.watch_dialog(&dialog, window, cx);
        self.dialog = Some(OpenDialog::Send(dialog));
        self.handle.focus(window, cx);
        cx.notify();
    }

    fn init_hosts(&mut self, window: &Window, cx: &mut Context<Self>) {
        let hosts = cx.new(|cx| HostsDialog::new(self.tx.clone(), cx));
        hosts.update(cx, |h, cx| {
            h.set_theme(self.theme, cx);
            h.reload(cx);
        });
        cx.observe(&hosts, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &hosts,
            window,
            |this, _, ev: &HostsEvent, window, cx| match ev {
                HostsEvent::OpenShell(id) => {
                    if this.console.workers.contains_key(id) {
                        this.open_focus(id, window, cx);
                    } else {
                        this.pending_shell = Some(id.clone());
                        cx.notify();
                    }
                }
                HostsEvent::Feed(text) => {
                    this.console.apply(ac_client::StateEvent::Activity {
                        item: ac_client::Activity {
                            at: crate::flow::now_ms(),
                            text: text.clone(),
                        },
                    });
                    cx.notify();
                }
                HostsEvent::Reloaded => {
                    if let Some(f) = &this.add_worker {
                        f.update(cx, |f, cx| f.load_hosts(cx));
                    }
                }
                HostsEvent::Closed => this.handle.focus(window, cx),
            },
        )
        .detach();
        self.hosts = Some(hosts);
    }

    fn open_files(&mut self, path: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_none()
            && self.sel.len() == 1
            && let Some(id) = self.sel.iter().next().cloned()
        {
            self.open_focus(&id, window, cx);
        }
        let Some(w) = self
            .focused_id(cx)
            .and_then(|id| self.console.workers.get(&id))
        else {
            return;
        };
        let rel = match path {
            None => None,
            Some(path) => {
                match files_view::rel_inside(&w.cwd, path) {
                    Some(rel) => Some(rel),
                    None => {
                        self.console.apply(ac_client::StateEvent::Activity { item: ac_client::Activity {
                        at: crate::flow::now_ms(),
                        text: format!("The viewer shows files below {} only, and no hidden files: {path}", w.cwd),
                    }});
                        cx.notify();
                        return;
                    }
                }
            }
        };
        if path.is_none() && self.files.take().is_some() {
            if let Some(f) = &self.focus {
                let focus = f.read(cx).focus_handle_ref().clone();
                focus.focus(window, cx);
            }
            cx.notify();
            return;
        }
        let worker = ViewerWorker {
            id: w.id.clone(),
            cwd: w.cwd.clone(),
            name: w.name.clone(),
        };
        let viewer = self.files.get_or_insert_with(|| {
            let v = cx.new(|cx| FilesView::new(self.tx.clone(), self.ep.clone(), cx));
            cx.subscribe_in(&v, window, |this, _, _: &FilesEvent, window, cx| {
                this.files = None;
                if let Some(f) = &this.focus {
                    let focus = f.read(cx).focus_handle_ref().clone();
                    focus.focus(window, cx);
                }
                cx.notify();
            })
            .detach();
            v
        });
        viewer.update(cx, |v, cx| {
            v.set_theme(self.theme, cx);
            v.open(worker, rel, window, cx);
        });
        cx.notify();
    }

    fn restore_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self.pending_restore.take() else {
            self.fit_all(cx);
            return;
        };
        let restored = Camera {
            x: saved.view.x as f32,
            y: saved.view.y as f32,
            zoom: (saved.view.z as f32).clamp(crate::camera::ZOOM_MIN, crate::camera::ZOOM_MAX),
        };
        if restored.x.is_finite() && restored.y.is_finite() {
            self.cam = restored;
        } else {
            self.fit_all(cx);
        }
        self.sel = saved
            .sel
            .into_iter()
            .filter(|id| self.console.workers.contains_key(id))
            .collect();
        if let Some(id) = saved.focus
            && self
                .console
                .workers
                .get(&id)
                .is_some_and(|w| !w.is_linked())
        {
            self.open_focus(&id, window, cx);
        }
    }

    fn canvas_state(&self, cx: &App) -> SavedCanvas {
        let mut sel = self.sel.iter().cloned().collect::<Vec<_>>();
        sel.sort_unstable();
        SavedCanvas {
            view: restore::View {
                x: f64::from(self.cam.x),
                y: f64::from(self.cam.y),
                z: f64::from(self.cam.zoom),
            },
            sel,
            focus: self.focused_id(cx),
        }
    }

    pub fn flush_canvas(&mut self, cx: &App) {
        if self.fitted {
            let state = self.canvas_state(cx);
            restore::save_canvas(&mut self.store, &state);
        }
    }

    fn schedule_canvas_save(&mut self, cx: &mut Context<Self>) {
        if !self.fitted {
            return;
        }
        let next = self.canvas_state(cx);
        if self.saved_canvas.as_ref() == Some(&next) {
            return;
        }
        self.saved_canvas = Some(next);
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |a, cx| a.flush_canvas(cx));
        }));
    }

    pub fn focused_id(&self, cx: &App) -> Option<String> {
        self.focus.as_ref().map(|f| f.read(cx).id.clone())
    }

    // ---------- pointer ----------

    fn on_bg_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pop = None;
        let p = self.canvas_pt(pt(e.position));
        let curves = self.wire_curves();
        let keyed: Vec<(String, Curve)> = curves
            .iter()
            .map(|(l, c)| (links::link_key(&l.a, &l.b), *c))
            .collect();
        if let Some(k) = links::hit_link(&keyed, p, links::HIT_PX)
            && let Some((l, _)) = curves
                .iter()
                .find(|(l, _)| links::link_key(&l.a, &l.b) == k)
        {
            self.pop = Some(Pop {
                x: p.x,
                y: p.y,
                kind: PopKind::Link {
                    a: l.a.clone(),
                    b: l.b.clone(),
                },
                armed: None,
                moving: false,
            });
            cx.notify();
            return;
        }
        self.drag = Some(Drag::Pan {
            start: pt(e.position),
            orig: self.cam,
        });
        cx.notify();
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let cp = self.canvas_pt(pt(e.position));
        let Some(d) = &mut self.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let p = pt(e.position);
        let z = self.cam.zoom;
        match d {
            Drag::Connect { to, .. } => {
                *to = cp;
            }
            Drag::Pan { start, orig } => {
                self.cam.x = orig.x + (p.x - start.x);
                self.cam.y = orig.y + (p.y - start.y);
            }
            Drag::Move {
                id,
                start,
                orig,
                moved,
            } => {
                *moved = true;
                let mut b = self.local.get(id.as_str()).copied().unwrap_or_else(|| {
                    let w = &self.console.workers[id.as_str()];
                    let (dw, dh) = default_box(self.cell_w);
                    Box2 {
                        x: w.x as f32,
                        y: w.y as f32,
                        w: w.w.map(|v| v as f32).unwrap_or(dw),
                        h: w.h.map(|v| v as f32).unwrap_or(dh),
                    }
                });
                b.x = orig.x + (p.x - start.x) / z;
                b.y = orig.y + (p.y - start.y) / z;
                self.local.insert(id.clone(), b);
            }
            Drag::Resize {
                id,
                start,
                orig,
                moved,
            } => {
                *moved = true;
                let w = &self.console.workers[id.as_str()];
                let b = Box2 {
                    x: w.x as f32,
                    y: w.y as f32,
                    w: (orig.0 + (p.x - start.x) / z).max(240.),
                    h: (orig.1 + (p.y - start.y) / z).max(140.),
                };
                self.local.insert(id.clone(), b);
            }
        }
        cx.notify();
    }

    fn on_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Connect { from, .. }) => {
                let world = self.cam.screen_to_world(self.canvas_pt(pt(e.position)));
                if let Some(to) = links::drop_target(&self.boxes(), &from, world) {
                    let (path, body) = links::connect_body(&from, &to);
                    self.post(path, body);
                }
            }
            Some(Drag::Move {
                id, moved: true, ..
            }) => {
                if let Some(b) = self.local.remove(&id) {
                    self.lanes = None;
                    if let Some(w) = self.console.workers.get_mut(&id) {
                        (w.x, w.y) = (b.x as f64, b.y as f64);
                    }
                    self.post(
                        format!("/api/workers/{id}/move"),
                        serde_json::json!({ "x": b.x.round(), "y": b.y.round() }),
                    );
                }
            }
            Some(Drag::Resize {
                id, moved: true, ..
            }) => {
                if let Some(b) = self.local.remove(&id) {
                    self.lanes = None;
                    if let Some(w) = self.console.workers.get_mut(&id) {
                        (w.w, w.h) = (Some(b.w as f64), Some(b.h as f64));
                    }
                    self.post(
                        format!("/api/workers/{id}/resize"),
                        serde_json::json!({ "w": b.w.round(), "h": b.h.round() }),
                    );
                }
            }
            _ => {}
        }
        self.local.clear();
        cx.notify();
    }

    fn on_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !e.modifiers.control {
            return;
        }
        let dy = match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y),
            ScrollDelta::Lines(l) => l.y,
        };
        if dy == 0. {
            return;
        }
        // Up (positive) zooms in, as the web canvas (deltaY < 0).
        let f = if dy > 0. { 1.1 } else { 1. / 1.1 };
        let p = self.canvas_pt(pt(e.position));
        self.cam.zoom_at(p, f);
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        // Esc closes an open popup first, as in the web page (finding 2 of the phase 4 checks).
        if k.key == "escape" && !k.modifiers.shift && self.dialog.is_none() && self.pop.is_some() {
            self.pop = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.dialog.is_some() {
            if k.key == "escape" {
                match &self.dialog {
                    Some(OpenDialog::Send(d)) => d.update(cx, |d, cx| d.cancel(cx)),
                    Some(OpenDialog::Import(d)) => d.update(cx, |d, cx| d.cancel(cx)),
                    _ => self.close_dialog(window, cx),
                }
                cx.stop_propagation();
            }
            return;
        }
        if k.key == "escape"
            && let Some(hosts) = &self.hosts
            && hosts.read(cx).is_open()
        {
            hosts.update(cx, |h, cx| h.close(cx));
            cx.stop_propagation();
            return;
        }
        if k.key == "escape" && k.modifiers.shift && self.focus.is_some() {
            self.close_focus(window, cx);
            cx.stop_propagation();
            return;
        }
        if (window.focused(cx).is_some() && !self.handle.is_focused(window))
            || self.focus.is_some()
            || k.modifiers.control
            || k.modifiers.alt
            || k.modifiers.platform
        {
            return;
        }
        match k.key.as_str() {
            "/" => {
                let fh = self.cmd.read(cx).focus_handle(cx);
                fh.focus(window, cx);
                cx.stop_propagation();
            }
            "f" => {
                if self.sel.len() == 1 {
                    let id = self.sel.iter().next().cloned().unwrap();
                    self.open_focus(&id, window, cx);
                } else {
                    self.fit_all(cx);
                }
            }
            "a" => {
                self.sel = self
                    .console
                    .workers
                    .values()
                    .filter(|w| w.role == ac_client::Role::Worker)
                    .map(|w| w.id.clone())
                    .collect();
                cx.notify();
            }
            "escape" => {
                self.sel.clear();
                cx.notify();
            }
            d if d.len() == 1 && ('1'..='9').contains(&d.chars().next().unwrap()) => {
                let i = d.parse::<usize>().unwrap() - 1;
                if let Some(id) = self.console.workers.keys().nth(i).cloned() {
                    self.open_focus(&id, window, cx);
                }
            }
            _ => {}
        }
    }

    // ---------- tiles ----------

    pub fn set_streams_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.streams_visible == visible {
            return;
        }
        self.streams_visible = visible;
        if visible {
            if let Some(id) = self.focused_id(cx) {
                if let Some(focus) = &self.focus {
                    focus.update(cx, |f, _| f.reset());
                }
                self.subscribe_focus(&id, cx);
            }
        } else {
            self.tile_refresh = None;
            self.linked_poll = None;
            self.focus_retry = None;
            for id in self.vis.drain().into_iter().chain(self.focused_id(cx)) {
                let _ = self.tx.try_send(Command::UnsubscribeTerm { id });
            }
        }
        cx.notify();
    }

    /// Subscribe the tiles on screen and unsubscribe the ones off screen.
    fn update_tiles(&mut self, cx: &mut Context<Self>) {
        if !self.streams_visible {
            return;
        }
        let view = self.cam.visible(self.viewport.0, self.viewport.1);
        let visible: HashSet<String> = self
            .console
            .workers
            .values()
            .filter(|w| self.focus.is_none() && !w.is_linked() && !self.shows_flow(w))
            .filter(|w| self.rect(w).intersects(&view))
            .map(|w| w.id.clone())
            .collect();
        let now = Instant::now();
        let (sub, unsub) = self.vis.update(&visible, now);
        let next = self.vis.next_deadline(&visible);
        if self.tile_refresh.as_ref().map(|(deadline, _)| *deadline) != next {
            self.tile_refresh = next.map(|deadline| {
                (
                    deadline,
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(deadline.saturating_duration_since(now))
                            .await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }),
                )
            });
        }
        for id in unsub {
            let _ = self.tx.try_send(Command::UnsubscribeTerm { id });
        }
        for id in sub {
            crate::debug_render("subscribe");
            let Some(w) = self.console.workers.get(&id) else {
                continue;
            };
            let sized = w.w.is_some() && w.h.is_some();
            let r = self.rect(w);
            let (cols, rows) = if sized {
                tile_grid(r.w, r.h, self.cell_w)
            } else {
                BASE
            };
            let tile = self.tiles.entry(id.clone()).or_insert_with(|| {
                let tx = self.tx.clone();
                let id = id.clone();
                cx.new(|cx| {
                    TermView::new(
                        id,
                        TermGrid::new(cols, rows, TILE_SCROLLBACK),
                        TILE_FONT,
                        tx,
                        cx,
                    )
                    .with_fit(Fit::Tile)
                })
            });
            tile.update(cx, |t, _| t.reset());
            let (c, r) = if sized { (cols, rows) } else { (0, 0) };
            let _ = self.tx.try_send(Command::SubscribeTerm {
                id,
                cols: c,
                rows: r,
            });
        }
    }

    fn poll_transcripts(&mut self, cx: &mut Context<Self>) {
        let active = self.streams_visible
            && self.focus.is_none()
            && self.console.workers.values().any(Worker::is_linked);
        if !active {
            self.linked_poll = None;
            return;
        }
        if self.linked_poll.is_some() {
            return;
        }

        let tx = self.tx.clone();
        self.linked_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(ids) = this.update(cx, |this, _| {
                    this.console
                        .workers
                        .values()
                        .filter(|w| w.is_linked())
                        .map(|w| w.id.clone())
                        .collect::<Vec<_>>()
                }) else {
                    break;
                };
                let requests = ids
                    .into_iter()
                    .filter_map(|id| {
                        let (reply, response) = async_channel::bounded(1);
                        tx.try_send(Command::Request {
                            path: format!("/api/workers/{id}/transcript"),
                            body: None,
                            reply,
                        })
                        .ok()?;
                        Some((id, response))
                    })
                    .collect::<Vec<_>>();
                for (id, response) in requests {
                    let Ok(Ok(mut transcript)) = response.recv().await else {
                        continue;
                    };
                    let Ok(mut messages) = serde_json::from_value::<Vec<TranscriptMessage>>(
                        transcript["messages"].take(),
                    ) else {
                        continue;
                    };
                    messages.drain(..messages.len().saturating_sub(6));
                    for message in &mut messages {
                        if let Some((end, _)) = message.text.char_indices().nth(400) {
                            message.text.truncate(end);
                        }
                    }
                    let _ = this.update(cx, |this, cx| {
                        if this.console.workers.get(&id).is_some_and(Worker::is_linked)
                            && this.linked_transcripts.get(&id) != Some(&messages)
                        {
                            this.linked_transcripts.insert(id, messages);
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        }));
    }

    fn render_box(&self, w: &Worker, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = &self.theme;
        let r = self.rect(w);
        let z = self.cam.zoom;
        let s = self.cam.world_to_screen(Pt { x: r.x, y: r.y });
        let sized = w.w.is_some() && w.h.is_some();
        let id = w.id.clone();
        let border: Hsla = match w.role {
            ac_client::Role::Advisor | ac_client::Role::Reviewer => t.accent,
            _ => t.line,
        };
        let mut head = div()
            .id(SharedString::from(format!("hd-{id}")))
            .flex()
            .items_center()
            .gap(px(6. * z))
            .h(px(HEAD_H * z))
            .px(px(10. * z))
            .text_size(px(13. * z))
            .cursor_grab()
            .child(
                div()
                    .size(px(9. * z))
                    .rounded_full()
                    .bg(theme::status_color(t, w.status)),
            )
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(w.name.clone()),
            )
            .child(
                div()
                    .text_color(t.muted)
                    .text_size(px(11. * z))
                    .child(w.agent.clone().unwrap_or_default()),
            );
        if let Some(h) = w.host.as_ref().filter(|h| h.as_str() != "local") {
            head = head.child(
                div()
                    .px(px(5. * z))
                    .rounded(px(4. * z))
                    .bg(t.grid)
                    .text_size(px(11. * z))
                    .child(h.clone()),
            );
        }
        let q = self.console.queued.get(&w.id).copied().unwrap_or(0);
        if q > 0 {
            head = head.child(
                div()
                    .px(px(6. * z))
                    .rounded_full()
                    .bg(t.grid)
                    .text_color(t.accent)
                    .text_size(px(11. * z))
                    .child(format!("{q} queued")),
            );
        }
        if self.console.needs_of(&w.id) > 0 {
            head = head.child(
                div()
                    .px(px(6. * z))
                    .rounded_full()
                    .bg(t.warn)
                    .text_color(gpui::white())
                    .text_size(px(11. * z))
                    .child("⚠"),
            );
        }
        // The Focus and More buttons at the right of the title bar (web `.ib`).
        let ink = t.ink;
        let hover_bg = t.accent.opacity(0.14);
        let ib = |key: String, label: &'static str| {
            div()
                .id(SharedString::from(key))
                .px(px(6. * z))
                .rounded(px(5. * z))
                .text_color(t.muted)
                .cursor_pointer()
                .hover(move |s| s.text_color(ink).bg(hover_bg))
                .child(label)
        };
        let mut head = head.child(div().flex_1());
        if !w.is_linked() && w.kind.as_deref() != Some("shell") {
            let id = id.clone();
            head = head.child(ib(format!("flip-{id}"), "⇄").on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !this.flipped.remove(&id) {
                        this.flipped.insert(id.clone());
                    }
                    this.save_view();
                    cx.notify();
                }),
            ));
        }
        if !w.is_linked() {
            let fid = id.clone();
            head = head.child(ib(format!("focus-{id}"), "⤢").on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.pop = None;
                    this.open_focus(&fid, window, cx);
                }),
            ));
        }
        let (mid, mx, my) = (
            id.clone(),
            s.x + (r.w - 34.) * z,
            s.y + (HEAD_H - 2.) * z + 4.,
        );
        head = head.child(ib(format!("more-{id}"), "⋯").on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let same =
                    matches!(&this.pop, Some(Pop { kind: PopKind::Node { id }, .. }) if *id == mid);
                this.pop = (!same).then(|| Pop {
                    x: mx,
                    y: my,
                    kind: PopKind::Node { id: mid.clone() },
                    armed: None,
                    moving: false,
                });
                cx.notify();
            }),
        ));
        let id_down = id.clone();
        let head = head.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.pop = None;
                if e.click_count >= 2 {
                    this.drag = None;
                    this.open_focus(&id_down, window, cx);
                    return;
                }
                if (e.modifiers.shift || e.modifiers.control || e.modifiers.platform)
                    && !this.sel.remove(&id_down)
                {
                    this.sel.insert(id_down.clone());
                }
                let Some(w) = this.console.workers.get(&id_down) else {
                    return;
                };
                this.drag = Some(Drag::Move {
                    id: id_down.clone(),
                    start: pt(e.position),
                    orig: Pt {
                        x: w.x as f32,
                        y: w.y as f32,
                    },
                    moved: false,
                });
                cx.notify();
            }),
        );
        let body = if w.is_linked() {
            let list = match self.linked_transcripts.get(&w.id) {
                None => div().child("Loading the latest messages…"),
                Some(messages) if messages.is_empty() => div().child("No messages yet."),
                Some(messages) => div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(messages.iter().map(|message| {
                        div()
                            .text_color(if message.role == "user" {
                                t.ink
                            } else {
                                t.muted
                            })
                            .child(if message.role == "user" {
                                format!("› {}", message.text)
                            } else {
                                message.text.clone()
                            })
                    })),
            };
            div()
                .id("linked-transcript")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .m(px(TILE_MARGIN * z))
                .p(px(8. * z))
                .rounded(px(6. * z))
                .bg(t.grid)
                .text_size(px(12. * z))
                .text_color(t.muted)
                .child("Linked session: runs in its own terminal")
                .child(list)
                .into_any_element()
        } else if self.shows_flow(w) {
            let model =
                flow::box_model(&self.console, w, flow::now_ms(), flow::local_offset_secs());
            flow::flow_box(&model, t, id.as_str(), w.role != ac_client::Role::Worker, z)
                .into_any_element()
        } else if let Some(tile) = self.tiles.get(&w.id) {
            let cols_rows = if sized {
                tile_grid(r.w, r.h, self.cell_w)
            } else {
                BASE
            };
            if tile
                .read(cx)
                .tile_differs(z, cols_rows.0, cols_rows.1, sized)
            {
                tile.update(cx, |v, _| v.set_tile(z, cols_rows.0, cols_rows.1, sized));
            }
            div()
                .flex_1()
                .mx(px(TILE_MARGIN * z))
                .mb(px(TILE_MARGIN * z))
                .rounded(px(6. * z))
                .overflow_hidden()
                .bg(t.term)
                .child(tile.clone())
                .into_any_element()
        } else {
            div()
                .flex_1()
                .mx(px(TILE_MARGIN * z))
                .mb(px(TILE_MARGIN * z))
                .rounded(px(6. * z))
                .bg(t.term)
                .into_any_element()
        };
        let id_grip = id.clone();
        let grip = div()
            .id(SharedString::from(format!("grip-{id}")))
            .absolute()
            .right_0()
            .bottom_0()
            .size(px(16. * z))
            .cursor_nwse_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count >= 2 {
                        this.post(
                            format!("/api/workers/{id_grip}/resize"),
                            serde_json::json!({ "reset": true }),
                        );
                        return;
                    }
                    let Some(w) = this.console.workers.get(&id_grip) else {
                        return;
                    };
                    let r = this.rect(w);
                    this.drag = Some(Drag::Resize {
                        id: id_grip.clone(),
                        start: pt(e.position),
                        orig: (r.w, r.h),
                        moved: false,
                    });
                }),
            );
        let selected = self.sel.contains(&w.id);
        let dim = links::dimmed(&self.sel, &self.console.links, &w.id);
        div()
            .id(SharedString::from(format!("node-{id}")))
            .absolute()
            .left(px(s.x))
            .top(px(s.y))
            .w(px(r.w * z))
            .h(px(r.h * z))
            .flex()
            .flex_col()
            .bg(t.panel)
            .border(px(if border == t.accent { 2. } else { 1. }))
            .border_color(if selected { t.accent } else { border })
            .rounded(px(10. * z))
            .overflow_hidden()
            .text_color(t.ink)
            .when(dim, |d| d.opacity(0.35))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(head)
            .child(body)
            .child(grip)
    }

    /// The port of a box: a ring on the right edge. A drag from it makes a link.
    fn render_port(&self, w: &Worker, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = &self.theme;
        let z = self.cam.zoom;
        let pr = links::port_rect(&self.rect(w));
        let s = self.cam.world_to_screen(Pt { x: pr.x, y: pr.y });
        let id = w.id.clone();
        div()
            .id(SharedString::from(format!("port-{id}")))
            .absolute()
            .left(px(s.x))
            .top(px(s.y))
            .size(px(links::PORT_SIZE * z))
            .rounded_full()
            .bg(t.panel)
            .border(px(2. * z))
            .border_color(t.you)
            .cursor_crosshair()
            .opacity(0.55)
            .hover(|s| s.opacity(1.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.pop = None;
                    this.drag = Some(Drag::Connect {
                        from: id.clone(),
                        to: this.canvas_pt(pt(e.position)),
                    });
                    cx.notify();
                }),
            )
    }

    /// The layer under the boxes: wires, pulse dots and the temporary wire.
    fn wire_layer(&self) -> impl IntoElement + use<> {
        let t = &self.theme;
        let z = self.cam.zoom;
        let now = Instant::now();
        let ms = |at: &Instant| now.duration_since(*at).as_secs_f32() * 1000.;
        let curves = self.wire_curves();
        let mut wires: Vec<WireDraw> = curves
            .iter()
            .map(|(l, c)| {
                let talk = self
                    .talking
                    .get(&links::link_key(&l.a, &l.b))
                    .is_some_and(|at| links::is_talking(ms(at)));
                let st: WireStyle = links::wire_style(&l.by, talk);
                WireDraw {
                    c: *c,
                    color: if st.accent {
                        t.accent
                    } else if st.you {
                        t.you
                    } else {
                        t.line
                    },
                    width: st.width * z,
                    dashed: st.dashed,
                }
            })
            .collect();
        let mut dots: Vec<(Pt, f32, Hsla)> = Vec::new();
        for (from, to, at) in &self.pulses {
            let k = links::link_key(from, to);
            if let Some((l, c)) = curves
                .iter()
                .find(|(l, _)| links::link_key(&l.a, &l.b) == k)
                && let Some(p) = links::pulse_pos(c, ms(at), l.a != *from)
            {
                // The curve is in canvas pixels already, so the dot size follows the zoom.
                dots.push((p, links::PULSE_R * z, t.accent));
            }
        }
        if let Some(Drag::Connect { from, to }) = &self.drag
            && let Some(w) = self.console.workers.get(from)
        {
            let (a, _) = links::connect_line(&self.rect(w), *to);
            let a = self.cam.world_to_screen(a);
            wires.push(WireDraw {
                c: [a, a, *to, *to],
                color: t.you,
                width: 2. * z,
                dashed: true,
            });
        }
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| paint_wires(bounds, &wires, &dots, z, window),
        )
        .absolute()
        .size_full()
    }

    /// The rows of the open popup, with the caption.
    fn pop_rows(&self) -> Option<(Option<String>, Vec<Row>)> {
        let pop = self.pop.as_ref()?;
        let c = &self.console;
        let name = |id: &str| {
            c.workers
                .get(id)
                .map(|w| w.name.clone())
                .unwrap_or_else(|| id.to_string())
        };
        Some(match &pop.kind {
            PopKind::Link { a, b } => {
                let by = c
                    .links
                    .iter()
                    .find(|l| links::link_key(&l.a, &l.b) == links::link_key(a, b))
                    .map(|l| l.by.clone())?;
                (
                    Some(links::link_caption(&name(a), &name(b), &by)),
                    vec![Row {
                        label: links::CUT_LABEL.into(),
                        danger: true,
                        act: RowAct::Cut(a.clone(), b.clone()),
                    }],
                )
            }
            PopKind::Node { id } => {
                let w = c.workers.get(id)?;
                let has_rev = c
                    .workers
                    .values()
                    .any(|x| x.role == ac_client::Role::Reviewer);
                let rows = menus::node_menu(w.is_linked(), w.role, w.status, has_rev)
                    .into_iter()
                    .map(|it| {
                        let armed = pop.armed.is_some_and(|(a, t)| {
                            a == it.action
                                && (a != Action::Adopt || t.elapsed().as_millis() < menus::SURE_MS)
                        });
                        Row {
                            label: menus::item_label(&it, armed, pop.moving).into(),
                            danger: it.danger,
                            act: RowAct::Node(it.action),
                        }
                    })
                    .collect();
                (menus::caption(w.is_linked(), w.pid), rows)
            }
        })
    }

    /// The popup (web `.pop`): a panel with a caption and one button for each row.
    fn render_pop(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (cap, rows) = self.pop_rows()?;
        let pop = self.pop.as_ref()?;
        let t = &self.theme;
        let h = rows.len() as f32 * 28. + if cap.is_some() { 24. } else { 0. } + 8.;
        let left = pop.x.min(self.viewport.0 - 200.).max(0.);
        let top = pop.y.min(self.viewport.1 - h - 10.).max(0.);
        let hover_bg = t.accent.opacity(0.12);
        let (ink, warn) = (t.ink, t.warn);
        let mut el = div()
            .id("pop")
            .absolute()
            .left(px(left))
            .top(px(top))
            .min_w(px(190.))
            .p(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .text_size(px(13.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(c) = cap {
            el = el.child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_color(t.muted)
                    .text_size(px(11.))
                    .max_w(px(240.))
                    .child(c),
            );
        }
        for (i, row) in rows.into_iter().enumerate() {
            el = el.child(
                div()
                    .id(SharedString::from(format!("pop-{i}")))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_color(if row.danger { warn } else { ink })
                    .hover(move |s| s.bg(hover_bg))
                    .child(row.label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.pop_click(i, window, cx);
                        }),
                    ),
            );
        }
        Some(el.into_any_element())
    }

    /// A click on row `i` of the popup.
    fn pop_click(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, rows)) = self.pop_rows() else {
            return;
        };
        let Some(row) = rows.into_iter().nth(i) else {
            return;
        };
        match row.act {
            RowAct::Cut(a, b) => {
                self.pop = None;
                let (p, body) = links::cut_body(&a, &b);
                self.post(p, body);
            }
            RowAct::Node(action) => self.node_action(action, window, cx),
        }
        cx.notify();
    }

    /// Run an item of the ⋯ More menu. Some items need a second click.
    fn node_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pop) = self.pop.clone() else {
            return;
        };
        let PopKind::Node { id } = pop.kind else {
            return;
        };
        let (x, y, armed) = (pop.x, pop.y, pop.armed);
        let Some(w) = self.console.workers.get(&id).cloned() else {
            self.pop = None;
            return;
        };
        let has_rev = self
            .console
            .workers
            .values()
            .any(|x| x.role == ac_client::Role::Reviewer);
        let items = menus::node_menu(w.is_linked(), w.role, w.status, has_rev);
        let needs_sure = items
            .iter()
            .any(|it| it.action == action && it.sure.is_some());
        if needs_sure {
            let ready = armed.is_some_and(|(a, t)| {
                a == action && (a != Action::Adopt || t.elapsed().as_millis() < menus::SURE_MS)
            });
            if !ready {
                if let Some(p) = &mut self.pop {
                    p.armed = Some((action, Instant::now()));
                }
                return;
            }
            if action == Action::Adopt {
                // The box stays open until the server rebuilds it as a live terminal.
                if let Some(p) = &mut self.pop {
                    p.moving = true;
                }
                if let Some((path, body)) = menus::request(action, &id, w.pid) {
                    self.post(path, body);
                }
                return;
            }
        }
        self.pop = None;
        match action {
            Action::Focus => self.open_focus(&id, window, cx),
            Action::Select => {
                if !self.sel.remove(&id) {
                    self.sel.insert(id);
                }
            }
            Action::AddReviewer => {
                let (ox, oy, _, _) = self.area.get();
                self.open_seat(SeatKind::Reviewer, x + ox, y + oy, window, cx);
            }
            _ => {
                if let Some((path, body)) = menus::request(action, &id, w.pid) {
                    self.post(path, body);
                }
            }
        }
    }

    fn button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        on: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let t = &self.theme;
        div()
            .id(id)
            .px_2()
            .py_1()
            .border_1()
            .border_color(if on { t.accent } else { t.line })
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(px(12.))
            .child(label.into())
    }

    /// Focus mode: the header of web/index.html `.fhd`, the terminal, the
    /// details panel and the strip with one button for each worker.
    fn render_focus(
        &mut self,
        id: &str,
        view: Entity<TermView>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(w) = self.console.workers.get(id).cloned() else {
            return div().into_any_element();
        };
        let t = &self.theme;
        let repo = [Some(w.repo.clone()), w.branch.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let stopped = w.status == ac_client::Status::Stopped;
        let (i1, i2, i3) = (w.id.clone(), w.id.clone(), w.id.clone());
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(36.))
            .px_3()
            .bg(t.panel)
            .border_b_1()
            .border_color(t.line)
            .child(
                self.button("back", "◀ Back to Map  Shift+Esc", false)
                    .on_click(cx.listener(|this, _, window, cx| this.close_focus(window, cx))),
            )
            .child(
                div()
                    .size(px(9.))
                    .rounded_full()
                    .bg(theme::status_color(t, w.status)),
            )
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(w.name.clone()),
            )
            .child(div().text_color(t.muted).text_size(px(12.)).child(repo))
            .child(div().flex_1())
            .child(
                self.button("files", "Files", self.files.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.open_files(None, window, cx))),
            )
            .child(
                self.button("details", "Details", self.show_details)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_details = !this.show_details;
                        let fit = this.focus_fit();
                        if let Some(f) = &this.focus {
                            f.update(cx, |f, _| f.set_fit(fit));
                        }
                        cx.notify();
                    })),
            )
            .child(
                self.button("interrupt", "Interrupt", false)
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.post(
                            format!("/api/workers/{i1}/interrupt"),
                            serde_json::json!({}),
                        );
                    })),
            )
            .child(
                self.button("editor", "Open in VS Code", false)
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.post(
                            format!("/api/workers/{i2}/open-editor"),
                            serde_json::json!({}),
                        );
                    })),
            )
            .child(
                self.button("stop", if stopped { "Resume" } else { "Stop" }, false)
                    .on_click(cx.listener(move |this, _, _, _| {
                        let act = if stopped { "restart" } else { "stop" };
                        this.post(
                            format!("/api/workers/{i3}/{act}"),
                            serde_json::json!({ "resume": true }),
                        );
                    })),
            );
        let bar = bar.when(
            w.kind.as_deref() != Some("shell")
                && w.host.as_deref().is_none_or(|h| h == "local")
                && self
                    .hosts
                    .as_ref()
                    .is_some_and(|h| !h.read(cx).hosts().is_empty()),
            |bar| {
                bar.child(
                    self.button("send-host", "Send to Host…", false)
                        .on_click(cx.listener(|this, _, window, cx| this.open_send(window, cx))),
                )
            },
        );
        let c = &self.console;
        let con = c
            .links
            .iter()
            .filter(|l| l.a == w.id || l.b == w.id)
            .map(|l| {
                let other = if l.a == w.id { &l.b } else { &l.a };
                let n = c
                    .workers
                    .get(other)
                    .map(|x| x.name.clone())
                    .unwrap_or("?".into());
                if l.by == "you" {
                    format!("{n} (yours)")
                } else {
                    n
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let nd = c
            .needs
            .iter()
            .filter(|n| n.id == w.id)
            .map(|n| n.text.clone())
            .collect::<Vec<_>>()
            .join("; ");
        let rows: Vec<(&str, String)> = vec![
            ("Status", format!("{:?}", w.status).to_lowercase()),
            ("Task", w.task.clone()),
            ("Folder", w.cwd.clone()),
            ("Branch", w.branch.clone().unwrap_or("—".into())),
            (
                "Connected to",
                if con.is_empty() { "none".into() } else { con },
            ),
            ("Needs you", if nd.is_empty() { "—".into() } else { nd }),
            (
                "Queued",
                c.queued.get(&w.id).copied().unwrap_or(0).to_string(),
            ),
            (
                "tmux",
                format!("tmux -L agent-console attach -t ac-{}", w.id),
            ),
        ];
        let details = div()
            .w(px(320.))
            .p_3()
            .bg(t.panel)
            .border_l_1()
            .border_color(t.line)
            .text_size(px(12.))
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .mb_2()
                    .child("Details"),
            )
            .children(rows.into_iter().map(|(a, b)| {
                div()
                    .mb_2()
                    .child(div().text_color(t.muted).child(a))
                    .child(div().child(b))
            }));
        let strip = div()
            .flex()
            .gap_1()
            .px_3()
            .py_1()
            .bg(t.panel)
            .border_t_1()
            .border_color(t.line)
            .children(c.workers.values().enumerate().map(|(i, x)| {
                let xid = x.id.clone();
                div()
                    .id(SharedString::from(format!("thumb-{}", x.id)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(2.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if x.id == w.id { t.accent } else { t.line })
                    .cursor_pointer()
                    .text_size(px(12.))
                    .child(
                        div()
                            .size(px(8.))
                            .rounded_full()
                            .bg(theme::status_color(t, x.status)),
                    )
                    .child(format!("{} {}", x.name, i + 1))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.switch_focus(&xid, window, cx)),
                    )
            }));
        let body = div()
            .flex_1()
            .flex()
            .min_h_0()
            .child(div().flex_1().min_w_0().bg(t.term).child(view))
            .when(self.show_details, |d| d.child(details));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(if let Some(files) = &self.files {
                files.clone().into_any_element()
            } else {
                body.into_any_element()
            })
            .child(strip)
            .into_any_element()
    }

    /// The fit of the focus terminal: below the top bar and the focus header,
    /// above the strip, left of the details panel when it is open.
    fn focus_fit(&self) -> Fit {
        Fit::Window {
            // The measured top bar, the focus header (36), the strip (30), the command bar.
            top: self.area.get().1 + 36. + 30. + CMD_H,
            right: ASIDE_W + if self.show_details { 320. } else { 0. },
        }
    }

    /// Open another worker in focus mode.
    pub fn switch_focus(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.focused_id(cx).as_deref() == Some(id) {
            return;
        }
        self.close_focus(window, cx);
        self.open_focus(id, window, cx);
    }

    fn render_canvas(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let workers: Vec<Worker> = self.console.workers.values().cloned().collect();
        let boxes: Vec<_> = workers.iter().map(|w| self.render_box(w, cx)).collect();
        let ports: Vec<_> = workers
            .iter()
            .filter(|w| w.kind.as_deref() != Some("shell"))
            .map(|w| self.render_port(w, cx))
            .collect();
        let wires = self.wire_layer();
        let pop = self.render_pop(cx);
        let overlays = self.render_overlays(cx);
        let empty = workers.is_empty();
        let t = &self.theme;
        div()
            .id("canvas")
            .relative()
            .flex_1()
            .overflow_hidden()
            .bg(t.bg)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_bg_down))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .on_scroll(cx.listener(Self::on_wheel))
            .children(self.lane_frames(cx))
            .child(wires)
            .children(boxes)
            .children(ports)
            .children(overlays)
            .children(pop)
            .when(empty, |d| {
                d.child(div().p_4().text_color(t.muted).child(match self.conn {
                    ConnState::Up => "No workers yet.",
                    ConnState::Reconnecting => "Connecting to the console…",
                }))
            })
            .into_any_element()
    }

    fn section(&self, title: impl Into<SharedString>) -> gpui::Div {
        div().flex().flex_col().gap_1().child(
            div()
                .font_weight(gpui::FontWeight::BOLD)
                .text_size(px(13.))
                .child(title.into()),
        )
    }

    /// The side panel of web/index.html: Needs You, Selection, Activity.
    fn render_aside(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        // One answer field for each open question.
        let open: HashSet<String> = self
            .console
            .needs
            .iter()
            .filter(|n| n.kind == NeedKind::Question)
            .map(|n| n.nid.clone())
            .collect();
        self.answers.retain(|nid, _| open.contains(nid));
        for nid in &open {
            if !self.answers.contains_key(nid) {
                let input = cx.new(|cx| TextInput::new("Your answer", cx));
                let n = nid.clone();
                cx.subscribe(&input, move |this, input, ev: &InputEvent, cx| match ev {
                    InputEvent::Submit => this.answer(&n, input.read(cx).text()),
                })
                .detach();
                self.answers.insert(nid.clone(), input);
            }
        }
        let t = &self.theme;
        let c = &self.console;
        let list = c.needs_sorted();
        let mut needs_sec = self.section(if list.is_empty() {
            "Needs You".to_string()
        } else {
            format!("Needs You {}", list.len())
        });
        if list.is_empty() {
            needs_sec = needs_sec.child(
                div()
                    .text_color(t.muted)
                    .text_size(px(12.))
                    .child("Nothing waits on you."),
            );
        }
        for n in list {
            let who = c
                .workers
                .get(&n.id)
                .map(|w| w.name.clone())
                .unwrap_or(n.id.clone());
            let soft = n.kind == NeedKind::Waiting;
            let (nid, wid) = (n.nid.clone(), n.id.clone());
            let btn = |id: String, label: &'static str, color: Hsla| {
                div()
                    .id(SharedString::from(id))
                    .px_2()
                    .border_1()
                    .border_color(color)
                    .text_color(color)
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .child(label)
            };
            let open_btn = {
                let wid = wid.clone();
                btn(format!("open-{nid}"), "Open", t.ink).on_click(
                    cx.listener(move |this, _, window, cx| this.open_focus(&wid, window, cx)),
                )
            };
            let acts =
                match n.kind {
                    NeedKind::Guard => {
                        let (a, d) = (nid.clone(), nid.clone());
                        div()
                            .flex()
                            .gap_1()
                            .child(btn(format!("allow-{nid}"), "Allow", t.ok).on_click(
                                cx.listener(move |this, _, _, _| {
                                    let (p, b) = needs::need_action(&a, NeedAction::Allow);
                                    this.post(p, b);
                                }),
                            ))
                            .child(btn(format!("deny-{nid}"), "Deny", t.warn).on_click(
                                cx.listener(move |this, _, _, _| {
                                    let (p, b) = needs::need_action(&d, NeedAction::Deny);
                                    this.post(p, b);
                                }),
                            ))
                            .child(open_btn)
                    }
                    NeedKind::Question => {
                        let input = self.answers.get(&nid).cloned();
                        let a = nid.clone();
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .border_1()
                                    .border_color(t.line)
                                    .rounded(px(5.))
                                    .bg(t.bg)
                                    .children(input),
                            )
                            .child(btn(format!("answer-{nid}"), "Answer", t.ok).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let text = this
                                        .answers
                                        .get(&a)
                                        .map(|i| i.read(cx).text())
                                        .unwrap_or_default();
                                    this.answer(&a, text);
                                }),
                            ))
                    }
                    _ => div().flex().child(open_btn),
                };
            needs_sec = needs_sec.child(
                div()
                    .p_2()
                    .mb_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if soft { t.line } else { t.warn })
                    .bg(t.panel)
                    .text_size(px(12.))
                    .child(div().font_weight(gpui::FontWeight::BOLD).child(format!(
                        "{} {} {}",
                        if soft { "◌" } else { "⚠" },
                        who,
                        needs::label(n.kind)
                    )))
                    .child(div().child(n.text.clone()))
                    .child(div().mt_1().child(acts)),
            );
        }
        let names: Vec<String> = self
            .sel
            .iter()
            .filter_map(|id| c.workers.get(id).map(|w| w.name.clone()))
            .collect();
        let sel_sec = self.section("Selection").child(
            div()
                .text_size(px(12.))
                .text_color(if names.is_empty() { t.muted } else { t.ink })
                .child(if names.is_empty() {
                    "Nothing selected. The command bar talks to the advisor.".to_string()
                } else {
                    format!(
                        "{}. The command bar sends to {}. F focus · Esc clear.",
                        names.join(", "),
                        if names.len() > 1 {
                            format!("these {} sessions", names.len())
                        } else {
                            "this session".into()
                        }
                    )
                }),
        );
        // A fixed height with its own scroll: a long feed must not push Needs You out of view.
        let feed = self.section("Activity").child(
            div()
                .id("activity-list")
                .h(px(ACTIVITY_H))
                .flex_none()
                .overflow_y_scroll()
                .children(c.activity.iter().rev().take(200).map(|a| {
                    div()
                        .py_1()
                        .border_b_1()
                        .border_color(t.line)
                        .text_size(px(12.))
                        .child(format!("{}  {}", hhmm(a.at), a.text))
                })),
        );
        div()
            .id("aside")
            .w(px(ASIDE_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .bg(t.panel)
            .border_l_1()
            .border_color(t.line)
            .overflow_y_scroll()
            .children(self.hosts.as_ref().map(|h| hosts_ui::host_cards(h, cx)))
            .child(needs_sec)
            .child(sel_sec)
            .child(self.section("Add Worker").children(self.add_worker.clone()))
            .child(feed)
            .into_any_element()
    }

    /// The Stop All confirmation: a dim layer over the window and a card with Cancel and Stop All.
    fn render_stop_all(
        &self,
        radii: gpui::Corners<Pixels>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = &self.theme;
        let button = |id: &'static str, label: &'static str, color: gpui::Hsla| {
            div()
                .id(id)
                .px(px(12.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(color)
                .text_color(color)
                .cursor_pointer()
                .child(label)
        };
        div()
            .id("stop-all-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .map(|d| crate::frame::round(d, radii))
            .bg(gpui::black().opacity(0.45))
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(440.))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.warn)
                    .rounded(px(10.))
                    .shadow_lg()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_size(px(15.))
                            .child("Stop all sessions?"),
                    )
                    .child(div().text_size(px(13.)).child(toolbar::STOP_ALL_TEXT))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(button("stop-all-cancel", "Cancel", t.ink).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.stop_all_confirm = false;
                                    cx.notify();
                                }),
                            ))
                            .child(button("stop-all-ok", "Stop All", t.warn).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.stop_all_confirm = false;
                                    this.post("/api/stop-all".into(), serde_json::json!({}));
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn answer(&mut self, nid: &str, text: String) {
        if needs::answer_ok(&text) {
            let (p, b) = needs::need_action(nid, NeedAction::Answer(text));
            self.post(p, b);
        }
    }

    /// The command bar of web/index.html `#cmdForm`.
    fn render_cmd(&mut self, bl: Pixels, br: Pixels, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = &self.theme;
        let names: Vec<String> = self
            .sel
            .iter()
            .filter_map(|id| self.console.workers.get(id).map(|w| w.name.clone()))
            .collect();
        let label = sendbox::target_label(&self.cmd.read(cx).text(), &names);
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(CMD_H))
            .px_3()
            .bg(t.panel)
            .rounded_bl(bl)
            .rounded_br(br)
            .border_t_1()
            .border_color(t.line)
            .child(div().text_color(t.accent).text_size(px(13.)).child(label))
            .child(
                div()
                    .flex_1()
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(6.))
                    .bg(t.bg)
                    .child(self.cmd.clone()),
            )
            .child(
                self.button("send", "Send", false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let text = this.cmd.read(cx).text();
                        let sel: Vec<String> = this.sel.iter().cloned().collect();
                        if let Some(body) = sendbox::send_body(&text, &sel) {
                            this.post("/api/send".into(), body);
                            this.cmd.update(cx, |i, cx| i.clear(cx));
                        }
                    })),
            )
            .into_any_element()
    }

    /// The top bar of web/index.html (`toolbar::toolbar`), with Open in Browser at the end.
    fn render_top(&self, top_left: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = &self.theme;
        let version = match self.console.version.as_deref() {
            // The app shows the server's web version, so the label is never stale.
            Some(v) => toolbar::version_label(v, Some(v)),
            None => toolbar::VersionLabel {
                text: String::new(),
                stale: false,
                title: String::new(),
            },
        };
        let state = ToolbarState {
            version,
            live: self.conn == ConnState::Up,
            view: self.view,
            advisor_label: self.console.workers.get("advisor").map(|w| {
                let agent = w.agent.as_deref().unwrap_or("claude");
                menus::REVIEWER_AGENTS
                    .iter()
                    .find(|a| a.id == agent)
                    .map(|a| dialogs::advisor_button_label(a.icon, a.label))
                    .unwrap_or_else(|| format!("Advisor: {agent} ▾"))
            }),
            theme: self.theme_mode,
            group_on: self.lanes.is_some(),
        };
        let url = sendbox::browser_url(&self.ep);
        toolbar::toolbar(t, &state, cx, |this: &mut Self, a, window, cx| {
            this.on_toolbar(a, window, cx)
        })
        .rounded_tl(top_left)
        .when(self.focus.is_some() || self.sel.len() == 1, |row| {
            row.child(
                self.button("toolbar-files", "Files", self.files.is_some())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.open_files(None, window, cx))),
            )
        })
        .child(
            div()
                .id("browser")
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(t.line)
                .cursor_pointer()
                .child("Open in Browser")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| cx.open_url(&url)),
        )
    }

    /// The title bar when the app draws the window frame (GNOME on Wayland): the top bar, then
    /// the window buttons. A press and a small move on the bar moves the window; a double press
    /// maximizes it. The toolbar buttons stop the press, so they never move the window.
    fn render_titlebar(
        &self,
        toolbar: impl IntoElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if !crate::frame::app_draws_frame(window) {
            return toolbar.into_any_element();
        }
        div()
            .id("titlebar")
            .flex()
            .items_start()
            // The same panel colour and bottom line as the toolbar, so the bar reaches the edge.
            .bg(self.theme.panel)
            .rounded_tl(crate::frame::content_radii(window).top_left)
            .rounded_tr(crate::frame::content_radii(window).top_right)
            .border_b_1()
            .border_color(self.theme.line)
            .child(div().flex_1().min_w_0().child(toolbar))
            .child(crate::frame::window_buttons(window, &self.theme).pt(px(7.)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, _| {
                    if e.click_count == 2 {
                        this.title_drag = None;
                        if window.window_controls().maximize {
                            window.zoom_window();
                        }
                        return;
                    }
                    this.title_drag = Some((f32::from(e.position.x), f32::from(e.position.y)));
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.title_drag = None),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, _| {
                let now = (f32::from(e.position.x), f32::from(e.position.y));
                if let Some(from) = this.title_drag
                    && e.pressed_button == Some(MouseButton::Left)
                    && crate::frame::drag_started(from, now)
                {
                    this.title_drag = None;
                    window.start_window_move();
                }
            }))
            .into_any_element()
    }

    /// A click in the top bar, the zoom control or on the version label.
    fn on_toolbar(&mut self, a: toolbar::Action, window: &mut Window, cx: &mut Context<Self>) {
        use toolbar::Action as A;
        self.pop = None;
        match a {
            A::Advisor => {
                let current = self
                    .console
                    .workers
                    .get("advisor")
                    .and_then(|w| w.agent.clone())
                    .or_else(|| Some("claude".into()));
                let (x, y) = crate::dialogs::seat_anchor(
                    f32::from(window.mouse_position().x),
                    self.area.get().1,
                );
                self.open_seat(SeatKind::Advisor { current }, x, y, window, cx);
            }
            A::ImportSessions => {
                let dialog = cx.new(|cx| ImportDialog::new(self.tx.clone(), cx));
                dialog.update(cx, |d, cx| d.set_theme(self.theme, cx));
                self.watch_dialog(&dialog, window, cx);
                self.dialog = Some(OpenDialog::Import(dialog));
                self.handle.focus(window, cx);
            }
            A::Hosts => {
                if self.hosts.is_none() {
                    self.init_hosts(window, cx);
                }
                if let Some(hosts) = &self.hosts {
                    hosts.update(cx, |h, cx| h.open_manager(cx));
                }
            }
            A::ViewTerminals | A::ViewFlow => {
                self.close_focus(window, cx);
                self.view = if a == A::ViewFlow {
                    ViewMode::Flow
                } else {
                    ViewMode::Terminals
                };
                self.flipped.clear();
                self.save_view();
            }
            A::GroupByHost => self.group_by_host(cx),
            A::FitAll => self.fit_all(cx),
            A::AutoLayout => {
                self.lanes = None;
                let ws: Vec<String> = self
                    .console
                    .workers
                    .values()
                    .filter(|w| w.role == ac_client::Role::Worker)
                    .map(|w| w.id.clone())
                    .collect();
                let adv = self.console.workers.contains_key("advisor");
                for (path, body) in toolbar::layout_requests(&ws, adv) {
                    self.post(path, body);
                }
                // Fit after the server moved the boxes (web: setTimeout 300 ms).
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let _ = this.update(cx, |this, cx| this.fit_all(cx));
                })
                .detach();
            }
            A::SelectAll => {
                self.sel = self
                    .console
                    .workers
                    .values()
                    .filter(|w| w.role == ac_client::Role::Worker)
                    .map(|w| w.id.clone())
                    .collect();
            }
            A::ClearSelection => self.sel.clear(),
            A::StopAll => self.stop_all_confirm = true,
            A::ZoomIn | A::ZoomOut => {
                let f = if a == A::ZoomIn {
                    toolbar::ZOOM_STEP
                } else {
                    1. / toolbar::ZOOM_STEP
                };
                let c = Pt {
                    x: self.viewport.0 / 2.,
                    y: self.viewport.1 / 2.,
                };
                self.cam.zoom_at(c, f);
            }
            A::Theme => {
                self.theme_mode = self.theme_mode.next();
                self.theme_dark = None;
                restore::save_theme(&mut self.store, self.theme_mode);
            }
            A::Version => return,
        }
        cx.notify();
    }

    /// The minimap (bottom left) and the zoom control (bottom right) of the canvas.
    fn render_overlays(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = &self.theme;
        let (vw, vh) = self.viewport;
        let mut out = Vec::new();
        let boxes: Vec<(Box2, ac_client::Status)> = self
            .console
            .workers
            .values()
            .map(|w| (self.rect(w), w.status))
            .collect();
        if let Some(m) = toolbar::mini_layout(&boxes, &self.cam, vw, vh) {
            out.push(
                div()
                    .id("mini")
                    .absolute()
                    .left(px(12.))
                    .bottom(px(12.))
                    .cursor_pointer()
                    .child(toolbar::minimap(t, &m))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let p = this.canvas_pt(pt(e.position));
                            let (vw, vh) = this.viewport;
                            let (x, y) = (p.x - 12., p.y - (vh - 12. - toolbar::MINI_H));
                            this.cam = toolbar::mini_click(&m, x, y, &this.cam, vw, vh);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        out.push(
            div()
                .absolute()
                .right(px(12.))
                .bottom(px(12.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(toolbar::zoom_control(
                    t,
                    self.cam.zoom,
                    cx,
                    |this: &mut Self, a, window, cx| this.on_toolbar(a, window, cx),
                ))
                .into_any_element(),
        );
        out
    }
}

impl Focusable for ConsoleApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.handle.clone()
    }
}

impl Render for ConsoleApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug_render("canvas");
        if self.hosts.is_none() && self.conn == ConnState::Up {
            self.init_hosts(window, cx);
        }
        if let Some(id) = &self.pending_shell
            && self.console.workers.contains_key(id)
        {
            let id = self.pending_shell.take().unwrap();
            self.open_focus(&id, window, cx);
        }
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        if self.theme_dark != Some(dark) {
            self.theme_dark = Some(dark);
            self.theme = self.theme_mode.resolve(dark);
            if let Some(hosts) = &self.hosts {
                hosts.update(cx, |h, cx| h.set_theme(self.theme, cx));
            }
            if let Some(viewer) = &self.files {
                viewer.update(cx, |v, cx| v.set_theme(self.theme, cx));
            }
            if let Some(form) = &self.add_worker {
                form.update(cx, |f, cx| f.set_theme(self.theme, cx));
            }
        }
        if let Some(error) = self.start_error.clone() {
            let title = self.render_titlebar(
                div()
                    .h(px(TOP_H))
                    .px_3()
                    .flex()
                    .items_center()
                    .child("Ayojak"),
                window,
                cx,
            );
            let mut retry = self.button(
                "startup-retry",
                if self.retrying {
                    "Retrying…"
                } else {
                    "Retry"
                },
                !self.retrying,
            );
            if !self.retrying {
                retry = retry.on_click(cx.listener(|this, _, _, cx| this.retry_start(cx)));
            }
            let body = div()
                .track_focus(&self.handle)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" {
                        this.retry_start(cx);
                    }
                }))
                .size_full()
                .flex()
                .flex_col()
                .bg(self.theme.bg)
                .map(|d| crate::frame::round(d, crate::frame::content_radii(window)))
                .text_color(self.theme.ink)
                .font_family(".SystemUIFont")
                .child(title)
                .child(
                    div()
                        .p_6()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::BOLD)
                                .child("Ayojak could not start"),
                        )
                        .child(div().text_color(self.theme.muted).child(error))
                        .child(retry),
                );
            return crate::frame::decorate(body.into_any_element(), window, &self.theme);
        }
        let (_, _, aw, ah) = self.area.get();
        self.viewport = if aw > 0. && ah > 0. {
            (aw, ah)
        } else {
            let vs = window.viewport_size();
            (
                f32::from(vs.width) - ASIDE_W,
                f32::from(vs.height) - TOP_H - CMD_H,
            )
        };
        self.cell_w = cell_width(TILE_FONT, window);
        if !self.fitted && self.received_snapshot {
            self.fitted = true;
            self.restore_canvas(window, cx);
        }
        self.schedule_canvas_save(cx);
        self.update_tiles(cx);
        self.poll_transcripts(cx);
        if let Some(f) = &self.focus {
            let fit = self.focus_fit();
            if f.read(cx).fit() != fit {
                f.update(cx, |f, _| f.set_fit(fit));
            }
        }
        let t = &self.theme;
        // The window frame has rounded corners: the elements at a corner round it themselves.
        let radii = crate::frame::content_radii(window);
        let top = self.render_top(radii.top_left, cx);
        let top = self.render_titlebar(top, window, cx);
        let root = div()
            .relative()
            .key_context("ConsoleApp")
            .track_focus(&self.handle)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .map(|d| crate::frame::round(d, radii))
            .text_color(t.ink)
            .font_family(".SystemUIFont")
            .child(top)
            .when(
                self.focus.is_none() && self.console.workers.values().any(|w| self.shows_flow(w)),
                |root| root.child(kpis::kpi_strip(&self.console, flow::now_ms(), &self.theme)),
            );
        let main: gpui::AnyElement = if let Some(f) = self.focus.clone() {
            let id = f.read(cx).id.clone();
            self.render_focus(&id, f, cx)
        } else {
            self.render_canvas(cx)
        };
        let aside = self.render_aside(window, cx);
        // Measure the main area at each paint. A new size or place renders again once.
        let area = self.area.clone();
        let me = cx.entity().downgrade();
        let measure = canvas(
            move |b, _, cx| {
                let v = (
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                );
                if area.get() != v {
                    area.set(v);
                    if let Some(me) = me.upgrade() {
                        cx.defer(move |cx| me.update(cx, |_, cx| cx.notify()));
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let cmdbar = self.render_cmd(radii.bottom_left, radii.bottom_right, cx);
        let body = root
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(main)
                            .child(measure),
                    )
                    .child(aside),
            )
            .child(cmdbar)
            .children(self.dialog.as_ref().map(|d| {
                let view = match d {
                    OpenDialog::Send(d) => d.clone().into_any_element(),
                    OpenDialog::Import(d) => d.clone().into_any_element(),
                    OpenDialog::Seat(d) => d.clone().into_any_element(),
                };
                div()
                    .id("dialog-overlay")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .map(|d| crate::frame::round(d, radii))
                    .occlude()
                    .child(view)
            }))
            .children(
                self.hosts
                    .as_ref()
                    .filter(|h| h.read(cx).is_open())
                    .cloned(),
            )
            .children(self.add_worker.as_ref().and_then(|f| f.read(cx).dialog()))
            .children(
                self.stop_all_confirm
                    .then(|| self.render_stop_all(radii, cx)),
            );
        let theme = self.theme;
        crate::frame::decorate(body.into_any_element(), window, &theme)
    }
}

/// "HH:MM" of a time in ms since 1970, in local time (web `hhmm`).
fn hhmm(at: f64) -> String {
    let secs = (at / 1000.) as i64;
    let off = local_offset_secs();
    let t = secs + off;
    let (h, m) = ((t / 3600).rem_euclid(24), (t / 60).rem_euclid(60));
    format!("{h:02}:{m:02}")
}

/// The offset of local time from UTC, read once from `date +%z`. 0 when unknown.
fn local_offset_secs() -> i64 {
    static OFF: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| {
        std::process::Command::new("date")
            .arg("+%z")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|z| {
                let z = z.trim();
                let sign = if z.starts_with('-') { -1 } else { 1 };
                let d = z.trim_start_matches(['+', '-']);
                let (h, m) = (
                    d.get(0..2)?.parse::<i64>().ok()?,
                    d.get(2..4)?.parse::<i64>().ok()?,
                );
                Some(sign * (h * 3600 + m * 60))
            })
            .unwrap_or(0)
    })
}
