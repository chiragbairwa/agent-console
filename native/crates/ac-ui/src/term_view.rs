//! `TermView`: one live terminal of a worker, drawn from a `TermGrid`.
//!
//! GPUI draws the whole view each frame. The view asks for a new frame only
//! when the grid has damage, so a quiet terminal costs no frames.

use ac_client::Command;
use ac_term::{Cell, Damage, Rgb, TermGrid};
use async_channel::Sender;
use gpui::{
    Context, FocusHandle, Focusable, Font, Hsla, KeyDownEvent, Pixels, Rgba, StyledText, TextRun,
    UnderlineStyle, Window, div, font, prelude::*, px,
};

use crate::keys::encode_key;

/// The monospace font of each system.
pub fn mono_font() -> Font {
    let family = if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    };
    font(family)
}

pub struct TermView {
    pub id: String,
    grid: TermGrid,
    font_size: f32,
    tx: Sender<Command>,
    focus: FocusHandle,
    /// The size in cells that the server knows.
    sent: (u16, u16),
}

impl TermView {
    pub fn new(
        id: String,
        grid: TermGrid,
        font_size: f32,
        tx: Sender<Command>,
        cx: &mut Context<Self>,
    ) -> Self {
        let sent = (grid.cols(), grid.rows());
        Self {
            id,
            grid,
            font_size,
            tx,
            focus: cx.focus_handle(),
            sent,
        }
    }

    /// Feed bytes from the server. Asks for a frame only when a row changed.
    pub fn feed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let cursor = self.grid.cursor();
        self.grid.feed(bytes);
        if self.grid.take_damage() != Damage::None || self.grid.cursor() != cursor {
            cx.notify();
        }
    }

    fn line_height(&self) -> f32 {
        (self.font_size * 1.25).round()
    }

    fn cell_width(&self, window: &Window) -> f32 {
        let ts = window.text_system();
        let id = ts.resolve_font(&mono_font());
        ts.ch_width(id, px(self.font_size))
            .map(f32::from)
            .unwrap_or(self.font_size * 0.6)
    }

    /// Resize the grid and the PTY when the view size in cells changed.
    fn fit(&mut self, window: &Window) {
        let size = window.viewport_size();
        let cols = (f32::from(size.width) / self.cell_width(window))
            .floor()
            .max(2.0) as u16;
        let rows = (f32::from(size.height) / self.line_height())
            .floor()
            .max(1.0) as u16;
        if (cols, rows) != self.sent {
            self.grid.resize(cols, rows);
            self.sent = (cols, rows);
            let _ = self.tx.try_send(Command::Resize {
                id: self.id.clone(),
                cols,
                rows,
            });
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bytes) = encode_key(&ev.keystroke, self.grid.app_cursor()) {
            let _ = self.tx.try_send(Command::Typing {
                id: self.id.clone(),
            });
            let _ = self.tx.try_send(Command::Input {
                id: self.id.clone(),
                bytes,
            });
            cx.stop_propagation();
        }
    }
}

impl Focusable for TermView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

fn hsla(c: Rgb) -> Hsla {
    Rgba {
        r: c.r as f32 / 255.,
        g: c.g as f32 / 255.,
        b: c.b as f32 / 255.,
        a: 1.,
    }
    .into()
}

/// One row as text plus style runs. Cells with the same style share one run.
pub fn row_runs(
    cells: impl Iterator<Item = Cell>,
    cursor_col: Option<u16>,
    base: &Font,
) -> (String, Vec<TextRun>) {
    let mut text = String::new();
    let mut runs: Vec<TextRun> = Vec::new();
    let mut last: Option<(Rgb, Rgb, bool, bool, bool)> = None;
    for mut c in cells {
        if cursor_col == Some(c.col) {
            std::mem::swap(&mut c.fg, &mut c.bg);
        }
        let ch = if c.ch == '\0' { ' ' } else { c.ch };
        let key = (c.fg, c.bg, c.bold, c.italic, c.underline);
        let len = ch.len_utf8();
        text.push(ch);
        match (last, runs.last_mut()) {
            (Some(k), Some(r)) if k == key => r.len += len,
            _ => {
                let mut f = base.clone();
                if c.bold {
                    f.weight = gpui::FontWeight::BOLD;
                }
                if c.italic {
                    f.style = gpui::FontStyle::Italic;
                }
                runs.push(TextRun {
                    len,
                    font: f,
                    color: hsla(c.fg),
                    background_color: Some(hsla(c.bg)),
                    underline: c.underline.then(|| UnderlineStyle {
                        thickness: px(1.),
                        color: None,
                        wavy: false,
                    }),
                    strikethrough: None,
                });
                last = Some(key);
            }
        }
    }
    (text, runs)
}

impl Render for TermView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit(window);
        let base = mono_font();
        let lh: Pixels = px(self.line_height());
        let (ccol, crow) = self.grid.cursor();
        let rows = (0..self.grid.rows()).map(|r| {
            let cursor = (r == crow && self.grid.cursor_visible()).then_some(ccol);
            let (text, runs) = row_runs(self.grid.cells(r), cursor, &base);
            div()
                .h(lh)
                .whitespace_nowrap()
                .child(StyledText::new(text).with_runs(runs))
        });
        div()
            .id("term")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .overflow_hidden()
            .bg(hsla(ac_term::DEFAULT_BG))
            .font(base.clone())
            .text_size(px(self.font_size))
            .line_height(lh)
            .children(rows)
    }
}
