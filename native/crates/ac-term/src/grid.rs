//! `TermGrid`: a terminal screen that takes raw bytes from the server.
//!
//! The grid keeps a hash of each visible row. `take_damage` compares the
//! hashes with the last call, so it lists only the rows whose content changed.
//! The cursor is not damage: the view draws the cursor itself.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor, StdSyncHandler};

/// One colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// One visible cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// The grid column. A wide character takes two columns, so after one the
    /// index in `cells()` and the column differ.
    pub col: u16,
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// A mouse button, or one step of the wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

/// What the mouse did. `Motion` is a move while `button` is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// The modifier keys held during a mouse event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseMods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// The rows that changed since the last `take_damage` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Damage {
    None,
    Full,
    Rows(Vec<u16>),
}

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct TermGrid {
    scrollback: usize,
    term: Term<VoidListener>,
    parser: Processor<StdSyncHandler>,
    /// The row hashes of the last `take_damage` call. `None` = all rows are damaged.
    seen: Option<Vec<u64>>,
}

/// The default foreground and background (the web UI theme).
pub const DEFAULT_FG: Rgb = Rgb {
    r: 0xe6,
    g: 0xed,
    b: 0xf3,
};
pub const DEFAULT_BG: Rgb = Rgb {
    r: 0x0d,
    g: 0x11,
    b: 0x17,
};

impl TermGrid {
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let size = Size {
            cols: cols.max(1) as usize,
            rows: rows.max(1) as usize,
        };
        let config = Config {
            scrolling_history: scrollback,
            ..Config::default()
        };
        Self {
            scrollback,
            term: Term::new(config, &size, VoidListener),
            parser: Processor::new(),
            seen: None,
        }
    }

    /// Feed raw bytes. A split escape sequence or a split UTF-8 character
    /// continues in the next call.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let size = Size {
            cols: cols.max(1) as usize,
            rows: rows.max(1) as usize,
        };
        self.term.resize(size);
        self.seen = None;
    }

    pub fn scrollback(&self) -> usize {
        self.scrollback
    }

    pub fn cols(&self) -> u16 {
        self.term.columns() as u16
    }

    pub fn rows(&self) -> u16 {
        self.term.screen_lines() as u16
    }

    /// The text of one visible row, with the trailing spaces removed.
    pub fn row_text(&self, row: u16) -> String {
        let mut s: String = self.cells(row).map(|c| c.ch).collect();
        s.truncate(s.trim_end().len());
        s
    }

    /// The cells of one visible row. Wide-character spacers are left out.
    pub fn cells(&self, row: u16) -> impl Iterator<Item = Cell> + '_ {
        let grid = self.term.grid();
        let line = Line(row as i32 - grid.display_offset() as i32);
        let cols = self.term.columns();
        (0..cols).filter_map(move |c| {
            let cell = &grid[line][Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                return None;
            }
            let inverse = cell.flags.contains(Flags::INVERSE);
            let (mut fg, mut bg) = (resolve(cell.fg, true), resolve(cell.bg, false));
            if inverse {
                std::mem::swap(&mut fg, &mut bg);
            }
            Some(Cell {
                col: c as u16,
                ch: cell.c,
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
            })
        })
    }

    /// The rows whose content changed since the last call.
    pub fn take_damage(&mut self) -> Damage {
        let now: Vec<u64> = (0..self.rows()).map(|r| self.row_hash(r)).collect();
        let out = match &self.seen {
            None => Damage::Full,
            Some(old) if old.len() != now.len() => Damage::Full,
            Some(old) => {
                let rows: Vec<u16> = (0..now.len())
                    .filter(|&i| old[i] != now[i])
                    .map(|i| i as u16)
                    .collect();
                if rows.is_empty() {
                    Damage::None
                } else {
                    Damage::Rows(rows)
                }
            }
        };
        self.term.reset_damage();
        self.seen = Some(now);
        out
    }

    /// The cursor as (column, row) in the visible screen.
    pub fn cursor(&self) -> (u16, u16) {
        let p = self.term.grid().cursor.point;
        (p.column.0 as u16, p.line.0.max(0) as u16)
    }

    /// Scroll the view into the history: positive = up (older lines).
    pub fn scroll(&mut self, lines: i32) {
        self.term
            .scroll_display(alacritty_terminal::grid::Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term
            .scroll_display(alacritty_terminal::grid::Scroll::Bottom);
    }

    /// True when the view shows history, not the live screen.
    pub fn is_scrolled(&self) -> bool {
        self.term.grid().display_offset() > 0
    }

    /// False when the app hid the cursor (DECTCEM, `ESC [ ? 25 l`).
    pub fn cursor_visible(&self) -> bool {
        self.term
            .mode()
            .contains(alacritty_terminal::term::TermMode::SHOW_CURSOR)
    }

    pub fn history_len(&self) -> usize {
        self.term.grid().history_size()
    }

    /// True when the app asks for application cursor keys (DECCKM).
    pub fn app_cursor(&self) -> bool {
        self.term
            .mode()
            .contains(alacritty_terminal::term::TermMode::APP_CURSOR)
    }

    /// True when the app asks for bracketed paste.
    pub fn bracketed_paste(&self) -> bool {
        self.term
            .mode()
            .contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE)
    }

    /// The bytes that report a mouse event to the app, or `None` when the app asked for no
    /// mouse reports. `col` and `row` are 0-based grid cells.
    pub fn mouse_report(
        &self,
        button: MouseButton,
        action: MouseAction,
        col: u16,
        row: u16,
        mods: MouseMods,
    ) -> Option<Vec<u8>> {
        use alacritty_terminal::term::TermMode;
        let mode = *self.term.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return None;
        }
        if action == MouseAction::Motion
            && !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        {
            return None;
        }
        let sgr = mode.contains(TermMode::SGR_MOUSE);
        let mut code: u32 = match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::WheelUp => 64,
            MouseButton::WheelDown => 65,
        };
        // The classic form has no button in a release: it sends 3.
        if action == MouseAction::Release && !sgr {
            code = 3;
        }
        if action == MouseAction::Motion {
            code += 32;
        }
        code += u32::from(mods.shift) * 4 + u32::from(mods.alt) * 8 + u32::from(mods.ctrl) * 16;
        let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);
        if sgr {
            let end = if action == MouseAction::Release {
                'm'
            } else {
                'M'
            };
            return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
        }
        // Each value is one byte with an offset of 32, so a cell past 223 cannot be sent.
        let byte = |v: u32| u8::try_from(v + 32).ok();
        Some(vec![0x1b, b'[', b'M', byte(code)?, byte(x)?, byte(y)?])
    }

    fn row_hash(&self, row: u16) -> u64 {
        let mut h = DefaultHasher::new();
        for c in self.cells(row) {
            (c.ch, c.fg, c.bg, c.bold, c.italic, c.underline).hash(&mut h);
        }
        h.finish()
    }
}

