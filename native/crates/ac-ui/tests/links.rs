use std::collections::HashSet;

use ac_client::Link;
use ac_ui::camera::{Box2, Pt};
use ac_ui::links::*;

fn bx(x: f32, y: f32, w: f32, h: f32) -> Box2 {
    Box2 { x, y, w, h }
}
fn p(x: f32, y: f32) -> Pt {
    Pt { x, y }
}
fn link(a: &str, b: &str) -> Link {
    Link {
        a: a.into(),
        b: b.into(),
        by: "advisor".into(),
    }
}

#[test]
fn key_ignores_order() {
    assert_eq!(link_key("b", "a"), "a~b");
    assert_eq!(link_key("a", "b"), link_key("b", "a"));
}

#[test]
fn centre_uses_half_height_up_to_60() {
    assert_eq!(centre(&bx(10., 20., 200., 80.)), p(110., 60.));
    assert_eq!(centre(&bx(0., 0., 100., 400.)), p(50., 60.));
}

#[test]
fn curve_has_mid_x_controls() {
    let c = curve(&bx(0., 0., 100., 100.), &bx(300., 200., 100., 100.));
    assert_eq!(c[0], p(50., 50.));
    assert_eq!(c[3], p(350., 250.));
    assert_eq!(c[1], p(200., 50.));
    assert_eq!(c[2], p(200., 250.));
}

#[test]
fn bezier_ends_and_middle() {
    let c = [p(0., 0.), p(0., 100.), p(100., 100.), p(100., 0.)];
    assert_eq!(point_at(&c, 0.), p(0., 0.));
    assert_eq!(point_at(&c, 1.), p(100., 0.));
    let m = point_at(&c, 0.5);
    assert!((m.x - 50.).abs() < 1e-3 && (m.y - 75.).abs() < 1e-3);
}

#[test]
fn flatten_gives_n_plus_one_points() {
    let c = [p(0., 0.), p(1., 0.), p(2., 0.), p(3., 0.)];
    assert_eq!(flatten(&c, 10).len(), 11);
}

#[test]
fn segment_distance() {
    assert_eq!(dist_to_segment(p(5., 3.), p(0., 0.), p(10., 0.)), 3.);
    assert_eq!(dist_to_segment(p(-3., 4.), p(0., 0.), p(10., 0.)), 5.);
    assert_eq!(dist_to_segment(p(3., 4.), p(0., 0.), p(0., 0.)), 5.);
}

#[test]
fn hit_within_six_pixels() {
    let c = [p(0., 0.), p(100., 0.), p(200., 0.), p(300., 0.)];
    assert!(distance_to_curve(&c, p(150., 5.)) < 6.);
    let curves = vec![("a~b".to_string(), c)];
    assert_eq!(hit_link(&curves, p(150., 5.), HIT_PX), Some("a~b".into()));
    assert_eq!(hit_link(&curves, p(150., 9.), HIT_PX), None);
}

#[test]
fn nearest_wire_wins() {
    let c1 = [p(0., 0.), p(1., 0.), p(2., 0.), p(300., 0.)];
    let c2 = [p(0., 4.), p(1., 4.), p(2., 4.), p(300., 4.)];
    let curves = vec![("one".to_string(), c1), ("two".to_string(), c2)];
    assert_eq!(hit_link(&curves, p(150., 3.), HIT_PX), Some("two".into()));
}

#[test]
fn pulse_runs_900_ms() {
    let c = [p(0., 0.), p(0., 0.), p(100., 0.), p(100., 0.)];
    let start = pulse_pos(&c, 0., false).unwrap();
    assert!(start.x.abs() < 1e-3);
    let mid = pulse_pos(&c, 450., false).unwrap();
    assert!((mid.x - 50.).abs() < 1.5, "{mid:?}");
    assert!(pulse_pos(&c, 900., false).is_none());
    assert!(pulse_pos(&c, -1., false).is_none());
}

#[test]
fn pulse_reversed_starts_at_b() {
    let c = [p(0., 0.), p(0., 0.), p(100., 0.), p(100., 0.)];
    let start = pulse_pos(&c, 0., true).unwrap();
    assert!((start.x - 100.).abs() < 1e-3);
}

#[test]
fn talk_lasts_2500_ms() {
    assert!(is_talking(0.));
    assert!(is_talking(2499.));
    assert!(!is_talking(2500.));
}

#[test]
fn styles() {
    let s = wire_style("advisor", false);
    assert!(!s.dashed && !s.accent && s.width == 2.);
    let s = wire_style("you", false);
    assert!(s.dashed && s.you && !s.accent && s.width == 2.);
    let s = wire_style("you", true);
    assert!(s.dashed && s.accent && s.width == 3.);
    let s = wire_style("advisor", true);
    assert!(!s.dashed && s.accent && s.width == 3.);
}

#[test]
fn dim_rules() {
    let links = vec![link("a", "b")];
    let none = HashSet::new();
    assert!(!dimmed(&none, &links, "c"));
    let sel: HashSet<String> = ["a".to_string()].into();
    assert!(!dimmed(&sel, &links, "a"));
    assert!(!dimmed(&sel, &links, "b"));
    assert!(dimmed(&sel, &links, "c"));
    let sel_b: HashSet<String> = ["b".to_string()].into();
    assert!(!dimmed(&sel_b, &links, "a"));
}

#[test]
fn port_and_temp_line() {
    let b = bx(100., 50., 400., 300.);
    let r = port_rect(&b);
    assert_eq!((r.x, r.y, r.w, r.h), (492., 68., 16., 16.));
    assert_eq!(connect_line(&b, p(1., 2.)), (p(500., 76.), p(1., 2.)));
}

#[test]
fn drop_target_skips_source() {
    let boxes = vec![
        ("a".to_string(), bx(0., 0., 100., 100.)),
        ("b".to_string(), bx(200., 0., 100., 100.)),
    ];
    assert_eq!(drop_target(&boxes, "a", p(250., 50.)), Some("b".into()));
    assert_eq!(drop_target(&boxes, "a", p(50., 50.)), None);
    assert_eq!(drop_target(&boxes, "a", p(150., 50.)), None);
}

#[test]
fn bodies() {
    assert_eq!(
        connect_body("a", "b"),
        (
            "/api/links".to_string(),
            serde_json::json!({"a":"a","b":"b","op":"connect"})
        )
    );
    assert_eq!(
        cut_body("a", "b"),
        (
            "/api/links".to_string(),
            serde_json::json!({"a":"a","b":"b","op":"cut"})
        )
    );
    assert_eq!(link_caption("X", "Y", "you"), "X ↔ Y · made by you");
}
