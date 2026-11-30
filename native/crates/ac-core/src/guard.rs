//! Port of `src/guard.ts`.
//! Light guard: a regex on the Bash command text only (spec section 8).
//! The patterns use `fancy-regex`, so a user pattern can use JavaScript
//! look-around. A pattern that does not compile is skipped, as in the TS.

use fancy_regex::Regex;

/// The built-in guard patterns.
pub const DEFAULT_GUARDS: [&str; 4] = [
    r"\bgit\s+push\b",
    r"\baz\s+pipelines\b.*\brun\b",
    r"\bterraform\s+apply\b",
    r"\baz\s+pipelines\s+runs?\s+.*approv",
];

/// True when the command matches a default pattern or an extra pattern. An invalid pattern is skipped.
pub fn is_guarded(command: &str, extra: &[String]) -> bool {
    DEFAULT_GUARDS
        .iter()
        .copied()
        .chain(extra.iter().map(String::as_str))
        .any(|p| {
            Regex::new(p)
                .ok()
                .and_then(|re| re.is_match(command).ok())
                .unwrap_or(false)
        })
}
