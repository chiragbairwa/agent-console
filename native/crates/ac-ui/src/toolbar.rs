//! The top bar, the auto layout, the version label and the minimap.
//! The same items, labels and order as the top bar in `web/index.html` and `web/app.ts`.

use std::rc::Rc;

use ac_client::Status;
use gpui::{
    Context, FontWeight, Hsla, InteractiveElement, MouseButton, MouseDownEvent, ParentElement,
    SharedString, Styled, Window, div, px,
};

use crate::camera::{Box2, Camera};
use crate::restore::View;
use crate::theme::{Theme, ThemeMode, status_color};

// ---------- the version label (web/version.ts) ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionLabel {
    pub text: String,
    pub stale: bool,
    pub title: String,
}

/// The label of the app version. The window can show an old page: then the label says so.
pub fn version_label(page: &str, server: Option<&str>) -> VersionLabel {
    match server {
        Some(s) if !s.is_empty() && s != page => VersionLabel {
            text: format!("v{page} · reload for v{s}"),
            stale: true,
            title: format!("This page is v{page}. The server is v{s}. Click to reload."),
        },
        _ => VersionLabel {
            text: format!("v{page}"),
            stale: false,
            title: format!("Ayojak v{page}"),
        },
    }
}

// ---------- Auto Layout (web/app.ts, bLayout) ----------

const AX: f64 = 1400.;
const AY: f64 = 1000.;
const R: f64 = 1150.;

/// `Math.round` of JavaScript: halves go up.
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// The new place of the advisor and each worker. The workers go on an ellipse
/// around the advisor. The first worker is at the top. `workers` has the ids of the
/// boxes with role `worker`, in order.
pub fn auto_layout(workers: &[String], has_advisor: bool) -> Vec<(String, i64, i64)> {
    let mut out = Vec::new();
    if has_advisor {
        out.push((
            "advisor".to_string(),
            (AX - 380.) as i64,
            (AY - 300.) as i64,
        ));
    }
    let n = workers.len().max(1) as f64;
    for (i, id) in workers.iter().enumerate() {
        let ang = -std::f64::consts::FRAC_PI_2 + i as f64 * 2. * std::f64::consts::PI / n;
        out.push((
            id.clone(),
            js_round(AX + ang.cos() * R * 1.2 - 380.) as i64,
            js_round(AY + ang.sin() * R * 0.8 - 300.) as i64,
        ));
    }
    out
}

/// The move request of each box for Auto Layout (`bLayout` in web/app.ts).
pub fn layout_requests(workers: &[String], has_advisor: bool) -> Vec<(String, serde_json::Value)> {
    auto_layout(workers, has_advisor)
        .into_iter()
        .map(|(id, x, y)| {
            (
                format!("/api/workers/{id}/move"),
                serde_json::json!({ "x": x, "y": y }),
            )
        })
        .collect()
}

/// The zoom factor of the `+` and `−` buttons (`zIn`, `zOut` in web/app.ts).
pub const ZOOM_STEP: f32 = 1.15;

// ---------- the minimap (web/canvas.ts, drawMini) ----------

pub const MINI_W: f32 = 180.;
pub const MINI_H: f32 = 110.;
const MINI_PAD: f32 = 200.;

#[derive(Clone, Debug, PartialEq)]
pub struct MiniRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub status: Status,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mini {
    pub rects: Vec<MiniRect>,
    /// The visible part of the canvas, in minimap pixels.
    pub view: Box2,
    pub scale: f32,
    /// The world point of the top left corner of the minimap.
    pub bx: f32,
    pub by: f32,
}

/// The geometry of the minimap. `None` when there is no box. `vw`, `vh` are the viewport size.
pub fn mini_layout(boxes: &[(Box2, Status)], cam: &Camera, vw: f32, vh: f32) -> Option<Mini> {
    if boxes.is_empty() {
        return None;
    }
    let (mut x1, mut y1, mut x2, mut y2) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (b, _) in boxes {
        x1 = x1.min(b.x);
        y1 = y1.min(b.y);
        x2 = x2.max(b.x + b.w);
        y2 = y2.max(b.y + b.h);
    }
    let (bx, by) = (x1 - MINI_PAD, y1 - MINI_PAD);
    let s = (MINI_W / (x2 - x1 + MINI_PAD * 2.)).min(MINI_H / (y2 - y1 + MINI_PAD * 2.));
    Some(Mini {
        rects: boxes
            .iter()
            .map(|(b, st)| MiniRect {
                x: (b.x - bx) * s,
                y: (b.y - by) * s,
                w: b.w * s,
                h: b.h * s,
                status: *st,
            })
            .collect(),
        view: Box2 {
            x: (-cam.x / cam.zoom - bx) * s,
            y: (-cam.y / cam.zoom - by) * s,
            w: vw / cam.zoom * s,
            h: vh / cam.zoom * s,
        },
        scale: s,
        bx,
        by,
    })
}

