//! Group by Host: one lane for each host. The same layout as `web/lanes.ts`.
//! The layout is pure. `lane_frames` paints the frames.

use gpui::{Hsla, ParentElement, Styled, div, px};

use crate::theme::Theme;

pub const LANE_PAD: f32 = 60.;
pub const LANE_HEAD: f32 = 40.;
pub const BOX_GAP: f32 = 60.;
pub const LANE_GAP: f32 = 160.;
pub const PER_ROW: usize = 3;
pub const BOX_W: f32 = 760.;
pub const BOX_H: f32 = 560.;

/// The host colours of `web/app.ts` when a host has no colour of its own.
pub const HOST_COLORS: [u32; 6] = [0xe0802b, 0x2b9fe0, 0x2bb673, 0xd6457a, 0x8a6ee0, 0xc2a21f];

#[derive(Clone, Debug, PartialEq)]
pub struct LaneWorker {
    pub id: String,
    pub host: Option<String>,
    /// `advisor`, `reviewer` or `worker`.
    pub role: String,
    pub w: Option<f32>,
    pub h: Option<f32>,
}

impl LaneWorker {
    pub fn new(id: &str, host: Option<&str>, role: &str) -> LaneWorker {
        LaneWorker {
            id: id.into(),
            host: host.map(Into::into),
            role: role.into(),
            w: None,
            h: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub host: String,
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub id: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Layout {
    pub moves: Vec<Move>,
    pub lanes: Vec<Lane>,
}

fn rank(w: &LaneWorker) -> u8 {
    match w.role.as_str() {
        "advisor" => 0,
        "reviewer" => 1,
        _ => 2,
    }
}

/// One lane for each host that has a worker. The local lane is first.
pub fn lane_layout(workers: &[LaneWorker], hosts: &[(String, String)]) -> Layout {
    let mut groups: Vec<(String, String, Vec<&LaneWorker>)> =
        vec![("local".into(), "This computer".into(), vec![])];
    for (id, name) in hosts {
        if let Some(g) = groups.iter_mut().find(|g| &g.0 == id) {
            // Same as a JS Map: a later name replaces the name.
            g.1 = name.clone();
        } else {
            groups.push((id.clone(), name.clone(), vec![]));
        }
    }
    for w in workers {
        let k = match w.host.as_deref() {
            None | Some("") => "local",
            Some(h) => h,
        };
        // The advisor and the reviewer always stay on this computer.
        let g = if w.role == "advisor" || w.role == "reviewer" {
            "local"
        } else {
            k
        };
        match groups.iter_mut().find(|x| x.0 == g) {
            Some(x) => x.2.push(w),
            None => groups.push((g.into(), g.into(), vec![w])),
        }
    }
    let mut out = Layout::default();
    let mut y = 0.;
    for (host, name, mut list) in groups {
        if list.is_empty() {
            continue;
        }
        // A stable sort keeps the order of the list inside one rank.
        list.sort_by_key(|w| rank(w));
        let mut row_y = y + LANE_PAD + LANE_HEAD;
        let mut inner: f32 = 0.;
        for row in list.chunks(PER_ROW) {
            let mut x = LANE_PAD;
            let mut row_h: f32 = 0.;
            for w in row {
                out.moves.push(Move {
                    id: w.id.clone(),
                    x,
                    y: row_y,
                });
                x += w.w.unwrap_or(BOX_W) + BOX_GAP;
                row_h = row_h.max(w.h.unwrap_or(BOX_H));
            }
            inner = inner.max(x - BOX_GAP - LANE_PAD);
            row_y += row_h + BOX_GAP;
        }
        let h = row_y - BOX_GAP + LANE_PAD - y;
        out.lanes.push(Lane {
            host,
            name,
            x: 0.,
            y,
            w: LANE_PAD * 2. + inner,
            h,
        });
        y += h + LANE_GAP;
    }
    out
}

/// The colour of a host: its own safe colour, else one of `HOST_COLORS` by the sum of its id chars.
pub fn host_color(id: &str, own: Option<&str>) -> Hsla {
    if let Some(c) = own.and_then(parse_hex) {
        return c;
    }
    let n: u32 = id.chars().map(|c| c as u32).sum();
    rgb(HOST_COLORS[n as usize % HOST_COLORS.len()])
}

fn rgb(v: u32) -> Hsla {
    gpui::rgb(v).into()
}

fn parse_hex(s: &str) -> Option<Hsla> {
    let h = s.strip_prefix('#')?;
    let v = match h.len() {
        6 => u32::from_str_radix(h, 16).ok()?,
        3 => {
            let n = u32::from_str_radix(h, 16).ok()?;
            let (r, g, b) = ((n >> 8) & 15, (n >> 4) & 15, n & 15);
            (r * 17) << 16 | (g * 17) << 8 | (b * 17)
        }
        _ => return None,
    };
    Some(rgb(v))
}

/// What a lane frame shows.
pub struct LaneView {
    pub lane: Lane,
    pub color: Hsla,
    /// `local` or the state of the host (`unknown` when not known).
    pub state: String,
}

/// The frames of the lanes, in world pixels. The caller places the result under the boxes
/// and applies `zoom` and the pan offset `(ox, oy)` of the screen. The frames take no mouse input.
pub fn lane_frames(t: &Theme, lanes: &[LaneView], zoom: f32, ox: f32, oy: f32) -> Vec<gpui::Div> {
    // The first lane is painted last in the web page, so it ends up lowest. Same order here.
    lanes
        .iter()
        .rev()
        .map(|l| {
            let c = l.color;
            let z = zoom;
            div()
                .absolute()
                .left(px(ox + l.lane.x * z))
                .top(px(oy + l.lane.y * z))
                .w(px(l.lane.w * z))
                .h(px(l.lane.h * z))
                .rounded(px(18. * z))
                .border(px((2. * z).max(1.)))
                .border_dashed()
                .border_color(c.opacity(0.45))
                .bg(c.opacity(0.05))
                .child(
                    div()
                        .absolute()
                        .left(px(LANE_PAD * z))
                        .top(px(LANE_PAD * z))
                        .h(px(LANE_HEAD * z))
                        .flex()
                        .items_center()
                        .gap(px(12. * z))
                        .text_size(px(26. * z))
                        .text_color(t.ink)
                        .child(div().w(px(18. * z)).h(px(18. * z)).rounded_full().bg(c))
                        .child(l.lane.name.clone())
                        .child(
                            div()
                                .text_size(px(20. * z))
                                .text_color(t.muted)
                                .child(l.state.clone()),
                        ),
                )
        })
        .collect()
}
