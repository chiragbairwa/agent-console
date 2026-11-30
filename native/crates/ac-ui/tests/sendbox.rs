use ac_client::Endpoint;
use ac_ui::sendbox::{browser_url, send_body, target_label};
use serde_json::json;

fn sel(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn plain_text_goes_to_the_advisor() {
    assert_eq!(
        send_body(" hello ", &[]),
        Some(json!({"targets":["advisor"],"text":"hello","via":"you"}))
    );
}

#[test]
fn at_name_goes_to_one_worker() {
    assert_eq!(
        send_body("@api-fix run the tests", &sel(&["w9"])),
        Some(json!({"targets":["api-fix"],"text":"run the tests","via":"you"}))
    );
}

#[test]
fn selection_gets_the_text() {
    assert_eq!(
        send_body("go", &sel(&["w1", "w2"])),
        Some(json!({"targets":["w1","w2"],"text":"go","via":"you"}))
    );
}

#[test]
fn empty_sends_nothing() {
    assert_eq!(send_body("   ", &[]), None);
}

#[test]
fn label_follows_the_input() {
    assert_eq!(target_label("@bob hi", &[]), "→ @bob");
    assert_eq!(
        target_label("hi", &["alpha".into(), "beta".into()]),
        "→ alpha, beta"
    );
    assert_eq!(target_label("hi", &[]), "→ Advisor");
}

#[test]
fn browser_url_has_the_token() {
    let ep = Endpoint {
        base: "http://127.0.0.1:7878".into(),
        token: "t".into(),
    };
    assert_eq!(browser_url(&ep), "http://127.0.0.1:7878/?token=t");
}
