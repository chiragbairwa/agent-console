use ac_ui::camera::{Box2, Camera, Pt, ZOOM_MAX, ZOOM_MIN, hit_test};

fn pt(x: f32, y: f32) -> Pt {
    Pt { x, y }
}

fn close(a: Pt, b: Pt) -> bool {
    (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
}

#[test]
fn round_trip() {
    let c = Camera {
        x: 10.,
        y: -5.,
        zoom: 1.5,
    };
    let p = pt(33., 44.);
    assert!(close(c.screen_to_world(c.world_to_screen(p)), p));
}

#[test]
fn zoom_keeps_point_under_pointer() {
    let mut c = Camera::default();
    let s = pt(200., 100.);
    let w = c.screen_to_world(s);
    c.zoom_at(s, 1.1);
    assert!(close(c.screen_to_world(s), w));
}

#[test]
fn zoom_is_clamped_as_the_web_canvas() {
    let mut c = Camera::default();
    c.zoom_at(pt(0., 0.), 100.);
    assert_eq!(c.zoom, ZOOM_MAX);
    c.zoom_at(pt(0., 0.), 0.0001);
    assert_eq!(c.zoom, ZOOM_MIN);
    assert_eq!((ZOOM_MIN, ZOOM_MAX), (0.15, 2.0));
}

#[test]
fn hit_test_top_most() {
    let boxes = vec![
        (
            "a".to_string(),
            Box2 {
                x: 0.,
                y: 0.,
                w: 100.,
                h: 100.,
            },
        ),
        (
            "b".to_string(),
            Box2 {
                x: 50.,
                y: 50.,
                w: 100.,
                h: 100.,
            },
        ),
    ];
    assert_eq!(hit_test(&boxes, pt(60., 60.)).as_deref(), Some("b"));
    assert_eq!(hit_test(&boxes, pt(10., 10.)).as_deref(), Some("a"));
    assert_eq!(hit_test(&boxes, pt(500., 500.)), None);
}

#[test]
fn fit_centers_all_boxes() {
    let boxes = vec![
        Box2 {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 300.,
        },
        Box2 {
            x: 600.,
            y: 0.,
            w: 400.,
            h: 300.,
        },
    ];
    let c = Camera::fit(&boxes, 1200., 800.);
    // Pad 50 on each side: zoom = min(1100/1000, 700/300) = 1.1, below the fit limit 1.2.
    assert!((c.zoom - 1.1).abs() < 1e-4);
    let left = c.world_to_screen(pt(0., 0.));
    let right = c.world_to_screen(pt(1000., 300.));
    assert!(
        (left.x - (1200. - right.x)).abs() < 1e-3,
        "centered horizontally"
    );
}
