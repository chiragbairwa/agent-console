//! The wires between boxes. The same rules as `web/canvas.ts`: a cubic bezier
//! from the centre of box a to the centre of box b, and a pulse dot that runs
//! along the wire. All functions here are pure, so the tests need no window.

use std::collections::HashSet;

use ac_client::Link;
use serde_json::{Value, json};

use crate::camera::{Box2, Pt, hit_test};

/// How long a pulse dot runs from one box to the other, in ms.
pub const PULSE_MS: f32 = 900.;
/// How long a wire stays in the talk style after a pulse, in ms.
pub const TALK_MS: f32 = 2500.;
/// The radius of the pulse dot, in world pixels.
pub const PULSE_R: f32 = 7.;
/// The hit distance of a wire, in screen pixels.
pub const HIT_PX: f32 = 6.;
/// The dash of a wire made by you (`stroke-dasharray:7 6`), in world pixels.
pub const DASH: (f32, f32) = (7., 6.);
/// The size of the port circle, in world pixels.
pub const PORT_SIZE: f32 = 16.;

/// The two control points and the ends of a cubic bezier.
pub type Curve = [Pt; 4];

/// The key of a link. It does not depend on the order of the two ids.
pub fn link_key(a: &str, b: &str) -> String {
    let mut v = [a, b];
    v.sort();
    v.join("~")
}

/// The point where a wire joins a box: centre x, top plus half the height (60 at most).
pub fn centre(b: &Box2) -> Pt {
    Pt {
        x: b.x + b.w / 2.,
        y: b.y + (b.h / 2.).min(60.),
    }
}

/// The wire from box `a` to box `b`. The control points sit at the middle x.
pub fn curve(a: &Box2, b: &Box2) -> Curve {
    let (p, q) = (centre(a), centre(b));
    let mx = (p.x + q.x) / 2.;
    [p, Pt { x: mx, y: p.y }, Pt { x: mx, y: q.y }, q]
}

/// The same curve in screen pixels.
pub fn map_curve(c: &Curve, f: impl Fn(Pt) -> Pt) -> Curve {
    [f(c[0]), f(c[1]), f(c[2]), f(c[3])]
}

/// The point of the curve at parameter `t` from 0 to 1.
pub fn point_at(c: &Curve, t: f32) -> Pt {
    let u = 1. - t;
    let (w0, w1, w2, w3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
    Pt {
        x: w0 * c[0].x + w1 * c[1].x + w2 * c[2].x + w3 * c[3].x,
        y: w0 * c[0].y + w1 * c[1].y + w2 * c[2].y + w3 * c[3].y,
    }
}

/// `n + 1` points on the curve, from start to end.
pub fn flatten(c: &Curve, n: usize) -> Vec<Pt> {
    (0..=n).map(|i| point_at(c, i as f32 / n as f32)).collect()
}

fn dist(a: Pt, b: Pt) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// The distance from point `p` to the segment `a`-`b`.
pub fn dist_to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l2 = dx * dx + dy * dy;
    if l2 == 0. {
        return dist(p, a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0., 1.);
    dist(
        p,
        Pt {
            x: a.x + t * dx,
            y: a.y + t * dy,
        },
    )
}

/// The distance from point `p` to the curve. The curve is sampled in 48 steps.
pub fn distance_to_curve(c: &Curve, p: Pt) -> f32 {
    flatten(c, 48)
        .windows(2)
        .map(|w| dist_to_segment(p, w[0], w[1]))
        .fold(f32::MAX, f32::min)
}

/// The key of the nearest wire within `tol` of `p`. All values are in the same unit.
pub fn hit_link(curves: &[(String, Curve)], p: Pt, tol: f32) -> Option<String> {
    curves
        .iter()
        .map(|(k, c)| (k, distance_to_curve(c, p)))
        .filter(|(_, d)| *d <= tol)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k.clone())
}

