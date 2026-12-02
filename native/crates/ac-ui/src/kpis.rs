//! The KPI strip of the Flow view (`kpiData`, `renderKpis` and `kpiCard` in `web/flow.ts`).
//! The numbers come from pure functions. The caller gives the time (`now`, ms since 1970).

use ac_client::model::Console;
use ac_client::{NeedKind, Role, Status, Worker};
use gpui::{
    AnyView, AppContext, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};

use crate::flow::{self, current, dur, parse_track, step_dur};
use crate::theme::{self, Theme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kpi {
    /// "running", "steps", "needs", "longest" or "done".
    pub key: &'static str,
    pub label: &'static str,
    pub value: String,
    /// The small text after the value (the name of the agent for "longest"). Empty when none.
    pub sub: String,
    /// The tile shows the warning colour.
    pub warn: bool,
}

/// The status as the web shows it in text (kebab-case).
pub fn status_text(s: Status) -> &'static str {
    match s {
        Status::Running => "running",
        Status::NeedsYou => "needs-you",
        Status::Waiting => "waiting",
        Status::Done => "done",
        Status::Idle => "idle",
        Status::Stopped => "stopped",
        Status::Unknown => "unknown",
    }
}

fn workers_of(c: &Console) -> Vec<&Worker> {
    c.workers
        .values()
        .filter(|w| w.role == Role::Worker)
        .collect()
}

/// The five tiles, in the order of the web strip.
pub fn kpi_data(c: &Console, now: f64) -> Vec<Kpi> {
    let ws = workers_of(c);
    let (mut done, mut total) = (0usize, 0usize);
    // The agent name and the time of the longest running step.
    let mut longest: Option<(String, f64)> = None;
    for w in &ws {
        let Some(t) = c.steps.get(&w.id).and_then(parse_track) else {
            continue;
        };
        total += t.steps.len();
        done += t
            .steps
            .iter()
            .filter(|s| s.status == flow::StepStatus::Completed)
            .count();
        if let Some(a) = current(&t).and_then(|s| s.started_at) {
            let ms = now - a;
            if longest.as_ref().is_none_or(|(_, best)| ms > *best) {
                longest = Some((w.name.clone(), ms));
            }
        }
    }
    let asking = c
        .needs
        .iter()
        .filter(|n| n.kind != NeedKind::Waiting)
        .count();
    let running = ws.iter().filter(|w| w.status == Status::Running).count();
    let finished = ws
        .iter()
        .filter(|w| matches!(w.status, Status::Done | Status::Idle))
        .count();
    vec![
        Kpi {
            key: "running",
            label: "Agents Running",
            value: format!("{running} / {}", ws.len()),
            sub: String::new(),
            warn: false,
        },
        Kpi {
            key: "steps",
            label: "Steps Done",
            value: format!("{done} / {total}"),
            sub: String::new(),
            warn: false,
        },
        Kpi {
            key: "needs",
            label: "Needs You",
            value: asking.to_string(),
            sub: String::new(),
            warn: asking > 0,
        },
        Kpi {
            key: "longest",
            label: "Longest Step",
            value: longest.as_ref().map_or("—".to_string(), |(_, ms)| dur(*ms)),
            sub: longest.map(|(n, _)| n).unwrap_or_default(),
            warn: false,
        },
        Kpi {
            key: "done",
            label: "Finished",
            value: finished.to_string(),
            sub: String::new(),
            warn: false,
        },
    ]
}