/// The camera after a click at `(x, y)` in the minimap: the clicked world point goes to the middle.
pub fn mini_click(m: &Mini, x: f32, y: f32, cam: &Camera, vw: f32, vh: f32) -> Camera {
    let (wx, wy) = (x / m.scale + m.bx, y / m.scale + m.by);
    Camera {
        zoom: cam.zoom,
        x: vw / 2. - wx * cam.zoom,
        y: vh / 2. - wy * cam.zoom,
    }
}

/// The camera as a saved view, and back.
pub fn view_of(c: &Camera) -> View {
    View {
        x: c.x as f64,
        y: c.y as f64,
        z: c.zoom as f64,
    }
}

pub fn camera_of(v: &View) -> Camera {
    Camera {
        zoom: v.z as f32,
        x: v.x as f32,
        y: v.y as f32,
    }
}

/// The minimap element: 180 x 110, with the boxes and the frame of the view.
/// The caller places it at the bottom left, 12 px from the edges, and handles the click
/// with `mini_click` (the click position is relative to the element).
pub fn minimap(t: &Theme, m: &Mini) -> gpui::Div {
    let mut d = div()
        .relative()
        .w(px(MINI_W))
        .h(px(MINI_H))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(t.line)
        .bg(t.panel.opacity(0.9));
    for r in &m.rects {
        d = d.child(
            div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .rounded(px(2.))
                .bg(status_color(t, r.status).opacity(0.75)),
        );
    }
    d.child(
        div()
            .absolute()
            .left(px(m.view.x))
            .top(px(m.view.y))
            .w(px(m.view.w))
            .h(px(m.view.h))
            .border(px(1.5))
            .border_color(t.accent),
    )
}

// ---------- the top bar (web/index.html) ----------

/// What a click in the top bar asks for. The main agent handles each one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The version label: reload when it is stale.
    Version,
    ViewTerminals,
    ViewFlow,
    Advisor,
    /// Auto, Light, Dark, Auto. Save the choice with `restore::save_theme`.
    Theme,
    Hosts,
    ImportSessions,
    FitAll,
    AutoLayout,
    GroupByHost,
    SelectAll,
    ClearSelection,
    /// Ask first, then stop every session on the canvas (`POST /api/stop-all`).
    StopAll,
    ZoomIn,
    ZoomOut,
}

/// True when the app has a native screen for the action. For the other actions
/// the app opens the web UI in the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    Terminals,
    Flow,
}

/// The data of the top bar.
#[derive(Clone, Debug)]
pub struct ToolbarState {
    pub version: VersionLabel,
    pub live: bool,
    pub view: ViewMode,
    /// The Advisor button is hidden until the app knows an advisor agent.
    pub advisor_label: Option<String>,
    pub theme: ThemeMode,
    pub group_on: bool,
}

/// The text and the hint of each button, in the order of the web top bar.
pub const BUTTONS: &[(Action, &str, &str)] = &[
    (
        Action::Advisor,
        "Advisor",
        "Choose which agent is the advisor",
    ),
    (
        Action::Theme,
        "Theme: Auto",
        "Theme: follow the system, light, or dark",
    ),
    (
        Action::Hosts,
        "Hosts",
        "Manage the machines that run workers",
    ),
    (
        Action::ImportSessions,
        "Import Sessions",
        "Pull in Claude sessions running in your own terminals",
    ),
    (Action::FitAll, "Fit All", "Fit all (F)"),
    (Action::AutoLayout, "Auto Layout", ""),
    (
        Action::GroupByHost,
        "Group by Host",
        "Put the boxes in one lane for each host",
    ),
    (Action::SelectAll, "Select All", "Select all workers (A)"),
    (Action::ClearSelection, "Clear Selection", ""),
    (
        Action::StopAll,
        "Stop All",
        "Stop all the AI sessions and tmux terminals on the canvas",
    ),
];

/// The text of the Stop All confirmation. The web page shows the same text.
pub const STOP_ALL_TEXT: &str = "This will stop all the AI sessions and tmux terminals currently opened in the canvas. Linked sessions in your own terminal tabs keep running. You can restart each box later.";

/// The text of the connection pill.
pub fn conn_text(live: bool) -> &'static str {
    if live { "● live" } else { "● offline" }
}

/// The percent text of the zoom control.
pub fn zoom_label(zoom: f32) -> String {
    format!("{}%", (zoom * 100.).round() as i32)
}

type Handler<V> = Rc<dyn Fn(&mut V, Action, &mut Window, &mut Context<V>)>;

fn tb<V: 'static>(
    t: &Theme,
    id: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    action: Action,
    handler: &Handler<V>,
    cx: &mut Context<V>,
) -> gpui::Stateful<gpui::Div> {
    let accent = t.accent;
    let h = handler.clone();
    div()
        .id(id)
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(if on { t.accent } else { t.line })
        .bg(t.panel)
        .text_color(t.ink)
        .cursor_pointer()
        .hover(move |s| s.border_color(accent))
        .child(label.into())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                h(this, action, w, cx);
            }),
        )
}

