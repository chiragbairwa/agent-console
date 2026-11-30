//! The HTTP server runs registry calls on tokio tasks, so their futures must be `Send`.

use ac_core::tools::{ToolBody, handle_tool};
use ac_core::workers::{Registry, SpawnInput};

fn assert_send<T: Send>(_: &T) {}

#[allow(dead_code, unreachable_code, clippy::diverging_sub_expression)]
fn futures_are_send(
    reg: Registry,
    input: SpawnInput,
    body: ToolBody,
    tmux: std::sync::Arc<dyn ac_core::tmux::TmuxApi>,
) {
    let f = reg.spawn(input);
    assert_send(&f);
    let reg2 = reg.clone();
    let g = async move { handle_tool(&reg2, tmux.as_ref(), body).await };
    assert_send(&g);
}

#[test]
fn registry_futures_are_send() {
    // The check is at compile time (futures_are_send). This test only makes the file run.
}
