//! `ConsoleApp`: the main window. A top bar, then the canvas with one box for
//! each worker. The same rules as `web/app.ts` and `web/canvas.ts`:
//! drag a title bar to move a box, drag the grip to resize it, drag the
//! background to pan, the wheel zooms at the pointer (Ctrl + wheel over a
//! terminal), double-click a title bar to open focus mode.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use ac_client::model::{Changed, Console};
use ac_client::{ClientEvent, Command, ConnState, Endpoint, NeedKind, Worker};
use ac_term::TermGrid;
use async_channel::Sender;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Window,
    div, prelude::*, px,
};

use crate::camera::{Box2, Camera, Pt};
use crate::input::{InputEvent, TextInput};
use crate::needs::{self, NeedAction};
use crate::sendbox;
use crate::term_view::{Fit, TermView, cell_width, line_height};
use crate::theme::{self, Theme};
use crate::tiles::Visibility;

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
}

pub struct ConsoleApp {
    pub console: Console,
    cam: Camera,
    conn: ConnState,
    tx: Sender<Command>,
    tiles: HashMap<String, Entity<TermView>>,
    vis: Visibility,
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
    theme: Theme,
    handle: FocusHandle,
    pub last_error: Option<String>,
    /// The start error of the console server (Electrobun error page). Retry clears it.
    pub start_error: Option<String>,
    /// The number of open needs, for the tray title.
    pub needs_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ep: Endpoint,
    /// The command bar input.
    cmd: Entity<TextInput>,
    /// The answer field of each question need, by need id.
    answers: HashMap<String, Entity<TextInput>>,
}

fn pt(p: Point<Pixels>) -> Pt {
    Pt {
        x: f32::from(p.x),
        y: f32::from(p.y),
    }
}

