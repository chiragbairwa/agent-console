//! The colours of `web/styles.css` (dark theme).

use gpui::{Hsla, Rgba};

fn hex(v: u32) -> Hsla {
    Rgba {
        r: ((v >> 16) & 0xff) as f32 / 255.,
        g: ((v >> 8) & 0xff) as f32 / 255.,
        b: (v & 0xff) as f32 / 255.,
        a: 1.,
    }
    .into()
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Hsla,
    pub panel: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub line: Hsla,
    pub grid: Hsla,
    pub term: Hsla,
    pub accent: Hsla,
    pub you: Hsla,
    pub ok: Hsla,
    pub run: Hsla,
    pub warn: Hsla,
    pub idle: Hsla,
}

pub fn dark() -> Theme {
    Theme {
        bg: hex(0x0b0e13),
        panel: hex(0x161b22),
        ink: hex(0xe6edf3),
        muted: hex(0x8b949e),
        line: hex(0x30363d),
        grid: hex(0x1c222b),
        term: hex(0x0d1117),
        accent: hex(0x6e9bff),
        you: hex(0xc084fc),
        ok: hex(0x1f9d55),
        run: hex(0xd08a00),
        warn: hex(0xd64545),
        idle: hex(0x8a93a5),
    }
}

/// The status dot colour (`.s-*` in styles.css).
pub fn status_color(t: &Theme, s: ac_client::Status) -> Hsla {
    use ac_client::Status::*;
    match s {
        Done | Idle => t.ok,
        Running => t.run,
        NeedsYou => t.warn,
        Waiting | Stopped | Unknown => t.idle,
    }
}

/// The light colours: the `:root` tokens of `web/styles.css`.
pub fn light() -> Theme {
    Theme {
        bg: hex(0xeef0f4),
        panel: hex(0xffffff),
        ink: hex(0x1d2330),
        muted: hex(0x6b7385),
        line: hex(0xcfd5df),
        grid: hex(0xd6dbe3),
        term: hex(0x0d1117),
        accent: hex(0x3b6ef5),
        you: hex(0x9b51e0),
        ok: hex(0x1f9d55),
        run: hex(0xd08a00),
        warn: hex(0xd64545),
        idle: hex(0x8a93a5),
    }
}

/// The theme choice of the Theme button: Auto follows the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
}

impl ThemeMode {
    /// The next mode on a click: Auto, Light, Dark, Auto.
    pub fn next(self) -> ThemeMode {
        match self {
            ThemeMode::Auto => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Auto,
        }
    }

    /// The saved value (`ac.theme`).
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::Auto => "auto",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
    }

    /// Any value that is not `light` or `dark` gives Auto.
    pub fn parse(s: Option<&str>) -> ThemeMode {
        match s {
            Some("light") => ThemeMode::Light,
            Some("dark") => ThemeMode::Dark,
            _ => ThemeMode::Auto,
        }
    }

    /// The text of the Theme button.
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Auto => "Theme: Auto",
            ThemeMode::Light => "Theme: Light",
            ThemeMode::Dark => "Theme: Dark",
        }
    }

    /// The colours to use. `system_dark` is the setting of the system.
    pub fn resolve(self, system_dark: bool) -> Theme {
        match self {
            ThemeMode::Light => light(),
            ThemeMode::Dark => dark(),
            ThemeMode::Auto if system_dark => dark(),
            ThemeMode::Auto => light(),
        }
    }
}

/// The theme for a mode and the system setting.
pub fn resolve(mode: ThemeMode, system_dark: bool) -> Theme {
    mode.resolve(system_dark)
}
