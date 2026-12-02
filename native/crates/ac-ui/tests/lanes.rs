use ac_ui::lanes::*;

fn hosts() -> Vec<(String, String)> {
    vec![
        ("mac".into(), "Mac mini".into()),
        ("pi".into(), "Pi".into()),
    ]
}

fn mv<'a>(l: &'a Layout, id: &str) -> &'a Move {
    l.moves.iter().find(|m| m.id == id).unwrap()
}

#[test]
fn local_lane_first_and_advisor_first() {
    let r = lane_layout(
        &[
            LaneWorker::new("m1", Some("mac"), "worker"),
            LaneWorker::new("l1", None, "worker"),
            LaneWorker::new("advisor", None, "advisor"),
        ],
        &hosts(),
    );
    let names: Vec<_> = r.lanes.iter().map(|l| l.host.as_str()).collect();
    assert_eq!(names, ["local", "mac"]);
    assert_eq!(r.lanes[0].name, "This computer");
    let local: Vec<_> = r
        .moves
        .iter()
        .filter(|m| m.id == "advisor" || m.id == "l1")
        .collect();
    assert_eq!(local[0].id, "advisor");
    let (adv, l1) = (mv(&r, "advisor"), mv(&r, "l1"));
    assert!(adv.x < l1.x);
    assert_eq!((adv.x, adv.y), (60., 100.));
}

#[test]
fn two_mac_workers_in_one_row() {
    let r = lane_layout(
        &[
            LaneWorker::new("a", Some("mac"), "worker"),
            LaneWorker::new("b", Some("mac"), "worker"),
        ],
        &hosts(),
    );
    let (a, b) = (mv(&r, "a"), mv(&r, "b"));
    assert_eq!(b.y, a.y);
    assert_eq!(b.x - a.x, 760. + 60.);
    let lane = &r.lanes[0];
    assert_eq!(lane.host, "mac");
    assert_eq!((a.x, a.y), (lane.x + 60., lane.y + 100.));
    assert_eq!(lane.w, 60. * 2. + 760. * 2. + 60.);
}

#[test]
fn host_without_workers_has_no_lane() {
    let r = lane_layout(&[LaneWorker::new("a", Some("mac"), "worker")], &hosts());
    assert_eq!(r.lanes.len(), 1);
    assert_eq!(r.lanes[0].host, "mac");
}

#[test]
fn lanes_do_not_overlap() {
    let mut ws = vec![LaneWorker::new("advisor", None, "advisor")];
    for id in "abcdefg".chars() {
        ws.push(LaneWorker::new(&id.to_string(), Some("mac"), "worker"));
    }
    ws.push(LaneWorker {
        w: Some(900.),
        h: Some(700.),
        ..LaneWorker::new("p", Some("pi"), "worker")
    });
    let r = lane_layout(&ws, &hosts());
    assert_eq!(r.lanes.len(), 3);
    for i in 1..r.lanes.len() {
        assert!(r.lanes[i].y >= r.lanes[i - 1].y + r.lanes[i - 1].h + 160.);
    }
}

#[test]
fn unknown_host_gets_a_lane_named_by_its_id() {
    let r = lane_layout(&[LaneWorker::new("x", Some("gone"), "worker")], &hosts());
    assert_eq!(
        (r.lanes[0].host.as_str(), r.lanes[0].name.as_str()),
        ("gone", "gone")
    );
}

#[test]
fn reviewer_stays_local_after_the_advisor() {
    let r = lane_layout(
        &[
            LaneWorker::new("w", None, "worker"),
            LaneWorker::new("rv", Some("mac"), "reviewer"),
            LaneWorker::new("advisor", None, "advisor"),
        ],
        &hosts(),
    );
    assert_eq!(r.lanes.len(), 1);
    let ids: Vec<_> = r.moves.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["advisor", "rv", "w"]);
}

#[test]
fn fourth_box_starts_a_new_row() {
    let ws: Vec<_> = (0..4)
        .map(|i| LaneWorker::new(&format!("w{i}"), None, "worker"))
        .collect();
    let r = lane_layout(&ws, &[]);
    assert_eq!(mv(&r, "w3").x, 60.);
    assert_eq!(mv(&r, "w3").y, 100. + 560. + 60.);
}

#[test]
fn host_colour_is_stable() {
    assert_eq!(
        host_color("mac", None),
        host_color("mac", Some("not a colour"))
    );
    assert_ne!(host_color("mac", Some("#ff0000")), host_color("mac", None));
}