/// The 16 base colours of the xterm palette.
const BASE16: [Rgb; 16] = [
    Rgb {
        r: 0x00,
        g: 0x00,
        b: 0x00,
    },
    Rgb {
        r: 0xcd,
        g: 0x31,
        b: 0x31,
    },
    Rgb {
        r: 0x0d,
        g: 0xbc,
        b: 0x79,
    },
    Rgb {
        r: 0xe5,
        g: 0xe5,
        b: 0x10,
    },
    Rgb {
        r: 0x24,
        g: 0x72,
        b: 0xc8,
    },
    Rgb {
        r: 0xbc,
        g: 0x3f,
        b: 0xbc,
    },
    Rgb {
        r: 0x11,
        g: 0xa8,
        b: 0xcd,
    },
    Rgb {
        r: 0xe5,
        g: 0xe5,
        b: 0xe5,
    },
    Rgb {
        r: 0x66,
        g: 0x66,
        b: 0x66,
    },
    Rgb {
        r: 0xf1,
        g: 0x4c,
        b: 0x4c,
    },
    Rgb {
        r: 0x23,
        g: 0xd1,
        b: 0x8b,
    },
    Rgb {
        r: 0xf5,
        g: 0xf5,
        b: 0x43,
    },
    Rgb {
        r: 0x3b,
        g: 0x8e,
        b: 0xea,
    },
    Rgb {
        r: 0xd6,
        g: 0x70,
        b: 0xd6,
    },
    Rgb {
        r: 0x29,
        g: 0xb8,
        b: 0xdb,
    },
    Rgb {
        r: 0xff,
        g: 0xff,
        b: 0xff,
    },
];

fn indexed(i: u8) -> Rgb {
    match i {
        0..=15 => BASE16[i as usize],
        16..=231 => {
            let i = i - 16;
            let step = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Rgb {
                r: step(i / 36),
                g: step((i / 6) % 6),
                b: step(i % 6),
            }
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            Rgb { r: v, g: v, b: v }
        }
    }
}

fn resolve(c: Color, fg: bool) -> Rgb {
    match c {
        Color::Spec(rgb) => Rgb {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
        },
        Color::Indexed(i) => indexed(i),
        Color::Named(n) => match n {
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => {
                DEFAULT_FG
            }
            NamedColor::Background => DEFAULT_BG,
            NamedColor::Cursor => DEFAULT_FG,
            other => {
                let i = other as usize;
                if i < 16 {
                    BASE16[i]
                } else if i >= NamedColor::DimBlack as usize {
                    BASE16[i - NamedColor::DimBlack as usize]
                } else if fg {
                    DEFAULT_FG
                } else {
                    DEFAULT_BG
                }
            }
        },
    }
}
