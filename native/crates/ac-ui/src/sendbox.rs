//! The command bar: the rules of the web form `#cmdForm` (web/app.ts).

use ac_client::Endpoint;
use serde_json::{Value, json};

/// `@name text` → (name, text).
fn at_target(v: &str) -> Option<(&str, &str)> {
    let rest = v.strip_prefix('@')?;
    let (name, text) = rest.split_once(char::is_whitespace)?;
    let text = text.trim();
    (!name.is_empty() && !text.is_empty()).then_some((name, text))
}

/// The body of `POST /api/send`, or `None` when there is nothing to send.
/// `sel` = the ids of the selected boxes.
pub fn send_body(input: &str, sel: &[String]) -> Option<Value> {
    let v = input.trim();
    if v.is_empty() {
        return None;
    }
    let (targets, text): (Vec<String>, &str) = match at_target(v) {
        Some((name, text)) => (vec![name.to_string()], text),
        None if !sel.is_empty() => (sel.to_vec(), v),
        None => (vec!["advisor".to_string()], v),
    };
    Some(json!({ "targets": targets, "text": text, "via": "you" }))
}

/// The label before the input: `→ @name`, the selected names, or `→ Advisor`.
pub fn target_label(input: &str, sel_names: &[String]) -> String {
    if let Some(rest) = input.strip_prefix('@') {
        let name: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
        if !name.is_empty() {
            return format!("→ @{name}");
        }
    }
    if sel_names.is_empty() {
        "→ Advisor".to_string()
    } else {
        format!("→ {}", sel_names.join(", "))
    }
}

/// The page of the web UI with the token (it sets the cookie and opens /app).
pub fn browser_url(ep: &Endpoint) -> String {
    format!("{}/?token={}", ep.base, ep.token)
}
