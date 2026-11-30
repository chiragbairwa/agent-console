use ac_core::guard::is_guarded;

#[test]
fn matches_push_pipeline_runs_approvals_and_terraform_apply() {
    for c in [
        "git push origin main",
        "cd x && git push",
        "az pipelines run --id 98",
        "terraform apply",
        "az pipelines runs approve --id 4",
    ] {
        assert!(is_guarded(c, &[]), "{c}");
    }
}

#[test]
fn does_not_match_look_alike_commands() {
    for c in ["git status", "echo pushed", "git pushd", "terraform plan"] {
        assert!(!is_guarded(c, &[]), "{c}");
    }
}

#[test]
fn extra_patterns_from_config_are_applied() {
    assert!(!is_guarded("npm publish", &[]));
    assert!(is_guarded(
        "npm publish",
        &["\\bnpm publish\\b".to_string()]
    ));
}

#[test]
fn an_invalid_extra_pattern_is_ignored_not_thrown() {
    assert!(!is_guarded("git status", &["(".to_string()]));
}

/// JavaScript regexes have look-around; a user pattern that uses it must still guard.
#[test]
fn look_around_pattern_still_guards() {
    let extra = vec![r"\bnpm\s+publish\b(?!\s+--dry-run)".to_string()];
    assert!(ac_core::guard::is_guarded("npm publish", &extra));
    assert!(!ac_core::guard::is_guarded("npm publish --dry-run", &extra));
}
