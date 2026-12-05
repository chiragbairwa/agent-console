//! The native Agent Console app (GPUI).
//!
//! `agent-console-desktop` makes sure the console server runs, then shows its
//! canvas. `--worker <id>` opens that worker in focus mode. The app keeps a
//! tray icon. Closing the window keeps the app and the sessions running.

use std::time::Duration;

use ac_client::{ClientEvent, Endpoint, StateEvent, start};
use ac_ui::canvas::ConsoleApp;
use ac_ui::shell::{self, Frame};
use ac_ui::tray::TrayAction;
use gpui::{
    App, AsyncApp, Bounds, Entity, Focusable, WindowBounds, WindowHandle, WindowOptions, point,
    prelude::*, px, size,
};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn open_window(cx: &mut App, app: &Entity<ConsoleApp>) -> Option<WindowHandle<ConsoleApp>> {
    let f = shell::load_frame(&shell::frame_file());
    let bounds = Bounds::new(point(px(f.x), px(f.y)), size(px(f.width), px(f.height)));
    let app = app.clone();
    let w = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Agent Console".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                app.focus_handle(cx).focus(window, cx);
                app
            },
        )
        .ok()?;
    cx.activate(true);
    Some(w)
}

fn save_frame(window: &WindowHandle<ConsoleApp>, cx: &mut AsyncApp) {
    let _ = window.update(cx, |_, window, _| {
        let b = window.bounds();
        let f = Frame {
            x: f32::from(b.origin.x),
            y: f32::from(b.origin.y),
            width: f32::from(b.size.width),
            height: f32::from(b.size.height),
        };
        shell::save_frame(&shell::frame_file(), &f);
    });
}

fn main() {
    let (act_tx, act_rx) = async_channel::unbounded::<TrayAction>();

    // One running copy: a second start shows the first window and exits.
    let t = act_tx.clone();
    if !shell::single_instance(move || {
        let _ = t.send_blocking(TrayAction::Open);
    }) {
        return;
    }

    // Start the console server when it does not run (blocks up to 15 s, as the Electrobun app).
    let start_error = shell::ensure_console();
    let worker = arg("--worker");
    let ep = Endpoint::from_env_and_config();
    let (tx, rx) = start(ep.clone());

    gpui_platform::application().run(move |cx: &mut App| {
        ac_ui::input::bind_keys(cx);
        let app = cx.new(|cx| ConsoleApp::new(tx.clone(), ep.clone(), cx));
        app.update(cx, |a, _| a.start_error = start_error.clone());
        let needs = app.read(cx).needs_count.clone();
        app.update(cx, |_, cx| {
            cx.on_app_quit(|app, cx| {
                app.flush_canvas(cx);
                std::future::ready(())
            })
            .detach();
        });

        // The tray. Linux: its own GTK thread. macOS and Windows: the main thread.
        let t = act_tx.clone();
        let on = move |a: TrayAction| {
            let _ = t.send_blocking(a);
        };
        #[cfg(target_os = "linux")]
        ac_ui::tray::spawn_linux(needs, on);
        #[cfg(not(target_os = "linux"))]
        {
            let tray = ac_ui::tray::create(on);
            let _ = needs;
            std::mem::forget(tray);
        }

        open_window(cx, &app);

        // Events from the console.
        let a = app.clone();
        let mut pending_focus = worker.clone();
        cx.spawn(async move |cx| {
            while let Ok(ev) = rx.recv().await {
                let snapshot = matches!(ev, ClientEvent::State(StateEvent::Snapshot(_)));
                a.update(cx, |a, cx| a.on_event(ev, cx));
                if snapshot && let Some(id) = pending_focus.take() {
                    cx.update(|cx| {
                        for w in cx.windows() {
                            if let Some(w) = w.downcast::<ConsoleApp>() {
                                let _ = w.update(cx, |a, window, cx| a.open_focus(&id, window, cx));
                            }
                        }
                    });
                }
            }
        })
        .detach();

        // Tray and second-start actions, and the frame save every 3 s.
        let a = app.clone();
        let ep2 = ep.clone();
        cx.spawn(async move |cx| {
            loop {
                let timer = cx.background_executor().timer(Duration::from_secs(3));
                let act = futures_or(act_rx.recv(), timer).await;
                let current = cx.update(|cx| {
                    cx.windows()
                        .into_iter()
                        .find_map(|w| w.downcast::<ConsoleApp>())
                });
                if let Some(w) = &current {
                    save_frame(w, cx);
                }
                let Some(act) = act else { continue };
                match act {
                    TrayAction::Open => {
                        if let Some(w) = current {
                            let _ = w.update(cx, |_, window, _| window.activate_window());
                        } else {
                            cx.update(|cx| {
                                open_window(cx, &a);
                            });
                        }
                    }
                    TrayAction::Browser => {
                        let url = ac_ui::sendbox::browser_url(&ep2);
                        cx.update(|cx| cx.open_url(&url));
                    }
                    TrayAction::Retry => {
                        let err = cx
                            .background_executor()
                            .spawn(async { shell::ensure_console() })
                            .await;
                        a.update(cx, |a, cx| {
                            a.start_error = err;
                            cx.notify();
                        });
                    }
                    TrayAction::Quit => {
                        cx.update(|cx| cx.quit());
                        break;
                    }
                }
            }
        })
        .detach();
    });
}

/// The action, or `None` when the timer ends first.
async fn futures_or<F, T>(act: F, timer: T) -> Option<TrayAction>
where
    F: std::future::Future<Output = Result<TrayAction, async_channel::RecvError>>,
    T: std::future::Future,
{
    use std::pin::pin;
    let mut act = pin!(act);
    let mut timer = pin!(timer);
    std::future::poll_fn(|cx| {
        if let std::task::Poll::Ready(r) = act.as_mut().poll(cx) {
            return std::task::Poll::Ready(r.ok());
        }
        if timer.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(None);
        }
        std::task::Poll::Pending
    })
    .await
}
