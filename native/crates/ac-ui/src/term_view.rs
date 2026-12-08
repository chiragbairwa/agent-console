//! `TermView`: one live terminal of a worker, drawn from a `TermGrid`.
//!
//! GPUI draws the whole view each frame. The view asks for a new frame only
//! when the grid has damage, so a quiet terminal costs no frames.

use std::rc::Rc;

use ac_client::Command;
use ac_term::{Cell, Damage, MouseAction, MouseButton, MouseMods, Rgb, TermGrid};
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
    /// The window position of the terminal element, measured at each paint (for mouse reports).
    origin: Rc<std::cell::Cell<(f32, f32)>>,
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
            origin: Rc::new(std::cell::Cell::new((0., 0.))),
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
        if self.feed_quiet(bytes) {
            cx.notify();
        }
    }

    /// Feed bytes and ask for no frame. True when a row or the cursor changed. The canvas uses it
    /// for the boxes and repaints them together (B6).
    pub fn feed_quiet(&mut self, bytes: &[u8]) -> bool {
        let cursor = self.grid.cursor();
        self.grid.feed(bytes);
        self.grid.take_damage() != Damage::None || self.grid.cursor() != cursor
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

    /// The grid cell under a window point.
    fn cell_of(&self, p: gpui::Point<Pixels>, window: &Window) -> (u16, u16) {
        cell_at(
            f32::from(p.x),
            f32::from(p.y),
            self.origin.get(),
            4. * self.scale,
            cell_width(self.font_size, window) * self.scale,
            line_height(self.font_size) * self.scale,
            self.grid.cols(),
            self.grid.rows(),
        )
    }

    /// Send a mouse report when the app asked for the mouse (K5). True when it was sent.
    fn report(
        &mut self,
        button: MouseButton,
        action: MouseAction,
        p: gpui::Point<Pixels>,
        mods: &gpui::Modifiers,
        window: &Window,
    ) -> bool {
        let (col, row) = self.cell_of(p, window);
        let Some(bytes) = self
            .grid
            .mouse_report(button, action, col, row, mouse_mods(mods))
        else {
            return false;
        };
        let _ = self.tx.try_send(Command::Input {
            id: self.id.clone(),
            bytes,
        });
        true
    }

    /// Focus mode only: a tile on the canvas keeps clicks for the canvas. Shift keeps the click
    /// local, as in xterm.js.
    fn reports_clicks(&self, mods: &gpui::Modifiers) -> bool {
        matches!(self.fit, Fit::Window { .. }) && !mods.shift
    }

    fn on_mouse_down(
        &mut self,
        e: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if e.button == gpui::MouseButton::Left {
            self.focus.focus(window, cx);
        }
        if let Some(b) = mouse_button(e.button)
            && self.reports_clicks(&e.modifiers)
        {
            self.report(b, MouseAction::Press, e.position, &e.modifiers, window);
        }
    }

    fn on_mouse_up(&mut self, e: &gpui::MouseUpEvent, window: &mut Window, _: &mut Context<Self>) {
        if let Some(b) = mouse_button(e.button)
            && self.reports_clicks(&e.modifiers)
        {
            self.report(b, MouseAction::Release, e.position, &e.modifiers, window);
        }
    }

    fn on_mouse_move(
        &mut self,
        e: &gpui::MouseMoveEvent,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        if let Some(b) = e.pressed_button.and_then(mouse_button)
            && self.reports_clicks(&e.modifiers)
        {
            self.report(b, MouseAction::Motion, e.position, &e.modifiers, window);
        }
    }

    fn on_scroll(&mut self, e: &gpui::ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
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
        // tmux runs with `mouse on`: the wheel goes to tmux, which scrolls its history (K5).
        let (col, row) = self.cell_of(e.position, window);
        if let Some(bytes) = wheel_bytes(&self.grid, lines, col, row, mouse_mods(&e.modifiers)) {
            let _ = self.tx.try_send(Command::Input {
                id: self.id.clone(),
                bytes,
            });
            cx.stop_propagation();
            return;
        }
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

/// The grid cell under a window point. `origin` is the window position of the terminal element,
/// `pad` its padding, and `cell_w` and `line_h` the cell size on screen. The result stays in the grid.
#[allow(clippy::too_many_arguments)]
pub fn cell_at(
    x: f32,
    y: f32,
    origin: (f32, f32),
    pad: f32,
    cell_w: f32,
    line_h: f32,
    cols: u16,
    rows: u16,
) -> (u16, u16) {
    let index = |v: f32, size: f32, count: u16| {
        let i = if size > 0. { (v / size).floor() } else { 0. };
        i.clamp(0., f32::from(count.saturating_sub(1))) as u16
    };
    (
        index(x - origin.0 - pad, cell_w, cols),
        index(y - origin.1 - pad, line_h, rows),
    )
}

/// The mouse reports for `lines` wheel steps (positive = up), or `None` when the app asked for no
/// mouse reports. Then the view scrolls its own history.
pub fn wheel_bytes(
    grid: &TermGrid,
    lines: i32,
    col: u16,
    row: u16,
    mods: MouseMods,
) -> Option<Vec<u8>> {
    if lines == 0 {
        return None;
    }
    let button = if lines > 0 {
        MouseButton::WheelUp
    } else {
        MouseButton::WheelDown
    };
    let one = grid.mouse_report(button, MouseAction::Press, col, row, mods)?;
    Some(one.repeat(lines.unsigned_abs() as usize))
}

fn mouse_mods(m: &gpui::Modifiers) -> MouseMods {
    MouseMods {
        shift: m.shift,
        alt: m.alt,
        ctrl: m.control,
    }
}

fn mouse_button(b: gpui::MouseButton) -> Option<MouseButton> {
    match b {
        gpui::MouseButton::Left => Some(MouseButton::Left),
        gpui::MouseButton::Middle => Some(MouseButton::Middle),
        gpui::MouseButton::Right => Some(MouseButton::Right),
        _ => None,
    }
}

/// The canvas repaints its boxes at most once in this time while sessions stream (B6). Each frame
/// builds the whole window again, and a box with a small font gains nothing from more frames.
pub const TILE_REPAINT: std::time::Duration = std::time::Duration::from_millis(200);

/// The wait before the next repaint of a box: `None` = repaint now.
pub fn repaint_delay(
    last: Option<std::time::Instant>,
    now: std::time::Instant,
    min: std::time::Duration,
) -> Option<std::time::Duration> {
    let since = now.saturating_duration_since(last?);
    (since < min).then(|| min - since)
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
    let (text, runs, _) = row_runs_at(cells, cursor_col, base);
    (text, runs)
}

/// The grid place of one style run: the first column and the number of columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunCols {
    pub col: u16,
    pub span: u16,
}

/// `row_runs`, plus the grid columns of each run. The view places each run at its column, so
/// a change of style (a selection, an italic word) never moves the text after it: the shaped
/// width of a run can differ a little from its number of cells.
pub fn row_runs_at(
    cells: impl Iterator<Item = Cell>,
    cursor_col: Option<u16>,
    base: &Font,
) -> (String, Vec<TextRun>, Vec<RunCols>) {
    let mut text = String::new();
    let mut runs: Vec<TextRun> = Vec::new();
    let mut cols: Vec<RunCols> = Vec::new();
    let mut last: Option<(Rgb, Rgb, bool, bool, bool)> = None;
    for mut c in cells {
        if cursor_col == Some(c.col) {
            std::mem::swap(&mut c.fg, &mut c.bg);
        }
        let ch = if c.ch == '\0' { ' ' } else { c.ch };
        let key = (c.fg, c.bg, c.bold, c.italic, c.underline);
        let len = ch.len_utf8();
        text.push(ch);
        // A run reaches to the column of this cell: a wide character before it takes two.
        if let Some(rc) = cols.last_mut() {
            rc.span = c.col.saturating_sub(rc.col);
        }
        match (last, runs.last_mut()) {
            (Some(k), Some(r)) if k == key => {
                r.len += len;
                if let Some(rc) = cols.last_mut() {
                    rc.span += 1;
                }
            }
            _ => {
                cols.push(RunCols {
                    col: c.col,
                    span: 1,
                });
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
    (text, runs, cols)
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
        let origin = self.origin.clone();
        let cw = cell_width(size, window);
        let rows = (0..self.grid.rows()).map(|r| {
            let cursor = (r == crow && self.grid.cursor_visible() && !self.grid.is_scrolled())
                .then_some(ccol);
            let (text, runs, cols) = row_runs_at(self.grid.cells(r), cursor, &base);
            let links = if matches!(self.fit, Fit::Window { .. }) {
                crate::files_view::doc_link_ranges(&text)
            } else {
                Vec::new()
            };
            // Each run sits at its grid column, with a background of exactly its cells.
            let mut start = 0;
            let mut row = div().relative().h(lh).w_full().whitespace_nowrap();
            for (i, (mut run, rc)) in runs.into_iter().zip(cols).enumerate() {
                let end = start + run.len;
                let slice = text[start..end].to_string();
                let bg = run.background_color.take();
                let styled = StyledText::new(slice).with_runs(vec![run]);
                // The parts of the links in this run, in the bytes of the run.
                let (ranges, paths): (Vec<_>, Vec<_>) = links
                    .iter()
                    .filter(|(l, _)| l.start < end && l.end > start)
                    .map(|(l, p)| {
                        (
                            l.start.max(start) - start..l.end.min(end) - start,
                            p.clone(),
                        )
                    })
                    .unzip();
                let content = if ranges.is_empty() {
                    styled.into_any_element()
                } else {
                    let me = cx.entity();
                    gpui::InteractiveText::new(("doc-run", r as usize * 4096 + i), styled)
                        .on_click(ranges, move |k, _, cx| {
                            me.update(cx, |_, cx| cx.emit(OpenDocument(paths[k].clone())));
                        })
                        .into_any_element()
                };
                row = row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(rc.col as f32 * cw))
                        .w(px(rc.span as f32 * cw))
                        .h(lh)
                        .when_some(bg, |d, bg| d.bg(bg))
                        .child(content),
                );
                start = end;
            }
            row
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
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(gpui::MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(gpui::MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(gpui::MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .size_full()
            .overflow_hidden()
            .p(px(4. * self.scale))
            .bg(hsla(ac_term::DEFAULT_BG))
            // The same radius as the terminal area of a box. GPUI does not clip to the rounded
            // corners of a parent, so this background rounds its own corners.
            .rounded(px(6. * self.scale))
            .font(base.clone())
            .text_size(px(size))
            .line_height(lh)
            .relative()
            .child(
                gpui::canvas(
                    move |b, _, _| origin.set((f32::from(b.origin.x), f32::from(b.origin.y))),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(rows)
    }
}
