//! The `agent-console` command (port of `src/cli.ts`, `src/open.ts` and the hook glue).

pub mod cli;
pub mod open;

/// The app window code. It lives in `ac-server` (the server needs the manifest and the icon).
pub use ac_server::appwindow;