fn seg_button<V: 'static>(
    t: &Theme,
    id: &'static str,
    label: &'static str,
    on: bool,
    action: Action,
    handler: &Handler<V>,
    cx: &mut Context<V>,
) -> gpui::Stateful<gpui::Div> {
    let h = handler.clone();
    div()
        .id(id)
        .px(px(12.))
        .py(px(4.))
        .bg(if on { t.accent } else { t.panel })
        .text_color(if on { gpui::white() } else { t.muted })
        .cursor_pointer()
        .child(label)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                h(this, action, w, cx);
            }),
        )
}

fn legend_item(
    t: &Theme,
    color: Hsla,
    dashed: bool,
    thick: bool,
    label: &'static str,
) -> gpui::Div {
    let mut line = div()
        .w(px(22.))
        .h(px(0.))
        .border_t(px(if thick { 3. } else { 2. }))
        .border_color(color);
    if dashed {
        line = line.border_dashed();
    }
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_color(t.muted)
        .child(line)
        .child(label)
}

/// The top bar row. `on` gets each click. It runs with the view of the caller.
pub fn toolbar<V: 'static>(
    t: &Theme,
    s: &ToolbarState,
    cx: &mut Context<V>,
    on: impl Fn(&mut V, Action, &mut Window, &mut Context<V>) + 'static,
) -> gpui::Div {
    let handler: Handler<V> = Rc::new(on);
    let ver_color = if s.version.stale { t.run } else { t.muted };
    let version = {
        let h = handler.clone();
        let mut d = div()
            .id("tb-ver")
            .text_size(px(11.))
            .text_color(ver_color)
            .pr(px(6.))
            .child(s.version.text.clone());
        if s.version.stale {
            d = d.cursor_pointer().underline().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, w, cx| {
                    h(this, Action::Version, w, cx);
                }),
            );
        }
        d
    };
    let seg = div()
        .flex()
        .overflow_hidden()
        .rounded(px(7.))
        .border_1()
        .border_color(t.line)
        .child(crate::frame::segment(
            seg_button(
                t,
                "tb-term",
                "Terminals",
                s.view == ViewMode::Terminals,
                Action::ViewTerminals,
                &handler,
                cx,
            ),
            0,
            2,
            6.,
        ))
        .child(crate::frame::segment(
            seg_button(
                t,
                "tb-flow",
                "Flow",
                s.view == ViewMode::Flow,
                Action::ViewFlow,
                &handler,
                cx,
            ),
            1,
            2,
            6.,
        ));
    let mut row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .bg(t.panel)
        .border_b_1()
        .border_color(t.line)
        .text_size(px(13.))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::BOLD)
                .text_color(t.ink)
                .mr(px(4.))
                .child("Ayojak"),
        )
        .child(version)
        .child(
            div()
                .text_size(px(12.))
                .mr(px(6.))
                .text_color(if s.live { t.ok } else { t.warn })
                .child(conn_text(s.live)),
        )
        .child(seg);
    for (i, (action, label, _title)) in BUTTONS.iter().enumerate() {
        let id: &'static str = [
            "tb-adv",
            "tb-theme",
            "tb-hosts",
            "tb-import",
            "tb-fit",
            "tb-layout",
            "tb-group",
            "tb-all",
            "tb-clear",
            "tb-stopall",
        ][i];
        let text: SharedString = match action {
            Action::Theme => s.theme.label().into(),
            Action::Advisor => {
                let Some(label) = &s.advisor_label else {
                    continue;
                };
                label.clone().into()
            }
            _ => (*label).into(),
        };
        let on = *action == Action::GroupByHost && s.group_on;
        let b = tb(t, id, text, on, *action, &handler, cx);
        row = row.child(if *action == Action::StopAll {
            b.text_color(t.warn).border_color(t.warn)
        } else {
            b
        });
    }
    row.child(
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .ml_auto()
            .text_size(px(12.))
            .child(legend_item(t, t.line, false, false, "advisor link"))
            .child(legend_item(t, t.you, true, false, "your link"))
            .child(legend_item(t, t.accent, false, true, "talking now")),
    )
}

/// The zoom control: `−`, the percent, `+`. The caller places it at the bottom right.
pub fn zoom_control<V: 'static>(
    t: &Theme,
    zoom: f32,
    cx: &mut Context<V>,
    on: impl Fn(&mut V, Action, &mut Window, &mut Context<V>) + 'static,
) -> gpui::Div {
    let handler: Handler<V> = Rc::new(on);
    let ib = |id: &'static str, label: &'static str, a: Action, cx: &mut Context<V>| {
        let h = handler.clone();
        let (ink, hover) = (t.ink, t.accent.opacity(0.14));
        div()
            .id(id)
            .px(px(6.))
            .rounded(px(5.))
            .text_color(t.muted)
            .cursor_pointer()
            .hover(move |s| s.text_color(ink).bg(hover))
            .child(label)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    h(this, a, w, cx);
                }),
            )
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .p(px(3.))
        .rounded(px(8.))
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .child(ib("z-out", "−", Action::ZoomOut, cx))
        .child(
            div()
                .min_w(px(44.))
                .flex()
                .justify_center()
                .text_color(t.muted)
                .child(zoom_label(zoom)),
        )
        .child(ib("z-in", "+", Action::ZoomIn, cx))
}
