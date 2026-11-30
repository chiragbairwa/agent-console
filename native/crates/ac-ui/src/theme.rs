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
