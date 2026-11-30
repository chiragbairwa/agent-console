//! The native Agent Console app (GPUI). Phase 0 spike: `--worker <id>` shows
//! one live worker terminal from the running console server.

use ac_client::{ClientEvent, Command, Endpoint, start};
use ac_term::TermGrid;
use ac_ui::term_view::TermView;
use gpui::{App, Bounds, Focusable, WindowBounds, WindowOptions, point, prelude::*, px, size};

/// Scrollback and font size of the focus terminal (plan: Global Constraints).
const FOCUS_SCROLLBACK: usize = 5000;
const FOCUS_FONT: f32 = 14.;

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let worker = arg("--worker").unwrap_or_else(|| "advisor".into());
    let (tx, rx) = start(Endpoint::from_env_and_config());
    let (cols, rows) = (120u16, 40u16);
    let _ = tx.try_send(Command::SubscribeTerm {
        id: worker.clone(),
        cols,
        rows,
    });

    gpui_platform::application().run(move |cx: &mut App| {
        // The default frame from the plan: x 80, y 60, 1400 x 900.
        let bounds = Bounds::new(point(px(80.), px(60.)), size(px(1400.), px(900.)));
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some(format!("Agent Console — {worker}").into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(|cx| {
                        TermView::new(
                            worker.clone(),
                            TermGrid::new(cols, rows, FOCUS_SCROLLBACK),
                            FOCUS_FONT,
                            tx.clone(),
                            cx,
                        )
                    });
                    view.focus_handle(cx).focus(window, cx);
                    view
                },
            )
            .expect("open the window");
        let view = window
            .update(cx, |_, _, cx| cx.entity())
            .expect("the root view");
        cx.spawn(async move |cx| {
            while let Ok(ev) = rx.recv().await {
                match ev {
                    ClientEvent::Term { id, bytes } if id == worker => {
                        view.update(cx, |v, cx| v.feed(&bytes, cx));
                    }
                    ClientEvent::TermClosed { id } if id == worker => {
                        eprintln!("terminal of {id} closed");
                    }
                    ClientEvent::Connection(s) => eprintln!("console connection: {s:?}"),
                    _ => {}
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}
