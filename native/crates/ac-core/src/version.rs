//! Port of `src/version.ts` and `web/version.ts`.

/// The app version. The Cargo workspace is the source for the native app.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The header label of the app version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionLabel {
    pub text: String,
    pub stale: bool,
    pub title: String,
}

/// Build the label. The page and the server can differ when the window shows an old page.
pub fn version_label(page: &str, server: Option<&str>) -> VersionLabel {
    match server {
        Some(s) if !s.is_empty() && s != page => VersionLabel {
            text: format!("v{page} · reload for v{s}"),
            stale: true,
            title: format!("This page is v{page}. The server is v{s}. Click to reload."),
        },
        _ => VersionLabel {
            text: format!("v{page}"),
            stale: false,
            title: format!("Agent Console v{page}"),
        },
    }
}
