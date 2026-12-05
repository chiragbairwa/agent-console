use ac_client::Status;
use ac_ui::camera::{Box2, Camera};
use ac_ui::theme::{ThemeMode, dark, light, resolve};
use ac_ui::toolbar::*;

#[test]
fn version_label_same_and_stale() {
    let v = version_label("0.2.0", Some("0.2.0"));
    assert_eq!((v.text.as_str(), v.stale), ("v0.2.0", false));
    assert_eq!(v.title, "Agent Console v0.2.0");
    assert!(!version_label("0.2.0", None).stale);
    assert!(!version_label("0.2.0", Some("")).stale);
    let v = version_label("0.2.0", Some("0.3.0"));
    assert_eq!(v.text, "v0.2.0 · reload for v0.3.0");
    assert!(v.stale);
    assert_eq!(
        v.title,
        "This page is v0.2.0. The server is v0.3.0. Click to reload."
    );
}

#[test]
fn auto_layout_puts_the_first_worker_at_the_top() {
    let r = auto_layout(&["a".into(), "b".into()], true);
    assert_eq!(r[0], ("advisor".to_string(), 1020, 700));
    // First worker: angle -90 degrees, cos is about 0, sin is -1.
    assert_eq!(
        r[1],
        ("a".to_string(), 1020, (1000. - 1150. * 0.8 - 300.) as i64)
    );
    // Second worker: angle +90 degrees, at the bottom.
    assert_eq!(r[2].2, (1000. + 1150. * 0.8 - 300.) as i64);
}

#[test]
fn auto_layout_without_advisor_or_workers() {
    assert!(auto_layout(&[], false).is_empty());
    assert_eq!(auto_layout(&["w".into()], false).len(), 1);
}

fn cam() -> Camera {
    Camera {
        zoom: 1.,
        x: 0.,
        y: 0.,
    }
}

#[test]
fn minimap_none_without_boxes() {
    assert!(mini_layout(&[], &cam(), 800., 600.).is_none());
}

#[test]
fn minimap_geometry_and_click_centres() {
    let b = Box2 {
        x: 0.,
        y: 0.,
        w: 760.,
        h: 560.,
    };
    let m = mini_layout(&[(b, Status::Running)], &cam(), 800., 600.).unwrap();
    // The scale is the smaller of 180/1160 and 110/960.
    let s = (180f32 / 1160.).min(110. / 960.);
    assert!((m.scale - s).abs() < 1e-6);
    assert!((m.rects[0].x - 200. * s).abs() < 1e-4);
    assert!((m.view.w - 800. * s).abs() < 1e-4);
    // A click on the middle of the box puts the middle of the box in the middle of the view.
    let c = mini_click(
        &m,
        m.rects[0].x + m.rects[0].w / 2.,
        m.rects[0].y + m.rects[0].h / 2.,
        &cam(),
        800.,
        600.,
    );
    assert!((c.x - (400. - 380.)).abs() < 0.01);
    assert!((c.y - (300. - 280.)).abs() < 0.01);
    assert_eq!(c.zoom, 1.);
}

#[test]
fn view_round_trip() {
    let c = Camera {
        zoom: 0.5,
        x: 10.,
        y: -4.,
    };
    assert_eq!(camera_of(&view_of(&c)), c);
}

#[test]
fn labels_and_theme_cycle() {
    assert_eq!(conn_text(true), "● live");
    assert_eq!(conn_text(false), "● offline");
    assert_eq!(zoom_label(1.0), "100%");
    assert_eq!(zoom_label(0.15), "15%");
    let names: Vec<_> = BUTTONS.iter().map(|b| b.1).collect();
    assert_eq!(
        names,
        [
            "Advisor",
            "Theme: Auto",
            "Hosts",
            "Import Sessions",
            "Fit All",
            "Auto Layout",
            "Group by Host",
            "Select All",
            "Clear Selection"
        ]
    );
    assert_eq!(ThemeMode::Auto.next(), ThemeMode::Light);
    assert_eq!(ThemeMode::Light.next(), ThemeMode::Dark);
    assert_eq!(ThemeMode::Dark.next(), ThemeMode::Auto);
    assert_eq!(ThemeMode::Light.label(), "Theme: Light");
    assert_eq!(ThemeMode::parse(Some("dark")), ThemeMode::Dark);
    assert_eq!(ThemeMode::parse(Some("x")), ThemeMode::Auto);
    assert_eq!(ThemeMode::parse(None), ThemeMode::Auto);
}

#[test]
fn theme_resolve() {
    assert_eq!(resolve(ThemeMode::Auto, true).bg, dark().bg);
    assert_eq!(resolve(ThemeMode::Auto, false).bg, light().bg);
    assert_eq!(resolve(ThemeMode::Light, true).bg, light().bg);
    assert_eq!(resolve(ThemeMode::Dark, false).bg, dark().bg);
    assert_ne!(light().panel, dark().panel);
}

#[test]
fn layout_requests_move_each_box() {
    let ws = vec!["a".to_string(), "b".to_string()];
    let r = layout_requests(&ws, true);
    let want: Vec<(String, serde_json::Value)> = auto_layout(&ws, true)
        .into_iter()
        .map(|(id, x, y)| {
            (
                format!("/api/workers/{id}/move"),
                serde_json::json!({ "x": x, "y": y }),
            )
        })
        .collect();
    assert_eq!(r, want);
    assert_eq!(r[0].0, "/api/workers/advisor/move");
    assert_eq!(r[0].1, serde_json::json!({ "x": 1020, "y": 700 }));
    assert!(layout_requests(&[], false).is_empty());
}

#[test]
fn native_screens_and_browser_fallback() {
    for a in [
        Action::Version,
        Action::ViewTerminals,
        Action::Theme,
        Action::FitAll,
        Action::AutoLayout,
        Action::SelectAll,
        Action::ClearSelection,
        Action::ZoomIn,
        Action::ZoomOut,
    ] {
        assert!(is_native(a), "{a:?} is native");
    }
    for a in [
        Action::ViewFlow,
        Action::Advisor,
        Action::Hosts,
        Action::ImportSessions,
        Action::GroupByHost,
    ] {
        assert!(!is_native(a), "{a:?} opens the browser");
    }
    assert_eq!(ZOOM_STEP, 1.15);
}