/// The point at a fraction of the arc length (like `getPointAtLength`).
pub fn point_at_fraction(c: &Curve, f: f32) -> Pt {
    let pts = flatten(c, 64);
    let total: f32 = pts.windows(2).map(|w| dist(w[0], w[1])).sum();
    if total == 0. {
        return pts[0];
    }
    let mut want = f.clamp(0., 1.) * total;
    for w in pts.windows(2) {
        let l = dist(w[0], w[1]);
        if want <= l && l > 0. {
            let t = want / l;
            return Pt {
                x: w[0].x + (w[1].x - w[0].x) * t,
                y: w[0].y + (w[1].y - w[0].y) * t,
            };
        }
        want -= l;
    }
    pts[pts.len() - 1]
}

/// The position of the pulse dot `elapsed_ms` after the pulse started.
/// `rev` is true when the sender is the end b of the wire. None when the pulse is over.
pub fn pulse_pos(c: &Curve, elapsed_ms: f32, rev: bool) -> Option<Pt> {
    if !(0. ..PULSE_MS).contains(&elapsed_ms) {
        return None;
    }
    let p = elapsed_ms / PULSE_MS;
    Some(point_at_fraction(c, if rev { 1. - p } else { p }))
}

/// True while a wire is in the talk style.
pub fn is_talking(age_ms: f32) -> bool {
    (0. ..TALK_MS).contains(&age_ms)
}

/// How to stroke a wire (`.wire`, `.wire.you`, `.wire.talk`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireStyle {
    /// The accent colour. Otherwise the line colour, or the you colour when `you`.
    pub accent: bool,
    pub you: bool,
    pub dashed: bool,
    pub width: f32,
}

/// A talk wire keeps the dash of a wire made by you, as the CSS does.
pub fn wire_style(by: &str, talk: bool) -> WireStyle {
    let you = by == "you";
    WireStyle {
        accent: talk,
        you,
        dashed: you,
        width: if talk { 3. } else { 2. },
    }
}

/// True when a box is not linked to the selection (web `dimForSel`).
pub fn dimmed(sel: &HashSet<String>, links: &[Link], id: &str) -> bool {
    if sel.is_empty() || sel.contains(id) {
        return false;
    }
    !links
        .iter()
        .any(|l| (sel.contains(&l.a) && l.b == id) || (sel.contains(&l.b) && l.a == id))
}

/// The port circle of a box, in world pixels (`right:-8px; top:18px`).
pub fn port_rect(b: &Box2) -> Box2 {
    Box2 {
        x: b.x + b.w - PORT_SIZE / 2.,
        y: b.y + 18.,
        w: PORT_SIZE,
        h: PORT_SIZE,
    }
}

/// The temporary wire while a port drag runs: from the right edge of the box to the pointer.
pub fn connect_line(b: &Box2, to: Pt) -> (Pt, Pt) {
    (
        Pt {
            x: b.x + b.w,
            y: b.y + 26.,
        },
        to,
    )
}

/// The box under the pointer on drop. None on the source box or on the background.
pub fn drop_target(boxes: &[(String, Box2)], from: &str, world: Pt) -> Option<String> {
    hit_test(boxes, world).filter(|id| id != from)
}

/// The body of `POST /api/links` for a new link.
pub fn connect_body(a: &str, b: &str) -> (String, Value) {
    (
        "/api/links".into(),
        json!({ "a": a, "b": b, "op": "connect" }),
    )
}

/// The body of `POST /api/links` for Cut Connection.
pub fn cut_body(a: &str, b: &str) -> (String, Value) {
    ("/api/links".into(), json!({ "a": a, "b": b, "op": "cut" }))
}

/// The caption of the link popup.
pub fn link_caption(a_name: &str, b_name: &str, by: &str) -> String {
    format!("{a_name} ↔ {b_name} · made by {by}")
}

/// The only item of the link popup.
pub const CUT_LABEL: &str = "Cut Connection";
