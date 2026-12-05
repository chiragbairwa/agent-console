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

/// How the view gets its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// Fill the window below a header of `top` and left of a panel of `right`
    /// screen pixels, and resize the PTY (focus mode).
    Window { top: f32, right: f32 },
    /// A canvas tile: the owner sets the grid size and the zoom (`set_tile`).
    Tile,
}

pub struct OpenDocument(pub String);
impl gpui::EventEmitter<OpenDocument> for TermView {}

pub struct TermView {
    pub id: String,
    grid: TermGrid,
    font_size: f32,
    tx: Sender<Command>,
    focus: FocusHandle,
    /// The size in cells that the server knows.
    sent: (u16, u16),
    fit: Fit,
    /// The canvas zoom of a tile. 1 in focus mode.
    scale: f32,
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
            fit: Fit::Window { top: 0., right: 0. },
            scale: 1.,
        }
    }

    pub fn fit(&self) -> Fit {
        self.fit
    }

    pub fn set_fit(&mut self, fit: Fit) {
        self.fit = fit;
    }

    pub fn with_fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// Tile: the canvas zoom and the grid size. `send` = tell the PTY. Only a
    /// box with a saved size does that, as in the web UI.
    pub fn set_tile(&mut self, scale: f32, cols: u16, rows: u16, send: bool) {
        self.scale = scale;
        if (cols, rows) != (self.grid.cols(), self.grid.rows()) {
            self.grid.resize(cols, rows);
        }
        if send && (cols, rows) != self.sent {
            self.sent = (cols, rows);
            let _ = self.tx.try_send(Command::Resize {
                id: self.id.clone(),
                cols,
                rows,
            });
        }
    }

    /// True when `set_tile` with these values would change something. Updating an
    /// entity during a render makes GPUI draw another frame, so call `set_tile` only then.
    pub fn tile_differs(&self, scale: f32, cols: u16, rows: u16, send: bool) -> bool {
        self.scale != scale
            || (cols, rows) != (self.grid.cols(), self.grid.rows())
            || (send && (cols, rows) != self.sent)
    }

    /// A new socket: start from an empty screen. The server sends a fresh screen.
    pub fn reset(&mut self) {
        self.grid = TermGrid::new(self.grid.cols(), self.grid.rows(), self.grid.scrollback());
        self.sent = (0, 0);
    }

    pub fn grid_size(&self) -> (u16, u16) {
        (self.grid.cols(), self.grid.rows())
    }

    /// Feed bytes from the server. Asks for a frame only when a row changed.
    pub fn feed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let cursor = self.grid.cursor();
        self.grid.feed(bytes);
        if self.grid.take_damage() != Damage::None || self.grid.cursor() != cursor {
            cx.notify();
        }
    }

    /// Focus mode: resize the grid and the PTY when the size in cells changed.
    fn fit_window(&mut self, window: &Window) {
        let Fit::Window { top, right } = self.fit else {
            return;
        };
        let size = window.viewport_size();
        let cols = ((f32::from(size.width) - right - 8.) / cell_width(self.font_size, window))
            .floor()
            .max(2.0) as u16;
        let rows = ((f32::from(size.height) - top - 8.) / line_height(self.font_size))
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

    /// Give the current size to the PTY again (for example when focus mode closes).
    pub fn resend_size(&mut self) {
        let (cols, rows) = self.grid_size();
        self.sent = (cols, rows);
        let _ = self.tx.try_send(Command::Resize {
            id: self.id.clone(),
            cols,
            rows,
        });
    }

    pub fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus
    }

    /// Paste text as typed input (bracketed when the app asks for it).
    pub fn paste(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = crate::keys::paste_bytes(text, self.grid.bracketed_paste());
        self.grid.scroll_to_bottom();
        let _ = self.tx.try_send(Command::Typing {
            id: self.id.clone(),
        });
        let _ = self.tx.try_send(Command::Input {
            id: self.id.clone(),
            bytes,
        });
        cx.notify();
    }

    fn on_scroll(&mut self, e: &gpui::ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Ctrl + wheel zooms the canvas: let the event go to the canvas.
        if e.modifiers.control {
            return;
        }
        let lines = match e.delta {
            gpui::ScrollDelta::Lines(l) => (l.y * 3.).round() as i32,
            gpui::ScrollDelta::Pixels(p) => {
                (f32::from(p.y) / (line_height(self.font_size) * self.scale)).round() as i32
            }
        };
        if lines != 0 {
            self.grid.scroll(lines);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        // Paste: Ctrl+Shift+V (Cmd+V on macOS).
        let paste = (k.key == "v" && k.modifiers.control && k.modifiers.shift)
            || (cfg!(target_os = "macos") && k.key == "v" && k.modifiers.platform);
        if paste {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                self.paste(&text, cx);
            }
            cx.stop_propagation();
            return;
        }
        // Shift+Esc leaves focus mode: the canvas handles it.
        if k.key == "escape" && k.modifiers.shift {
            return;
        }
        if let Some(bytes) = encode_key(&ev.keystroke, self.grid.app_cursor()) {
            if self.grid.is_scrolled() {
                self.grid.scroll_to_bottom();
                cx.notify();
            }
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

/// The line height of a terminal font size.
pub fn line_height(font_size: f32) -> f32 {
    (font_size * 1.2).round().max(1.)
}

/// The cell width of the monospace font at a font size.
pub fn cell_width(font_size: f32, window: &Window) -> f32 {
    let ts = window.text_system();
    let id = ts.resolve_font(&mono_font());
    ts.ch_width(id, px(font_size))
        .map(f32::from)
        .unwrap_or(font_size * 0.6)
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

/// Quote native file paths as shell words. Control characters could end a paste.
pub fn dropped_paths(paths: &[std::path::PathBuf]) -> Option<String> {
    let paths = paths
        .iter()
        .filter_map(|p| p.to_str())
        .filter(|p| !p.is_empty() && !p.bytes().any(|b| b.is_ascii_control()));
    let mut text = String::new();
    for path in paths {
        if path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_/.~@%+=:,-".contains(&b))
        {
            text.push_str(path);
        } else {
            text.push_str(&ac_core::shq::shq(path));
        }
        text.push(' ');
    }
    (!text.is_empty()).then_some(text)
}

impl Render for TermView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug_render("term");
        self.fit_window(window);
        let base = mono_font();
        let size = self.font_size * self.scale;
        let lh: Pixels = px(line_height(self.font_size) * self.scale);
        let (ccol, crow) = self.grid.cursor();
        let rows = (0..self.grid.rows()).map(|r| {
            let cursor = (r == crow && self.grid.cursor_visible() && !self.grid.is_scrolled())
                .then_some(ccol);
            let (text, runs) = row_runs(self.grid.cells(r), cursor, &base);
            let links = if matches!(self.fit, Fit::Window { .. }) {
                crate::files_view::doc_link_ranges(&text)
            } else {
                Vec::new()
            };
            let styled = StyledText::new(text).with_runs(runs);
            let content = if links.is_empty() {
                styled.into_any_element()
            } else {
                let (ranges, paths): (Vec<_>, Vec<_>) = links.into_iter().unzip();
                let me = cx.entity();
                gpui::InteractiveText::new(("doc-row", r as usize), styled)
                    .on_click(ranges, move |i, _, cx| {
                        me.update(cx, |_, cx| cx.emit(OpenDocument(paths[i].clone())));
                    })
                    .into_any_element()
            };
            div().h(lh).whitespace_nowrap().child(content)
        });
        div()
            .id("term")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_drop(cx.listener(|this, files: &gpui::ExternalPaths, _, cx| {
                if let Some(text) = dropped_paths(files.paths()) {
                    this.paste(&text, cx);
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .size_full()
            .overflow_hidden()
            .p(px(4. * self.scale))
            .bg(hsla(ac_term::DEFAULT_BG))
            .font(base.clone())
            .text_size(px(size))
            .line_height(lh)
            .children(rows)
    }
}
