//! The tray icon and its menu, as the Electrobun app: Open Agent Console,
//! Open in Browser, Retry, Quit (Sessions Keep Running). The title shows the
//! number of needs. On Linux the tray runs in its own GTK thread; on macOS
//! and Windows it must live on the main thread (call `create` there).

use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicUsize, Ordering};

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::shell::tray_title;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    Browser,
    Retry,
    Quit,
}

fn icon() -> Option<Icon> {
    let bytes = include_bytes!("../assets/icon-32.png");
    let dec = png::Decoder::new(std::io::Cursor::new(&bytes[..]));
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        _ => return None,
    };
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

/// Build the tray. `on` gets each menu action.
pub fn create(on: impl Fn(TrayAction) + Send + Sync + 'static) -> Option<TrayIcon> {
    let open = MenuItem::new("Open Agent Console", true, None);
    let browser = MenuItem::new("Open in Browser", true, None);
    let retry = MenuItem::new("Retry", true, None);
    let quit = MenuItem::new("Quit (Sessions Keep Running)", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &open,
        &browser,
        &retry,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;
    let ids = [
        (open.id().clone(), TrayAction::Open),
        (browser.id().clone(), TrayAction::Browser),
        (retry.id().clone(), TrayAction::Retry),
        (quit.id().clone(), TrayAction::Quit),
    ];
    let handler: Arc<dyn Fn(MenuEvent) + Send + Sync> = Arc::new(move |e: MenuEvent| {
        if let Some((_, a)) = ids.iter().find(|(id, _)| *id == e.id) {
            on(*a);
        }
    });
    MenuEvent::set_event_handler(Some(handler));
    let mut b = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(tray_title(0));
    if let Some(i) = icon() {
        b = b.with_icon(i);
    }
    b.build().ok()
}

/// Linux: run the tray in a GTK thread. `needs` is read each second for the title.
#[cfg(target_os = "linux")]
pub fn spawn_linux(needs: Arc<AtomicUsize>, on: impl Fn(TrayAction) + Send + Sync + 'static) {
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            if gtk::init().is_err() {
                eprintln!("tray: GTK did not start; no tray icon");
                return;
            }
            let Some(tray) = create(on) else {
                eprintln!("tray: no tray icon");
                return;
            };
            let mut last = usize::MAX;
            gtk::glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
                let n = needs.load(Ordering::Relaxed);
                if n != last {
                    last = n;
                    let t = tray_title(n);
                    tray.set_title(Some(&t));
                    let _ = tray.set_tooltip(Some(&t));
                }
                gtk::glib::ControlFlow::Continue
            });
            gtk::main();
        })
        .expect("start the tray thread");
}
