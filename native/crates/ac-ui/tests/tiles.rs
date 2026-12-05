use std::collections::HashSet;
use std::time::{Duration, Instant};

use ac_ui::tiles::{HIDE_AFTER, Visibility};

fn set(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn only_visible_tiles_subscribe() {
    let mut v = Visibility::default();
    let t0 = Instant::now();
    let (sub, unsub) = v.update(&set(&["w1", "w2", "w3", "w4"]), t0);
    assert_eq!(sub.len(), 4);
    assert!(unsub.is_empty());
    // 26 more workers exist but are off screen: nothing for them.
    let (sub, _) = v.update(
        &set(&["w1", "w2", "w3", "w4"]),
        t0 + Duration::from_millis(100),
    );
    assert!(sub.is_empty());
}

#[test]
fn unsubscribe_after_two_seconds_off_screen() {
    let mut v = Visibility::default();
    let t0 = Instant::now();
    v.update(&set(&["w1"]), t0);
    let (_, unsub) = v.update(&set(&[]), t0 + Duration::from_secs(1));
    assert!(unsub.is_empty());
    let (_, unsub) = v.update(&set(&[]), t0 + Duration::from_millis(2100));
    assert_eq!(unsub, vec!["w1".to_string()]);
    assert_eq!(HIDE_AFTER, Duration::from_secs(2));
}

#[test]
fn back_on_screen_cancels_unsubscribe() {
    let mut v = Visibility::default();
    let t0 = Instant::now();
    v.update(&set(&["w1"]), t0);
    v.update(&set(&[]), t0 + Duration::from_secs(1));
    let (sub, _) = v.update(&set(&["w1"]), t0 + Duration::from_millis(1500));
    assert!(sub.is_empty(), "still subscribed: no second subscribe");
    let (_, unsub) = v.update(&set(&["w1"]), t0 + Duration::from_secs(3));
    assert!(unsub.is_empty());
}

#[test]
fn removed_worker_drops_tile() {
    let mut v = Visibility::default();
    let t0 = Instant::now();
    v.update(&set(&["w1"]), t0);
    assert!(v.remove("w1"));
    assert!(!v.is_subscribed("w1"));
    assert!(!v.remove("w1"));
}

#[test]
fn resubscribe_all_after_reconnect() {
    let mut v = Visibility::default();
    let t0 = Instant::now();
    v.update(&set(&["w1", "w2"]), t0);
    v.reset();
    let (mut sub, _) = v.update(&set(&["w1", "w2"]), t0 + Duration::from_millis(10));
    sub.sort();
    assert_eq!(sub, vec!["w1".to_string(), "w2".to_string()]);
}

#[test]
fn closed_socket_waits_two_seconds_before_retry() {
    let mut v = Visibility::default();
    let t0 = Instant::now();
    v.update(&set(&["w1"]), t0);
    v.closed("w1", t0 + Duration::from_millis(100));
    let (sub, _) = v.update(&set(&["w1"]), t0 + Duration::from_millis(200));
    assert!(sub.is_empty(), "no retry before 2 s");
    let (sub, _) = v.update(&set(&["w1"]), t0 + Duration::from_millis(2200));
    assert_eq!(sub, vec!["w1".to_string()]);
}

#[test]
fn only_pending_visibility_changes_schedule_a_refresh() {
    let mut visibility = Visibility::default();
    let initial = Instant::now();
    let visible = set(&["w1"]);
    visibility.update(&visible, initial);
    assert_eq!(visibility.next_deadline(&visible), None);
    assert_eq!(
        visibility.next_deadline(&set(&[])),
        Some(initial + HIDE_AFTER)
    );
    visibility.closed("w1", initial);
    assert_eq!(visibility.next_deadline(&set(&[])), None);
    assert_eq!(
        visibility.next_deadline(&visible),
        Some(initial + ac_ui::tiles::RETRY_AFTER)
    );
}
