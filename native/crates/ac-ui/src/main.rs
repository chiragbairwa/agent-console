//! The native Agent Console app (GPUI).
//!
//! `agent-console-desktop` makes sure the console server runs, then shows its
//! canvas. `--worker <id>` opens that worker in focus mode. The app keeps a
//! tray icon. Closing the window keeps the app and the sessions running.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ac_server::serve::{RunningConsole, prepare_process_path, start_console};

use ac_client::{ClientEvent, Endpoint, StateEvent};

mod local_client;
use ac_ui::canvas::ConsoleApp;
use ac_ui::shell::{self, Frame};
use ac_ui::tray::TrayAction;
use gpui::{
    App, AsyncApp, Bounds, Entity, Focusable, QuitMode, WindowBounds, WindowHandle, WindowOptions,
    point, prelude::*, px, size,
};

async fn start_if_needed() -> Result<Option<RunningConsole>, String> {
    let endpoint = Endpoint::from_env_and_config();
    let up = tokio::task::spawn_blocking(move || shell::health(&endpoint))
        .await
        .map_err(|e| e.to_string())?;
    if up {
        return Ok(None);
    }
    start_console().await.map(Some).map_err(|e| e.to_string())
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
                // On Linux the app draws its own frame, title bar and window buttons (GNOME on
                // Wayland draws none). GPUI keeps the desktop frame when it cannot draw one, for
                // example on X11 with no compositor.
                #[cfg(target_os = "linux")]
                window_decorations: Some(gpui::WindowDecorations::Client),
                // Match agent-console.desktop and let GPUI request activation on Wayland.
                #[cfg(target_os = "linux")]
                app_id: Some("agent-console".into()),
                ..Default::default()
            },
            move |window, cx| {
                app.focus_handle(cx).focus(window, cx);
                app.update(cx, |app, cx| {
                    app.set_streams_visible(window.is_visible(), cx)
                });
                let weak = app.downgrade();
                window
                    .observe_window_visibility(move |_, window, cx| {
                        if let Some(app) = weak.upgrade() {
                            app.update(cx, |app, cx| {
                                app.set_streams_visible(window.is_visible(), cx)
                            });
                        }
                    })
                    .detach();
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
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let mut desktop_args = &args[..];
    if args
        .first()
        .is_some_and(|a| a == "open" && !args.iter().any(|a| a == "--browser"))
    {
        desktop_args = &args[1..];
    }
    let desktop =
        desktop_args.is_empty() || desktop_args.first().is_some_and(|arg| arg == "--worker");
    if (desktop || args.first().is_some_and(|arg| arg == "serve"))
        && let Err(error) = prepare_process_path()
    {
        eprintln!("{error}");
        std::process::exit(1);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("start console runtime");
    if !desktop {
        std::process::exit(runtime.block_on(ac_cli::cli::run(&args)));
    }
    let worker = desktop_args
        .windows(2)
        .find(|pair| pair[0] == "--worker")
        .map(|pair| pair[1].clone());
    run_desktop(&runtime, worker);
}

fn run_desktop(runtime: &tokio::runtime::Runtime, worker: Option<String>) {
    let (act_tx, act_rx) = async_channel::unbounded::<TrayAction>();

    // One running copy: a second start shows the first window and exits.
    let t = act_tx.clone();
    if !shell::single_instance(move || {
        let _ = t.send_blocking(TrayAction::Open);
    }) {
        return;
    }

    let (console, start_error) = match runtime.block_on(start_if_needed()) {
        Ok(console) => (console, None),
        Err(error) => (None, Some(error)),
    };
    let ep = Endpoint::from_env_and_config();
    let transport = match &console {
        Some(local) => local_client::start(local.server.clone(), runtime.handle()),
        None => ac_client::start(ep.clone()),
    };
    let owned = Arc::new(Mutex::new(console));
    let (tx, rx, switch_transport) = local_client::bridge(transport, runtime.handle());
    let retry_console = owned.clone();
    let runtime_handle = runtime.handle().clone();

    gpui_platform::application().run(move |cx: &mut App| {
        cx.set_quit_mode(QuitMode::Explicit);
        ac_ui::input::bind_keys(cx);
        let app = cx.new(|cx| ConsoleApp::new(tx.clone(), ep.clone(), act_tx.clone(), cx));
        app.update(cx, |a, _| a.start_error = start_error.clone());
        let needs = app.read(cx).needs_count.clone();
        let a = app.clone();
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() {
                a.update(cx, |app, cx| app.set_streams_visible(false, cx));
            }
        })
        .detach();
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
        let mut ep2 = ep.clone();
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
                        let console = retry_console.clone();
                        let switch = switch_transport.clone();
                        let handle = runtime_handle.clone();
                        let result = runtime_handle
                            .spawn(async move {
                                if console.lock().unwrap().is_none() {
                                    let started = start_if_needed().await?;
                                    let ep = Endpoint::from_env_and_config();
                                    let transport = match &started {
                                        Some(local) => {
                                            local_client::start(local.server.clone(), &handle)
                                        }
                                        None => ac_client::start(ep.clone()),
                                    };
                                    switch.send(transport).await.map_err(|e| e.to_string())?;
                                    *console.lock().unwrap() = started;
                                }
                                Ok::<_, String>(Endpoint::from_env_and_config())
                            })
                            .await
                            .map_err(|error| error.to_string())
                            .and_then(|result| result);
                        match result {
                            Ok(endpoint) => {
                                ep2 = endpoint.clone();
                                a.update(cx, |a, cx| a.retry_result(Ok(endpoint), cx));
                            }
                            Err(error) => a.update(cx, |a, cx| a.retry_result(Err(error), cx)),
                        }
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
    let console = owned.lock().unwrap().take();
    if let Some(console) = console {
        runtime.block_on(console.shutdown());
    }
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
