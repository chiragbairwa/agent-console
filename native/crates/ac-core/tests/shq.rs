use ac_core::shq::{sh_join, shq};

#[test]
fn plain_word_stays_readable() {
    assert_eq!(shq("main"), "'main'");
}

#[test]
fn single_quote_is_escaped() {
    assert_eq!(shq("it's"), r"'it'\''s'");
}

#[test]
fn command_substitution_is_literal() {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("printf %s {}", shq("$(echo pwned) a b")))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "$(echo pwned) a b");
}

#[test]
fn sh_join_quotes_each_arg() {
    assert_eq!(sh_join(&["git", "-C", "/a b"]), "'git' '-C' '/a b'");
}
