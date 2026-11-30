//! Port of `src/sessionfiles.ts`: it re-exports the session files code of the Claude adapter.

pub use crate::agents::claude::{
    BASH_FAILSAFE, CURL_POST, HOOK_EVENTS, SessionFiles, SessionOpts, read_inherited_otel_attrs,
    session_files, session_files_in,
};