/// What an agent does now, in the hover list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// The text of the current step and its time (can be empty).
    Step { text: String, dur: String },
    /// No current step: the status text.
    Status(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentRow {
    pub name: String,
    pub status: Status,
    /// Steps done.
    pub done: usize,
    /// Steps in all.
    pub total: usize,
    pub what: What,
}

/// The hover card of a KPI tile.
#[derive(Clone, Debug, PartialEq)]
pub enum KpiCard {
    /// Title "Needs You": (agent name, text) per open request. Empty: "Nothing waits on you."
    Needs { rows: Vec<(String, String)> },
    /// Title "All Agents", sub "Current step of each agent". Empty: "No workers yet."
    Agents { rows: Vec<AgentRow> },
}

pub const NEEDS_EMPTY: &str = "Nothing waits on you.";
pub const AGENTS_EMPTY: &str = "No workers yet.";
pub const AGENTS_SUB: &str = "Current step of each agent";

/// The hover card for the tile `key`. The "needs" tile gets the list of requests. The others get the agent list.
pub fn kpi_card(key: &str, c: &Console, now: f64) -> KpiCard {
    let ws = workers_of(c);
    if key == "needs" {
        let rows = c
            .needs
            .iter()
            .filter(|n| n.kind != NeedKind::Waiting)
            .map(|n| {
                let name = ws
                    .iter()
                    .find(|w| w.id == n.id)
                    .map_or(n.id.clone(), |w| w.name.clone());
                (name, n.text.clone())
            })
            .collect();
        return KpiCard::Needs { rows };
    }
    let rows = ws
        .iter()
        .map(|w| {
            let t = c.steps.get(&w.id).and_then(parse_track);
            let done = t.as_ref().map_or(0, |t| {
                t.steps
                    .iter()
                    .filter(|s| s.status == flow::StepStatus::Completed)
                    .count()
            });
            let total = t.as_ref().map_or(0, |t| t.steps.len());
            let what = match t.as_ref().and_then(current) {
                Some(s) => What::Step {
                    text: s.text.clone(),
                    dur: step_dur(s, now),
                },
                None => What::Status(status_text(w.status).to_string()),
            };
            AgentRow {
                name: w.name.clone(),
                status: w.status,
                done,
                total,
                what,
            }
        })
        .collect();
    KpiCard::Agents { rows }
}

// ---------- GPUI ----------

/// The hover card as a view (for `.tooltip(...)`).
pub struct KpiCardView {
    pub card: KpiCard,
    pub theme: Theme,
}

impl Render for KpiCardView {
    fn render(&mut self, _w: &mut gpui::Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        kpi_card_el(&self.card, &self.theme)
    }
}

/// The content of a KPI hover card.
pub fn kpi_card_el(card: &KpiCard, t: &Theme) -> gpui::Div {
    let head = |s: &str| {
        div()
            .text_size(px(13.))
            .font_weight(FontWeight::BOLD)
            .child(s.to_string())
    };
    let mut list = div().flex().flex_col().mt(px(4.));
    match card {
        KpiCard::Needs { rows } => {
            let mut d = flow::card_shell(t).child(head("Needs You"));
            if rows.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.muted)
                        .child(NEEDS_EMPTY),
                );
            }
            for (name, text) in rows {
                list = list.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .py(px(2.))
                        .text_size(px(12.))
                        .child(div().w(px(14.)).flex_none().text_color(t.run).child("⚠"))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .child(div().font_weight(FontWeight::BOLD).child(name.clone()))
                                .child(text.clone()),
                        ),
                );
            }
            d = d.child(list);
            d
        }
        KpiCard::Agents { rows } => {
            let mut d = flow::card_shell(t).child(head("All Agents")).child(
                div()
                    .text_size(px(11.))
                    .text_color(t.muted)
                    .mt(px(2.))
                    .mb(px(6.))
                    .child(AGENTS_SUB),
            );
            if rows.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.muted)
                        .child(AGENTS_EMPTY),
                );
            }
            for r in rows {
                let what = match &r.what {
                    What::Step { text, dur } => div().flex().gap(px(4.)).child(text.clone()).child(
                        div()
                            .text_size(px(11.))
                            .text_color(t.muted)
                            .child(dur.clone()),
                    ),
                    What::Status(s) => div()
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(s.clone()),
                };
                list = list.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .py(px(2.))
                        .items_start()
                        .text_size(px(12.))
                        .child(
                            div()
                                .size(px(9.))
                                .mt(px(4.))
                                .flex_none()
                                .rounded_full()
                                .bg(theme::status_color(t, r.status)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::BOLD)
                                                .child(r.name.clone()),
                                        )
                                        .child(format!("· {}/{}", r.done, r.total))
                                        .flex()
                                        .gap(px(4.)),
                                )
                                .child(what),
                        ),
                );
            }
            d = d.child(list);
            d
        }
    }
}

/// The KPI strip: five tiles in a row (`#kpis`). Each tile shows its hover card as a tooltip.
/// The caller shows the strip only when at least one box shows its flow.
pub fn kpi_strip(c: &Console, now: f64, t: &Theme) -> impl IntoElement + use<> {
    let mut row = div()
        .flex()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .bg(t.bg)
        .border_b_1()
        .border_color(t.line);
    for k in kpi_data(c, now) {
        let card = kpi_card(k.key, c, now);
        let border = if k.warn { t.warn.opacity(0.6) } else { t.line };
        let mut value = div().flex().items_baseline().child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::BOLD)
                .text_color(if k.warn { t.warn } else { t.ink })
                .child(k.value.clone()),
        );
        if !k.sub.is_empty() {
            value = value.child(
                div()
                    .ml(px(8.))
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(k.sub.clone()),
            );
        }
        row = row.child(
            div()
                .id(SharedString::from(format!("kpi-{}", k.key)))
                .flex_1()
                .min_w_0()
                .bg(t.panel)
                .border_1()
                .border_color(border)
                .rounded(px(10.))
                .px(px(12.))
                .py(px(6.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(k.label.to_uppercase()),
                )
                .child(value)
                .tooltip(move |_, cx| {
                    let card = card.clone();
                    AnyView::from(cx.new(|_| KpiCardView {
                        card,
                        theme: theme::dark(),
                    }))
                }),
        );
    }
    row
}
