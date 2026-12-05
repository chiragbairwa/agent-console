//! Finding 3 of the phase 4 checks: a failed request writes "Error: …" into the Activity feed,
//! as `web/app.ts` does (`Error: ${e.error ?? r.status}`).

use ac_ui::canvas::error_line;

#[test]
fn error_line_uses_the_error_field_of_the_reply() {
    assert_eq!(
        error_line(
            r#"POST /api/send: 409 Conflict {"error":"own-tab is linked: type in its own tab, or Move into Console"}"#
        ),
        "Error: own-tab is linked: type in its own tab, or Move into Console"
    );
}

#[test]
fn error_line_uses_the_status_when_the_reply_has_no_error_field() {
    assert_eq!(
        error_line("POST /api/x: 500 Internal Server Error null"),
        "Error: 500"
    );
}

#[test]
fn error_line_keeps_a_plain_message() {
    assert_eq!(
        error_line("own-tab is linked: type in its own tab, or Move into Console"),
        "Error: own-tab is linked: type in its own tab, or Move into Console"
    );
}