impl ConsoleApp {
    pub fn new(tx: Sender<Command>, ep: Endpoint, cx: &mut Context<Self>) -> Self {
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
        // A tick each second: tiles that left the screen unsubscribe after 2 s.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            console: Console::default(),
            cam: Camera::default(),
            conn: ConnState::Reconnecting,
            tx,
            tiles: HashMap::new(),
            vis: Visibility::default(),
            drag: None,
            local: HashMap::new(),
            sel: HashSet::new(),
            focus: None,
            viewport: (1400., 900.),
            show_details: false,
            cell_w: TILE_FONT * 0.6,
            fitted: false,
            theme: theme::dark(),
            handle: cx.focus_handle(),
            last_error: None,
            start_error: None,
            needs_count: Default::default(),
            ep,
            cmd,
            answers: HashMap::new(),
        }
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
            ClientEvent::State(e) => match self.console.apply(e) {
                Changed::All => {
                    // A snapshot follows a (re)connect: every terminal socket is new.
                    self.vis.reset();
                    for t in self.tiles.values() {
                        t.update(cx, |t, _| t.reset());
                    }
                    let ids: HashSet<String> = self.console.workers.keys().cloned().collect();
                    self.tiles.retain(|id, _| ids.contains(id));
                    if let Some(f) = &self.focus {
                        let id = f.read(cx).id.clone();
                        if ids.contains(&id) {
                            f.update(cx, |f, _| f.reset());
                            self.subscribe_focus(&id, cx);
                        } else {
                            self.focus = None;
                        }
                    }
                    cx.notify();
                }
                Changed::Removed(id) => {
                    if self.vis.remove(&id) {
                        let _ = self
                            .tx
                            .try_send(Command::UnsubscribeTerm { id: id.clone() });
                    }
                    self.tiles.remove(&id);
                    self.sel.remove(&id);
                    if self.focus.as_ref().is_some_and(|f| f.read(cx).id == id) {
                        self.focus = None;
                    }
                    cx.notify();
                }
                _ => cx.notify(),
            },
            ClientEvent::Term { id, bytes } => {
                crate::debug_render("term-bytes");
                if let Some(f) = &self.focus
                    && f.read(cx).id == id
                {
                    f.update(cx, |v, cx| v.feed(&bytes, cx));
                } else if let Some(t) = self.tiles.get(&id) {
                    t.update(cx, |v, cx| v.feed(&bytes, cx));
                }
            }
            ClientEvent::TermClosed { id } => {
                crate::debug_render("term-closed");
                // The server ended the socket (for example the tmux session is gone).
                // Try again after 2 s, as the web UI does.
                self.vis.closed(&id, Instant::now());
                cx.notify();
            }
            ClientEvent::Connection(s) => {
                self.conn = s;
                cx.notify();
            }
            ClientEvent::PostFailed { path, error } => {
                self.last_error = Some(format!("{path}: {error}"));
                cx.notify();
            }
        }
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
        if !self.console.workers.contains_key(id) {
            return;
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
        let fh = view.read(cx).focus_handle_ref().clone();
        fh.focus(window, cx);
        self.focus = Some(view);
        self.subscribe_focus(id, cx);
        cx.notify();
    }

    fn subscribe_focus(&self, id: &str, _cx: &mut Context<Self>) {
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

    pub fn focused_id(&self, cx: &App) -> Option<String> {
        self.focus.as_ref().map(|f| f.read(cx).id.clone())
    }

    // ---------- pointer ----------

    fn on_bg_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag = Some(Drag::Pan {
            start: pt(e.position),
            orig: self.cam,
        });
        cx.notify();
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let p = pt(e.position);
        let z = self.cam.zoom;
        match d {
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

    fn on_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Move {
                id, moved: true, ..
            }) => {
                if let Some(b) = self.local.remove(&id) {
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
        let dy = match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y),
            ScrollDelta::Lines(l) => l.y,
        };
        if dy == 0. {
            return;
        }
        // Up (positive) zooms in, as the web canvas (deltaY < 0).
        let f = if dy > 0. { 1.1 } else { 1. / 1.1 };
        let p = pt(e.position);
        self.cam.zoom_at(
            Pt {
                x: p.x,
                y: p.y - TOP_H,
            },
            f,
        );
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key == "escape" && k.modifiers.shift && self.focus.is_some() {
            self.close_focus(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.focus.is_some() || k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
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

    /// Subscribe the tiles on screen and unsubscribe the ones off screen.
    fn update_tiles(&mut self, cx: &mut Context<Self>) {
        let view = self.cam.visible(self.viewport.0, self.viewport.1);
        let focus_id = self.focused_id(cx);
        let visible: HashSet<String> = self
            .console
            .workers
            .values()
            .filter(|w| !w.is_linked() && Some(&w.id) != focus_id.as_ref())
            .filter(|w| self.rect(w).intersects(&view))
            .map(|w| w.id.clone())
            .collect();
        let (sub, unsub) = self.vis.update(&visible, Instant::now());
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
        let id_down = id.clone();
        let head = head.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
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
            div()
                .flex_1()
                .m(px(TILE_MARGIN * z))
                .p(px(8. * z))
                .rounded(px(6. * z))
                .bg(t.grid)
                .text_size(px(12. * z))
                .text_color(t.muted)
                .child("Linked session: runs in its own terminal")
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(head)
            .child(body)
            .child(grip)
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
            .child(body)
            .child(strip)
            .into_any_element()
    }

    /// The fit of the focus terminal: below the top bar and the focus header,
    /// above the strip, left of the details panel when it is open.
    fn focus_fit(&self) -> Fit {
        Fit::Window {
            top: TOP_H + 36. + 30. + CMD_H,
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
            .children(boxes)
            .when(empty || self.start_error.is_some(), |d| {
                d.child(div().p_4().text_color(t.muted).child(match (&self.start_error, self.conn) {
                    (Some(e), _) => format!("Agent Console could not start. {e} Fix it, then use Retry in the tray menu."),
                    (None, ConnState::Up) => "No workers yet.".into(),
                    (None, ConnState::Reconnecting) => "Connecting to the console…".into(),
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
        let feed = self
            .section("Activity")
            .children(c.activity.iter().rev().take(200).map(|a| {
                div()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .text_size(px(12.))
                    .child(format!("{}  {}", hhmm(a.at), a.text))
            }));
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
            .child(needs_sec)
            .child(sel_sec)
            .child(feed)
            .into_any_element()
    }

    fn answer(&mut self, nid: &str, text: String) {
        if needs::answer_ok(&text) {
            let (p, b) = needs::need_action(nid, NeedAction::Answer(text));
            self.post(p, b);
        }
    }

    /// The command bar of web/index.html `#cmdForm`.
    fn render_cmd(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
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

    fn render_top(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = &self.theme;
        let (dot, label) = match self.conn {
            ConnState::Up => (t.ok, "● live"),
            ConnState::Reconnecting => (t.warn, "● offline"),
        };
        let ver = self
            .console
            .version
            .clone()
            .map(|v| format!("v{v}"))
            .unwrap_or_default();
        let needs = self.console.needs.len();
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(TOP_H))
            .px_3()
            .bg(t.panel)
            .border_b_1()
            .border_color(t.line)
            .text_size(px(13.))
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child("Agent Console"),
            )
            .child(div().text_color(t.muted).text_size(px(12.)).child(ver))
            .child(div().text_color(dot).text_size(px(12.)).child(label))
            .child(div().flex_1())
            .when(needs > 0, |d| {
                d.child(
                    div()
                        .px_2()
                        .rounded_full()
                        .bg(t.warn)
                        .text_color(gpui::white())
                        .child(format!("Needs You {needs}")),
                )
            })
            .child({
                let url = sendbox::browser_url(&self.ep);
                div()
                    .id("browser")
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(6.))
                    .cursor_pointer()
                    .child("Open in Browser")
                    .on_click(move |_, _, cx| cx.open_url(&url))
            })
            .child(
                div()
                    .id("fit")
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(6.))
                    .cursor_pointer()
                    .child("Fit All")
                    .on_click(cx.listener(|this, _, _, cx| this.fit_all(cx))),
            )
            .child(
                div()
                    .text_color(t.muted)
                    .text_size(px(12.))
                    .child(format!("{}%", (self.cam.zoom * 100.).round())),
            )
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
        let vs = window.viewport_size();
        self.viewport = (
            f32::from(vs.width) - ASIDE_W,
            f32::from(vs.height) - TOP_H - CMD_H,
        );
        self.cell_w = cell_width(TILE_FONT, window);
        if !self.fitted && !self.console.workers.is_empty() {
            self.fitted = true;
            let b: Vec<Box2> = self.boxes().into_iter().map(|(_, b)| b).collect();
            self.cam = Camera::fit(&b, self.viewport.0, self.viewport.1);
        }
        self.update_tiles(cx);
        let t = &self.theme;
        let top = self.render_top(cx);
        let root = div()
            .key_context("ConsoleApp")
            .track_focus(&self.handle)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.ink)
            .font_family(".SystemUIFont")
            .child(top);
        let main: gpui::AnyElement = if let Some(f) = self.focus.clone() {
            let id = f.read(cx).id.clone();
            self.render_focus(&id, f, cx)
        } else {
            self.render_canvas(cx)
        };
        let aside = self.render_aside(window, cx);
        let cmdbar = self.render_cmd(cx);
        root.child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(div().flex_1().min_w_0().flex().flex_col().child(main))
                .child(aside),
        )
        .child(cmdbar)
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
