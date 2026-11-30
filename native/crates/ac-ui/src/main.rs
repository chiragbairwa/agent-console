//! The native Agent Console app (GPUI).
//!
//! `agent-console-desktop` shows the canvas of the running console.
//! `agent-console-desktop --worker <id>` opens that worker in focus mode.

use ac_client::{Endpoint, start};
use ac_ui::canvas::ConsoleApp;
use gpui::{App, Bounds, Focusable, WindowBounds, WindowOptions, point, prelude::*, px, size};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let worker = arg("--worker");
    let ep = Endpoint::from_env_and_config();
    let (tx, rx) = start(ep.clone());

    gpui_platform::application().run(move |cx: &mut App| {
        ac_ui::input::bind_keys(cx);
        // The default frame from the plan: x 80, y 60, 1400 x 900.
        let bounds = Bounds::new(point(px(80.), px(60.)), size(px(1400.), px(900.)));
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("Agent Console".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let app = cx.new(|cx| ConsoleApp::new(tx.clone(), ep.clone(), cx));
                    app.focus_handle(cx).focus(window, cx);
                    app
                },
            )
            .expect("open the window");
        let app = window
            .update(cx, |_, _, cx| cx.entity())
            .expect("the root view");
        let mut pending_focus = worker;
        cx.spawn(async move |cx| {
            while let Ok(ev) = rx.recv().await {
                let snapshot = matches!(
                    ev,
                    ac_client::ClientEvent::State(ac_client::StateEvent::Snapshot(_))
                );
                app.update(cx, |a, cx| a.on_event(ev, cx));
                if snapshot && let Some(id) = pending_focus.take() {
                    let _ = window.update(cx, |a, window, cx| a.open_focus(&id, window, cx));
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}
